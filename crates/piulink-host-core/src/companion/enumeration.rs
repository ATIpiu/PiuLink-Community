use super::types::*;
use crate::display_topology::{
    active_monitor_friendly_names, active_session_output_keys, get_display_scale,
};
use anyhow::Result;

use std::time::Duration;

/// Returns `true` when at least one active non-virtual (physical) display is attached on Windows.
/// On non-Windows targets, returns `true` so cross-platform host-core checks stay unaffected.
pub fn has_active_physical_display() -> bool {
    #[cfg(windows)]
    {
        enumerate_windows_displays()
            .into_iter()
            .any(|d| !d.is_virtual)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// A Host is display-ready only when it has an active physical display OR PiuLink's
/// designated virtual display driver (`PiuLink Virtual Display` / `MttVDD`) installed.
pub fn is_host_display_ready(has_physical_display: bool, vdd_installed: bool) -> bool {
    has_physical_display || vdd_installed
}

pub(super) fn fallback_headless_display() -> CompanionDisplay {
    CompanionDisplay {
        capture_index: 0,
        device_id: "headless-fallback".to_string(),
        name: "Headless Fallback Display".to_string(),
        windows_name: r"\\.\DISPLAY1".to_string(),
        session_output_key: None,
        bounds: Some(CompanionBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }),
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        is_primary: true,
        is_virtual: false,
        scale_percent: Some(100),
        scale_options: vec![100, 125, 150, 175, 200],
        modes: vec![CompanionDisplayMode {
            width: 1920,
            height: 1080,
            fps: 60,
        }],
        is_selected: true,
    }
}

fn deterministic_display_uuid(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
}

pub(super) fn apply_stream_display_ids(
    displays: &mut [CompanionDisplay],
    stream_displays: Option<&[crate::stream_admin::StreamAdminDisplay]>,
) {
    for d in displays.iter_mut() {
        if let Some(sd) = stream_displays.and_then(|list| {
            list.iter()
                .find(|s| !s.display_name.is_empty() && s.display_name.eq_ignore_ascii_case(&d.windows_name))
        }) {
            d.device_id = sd.device_id.clone();
        } else if uuid::Uuid::parse_str(&d.device_id).is_err() {
            let seed = format!("{}|{}", d.windows_name, d.device_id);
            d.device_id = deterministic_display_uuid(&seed);
        }
    }
}

/// Enumerates live active Windows displays using Win32 `EnumDisplayDevicesW` and
/// `EnumDisplaySettingsW(ENUM_CURRENT_SETTINGS)`. Falls back gracefully to a single
/// headless placeholder display only if no active displays exist (e.g. headless / Session 0).
pub fn enumerate_displays() -> Vec<CompanionDisplay> {
    enumerate_displays_for_host(None, false)
}

fn enumerate_displays_for_host(host_fp: Option<&str>, exclusive_retry: bool) -> Vec<CompanionDisplay> {
    #[cfg(windows)]
    {
        let mut live = enumerate_windows_displays();
        if !live.is_empty() {
            let stream_displays = crate::stream_admin::get_stream_state(host_fp)
                .ok()
                .map(|st| st.displays);
            if exclusive_retry {
                // Never send a locally generated placeholder UUID on retry.
                // Check the CCD binding again after the admin round trip: a
                // GDI source can be reassigned while PnP is still settling.
                let [only] = live.as_slice() else { return Vec::new() };
                let mut active = stream_displays.iter().flatten().filter(|d| !d.display_name.is_empty());
                let Some(row) = active.next() else { return Vec::new() };
                if active.next().is_some()
                    || !row.display_name.eq_ignore_ascii_case(&only.windows_name)
                    || uuid::Uuid::parse_str(&row.device_id).is_err()
                {
                    return Vec::new();
                }
                if let Some(key) = &only.session_output_key {
                    let keys = active_session_output_keys();
                    let [(name, current)] = keys.as_slice() else { return Vec::new() };
                    if key != current || !name.eq_ignore_ascii_case(&only.windows_name) {
                        return Vec::new();
                    }
                }
            }
            apply_stream_display_ids(&mut live, stream_displays.as_deref());
            return live;
        }
    }
    vec![fallback_headless_display()]
}

#[cfg(windows)]
fn wide_buf_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

impl CompanionDisplay {
    // PnP can publish a new engine UUID after the first local inventory. Only
    // the same CCD target can authorize an ID change, never a reused GDI name.
    pub(crate) fn exclusive_virtual_target<'a>(&self, displays: &'a [Self]) -> Option<&'a Self> {
        let [only] = displays else { return None };
        if !self.is_virtual || !only.is_virtual || only.device_id.is_empty() {
            return None;
        }
        let same = match self.session_output_key.as_deref().filter(|key| !key.is_empty()) {
            Some(key) => only.session_output_key.as_deref() == Some(key),
            None => self.device_id.eq_ignore_ascii_case(&only.device_id),
        };
        same.then_some(only)
    }
}

