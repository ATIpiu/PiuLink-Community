use super::vdd::inspect_vdd;
#[cfg(windows)]
use super::vdd::read_hklm_sz;
use crate::config::atomic_write;
use anyhow::{bail, Result};
use std::fs;
use std::path::{Path, PathBuf};

// An older installation can leave VDDPATH pointing at a removed package.
// Keep a valid custom location (including a new installation being provisioned).
#[cfg(any(windows, test))]
pub(super) fn settings_location(configured: &Path, fallback: &Path) -> PathBuf {
    if matches!(configured.try_exists(), Ok(false)) && fallback.join("vdd_settings.xml").is_file() {
        return fallback.to_path_buf();
    }
    configured.to_path_buf()
}

/// Returns the MttVDD settings directory used by the installed driver.
pub fn get_vdd_settings_dir() -> PathBuf {
    let fallback = Path::new(r"C:\VirtualDisplayDriver");
    #[cfg(windows)]
    {
        for subkey in [
            r"SOFTWARE\MttVDD",
            r"SOFTWARE\MikeTheTech\VirtualDisplayDriver",
        ] {
            if let Some(val) = read_hklm_sz(subkey, "VDDPATH") {
                if !val.trim().is_empty() {
                    return settings_location(Path::new(val.trim()), fallback);
                }
            }
        }
    }
    fallback.to_path_buf()
}

/// Parses `<monitors><count>N</count></monitors>` from `vdd_settings.xml`.
pub fn parse_vdd_monitor_count(xml: &str) -> Option<u32> {
    let monitors_start = xml.find("<monitors>")?;
    let monitors_end = xml[monitors_start..].find("</monitors>")? + monitors_start;
    let section = &xml[monitors_start..monitors_end];
    let count_start = section.find("<count>")? + "<count>".len();
    let count_end = section[count_start..].find("</count>")? + count_start;
    section[count_start..count_end].trim().parse::<u32>().ok()
}

pub fn get_vdd_monitor_count() -> Option<u32> {
    let xml_path = get_vdd_settings_dir().join("vdd_settings.xml");
    let content = fs::read_to_string(xml_path).ok()?;
    parse_vdd_monitor_count(&content)
}

/// Sends a UTF-16LE command to MttVDD's named pipe (`\\.\pipe\MTTVirtualDisplayPipe`).
pub fn send_vdd_pipe_command(command: &str) -> Result<()> {
    #[cfg(not(windows))]
    {
        let _ = command;
        bail!("MTTVirtualDisplayPipe is only available on Windows");
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::sync::{Mutex, OnceLock};
        static PIPE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let _guard = PIPE_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let utf16_bytes: Vec<u8> = command
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let mut last_err = None;
        for attempt in 0..8 {
            match fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(r"\\.\pipe\MTTVirtualDisplayPipe")
            {
                Ok(mut pipe) => {
                    pipe.write_all(&utf16_bytes)?;
                    pipe.flush()?;
                    return Ok(());
                }
                Err(err) if err.raw_os_error() == Some(231) && attempt < 7 => {
                    last_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(err) => return Err(err.into()),
            }
        }
        Err(last_err
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("MTTVirtualDisplayPipe busy")))
    }
}

/// Sets the MttVDD monitor count via `MTTVirtualDisplayPipe` (`SETDISPLAYCOUNT N`).
pub fn set_vdd_monitor_count(target_count: u32) -> Result<()> {
    if target_count > 16 {
        bail!("MttVDD monitor count {target_count} exceeds maximum (16)");
    }
    send_vdd_pipe_command(&format!("SETDISPLAYCOUNT {target_count}"))?;
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(40));
        if get_vdd_monitor_count() == Some(target_count) {
            return Ok(());
        }
        if target_count == 0 && !crate::display_topology::has_available_mttvdd_target() {
            return Ok(());
        }
    }
    Ok(())
}

/// Creates an additional MttVDD virtual output (`count + 1`) up to 16 outputs.
pub fn create_vdd_output() -> Result<u32> {
    let info = inspect_vdd(None);
    if !info.installed {
        bail!("driver_required");
    }
    if !info.enabled || !info.state_known {
        bail!("enable_driver");
    }
    let current = get_vdd_monitor_count().ok_or_else(|| anyhow::anyhow!("driver_unavailable"))?;
    if current >= 16 {
        bail!("limit_reached");
    }
    let next = current + 1;
    set_vdd_monitor_count(next)?;
    Ok(next)
}

