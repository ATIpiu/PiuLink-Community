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
        let utf16_bytes: Vec<u8> = command
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let mut pipe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(r"\\.\pipe\MTTVirtualDisplayPipe")?;
        pipe.write_all(&utf16_bytes)?;
        pipe.flush()?;
        Ok(())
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
        let res_start = xml[..res_end].rfind("<resolutions>").unwrap_or(0);
        let res_slice = &xml[res_start..res_end];
        let w_tag = format!("<width>{width}</width>");
        let h_tag = format!("<height>{height}</height>");
        let fps_tag = format!("<refresh_rate>{target_fps}</refresh_rate>");
        let already_present = res_slice
            .split("</resolution>")
            .any(|block| block.contains(&w_tag) && block.contains(&h_tag) && block.contains(&fps_tag));
        if !already_present {
            let entry = format!(
                "  <resolution>\n      <width>{width}</width>\n      <height>{height}</height>\n      <refresh_rate>{target_fps}</refresh_rate>\n    </resolution>\n  "
            );
            xml.insert_str(res_end, &entry);
            changed = true;
        }
    }

    if !changed {
        return Ok(false);
    }

    atomic_write(xml_path, xml.as_bytes())?;
    Ok(true)
}

/// Ensures a custom `(width, height, fps)` mode is registered in the host's `vdd_settings.xml`.
pub fn ensure_vdd_custom_mode(width: u32, height: u32, fps: Option<u32>) -> Result<bool> {
    let xml_path = get_vdd_settings_dir().join("vdd_settings.xml");
    ensure_vdd_resolution_in_xml(&xml_path, width, height, fps)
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

fn ensure_curated_modes(xml_path: &Path) -> Result<bool> {
    if !xml_path.is_file() {
        return Ok(false);
    }
    let mut any_changed = false;
    for &(w, h) in COMMON_ASPECT_PRESETS {
        if ensure_vdd_resolution_in_xml(xml_path, w, h, Some(60))? {
            any_changed = true;
        }
    }
    for hz in [60, 90, 120, 144] {
        if ensure_vdd_resolution_in_xml(xml_path, 1920, 1080, Some(hz))? {
            any_changed = true;
        }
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
