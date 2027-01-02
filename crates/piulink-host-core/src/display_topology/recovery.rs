use super::*;
use crate::companion::{enumerate_displays, CompanionDisplay};
use crate::recovery::{DisplayRecoveryEntry, SavedMonitorMode, WindowPlacementRecord};
use crate::virtual_devices::{inspect_vdd, set_vdd_enabled, set_vdd_monitor_count};
use sha2::{Digest, Sha256};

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

/// Selects the closest refresh rate mode for a given resolution.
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
                position_x: None,
                position_y: None,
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
pub(super) fn restore_saved_monitor_modes_impl(monitor_modes: &[SavedMonitorMode]) -> bool {
    let mut any_changed = false;
    let mut all_ok = true;
    let mut desired_positions: Vec<(String, i32, i32)> = Vec::new();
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
            all_ok = false;
            continue;
        };

        if let (Some(px), Some(py)) = (saved.position_x, saved.position_y) {
            desired_positions.push((win_name.clone(), px, py));
        }

        if let Ok(cur) = capture_desktop_mode(&win_name) {
            if mode_already_matches(cur.width, cur.height, cur.fps, saved) {
                continue;
            }
        }

        let desired_fps = (saved.refresh_rate > 0).then_some(saved.refresh_rate);
        if resize_display_mode(&win_name, saved.width, saved.height, desired_fps).is_ok() {
            any_changed = true;
        } else {
            all_ok = false;
        }
    }
    if !desired_positions.is_empty() && !win32_dc::set_display_positions_impl(&desired_positions) {
        all_ok = false;
    }
    if any_changed {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    all_ok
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

// "At least one physical output" is sufficient to tear down a virtual output,
// but insufficient to discard a known multi-monitor baseline. If a different
// monitor arrived, keep the existing KVM policy and defer to Windows.
#[cfg(any(windows, test))]
fn baseline_matches(
    expected: &[&str],
    active: &[String],
    primary: Option<&str>,
    actual_primary: Option<&str>,
) -> bool {
    if expected.is_empty() || has_unexpected_new_physical_monitor(active, expected) {
        return true;
    }
    expected.iter().all(|p| active.iter().any(|a| a.eq_ignore_ascii_case(p)))
        && primary.is_none_or(|p| actual_primary.is_some_and(|a| a.eq_ignore_ascii_case(p)))
}

#[cfg(any(windows, test))]
fn attached_restore_paths<'a>(expected: &[&'a str], available: &[String]) -> Vec<&'a str> {
    let attached: Vec<_> = expected.iter().copied()
        .filter(|p| available.iter().any(|a| a.eq_ignore_ascii_case(p)))
        .collect();
    // Empty enumeration can be transient during a driver reset. Keep the journal.
    if attached.is_empty() { expected.to_vec() } else { attached }
}

#[test]
fn unplugged_primary_does_not_block_remaining_monitor_recovery() {
    let required = attached_restore_paths(&["A", "B"], &["b".into()]);
    assert_eq!(required, vec!["B"]);
    assert!(baseline_matches(&required, &["B".into()], None, Some("B")));
    assert_eq!(attached_restore_paths(&["A", "B"], &[]), vec!["A", "B"]);
    assert_eq!(attached_restore_paths(&["A"], &["C".into()]), vec!["A"]);
}

#[cfg(test)]
#[test]
fn recovery_rejects_partial_or_wrong_primary_and_respects_new_hardware() {
    let both = vec!["a".to_string(), "b".to_string()];
    let check = |active: &[String], primary| baseline_matches(&["A", "B"], active, Some("B"), primary);
    assert!(!check(&both[..1], Some("a")));
    assert!(!check(&both, Some("a")));
    assert!(!check(&both, None));
    assert!(check(&both, Some("b")));
    assert!(check(&["c".into()], Some("c")));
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
    let (restored_windows, primary_restored, _) =
        restore_primary_scales_and_windows_verified(entry);
    (restored_windows, primary_restored)
}