/// If `<resolutions>` already contains a `<resolution>` block for `(width, height)`:
/// - Upgrades its `<refresh_rate>` in-place when it is lower than `target_fps`, returning `Some(true)`.
/// - Leaves it unchanged when it already has `>= target_fps`, returning `Some(false)`.
/// Returns `None` when no `<resolution>` block exists for `(width, height)`.
fn upgrade_existing_resolution_refresh_rate_in_str(
    xml: &mut String,
    width: u32,
    height: u32,
    target_fps: u32,
) -> Option<bool> {
    let res_end = xml.find("</resolutions>")?;
    let res_start = xml[..res_end].rfind("<resolutions>").unwrap_or(0);
    let w_tag = format!("<width>{width}</width>");
    let h_tag = format!("<height>{height}</height>");

    let mut cursor = res_start;
    let mut found_existing = false;
    let mut best_upgrade: Option<(usize, usize)> = None;
    let mut highest_existing_fps = 0u32;

    while let Some(rel_open) = xml[cursor..res_end].find("<resolution>") {
        let open_idx = cursor + rel_open;
        let Some(rel_close) = xml[open_idx..res_end].find("</resolution>") else {
            break;
        };
        let close_idx = open_idx + rel_close + "</resolution>".len();
        let block = &xml[open_idx..close_idx];
        if block.contains(&w_tag) && block.contains(&h_tag) {
            found_existing = true;
            if let Some(rr_rel_open) = block.find("<refresh_rate>") {
                let val_start = open_idx + rr_rel_open + "<refresh_rate>".len();
                if let Some(rr_rel_close) = xml[val_start..close_idx].find("</refresh_rate>") {
                    let val_end = val_start + rr_rel_close;
                    if let Ok(existing_fps) = xml[val_start..val_end].trim().parse::<u32>() {
                        if existing_fps > highest_existing_fps {
                            highest_existing_fps = existing_fps;
                        }
                        if existing_fps < target_fps && best_upgrade.is_none() {
                            best_upgrade = Some((val_start, val_end));
                        }
                    }
                }
            }
        }
        cursor = close_idx;
    }

    if !found_existing {
        return None;
    }
    if highest_existing_fps >= target_fps {
        return Some(false);
    }
    if let Some((val_start, val_end)) = best_upgrade {
        xml.replace_range(val_start..val_end, &target_fps.to_string());
        return Some(true);
    }
    Some(false)
}

/// Ensures `(width, height, fps)` is present in a `vdd_settings.xml` file.
/// Respects `<CustomEdid>true</CustomEdid>` and avoids exceeding MttVDD's safe mode table limit.
/// Returns `Ok(true)` if the file was modified.
pub fn ensure_vdd_resolution_in_xml(
    xml_path: &Path,
    width: u32,
    height: u32,
    fps: Option<u32>,
) -> Result<bool> {
    if !xml_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(xml_path)?;
    // Strip UTF-8 BOM if present.
    let mut xml = raw.strip_prefix('\u{feff}').unwrap_or(&raw).to_string();
    let lower = xml.to_ascii_lowercase();
    if lower.contains("<customedid>true</customedid>") {
        return Ok(false);
    }

    let mut changed = raw.starts_with('\u{feff}');
    let target_fps = fps.unwrap_or(60).clamp(15, 480);

    // Ensure global refresh rate exists if `<global>` block is present.
    if let Some(global_end) = xml.find("</global>") {
        let global_start = xml[..global_end].rfind("<global>").unwrap_or(0);
        let global_slice = &xml[global_start..global_end];
        let tag = format!("<g_refresh_rate>{target_fps}</g_refresh_rate>");
        if !global_slice.contains(&tag) {
            xml.insert_str(global_end, &format!("  {tag}\n  "));
            changed = true;
        }
    }

    // Ensure resolution entry exists in `<resolutions>`.
    if let Some(res_end) = xml.find("</resolutions>") {
        if let Some(upgraded) =
            upgrade_existing_resolution_refresh_rate_in_str(&mut xml, width, height, target_fps)
        {
            if upgraded {
                changed = true;
            }
        } else {
            let _ = res_end;
            let (pruned, remaining) =
                prune_excess_vdd_resolutions_in_str(&mut xml, MAX_SAFE_VDD_RESOLUTIONS.saturating_sub(1));
            if pruned {
                changed = true;
            }
            if remaining >= MAX_SAFE_VDD_RESOLUTIONS {
                eprintln!(
                    "WARN: skipping insertion of {width}x{height}@{target_fps}Hz; vdd_settings.xml has {remaining} unmarked user entries (cap {MAX_SAFE_VDD_RESOLUTIONS})"
                );
            } else {
                let insert_at = xml.find("</resolutions>").unwrap_or(xml.len());
                let entry = format!(
                    "  <resolution>\n      <width>{width}</width>\n      <height>{height}</height>\n      <refresh_rate>{target_fps}</refresh_rate>\n    </resolution>\n  "
                );
                xml.insert_str(insert_at, &entry);
                changed = true;
            }
        }
    }

    if !changed {
        return Ok(false);
    }

    atomic_write(xml_path, xml.as_bytes())?;
    Ok(true)
}

