use super::*;
use crate::companion::{enumerate_displays, CompanionDisplay};
use crate::recovery::{DisplayRecoveryEntry, DisplayRecoveryJournal};
use crate::virtual_devices::{
    ensure_vdd_curated_settings, ensure_vdd_custom_mode, inspect_vdd, set_vdd_enabled,
    set_vdd_monitor_count,
};
use anyhow::{bail, Context, Result};

/// Returns `true` if exiting Super Screen should tear down / disable the virtual display.
/// If a virtual display was already active before Super Screen was entered (`virtual_was_preexisting`),
/// we preserve it instead of tearing down the user's pre-existing setup.
pub fn should_teardown_virtual_on_super_screen_exit(
    virtual_was_preexisting: bool,
    pending_journal: Option<&DisplayRecoveryEntry>,
) -> bool {
    if let Some(entry) = pending_journal {
        if entry.virtual_was_preexisting || entry.vdd_initially_enabled == Some(true) {
            return false;
        }
        if entry.vdd_initially_enabled == Some(false) {
            return true;
        }
    }
    !virtual_was_preexisting
}

pub(super) fn try_recover_or_skip_zero_physical_baseline(
    journal: &DisplayRecoveryJournal,
    active_virtual: bool,
    has_inactive_physical: bool,
    mark_super_screen_active: bool,
) -> bool {
    if let Ok(Some(_)) = journal.restore_pending_from_recent_fault_with_physical() {
        if mark_super_screen_active {
            let _ = journal.set_super_screen_active(true);
        }
        return true;
    }
    if active_virtual || has_inactive_physical {
        journal.append_diag_line(&format!(
            "SKIP_ZERO_PHYSICAL_SNAPSHOT super_screen={mark_super_screen_active} active_virtual={active_virtual} inactive_physical={has_inactive_physical}"
        ));
    }
    false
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

/// Snapshots the clean pre-Super-Screen physical display topology (primary monitor hardware path,
/// per-monitor DPI scales, resolutions/refresh rates, and window placements) into `journal` if
/// no pending recovery entry exists yet.
///
/// Must be called BEFORE enabling MttVDD or mutating Windows CCD topology so PnP device arrival
/// cannot pollute the recorded baseline.
pub fn snapshot_super_screen_recovery_if_missing(
    journal: Option<&DisplayRecoveryJournal>,
    virtual_was_preexisting_override: Option<bool>,
) -> Result<()> {
    let Some(j) = journal else {
        return Ok(());
    };
    if j.load_pending().is_some() {
        return Ok(());
    }
    let displays_before = enumerate_displays();
    let vdd_before = inspect_vdd(None);
    let active_virtual = detect_active_virtual_display(&displays_before);
    let virtual_was_preexisting =
        virtual_was_preexisting_override.unwrap_or(active_virtual);
    let mut physical_displays_sorted: Vec<&CompanionDisplay> =
        displays_before.iter().filter(|d| !d.is_virtual).collect();
    physical_displays_sorted.sort_by_key(|d| !d.is_primary);
    let physical: Vec<String> = physical_displays_sorted
        .iter()
        .map(|d| d.windows_name.clone())
        .collect();
    if physical.is_empty() {
        #[cfg(windows)]
        let has_inactive_physical = win32_dc::has_inactive_available_physical_target_impl();
        #[cfg(not(windows))]
        let has_inactive_physical = false;
        try_recover_or_skip_zero_physical_baseline(j, active_virtual, has_inactive_physical, true);
        return Ok(());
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
    j.begin_session_if_missing_with_hardware_details(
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
    )
    .context("Failed to write display recovery journal before entering Super Screen")?;
    Ok(())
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
        if !(15..=480).contains(&hz) {
            bail!("Invalid Super Screen refresh rate: {hz}");
        }
    }
    if let Some(scale) = scale_percent {
        if !DPI_SCALE_PERCENTS.contains(&scale) {
            bail!("Unsupported Windows display scale: {scale}");
        }
    }

    let vdd_before = inspect_vdd(None);
    let virtual_was_preexisting = virtual_was_preexisting_override.unwrap_or(vdd_before.enabled);
    snapshot_super_screen_recovery_if_missing(journal, virtual_was_preexisting_override)?;

    let _ = ensure_vdd_curated_settings();
    if let (Some(w), Some(h)) = (width, height) {
        let _ = ensure_vdd_custom_mode(w, h, fps);
    }

    let mut enabled_vdd_here = false;
    if vdd_before.installed && !has_available_mttvdd_target() {
        if !vdd_before.enabled {
            set_vdd_enabled(true)?;
            enabled_vdd_here = true;
        } else {
            let _ = set_vdd_monitor_count(1);
        }
        for _ in 0..60 {
            if has_available_mttvdd_target() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    let rollback_new_vdd = |enabled_here: bool, preexisting: bool| {
        if should_rollback_newly_enabled_vdd(enabled_here, preexisting) {
            let _ = set_vdd_enabled(false);
        }
    };

    match activate_exclusive_display("", true) {
        Ok(true) => {}
        Ok(false) => {
            rollback_new_vdd(enabled_vdd_here, virtual_was_preexisting);
            bail!("output_unavailable: failed to isolate Super Screen virtual display exclusively");
        }
        Err(err) => {
            rollback_new_vdd(enabled_vdd_here, virtual_was_preexisting);
            return Err(err);
        }
    }

    let displays_isolated = enumerate_displays();
    let mut virt = match displays_isolated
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
    {
        Some(v) => v,
        None => {
            rollback_new_vdd(enabled_vdd_here, virtual_was_preexisting);
            bail!("output_unavailable: no virtual display available for Super Screen");
        }
    };

    let (actual_w, actual_h, actual_fps, resized) = if let (Some(w), Some(h)) = (width, height) {
        let already_same = virt.width == w
            && virt.height == h
            && fps.is_none_or(|f| virt.refresh_rate == f);
        if already_same {
            (virt.width, virt.height, virt.refresh_rate, false)
        } else {
            match resize_display_mode(&virt.windows_name, w, h, fps) {
                Ok((aw, ah, af)) => (aw, ah, af, true),
                Err(err) => {
                    eprintln!(
                        "Super Screen resize to {w}x{h}@{fps:?} failed on {}: {err:#}; keeping {}x{}@{}",
                        virt.windows_name, virt.width, virt.height, virt.refresh_rate
                    );
                    (virt.width, virt.height, virt.refresh_rate, false)
                }
            }
        }
    } else {
        (virt.width, virt.height, virt.refresh_rate, false)
    };

    if let Some(scale) = scale_percent {
        let _ = set_display_scale(&virt.windows_name, scale);
    }

    // Clamp any off-screen or oversized app windows from the previous multi-monitor
    // desktop cleanly into the Super Screen work area (original placements are already
    // saved in `journal` for restoration on exit) when `smart_display` is enabled.
    if crate::config::HostConfig::default().load_smart_display() {
        let _ = gather_windows_to_primary();
    }

    // The engine can replace the provisional UUID when the monitor's EDID
    // becomes available. Keep the original binding if this poll is transient
    // so capture retries can still verify the original CCD target.
    let mut updated = displays_isolated;
    if resized {
        let fresh = enumerate_displays();
        if let Some(current) = virt.exclusive_virtual_target(&fresh) {
            virt = current.clone();
            updated = fresh;
        }
    }
    for d in &mut updated {
        d.is_selected = d.is_virtual && d.device_id == virt.device_id;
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
    prepare_physical_return_ex(target_physical_id, width, height, fps, journal, false)
}

/// Same as [`prepare_physical_return`], with `detach_virtual_now = true` when the stream host
/// is holding capture during the topology transition so physical restore + virtual detach
/// happen in a single atomic `SetDisplayConfig` call (1 capture rebuild instead of 2).
pub fn prepare_physical_return_ex(
    target_physical_id: Option<&str>,
    width: Option<u32>,
    height: Option<u32>,
    fps: Option<u32>,
    journal: Option<&DisplayRecoveryJournal>,
    detach_virtual_now: bool,
) -> Result<SuperScreenOutcome> {
    let pending = journal.and_then(|j| j.load_pending());
    let preferred_primary_path = pending
        .as_ref()
        .and_then(|e| e.primary_monitor_path.as_deref());
    if detach_virtual_now {
        let _ = restore_available_physical_displays_with_primary(preferred_primary_path);
    } else {
        let _ = activate_physical_displays_keeping_virtual_with_primary(preferred_primary_path);
    }

    let mut displays = enumerate_displays();
    if !displays.iter().any(|d| !d.is_virtual) {
        for _ in 0..16 {
            std::thread::sleep(std::time::Duration::from_millis(50));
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
fn should_rollback_newly_enabled_vdd(enabled_vdd_here: bool, virtual_was_preexisting: bool) -> bool {
    enabled_vdd_here && !virtual_was_preexisting
}

fn is_vdd_teardown_cleared(has_mttvdd_target: bool, has_virtual_display: bool) -> bool {
    !has_mttvdd_target && !has_virtual_display
}

pub fn teardown_virtual_display(host_fp: Option<&str>) -> bool {
    teardown_virtual_display_with_primary(host_fp, None)
}

pub fn teardown_virtual_display_with_primary(
    host_fp: Option<&str>,
    preferred_primary_path: Option<&str>,
) -> bool {
    #[cfg(windows)]
    {
        if !has_known_physical_display() && !enumerate_displays().iter().any(|d| !d.is_virtual) {
            return false;
        }
        // Remove virtual path(s) from CCD topology while keeping all physical displays active.
        let _ = restore_available_physical_displays_with_primary(preferred_primary_path);
        disable_mttvdd_cleanly(host_fp);
        std::thread::sleep(std::time::Duration::from_millis(120));
        if enumerate_displays().iter().any(|d| d.is_virtual) {
            let _ = restore_available_physical_displays_with_primary(preferred_primary_path);
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
        let cleared = is_vdd_teardown_cleared(
            has_available_mttvdd_target(),
            enumerate_displays().iter().any(|d| d.is_virtual),
        );
        if cleared {
            let base = std::env::var_os("ProgramData")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from(r"C:\ProgramData"));
            let _ = std::fs::remove_file(base.join("PiuLink").join("owned-vdd-lease.marker"));
        }
        cleared
    }
    #[cfg(not(windows))]
    {
        let _ = (host_fp, preferred_primary_path);
        true
    }
}

/// Outcome of attempting to snapshot physical display topology before a mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicalRecoverySnapshotOutcome {
    /// A pending recovery entry already exists.
    Existing,
    /// A new pending recovery entry was written.
    Created,
    /// No recovery journal or no active physical displays to protect.
    NotApplicable,
    /// Snapshot creation failed; callers turning off physical monitors must abort.
    Failed(String),
}

/// Checked variant of [`snapshot_physical_recovery_if_missing`] that preserves
/// the distinction between an existing snapshot, no applicable physical screen,
/// and a disk-write failure.
pub fn snapshot_physical_recovery_if_missing_checked(
    journal: Option<&DisplayRecoveryJournal>,
) -> PhysicalRecoverySnapshotOutcome {
    let Some(j) = journal else {
        return PhysicalRecoverySnapshotOutcome::NotApplicable;
    };
    if j.load_pending().is_some() {
        return PhysicalRecoverySnapshotOutcome::Existing;
    }
    let displays_before = enumerate_displays();
    let vdd_before = inspect_vdd(None);
    let virtual_was_preexisting = detect_active_virtual_display(&displays_before);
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
        return PhysicalRecoverySnapshotOutcome::NotApplicable;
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
    match j.begin_session_if_missing_with_hardware_details(
        physical,
        false,
        placements,
        if vdd_before.installed || virtual_was_preexisting {
            Some(virtual_was_preexisting)
        } else {
            None
        },
        scales,
        false,
        primary_monitor_path,
        monitor_scales,
        monitor_modes,
    ) {
        Ok(Some(_)) => PhysicalRecoverySnapshotOutcome::Created,
        Ok(None) => PhysicalRecoverySnapshotOutcome::Existing,
        Err(err) => PhysicalRecoverySnapshotOutcome::Failed(err.to_string()),
    }
}

/// Snapshots the current physical display topology (modes, primary hardware path, DPI scales,
/// and window placements) into `journal` if no pending recovery entry exists yet.
/// Used before non-Super-Screen topology mutations (`extend-virtual`, `resize`, `disable`,
/// `enable`) so disconnecting restores exact physical resolutions (e.g. 4K) and DPI scales
/// without marking Super Screen / exclusive mode as active.
/// Returns `true` if a new pending recovery entry was written.
pub fn snapshot_physical_recovery_if_missing(journal: Option<&DisplayRecoveryJournal>) -> bool {
    matches!(
        snapshot_physical_recovery_if_missing_checked(journal),
        PhysicalRecoverySnapshotOutcome::Created
    )
}

/// Step 3 of zero-disconnect physical return (called ONLY AFTER `live_switch_capture` succeeds):
/// Detaches/disables the virtual display if `teardown_virtual` is true, restores saved primary
/// monitor + DPI scales + window placements from `pending`, and clears `journal`.
/// Returns `true` when the virtual display teardown was confirmed cleared (or not required).
pub fn finalize_physical_return(
    host_fp: Option<&str>,
    teardown_virtual: bool,
    pending: Option<&DisplayRecoveryEntry>,
    journal: Option<&DisplayRecoveryJournal>,
) -> bool {
    let vdd_cleared = if teardown_virtual {
        let cleared = teardown_virtual_display_with_primary(
            host_fp,
            pending.and_then(|e| e.primary_monitor_path.as_deref()),
        );
        // Allow Windows PnP/CCD to finish settling after virtual display removal before
        // restoring saved physical resolutions, primary monitor, and DPI scales.
        std::thread::sleep(std::time::Duration::from_millis(350));
        cleared
    } else {
        true
    };
    if let Some(entry) = pending {
        let (restored_windows, primary_restored, all_targets_verified) =
            super::recovery::restore_primary_scales_and_windows_verified(entry);
        // Re-verify saved physical monitor modes once after PnP settle in case Windows
        // applied a cached lower-resolution CCD mode (e.g. 1920x1080 on a 4K display) late.
        #[cfg(windows)]
        let late_modes_ok = if teardown_virtual && !entry.monitor_modes.is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(400));
            restore_saved_monitor_modes_impl(&entry.monitor_modes)
        } else {
            true
        };
        #[cfg(not(windows))]
        let late_modes_ok = true;
        let succeeded = all_targets_verified && late_modes_ok && vdd_cleared;
        if let Some(j) = journal {
            j.append_diag_line(&format!(
                "FINALIZE_PHYSICAL_RETURN session={} succeeded={} verified={} late_modes_ok={} vdd_cleared={} primary_restored={} restored_windows={} teardown_virtual={teardown_virtual}",
                entry.session_id,
                succeeded,
                all_targets_verified,
                late_modes_ok,
                vdd_cleared,
                primary_restored,
                restored_windows,
            ));
            if succeeded {
                match j.clear_if_session_matches(entry.session_id) {
                    Ok(true) => {}
                    Ok(false) => {
                        j.append_diag_line(&format!(
                            "FINALIZE_CLEAR_SKIPPED_STALE session={}",
                            entry.session_id
                        ));
                    }
                    Err(err) => {
                        j.append_diag_line(&format!(
                            "FINALIZE_CLEAR_ERROR session={} error={err}",
                            entry.session_id
                        ));
                    }
                }
            }
        }
    }
    vdd_cleared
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
        let outcome = restore_from_journal_entry(entry);
        if outcome.succeeded {
            if let Some(j) = journal {
                let _ = j.clear_if_session_matches(entry.session_id);
            }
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

#[cfg(test)]
mod zero_physical_tests {
    use super::*;

    #[test]
    fn zero_physical_virtual_only_skips_poison_and_rescues_recent_fault_baseline() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-zero-phys-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let journal = DisplayRecoveryJournal::new(dir.join("display-recovery.json"));

        // 1. No pending journal and no fault archive while virtual-only -> skips writing `physical: []`.
        assert!(!try_recover_or_skip_zero_physical_baseline(
            &journal, true, true, true
        ));
        assert!(
            journal.load_pending().is_none(),
            "must never write a poisoned 0-physical baseline while virtual display is active"
        );

        // 2. Write a recent `display-recovery-fault-<id>.json` with a real physical baseline ->
        //    rescues it into `display-recovery.json` and marks `super_screen_active = true`.
        let saved_id = uuid::Uuid::new_v4();
        let fault_entry = DisplayRecoveryEntry {
            session_id: saved_id,
            started_at: "2026-12-19T12:00:00Z".to_string(),
            physical_displays: vec![r"\\.\DISPLAY1".to_string()],
            virtual_display_active: true,
            window_placements: Vec::new(),
            vdd_initially_enabled: Some(false),
            display_scales: vec![(r"\\.\DISPLAY1".to_string(), 150)],
            super_screen_active: false,
            virtual_was_preexisting: false,
            primary_monitor_path: Some(r"\\?\DISPLAY#DELA1B2#4&1234".to_string()),
            monitor_scales: vec![(r"\\?\DISPLAY#DELA1B2#4&1234".to_string(), 150)],
            monitor_modes: Vec::new(),
            fault_attempts: 3,
        };
        std::fs::write(
            dir.join(format!("display-recovery-fault-{saved_id}.json")),
            serde_json::to_vec_pretty(&fault_entry).unwrap(),
        )
        .unwrap();

        assert!(try_recover_or_skip_zero_physical_baseline(
            &journal, true, false, true
        ));
        let pending = journal
            .load_pending()
            .expect("fault baseline must be rescued");
        assert_eq!(pending.session_id, saved_id);
        assert_eq!(pending.physical_displays, vec![r"\\.\DISPLAY1".to_string()]);
        assert!(!pending.virtual_was_preexisting);
        assert_eq!(pending.vdd_initially_enabled, Some(false));
        assert!(pending.super_screen_active);
        assert_eq!(pending.fault_attempts, 0);
        // Durable `vdd_initially_enabled == Some(false)` overrides a stale in-memory preexisting flag.
        assert!(should_teardown_virtual_on_super_screen_exit(
            true,
            Some(&pending)
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vd08_rollback_and_teardown_cleared_predicates() {
        assert!(should_rollback_newly_enabled_vdd(true, false));
        assert!(!should_rollback_newly_enabled_vdd(true, true));
        assert!(!should_rollback_newly_enabled_vdd(false, false));

        // Both MttVDD target and virtual display enumeration must be absent to confirm cleared.
        assert!(is_vdd_teardown_cleared(false, false));
        assert!(!is_vdd_teardown_cleared(true, false));
        assert!(!is_vdd_teardown_cleared(false, true));
        assert!(!is_vdd_teardown_cleared(true, true));
    }
}