pub fn restore_primary_scales_and_windows_verified(entry: &DisplayRecoveryEntry) -> (usize, bool, bool) {
    #[cfg(windows)]
    {
        let preferred_primary = entry.primary_monitor_path.as_deref();
        let expected_paths = expected_restore_monitor_paths(entry);
        let ensure_physical_online = || {
            if entry.virtual_was_preexisting {
                let _ = activate_physical_displays_keeping_virtual();
            } else {
                let _ = restore_expected_physical_displays_with_primary(
                    preferred_primary,
                    &expected_paths,
                );
            }
        };

        // Wait up to 4.5s for waking DisplayPort / high-refresh monitors (e.g. 4K 160Hz)
        // to reappear in QDC_ONLY_ACTIVE_PATHS after Super Screen / UMDF MttVDD teardown.
        // If a physical monitor wakes up in QDC_ALL_PATHS but Windows leaves it inactive,
        // re-activate physical displays so it actually joins QDC_ONLY_ACTIVE_PATHS.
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

        let required_expected_paths = attached_restore_paths(
            &expected_paths, &win32_dc::available_physical_monitor_paths_impl(),
        );
        let required = |path: &str| path.trim().is_empty()
            || required_expected_paths.iter().any(|p| p.eq_ignore_ascii_case(path.trim()));
        let modes: Vec<_> = entry.monitor_modes.iter()
            .filter(|m| required(&m.monitor_device_path)).cloned().collect();

        // Restore each saved physical monitor's original (width, height, refresh_rate) FIRST,
        // matching by immutable monitor_device_path before windows_name fallback, BEFORE
        // restoring primary monitor and DPI scales.
        let mut modes_restored = if entry.monitor_modes.is_empty() {
            true
        } else {
            restore_saved_monitor_modes_impl(&modes)
        };

        let mut primary_intentionally_skipped = false;
        let apply_primary = || -> (bool, bool) {
            // If a physical monitor that was offline/asleep/KVM-switched when the stream
            // started has since reconnected, Windows has already loaded the user's saved
            // multi-monitor CCD topology. Never overwrite that primary monitor with a
            // single-monitor snapshot recorded while the real primary was offline.
            if !expected_paths.is_empty() {
                let active_phys = win32_dc::active_physical_monitor_paths_impl();
                if has_unexpected_new_physical_monitor(&active_phys, &expected_paths) {
                    return (false, true);
                }
            }
            if let Some(ref primary_path) = entry.primary_monitor_path {
                if !required(primary_path) {
                    return (false, true);
                }
                for attempt in 0..6 {
                    if let Some(current_win_name) =
                        win32_dc::windows_name_for_monitor_path_impl(primary_path)
                    {
                        if set_primary_by_windows_name_impl(&current_win_name) {
                            std::thread::sleep(std::time::Duration::from_millis(250));
                            return (true, false);
                        }
                    }
                    if attempt < 5 {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
                (false, false)
            } else if !entry.physical_displays.is_empty() {
                let ok = restore_physical_primary_impl(&entry.physical_displays);
                // Legacy entries without monitor_paths/primary_monitor_path cannot be
                // matched by immutable monitor path; treat as skipped if no name matched.
                (ok, !ok && expected_paths.is_empty())
            } else {
                (false, true)
            }
        };

        let apply_scales = || -> bool {
            let mut all_ok = true;
            if !entry.monitor_scales.is_empty() {
                for (monitor_path, scale) in &entry.monitor_scales {
                    if !required(monitor_path) {
                        continue;
                    }
                    let mut applied = false;
                    for attempt in 0..6 {
                        if let Some(current_win_name) =
                            win32_dc::windows_name_for_monitor_path_impl(monitor_path)
                        {
                            if set_display_scale(&current_win_name, *scale).unwrap_or(false) {
                                applied = true;
                                break;
                            }
                        }
                        if attempt < 5 {
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                    }
                    if !applied {
                        all_ok = false;
                    }
                }
            } else {
                for (win_name, scale) in &entry.display_scales {
                    let mut applied = false;
                    for attempt in 0..6 {
                        if set_display_scale(win_name, *scale).unwrap_or(false) {
                            applied = true;
                            break;
                        }
                        if attempt < 5 {
                            std::thread::sleep(std::time::Duration::from_millis(250));
                        }
                    }
                    if !applied {
                        all_ok = false;
                    }
                }
            }
            all_ok
        };

        let (mut primary_restored, skipped) = apply_primary();
        if skipped {
            primary_intentionally_skipped = true;
        }
        let mut scales_restored = apply_scales();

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
                modes_restored = restore_saved_monitor_modes_impl(&modes);
            }
            let (late_primary, late_skipped) = apply_primary();
            if late_primary {
                primary_restored = true;
            }
            if late_skipped {
                primary_intentionally_skipped = true;
            }
            scales_restored = apply_scales();
        }


        let all_expected_online = required_expected_paths.is_empty()
            || required_expected_paths
                .iter()
                .all(|p| win32_dc::windows_name_for_monitor_path_impl(p).is_some());
        let ready_for_windows = all_expected_online && modes_restored && scales_restored;
        let recover_windows = crate::config::HostConfig::default().load_recover_windows();
        let restored_windows = if !recover_windows {
            0
        } else if ready_for_windows {
            restore_windows_impl(&entry.window_placements)
        } else {
            eprintln!(
                "[piulink-host-core] deferring window restoration for session {}: all_expected_online={all_expected_online}, modes_restored={modes_restored}, scales_restored={scales_restored}",
                entry.session_id
            );
            0
        };
        (
            restored_windows,
            primary_restored,
            ready_for_windows && (primary_restored || primary_intentionally_skipped),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        (0, false, false)
    }
}

#[cfg(windows)]
pub(super) fn disable_mttvdd_cleanly(host_fp: Option<&str>) {
    // 1. Prefer SYSTEM-service teardown (`virtual_display_disable`) and wait for PnP
    //    unload to finish before touching MttVDD's named pipe. Sending `SETDISPLAYCOUNT 0`
    //    mid-unload crashes UMDF WUDFHost (Event 10111) and triggers a 5-retry restart loop.
    let via_admin = crate::stream_admin::virtual_display_disable(host_fp).is_ok();
    if via_admin {
        for _ in 0..15 {
            if !has_available_mttvdd_target() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        // Admin PnP disable succeeded; never blast `SETDISPLAYCOUNT 0` into a dying UMDF pipe.
        return;
    }
    // 2. Next prefer clean PnP device disable (`pnputil /disable-device`).
    if has_known_physical_display()
        && inspect_vdd(None).enabled
        && has_available_mttvdd_target()
    {
        if set_vdd_enabled(false).is_ok() {
            for _ in 0..12 {
                if !has_available_mttvdd_target() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            // PnP disable succeeded; do not touch the named pipe mid-unload.
            return;
        }
    }
    // 3. Last-resort non-elevated fallback only if PnP disable was unavailable AND the
    //    device is still enabled with a live target.
    if has_available_mttvdd_target() && inspect_vdd(None).enabled {
        let _ = set_vdd_monitor_count(0);
    }
}

/// Real restoration outcome returned by [`restore_from_journal_entry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalRestoreOutcome {
    pub restored_windows: usize,
    pub physical_restored: bool,
    pub virtual_display_cleared: bool,
    pub succeeded: bool,
}

/// Restores saved physical displays, DPI scales, MttVDD state, and window placements
/// from a pending `DisplayRecoveryEntry`, returning the real restoration outcome.
pub fn restore_from_journal_entry(entry: &DisplayRecoveryEntry) -> JournalRestoreOutcome {
    #[cfg(windows)]
    {
        let preferred_primary = entry.primary_monitor_path.as_deref();
        let expected_paths = expected_restore_monitor_paths(entry);
        let physical_needed = !entry.physical_displays.is_empty()
            || entry.primary_monitor_path.is_some()
            || !entry.monitor_modes.is_empty();
        let mut physical_restored =
            restore_expected_physical_displays_with_primary(preferred_primary, &expected_paths);
        // Wait briefly for sleeping DisplayPort monitors to wake before checking whether a
        // physical display is online (avoids skipping VDD teardown when all physical monitors
        // are waking up from Super Screen).
        if !has_known_physical_display() {
            for _ in 0..12 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                if restore_expected_physical_displays_with_primary(
                    preferred_primary,
                    &expected_paths,
                ) {
                    physical_restored = true;
                }
                if has_known_physical_display() {
                    break;
                }
            }
        }

        let physical_online_before_vdd = has_known_physical_display();
        let teardown_needed = should_teardown_vdd_on_journal_restore(entry);
        let virtual_display_cleared = if teardown_needed {
            if physical_online_before_vdd {
                disable_mttvdd_cleanly(None);
                // Wait for Windows PnP topology reload after disabling MttVDD before restoring primary & DPI scales.
                std::thread::sleep(std::time::Duration::from_millis(600));
                // Ensure no virtual path remains attached to the active desktop if pnputil lacked elevation.
                if enumerate_displays().iter().any(|d| d.is_virtual) {
                    if restore_expected_physical_displays_with_primary(
                        preferred_primary,
                        &expected_paths,
                    ) {
                        physical_restored = true;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                !enumerate_displays().iter().any(|d| d.is_virtual)
            } else {
                false
            }
        } else {
            if physical_restored {
                std::thread::sleep(std::time::Duration::from_millis(350));
            }
            false
        };

        let (restored_windows, primary_restored, all_targets_verified) =
            restore_primary_scales_and_windows_verified(entry);
        let physical_online_after = has_known_physical_display();
        let actual_physical_restored = if physical_needed {
            physical_online_after && all_targets_verified
        } else {
            physical_restored || primary_restored
        };
        let expected = expected_restore_monitor_paths(entry);
        let required_expected = attached_restore_paths(&expected, &win32_dc::available_physical_monitor_paths_impl());
        let actual_physical_restored = actual_physical_restored && (entry.virtual_was_preexisting
            || required_expected.is_empty() || {
                let actual_primary = enumerate_displays().iter()
                    .find(|d| d.is_primary && !d.is_virtual)
                    .and_then(|d| win32_dc::monitor_path_for_windows_name_impl(&d.windows_name));
                baseline_matches(
                    &required_expected,
                    &win32_dc::active_physical_monitor_paths_impl(),
                    entry.primary_monitor_path.as_deref().filter(|p|
                        required_expected.iter().any(|a| a.eq_ignore_ascii_case(p))),
                    actual_primary.as_deref(),
                )
            });
        let succeeded = (!physical_needed || actual_physical_restored)
            && (!teardown_needed || virtual_display_cleared);
        JournalRestoreOutcome {
            restored_windows,
            physical_restored: actual_physical_restored,
            virtual_display_cleared,
            succeeded,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        JournalRestoreOutcome {
            restored_windows: 0,
            physical_restored: false,
            virtual_display_cleared: false,
            succeeded: false,
        }
    }
}