/// Maximum number of dynamically injected free-window custom modes retained in
/// `vdd_settings.xml` at any time so the driver mode table never grows unbounded.
pub const MAX_DYNAMIC_CUSTOM_MODES: usize = 8;

/// XML marker identifying dynamically injected free-window custom modes so they
/// can be bounded and evicted FIFO without disturbing curated or user-configured presets.
const DYNAMIC_CUSTOM_MODE_MARKER: &str = "<!-- piulink-dynamic-custom -->";

/// Ensures a custom `(width, height, fps)` mode is registered in the host's `vdd_settings.xml`.
/// Routes through the bounded dynamic custom-mode helper so runtime additions stay capped.
pub fn ensure_vdd_custom_mode(width: u32, height: u32, fps: Option<u32>) -> Result<bool> {
    inject_vdd_dynamic_custom_mode(width, height, fps)
}

/// Injects an aligned non-standard `(width, height, fps)` free-window mode into
/// `xml_path` using an atomic write and a bounded FIFO custom-mode pool
/// (`max_custom_modes`).
///
/// - Deduplicates against all existing `<resolution>` entries (curated or dynamic).
/// - Evicts the oldest `<!-- piulink-dynamic-custom -->` entries when the pool
///   would exceed `max_custom_modes`, never touching curated or user presets.
/// - Respects `<CustomEdid>true</CustomEdid>`.
/// - Returns `Ok(true)` if the XML file was modified.
pub fn inject_vdd_dynamic_custom_mode_in_xml(
    xml_path: &Path,
    width: u32,
    height: u32,
    fps: Option<u32>,
    max_custom_modes: usize,
) -> Result<bool> {
    if !xml_path.is_file() || max_custom_modes == 0 {
        return Ok(false);
    }
    let raw = fs::read_to_string(xml_path)?;
    let mut xml = raw.strip_prefix('\u{feff}').unwrap_or(&raw).to_string();
    if xml.to_ascii_lowercase().contains("<customedid>true</customedid>") {
        return Ok(false);
    }

    let aligned_w = (width & !1).clamp(640, 8192);
    let aligned_h = (height & !1).clamp(360, 8192);
    let target_fps = fps.unwrap_or(60).clamp(15, 480);

    let mut changed = raw.starts_with('\u{feff}');

    if let Some(global_end) = xml.find("</global>") {
        let global_start = xml[..global_end].rfind("<global>").unwrap_or(0);
        let global_slice = &xml[global_start..global_end];
        let tag = format!("<g_refresh_rate>{target_fps}</g_refresh_rate>");
        if !global_slice.contains(&tag) {
            xml.insert_str(global_end, &format!("  {tag}\n  "));
            changed = true;
        }
    }

    let Some(res_end) = xml.find("</resolutions>") else {
        if changed {
            atomic_write(xml_path, xml.as_bytes())?;
        }
        return Ok(changed);
    };
    if let Some(upgraded) = upgrade_existing_resolution_refresh_rate_in_str(
        &mut xml,
        aligned_w,
        aligned_h,
        target_fps,
    ) {
        if upgraded {
            changed = true;
        }
        if changed {
            atomic_write(xml_path, xml.as_bytes())?;
        }
        return Ok(changed);
    }
    let res_start = xml[..res_end].rfind("<resolutions>").unwrap_or(0);

    // Collect byte spans (relative to `xml`) of all dynamic custom `<resolution>...</resolution>` blocks.
    let mut dynamic_spans: Vec<(usize, usize)> = Vec::new();
    let mut cursor = res_start;
    while let Some(rel_open) = xml[cursor..res_end].find("<resolution>") {
        let open_idx = cursor + rel_open;
        let Some(rel_close) = xml[open_idx..res_end].find("</resolution>") else {
            break;
        };
        let close_idx = open_idx + rel_close + "</resolution>".len();
        if xml[open_idx..close_idx].contains(DYNAMIC_CUSTOM_MODE_MARKER) {
            // Also trim leading spaces/newlines belonging to this block so the XML stays tidy.
            let mut trim_start = open_idx;
            while trim_start > res_start && matches!(xml.as_bytes()[trim_start - 1], b' ' | b'\t') {
                trim_start -= 1;
            }
            let mut trim_end = close_idx;
            if xml[trim_end..].starts_with("\r\n") {
                trim_end += 2;
            } else if xml[trim_end..].starts_with('\n') {
                trim_end += 1;
            }
            dynamic_spans.push((trim_start, trim_end));
        }
        cursor = close_idx;
    }

    // Dry-run FIFO eviction + cap pruning on a clone so we never evict existing
    // dynamic/curated modes when the new mode must be skipped due to unmarked user entries.
    let mut candidate = xml.clone();
    let to_evict = dynamic_spans
        .len()
        .saturating_add(1)
        .saturating_sub(max_custom_modes);
    if to_evict > 0 {
        for &(start, end) in dynamic_spans.iter().take(to_evict).rev() {
            candidate.replace_range(start..end, "");
        }
    }

    // Also enforce the overall MttVDD safe resolution cap before inserting.
    let (_, remaining) = prune_excess_vdd_resolutions_in_str(
        &mut candidate,
        MAX_SAFE_VDD_RESOLUTIONS.saturating_sub(1),
    );
    if remaining >= MAX_SAFE_VDD_RESOLUTIONS {
        eprintln!(
            "WARN: skipping dynamic mode {aligned_w}x{aligned_h}@{target_fps}Hz; vdd_settings.xml has {remaining} unmarked user entries (cap {MAX_SAFE_VDD_RESOLUTIONS})"
        );
        if changed {
            atomic_write(xml_path, xml.as_bytes())?;
        }
        return Ok(changed);
    }

    xml = candidate;

    let insert_at = xml.find("</resolutions>").unwrap_or(xml.len());
    let entry = format!(
        "  <resolution>\n      {DYNAMIC_CUSTOM_MODE_MARKER}\n      <width>{aligned_w}</width>\n      <height>{aligned_h}</height>\n      <refresh_rate>{target_fps}</refresh_rate>\n    </resolution>\n  "
    );
    xml.insert_str(insert_at, &entry);
    atomic_write(xml_path, xml.as_bytes())?;
    Ok(true)
}

