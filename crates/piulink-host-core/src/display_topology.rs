//! Pure-Rust Win32 Display Topology, Window Placement, and Desktop Recovery.
//!
//! Replaces C# `DisplayTopologyService.cs` and `WindowPlacementService.cs` with
//! direct Win32 GDI / User32 calls (`EnumDisplayDevicesW`, `EnumDisplaySettingsW`,
//! `ChangeDisplaySettingsExW`, `EnumWindows`, `GetWindowRect`, `SetWindowPos`).

use crate::companion::{enumerate_displays, CompanionDisplay};
use crate::recovery::{
    DisplayRecoveryEntry, DisplayRecoveryJournal, SavedMonitorMode, WindowPlacementRecord,
};
use crate::virtual_devices::{
    ensure_vdd_curated_settings, ensure_vdd_custom_mode, inspect_vdd, set_vdd_enabled,
    set_vdd_monitor_count,
};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MANAGED_VIRTUAL_DISPLAY_ID: &str = "2be77985-808d-4ab4-8d1a-4428aa45642c";
pub const DPI_SCALE_PERCENTS: &[u32] = &[100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySelectionRequest {
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default, alias = "deviceId")]
    pub display_id: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default, alias = "fps", alias = "refreshHz")]
    pub refresh_rate: Option<u32>,
    #[serde(default)]
    pub enable_virtual_display: Option<bool>,
    #[serde(default, alias = "exclusive")]
    pub exclusive_display: Option<bool>,
    #[serde(default)]
    pub gather_windows: Option<bool>,
    #[serde(default)]
    pub scale_percent: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySelectionOutcome {
    pub selected_display_id: String,
    pub gathered_windows: usize,
    pub applied_mode: bool,
    #[serde(default)]
    pub applied_scale_percent: Option<u32>,
    pub displays: Vec<CompanionDisplay>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayScaleInfo {
    pub current_percent: u32,
    pub recommended_percent: u32,
    pub supported_percents: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopModeSnapshot {
    pub windows_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub modes: Vec<(u32, u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SuperScreenOutcome {
    pub active_display_id: String,
    pub windows_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub displays: Vec<CompanionDisplay>,
}

/// Captures visible top-level non-minimized window placements for recovery.
pub fn capture_window_placements() -> Vec<WindowPlacementRecord> {
    #[cfg(windows)]
    {
        capture_windows_impl()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Moves top-level visible windows whose centers lie outside the primary work
/// area back onto the primary display.
pub fn gather_windows_to_primary() -> usize {
    #[cfg(windows)]
    {
        gather_windows_impl()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Computes the 64-character uppercase SHA-256 output key for a Windows DisplayConfig target path.
pub fn output_key(device_path: &str) -> String {
    let upper = device_path.to_ascii_uppercase();
    let digest = Sha256::digest(upper.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02X}");
    }
    hex
}

/// Computes `DisplayScaleInfo` from `DISPLAYCONFIG_SOURCE_DPI_SCALE_GET` relative indices.
pub fn compute_dpi_scale_info(
    min_relative: i32,
    cur_relative: i32,
    max_relative: i32,
) -> DisplayScaleInfo {
    let max_valid = (DPI_SCALE_PERCENTS.len() as i32) - 1;
    let rec_idx = (-min_relative).clamp(0, max_valid);
    let max_idx = (rec_idx + max_relative).clamp(0, max_valid);
    let cur_idx = (rec_idx + cur_relative).clamp(0, max_idx);
    let supported = DPI_SCALE_PERCENTS[..=(max_idx as usize)].to_vec();
    DisplayScaleInfo {
        current_percent: DPI_SCALE_PERCENTS[cur_idx as usize],
        recommended_percent: DPI_SCALE_PERCENTS[rec_idx as usize],
        supported_percents: supported,
    }
}

/// Selects the closest refresh rate mode for a given resolution, matching C# `SelectClosestRefreshMode`.
pub fn select_closest_refresh_mode(
    candidates: &[(u32, u32, u32)],
    desired_fps: u32,
) -> Option<(u32, u32, u32)> {
    candidates
        .iter()
        .copied()
        .min_by_key(|&(_, _, fps)| {
            let exact = if fps == desired_fps { 0 } else { 1 };
            let diff = (fps as i64 - desired_fps as i64).abs();
            let prefer_leq = if fps <= desired_fps { 0 } else { 1 };
            (exact, diff, prefer_leq, std::cmp::Reverse(fps))
        })
}

/// Returns `true` if a display's live `(width, height, fps)` already matches a saved monitor mode
/// (with 1Hz tolerance for fractional refresh rates like 59/60Hz, and `saved.refresh_rate == 0`
/// treated as a wildcard).
pub fn mode_already_matches(
    current_w: u32,
    current_h: u32,
    current_fps: u32,
    saved: &SavedMonitorMode,
) -> bool {
    current_w == saved.width
        && current_h == saved.height
        && (saved.refresh_rate == 0
            || (current_fps as i64 - saved.refresh_rate as i64).abs() <= 1)
}

/// Captures `(monitor_device_path, windows_name, width, height, refresh_rate)` for all active
/// physical monitors so they can be restored after topology mutations (e.g. Super Screen exit).
pub fn capture_physical_monitor_modes(displays: &[CompanionDisplay]) -> Vec<SavedMonitorMode> {
    #[cfg(windows)]
    {
        win32_dc::capture_hardware_monitor_modes_impl(displays)
    }
    #[cfg(not(windows))]
    {
        displays
            .iter()
            .filter(|d| !d.is_virtual && d.width > 0 && d.height > 0 && !d.windows_name.is_empty())
            .map(|d| SavedMonitorMode {
                monitor_device_path: String::new(),
                windows_name: d.windows_name.clone(),
                width: d.width,
                height: d.height,
                refresh_rate: d.refresh_rate,
            })
            .collect()
    }
}

/// Pure decision helper for upscale-prevention on physical monitors.
///
/// If `display` is a physical monitor (`!display.is_virtual`) currently running below
/// `(requested_w, requested_h)` (`display.width < requested_w || display.height < requested_h`),
/// picks the best mode `(width, height, fps)` to switch to:
/// 1. Exact `(requested_w, requested_h)` from `supported_modes` (or `display.modes`), choosing
///    the closest refresh rate to `requested_fps` (or `display.refresh_rate.max(60)`).
/// 2. Otherwise, the highest native resolution in `supported_modes` (by pixel area) that is
///    strictly larger than the display's current `(display.width, display.height)`.
/// 3. If no mode list is available, returns `(requested_w, requested_h, desired_fps)` so the
///    caller can attempt an exact switch directly.
///
/// Returns `None` if the display is virtual, dimensions are zero, the display is already
/// `>= requested_w` and `>= requested_h`, or no higher mode exists.
pub fn plan_undersized_physical_display_mode(
    display: &CompanionDisplay,
    requested_w: u32,
    requested_h: u32,
    requested_fps: Option<u32>,
    supported_modes: &[(u32, u32, u32)],
) -> Option<(u32, u32, u32)> {
    if display.is_virtual || requested_w == 0 || requested_h == 0 {
        return None;
    }
    if display.width >= requested_w && display.height >= requested_h {
        return None;
    }

    let desired_fps = requested_fps.unwrap_or_else(|| display.refresh_rate.max(60));
    let fallback_modes: Vec<(u32, u32, u32)>;
    let modes: &[(u32, u32, u32)] = if !supported_modes.is_empty() {
        supported_modes
    } else {
        fallback_modes = display
            .modes
            .iter()
            .map(|m| (m.width, m.height, m.fps))
            .collect();
        &fallback_modes
    };

    if modes.is_empty() {
        return Some((requested_w, requested_h, desired_fps));
    }

    // 1. Prefer exact (requested_w, requested_h) if supported.
    let exact: Vec<(u32, u32, u32)> = modes
        .iter()
        .copied()
        .filter(|&(w, h, _)| w == requested_w && h == requested_h)
        .collect();
    if !exact.is_empty() {
        return select_closest_refresh_mode(&exact, desired_fps);
    }

    // 2. Otherwise pick the highest native resolution strictly larger than current mode.
    let (best_w, best_h) = modes
        .iter()
        .map(|&(w, h, _)| (w, h))
        .max_by_key(|&(w, h)| ((w as u64) * (h as u64), w, h))?;
    if best_w <= display.width && best_h <= display.height {
        return None;
    }
    let highest: Vec<(u32, u32, u32)> = modes
        .iter()
        .copied()
        .filter(|&(w, h, _)| w == best_w && h == best_h)
        .collect();
    select_closest_refresh_mode(&highest, desired_fps)
}

/// Ensures a physical display is not running below `(requested_w, requested_h)` so the Host
/// never captures a lower-res physical desktop and upscales it (causing blurry text).
///
/// If `!display.is_virtual` and `(display.width < requested_w || display.height < requested_h)`,
/// attempts to switch it to `(requested_w, requested_h, requested_fps)` (or its highest native
/// resolution if the exact mode isn't supported). Returns `Some((actual_w, actual_h, actual_fps))`
/// when a mode switch succeeded, or `None` if no switch was needed or possible.
pub fn ensure_physical_display_not_undersized(
    display: &CompanionDisplay,
    requested_w: u32,
    requested_h: u32,
    requested_fps: Option<u32>,
) -> Option<(u32, u32, u32)> {
    if display.is_virtual
        || requested_w == 0
        || requested_h == 0
        || (display.width >= requested_w && display.height >= requested_h)
        || display.windows_name.trim().is_empty()
        || display.device_id == "headless-fallback"
    {
        return None;
    }

    let supported_modes: Vec<(u32, u32, u32)> = capture_desktop_mode(&display.windows_name)
        .map(|s| s.modes)
        .unwrap_or_else(|_| {
            display
                .modes
                .iter()
                .map(|m| (m.width, m.height, m.fps))
                .collect()
        });

    let target_mode = plan_undersized_physical_display_mode(
        display,
        requested_w,
        requested_h,
        requested_fps,
        &supported_modes,
    )?;

    if let Ok(applied) = resize_display_mode(
        &display.windows_name,
        target_mode.0,
        target_mode.1,
        Some(target_mode.2),
    ) {
        return Some(applied);
    }

    // If the exact requested mode failed at the Win32 driver level, fall back to the display's
    // highest native resolution (excluding the failed exact resolution) if larger than current.
    if (target_mode.0, target_mode.1) == (requested_w, requested_h) && !supported_modes.is_empty() {
        let non_exact: Vec<(u32, u32, u32)> = supported_modes
            .into_iter()
            .filter(|&(w, h, _)| !(w == requested_w && h == requested_h))
            .collect();
        if let Some(native_mode) = plan_undersized_physical_display_mode(
            display,
            requested_w,
            requested_h,
            requested_fps,
            &non_exact,
        ) {
            if let Ok(applied) = resize_display_mode(
                &display.windows_name,
                native_mode.0,
                native_mode.1,
                Some(native_mode.2),
            ) {
                return Some(applied);
            }
        }
    }

    None
}

#[cfg(windows)]
fn restore_saved_monitor_modes_impl(monitor_modes: &[SavedMonitorMode]) -> bool {
    let mut any_changed = false;
    for saved in monitor_modes {
        if saved.width == 0 || saved.height == 0 {
            continue;
        }
        let current_win_name = if !saved.monitor_device_path.trim().is_empty() {
            win32_dc::windows_name_for_monitor_path_impl(&saved.monitor_device_path).or_else(|| {
                if saved.windows_name.trim().is_empty() {
                    return None;
                }
                // Only fall back to windows_name if that GDI name isn't currently owned by a
                // different physical monitor (prevents misapplying 4K mode to a 2K monitor).
                match win32_dc::monitor_path_for_windows_name_impl(&saved.windows_name) {
                    Some(other_path)
                        if !other_path.eq_ignore_ascii_case(&saved.monitor_device_path) =>
                    {
                        None
                    }
                    _ => Some(saved.windows_name.clone()),
                }
            })
        } else if !saved.windows_name.trim().is_empty() {
            Some(saved.windows_name.clone())
        } else {
            None
        };

        let Some(win_name) = current_win_name else {
            continue;
        };

        if let Ok(cur) = capture_desktop_mode(&win_name) {
            if mode_already_matches(cur.width, cur.height, cur.fps, saved) {
                continue;
            }
        }

        let desired_fps = (saved.refresh_rate > 0).then_some(saved.refresh_rate);
        if resize_display_mode(&win_name, saved.width, saved.height, desired_fps).is_ok() {
            any_changed = true;
        }
    }
    if any_changed {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    any_changed
}

/// Collects deduplicated (case-insensitive) non-empty hardware monitor paths that should be
/// online before restoring modes, primary monitor, and DPI scales.
pub(crate) fn expected_restore_monitor_paths<'a>(entry: &'a DisplayRecoveryEntry) -> Vec<&'a str> {
    fn push_unique<'a>(out: &mut Vec<&'a str>, raw: &'a str) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !out.iter().any(|e| e.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed);
        }
    }
    let mut expected_paths: Vec<&'a str> = Vec::new();
    if let Some(ref p) = entry.primary_monitor_path {
        push_unique(&mut expected_paths, p);
    }
    for (p, _) in &entry.monitor_scales {
        push_unique(&mut expected_paths, p);
    }
    for m in &entry.monitor_modes {
        push_unique(&mut expected_paths, &m.monitor_device_path);
    }
    expected_paths
}

/// Returns `true` if any currently active physical monitor was NOT present in the
/// pre-stream recovery snapshot (for example, a KVM-switched or sleeping primary
/// monitor reconnected while streaming). In that case, Windows has already restored
/// the user's multi-monitor CCD topology and PiuLink must not overwrite primary with
/// a single-monitor snapshot.
pub(crate) fn has_unexpected_new_physical_monitor(
    active_paths: &[String],
    expected_paths: &[&str],
) -> bool {
    if expected_paths.is_empty() {
        return false;
    }
    active_paths.iter().any(|active| {
        let trimmed = active.trim();
        !trimmed.is_empty()
            && !expected_paths
                .iter()
                .any(|exp| exp.eq_ignore_ascii_case(trimmed))
    })
}

/// Returns `true` when restoring from a `DisplayRecoveryEntry` should tear down / disable
/// the managed virtual display (never tearing down a pre-existing virtual display).
pub(crate) fn should_teardown_vdd_on_journal_restore(entry: &DisplayRecoveryEntry) -> bool {
    if entry.virtual_was_preexisting || entry.vdd_initially_enabled == Some(true) {
        return false;
    }
    entry.vdd_initially_enabled == Some(false)
        || (entry.vdd_initially_enabled.is_none()
            && (entry.virtual_display_active || entry.super_screen_active))
}

/// Returns `true` when `restore_primary_scales_and_windows` should run a late-settle
/// verification pass after Windows PnP / UMDF VDD teardown finishes.
pub(crate) fn should_run_late_settle_pass(entry: &DisplayRecoveryEntry) -> bool {
    entry.primary_monitor_path.is_some()
        || !entry.monitor_scales.is_empty()
        || !entry.monitor_modes.is_empty()
        || !entry.display_scales.is_empty()
        || !entry.physical_displays.is_empty()
}

/// Returns `true` when a virtual display is actually active on the desktop (attached in
/// `displays`), rather than merely having the MttVDD PnP device enabled with 0 active outputs.
pub(crate) fn detect_active_virtual_display(displays: &[CompanionDisplay]) -> bool {
    displays.iter().any(|d| d.is_virtual)
}

/// Restores saved physical monitor modes (resolution + refresh rate), primary monitor,
/// per-monitor DPI scales, and window placements from a `DisplayRecoveryEntry` after
/// physical displays are online.
/// Returns `(restored_window_count, primary_restored)`.
pub fn restore_primary_scales_and_windows(entry: &DisplayRecoveryEntry) -> (usize, bool) {
    #[cfg(windows)]
    {
        let ensure_physical_online = || {
            if entry.virtual_was_preexisting {
                let _ = activate_physical_displays_keeping_virtual();
            } else {
                let _ = restore_available_physical_displays();
            }
        };

        // Wait up to 4.5s for waking DisplayPort / high-refresh monitors (e.g. 4K 160Hz)
        // to reappear in QDC_ONLY_ACTIVE_PATHS after Super Screen / UMDF MttVDD teardown.
        // If a physical monitor wakes up in QDC_ALL_PATHS but Windows leaves it inactive,
        // re-activate physical displays so it actually joins QDC_ONLY_ACTIVE_PATHS.
        let expected_paths = expected_restore_monitor_paths(entry);
        if !expected_paths.is_empty() {
            for attempt in 0..18 {
                let all_online = expected_paths.iter().all(|p| {
                    win32_dc::windows_name_for_monitor_path_impl(p).is_some()
                });
                if all_online {
                    break;
                }
                if win32_dc::has_inactive_available_physical_target_impl()
                    || (attempt > 0 && attempt % 4 == 0)
                {
                    ensure_physical_online();
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }

        // Restore each saved physical monitor's original (width, height, refresh_rate) FIRST,
        // matching by immutable monitor_device_path before windows_name fallback, BEFORE
        // restoring primary monitor and DPI scales.
        if !entry.monitor_modes.is_empty() {
            let _ = restore_saved_monitor_modes_impl(&entry.monitor_modes);
        }

        let apply_primary = || -> bool {
            // If a physical monitor that was offline/asleep/KVM-switched when the stream
            // started has since reconnected, Windows has already loaded the user's saved
            // multi-monitor CCD topology. Never overwrite that primary monitor with a
            // single-monitor snapshot recorded while the real primary was offline.
            if !expected_paths.is_empty() {
                let active_phys = win32_dc::active_physical_monitor_paths_impl();
                if has_unexpected_new_physical_monitor(&active_phys, &expected_paths) {
                    return false;
                }
            }
            if let Some(ref primary_path) = entry.primary_monitor_path {
                for attempt in 0..6 {
                    if let Some(current_win_name) =
                        win32_dc::windows_name_for_monitor_path_impl(primary_path)
                    {
                        if set_primary_by_windows_name_impl(&current_win_name) {
                            std::thread::sleep(std::time::Duration::from_millis(250));
                            return true;
                        }
                    }
                    if attempt < 5 {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
                false
            } else if !entry.physical_displays.is_empty() {
                restore_physical_primary_impl(&entry.physical_displays)
            } else {
                false
            }
        };

        let apply_scales = || {
            if !entry.monitor_scales.is_empty() {
                for (monitor_path, scale) in &entry.monitor_scales {
                    for attempt in 0..6 {
                        if let Some(current_win_name) =
                            win32_dc::windows_name_for_monitor_path_impl(monitor_path)
                        {
                            if set_display_scale(&current_win_name, *scale).unwrap_or(false) {
                                break;
                            }
                        }
                        if attempt < 5 {
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                    }
                }
            } else {
                for (win_name, scale) in &entry.display_scales {
                    for attempt in 0..6 {
                        if set_display_scale(win_name, *scale).unwrap_or(false) {
                            break;
                        }
                        if attempt < 5 {
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                    }
                }
            }
        };

        let mut primary_restored = apply_primary();
        apply_scales();

        // Late-settle verification pass: Windows PnP / UMDF VDD crash recovery often
        // finishes 1~2s after stream teardown and can revert resolution, primary, or DPI scale.
        // Re-verify once after 1.5s and re-apply if anything drifted.
        if should_run_late_settle_pass(entry) {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            if !expected_paths.is_empty()
                && expected_paths
                    .iter()
                    .any(|p| win32_dc::windows_name_for_monitor_path_impl(p).is_none())
                && win32_dc::has_inactive_available_physical_target_impl()
            {
                ensure_physical_online();
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            if !entry.monitor_modes.is_empty() {
                let _ = restore_saved_monitor_modes_impl(&entry.monitor_modes);
            }
            if apply_primary() {
                primary_restored = true;
            }
            apply_scales();
        }

        let restored_windows = restore_windows_impl(&entry.window_placements);
        (restored_windows, primary_restored)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        (0, false)
    }
}

#[cfg(windows)]
fn disable_mttvdd_cleanly(host_fp: Option<&str>) {
    // 1. Prefer SYSTEM-service teardown (`virtual_display_disable`) and wait for PnP
    //    unload to finish before touching MttVDD's named pipe. Sending `SETDISPLAYCOUNT 0`
    //    mid-unload crashes UMDF WUDFHost (Event 10111) and triggers a 5-retry restart loop.
    let via_admin = crate::stream_admin::virtual_display_disable(host_fp).is_ok();
    if via_admin {
        for _ in 0..12 {
            if !has_available_mttvdd_target() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    // 2. Next prefer clean PnP device disable (`pnputil /disable-device`).
    if has_known_physical_display()
        && inspect_vdd(None).enabled
        && has_available_mttvdd_target()
    {
        if set_vdd_enabled(false).is_ok() {
            for _ in 0..8 {
                if !has_available_mttvdd_target() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }
    // 3. Last-resort non-elevated fallback only if the virtual target is still alive.
    if has_available_mttvdd_target() {
        let _ = set_vdd_monitor_count(0);
    }
}

/// Restores saved physical displays, DPI scales, MttVDD state, and window placements
/// from a pending `DisplayRecoveryEntry`. Returns `(restored_window_count, physical_restored)`.
pub fn restore_from_journal_entry(entry: &DisplayRecoveryEntry) -> (usize, bool) {
    #[cfg(windows)]
    {
        let mut physical_restored = restore_available_physical_displays();
        // Wait briefly for sleeping DisplayPort monitors to wake before checking whether a
        // physical display is online (avoids skipping VDD teardown when all physical monitors
        // are waking up from Super Screen).
        if !has_known_physical_display() {
            for _ in 0..12 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                if restore_available_physical_displays() {
                    physical_restored = true;
                }
                if has_known_physical_display() {
                    break;
                }
            }
        }

        if should_teardown_vdd_on_journal_restore(entry) && has_known_physical_display() {
            disable_mttvdd_cleanly(None);
            // Wait for Windows PnP topology reload after disabling MttVDD before restoring primary & DPI scales.
            std::thread::sleep(std::time::Duration::from_millis(600));
            // Ensure no virtual path remains attached to the active desktop if pnputil lacked elevation.
            if enumerate_displays().iter().any(|d| d.is_virtual) {
                if restore_available_physical_displays() {
                    physical_restored = true;
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        } else if physical_restored {
            std::thread::sleep(std::time::Duration::from_millis(350));
        }

        let (restored_windows, primary_restored) = restore_primary_scales_and_windows(entry);
        (restored_windows, physical_restored || primary_restored)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        (0, false)
    }
}

/// Validates a `DisplaySelectionRequest` before mutating topology.
pub fn validate_selection_request(req: &DisplaySelectionRequest) -> Result<()> {
    match (req.width, req.height) {
        (Some(w), Some(h)) => {
            if !(320..=16384).contains(&w) || !(320..=16384).contains(&h) {
                bail!("Invalid display dimensions: {w}x{h}");
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            bail!("width and height must be provided together");
        }
        (None, None) => {}
    }
    if let Some(hz) = req.refresh_rate {
        if !(10..=480).contains(&hz) {
            bail!("Invalid refresh rate: {hz}");
        }
    }
    if let Some(scale) = req.scale_percent {
        if !DPI_SCALE_PERCENTS.contains(&scale) {
            bail!("Unsupported Windows display scale: {scale}");
        }
    }
    Ok(())
}

/// Applies a validated display selection request, recording a recovery journal
/// entry before mutating topology on Windows.
pub fn apply_display_selection(
    req: &DisplaySelectionRequest,
    journal: Option<&DisplayRecoveryJournal>,
) -> Result<DisplaySelectionOutcome> {
    validate_selection_request(req)?;

    let mut displays = enumerate_displays();
    let requested_id = req
        .display_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let wants_managed_vdd = requested_id
        .map(|id| id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID))
        .unwrap_or(false);

    if wants_managed_vdd && req.exclusive_display == Some(false) {
        bail!("invalid_display: managed virtual display requires exclusive mode");
    }

    let vdd_before = inspect_vdd(None);

    // Record recovery journal before mutating topology or enabling MttVDD.
    if let Some(j) = journal {
        if j.load_pending().is_none() {
            let mut physical_displays_sorted: Vec<&CompanionDisplay> =
                displays.iter().filter(|d| !d.is_virtual).collect();
            // Always place the original primary physical monitor first.
            physical_displays_sorted.sort_by_key(|d| !d.is_primary);
            let physical: Vec<String> = physical_displays_sorted
                .iter()
                .map(|d| d.windows_name.clone())
                .collect();
            let placements = capture_window_placements();
            let scales: Vec<(String, u32)> = displays
                .iter()
                .filter(|d| !d.is_virtual && !d.windows_name.is_empty())
                .filter_map(|d| get_display_scale(&d.windows_name).map(|s| (d.windows_name.clone(), s.current_percent)))
                .collect();
            #[cfg(windows)]
            let (primary_monitor_path, monitor_scales) = {
                let primary_win = physical_displays_sorted
                    .iter()
                    .find(|d| d.is_primary)
                    .map(|d| d.windows_name.as_str());
                win32_dc::capture_hardware_monitor_scales_impl(primary_win)
            };
            #[cfg(not(windows))]
            let (primary_monitor_path, monitor_scales): (Option<String>, Vec<(String, u32)>) =
                (None, Vec::new());
            let monitor_modes = capture_physical_monitor_modes(&displays);
            let _ = j.begin_session_with_hardware_details(
                physical,
                wants_managed_vdd || req.enable_virtual_display.unwrap_or(false),
                placements,
                if vdd_before.installed {
                    Some(if wants_managed_vdd {
                        false
                    } else {
                        detect_active_virtual_display(&displays)
                    })
                } else {
                    None
                },
                scales,
                wants_managed_vdd && req.exclusive_display.unwrap_or(false),
                primary_monitor_path,
                monitor_scales,
                monitor_modes,
            );
        }
    }

    // Enable MttVDD if requested or if Super Screen / managed VDD is targeted while disabled.
    if (req.enable_virtual_display == Some(true) || wants_managed_vdd)
        && vdd_before.installed
    {
        let _ = ensure_vdd_curated_settings();
        if let (Some(w), Some(h)) = (req.width, req.height) {
            let _ = ensure_vdd_custom_mode(w, h, req.refresh_rate);
        }
        if !has_available_mttvdd_target() {
            if !vdd_before.enabled {
                let _ = set_vdd_enabled(true);
            } else {
                let _ = set_vdd_monitor_count(1);
            }
            for _ in 0..20 {
                if has_available_mttvdd_target() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
    }

    let mut already_isolated = false;
    if wants_managed_vdd && req.exclusive_display == Some(true) {
        if !activate_exclusive_display("", true)? {
            bail!("Managed virtual display could not be isolated exclusively");
        }
        already_isolated = true;
        displays = enumerate_displays();
    }

    let target = match requested_id {
        Some(id) if id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID) => displays
            .iter()
            .find(|d| {
                d.is_virtual && {
                    let lower = d.name.to_ascii_lowercase();
                    !lower.contains("gameviewer")
                        && !lower.contains("mumu")
                        && (lower.contains("piulink")
                            || lower.contains("mttvdd")
                            || lower.contains("mtt1337")
                            || lower.contains("vdd by mtt")
                            || lower.contains("virtual display"))
                }
            })
            .or_else(|| {
                displays.iter().find(|d| {
                    d.is_virtual
                        && !d.name.to_ascii_lowercase().contains("gameviewer")
                        && !d.name.to_ascii_lowercase().contains("mumu")
                })
            })
            .or_else(|| displays.iter().find(|d| d.is_virtual))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Managed virtual display is not active"))?,
        Some(id) => displays
            .iter()
            .find(|d| d.device_id == id || d.windows_name == id || d.name == id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Requested display '{id}' not found"))?,
        None => displays
            .iter()
            .find(|d| d.is_primary)
            .or_else(|| displays.first())
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No active displays available"))?,
    };

    if !already_isolated && req.exclusive_display == Some(true) && target.device_id != "headless-fallback" {
        if !activate_exclusive_display(&target.windows_name, target.is_virtual)? {
            bail!("Failed to isolate selected display exclusively");
        }
    }

    let applied_mode = apply_windows_mode_if_requested(&target, req)?;
    let applied_scale_percent = if let Some(scale) = req.scale_percent {
        if target.device_id != "headless-fallback" && set_display_scale(&target.windows_name, scale)? {
            Some(scale)
        } else {
            None
        }
    } else {
        None
    };

    let gathered_windows = if req.gather_windows.unwrap_or(false) && !req.exclusive_display.unwrap_or(false) {
        gather_windows_to_primary()
    } else {
        0
    };

    let mut updated = enumerate_displays();
    for d in &mut updated {
        d.is_selected = d.device_id == target.device_id || d.windows_name == target.windows_name;
    }

    Ok(DisplaySelectionOutcome {
        selected_display_id: target.device_id,
        gathered_windows,
        applied_mode,
        applied_scale_percent,
        displays: updated,
    })
}

fn apply_windows_mode_if_requested(
    target: &CompanionDisplay,
    req: &DisplaySelectionRequest,
) -> Result<bool> {
    let (Some(width), Some(height)) = (req.width, req.height) else {
        return Ok(false);
    };
    if !(320..=16384).contains(&width) || !(320..=16384).contains(&height) {
        bail!("Invalid display dimensions: {width}x{height}");
    }
    if let Some(hz) = req.refresh_rate {
        if !(10..=480).contains(&hz) {
            bail!("Invalid refresh rate: {hz}");
        }
    }

    #[cfg(windows)]
    {
        if target.device_id == "headless-fallback" {
            return Ok(false);
        }
        if target.is_virtual {
            let _ = ensure_vdd_custom_mode(width, height, req.refresh_rate);
        }
        return apply_win32_display_mode(
            &target.windows_name,
            width,
            height,
            req.refresh_rate,
            false,
        );
    }
    #[cfg(not(windows))]
    {
        let _ = target;
        Ok(false)
    }
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Captures the current desktop mode and supported modes for a Windows display (`\\.\DISPLAYx`).
pub fn capture_desktop_mode(windows_name: &str) -> Result<DesktopModeSnapshot> {
    #[cfg(windows)]
    {
        use std::collections::BTreeSet;
        use std::mem::size_of;
        use windows_sys::Win32::Graphics::Gdi::{
            EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
        };

        let dev_wide = to_wide_null(windows_name);
        let mut current: DEVMODEW = unsafe { std::mem::zeroed() };
        current.dmSize = size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut current) }
            == 0
        {
            bail!("Display '{windows_name}' has no active desktop mode");
        }
        let cur_fps = if current.dmDisplayFrequency <= 1 {
            60
        } else {
            current.dmDisplayFrequency
        };

        let mut mode_set: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
        if current.dmPelsWidth >= 100
            && current.dmPelsHeight >= 100
            && (30..=480).contains(&cur_fps)
        {
            mode_set.insert((current.dmPelsWidth, current.dmPelsHeight, cur_fps));
        }
        let mut idx = 0u32;
        loop {
            let mut cand: DEVMODEW = unsafe { std::mem::zeroed() };
            cand.dmSize = size_of::<DEVMODEW>() as u16;
            if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), idx, &mut cand) } == 0 {
                break;
            }
            idx += 1;
            if cand.dmBitsPerPel >= 32
                && cand.dmPelsWidth >= 640
                && cand.dmPelsHeight >= 360
                && (30..=480).contains(&cand.dmDisplayFrequency)
            {
                mode_set.insert((cand.dmPelsWidth, cand.dmPelsHeight, cand.dmDisplayFrequency));
            }
        }

        Ok(DesktopModeSnapshot {
            windows_name: windows_name.to_string(),
            width: current.dmPelsWidth,
            height: current.dmPelsHeight,
            fps: cur_fps,
            modes: mode_set.into_iter().collect(),
        })
    }
    #[cfg(not(windows))]
    {
        bail!("capture_desktop_mode is only supported on Windows for {windows_name}")
    }
}

/// Resizes a Windows display (`windows_name`) to `(width, height, refresh_rate)`
/// and returns the actual `(width, height, refresh_rate)` reported by Win32.
pub fn resize_display_mode(
    windows_name: &str,
    width: u32,
    height: u32,
    refresh_rate: Option<u32>,
) -> Result<(u32, u32, u32)> {
    if !(320..=16384).contains(&width) || !(320..=16384).contains(&height) {
        bail!("Invalid display dimensions: {width}x{height}");
    }
    if let Some(hz) = refresh_rate {
        if !(10..=500).contains(&hz) {
            bail!("Invalid refresh rate: {hz}");
        }
    }
    #[cfg(windows)]
    {
        let _ = apply_win32_display_mode(windows_name, width, height, refresh_rate, false)?;
        let dev_wide = to_wide_null(windows_name);
        let mut actual: windows_sys::Win32::Graphics::Gdi::DEVMODEW = unsafe { std::mem::zeroed() };
        actual.dmSize = std::mem::size_of::<windows_sys::Win32::Graphics::Gdi::DEVMODEW>() as u16;
        if unsafe {
            windows_sys::Win32::Graphics::Gdi::EnumDisplaySettingsW(
                dev_wide.as_ptr(),
                windows_sys::Win32::Graphics::Gdi::ENUM_CURRENT_SETTINGS,
                &mut actual,
            )
        } != 0
        {
            let hz = if actual.dmDisplayFrequency <= 1 {
                refresh_rate.unwrap_or(60)
            } else {
                actual.dmDisplayFrequency
            };
            return Ok((actual.dmPelsWidth, actual.dmPelsHeight, hz));
        }
        Ok((width, height, refresh_rate.unwrap_or(60)))
    }
    #[cfg(not(windows))]
    {
        let _ = windows_name;
        Ok((width, height, refresh_rate.unwrap_or(60)))
    }
}

#[cfg(windows)]
fn apply_win32_display_mode(
    windows_name: &str,
    width: u32,
    height: u32,
    refresh_rate: Option<u32>,
    set_primary: bool,
) -> Result<bool> {
    use std::mem::size_of;
    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_NORESET, CDS_SET_PRIMARY, CDS_TEST,
        CDS_UPDATEREGISTRY, DEVMODEW, DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY, DM_PELSHEIGHT,
        DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
    };

    let dev_wide = to_wide_null(windows_name);
    let mut current: DEVMODEW = unsafe { std::mem::zeroed() };
    current.dmSize = size_of::<DEVMODEW>() as u16;
    if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut current) } == 0
    {
        return Ok(false);
    }

    let target_hz = refresh_rate.unwrap_or_else(|| {
        if current.dmDisplayFrequency <= 1 {
            60
        } else {
            current.dmDisplayFrequency
        }
    });

    if !set_primary
        && current.dmPelsWidth == width
        && current.dmPelsHeight == height
        && current.dmDisplayFrequency == target_hz
        && current.dmBitsPerPel >= 32
    {
        return Ok(true);
    }

    // Enumerate supported modes first so drivers accept exact hardware/virtual timings.
    let mut candidates: Vec<DEVMODEW> = Vec::new();
    let mut index: u32 = 0;
    loop {
        let mut cand: DEVMODEW = unsafe { std::mem::zeroed() };
        cand.dmSize = size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), index, &mut cand) } == 0 {
            break;
        }
        index += 1;
        if cand.dmPelsWidth == width && cand.dmPelsHeight == height && cand.dmBitsPerPel >= 32 {
            candidates.push(cand);
        }
    }

    let dm = if !candidates.is_empty() {
        candidates.sort_by_key(|c| {
            let hz = if c.dmDisplayFrequency <= 1 {
                60
            } else {
                c.dmDisplayFrequency
            };
            let diff = (hz as i64 - target_hz as i64).abs();
            (diff, std::cmp::Reverse(hz))
        });
        candidates[0]
    } else {
        let mut fallback = current;
        fallback.dmPelsWidth = width;
        fallback.dmPelsHeight = height;
        fallback.dmFields |= DM_PELSWIDTH | DM_PELSHEIGHT;
        if let Some(hz) = refresh_rate {
            fallback.dmDisplayFrequency = hz;
            fallback.dmFields |= DM_DISPLAYFREQUENCY;
        }
        fallback
    };

    let test_res = unsafe {
        ChangeDisplaySettingsExW(
            dev_wide.as_ptr(),
            &dm,
            std::ptr::null_mut(),
            CDS_TEST,
            std::ptr::null(),
        )
    };
    if test_res != DISP_CHANGE_SUCCESSFUL {
        bail!("ChangeDisplaySettingsExW test failed with code {test_res}");
    }

    if set_primary {
        let flags = CDS_UPDATEREGISTRY | CDS_NORESET | CDS_SET_PRIMARY;
        let res = unsafe {
            ChangeDisplaySettingsExW(
                dev_wide.as_ptr(),
                &dm,
                std::ptr::null_mut(),
                flags,
                std::ptr::null(),
            )
        };
        if res != DISP_CHANGE_SUCCESSFUL {
            bail!("ChangeDisplaySettingsExW stage failed with code {res}");
        }
        let commit = unsafe {
            ChangeDisplaySettingsExW(
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if commit != DISP_CHANGE_SUCCESSFUL {
            bail!("ChangeDisplaySettingsExW commit failed with code {commit}");
        }
    } else {
        let commit = unsafe {
            ChangeDisplaySettingsExW(
                dev_wide.as_ptr(),
                &dm,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if commit != DISP_CHANGE_SUCCESSFUL {
            bail!("ChangeDisplaySettingsExW temporary apply failed with code {commit}");
        }
    }

    // Confirm mode settled (up to 10x100ms, 1Hz tolerance), rolling back to `current` on failure.
    let expected_hz = if dm.dmDisplayFrequency <= 1 {
        target_hz
    } else {
        dm.dmDisplayFrequency
    };
    let mut confirmed = false;
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let mut check: DEVMODEW = unsafe { std::mem::zeroed() };
        check.dmSize = size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut check) }
            != 0
        {
            let actual_hz = if check.dmDisplayFrequency <= 1 {
                60
            } else {
                check.dmDisplayFrequency
            };
            if check.dmPelsWidth == width
                && check.dmPelsHeight == height
                && (actual_hz as i64 - expected_hz as i64).abs() <= 1
            {
                confirmed = true;
                break;
            }
        }
    }
    if !confirmed {
        unsafe {
            let _ = ChangeDisplaySettingsExW(
                dev_wide.as_ptr(),
                &current,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            );
        }
        bail!("Display mode {width}x{height}@{expected_hz}Hz did not confirm; rolled back");
    }
    Ok(true)
}

#[cfg(windows)]
fn set_primary_by_windows_name_impl(target_win_name: &str) -> bool {
    win32_dc::set_primary_by_windows_name_impl(target_win_name)
}

#[cfg(windows)]
fn restore_physical_primary_impl(physical_displays: &[String]) -> bool {
    let Some(first) = physical_displays.first() else {
        return false;
    };
    set_primary_by_windows_name_impl(first)
}

#[cfg(windows)]
fn capture_windows_impl() -> Vec<WindowPlacementRecord> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsIconic,
        IsWindowVisible,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return 1;
        }
        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return 1;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        if rect.right - rect.left <= 0 || rect.bottom - rect.top <= 0 {
            return 1;
        }
        let mut buf = vec![0u16; (title_len as usize) + 1];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        let title = if copied > 0 {
            String::from_utf16_lossy(&buf[..copied as usize])
        } else {
            String::new()
        };
        if title.trim().is_empty() {
            return 1;
        }
        let out = &mut *(lparam as *mut Vec<WindowPlacementRecord>);
        out.push(WindowPlacementRecord {
            hwnd: hwnd as usize as u64,
            title,
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        });
        1
    }

    let mut records = Vec::new();
    unsafe {
        EnumWindows(Some(enum_proc), &mut records as *mut _ as LPARAM);
    }
    records
}

#[cfg(windows)]
fn gather_windows_impl() -> usize {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetSystemMetrics, GetWindowRect, GetWindowTextLengthW, IsIconic,
        IsWindowVisible, SetWindowPos, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOSIZE,
        SWP_NOZORDER,
    };

    struct GatherCtx {
        screen_w: i32,
        screen_h: i32,
        moved: usize,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || GetWindowTextLengthW(hwnd) <= 0 {
            return 1;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0 || h <= 0 {
            return 1;
        }
        let ctx = &mut *(lparam as *mut GatherCtx);
        let cx = rect.left + w / 2;
        let cy = rect.top + h / 2;
        if cx < 0 || cx >= ctx.screen_w || cy < 0 || cy >= ctx.screen_h {
            let new_x = 40.min((ctx.screen_w - w).max(0));
            let new_y = 40.min((ctx.screen_h - h).max(0));
            if SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                new_x,
                new_y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            ) != 0
            {
                ctx.moved += 1;
            }
        }
        1
    }

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);
    let mut ctx = GatherCtx {
        screen_w,
        screen_h,
        moved: 0,
    };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut _ as LPARAM);
    }
    ctx.moved
}

#[cfg(windows)]
fn restore_windows_impl(records: &[WindowPlacementRecord]) -> usize {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsWindow, IsWindowVisible, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
    };

    let mut restored = 0usize;
    for rec in records {
        let hwnd = rec.hwnd as usize as HWND;
        let w = rec.right - rec.left;
        let h = rec.bottom - rec.top;
        if w <= 0 || h <= 0 {
            continue;
        }
        unsafe {
            if IsWindow(hwnd) != 0
                && IsWindowVisible(hwnd) != 0
                && SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    rec.left,
                    rec.top,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                ) != 0
            {
                restored += 1;
            }
        }
    }
    restored
}