pub(super) fn live_switch_capture_with_retry(
    host_fp: Option<&str>,
    session_id: &str,
    peer_fp: &str,
    output_id: &str,
    desired: Option<(u32, u32, u32)>,
) -> Result<(u32, u32, u32)> {
    retry_live_capture(host_fp, |_| {
        crate::stream_admin::live_switch_capture(host_fp, session_id, peer_fp, output_id, desired)
    })
}

pub(super) fn live_switch_super_screen_with_retry(
    host_fp: Option<&str>,
    session_id: &str,
    peer_fp: &str,
    target: &CompanionDisplay,
    desired: (u32, u32, u32),
) -> Result<((u32, u32, u32), CompanionDisplay)> {
    retry_live_capture(host_fp, |retry| {
        let fresh;
        let display = if retry {
            fresh = enumerate_displays_for_host(host_fp, true);
            target.exclusive_virtual_target(&fresh)
                .ok_or_else(|| anyhow::anyhow!("exclusive virtual target not ready"))?
        } else {
            target
        };
        let video = crate::stream_admin::live_switch_capture(
            host_fp, session_id, peer_fp, &display.device_id, Some(desired),
        )?;
        Ok((video, display.clone()))
    })
}

fn retry_live_capture<T>(
    host_fp: Option<&str>,
    mut switch: impl FnMut(bool) -> Result<T>,
) -> Result<T> {
    let mut last_err = anyhow::anyhow!("not_attempted");
    for attempt in 0..16 {
        if attempt > 0 {
            let delay_ms = if attempt < 8 { 60 } else { 120 };
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        match switch(attempt > 0) {
            Ok(v) => return Ok(v),
            Err(err) => {
                let retryable = err.to_string().contains("failed with HTTP")
                    || crate::stream_admin::get_stream_state(host_fp).is_ok();
                last_err = err;
                if !retryable {
                    break;
                }
            }
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod capture_retry_tests {
    use super::*;

    #[test]
    fn exclusive_retry_tracks_new_engine_id_for_same_ccd_target() {
        let mut target = fallback_headless_display();
        target.is_virtual = true;
        target.session_output_key = Some("same-target".into());
        let mut fresh = target.clone();
        fresh.device_id = "engine-id".into();
        fresh.windows_name = "new-source".into();
        let mut attempts = 0;
        let selected = retry_live_capture(None, |retry| {
            attempts += 1;
            if !retry {
                anyhow::bail!("capture failed with HTTP 400");
            }
            let current = target.exclusive_virtual_target(std::slice::from_ref(&fresh)).unwrap();
            Ok(current.device_id.clone())
        }).unwrap();
        assert_eq!(selected, "engine-id");
        assert_eq!(attempts, 2);
    }

    #[test]
    fn exclusive_retry_rejects_reused_gdi_names_and_ambiguous_targets() {
        let mut target = fallback_headless_display();
        target.is_virtual = true;
        let mut replacement = target.clone();
        replacement.device_id = "other".into();
        assert!(target.exclusive_virtual_target(&[replacement.clone()]).is_none());
        target.session_output_key = Some("a".into());
        replacement.session_output_key = Some("b".into());
        assert!(target.exclusive_virtual_target(&[replacement.clone()]).is_none());
        replacement.session_output_key = Some("a".into());
        assert!(target.exclusive_virtual_target(&[target.clone(), replacement.clone()]).is_none());
        replacement.is_virtual = false;
        assert!(target.exclusive_virtual_target(&[replacement]).is_none());
        assert!(target.exclusive_virtual_target(&[]).is_none());
    }
}

#[cfg(windows)]
pub(super) fn detect_preexisting_virtual_display(
    virtual_extension_active: bool,
    displays: &[CompanionDisplay],
    managed_vdd_active: bool,
    _vdd_enabled: bool,
) -> bool {
    // An idle-enabled MttVDD PnP device (SETDISPLAYCOUNT 0) is NOT an attached
    // virtual desktop display; only treat it as preexisting when a virtual
    // monitor is actually active or extension mode is explicitly on.
    virtual_extension_active
        || managed_vdd_active
        || displays.iter().any(|d| d.is_virtual)
}

pub(super) fn is_virtual_display_descriptor(adapter: &str, monitor: &str, device_id: &str) -> bool {
    let combined = format!(
        "{} {} {}",
        adapter.to_ascii_lowercase(),
        monitor.to_ascii_lowercase(),
        device_id.to_ascii_lowercase()
    );
    [
        "virtual",
        "mttvdd",
        "vdd",
        "idd",
        "indirect display",
        "parsec",
        "spacedesk",
        "sudoscreen",
        "gameviewer",
        "orayidd",
        "honor",
        "sunshine",
        "apollo",
        "amyuni",
        "mumu",
        "microsoft remote display",
        "rdpudd",
        "microsoft basic display",
        "basic display adapter",
        "基本显示适配器",
    ]
    .iter()
    .any(|kw| combined.contains(kw))
}

#[cfg(windows)]
fn enumerate_windows_displays() -> Vec<CompanionDisplay> {
    use std::collections::BTreeSet;
    use std::mem::size_of;
    use std::ptr::null;
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, EnumDisplaySettingsW, DEVMODEW, DISPLAY_DEVICEW,
        DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_MIRRORING_DRIVER, DISPLAY_DEVICE_PRIMARY_DEVICE,
        ENUM_CURRENT_SETTINGS,
    };

    let output_keys = active_session_output_keys();
    let friendly_names = active_monitor_friendly_names();
    let mut displays = Vec::new();
    let mut dev_num: u32 = 0;

    loop {
        let mut dd: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        dd.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        let ok = unsafe { EnumDisplayDevicesW(null(), dev_num, &mut dd, 0) };
        if ok == 0 {
            break;
        }
        dev_num = dev_num.saturating_add(1);

        let flags = dd.StateFlags;
        if (flags & DISPLAY_DEVICE_ACTIVE) == 0 || (flags & DISPLAY_DEVICE_MIRRORING_DRIVER) != 0 {
            continue;
        }

        let windows_name = wide_buf_to_string(&dd.DeviceName);
        if windows_name.is_empty() {
            continue;
        }
        let adapter_name = wide_buf_to_string(&dd.DeviceString);
        let adapter_device_id = wide_buf_to_string(&dd.DeviceID);

        let mut devmode: DEVMODEW = unsafe { std::mem::zeroed() };
        devmode.dmSize = size_of::<DEVMODEW>() as u16;
        let mode_ok = unsafe {
            EnumDisplaySettingsW(dd.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut devmode)
        };
        if mode_ok == 0 || devmode.dmPelsWidth == 0 || devmode.dmPelsHeight == 0 {
            continue;
        }

        let width = devmode.dmPelsWidth;
        let height = devmode.dmPelsHeight;
        let refresh_rate = if devmode.dmDisplayFrequency <= 1 {
            60
        } else {
            devmode.dmDisplayFrequency
        };

        // Query attached monitor descriptor (index 0) for friendly name & hardware DeviceID.
        let mut monitor: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        monitor.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        let has_monitor =
            unsafe { EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut monitor, 0) } != 0;
        let monitor_name = if has_monitor {
            wide_buf_to_string(&monitor.DeviceString)
        } else {
            String::new()
        };
        let monitor_device_id = if has_monitor {
            wide_buf_to_string(&monitor.DeviceID)
        } else {
            String::new()
        };

        let device_id = if !monitor_device_id.is_empty() {
            monitor_device_id
        } else if !adapter_device_id.is_empty() {
            adapter_device_id
        } else {
            windows_name.clone()
        };

        let short_win_name = windows_name.trim_start_matches(r"\\.\");
        let is_generic_monitor = |s: &str| {
            let t = s.trim();
            t.is_empty()
                || t.eq_ignore_ascii_case("Generic PnP Monitor")
                || t.eq_ignore_ascii_case("Generic Non-PnP Monitor")
                || t.eq_ignore_ascii_case("Generic Monitor")
                || t == "通用即插即用监视器"
                || t == "通用非即插即用监视器"
                || t == "通用监视器"
        };
        let ccd_friendly = friendly_names
            .iter()
            .find(|(src, _)| src.eq_ignore_ascii_case(&windows_name))
            .map(|(_, fname)| fname.as_str())
            .filter(|s| !is_generic_monitor(s));
        let is_primary = (flags & DISPLAY_DEVICE_PRIMARY_DEVICE) != 0;
        let is_virtual = is_virtual_display_descriptor(&adapter_name, &monitor_name, &device_id);
        let name = if let Some(friendly) = ccd_friendly {
            friendly.to_string()
        } else if !is_generic_monitor(&monitor_name) {
            monitor_name.clone()
        } else if is_virtual && !adapter_name.is_empty() {
            format!("{short_win_name} ({adapter_name})")
        } else {
            short_win_name.to_string()
        };

        // Enumerate unique supported modes (deduplicated, capped at 32, always including current).
        let mut mode_set: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
        mode_set.insert((width, height, refresh_rate));
        let mut mode_idx: u32 = 0;
        while mode_idx < 512 {
            let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            if unsafe { EnumDisplaySettingsW(dd.DeviceName.as_ptr(), mode_idx, &mut dm) } == 0 {
                break;
            }
            mode_idx += 1;
            if dm.dmPelsWidth >= 640 && dm.dmPelsHeight >= 480 && dm.dmDisplayFrequency >= 30 {
                mode_set.insert((dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency));
            }
        }
        let mut modes: Vec<CompanionDisplayMode> = mode_set
            .into_iter()
            .rev()
            .take(32)
            .map(|(w, h, fps)| CompanionDisplayMode {
                width: w,
                height: h,
                fps,
            })
            .collect();
        if !modes
            .iter()
            .any(|m| m.width == width && m.height == height && m.fps == refresh_rate)
        {
            modes.insert(
                0,
                CompanionDisplayMode {
                    width,
                    height,
                    fps: refresh_rate,
                },
            );
        }

        let pos = unsafe { devmode.Anonymous1.Anonymous2.dmPosition };
        let bounds = Some(CompanionBounds {
            x: pos.x,
            y: pos.y,
            width,
            height,
        });
        let session_output_key = output_keys
            .iter()
            .find(|(wname, _)| wname.eq_ignore_ascii_case(&windows_name))
            .map(|(_, key)| key.clone());
        let scale_info = get_display_scale(&windows_name);
        let scale_percent = scale_info.as_ref().map(|s| s.current_percent);
        let scale_options = scale_info
            .map(|s| s.supported_percents)
            .unwrap_or_default();

        let capture_index = displays.len() as u32;
        displays.push(CompanionDisplay {
            capture_index,
            device_id,
            name,
            windows_name,
            session_output_key,
            bounds,
            width,
            height,
            refresh_rate,
            is_primary,
            is_virtual,
            scale_percent,
            scale_options,
            modes,
            is_selected: is_primary,
        });
    }

    if !displays.is_empty() && !displays.iter().any(|d| d.is_primary) {
        displays[0].is_primary = true;
        displays[0].is_selected = true;
    }

    displays
}

#[cfg(test)]
mod virtual_display_descriptor_tests {
    use super::*;

    #[test]
    fn remote_and_basic_display_adapters_are_not_treated_as_physical() {
        assert!(is_virtual_display_descriptor(
            "Microsoft Remote Display Adapter",
            "Generic Non-PnP Monitor",
            "RDPUDD\\0000"
        ));
        assert!(is_virtual_display_descriptor(
            "Microsoft 基本显示适配器",
            "",
            ""
        ));
        assert!(is_virtual_display_descriptor(
            "Microsoft Basic Display Adapter",
            "",
            ""
        ));
        assert!(!is_virtual_display_descriptor(
            "NVIDIA GeForce RTX 3060 Ti",
            "Generic PnP Monitor",
            "MONITOR\\DELA123"
        ));
        assert!(!is_host_display_ready(false, false));
        assert!(is_host_display_ready(false, true));
        assert!(is_host_display_ready(true, false));
    }
}