/// Injects a bounded dynamic custom `(width, height, fps)` mode into the host's
/// `vdd_settings.xml` using `MAX_DYNAMIC_CUSTOM_MODES`.
pub fn inject_vdd_dynamic_custom_mode(width: u32, height: u32, fps: Option<u32>) -> Result<bool> {
    let xml_path = get_vdd_settings_dir().join("vdd_settings.xml");
    inject_vdd_dynamic_custom_mode_in_xml(
        &xml_path,
        width,
        height,
        fps,
        MAX_DYNAMIC_CUSTOM_MODES,
    )
}

/// Diagnostic outcome of a dynamic MttVDD mode refresh and live mode-table verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VddModeRefreshStatus {
    /// No active MttVDD monitor (`count > 0`) was configured in `vdd_settings.xml`.
    SkippedNoActiveMonitor,
    /// XML count matched, `SETDISPLAYCOUNT` was dispatched, and the target
    /// `(width, height)` mode was verified in the live OS display mode table.
    VerifiedInModeTable,
    /// XML count matched and `SETDISPLAYCOUNT` was dispatched, but the target
    /// `(width, height)` mode was not observed in the live OS display mode table
    /// within the verification window (XML-updated only).
    XmlUpdatedOnly,
}

impl VddModeRefreshStatus {
    /// Returns `true` only when the refreshed mode was verified in the live mode table.
    pub const fn is_verified(self) -> bool {
        matches!(self, Self::VerifiedInModeTable)
    }

    /// Short machine-readable diagnostic label for logs and telemetry.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SkippedNoActiveMonitor => "skipped_no_active_monitor",
            Self::VerifiedInModeTable => "verified_in_mode_table",
            Self::XmlUpdatedOnly => "xml_updated_only",
        }
    }
}

