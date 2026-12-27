use super::*;
use crate::companion::{enumerate_displays, CompanionDisplay};
#[cfg(windows)]
use crate::display_topology::mode_ops::apply_win32_display_mode;
use crate::recovery::DisplayRecoveryJournal;
use crate::virtual_devices::{
    ensure_vdd_curated_settings, ensure_vdd_custom_mode, inspect_vdd, set_vdd_enabled,
    set_vdd_monitor_count,
};
use anyhow::{bail, Context, Result};

/// Validates a `DisplaySelectionRequest` before mutating topology.
pub fn validate_selection_request(req: &DisplaySelectionRequest) -> Result<()> {
    match (req.width, req.height) {
        (Some(w), Some(h)) => {
            if !(320..=8192).contains(&w) || !(240..=8192).contains(&h) {
                bail!("Invalid display dimensions: {w}x{h}");
            }
            if w % 2 != 0 || h % 2 != 0 {
                bail!("Invalid display dimensions (must be even): {w}x{h}");
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            bail!("width and height must be provided together");
        }
        (None, None) => {}
    }
    if let Some(hz) = req.refresh_rate {
        if !(15..=480).contains(&hz) {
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

    if wants_managed_vdd && req.exclusive_display == Some(false) && has_known_physical_display() {
        bail!("invalid_display: managed virtual display requires exclusive mode");
    }

    let vdd_before = inspect_vdd(None);

    // Record recovery journal before mutating topology or enabling MttVDD.
    if let Some(j) = journal {
        if j.load_pending().is_none() {
            let active_virtual = detect_active_virtual_display(&displays);
            let enter_super_screen_mode =
                wants_managed_vdd && req.exclusive_display.unwrap_or(false);
            let mut physical_displays_sorted: Vec<&CompanionDisplay> =
                displays.iter().filter(|d| !d.is_virtual).collect();
            // Always place the original primary physical monitor first.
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
                super::super_screen::try_recover_or_skip_zero_physical_baseline(
                    j,
                    active_virtual,
                    has_inactive_physical,
                    enter_super_screen_mode,
                );
            } else {
                let placements = capture_window_placements();
                let scales: Vec<(String, u32)> = displays
                    .iter()
                    .filter(|d| !d.is_virtual && !d.windows_name.is_empty())
                    .filter_map(|d| {
                        get_display_scale(&d.windows_name)
                            .map(|s| (d.windows_name.clone(), s.current_percent))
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
                let (primary_monitor_path, monitor_scales): (
                    Option<String>,
                    Vec<(String, u32)>,
                ) = (None, Vec::new());
                let monitor_modes = capture_physical_monitor_modes(&displays);
                j.begin_session_if_missing_with_hardware_details(
                    physical,
                    wants_managed_vdd || req.enable_virtual_display.unwrap_or(false),
                    placements,
                    if vdd_before.installed {
                        Some(active_virtual)
                    } else {
                        None
                    },
                    scales,
                    enter_super_screen_mode,
                    primary_monitor_path,
                    monitor_scales,
                    monitor_modes,
                )
                .context(
                    "Failed to write display recovery journal before mutating display topology",
                )?;
            }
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
    let mut fallback_to_physical = false;
    if wants_managed_vdd && req.exclusive_display == Some(true) {
        if activate_exclusive_display("", true)? {
            already_isolated = true;
            displays = enumerate_displays();
        } else if displays.iter().any(|d| !d.is_virtual) {
            // Graceful degradation: if MttVDD fails to isolate (e.g. driver crash),
            // fall back to the primary physical display instead of locking out the user.
            if let Some(j) = journal {
                j.append_diag_line(
                    "SUPER_SCREEN_FALLBACK_PHYSICAL reason=managed_vdd_isolate_failed",
                );
            }
            fallback_to_physical = true;
            already_isolated = true;
        } else {
            bail!("Managed virtual display could not be isolated exclusively");
        }
    }

    let target = match requested_id {
        Some(id) if id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID) && !fallback_to_physical => displays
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
        Some(id) if id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID) && fallback_to_physical => displays
            .iter()
            .find(|d| !d.is_virtual && d.is_primary)
            .or_else(|| displays.iter().find(|d| !d.is_virtual))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Managed virtual display could not be isolated exclusively"))?,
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

    if !already_isolated
        && req.exclusive_display == Some(true)
        && target.device_id != "headless-fallback"
        && !is_already_sole_active_display(&displays, &target)
    {
        if !activate_exclusive_display(&target.windows_name, target.is_virtual)? {
            bail!("Failed to isolate selected display exclusively");
        }
    }

    if req.exclusive_display == Some(true)
        && target.device_id != "headless-fallback"
        && should_disable_other_virtual_display(
            &target,
            &displays,
            false,
            vdd_before.installed && vdd_before.enabled,
        )
    {
        disable_other_virtual_displays_after_exclusive_focus(None, &target);
    }

    #[cfg(windows)]
    if req.exclusive_display == Some(true)
        && !target.is_virtual
        && target.device_id != "headless-fallback"
        && target.width > 0
        && target.height > 0
    {
        let after_displays = enumerate_displays();
        if let Some(cur) = after_displays
            .iter()
            .find(|d| d.device_id == target.device_id || d.windows_name == target.windows_name)
        {
            if cur.width != target.width
                || cur.height != target.height
                || (target.refresh_rate > 0 && cur.refresh_rate != target.refresh_rate)
            {
                let hz = (target.refresh_rate > 0).then_some(target.refresh_rate);
                match apply_win32_display_mode(
                    &cur.windows_name,
                    target.width,
                    target.height,
                    hz,
                    false,
                ) {
                    Ok(true) => {}
                    Ok(false) => {
                        eprintln!(
                            "WARN: post-isolation display mode recovery declined for {} ({}x{}@{:?}Hz, current {}x{}@{}Hz)",
                            cur.windows_name,
                            target.width,
                            target.height,
                            hz,
                            cur.width,
                            cur.height,
                            cur.refresh_rate
                        );
                    }
                    Err(err) => {
                        eprintln!(
                            "WARN: post-isolation display mode recovery failed for {} ({}x{}@{:?}Hz, current {}x{}@{}Hz): {err}",
                            cur.windows_name,
                            target.width,
                            target.height,
                            hz,
                            cur.width,
                            cur.height,
                            cur.refresh_rate
                        );
                    }
                }
            }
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

    let gathered_windows = if req.gather_windows.unwrap_or(false)
        || req.exclusive_display.unwrap_or(false)
    {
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

pub(super) fn select_closest_virtual_fallback_mode(
    modes: &[(u32, u32, u32)],
    req_width: u32,
    req_height: u32,
    req_fps: Option<u32>,
) -> Option<(u32, u32, u32)> {
    let target_fps = req_fps.unwrap_or(60);
    let target_area = (req_width as i128) * (req_height as i128);
    let target_aspect = (req_width as f64) / (req_height.max(1) as f64);
    modes
        .iter()
        .copied()
        .filter(|&(w, h, fps)| w >= 320 && h >= 320 && fps >= 10)
        .min_by_key(|&(w, h, fps)| {
            let exact_res = if w == req_width && h == req_height {
                0u8
            } else {
                1u8
            };
            let aspect = (w as f64) / (h.max(1) as f64);
            let aspect_diff_milli = ((aspect - target_aspect).abs() * 1000.0).round() as i64;
            let area = (w as i128) * (h as i128);
            let undersized = if area < target_area { 1u8 } else { 0u8 };
            let area_diff = (area - target_area).unsigned_abs();
            let fps_diff = (fps as i64 - target_fps as i64).unsigned_abs();
            (
                exact_res,
                aspect_diff_milli / 50,
                undersized,
                area_diff,
                fps_diff,
                std::cmp::Reverse(fps),
            )
        })
}

pub(super) fn apply_windows_mode_if_requested(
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
        if !(15..=480).contains(&hz) {
            bail!("Invalid refresh rate: {hz}");
        }
    }

    #[cfg(windows)]
    {
        if target.device_id == "headless-fallback" {
            return Ok(false);
        }
        // Physical displays keep their Windows desktop mode during exclusive selection;
        // guard against legacy mobile clients that mistakenly send a stale per-host
        // resolution (e.g. 1366x768 from another monitor) on exclusive physical select.
        if !target.is_virtual && req.exclusive_display == Some(true) {
            return Ok(false);
        }
        if target.is_virtual {
            let xml_changed = ensure_vdd_custom_mode(width, height, req.refresh_rate).unwrap_or(false);
            let mode_visible = target.modes.iter().any(|m| {
                m.width == width
                    && m.height == height
                    && req
                        .refresh_rate
                        .is_none_or(|hz| (m.fps as i64 - hz as i64).abs() <= 1)
            });
            if xml_changed || !mode_visible {
                let _ = crate::virtual_devices::refresh_and_verify_vdd_mode(
                    &target.windows_name,
                    width,
                    height,
                    req.refresh_rate,
                );
            }
        }
        match apply_win32_display_mode(
            &target.windows_name,
            width,
            height,
            req.refresh_rate,
            false,
        ) {
            Ok(applied) => return Ok(applied),
            Err(err) if target.is_virtual => {
                // Virtual displays (e.g. MttVDD) only load `vdd_settings.xml` on PnP restart,
                // so a client-requested resolution/refresh rate may not be exposed yet.
                // Re-enumerate live modes first (in case the refresh added new modes), then
                // fall back to the closest active supported mode (or keep current mode) so
                // phone/PC connections are never blocked by an unsupported virtual mode.
                let modes: Vec<(u32, u32, u32)> = capture_desktop_mode(&target.windows_name)
                    .ok()
                    .map(|s| s.modes)
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| {
                        target
                            .modes
                            .iter()
                            .map(|m| (m.width, m.height, m.fps))
                            .collect()
                    });
                if let Some((fb_w, fb_h, fb_fps)) =
                    select_closest_virtual_fallback_mode(&modes, width, height, req.refresh_rate)
                {
                    if let Ok(applied) =
                        apply_win32_display_mode(&target.windows_name, fb_w, fb_h, Some(fb_fps), false)
                    {
                        eprintln!(
                            "Display selection: virtual mode {width}x{}@{:?} unsupported ({err}); fell back to {fb_w}x{fb_h}@{fb_fps}",
                            height, req.refresh_rate
                        );
                        return Ok(applied);
                    }
                }
                eprintln!(
                    "Display selection: virtual mode {width}x{}@{:?} unsupported ({err}); keeping current active mode",
                    height, req.refresh_rate
                );
                return Ok(false);
            }
            Err(err) => return Err(err),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = target;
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
    restore_available_physical_displays_with_primary(None)
}

pub fn restore_available_physical_displays_with_primary(
    preferred_primary_path: Option<&str>,
) -> bool {
    restore_expected_physical_displays_with_primary(preferred_primary_path, &[])
}

pub fn restore_expected_physical_displays_with_primary(
    preferred_primary_path: Option<&str>,
    expected_paths: &[&str],
) -> bool {
    #[cfg(windows)]
    {
        win32_dc::restore_expected_physical_displays_with_primary_impl(
            preferred_primary_path,
            expected_paths,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (preferred_primary_path, expected_paths);
        false
    }
}

/// Activates all available physical displays via `SetDisplayConfig` WHILE keeping
/// currently active virtual display path(s) attached so active DXGI capture never
/// drops before `live_switch_capture` migrates to the physical output.
pub fn activate_virtual_display_keeping_physical() -> bool {
    activate_virtual_display_keeping_physical_with_primary(None)
}

pub fn activate_virtual_display_keeping_physical_with_primary(
    preferred_primary_path: Option<&str>,
) -> bool {
    #[cfg(windows)]
    {
        win32_dc::activate_virtual_display_keeping_physical_with_primary_impl(
            preferred_primary_path,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = preferred_primary_path;
        false
    }
}

pub fn activate_physical_displays_keeping_virtual() -> bool {
    activate_physical_displays_keeping_virtual_with_primary(None)
}

pub fn activate_physical_displays_keeping_virtual_with_primary(
    preferred_primary_path: Option<&str>,
) -> bool {
    #[cfg(windows)]
    {
        win32_dc::activate_physical_displays_keeping_virtual_with_primary_impl(
            preferred_primary_path,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = preferred_primary_path;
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
pub fn active_monitor_friendly_names() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        win32_dc::active_monitor_friendly_names_impl()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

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

fn is_same_display(a: &CompanionDisplay, b: &CompanionDisplay) -> bool {
    (!a.device_id.is_empty() && a.device_id.eq_ignore_ascii_case(&b.device_id))
        || (!a.windows_name.is_empty() && a.windows_name.eq_ignore_ascii_case(&b.windows_name))
}

/// Returns active virtual displays in `displays` other than `target`.
pub fn other_active_virtual_displays<'a>(
    displays: &'a [CompanionDisplay],
    target: &CompanionDisplay,
) -> Vec<&'a CompanionDisplay> {
    displays
        .iter()
        .filter(|d| d.is_virtual && !is_same_display(d, target))
        .collect()
}

/// Returns `true` when focusing exclusively on `target` should also turn off / tear down
/// managed virtual display output(s) (e.g. MttVDD virtual extension).
///
/// Never tears down the managed virtual display when `target` itself is virtual
/// (preserving Super Screen and exclusive-virtual workflows).
pub fn should_disable_other_virtual_display(
    target: &CompanionDisplay,
    displays: &[CompanionDisplay],
    virtual_extension_active: bool,
    vdd_enabled: bool,
) -> bool {
    if target.is_virtual {
        return false;
    }
    virtual_extension_active
        || !other_active_virtual_displays(displays, target).is_empty()
        || vdd_enabled
}

/// After `target` (a physical display) has been isolated exclusively via CCD,
/// also turns off any remaining/managed virtual display (MttVDD via `disable_mttvdd_cleanly`,
/// re-confirming `target` stays exclusively isolated if Windows PnP reloads CCD topology,
/// plus best-effort CCD `disable_display` for any other still-active virtual display).
pub fn disable_other_virtual_displays_after_exclusive_focus(
    host_fp: Option<&str>,
    target: &CompanionDisplay,
) {
    if target.is_virtual {
        return;
    }
    #[cfg(windows)]
    {
        if has_known_physical_display()
            && (inspect_vdd(None).enabled || has_available_mttvdd_target())
        {
            disable_mttvdd_cleanly(host_fp);
            std::thread::sleep(std::time::Duration::from_millis(120));
            // Unloading MttVDD via PnP can trigger a Windows CCD topology reload that
            // re-attaches other monitors; re-isolate `target` if needed.
            let after_vdd = enumerate_displays();
            if !is_already_sole_active_display(&after_vdd, target)
                && !target.windows_name.trim().is_empty()
            {
                let _ = activate_exclusive_display(&target.windows_name, false);
            }
        }
        let remaining = enumerate_displays();
        for extra_virt in other_active_virtual_displays(&remaining, target) {
            if !extra_virt.windows_name.trim().is_empty() {
                let _ = disable_display(&extra_virt.windows_name);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (host_fp, target);
    }
}

/// Returns true when `target` is already the sole active display in `displays`,
/// so exclusive isolation requires no `SetDisplayConfig` topology change.
fn is_already_sole_active_display(
    displays: &[CompanionDisplay],
    target: &CompanionDisplay,
) -> bool {
    displays.len() == 1 && is_same_display(&displays[0], target)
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

#[cfg(test)]
mod sole_display_tests {
    use super::*;

    fn sample_display(id: &str, win: &str, is_virtual: bool) -> CompanionDisplay {
        CompanionDisplay {
            capture_index: 0,
            device_id: id.to_string(),
            windows_name: win.to_string(),
            name: id.to_string(),
            session_output_key: None,
            bounds: None,
            is_primary: true,
            is_virtual,
            scale_percent: None,
            scale_options: Vec::new(),
            modes: Vec::new(),
            is_selected: false,
            width: 1920,
            height: 1080,
            refresh_rate: 60,
        }
    }

    #[test]
    fn sole_active_virtual_display_is_already_isolated() {
        let target = sample_display("vdd-1", r"\\.\DISPLAY1", true);
        assert!(is_already_sole_active_display(&[target.clone()], &target));

        let other = sample_display("phys-2", r"\\.\DISPLAY2", false);
        assert!(!is_already_sole_active_display(&[target.clone(), other], &target));
    }

    #[test]
    fn exclusive_focus_identifies_and_plans_disabling_other_virtual_displays() {
        let phys1 = sample_display("phys-1", r"\\.\DISPLAY1", false);
        let phys2 = sample_display("phys-2", r"\\.\DISPLAY2", false);
        let virt1 = sample_display("vdd-1", r"\\.\DISPLAY3", true);
        let virt2 = sample_display("vdd-2", r"\\.\DISPLAY4", true);

        // Physical target with another active virtual display -> detects it & disables virtual.
        let mixed = vec![phys1.clone(), phys2.clone(), virt1.clone()];
        let others = other_active_virtual_displays(&mixed, &phys1);
        assert_eq!(others.len(), 1);
        assert_eq!(others[0].windows_name, r"\\.\DISPLAY3");
        assert!(should_disable_other_virtual_display(&phys1, &mixed, false, false));

        // Physical-only topology without virtual extension or enabled VDD -> no virtual teardown.
        let phys_only = vec![phys1.clone(), phys2.clone()];
        assert!(other_active_virtual_displays(&phys_only, &phys1).is_empty());
        assert!(!should_disable_other_virtual_display(&phys1, &phys_only, false, false));

        // Physical target with virtual_extension_active=true or vdd_enabled=true -> disables virtual.
        assert!(should_disable_other_virtual_display(&phys1, &phys_only, true, false));
        assert!(should_disable_other_virtual_display(&phys1, &phys_only, false, true));

        // Virtual target (e.g. Super Screen) -> NEVER tears down managed VDD.
        assert!(!should_disable_other_virtual_display(&virt1, &mixed, true, true));

        // Two virtual displays with virt1 targeted -> only virt2 is an "other" virtual display,
        // and managed VDD teardown remains false so virt1 is protected.
        let dual_virt = vec![phys1, virt1.clone(), virt2];
        let other_virts = other_active_virtual_displays(&dual_virt, &virt1);
        assert_eq!(other_virts.len(), 1);
        assert_eq!(other_virts[0].windows_name, r"\\.\DISPLAY4");
        assert!(!should_disable_other_virtual_display(&virt1, &dual_virt, true, true));
    }
}