// ---------------------------------------------------------------------------
// Win32 DisplayConfig FFI, DPI Scaling, Exclusive Topology & Super Screen
// ---------------------------------------------------------------------------

/// Queries the current Windows DPI scale (`DisplayConfigGetDeviceInfo`) for `windows_name`.
pub fn get_display_scale(windows_name: &str) -> Option<DisplayScaleInfo> {
    if windows_name.trim().is_empty() || windows_name.eq_ignore_ascii_case("Unattached display") {
        return None;
    }
    #[cfg(windows)]
    {
        win32_dc::get_display_scale_impl(windows_name)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Applies a standard Windows DPI scale (`scale_percent` in `DPI_SCALE_PERCENTS`)
/// to an active display (`windows_name`) via Win32 `DisplayConfigSetDeviceInfo` (`Type = -4`).
pub fn set_display_scale(windows_name: &str, scale_percent: u32) -> Result<bool> {
    if !DPI_SCALE_PERCENTS.contains(&scale_percent) {
        bail!("Unsupported Windows display scale: {scale_percent}");
    }
    if windows_name.trim().is_empty() || windows_name.eq_ignore_ascii_case("Unattached display") {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        win32_dc::set_display_scale_impl(windows_name, scale_percent)
    }
    #[cfg(not(windows))]
    {
        Ok(false)
    }
}

/// Returns `true` if any available DisplayConfig target is a virtual display.
pub fn has_available_virtual_target() -> bool {
    #[cfg(windows)]
    {
        win32_dc::has_available_virtual_target_impl()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns `true` if any active DisplayConfig path is a known physical display.
pub fn has_known_physical_display() -> bool {
    #[cfg(windows)]
    {
        win32_dc::has_known_physical_display_impl()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Restores available physical displays via `SetDisplayConfig` so the local user
/// is never left on a black screen.
pub fn has_available_mttvdd_target() -> bool {
    #[cfg(windows)]
    {
        win32_dc::has_available_mttvdd_target_impl()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn restore_available_physical_displays() -> bool {
    #[cfg(windows)]
    {
        win32_dc::restore_available_physical_displays_impl()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Activates all available physical displays via `SetDisplayConfig` WHILE keeping
/// currently active virtual display path(s) attached so active DXGI capture never
/// drops before `live_switch_capture` migrates to the physical output.
pub fn activate_physical_displays_keeping_virtual() -> bool {
    #[cfg(windows)]
    {
        win32_dc::activate_physical_displays_keeping_virtual_impl()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Resolves an immutable hardware `monitor_device_path` to its current Windows GDI
/// display name (`\\.\DISPLAYx`).
pub fn windows_name_for_monitor_path(monitor_path: &str) -> Option<String> {
    #[cfg(windows)]
    {
        win32_dc::windows_name_for_monitor_path_impl(monitor_path)
    }
    #[cfg(not(windows))]
    {
        let _ = monitor_path;
        None
    }
}

/// Picks the best active physical display target from `displays`, NEVER returning a virtual display.
pub fn select_physical_target(
    displays: &[CompanionDisplay],
    target_physical_id: Option<&str>,
    preferred_primary_windows_name: Option<&str>,
    saved_physical_names: &[String],
) -> Option<CompanionDisplay> {
    let physical: Vec<&CompanionDisplay> = displays.iter().filter(|d| !d.is_virtual).collect();
    if physical.is_empty() {
        return None;
    }

    if let Some(id) = target_physical_id.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = physical.iter().find(|d| {
            d.device_id.eq_ignore_ascii_case(id)
                || d.windows_name.eq_ignore_ascii_case(id)
                || d.name.eq_ignore_ascii_case(id)
                || d.session_output_key
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(id))
        }) {
            return Some((*found).clone());
        }
    }

    if let Some(primary_win) = preferred_primary_windows_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(found) = physical
            .iter()
            .find(|d| d.windows_name.eq_ignore_ascii_case(primary_win))
        {
            return Some((*found).clone());
        }
    }

    for saved_name in saved_physical_names {
        if let Some(found) = physical
            .iter()
            .find(|d| d.windows_name.eq_ignore_ascii_case(saved_name))
        {
            return Some((*found).clone());
        }
    }

    physical
        .iter()
        .find(|d| d.is_primary)
        .or_else(|| physical.first())
        .map(|d| (*d).clone())
}

/// Returns `(windows_name, output_key)` pairs for all active DisplayConfig paths.
pub fn active_session_output_keys() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        win32_dc::active_session_output_keys_impl()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Filters `active_items` to exclude the display matching `target_windows_name`,
/// refusing if the target is not found or is the last remaining active display.
pub fn plan_disable_display<T, F>(
    active_items: Vec<T>,
    target_windows_name: &str,
    mut windows_name_of: F,
) -> Result<Vec<T>>
where
    F: FnMut(&T) -> String,
{
    let target = target_windows_name.trim();
    if target.is_empty() {
        bail!("output_unavailable: display name is empty");
    }
    let mut matched = false;
    let mut remaining = Vec::with_capacity(active_items.len());
    for item in active_items {
        if windows_name_of(&item).eq_ignore_ascii_case(target) {
            matched = true;
        } else {
            remaining.push(item);
        }
    }
    if !matched {
        bail!("output_unavailable: display '{target}' is not active");
    }
    if remaining.is_empty() {
        bail!("output_protected: cannot disable the last remaining active display");
    }
    Ok(remaining)
}

/// Disables *only* the specified display (`windows_name`) via `SetDisplayConfig`,
/// keeping all other active displays enabled and refusing to disable the last
/// remaining active display.
pub fn disable_display(windows_name: &str) -> Result<bool> {
    if windows_name.trim().is_empty() {
        bail!("output_unavailable: display name is empty");
    }
    #[cfg(windows)]
    {
        win32_dc::disable_display_impl(windows_name)
    }
    #[cfg(not(windows))]
    {
        let _ = windows_name;
        Ok(false)
    }
}

/// Activates *only* the specified display (`windows_name`) via `SetDisplayConfig`,
/// detaching all other monitors from the desktop.
pub fn activate_exclusive_display(windows_name: &str, virtual_only: bool) -> Result<bool> {
    #[cfg(windows)]
    {
        win32_dc::activate_exclusive_display_impl(windows_name, virtual_only)
    }
    #[cfg(not(windows))]
    {
        let _ = (windows_name, virtual_only);
        Ok(false)
    }
}

/// Returns `true` if exiting Super Screen should tear down / disable the virtual display.
/// If a virtual display was already active before Super Screen was entered (`virtual_was_preexisting`),
/// it MUST be preserved on exit.
pub fn should_teardown_virtual_on_super_screen_exit(
    virtual_was_preexisting: bool,
    pending_journal: Option<&DisplayRecoveryEntry>,
) -> bool {
    if virtual_was_preexisting {
        return false;
    }
    if let Some(entry) = pending_journal {
        if entry.virtual_was_preexisting || entry.vdd_initially_enabled == Some(true) {
            return false;
        }
    }
    true
}

/// Enters Super Screen (exclusive virtual display mode):
/// 1. Saves baseline desktop topology, window placements, scales & initial MttVDD state to `journal`.
/// 2. Ensures curated + custom resolution in `vdd_settings.xml` and enables MttVDD if needed.
/// 3. Activates the virtual display exclusively via `SetDisplayConfig`.
/// 4. Applies optional `(width, height, fps)` and `scale_percent`.
pub fn enter_super_screen(
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    scale_percent: Option<u32>,
    journal: Option<&DisplayRecoveryJournal>,
) -> Result<SuperScreenOutcome> {
    enter_super_screen_with_preexisting(width, height, fps, scale_percent, journal, None)
}

/// Same as [`enter_super_screen`], with an optional pre-captured `virtual_was_preexisting` flag
/// measured before the caller enabled any virtual display.
pub fn enter_super_screen_with_preexisting(
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    scale_percent: Option<u32>,
    journal: Option<&DisplayRecoveryJournal>,
    virtual_was_preexisting_override: Option<bool>,
) -> Result<SuperScreenOutcome> {
    if let (Some(w), Some(h)) = (width, height) {
        if !(320..=16384).contains(&w) || !(320..=16384).contains(&h) {
            bail!("Invalid Super Screen dimensions: {w}x{h}");
        }
    }
    if let Some(hz) = fps {
        if !(10..=480).contains(&hz) {
            bail!("Invalid Super Screen refresh rate: {hz}");
        }
    }
    if let Some(scale) = scale_percent {
        if !DPI_SCALE_PERCENTS.contains(&scale) {
            bail!("Unsupported Windows display scale: {scale}");
        }
    }

    let displays_before = enumerate_displays();
    let vdd_before = inspect_vdd(None);
    let virtual_was_preexisting = virtual_was_preexisting_override
        .unwrap_or_else(|| detect_active_virtual_display(&displays_before));

    if let Some(j) = journal {
        if j.load_pending().is_none() {
            let mut physical_displays_sorted: Vec<&CompanionDisplay> =
                displays_before.iter().filter(|d| !d.is_virtual).collect();
            physical_displays_sorted.sort_by_key(|d| !d.is_primary);
            let physical: Vec<String> = physical_displays_sorted
                .iter()
                .map(|d| d.windows_name.clone())
                .collect();
            let placements = capture_window_placements();
            let scales: Vec<(String, u32)> = displays_before
                .iter()
                .filter(|d| !d.is_virtual && !d.windows_name.is_empty())
                .filter_map(|d| get_display_scale(&d.windows_name).map(|s| (d.windows_name.clone(), s.current_percent)))
                .collect();
            #[cfg(windows)]
            let (primary_monitor_path, monitor_scales) = {
                let primary_win = physical_displays_sorted
                    .iter()
                    .find(|d| d.is_primary)
                    .map(|d| d.windows_name.as_str());
                win32_dc::capture_hardware_monitor_scales_impl(primary_win)
            };
            #[cfg(not(windows))]
            let (primary_monitor_path, monitor_scales): (Option<String>, Vec<(String, u32)>) =
                (None, Vec::new());
            let monitor_modes = capture_physical_monitor_modes(&displays_before);
            let _ = j.begin_session_with_hardware_details(
                physical,
                true,
                placements,
                if vdd_before.installed || virtual_was_preexisting {
                    Some(virtual_was_preexisting)
                } else {
                    None
                },
                scales,
                true,
                primary_monitor_path,
                monitor_scales,
                monitor_modes,
            );
        }
    }

    let _ = ensure_vdd_curated_settings();
    if let (Some(w), Some(h)) = (width, height) {
        let _ = ensure_vdd_custom_mode(w, h, fps);
    }

    if vdd_before.installed && !has_available_mttvdd_target() {
        if !vdd_before.enabled {
            set_vdd_enabled(true)?;
        } else {
            let _ = set_vdd_monitor_count(1);
        }
        for _ in 0..12 {
            if has_available_virtual_target() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }

    if !activate_exclusive_display("", true)? {
        bail!("output_unavailable: failed to isolate Super Screen virtual display exclusively");
    }

    let displays_isolated = enumerate_displays();
    let virt = displays_isolated
        .iter()
        .find(|d| {
            d.is_virtual && {
                let lower = d.name.to_ascii_lowercase();
                !lower.contains("gameviewer")
                    && !lower.contains("mumu")
                    && (lower.contains("piulink")
                        || lower.contains("mttvdd")
                        || lower.contains("mtt1337")
                        || lower.contains("vdd by mtt")
                        || lower.contains("virtual display driver")
                        || lower.contains("virtual display"))
            }
        })
        .or_else(|| {
            displays_isolated.iter().find(|d| {
                d.is_virtual
                    && !d.name.to_ascii_lowercase().contains("gameviewer")
                    && !d.name.to_ascii_lowercase().contains("mumu")
            })
        })
        .or_else(|| displays_isolated.iter().find(|d| d.is_virtual))
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("output_unavailable: no virtual display available for Super Screen"))?;

    let (actual_w, actual_h, actual_fps) = if let (Some(w), Some(h)) = (width, height) {
        resize_display_mode(&virt.windows_name, w, h, fps)
            .unwrap_or((virt.width, virt.height, fps.unwrap_or(virt.refresh_rate)))
    } else {
        (virt.width, virt.height, virt.refresh_rate)
    };

    if let Some(scale) = scale_percent {
        let _ = set_display_scale(&virt.windows_name, scale);
    }

    let mut updated = enumerate_displays();
    for d in &mut updated {
        d.is_selected = d.device_id == virt.device_id || d.windows_name == virt.windows_name;
    }

    Ok(SuperScreenOutcome {
        active_display_id: virt.device_id,
        windows_name: virt.windows_name,
        width: actual_w,
        height: actual_h,
        fps: actual_fps,
        displays: updated,
    })
}

/// Step 1 of zero-disconnect physical return:
/// 1. Activates available physical display(s) WHILE keeping the virtual display alive so
///    active DXGI capture does not break before `live_switch_capture` runs.
/// 2. Picks the target physical display (never a virtual display!).
/// 3. Optionally applies `(width, height, fps)` to the target physical display.
pub fn prepare_physical_return(
    target_physical_id: Option<&str>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    journal: Option<&DisplayRecoveryJournal>,
) -> Result<SuperScreenOutcome> {
    let pending = journal.and_then(|j| j.load_pending());
    let _ = activate_physical_displays_keeping_virtual();

    let mut displays = enumerate_displays();
    if !displays.iter().any(|d| !d.is_virtual) {
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            displays = enumerate_displays();
            if displays.iter().any(|d| !d.is_virtual) {
                break;
            }
        }
    }

    let preferred_primary_win = pending
        .as_ref()
        .and_then(|e| e.primary_monitor_path.as_deref())
        .and_then(windows_name_for_monitor_path);
    let saved_names: &[String] = pending
        .as_ref()
        .map(|e| e.physical_displays.as_slice())
        .unwrap_or(&[]);

    let target = select_physical_target(
        &displays,
        target_physical_id,
        preferred_primary_win.as_deref(),
        saved_names,
    )
    .ok_or_else(|| anyhow::anyhow!("output_restore_pending: no physical display restored"))?;

    let (actual_w, actual_h, actual_fps) = if let (Some(w), Some(h)) = (width, height) {
        resize_display_mode(&target.windows_name, w, h, fps)
            .ok()
            .or_else(|| ensure_physical_display_not_undersized(&target, w, h, fps))
            .unwrap_or((target.width, target.height, target.refresh_rate))
    } else if let Some(saved_mode) = pending.as_ref().and_then(|e| {
        e.monitor_modes.iter().find(|m| {
            (!m.monitor_device_path.trim().is_empty()
                && windows_name_for_monitor_path(&m.monitor_device_path)
                    .is_some_and(|wn| wn.eq_ignore_ascii_case(&target.windows_name)))
                || (m.monitor_device_path.trim().is_empty()
                    && m.windows_name.eq_ignore_ascii_case(&target.windows_name))
        })
    }) {
        if !mode_already_matches(target.width, target.height, target.refresh_rate, saved_mode)
            && saved_mode.width > 0
            && saved_mode.height > 0
        {
            resize_display_mode(
                &target.windows_name,
                saved_mode.width,
                saved_mode.height,
                (saved_mode.refresh_rate > 0).then_some(saved_mode.refresh_rate),
            )
            .unwrap_or((target.width, target.height, target.refresh_rate))
        } else {
            (target.width, target.height, target.refresh_rate)
        }
    } else {
        (target.width, target.height, target.refresh_rate)
    };

    let mut updated = enumerate_displays();
    for d in &mut updated {
        d.is_selected = d.device_id == target.device_id || d.windows_name == target.windows_name;
    }

    Ok(SuperScreenOutcome {
        active_display_id: target.device_id,
        windows_name: target.windows_name,
        width: actual_w,
        height: actual_h,
        fps: actual_fps,
        displays: updated,
    })
}

/// Step 3a of zero-disconnect physical return:
/// Detaches virtual display paths from CCD and disables MttVDD (via `stream_admin`,
/// `MTTVirtualDisplayPipe` `SETDISPLAYCOUNT 0` without UAC, or `pnputil`), ONLY when at
/// least one physical display is confirmed active.
pub fn teardown_virtual_display(host_fp: Option<&str>) -> bool {
    #[cfg(windows)]
    {
        if !has_known_physical_display() && !enumerate_displays().iter().any(|d| !d.is_virtual) {
            return false;
        }
        // Remove virtual path(s) from CCD topology while keeping all physical displays active.
        let _ = restore_available_physical_displays();
        disable_mttvdd_cleanly(host_fp);
        std::thread::sleep(std::time::Duration::from_millis(350));
        if enumerate_displays().iter().any(|d| d.is_virtual) {
            let _ = restore_available_physical_displays();
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        !has_available_mttvdd_target()
            || !enumerate_displays().iter().any(|d| d.is_virtual)
    }
    #[cfg(not(windows))]
    {
        let _ = host_fp;
        true
    }
}

/// Snapshots the current physical display topology (modes, primary hardware path, DPI scales,
/// and window placements) into `journal` if no pending recovery entry exists yet.
/// Used before enabling a virtual extension display (`extend-virtual`) so closing it later
/// restores exact physical resolutions (e.g. 4K) and DPI scales.
pub fn snapshot_physical_recovery_if_missing(journal: Option<&DisplayRecoveryJournal>) {
    let Some(j) = journal else {
        return;
    };
    if j.load_pending().is_some() {
        return;
    }
    let displays_before = enumerate_displays();
    let vdd_before = inspect_vdd(None);
    let mut physical_displays_sorted: Vec<_> = displays_before
        .iter()
        .filter(|d| !d.is_virtual)
        .collect();
    physical_displays_sorted.sort_by_key(|d| !d.is_primary);
    let physical: Vec<String> = physical_displays_sorted
        .iter()
        .map(|d| d.windows_name.clone())
        .collect();
    if physical.is_empty() {
        return;
    }
    let placements = capture_window_placements();
    let scales: Vec<(String, u32)> = displays_before
        .iter()
        .filter(|d| !d.is_virtual && !d.windows_name.is_empty())
        .filter_map(|d| {
            get_display_scale(&d.windows_name).map(|s| (d.windows_name.clone(), s.current_percent))
        })
        .collect();
    #[cfg(windows)]
    let (primary_monitor_path, monitor_scales) = {
        let primary_win = physical_displays_sorted
            .iter()
            .find(|d| d.is_primary)
            .map(|d| d.windows_name.as_str());
        win32_dc::capture_hardware_monitor_scales_impl(primary_win)
    };
    #[cfg(not(windows))]
    let (primary_monitor_path, monitor_scales): (Option<String>, Vec<(String, u32)>) =
        (None, Vec::new());
    let monitor_modes = capture_physical_monitor_modes(&displays_before);
    let _ = j.begin_session_with_hardware_details(
        physical,
        false,
        placements,
        if vdd_before.installed {
            Some(false)
        } else {
            None
        },
        scales,
        true,
        primary_monitor_path,
        monitor_scales,
        monitor_modes,
    );
}

/// Step 3 of zero-disconnect physical return (called ONLY AFTER `live_switch_capture` succeeds):
/// Detaches/disables the virtual display if `teardown_virtual` is true, restores saved primary
/// monitor + DPI scales + window placements from `pending`, and clears `journal`.
pub fn finalize_physical_return(
    host_fp: Option<&str>,
    teardown_virtual: bool,
    pending: Option<&DisplayRecoveryEntry>,
    journal: Option<&DisplayRecoveryJournal>,
) {
    if teardown_virtual {
        let _ = teardown_virtual_display(host_fp);
        // Allow Windows PnP/CCD to finish settling after virtual display removal before
        // restoring saved physical resolutions, primary monitor, and DPI scales.
        std::thread::sleep(std::time::Duration::from_millis(350));
    }
    if let Some(entry) = pending {
        let _ = restore_primary_scales_and_windows(entry);
        // Re-verify saved physical monitor modes once after PnP settle in case Windows
        // applied a cached lower-resolution CCD mode (e.g. 1920x1080 on a 4K display) late.
        #[cfg(windows)]
        if teardown_virtual && !entry.monitor_modes.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let _ = restore_saved_monitor_modes_impl(&entry.monitor_modes);
        }
        if let Some(j) = journal {
            let _ = j.clear();
        }
    }
}

/// Exits Super Screen (non-streaming / standalone path):
/// 1. Restores physical display topology via `SetDisplayConfig`.
/// 2. Disables MttVDD if `journal` recorded `vdd_initially_enabled == Some(false)` and a physical display is active.
/// 3. Restores saved DPI scales and window placements, and clears the journal.
/// 4. Optionally applies `(width, height, fps)` to the restored physical display.
pub fn exit_super_screen(
    target_physical_id: Option<&str>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    journal: Option<&DisplayRecoveryJournal>,
) -> Result<SuperScreenOutcome> {
    let pending = journal.and_then(|j| j.load_pending());

    if let Some(entry) = &pending {
        let _ = restore_from_journal_entry(entry);
        if let Some(j) = journal {
            let _ = j.clear();
        }
    } else {
        let _ = restore_available_physical_displays();
    }

    let displays = enumerate_displays();
    let preferred_primary_win = pending
        .as_ref()
        .and_then(|e| e.primary_monitor_path.as_deref())
        .and_then(windows_name_for_monitor_path);
    let saved_names: &[String] = pending
        .as_ref()
        .map(|e| e.physical_displays.as_slice())
        .unwrap_or(&[]);

    let target = select_physical_target(
        &displays,
        target_physical_id,
        preferred_primary_win.as_deref(),
        saved_names,
    )
    .ok_or_else(|| anyhow::anyhow!("output_restore_pending: no physical display restored"))?;

    let (actual_w, actual_h, actual_fps) = if let (Some(w), Some(h)) = (width, height) {
        resize_display_mode(&target.windows_name, w, h, fps)
            .ok()
            .or_else(|| ensure_physical_display_not_undersized(&target, w, h, fps))
            .unwrap_or((target.width, target.height, target.refresh_rate))
    } else if let Some(saved_mode) = pending.as_ref().and_then(|e| {
        e.monitor_modes.iter().find(|m| {
            (!m.monitor_device_path.trim().is_empty()
                && windows_name_for_monitor_path(&m.monitor_device_path)
                    .is_some_and(|wn| wn.eq_ignore_ascii_case(&target.windows_name)))
                || (m.monitor_device_path.trim().is_empty()
                    && m.windows_name.eq_ignore_ascii_case(&target.windows_name))
        })
    }) {
        if !mode_already_matches(target.width, target.height, target.refresh_rate, saved_mode)
            && saved_mode.width > 0
            && saved_mode.height > 0
        {
            resize_display_mode(
                &target.windows_name,
                saved_mode.width,
                saved_mode.height,
                (saved_mode.refresh_rate > 0).then_some(saved_mode.refresh_rate),
            )
            .unwrap_or((target.width, target.height, target.refresh_rate))
        } else {
            (target.width, target.height, target.refresh_rate)
        }
    } else {
        (target.width, target.height, target.refresh_rate)
    };

    let mut updated = enumerate_displays();
    for d in &mut updated {
        d.is_selected = d.device_id == target.device_id || d.windows_name == target.windows_name;
    }

    Ok(SuperScreenOutcome {
        active_display_id: target.device_id,
        windows_name: target.windows_name,
        width: actual_w,
        height: actual_h,
        fps: actual_fps,
        displays: updated,
    })
}

#[cfg(windows)]
mod win32_dc {
    use super::*;
    use std::mem::size_of;

    const QDC_ALL_PATHS: u32 = 1;
    const QDC_ONLY_ACTIVE_PATHS: u32 = 2;
    const DISPLAYCONFIG_PATH_ACTIVE: u32 = 1;
    const DISPLAYCONFIG_PATH_MODE_IDX_INVALID: u32 = u32::MAX;
    const DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE: u32 = 1;

    const SDC_USE_SUPPLIED_DISPLAY_CONFIG: u32 = 0x20;
    const SDC_VALIDATE: u32 = 0x40;
    const SDC_APPLY: u32 = 0x80;
    const SDC_NO_OPTIMIZATION: u32 = 0x100;
    const SDC_SAVE_TO_DATABASE: u32 = 0x200;
    const SDC_ALLOW_CHANGES: u32 = 0x400;
    const SDC_FORCE_MODE_ENUMERATION: u32 = 0x1000;

    const DEVICE_INFO_GET_SOURCE_NAME: u32 = 1;
    const DEVICE_INFO_GET_TARGET_NAME: u32 = 2;
    const DEVICE_INFO_GET_ADAPTER_NAME: u32 = 4;
    const DEVICE_INFO_GET_DPI_SCALE: i32 = -3;
    const DEVICE_INFO_SET_DPI_SCALE: i32 = -4;

    #[repr(C)]
    #[derive(Clone, Copy, Default, PartialEq, Eq)]
    struct Luid {
        low_part: u32,
        high_part: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PathSourceInfo {
        adapter_id: Luid,
        id: u32,
        mode_info_idx: u32,
        status_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PathTargetInfo {
        adapter_id: Luid,
        id: u32,
        mode_info_idx: u32,
        output_technology: u32,
        rotation: u32,
        scaling: u32,
        refresh_num: u32,
        refresh_den: u32,
        scan_line_ordering: u32,
        target_available: i32,
        status_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PathInfo {
        source: PathSourceInfo,
        target: PathTargetInfo,
        flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct ModeInfo {
        info_type: u32,
        id: u32,
        adapter_id: Luid,
        pub(super) data: [u64; 6],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DeviceHeader {
        info_type: u32,
        size: u32,
        adapter_id: Luid,
        id: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DpiDeviceHeader {
        info_type: i32,
        size: u32,
        adapter_id: Luid,
        id: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DpiScaleGet {
        header: DpiDeviceHeader,
        min_relative: i32,
        cur_relative: i32,
        max_relative: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct DpiScaleSet {
        header: DpiDeviceHeader,
        scale_relative: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SourceNamePacket {
        header: DeviceHeader,
        view_gdi_device_name: [u16; 32],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct TargetNamePacket {
        header: DeviceHeader,
        flags: u32,
        output_technology: u32,
        edid_mfg_id: u16,
        edid_prod_code_id: u16,
        connector_instance: u32,
        monitor_friendly_device_name: [u16; 64],
        monitor_device_path: [u16; 128],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct AdapterNamePacket {
        header: DeviceHeader,
        adapter_device_path: [u16; 128],
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetDisplayConfigBufferSizes(
            flags: u32,
            num_path_array_elements: *mut u32,
            num_mode_info_array_elements: *mut u32,
        ) -> i32;
        fn QueryDisplayConfig(
            flags: u32,
            num_path_array_elements: *mut u32,
            path_array: *mut PathInfo,
            num_mode_info_array_elements: *mut u32,
            mode_info_array: *mut ModeInfo,
            current_topology_id: *mut u32,
        ) -> i32;
        fn SetDisplayConfig(
            num_path_array_elements: u32,
            path_array: *const PathInfo,
            num_mode_info_array_elements: u32,
            mode_info_array: *const ModeInfo,
            flags: u32,
        ) -> i32;
        fn DisplayConfigGetDeviceInfo(request_packet: *mut u8) -> i32;
        fn DisplayConfigSetDeviceInfo(set_packet: *const u8) -> i32;
    }

    fn utf16_slice_to_string(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len]).trim().to_string()
    }

    fn read_topology(flags: u32) -> Option<(Vec<PathInfo>, Vec<ModeInfo>)> {
        let mut num_paths: u32 = 0;
        let mut num_modes: u32 = 0;
        if unsafe { GetDisplayConfigBufferSizes(flags, &mut num_paths, &mut num_modes) } != 0 {
            return None;
        }
        let mut paths: Vec<PathInfo> = unsafe { vec![std::mem::zeroed(); num_paths as usize] };
        let mut modes: Vec<ModeInfo> = unsafe { vec![std::mem::zeroed(); num_modes as usize] };
        let rc = unsafe {
            QueryDisplayConfig(
                flags,
                &mut num_paths,
                paths.as_mut_ptr(),
                &mut num_modes,
                modes.as_mut_ptr(),
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            return None;
        }
        paths.truncate(num_paths as usize);
        modes.truncate(num_modes as usize);
        Some((paths, modes))
    }

    fn get_source_name(path: &PathInfo) -> String {
        let mut pkt: SourceNamePacket = unsafe { std::mem::zeroed() };
        pkt.header = DeviceHeader {
            info_type: DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<SourceNamePacket>() as u32,
            adapter_id: path.source.adapter_id,
            id: path.source.id,
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
            return String::new();
        }
        utf16_slice_to_string(&pkt.view_gdi_device_name)
    }

    fn get_target_names(path: &PathInfo) -> (String, String) {
        let mut pkt: TargetNamePacket = unsafe { std::mem::zeroed() };
        pkt.header = DeviceHeader {
            info_type: DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<TargetNamePacket>() as u32,
            adapter_id: path.target.adapter_id,
            id: path.target.id,
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
            return (String::new(), String::new());
        }
        (
            utf16_slice_to_string(&pkt.monitor_friendly_device_name),
            utf16_slice_to_string(&pkt.monitor_device_path),
        )
    }

    fn get_adapter_device_path(adapter: Luid) -> String {
        let mut pkt: AdapterNamePacket = unsafe { std::mem::zeroed() };
        pkt.header = DeviceHeader {
            info_type: DEVICE_INFO_GET_ADAPTER_NAME,
            size: size_of::<AdapterNamePacket>() as u32,
            adapter_id: adapter,
            id: 0,
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
            return String::new();
        }
        utf16_slice_to_string(&pkt.adapter_device_path)
    }

    fn is_mttvdd_path(path: &PathInfo) -> bool {
        let (friendly, dev_path) = get_target_names(path);
        let combined = format!(
            "{} {}",
            friendly.to_ascii_lowercase(),
            dev_path.to_ascii_lowercase(),
        );
        combined.contains("mttvdd")
            || combined.contains("mtt1337")
            || combined.contains("vdd by mtt")
            || combined.contains("piulink virtual display")
    }

    pub fn has_available_mttvdd_target_impl() -> bool {
        let Some((paths, _)) = read_topology(QDC_ALL_PATHS) else {
            return false;
        };
        paths
            .iter()
            .any(|p| p.target.target_available != 0 && is_mttvdd_path(p))
    }

    fn is_virtual_path(path: &PathInfo) -> bool {
        let (friendly, dev_path) = get_target_names(path);
        let adapter_path = get_adapter_device_path(path.target.adapter_id);
        let combined = format!(
            "{} {} {}",
            friendly.to_ascii_lowercase(),
            dev_path.to_ascii_lowercase(),
            adapter_path.to_ascii_lowercase()
        );
        combined.contains("mttvdd")
            || combined.contains("mtt1337")
            || combined.contains("vdd by mtt")
            || combined.contains("virtual")
            || combined.contains("idd")
            || combined.contains("indirect display")
            || combined.contains("parsec")
    }

    fn is_known_physical_path(path: &PathInfo) -> bool {
        let (_, dev_path) = get_target_names(path);
        !dev_path.trim().is_empty() && !is_virtual_path(path)
    }

    pub fn capture_hardware_monitor_scales_impl(
        primary_windows_name: Option<&str>,
    ) -> (Option<String>, Vec<(String, u32)>) {
        let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            return (None, Vec::new());
        };
        let mut primary_path = None;
        let mut scales = Vec::new();
        for p in paths {
            if !is_known_physical_path(&p) {
                continue;
            }
            let win_name = get_source_name(&p);
            let (_, dev_path) = get_target_names(&p);
            if win_name.is_empty() || dev_path.is_empty() {
                continue;
            }
            if primary_windows_name.is_some_and(|pw| pw.eq_ignore_ascii_case(&win_name)) {
                primary_path = Some(dev_path.clone());
            }
            if let Some(info) = get_display_scale_impl(&win_name) {
                if !scales.iter().any(|(existing, _): &(String, u32)| {
                    existing.eq_ignore_ascii_case(&dev_path)
                }) {
                    scales.push((dev_path, info.current_percent));
                }
            }
        }
        (primary_path, scales)
    }

    pub fn capture_hardware_monitor_modes_impl(
        displays: &[CompanionDisplay],
    ) -> Vec<SavedMonitorMode> {
        let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            return Vec::new();
        };
        let mut modes: Vec<SavedMonitorMode> = Vec::new();
        for p in paths {
            if !is_known_physical_path(&p) {
                continue;
            }
            let win_name = get_source_name(&p);
            let (_, dev_path) = get_target_names(&p);
            if win_name.is_empty() || dev_path.is_empty() {
                continue;
            }
            if modes
                .iter()
                .any(|existing| existing.monitor_device_path.eq_ignore_ascii_case(&dev_path))
            {
                continue;
            }
            let resolved = displays
                .iter()
                .find(|d| {
                    !d.is_virtual
                        && d.windows_name.eq_ignore_ascii_case(&win_name)
                        && d.width > 0
                        && d.height > 0
                })
                .map(|d| (d.width, d.height, d.refresh_rate))
                .or_else(|| {
                    capture_desktop_mode(&win_name)
                        .ok()
                        .map(|s| (s.width, s.height, s.fps))
                });
            if let Some((width, height, refresh_rate)) = resolved {
                if width > 0 && height > 0 {
                    modes.push(SavedMonitorMode {
                        monitor_device_path: dev_path,
                        windows_name: win_name,
                        width,
                        height,
                        refresh_rate,
                    });
                }
            }
        }
        modes
    }

    pub fn monitor_path_for_windows_name_impl(windows_name: &str) -> Option<String> {
        let (paths, _) = read_topology(QDC_ONLY_ACTIVE_PATHS)?;
        for p in paths {
            if get_source_name(&p).eq_ignore_ascii_case(windows_name) {
                let (_, dev_path) = get_target_names(&p);
                if !dev_path.is_empty() {
                    return Some(dev_path);
                }
            }
        }
        None
    }

    pub fn windows_name_for_monitor_path_impl(monitor_path: &str) -> Option<String> {
        let (paths, _) = read_topology(QDC_ONLY_ACTIVE_PATHS)?;
        for p in paths {
            let (_, dev_path) = get_target_names(&p);
            if dev_path.eq_ignore_ascii_case(monitor_path) {
                let win_name = get_source_name(&p);
                if !win_name.is_empty() {
                    return Some(win_name);
                }
            }
        }
        None
    }

    pub fn get_display_scale_impl(windows_name: &str) -> Option<DisplayScaleInfo> {
        let (paths, _) = read_topology(QDC_ONLY_ACTIVE_PATHS)?;
        let path = paths
            .into_iter()
            .find(|p| get_source_name(p).eq_ignore_ascii_case(windows_name))?;
        let mut pkt = DpiScaleGet {
            header: DpiDeviceHeader {
                info_type: DEVICE_INFO_GET_DPI_SCALE,
                size: size_of::<DpiScaleGet>() as u32,
                adapter_id: path.source.adapter_id,
                id: path.source.id,
            },
            min_relative: 0,
            cur_relative: 0,
            max_relative: 0,
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut pkt as *mut _ as *mut u8) } != 0 {
            return None;
        }
        Some(compute_dpi_scale_info(
            pkt.min_relative,
            pkt.cur_relative,
            pkt.max_relative,
        ))
    }

    pub fn set_display_scale_impl(windows_name: &str, scale_percent: u32) -> Result<bool> {
        let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            return Ok(false);
        };
        let Some(path) = paths
            .into_iter()
            .find(|p| get_source_name(p).eq_ignore_ascii_case(windows_name))
        else {
            return Ok(false);
        };
        let Some(current) = get_display_scale_impl(windows_name) else {
            return Ok(false);
        };
        if !current.supported_percents.contains(&scale_percent) {
            bail!("This display does not support {scale_percent}% scale");
        }
        if current.current_percent == scale_percent {
            return Ok(true);
        }
        let selected_idx = DPI_SCALE_PERCENTS
            .iter()
            .position(|&p| p == scale_percent)
            .ok_or_else(|| anyhow::anyhow!("Unsupported scale {scale_percent}"))? as i32;
        let rec_idx = DPI_SCALE_PERCENTS
            .iter()
            .position(|&p| p == current.recommended_percent)
            .ok_or_else(|| anyhow::anyhow!("Unknown recommended scale"))? as i32;

        let pkt = DpiScaleSet {
            header: DpiDeviceHeader {
                info_type: DEVICE_INFO_SET_DPI_SCALE,
                size: size_of::<DpiScaleSet>() as u32,
                adapter_id: path.source.adapter_id,
                id: path.source.id,
            },
            scale_relative: selected_idx - rec_idx,
        };
        let rc = unsafe { DisplayConfigSetDeviceInfo(&pkt as *const _ as *const u8) };
        if rc != 0 {
            bail!("DisplayConfigSetDeviceInfo failed with Win32 error {rc}");
        }
        for _ in 0..10 {
            if let Some(check) = get_display_scale_impl(windows_name) {
                if check.current_percent == scale_percent {
                    return Ok(true);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(false)
    }

    pub fn has_available_virtual_target_impl() -> bool {
        let Some((paths, _)) = read_topology(QDC_ALL_PATHS) else {
            return false;
        };
        paths
            .iter()
            .any(|p| p.target.target_available != 0 && is_virtual_path(p))
    }

    pub fn has_known_physical_display_impl() -> bool {
        let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            return false;
        };
        paths.iter().any(is_known_physical_path)
    }

    pub fn active_session_output_keys_impl() -> Vec<(String, String)> {
        let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            return Vec::new();
        };
        paths
            .iter()
            .filter_map(|p| {
                let src = get_source_name(p);
                let (_, dev_path) = get_target_names(p);
                if src.is_empty() || dev_path.is_empty() {
                    None
                } else {
                    Some((src, output_key(&dev_path)))
                }
            })
            .collect()
    }

    pub fn disable_display_impl(windows_name: &str) -> Result<bool> {
        let Some((active_paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            bail!("output_unavailable: failed to query active display topology");
        };
        let mut remaining =
            plan_disable_display(active_paths, windows_name, |p| get_source_name(p))?;
        for path in &mut remaining {
            path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
            path.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            path.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        }
        let val = unsafe {
            SetDisplayConfig(
                remaining.len() as u32,
                remaining.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
            )
        };
        if val != 0 {
            bail!("SetDisplayConfig validate failed with error {val}");
        }
        let app = unsafe {
            SetDisplayConfig(
                remaining.len() as u32,
                remaining.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES,
            )
        };
        if app != 0 {
            bail!("SetDisplayConfig apply failed with error {app}");
        }
        Ok(true)
    }

    pub fn activate_exclusive_display_impl(
        windows_name: &str,
        virtual_only: bool,
    ) -> Result<bool> {
        let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
            return Ok(false);
        };
        let mut candidates: Vec<PathInfo> = all_paths
            .iter()
            .filter(|p| {
                p.target.target_available != 0
                    && get_source_name(p).eq_ignore_ascii_case(windows_name)
                    && (!virtual_only || is_virtual_path(p))
            })
            .cloned()
            .collect();
        if candidates.is_empty() && virtual_only {
            candidates = all_paths
                .iter()
                .filter(|p| p.target.target_available != 0 && is_mttvdd_path(p))
                .cloned()
                .collect();
            if candidates.is_empty() {
                candidates = all_paths
                    .into_iter()
                    .filter(|p| p.target.target_available != 0 && is_virtual_path(p))
                    .collect();
            }
        }
        if candidates.is_empty() {
            return Ok(false);
        }

        let mut last_val_err = None;
        for mut path in candidates {
            path.flags |= DISPLAYCONFIG_PATH_ACTIVE;
            path.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            path.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;

            let route = [path];
            let val = unsafe {
                SetDisplayConfig(
                    1,
                    route.as_ptr(),
                    0,
                    std::ptr::null(),
                    SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
                )
            };
            if val != 0 {
                last_val_err = Some(val);
                continue;
            }
            let app = unsafe {
                SetDisplayConfig(
                    1,
                    route.as_ptr(),
                    0,
                    std::ptr::null(),
                    SDC_USE_SUPPLIED_DISPLAY_CONFIG
                        | SDC_APPLY
                        | SDC_ALLOW_CHANGES
                        | SDC_FORCE_MODE_ENUMERATION,
                )
            };
            if app != 0 {
                bail!("SetDisplayConfig apply failed with error {app}");
            }
            return Ok(true);
        }
        if let Some(err) = last_val_err {
            bail!("SetDisplayConfig validate failed with error {err}");
        }
        Ok(false)
    }

    pub(super) fn source_mode_position(m: &ModeInfo) -> (i32, i32) {
        let x = (m.data[1] >> 32) as u32 as i32;
        let y = (m.data[2] & 0xFFFF_FFFF) as u32 as i32;
        (x, y)
    }

    pub(super) fn set_source_mode_position(m: &mut ModeInfo, x: i32, y: i32) {
        m.data[1] = (m.data[1] & 0x0000_0000_FFFF_FFFF) | ((x as u32 as u64) << 32);
        m.data[2] = (m.data[2] & 0xFFFF_FFFF_0000_0000) | (y as u32 as u64);
    }

    pub(super) fn shift_source_mode_positions(modes: &mut [ModeInfo], ox: i32, oy: i32) {
        for m in modes.iter_mut() {
            if m.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
                let (x, y) = source_mode_position(m);
                set_source_mode_position(m, x.wrapping_sub(ox), y.wrapping_sub(oy));
            }
        }
    }

    pub fn set_primary_by_windows_name_impl(target_win_name: &str) -> bool {
        let Some((paths, mut modes)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            return false;
        };
        let Some(target_path) = paths
            .iter()
            .find(|p| get_source_name(p).eq_ignore_ascii_case(target_win_name))
        else {
            return false;
        };
        let source_mode = if target_path.source.mode_info_idx != DISPLAYCONFIG_PATH_MODE_IDX_INVALID
        {
            modes
                .get(target_path.source.mode_info_idx as usize)
                .filter(|m| m.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE)
        } else {
            None
        }
        .or_else(|| {
            modes.iter().find(|m| {
                m.info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                    && m.adapter_id == target_path.source.adapter_id
                    && m.id == target_path.source.id
            })
        });
        let Some(target_mode) = source_mode else {
            return false;
        };
        let (ox, oy) = source_mode_position(target_mode);
        if ox == 0 && oy == 0 {
            return true;
        }
        shift_source_mode_positions(&mut modes, ox, oy);
        // Never pass SDC_SAVE_TO_DATABASE here: stream recovery must restore runtime
        // topology without overwriting the user's permanent Windows CCD database.
        let rc = unsafe {
            SetDisplayConfig(
                paths.len() as u32,
                paths.as_ptr(),
                modes.len() as u32,
                modes.as_ptr(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_APPLY | SDC_ALLOW_CHANGES,
            )
        };
        rc == 0
    }

    pub fn active_physical_monitor_paths_impl() -> Vec<String> {
        let Some((paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for p in paths {
            if !is_known_physical_path(&p) {
                continue;
            }
            let (_, dev_path) = get_target_names(&p);
            if !dev_path.is_empty()
                && !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&dev_path))
            {
                out.push(dev_path);
            }
        }
        out
    }

    pub fn has_inactive_available_physical_target_impl() -> bool {
        let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
            return false;
        };
        let active_target_paths: Vec<String> = read_topology(QDC_ONLY_ACTIVE_PATHS)
            .map(|(paths, _)| {
                paths
                    .iter()
                    .map(|p| get_target_names(p).1)
                    .filter(|s| !s.trim().is_empty())
                    .collect()
            })
            .unwrap_or_default();
        all_paths.iter().any(|p| {
            if p.target.target_available == 0 || !is_known_physical_path(p) {
                return false;
            }
            let (_, dev_path) = get_target_names(p);
            !dev_path.trim().is_empty()
                && !active_target_paths
                    .iter()
                    .any(|active| active.eq_ignore_ascii_case(&dev_path))
        })
    }

    pub fn restore_available_physical_displays_impl() -> bool {
        let active_paths = read_topology(QDC_ONLY_ACTIVE_PATHS)
            .map(|(paths, _)| paths)
            .unwrap_or_default();
        let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
            return false;
        };
        let physical: Vec<PathInfo> = all_paths
            .into_iter()
            .filter(|p| p.target.target_available != 0 && is_known_physical_path(p))
            .collect();
        if physical.is_empty() {
            return false;
        }

        // If no virtual display is active and every available physical display is
        // already active in QDC_ONLY_ACTIVE_PATHS, return immediately without
        // calling SetDisplayConfig (avoiding unnecessary topology resets/flashes).
        if !active_paths.is_empty() && active_paths.iter().all(|p| !is_virtual_path(p)) {
            let active_target_paths: Vec<String> = active_paths
                .iter()
                .map(|p| get_target_names(p).1)
                .filter(|s| !s.trim().is_empty())
                .collect();
            let all_physical_active = physical.iter().all(|p| {
                let (_, dev_path) = get_target_names(p);
                active_target_paths
                    .iter()
                    .any(|active| active.eq_ignore_ascii_case(&dev_path))
            });
            if all_physical_active {
                return true;
            }
        }

        // Group by target device path, preferring already-active routes and unique sources.
        let mut route: Vec<PathInfo> = Vec::new();
        let mut seen_targets: Vec<String> = Vec::new();
        let mut used_sources: Vec<(u32, i32, u32)> = Vec::new();
        for mut p in physical {
            let (_, dev_path) = get_target_names(&p);
            if seen_targets.iter().any(|t| t.eq_ignore_ascii_case(&dev_path)) {
                continue;
            }
            let src_key = (p.source.adapter_id.low_part, p.source.adapter_id.high_part, p.source.id);
            if used_sources.contains(&src_key) {
                continue;
            }
            seen_targets.push(dev_path);
            used_sources.push(src_key);
            p.flags |= DISPLAYCONFIG_PATH_ACTIVE;
            p.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            p.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            route.push(p);
        }

        if route.is_empty() {
            return false;
        }
        let val = unsafe {
            SetDisplayConfig(
                route.len() as u32,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
            )
        };
        if val == 0 {
            let app = unsafe {
                SetDisplayConfig(
                    route.len() as u32,
                    route.as_ptr(),
                    0,
                    std::ptr::null(),
                    SDC_USE_SUPPLIED_DISPLAY_CONFIG
                        | SDC_APPLY
                        | SDC_NO_OPTIMIZATION
                        | SDC_ALLOW_CHANGES,
                )
            };
            if app == 0 {
                if let Some((actual_paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) {
                    if !actual_paths.is_empty()
                        && actual_paths.iter().any(is_known_physical_path)
                        && actual_paths.iter().all(|p| !is_virtual_path(p))
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Activates all available physical displays WHILE preserving currently active
    /// virtual display path(s), so DXGI capture on the virtual output stays alive
    /// until `live_switch_capture` switches to the physical display.
    pub fn activate_physical_displays_keeping_virtual_impl() -> bool {
        let active_paths = read_topology(QDC_ONLY_ACTIVE_PATHS)
            .map(|(paths, _)| paths)
            .unwrap_or_default();
        let Some((all_paths, _)) = read_topology(QDC_ALL_PATHS) else {
            return false;
        };
        let physical: Vec<PathInfo> = all_paths
            .into_iter()
            .filter(|p| p.target.target_available != 0 && is_known_physical_path(p))
            .collect();
        if physical.is_empty() {
            return false;
        }

        // If every available physical display is already active, no topology change needed.
        let active_target_paths: Vec<String> = active_paths
            .iter()
            .map(|p| get_target_names(p).1)
            .filter(|s| !s.trim().is_empty())
            .collect();
        let all_physical_active = physical.iter().all(|p| {
            let (_, dev_path) = get_target_names(p);
            active_target_paths
                .iter()
                .any(|active| active.eq_ignore_ascii_case(&dev_path))
        });
        if all_physical_active && active_paths.iter().any(is_known_physical_path) {
            return true;
        }

        // Build a combined route: keep active virtual display(s) + activate all available physical displays.
        let mut route: Vec<PathInfo> = Vec::new();
        let mut seen_targets: Vec<String> = Vec::new();
        let mut used_sources: Vec<(u32, i32, u32)> = Vec::new();

        let mut push_path = |mut p: PathInfo| {
            let (_, dev_path) = get_target_names(&p);
            if !dev_path.is_empty()
                && seen_targets
                    .iter()
                    .any(|t| t.eq_ignore_ascii_case(&dev_path))
            {
                return;
            }
            let src_key = (
                p.source.adapter_id.low_part,
                p.source.adapter_id.high_part,
                p.source.id,
            );
            if used_sources.contains(&src_key) {
                return;
            }
            if !dev_path.is_empty() {
                seen_targets.push(dev_path);
            }
            used_sources.push(src_key);
            p.flags |= DISPLAYCONFIG_PATH_ACTIVE;
            p.source.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            p.target.mode_info_idx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            route.push(p);
        };

        // 1. Keep currently active virtual paths alive so DXGI capture never drops mid-switch.
        for p in active_paths.iter().copied().filter(is_virtual_path) {
            push_path(p);
        }
        // 2. Keep already-active physical paths first.
        for p in active_paths.iter().copied().filter(is_known_physical_path) {
            push_path(p);
        }
        // 3. Add all other available physical paths.
        for p in physical {
            push_path(p);
        }

        if route.is_empty() {
            return false;
        }
        let val = unsafe {
            SetDisplayConfig(
                route.len() as u32,
                route.as_ptr(),
                0,
                std::ptr::null(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_VALIDATE | SDC_ALLOW_CHANGES,
            )
        };
        if val == 0 {
            let app = unsafe {
                SetDisplayConfig(
                    route.len() as u32,
                    route.as_ptr(),
                    0,
                    std::ptr::null(),
                    SDC_USE_SUPPLIED_DISPLAY_CONFIG
                        | SDC_APPLY
                        | SDC_NO_OPTIMIZATION
                        | SDC_ALLOW_CHANGES,
                )
            };
            if app == 0 {
                for attempt in 0..15 {
                    if attempt > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    if let Some((actual_paths, _)) = read_topology(QDC_ONLY_ACTIVE_PATHS) {
                        if actual_paths.iter().any(is_known_physical_path) {
                            return true;
                        }
                    }
                }
            }
        }
        // Fallback if combined virtual+physical topology was rejected by driver.
        restore_available_physical_displays_impl()
    }

    #[cfg(test)]
    pub(super) fn make_test_mode(info_type: u32, x: i32, y: i32) -> ModeInfo {
        let mut m = ModeInfo {
            info_type,
            id: 0,
            adapter_id: Luid::default(),
            data: [0x1122_3344_5566_7788, 0x0000_0000_AABB_CCDD, 0xEEFF_0011_0000_0000, 0, 0, 0],
        };
        if info_type == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE {
            set_source_mode_position(&mut m, x, y);
        }
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_request_deserializes_aliases_and_validates() {
        let json = r#"{
            "deviceId": "2be77985-808d-4ab4-8d1a-4428aa45642c",
            "exclusive": true,
            "width": 2560,
            "height": 1600,
            "fps": 120,
            "gatherWindows": false,
            "scalePercent": 150,
            "enableVirtualDisplay": true
        }"#;
        let req: DisplaySelectionRequest = serde_json::from_str(json).unwrap();
        assert_eq!(
            req.display_id.as_deref(),
            Some("2be77985-808d-4ab4-8d1a-4428aa45642c")
        );
        assert_eq!(req.exclusive_display, Some(true));
        assert_eq!(req.width, Some(2560));
        assert_eq!(req.height, Some(1600));
        assert_eq!(req.refresh_rate, Some(120));
        assert_eq!(req.gather_windows, Some(false));
        assert_eq!(req.scale_percent, Some(150));
        assert_eq!(req.enable_virtual_display, Some(true));
        validate_selection_request(&req).unwrap();

        // Unpaired width/height fails validation.
        let bad_pair = DisplaySelectionRequest {
            width: Some(1920),
            ..Default::default()
        };
        assert!(validate_selection_request(&bad_pair).is_err());

        // Unsupported DPI scale fails validation.
        let bad_scale = DisplaySelectionRequest {
            scale_percent: Some(133),
            ..Default::default()
        };
        assert!(validate_selection_request(&bad_scale).is_err());

        // Managed virtual display cannot be selected with exclusive=false.
        let bad_managed = DisplaySelectionRequest {
            display_id: Some(MANAGED_VIRTUAL_DISPLAY_ID.to_string()),
            exclusive_display: Some(false),
            ..Default::default()
        };
        assert!(apply_display_selection(&bad_managed, None).is_err());
    }

    #[test]
    fn dpi_scale_relative_math_matches_windows_display_config() {
        // Suppose recommended = 150% (index 2 => min_relative = -2), current = 200% (cur_relative = +2), max = 300% (max_relative = +5)
        let info = compute_dpi_scale_info(-2, 2, 5);
        assert_eq!(info.recommended_percent, 150);
        assert_eq!(info.current_percent, 200);
        assert_eq!(
            info.supported_percents,
            vec![100, 125, 150, 175, 200, 225, 250, 300]
        );
    }

    #[test]
    fn closest_refresh_mode_and_output_key_match_csharp_contract() {
        let candidates = vec![(1920, 1080, 60), (1920, 1080, 120), (1920, 1080, 144)];
        assert_eq!(
            select_closest_refresh_mode(&candidates, 120),
            Some((1920, 1080, 120))
        );
        assert_eq!(
            select_closest_refresh_mode(&candidates, 100),
            Some((1920, 1080, 120))
        );
        assert_eq!(
            select_closest_refresh_mode(&candidates, 90),
            Some((1920, 1080, 60))
        );

        let k1 = output_key(r"\\?\display#mttvdd#1");
        let k2 = output_key(r"\\?\DISPLAY#MTTVDD#1");
        assert_eq!(k1.len(), 64);
        assert_eq!(k1, k2);
        assert!(k1.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_lowercase()));
    }

    #[test]
    fn plan_disable_display_removes_only_target_and_protects_last_active_display() {
        let dual = vec![
            r"\\.\DISPLAY1".to_string(),
            r"\\.\DISPLAY2".to_string(),
        ];
        let remaining = plan_disable_display(dual, r"\\.\display2", |s| s.clone()).unwrap();
        assert_eq!(remaining, vec![r"\\.\DISPLAY1".to_string()]);

        let triple = vec![
            r"\\.\DISPLAY1".to_string(),
            r"\\.\DISPLAY2".to_string(),
            r"\\.\DISPLAY3".to_string(),
        ];
        let remaining = plan_disable_display(triple, r"\\.\DISPLAY2", |s| s.clone()).unwrap();
        assert_eq!(
            remaining,
            vec![r"\\.\DISPLAY1".to_string(), r"\\.\DISPLAY3".to_string()]
        );

        // Must refuse to disable the last remaining active display.
        let single = vec![r"\\.\DISPLAY1".to_string()];
        let err = plan_disable_display(single, r"\\.\DISPLAY1", |s| s.clone())
            .unwrap_err()
            .to_string();
        assert!(err.contains("output_protected"), "unexpected error: {err}");

        // Must refuse when the target display is not active.
        let dual2 = vec![
            r"\\.\DISPLAY1".to_string(),
            r"\\.\DISPLAY2".to_string(),
        ];
        let err = plan_disable_display(dual2, r"\\.\DISPLAY9", |s| s.clone())
            .unwrap_err()
            .to_string();
        assert!(err.contains("output_unavailable"), "unexpected error: {err}");
    }

    #[cfg(windows)]
    #[test]
    fn ccd_source_mode_position_shift_preserves_other_fields_and_negative_coords() {
        let mut modes = vec![
            win32_dc::make_test_mode(1, 0, 0),
            win32_dc::make_test_mode(2, 999, 999),
            win32_dc::make_test_mode(1, 2560, -360),
        ];
        let target_before = modes[1].data;
        let (ox, oy) = win32_dc::source_mode_position(&modes[2]);
        assert_eq!((ox, oy), (2560, -360));

        win32_dc::shift_source_mode_positions(&mut modes, ox, oy);
        assert_eq!(win32_dc::source_mode_position(&modes[0]), (-2560, 360));
        assert_eq!(win32_dc::source_mode_position(&modes[2]), (0, 0));
        // Non-source mode (info_type == 2) must be untouched.
        assert_eq!(modes[1].data, target_before);
        // Adjacent 32-bit halves in data[1] low and data[2] high must be untouched.
        assert_eq!(modes[0].data[1] & 0xFFFF_FFFF, 0xAABB_CCDD);
        assert_eq!(modes[0].data[2] >> 32, 0xEEFF_0011);
        assert_eq!(modes[2].data[1] & 0xFFFF_FFFF, 0xAABB_CCDD);
        assert_eq!(modes[2].data[2] >> 32, 0xEEFF_0011);
    }

    #[test]
    fn super_screen_exit_preserves_preexisting_virtual_display() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-super-screen-preexisting-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Pre-existing virtual display recorded in journal -> must NOT tear down on exit.
        let journal_pre = DisplayRecoveryJournal::new(dir.join("preexisting.json"));
        let entry_pre = journal_pre
            .begin_session_with_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                vec![],
                Some(true),
                vec![],
                true,
            )
            .unwrap();
        assert!(entry_pre.virtual_was_preexisting);
        let reloaded_pre = journal_pre.load_pending().unwrap();
        assert!(reloaded_pre.virtual_was_preexisting);
        assert!(!should_teardown_virtual_on_super_screen_exit(
            true,
            Some(&reloaded_pre),
        ));
        // Even if in-memory flag was lost (e.g. host restart), journal preserves it.
        assert!(!should_teardown_virtual_on_super_screen_exit(
            false,
            Some(&reloaded_pre),
        ));

        // 2. Virtual display was NOT pre-existing -> exit should tear down temporary VDD.
        let journal_temp = DisplayRecoveryJournal::new(dir.join("temporary.json"));
        let entry_temp = journal_temp
            .begin_session_with_details(
                vec![r"\\.\DISPLAY1".to_string()],
                true,
                vec![],
                Some(false),
                vec![],
                true,
            )
            .unwrap();
        assert!(!entry_temp.virtual_was_preexisting);
        assert!(should_teardown_virtual_on_super_screen_exit(
            false,
            Some(&entry_temp),
        ));
        // In-memory preexisting flag alone also protects against teardown.
        assert!(!should_teardown_virtual_on_super_screen_exit(true, None));
        // No preexisting flag and no journal -> teardown allowed.
        assert!(should_teardown_virtual_on_super_screen_exit(false, None));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn select_physical_target_never_returns_virtual_and_respects_priority() {
        let make_disp = |id: &str, win: &str, primary: bool, is_virtual: bool| CompanionDisplay {
            capture_index: 0,
            device_id: id.to_string(),
            name: format!("Display {id}"),
            windows_name: win.to_string(),
            session_output_key: None,
            width: 3840,
            height: 2160,
            refresh_rate: 60,
            is_primary: primary,
            is_selected: false,
            is_virtual,
            bounds: None,
            modes: vec![],
            scale_percent: None,
            scale_options: vec![],
        };

        // 1. Only virtual display present -> MUST return None (never fall back to virtual).
        let virtual_only = vec![make_disp("vdd-1", r"\\.\DISPLAY3", true, true)];
        assert!(select_physical_target(&virtual_only, None, None, &[]).is_none());
        assert!(select_physical_target(&virtual_only, Some("vdd-1"), None, &[]).is_none());

        // 2. Virtual primary + 2 physical displays -> picks saved primary hardware path first.
        let mixed = vec![
            make_disp("vdd-1", r"\\.\DISPLAY3", true, true),
            make_disp("phys-2k", r"\\.\DISPLAY2", false, false),
            make_disp("phys-4k", r"\\.\DISPLAY1", false, false),
        ];
        let picked = select_physical_target(
            &mixed,
            None,
            Some(r"\\.\DISPLAY1"),
            &[r"\\.\DISPLAY2".to_string()],
        )
        .unwrap();
        assert_eq!(picked.device_id, "phys-4k");
        assert!(!picked.is_virtual);

        // 3. Explicit target ID overrides saved primary, but ignores virtual IDs.
        let explicit = select_physical_target(
            &mixed,
            Some("phys-2k"),
            Some(r"\\.\DISPLAY1"),
            &[r"\\.\DISPLAY1".to_string()],
        )
        .unwrap();
        assert_eq!(explicit.device_id, "phys-2k");

        let ignored_virtual = select_physical_target(
            &mixed,
            Some("vdd-1"),
            Some(r"\\.\DISPLAY1"),
            &[],
        )
        .unwrap();
        assert_eq!(ignored_virtual.device_id, "phys-4k");
    }

    #[test]
    fn undersized_physical_display_detection_prevents_upscaling() {
        let make_disp = |w: u32, h: u32, hz: u32, is_virtual: bool| CompanionDisplay {
            capture_index: 0,
            device_id: "phys-4k".to_string(),
            name: "4K Monitor".to_string(),
            windows_name: r"\\.\DISPLAY1".to_string(),
            session_output_key: None,
            width: w,
            height: h,
            refresh_rate: hz,
            is_primary: true,
            is_selected: false,
            is_virtual,
            bounds: None,
            modes: vec![],
            scale_percent: None,
            scale_options: vec![],
        };

        let modes_with_2k_and_4k = vec![
            (1920, 1080, 60),
            (2560, 1440, 60),
            (2560, 1440, 144),
            (3840, 2160, 60),
            (3840, 2160, 144),
        ];

        // 1. Virtual display -> never touched by physical upscale-prevention helper.
        let virt = make_disp(1920, 1080, 60, true);
        assert_eq!(
            plan_undersized_physical_display_mode(&virt, 2560, 1440, Some(60), &modes_with_2k_and_4k),
            None
        );

        // 2. Physical 4K monitor already at 3840x2160 -> no resize needed for 2560x1440 stream.
        let phys_4k = make_disp(3840, 2160, 144, false);
        assert_eq!(
            plan_undersized_physical_display_mode(&phys_4k, 2560, 1440, Some(60), &modes_with_2k_and_4k),
            None
        );

        // 3. Physical 4K monitor stuck at 1920x1080, client requests 2560x1440@60 -> picks exact 2560x1440@60.
        let stuck_1080p = make_disp(1920, 1080, 60, false);
        assert_eq!(
            plan_undersized_physical_display_mode(
                &stuck_1080p,
                2560,
                1440,
                Some(60),
                &modes_with_2k_and_4k
            ),
            Some((2560, 1440, 60))
        );

        // 4. Physical 4K monitor stuck at 1920x1080, EDID lacks exact 2560x1440 -> falls back to highest native 3840x2160.
        let modes_no_2k = vec![(1920, 1080, 60), (3840, 2160, 60), (3840, 2160, 144)];
        assert_eq!(
            plan_undersized_physical_display_mode(&stuck_1080p, 2560, 1440, Some(120), &modes_no_2k),
            Some((3840, 2160, 144))
        );

        // 5. Native 1080p monitor already at its max 1920x1080 -> returns None (cannot go higher).
        let modes_1080p_only = vec![(1280, 720, 60), (1920, 1080, 60)];
        assert_eq!(
            plan_undersized_physical_display_mode(
                &stuck_1080p,
                2560,
                1440,
                Some(60),
                &modes_1080p_only
            ),
            None
        );

        // 6. Zero dimensions -> None.
        assert_eq!(
            plan_undersized_physical_display_mode(&stuck_1080p, 0, 1440, Some(60), &modes_with_2k_and_4k),
            None
        );
    }

    #[test]
    fn saved_monitor_mode_matching_respects_resolution_and_refresh_tolerance() {
        let saved = SavedMonitorMode {
            monitor_device_path: r"\\?\DISPLAY#DELA1B2#4&1234".to_string(),
            windows_name: r"\\.\DISPLAY1".to_string(),
            width: 3840,
            height: 2160,
            refresh_rate: 60,
        };
        assert!(mode_already_matches(3840, 2160, 60, &saved));
        assert!(mode_already_matches(3840, 2160, 59, &saved));
        assert!(!mode_already_matches(3840, 2160, 144, &saved));
        assert!(!mode_already_matches(1920, 1080, 60, &saved));

        let any_hz = SavedMonitorMode {
            refresh_rate: 0,
            ..saved
        };
        assert!(mode_already_matches(3840, 2160, 144, &any_hz));
    }

    #[test]
    fn restore_helpers_cover_monitor_modes_vdd_teardown_and_late_settle() {
        let base_entry = DisplayRecoveryEntry {
            session_id: uuid::Uuid::new_v4(),
            started_at: "2026-12-14T00:00:00Z".to_string(),
            physical_displays: vec![],
            virtual_display_active: false,
            window_placements: vec![],
            vdd_initially_enabled: None,
            display_scales: vec![],
            super_screen_active: false,
            virtual_was_preexisting: false,
            primary_monitor_path: None,
            monitor_scales: vec![],
            monitor_modes: vec![],
        };

        // Empty entry -> no expected paths, no late-settle pass, no VDD teardown.
        assert!(expected_restore_monitor_paths(&base_entry).is_empty());
        assert!(!should_run_late_settle_pass(&base_entry));
        assert!(!should_teardown_vdd_on_journal_restore(&base_entry));

        // Expected paths deduplicate case-insensitively across primary, scales, and modes.
        let entry_with_modes = DisplayRecoveryEntry {
            primary_monitor_path: Some(r"\\?\DISPLAY#HKC2727#1".to_string()),
            monitor_scales: vec![
                (r"\\?\display#hkc2727#1".to_string(), 150),
                ("  ".to_string(), 100),
            ],
            monitor_modes: vec![
                SavedMonitorMode {
                    monitor_device_path: r"\\?\DISPLAY#HKC2727#1".to_string(),
                    windows_name: r"\\.\DISPLAY2".to_string(),
                    width: 3840,
                    height: 2160,
                    refresh_rate: 160,
                },
                SavedMonitorMode {
                    monitor_device_path: r"\\?\DISPLAY#SKG2770#1".to_string(),
                    windows_name: r"\\.\DISPLAY1".to_string(),
                    width: 2560,
                    height: 1440,
                    refresh_rate: 60,
                },
            ],
            ..base_entry.clone()
        };
        let paths = expected_restore_monitor_paths(&entry_with_modes);
        assert_eq!(
            paths,
            vec![r"\\?\DISPLAY#HKC2727#1", r"\\?\DISPLAY#SKG2770#1"]
        );
        assert!(should_run_late_settle_pass(&entry_with_modes));

        // Entry with only monitor_modes (no primary_monitor_path/monitor_scales) still runs late-settle.
        let modes_only = DisplayRecoveryEntry {
            monitor_modes: vec![SavedMonitorMode {
                monitor_device_path: r"\\?\DISPLAY#HKC2727#1".to_string(),
                windows_name: r"\\.\DISPLAY2".to_string(),
                width: 3840,
                height: 2160,
                refresh_rate: 160,
            }],
            ..base_entry.clone()
        };
        assert!(should_run_late_settle_pass(&modes_only));

        // VDD teardown decision respects preexisting flag and handles vdd_initially_enabled == None.
        let pre = DisplayRecoveryEntry {
            virtual_was_preexisting: true,
            vdd_initially_enabled: Some(false),
            super_screen_active: true,
            ..base_entry.clone()
        };
        assert!(!should_teardown_vdd_on_journal_restore(&pre));

        let init_enabled = DisplayRecoveryEntry {
            vdd_initially_enabled: Some(true),
            super_screen_active: true,
            ..base_entry.clone()
        };
        assert!(!should_teardown_vdd_on_journal_restore(&init_enabled));

        let init_disabled = DisplayRecoveryEntry {
            vdd_initially_enabled: Some(false),
            ..base_entry.clone()
        };
        assert!(should_teardown_vdd_on_journal_restore(&init_disabled));

        let super_screen_no_vdd_flag = DisplayRecoveryEntry {
            super_screen_active: true,
            ..base_entry.clone()
        };
        assert!(should_teardown_vdd_on_journal_restore(&super_screen_no_vdd_flag));

        let virtual_active_no_vdd_flag = DisplayRecoveryEntry {
            virtual_display_active: true,
            ..base_entry
        };
        assert!(should_teardown_vdd_on_journal_restore(&virtual_active_no_vdd_flag));

        // Active virtual display detection only triggers when a virtual display is actually attached.
        let phys_only = vec![CompanionDisplay {
            capture_index: 0,
            device_id: "phys-1".to_string(),
            name: "G27M7Pro".to_string(),
            windows_name: r"\\.\DISPLAY2".to_string(),
            session_output_key: None,
            width: 3840,
            height: 2160,
            refresh_rate: 160,
            is_primary: true,
            is_selected: false,
            is_virtual: false,
            bounds: None,
            modes: vec![],
            scale_percent: Some(150),
            scale_options: vec![],
        }];
        assert!(!detect_active_virtual_display(&phys_only));

        let mut with_virt = phys_only;
        with_virt.push(CompanionDisplay {
            capture_index: 1,
            device_id: "vdd-1".to_string(),
            name: "VDD by MTT".to_string(),
            windows_name: r"\\.\DISPLAY3".to_string(),
            session_output_key: None,
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            is_primary: false,
            is_selected: false,
            is_virtual: true,
            bounds: None,
            modes: vec![],
            scale_percent: Some(100),
            scale_options: vec![],
        });
        assert!(detect_active_virtual_display(&with_virt));
    }
}