/// Checks whether `(width, height)` (and optional `fps`) is present in `xml_path`.
pub fn verify_vdd_mode_in_xml(
    xml_path: &Path,
    width: u32,
    height: u32,
    fps: Option<u32>,
) -> Result<bool> {
    if !xml_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(xml_path)?;
    let xml = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let Some(res_end) = xml.find("</resolutions>") else {
        return Ok(false);
    };
    let res_start = xml[..res_end].rfind("<resolutions>").unwrap_or(0);
    let res_slice = &xml[res_start..res_end];
    let aligned_w = (width & !1).clamp(640, 8192);
    let aligned_h = (height & !1).clamp(360, 8192);
    let w_tag = format!("<width>{aligned_w}</width>");
    let h_tag = format!("<height>{aligned_h}</height>");
    let fps_tag = fps.map(|f| format!("<refresh_rate>{}</refresh_rate>", f.clamp(15, 480)));
    Ok(res_slice.split("</resolution>").any(|block| {
        block.contains(&w_tag)
            && block.contains(&h_tag)
            && fps_tag.as_ref().is_none_or(|tag| block.contains(tag))
    }))
}

/// Returns the sorted (descending, deduplicated) refresh rates currently exposed
/// by Windows for `(width, height)` on `device_name`.
#[cfg(windows)]
pub fn supported_refresh_rates_for_resolution(
    device_name: &str,
    width: u32,
    height: u32,
) -> Vec<u32> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW};

    let dev_wide: Vec<u16> = OsStr::new(device_name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut rates = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), idx, &mut dm) } == 0 {
            break;
        }
        if dm.dmPelsWidth == width && dm.dmPelsHeight == height && dm.dmDisplayFrequency > 1 {
            rates.push(dm.dmDisplayFrequency);
        }
        idx = idx.saturating_add(1);
    }
    rates.sort_unstable_by(|a, b| b.cmp(a));
    rates.dedup();
    rates
}

#[cfg(not(windows))]
pub fn supported_refresh_rates_for_resolution(
    _device_name: &str,
    _width: u32,
    _height: u32,
) -> Vec<u32> {
    Vec::new()
}

#[cfg(windows)]
fn is_mode_present_on_device(
    device_name: &str,
    width: u32,
    height: u32,
    fps: Option<u32>,
) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplaySettingsW, DEVMODEW};

    let dev_wide: Vec<u16> = OsStr::new(device_name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut idx = 0u32;
    loop {
        let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), idx, &mut dm) } == 0 {
            return false;
        }
        let fps_matches =
            fps.is_none_or(|hz| (dm.dmDisplayFrequency as i64 - hz as i64).abs() <= 1);
        if dm.dmPelsWidth == width && dm.dmPelsHeight == height && fps_matches {
            return true;
        }
        idx = idx.saturating_add(1);
    }
}

#[cfg(not(windows))]
fn is_mode_present_on_device(
    _device_name: &str,
    _width: u32,
    _height: u32,
    _fps: Option<u32>,
) -> bool {
    false
}

/// Triggers an MttVDD driver mode table refresh by re-sending the active
/// `SETDISPLAYCOUNT` over `MTTVirtualDisplayPipe`.
pub fn refresh_vdd_display_modes() -> Result<bool> {
    if let Some(count) = get_vdd_monitor_count().filter(|&c| c > 0) {
        set_vdd_monitor_count(count)?;
        return Ok(true);
    }
    Ok(false)
}

/// Refreshes MttVDD display modes (keeping the XML monitor-count check) and polls
/// `is_mode_visible` to distinguish a mode verified in the live driver mode table
/// (`VerifiedInModeTable`) from an XML-only refresh (`XmlUpdatedOnly`).
pub fn refresh_and_verify_vdd_mode_with<FReadCount, FSendCount, FModeVisible>(
    width: u32,
    height: u32,
    fps: Option<u32>,
    mut read_xml_count: FReadCount,
    mut send_monitor_count: FSendCount,
    mut is_mode_visible: FModeVisible,
    max_polls: usize,
    poll_interval: std::time::Duration,
) -> Result<VddModeRefreshStatus>
where
    FReadCount: FnMut() -> Option<u32>,
    FSendCount: FnMut(u32) -> Result<()>,
    FModeVisible: FnMut(u32, u32, Option<u32>) -> bool,
{
    let Some(count) = read_xml_count().filter(|&c| c > 0) else {
        return Ok(VddModeRefreshStatus::SkippedNoActiveMonitor);
    };
    send_monitor_count(count)?;
    let aligned_w = (width & !1).clamp(640, 8192);
    let aligned_h = (height & !1).clamp(360, 8192);
    let target_fps = fps.map(|f| f.clamp(15, 480));
    let attempts = max_polls.max(1);
    for attempt in 0..attempts {
        if is_mode_visible(aligned_w, aligned_h, target_fps) {
            return Ok(VddModeRefreshStatus::VerifiedInModeTable);
        }
        if attempt + 1 < attempts && !poll_interval.is_zero() {
            std::thread::sleep(poll_interval);
        }
    }
    Ok(VddModeRefreshStatus::XmlUpdatedOnly)
}

/// Refreshes MttVDD display modes via `SETDISPLAYCOUNT` (retaining the XML count
/// check) and polls `EnumDisplaySettingsW` on `device_name` so callers know whether
/// `(width, height, fps)` was verified in the live mode table or only updated in XML.
pub fn refresh_and_verify_vdd_mode(
    device_name: &str,
    width: u32,
    height: u32,
    fps: Option<u32>,
) -> Result<VddModeRefreshStatus> {
    refresh_and_verify_vdd_mode_with(
        width,
        height,
        fps,
        get_vdd_monitor_count,
        set_vdd_monitor_count,
        |w, h, hz| is_mode_present_on_device(device_name, w, h, hz),
        10,
        std::time::Duration::from_millis(50),
    )
}

/// Ensures curated streaming resolutions and refresh rates (60/90/120/144 Hz) exist in `vdd_settings.xml`.
pub fn ensure_vdd_curated_settings() -> Result<bool> {
    let xml_path = get_vdd_settings_dir().join("vdd_settings.xml");
    ensure_curated_modes(&xml_path)
}

/// Pre-registered virtual display resolution presets spanning common desktop,
/// laptop, ultrawide, and tablet aspect ratios (16:9, 16:10, 3:2, 21:9, 4:3)
/// so 95%+ of fullscreen/maximized transitions switch instantaneously via
/// `ChangeDisplaySettingsExW(..., CDS_FULLSCREEN)` without driver reload.
pub const COMMON_ASPECT_PRESETS: &[(u32, u32)] = &[
    // 16:9
    (1280, 720),
    (1920, 1080),
    (2560, 1440),
    (3840, 2160),
    // 16:10 (MacBook / modern laptops)
    (1920, 1200),
    (2560, 1600),
    (2880, 1800),
    // 3:2 (Surface / ultrabooks)
    (2256, 1504),
    (3000, 2000),
    // 21:9 (Ultrawide)
    (2560, 1080),
    (3440, 1440),
    // 4:3 (iPad / classic)
    (2048, 1536),
    (2732, 2048),
    // Portrait / vertical workstation
    (1440, 2160),
];

/// Maximum `<resolution>` entries safe for MttVDD v2.35.0 (`mttvdd.dll` crashes with
/// `0xC0000005` `WUDFUnhandledException` when `vdd_settings.xml` bloats past ~20 entries).
const MAX_SAFE_VDD_RESOLUTIONS: usize = 12;

/// Compact core resolutions ensured in `vdd_settings.xml` without overflowing MttVDD's mode table.
const CURATED_CORE_RESOLUTIONS: &[(u32, u32)] = &[
    (1280, 720),
    (1920, 1080),
    (1920, 1200),
    (2560, 1440),
    (2560, 1600),
    (3840, 2160),
    (1440, 2160),
];

fn ensure_global_refresh_rate_in_xml(xml_path: &Path, fps: u32) -> Result<bool> {
    if !xml_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(xml_path)?;
    let mut xml = raw.strip_prefix('\u{feff}').unwrap_or(&raw).to_string();
    if xml.to_ascii_lowercase().contains("<customedid>true</customedid>") {
        return Ok(false);
    }
    let Some(global_end) = xml.find("</global>") else {
        return Ok(false);
    };
    let global_start = xml[..global_end].rfind("<global>").unwrap_or(0);
    let global_slice = &xml[global_start..global_end];
    let tag = format!("<g_refresh_rate>{fps}</g_refresh_rate>");
    if global_slice.contains(&tag) {
        return Ok(false);
    }
    xml.insert_str(global_end, &format!("  {tag}\n  "));
    atomic_write(xml_path, xml.as_bytes())?;
    Ok(true)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolutionEntryKind {
    Dynamic,
    Curated,
    User,
}

fn classify_resolution_block(block: &str) -> ResolutionEntryKind {
    if block.contains(DYNAMIC_CUSTOM_MODE_MARKER) {
        return ResolutionEntryKind::Dynamic;
    }
    let is_curated = CURATED_CORE_RESOLUTIONS.iter().any(|&(w, h)| {
        let w_tag = format!("<width>{w}</width>");
        let h_tag = format!("<height>{h}</height>");
        block.contains(&w_tag) && block.contains(&h_tag)
    });
    if is_curated {
        ResolutionEntryKind::Curated
    } else {
        ResolutionEntryKind::User
    }
}

/// Prunes `<resolution>` blocks in `xml` down to at most `max_entries`.
/// Evicts dynamic-marked entries first (oldest FIFO), then curated entries (oldest FIFO).
/// Never silently deletes unmarked user entries; emits a warning if still over `max_entries`.
/// Returns `(modified, remaining_count)`.
fn prune_excess_vdd_resolutions_in_str(xml: &mut String, max_entries: usize) -> (bool, usize) {
    let Some(res_end) = xml.find("</resolutions>") else {
        return (false, 0);
    };
    let res_start = xml[..res_end].rfind("<resolutions>").unwrap_or(0);
    let mut spans: Vec<(usize, usize, ResolutionEntryKind)> = Vec::new();
    let mut cursor = res_start;
    while let Some(rel_open) = xml[cursor..res_end].find("<resolution>") {
        let open_idx = cursor + rel_open;
        let Some(rel_close) = xml[open_idx..res_end].find("</resolution>") else {
            break;
        };
        let close_idx = open_idx + rel_close + "</resolution>".len();
        let kind = classify_resolution_block(&xml[open_idx..close_idx]);
        let mut trim_start = open_idx;
        while trim_start > res_start && matches!(xml.as_bytes()[trim_start - 1], b' ' | b'\t') {
            trim_start -= 1;
        }
        let mut trim_end = close_idx;
        if xml[trim_end..].starts_with("\r\n") {
            trim_end += 2;
        } else if xml[trim_end..].starts_with('\n') {
            trim_end += 1;
        }
        spans.push((trim_start, trim_end, kind));
        cursor = close_idx;
    }
    if spans.len() <= max_entries {
        return (false, spans.len());
    }

    let mut need_to_remove = spans.len() - max_entries;
    let mut remove_indices: Vec<usize> = Vec::new();
    for target_kind in [ResolutionEntryKind::Dynamic, ResolutionEntryKind::Curated] {
        for (idx, &(_, _, kind)) in spans.iter().enumerate() {
            if need_to_remove == 0 {
                break;
            }
            if kind == target_kind {
                remove_indices.push(idx);
                need_to_remove -= 1;
            }
        }
    }

    let remaining = spans.len() - remove_indices.len();
    if remaining > max_entries {
        eprintln!(
            "WARN: vdd_settings.xml still has {remaining} resolution entries (cap {max_entries}); preserving unmarked user entries"
        );
    }

    if remove_indices.is_empty() {
        return (false, remaining);
    }

    remove_indices.sort_unstable_by(|a, b| b.cmp(a));
    for idx in remove_indices {
        let (start, end, _) = spans[idx];
        xml.replace_range(start..end, "");
    }
    (true, remaining)
}

fn prune_excess_vdd_resolutions(xml_path: &Path) -> Result<bool> {
    if !xml_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(xml_path)?;
    let mut xml = raw.strip_prefix('\u{feff}').unwrap_or(&raw).to_string();
    if xml.to_ascii_lowercase().contains("<customedid>true</customedid>") {
        return Ok(false);
    }
    let (changed, _) = prune_excess_vdd_resolutions_in_str(&mut xml, MAX_SAFE_VDD_RESOLUTIONS);
    if !changed {
        return Ok(false);
    }
    atomic_write(xml_path, xml.as_bytes())?;
    Ok(true)
}

fn ensure_curated_modes(xml_path: &Path) -> Result<bool> {
    if !xml_path.is_file() {
        return Ok(false);
    }
    let mut any_changed = prune_excess_vdd_resolutions(xml_path)?;
    for fps in [60, 90, 120, 144] {
        if ensure_global_refresh_rate_in_xml(xml_path, fps)? {
            any_changed = true;
        }
    }
    for &(w, h) in CURATED_CORE_RESOLUTIONS {
        if ensure_vdd_resolution_in_xml(xml_path, w, h, Some(60))? {
            any_changed = true;
        }
    }
    if prune_excess_vdd_resolutions(xml_path)? {
        any_changed = true;
    }
    Ok(any_changed)
}

/// Copies `vdd_settings.xml` from the driver directory beside `inf_path` into `target_dir`
/// and ensures our curated resolutions and refresh rates are present.
pub fn provision_vdd_settings_from_dir(inf_path: &Path, target_dir: &Path) -> Result<bool> {
    let target_xml = target_dir.join("vdd_settings.xml");
    if !target_xml.is_file() {
        if let Some(inf_dir) = inf_path.parent() {
            let packaged = inf_dir.join("vdd_settings.xml");
            if packaged.is_file() {
                fs::create_dir_all(target_dir)?;
                fs::copy(&packaged, &target_xml)?;
            }
        }
    }
    ensure_curated_modes(&target_xml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inject_vdd_dynamic_custom_mode_does_not_evict_when_unmarked_entries_hit_cap() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-vdd-dryrun-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let xml_path = dir.join("vdd_settings.xml");

        let mut resolutions = String::new();
        // Add MAX_SAFE_VDD_RESOLUTIONS non-curated unmarked user entries so insertion must be skipped.
        for i in 0..MAX_SAFE_VDD_RESOLUTIONS {
            let w = 1312 + (i as u32) * 16;
            resolutions.push_str(&format!(
                "  <resolution>\n    <width>{w}</width>\n    <height>776</height>\n    <refresh_rate>60</refresh_rate>\n  </resolution>\n"
            ));
        }
        // Plus one existing dynamic custom mode that must NOT be evicted when the new mode is skipped.
        resolutions.push_str(&format!(
            "  <resolution>\n    {DYNAMIC_CUSTOM_MODE_MARKER}\n    <width>2340</width>\n    <height>1080</height>\n    <refresh_rate>60</refresh_rate>\n  </resolution>\n"
        ));

        let initial = format!(
            "<vdd_settings>\n  <global>\n    <g_refresh_rate>60</g_refresh_rate>\n  </global>\n  <resolutions>\n{resolutions}  </resolutions>\n</vdd_settings>\n"
        );
        fs::write(&xml_path, &initial).unwrap();

        let changed =
            inject_vdd_dynamic_custom_mode_in_xml(&xml_path, 2560, 1080, Some(60), 1).unwrap();
        assert!(!changed);
        let after = fs::read_to_string(&xml_path).unwrap();
        assert!(
            after.contains("<width>2340</width>"),
            "existing dynamic custom mode should not be evicted when new mode is skipped"
        );
        assert!(
            !after.contains("<width>2560</width>"),
            "new mode should not be inserted when unmarked entries are at cap"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inject_vdd_dynamic_custom_mode_upgrades_existing_resolution_refresh_rate_in_place() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-vdd-upgrade-hz-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let xml_path = dir.join("vdd_settings.xml");

        let initial = "<vdd_settings>\n  <global>\n    <g_refresh_rate>60</g_refresh_rate>\n  </global>\n  <resolutions>\n    <resolution>\n      <width>2560</width>\n      <height>1600</height>\n      <refresh_rate>60</refresh_rate>\n    </resolution>\n  </resolutions>\n</vdd_settings>\n";
        fs::write(&xml_path, initial).unwrap();

        let changed =
            inject_vdd_dynamic_custom_mode_in_xml(&xml_path, 2560, 1600, Some(144), 8).unwrap();
        assert!(changed);
        let after = fs::read_to_string(&xml_path).unwrap();
        assert_eq!(
            after.matches("<resolution>").count(),
            1,
            "should upgrade existing 2560x1600 node in-place instead of duplicating it"
        );
        assert!(after.contains("<refresh_rate>144</refresh_rate>"));
        assert!(after.contains("<g_refresh_rate>144</g_refresh_rate>"));
        assert!(after.contains("<g_refresh_rate>60</g_refresh_rate>"));

        // Requesting a lower refresh rate afterwards must not duplicate or downgrade.
        let changed_again =
            inject_vdd_dynamic_custom_mode_in_xml(&xml_path, 2560, 1600, Some(60), 8).unwrap();
        assert!(!changed_again);
        let _ = fs::remove_dir_all(&dir);
    }
}
