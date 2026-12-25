use super::*;
use crate::recovery::WindowPlacementRecord;
use anyhow::{bail, Result};

#[cfg(any(windows, test))]
#[inline]
pub(super) fn normalize_win32_refresh_hz(raw_hz: u32) -> u32 {
    if raw_hz <= 1 {
        60
    } else {
        raw_hz
    }
}

#[cfg(any(windows, test))]
#[inline]
pub(super) fn win32_mode_matches_fast_path(
    current_width: u32,
    current_height: u32,
    current_raw_hz: u32,
    current_bpp: u32,
    target_width: u32,
    target_height: u32,
    target_hz: u32,
) -> bool {
    let current_hz = normalize_win32_refresh_hz(current_raw_hz);
    current_width == target_width
        && current_height == target_height
        && (current_hz as i64 - target_hz as i64).abs() <= 1
        && current_bpp >= 32
}

#[cfg(windows)]
pub(super) fn to_wide_null(s: &str) -> Vec<u16> {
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
        let cur_fps = normalize_win32_refresh_hz(current.dmDisplayFrequency);

        let mut mode_set: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
        if current.dmPelsWidth >= 100
            && current.dmPelsHeight >= 100
            && (23..=480).contains(&cur_fps)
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
            let cand_fps = normalize_win32_refresh_hz(cand.dmDisplayFrequency);
            if cand.dmBitsPerPel >= 32
                && cand.dmPelsWidth >= 640
                && cand.dmPelsHeight >= 360
                && (23..=480).contains(&cand_fps)
            {
                mode_set.insert((cand.dmPelsWidth, cand.dmPelsHeight, cand_fps));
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
    resize_display_mode_inner(windows_name, width, height, refresh_rate, false)
}

/// Resizes a Windows display temporarily using `CDS_FULLSCREEN` so dynamic
/// streaming resolution changes do not pollute the Windows display registry.
pub fn resize_display_mode_ephemeral(
    windows_name: &str,
    width: u32,
    height: u32,
    refresh_rate: Option<u32>,
) -> Result<(u32, u32, u32)> {
    resize_display_mode_inner(windows_name, width, height, refresh_rate, true)
}

fn resize_display_mode_inner(
    windows_name: &str,
    width: u32,
    height: u32,
    refresh_rate: Option<u32>,
    ephemeral_fullscreen: bool,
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
        let applied = apply_win32_display_mode_with_flags(
            windows_name,
            width,
            height,
            refresh_rate,
            false,
            ephemeral_fullscreen,
        )?;
        if !applied {
            bail!("Display '{windows_name}' has no active desktop mode to resize");
        }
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
        bail!("Failed to read back active desktop mode for '{windows_name}' after resize");
    }
    #[cfg(not(windows))]
    {
        let _ = (windows_name, ephemeral_fullscreen);
        Ok((width, height, refresh_rate.unwrap_or(60)))
    }
}

#[cfg(windows)]
pub(super) fn apply_win32_display_mode(
    windows_name: &str,
    width: u32,
    height: u32,
    refresh_rate: Option<u32>,
    set_primary: bool,
) -> Result<bool> {
    apply_win32_display_mode_with_flags(
        windows_name,
        width,
        height,
        refresh_rate,
        set_primary,
        false,
    )
}

#[cfg(windows)]
fn resolve_supported_win32_mode(
    candidates: &[windows_sys::Win32::Graphics::Gdi::DEVMODEW],
    fallback: windows_sys::Win32::Graphics::Gdi::DEVMODEW,
    mut test_mode: impl FnMut(&windows_sys::Win32::Graphics::Gdi::DEVMODEW) -> i32,
) -> Result<windows_sys::Win32::Graphics::Gdi::DEVMODEW> {
    use windows_sys::Win32::Graphics::Gdi::{
        DISP_CHANGE_BADMODE, DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY,
    };

    let mut last_res = DISP_CHANGE_SUCCESSFUL;
    let probe = |candidate: &windows_sys::Win32::Graphics::Gdi::DEVMODEW,
                 test_fn: &mut dyn FnMut(&windows_sys::Win32::Graphics::Gdi::DEVMODEW) -> i32|
     -> Result<windows_sys::Win32::Graphics::Gdi::DEVMODEW, i32> {
        let res = test_fn(candidate);
        if res == DISP_CHANGE_SUCCESSFUL {
            return Ok(*candidate);
        }
        if res == DISP_CHANGE_BADMODE && (candidate.dmFields & DM_DISPLAYFREQUENCY) != 0 {
            let mut relaxed = *candidate;
            relaxed.dmFields &= !DM_DISPLAYFREQUENCY;
            relaxed.dmDisplayFrequency = 0;
            let relaxed_res = test_fn(&relaxed);
            if relaxed_res == DISP_CHANGE_SUCCESSFUL {
                return Ok(relaxed);
            }
            return Err(relaxed_res);
        }
        Err(res)
    };

    if !candidates.is_empty() {
        for cand in candidates {
            match probe(cand, &mut test_mode) {
                Ok(mode) => return Ok(mode),
                Err(code) => last_res = code,
            }
        }
    } else {
        match probe(&fallback, &mut test_mode) {
            Ok(mode) => return Ok(mode),
            Err(code) => last_res = code,
        }
    }

    if last_res == DISP_CHANGE_BADMODE {
        bail!("display_mode_unsupported: ChangeDisplaySettingsExW test failed with code {last_res}");
    }
    bail!("ChangeDisplaySettingsExW test failed with code {last_res}");
}

#[cfg(windows)]
fn apply_win32_display_mode_with_flags(
    windows_name: &str,
    width: u32,
    height: u32,
    refresh_rate: Option<u32>,
    set_primary: bool,
    ephemeral_fullscreen: bool,
) -> Result<bool> {
    use std::mem::size_of;
    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplaySettingsW, CDS_FULLSCREEN, CDS_NORESET,
        CDS_SET_PRIMARY, CDS_TEST, CDS_UPDATEREGISTRY, DEVMODEW, DISP_CHANGE_SUCCESSFUL,
        DM_DISPLAYFREQUENCY, DM_PELSHEIGHT, DM_PELSWIDTH, ENUM_CURRENT_SETTINGS,
    };

    let dev_wide = to_wide_null(windows_name);
    let mut current: DEVMODEW = unsafe { std::mem::zeroed() };
    current.dmSize = size_of::<DEVMODEW>() as u16;
    if unsafe { EnumDisplaySettingsW(dev_wide.as_ptr(), ENUM_CURRENT_SETTINGS, &mut current) } == 0
    {
        return Ok(false);
    }

    let current_hz = normalize_win32_refresh_hz(current.dmDisplayFrequency);
    let target_hz = refresh_rate.unwrap_or(current_hz);

    if !set_primary
        && win32_mode_matches_fast_path(
            current.dmPelsWidth,
            current.dmPelsHeight,
            current.dmDisplayFrequency,
            current.dmBitsPerPel,
            width,
            height,
            target_hz,
        )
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

    if !candidates.is_empty() {
        candidates.sort_by_key(|c| {
            let hz = normalize_win32_refresh_hz(c.dmDisplayFrequency);
            let diff = (hz as i64 - target_hz as i64).abs();
            (diff, std::cmp::Reverse(hz))
        });
    }
    let mut fallback = current;
    fallback.dmPelsWidth = width;
    fallback.dmPelsHeight = height;
    fallback.dmFields |= DM_PELSWIDTH | DM_PELSHEIGHT;
    if let Some(hz) = refresh_rate {
        fallback.dmDisplayFrequency = hz;
        fallback.dmFields |= DM_DISPLAYFREQUENCY;
    }

    let dm = resolve_supported_win32_mode(&candidates, fallback, |candidate| unsafe {
        ChangeDisplaySettingsExW(
            dev_wide.as_ptr(),
            candidate,
            std::ptr::null_mut(),
            CDS_TEST,
            std::ptr::null(),
        )
    })?;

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
        let apply_flags = if ephemeral_fullscreen {
            CDS_FULLSCREEN
        } else {
            0
        };
        let commit = unsafe {
            ChangeDisplaySettingsExW(
                dev_wide.as_ptr(),
                &dm,
                std::ptr::null_mut(),
                apply_flags,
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
            let actual_hz = normalize_win32_refresh_hz(check.dmDisplayFrequency);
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
pub(super) fn set_primary_by_windows_name_impl(target_win_name: &str) -> bool {
    win32_dc::set_primary_by_windows_name_impl(target_win_name)
}

#[cfg(windows)]
pub(super) fn restore_physical_primary_impl(physical_displays: &[String]) -> bool {
    let Some(first) = physical_displays.first() else {
        return false;
    };
    set_primary_by_windows_name_impl(first)
}

/// Pure helper that clamps a window rectangle `(left, top, right, bottom)` into the
/// target work area `(wa_left, wa_top, wa_right, wa_bottom)`.
///
/// Returns `Some((new_x, new_y, new_w, new_h))` if the window was partially/fully
/// outside the work area or larger than it; returns `None` if it already fits cleanly.
pub(crate) fn clamp_window_rect_to_work_area(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    wa_left: i32,
    wa_top: i32,
    wa_right: i32,
    wa_bottom: i32,
) -> Option<(i32, i32, i32, i32)> {
    let w = right - left;
    let h = bottom - top;
    let wa_w = wa_right - wa_left;
    let wa_h = wa_bottom - wa_top;
    if w <= 0 || h <= 0 || wa_w < 200 || wa_h < 120 {
        return None;
    }

    let new_w = w.min(wa_w);
    let new_h = h.min(wa_h);
    let max_x = (wa_right - new_w).max(wa_left);
    let max_y = (wa_bottom - new_h).max(wa_top);
    let new_x = left.clamp(wa_left, max_x);
    let new_y = top.clamp(wa_top, max_y);

    if new_x == left && new_y == top && new_w == w && new_h == h {
        None
    } else {
        Some((new_x, new_y, new_w, new_h))
    }
}

const MIN_APP_WINDOW_WIDTH: i32 = 200;
const MIN_APP_WINDOW_HEIGHT: i32 = 120;
#[cfg(windows)]
const SWP_ASYNCWINDOWPOS_FLAG: u32 = 0x4000;
#[cfg(windows)]
const WPF_ASYNCWINDOWPLACEMENT_FLAG: u32 = 0x0004;
#[cfg(windows)]
const SW_SHOWNORMAL_CMD: u32 = 1;
#[cfg(windows)]
const SW_SHOWMINIMIZED_CMD: u32 = 2;
#[cfg(windows)]
const SW_SHOWMAXIMIZED_CMD: u32 = 3;
#[cfg(windows)]
const SW_SHOWNOACTIVATE_CMD: u32 = 4;
#[cfg(windows)]
const SW_SHOWMINNOACTIVE_CMD: u32 = 7;

/// Returns `true` if a window's style and screen rect represent a borderless fullscreen window
/// covering `monitor_bounds` (within 2px tolerance).
pub(crate) fn is_borderless_fullscreen(
    style: u32,
    window_rect: (i32, i32, i32, i32),
    monitor_bounds: (i32, i32, i32, i32),
) -> bool {
    const WS_CAPTION: u32 = 0x00C0_0000;
    const WS_POPUP: u32 = 0x8000_0000;
    const WS_THICKFRAME: u32 = 0x0004_0000;
    const TOLERANCE: i32 = 2;

    let has_no_title_bar = (style & WS_CAPTION) != WS_CAPTION;
    let is_popup_or_borderless = (style & WS_POPUP) != 0 || (style & WS_THICKFRAME) == 0;
    if !has_no_title_bar || !is_popup_or_borderless {
        return false;
    }

    let (wl, wt, wr, wb) = window_rect;
    let (ml, mt, mr, mb) = monitor_bounds;
    wl <= ml + TOLERANCE && wt <= mt + TOLERANCE && wr >= mr - TOLERANCE && wb >= mb - TOLERANCE
}

/// Validates that a live HWND still belongs to the recorded process/thread/window-class
/// so recycled HWNDs after restarts or app exits are never moved.
pub(crate) fn window_identity_matches(
    rec: &WindowPlacementRecord,
    current_pid: u32,
    current_tid: u32,
    current_class: &str,
) -> bool {
    if rec.pid != 0 {
        if current_pid != rec.pid {
            return false;
        }
        if !rec.class_name.is_empty()
            && !current_class.is_empty()
            && !current_class.eq_ignore_ascii_case(&rec.class_name)
        {
            return false;
        }
        if rec.tid != 0 && current_tid != 0 && current_tid != rec.tid {
            return !rec.class_name.is_empty()
                && current_class.eq_ignore_ascii_case(&rec.class_name);
        }
        return true;
    }
    // Legacy record without PID: verify class_name when present.
    if !rec.class_name.is_empty() && !current_class.is_empty() {
        return current_class.eq_ignore_ascii_case(&rec.class_name);
    }
    true
}

/// Returns `true` if enough of `rect` overlaps at least one online monitor work area
/// to remain reachable/draggable by the user.
pub(crate) fn is_rect_visible_on_any_monitor(
    rect: (i32, i32, i32, i32),
    work_areas: &[(i32, i32, i32, i32)],
) -> bool {
    let (l, t, r, b) = rect;
    let w = (r - l).max(0);
    let h = (b - t).max(0);
    if w == 0 || h == 0 {
        return false;
    }
    let min_w = w.min(64);
    let min_h = h.min(32);
    work_areas.iter().any(|&(wl, wt, wr, wb)| {
        let inter_w = r.min(wr) - l.max(wl);
        let inter_h = b.min(wb) - t.max(wt);
        inter_w >= min_w && inter_h >= min_h
    })
}

pub(crate) fn rects_match(
    a: (i32, i32, i32, i32),
    b: (i32, i32, i32, i32),
    tolerance: i32,
) -> bool {
    (a.0 - b.0).abs() <= tolerance
        && (a.1 - b.1).abs() <= tolerance
        && (a.2 - b.2).abs() <= tolerance
        && (a.3 - b.3).abs() <= tolerance
}

/// Computes a safe target rect for restoring `rec` against the currently active monitors.
/// Returns `None` if the recorded monitor is offline or the target rect cannot safely be
/// placed on any online monitor.
pub(crate) fn resolve_restore_target_rect(
    rec: &WindowPlacementRecord,
    active_monitors: &[(Option<String>, (i32, i32, i32, i32))],
) -> Option<(i32, i32, i32, i32)> {
    if active_monitors.is_empty() {
        return None;
    }
    let raw = if rec.show_cmd != 0
        && (rec.normal_right - rec.normal_left) >= MIN_APP_WINDOW_WIDTH
        && (rec.normal_bottom - rec.normal_top) >= MIN_APP_WINDOW_HEIGHT
    {
        (
            rec.normal_left,
            rec.normal_top,
            rec.normal_right,
            rec.normal_bottom,
        )
    } else {
        (rec.left, rec.top, rec.right, rec.bottom)
    };
    if (raw.2 - raw.0) < MIN_APP_WINDOW_WIDTH
        || (raw.3 - raw.1) < MIN_APP_WINDOW_HEIGHT
        || raw.0 <= -30000
        || raw.1 <= -30000
    {
        return None;
    }

    let work_areas: Vec<(i32, i32, i32, i32)> = active_monitors.iter().map(|(_, wa)| *wa).collect();
    if let Some(ref recorded_path) = rec.monitor_device_path {
        let target = active_monitors.iter().find(|(path, _)| {
            path.as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(recorded_path))
        })?;
        let wa = target.1;
        if is_rect_visible_on_any_monitor(raw, &[wa]) {
            return Some(raw);
        }
        return clamp_window_rect_to_work_area(raw.0, raw.1, raw.2, raw.3, wa.0, wa.1, wa.2, wa.3)
            .map(|(x, y, w, h)| (x, y, x + w, y + h));
    }

    if is_rect_visible_on_any_monitor(raw, &work_areas) {
        Some(raw)
    } else {
        None
    }
}

#[cfg(windows)]
unsafe fn get_window_class_name(hwnd: windows_sys::Win32::Foundation::HWND) -> String {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut cls_buf = [0u16; 128];
    let cls_len = GetClassNameW(hwnd, cls_buf.as_mut_ptr(), cls_buf.len() as i32);
    if cls_len > 0 {
        String::from_utf16_lossy(&cls_buf[..cls_len as usize])
    } else {
        String::new()
    }
}

#[cfg(windows)]
unsafe fn get_dpi_for_window(hwnd: windows_sys::Win32::Foundation::HWND) -> u32 {
    #[link(name = "user32")]
    extern "system" {
        fn GetDpiForWindow(hwnd: windows_sys::Win32::Foundation::HWND) -> u32;
    }
    let dpi = GetDpiForWindow(hwnd);
    if dpi > 0 {
        dpi
    } else {
        96
    }
}

#[cfg(windows)]
unsafe fn monitor_info_for_handle(
    hmon: windows_sys::Win32::Graphics::Gdi::HMONITOR,
) -> Option<(Option<String>, (i32, i32, i32, i32), (i32, i32, i32, i32))> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFOEXW};
    let mut info: MONITORINFOEXW = std::mem::zeroed();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut info as *mut _ as *mut _) == 0 {
        return None;
    }
    let len = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    let dev_name = String::from_utf16_lossy(&info.szDevice[..len]);
    let monitor_path = win32_dc::monitor_path_for_windows_name_impl(&dev_name);
    let m = info.monitorInfo.rcMonitor;
    let w = info.monitorInfo.rcWork;
    Some((
        monitor_path,
        (m.left, m.top, m.right, m.bottom),
        (w.left, w.top, w.right, w.bottom),
    ))
}

#[cfg(windows)]
fn active_monitor_infos() -> Vec<(Option<String>, (i32, i32, i32, i32), (i32, i32, i32, i32))> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};

    unsafe extern "system" fn enum_mon_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let out = &mut *(lparam
            as *mut Vec<(Option<String>, (i32, i32, i32, i32), (i32, i32, i32, i32))>);
        if let Some(info) = monitor_info_for_handle(hmon) {
            out.push(info);
        }
        1
    }

    let mut infos = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_mon_proc),
            &mut infos as *mut _ as LPARAM,
        );
    }
    infos
}

#[cfg(windows)]
unsafe fn is_manageable_app_window(
    hwnd: windows_sys::Win32::Foundation::HWND,
    allow_iconic_or_zoomed: bool,
) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindow, GetWindowLongW, IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE, GW_OWNER,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    if IsWindowVisible(hwnd) == 0 {
        return false;
    }
    if !allow_iconic_or_zoomed && (IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0) {
        return false;
    }
    if !GetWindow(hwnd, GW_OWNER).is_null() {
        return false;
    }
    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)) != 0 {
        return false;
    }
    let cls = get_window_class_name(hwnd);
    if matches!(
        cls.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "Windows.UI.Core.CoreWindow"
            | "ForegroundStaging"
            | "DummyDWMListenerWindow"
    ) {
        return false;
    }
    true
}

#[cfg(windows)]
pub(super) fn capture_windows_impl() -> Vec<WindowPlacementRecord> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowPlacement, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, WINDOWPLACEMENT,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !is_manageable_app_window(hwnd, true) {
            return 1;
        }
        let title_len = GetWindowTextLengthW(hwnd);
        if title_len <= 0 {
            return 1;
        }
        let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
        wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        let has_wp = GetWindowPlacement(hwnd, &mut wp) != 0;

        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let normal = if has_wp {
            wp.rcNormalPosition
        } else {
            rect
        };
        let check_rect = if rect.left <= -30000 || rect.top <= -30000 {
            normal
        } else {
            rect
        };
        let w = check_rect.right - check_rect.left;
        let h = check_rect.bottom - check_rect.top;
        // Skip tiny helper/sentinel rects so display recovery never shrinks normal windows.
        if w < MIN_APP_WINDOW_WIDTH
            || h < MIN_APP_WINDOW_HEIGHT
            || check_rect.left <= -30000
            || check_rect.top <= -30000
        {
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
        let mut pid = 0u32;
        let tid = GetWindowThreadProcessId(hwnd, &mut pid);
        let class_name = get_window_class_name(hwnd);
        let dpi = get_dpi_for_window(hwnd);
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let (monitor_device_path, monitor_work) = if !hmon.is_null() {
            if let Some((path, _bounds, wa)) = monitor_info_for_handle(hmon) {
                (path, wa)
            } else {
                (None, (0, 0, 0, 0))
            }
        } else {
            (None, (0, 0, 0, 0))
        };
        let out = &mut *(lparam as *mut Vec<WindowPlacementRecord>);
        out.push(WindowPlacementRecord {
            hwnd: hwnd as usize as u64,
            title,
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
            pid,
            tid,
            class_name,
            show_cmd: if has_wp { wp.showCmd } else { 0 },
            flags: if has_wp { wp.flags } else { 0 },
            normal_left: normal.left,
            normal_top: normal.top,
            normal_right: normal.right,
            normal_bottom: normal.bottom,
            monitor_device_path,
            monitor_work_left: monitor_work.0,
            monitor_work_top: monitor_work.1,
            monitor_work_right: monitor_work.2,
            monitor_work_bottom: monitor_work.3,
            dpi,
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
pub(super) fn gather_windows_impl() -> usize {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetSystemMetrics, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
        SetWindowPos, SystemParametersInfoW, GWL_STYLE, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA,
        SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    };

    struct GatherCtx {
        primary_work: RECT,
        active_work_areas: Vec<(i32, i32, i32, i32)>,
        moved: usize,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !is_manageable_app_window(hwnd, false) || GetWindowTextLengthW(hwnd) <= 0 {
            return 1;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w < MIN_APP_WINDOW_WIDTH
            || h < MIN_APP_WINDOW_HEIGHT
            || rect.left <= -30000
            || rect.top <= -30000
        {
            return 1;
        }
        // Skip borderless fullscreen games / video players.
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if !hmon.is_null() {
            if let Some((_, bounds, _)) = monitor_info_for_handle(hmon) {
                if is_borderless_fullscreen(style, (rect.left, rect.top, rect.right, rect.bottom), bounds) {
                    return 1;
                }
            }
        }
        let ctx = &mut *(lparam as *mut GatherCtx);
        // Preserve windows that are already cleanly visible on an active monitor
        // instead of dragging healthy secondary-monitor windows onto the primary screen.
        if !ctx.active_work_areas.is_empty()
            && is_rect_visible_on_any_monitor(
                (rect.left, rect.top, rect.right, rect.bottom),
                &ctx.active_work_areas,
            )
        {
            return 1;
        }
        if let Some((new_x, new_y, new_w, new_h)) = clamp_window_rect_to_work_area(
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            ctx.primary_work.left,
            ctx.primary_work.top,
            ctx.primary_work.right,
            ctx.primary_work.bottom,
        ) {
            let mut flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS_FLAG;
            if new_w == w && new_h == h {
                flags |= SWP_NOSIZE;
            }
            if SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                new_x,
                new_y,
                new_w,
                new_h,
                flags,
            ) != 0
            {
                ctx.moved += 1;
            }
        }
        1
    }

    let mut work: RECT = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut work as *mut RECT as *mut _,
            0,
        )
    };
    if ok == 0 || (work.right - work.left) < 320 || (work.bottom - work.top) < 240 {
        work = RECT {
            left: 0,
            top: 0,
            right: unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800),
            bottom: unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600),
        };
    }
    let active_work_areas = active_monitor_infos()
        .into_iter()
        .map(|(_, _, wa)| wa)
        .collect();
    let mut ctx = GatherCtx {
        primary_work: work,
        active_work_areas,
        moved: 0,
    };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut _ as LPARAM);
    }
    ctx.moved
}

#[cfg(windows)]
pub(super) fn restore_windows_impl(records: &[WindowPlacementRecord]) -> usize {
    use std::collections::HashSet;
    use windows_sys::Win32::Foundation::{HWND, RECT};
    use windows_sys::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
        SetWindowPlacement, SetWindowPos, GWL_STYLE, SWP_NOACTIVATE, SWP_NOZORDER, WINDOWPLACEMENT,
    };

    let monitor_infos = active_monitor_infos();
    let active_for_resolve: Vec<(Option<String>, (i32, i32, i32, i32))> = monitor_infos
        .iter()
        .map(|(path, _, wa)| (path.clone(), *wa))
        .collect();
    if active_for_resolve.is_empty() {
        return 0;
    }

    let fg_hwnd = unsafe { GetForegroundWindow() };
    let fg_is_fullscreen = !fg_hwnd.is_null()
        && unsafe {
            let mut fg_rect: RECT = std::mem::zeroed();
            if GetWindowRect(fg_hwnd, &mut fg_rect) != 0 {
                let style = GetWindowLongW(fg_hwnd, GWL_STYLE) as u32;
                let hmon = MonitorFromWindow(fg_hwnd, MONITOR_DEFAULTTONEAREST);
                if !hmon.is_null() {
                    if let Some((_, bounds, _)) = monitor_info_for_handle(hmon) {
                        is_borderless_fullscreen(
                            style,
                            (fg_rect.left, fg_rect.top, fg_rect.right, fg_rect.bottom),
                            bounds,
                        )
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            }
        };

    let mut applied_handles: HashSet<u64> = HashSet::new();
    let mut pending: Vec<(&WindowPlacementRecord, (i32, i32, i32, i32))> = Vec::new();

    for rec in records {
        let Some(target_rect) = resolve_restore_target_rect(rec, &active_for_resolve) else {
            continue;
        };
        let hwnd = rec.hwnd as usize as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 {
                continue;
            }
            let mut pid = 0u32;
            let tid = GetWindowThreadProcessId(hwnd, &mut pid);
            let class_name = get_window_class_name(hwnd);
            if !window_identity_matches(rec, pid, tid, &class_name) {
                continue;
            }
            // Skip borderless fullscreen windows so games/players aren't shrunk or displaced.
            let mut live_rect: RECT = std::mem::zeroed();
            if GetWindowRect(hwnd, &mut live_rect) != 0 {
                let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
                let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                if !hmon.is_null() {
                    if let Some((_, bounds, _)) = monitor_info_for_handle(hmon) {
                        if is_borderless_fullscreen(
                            style,
                            (
                                live_rect.left,
                                live_rect.top,
                                live_rect.right,
                                live_rect.bottom,
                            ),
                            bounds,
                        ) {
                            continue;
                        }
                    }
                }
            }
            pending.push((rec, target_rect));
        }
    }

    // Up to 3 passes (initial + 2 bounded verification retries at 150ms).
    for attempt in 0..3 {
        if pending.is_empty() {
            break;
        }
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        let mut next_pending = Vec::new();
        for (rec, target_rect) in pending {
            let hwnd = rec.hwnd as usize as HWND;
            unsafe {
                if IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 {
                    continue;
                }
                if rec.show_cmd != 0 {
                    let is_fg = !fg_hwnd.is_null() && hwnd == fg_hwnd;
                    // Never un-minimize a window the user intentionally put away (e.g. QQ in tray/background).
                    if !is_fg && IsIconic(hwnd) != 0 {
                        continue;
                    }
                    let mut current_wp: WINDOWPLACEMENT = std::mem::zeroed();
                    current_wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                    let has_current_wp = GetWindowPlacement(hwnd, &mut current_wp) != 0;
                    if has_current_wp {
                        let np = current_wp.rcNormalPosition;
                        if rects_match((np.left, np.top, np.right, np.bottom), target_rect, 3)
                            && current_wp.showCmd == rec.show_cmd
                        {
                            continue;
                        }
                    }
                    // When a fullscreen game/player is in the foreground, never run
                    // SetWindowPlacement(SW_SHOWNORMAL / SW_SHOWMAXIMIZED) on background windows,
                    // which can raise QQ/chat windows and steal focus.
                    if fg_is_fullscreen && !is_fg {
                        if rec.show_cmd == SW_SHOWNORMAL_CMD
                            && IsIconic(hwnd) == 0
                            && IsZoomed(hwnd) == 0
                        {
                            let w = target_rect.2 - target_rect.0;
                            let h = target_rect.3 - target_rect.1;
                            if SetWindowPos(
                                hwnd,
                                std::ptr::null_mut(),
                                target_rect.0,
                                target_rect.1,
                                w,
                                h,
                                SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS_FLAG,
                            ) != 0
                            {
                                applied_handles.insert(rec.hwnd);
                                if attempt < 2 {
                                    next_pending.push((rec, target_rect));
                                }
                            }
                        }
                        continue;
                    }
                    let mut wp: WINDOWPLACEMENT = std::mem::zeroed();
                    wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
                    wp.flags = rec.flags | WPF_ASYNCWINDOWPLACEMENT_FLAG;
                    wp.rcNormalPosition = RECT {
                        left: target_rect.0,
                        top: target_rect.1,
                        right: target_rect.2,
                        bottom: target_rect.3,
                    };
                    let ok = if rec.show_cmd == SW_SHOWMAXIMIZED_CMD {
                        if !is_fg && IsZoomed(hwnd) != 0 {
                            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                            let on_target_monitor = !hmon.is_null()
                                && monitor_info_for_handle(hmon).is_some_and(|(path, _, wa)| {
                                    let cx = (target_rect.0 + target_rect.2) / 2;
                                    let cy = (target_rect.1 + target_rect.3) / 2;
                                    (rec.monitor_device_path.is_some()
                                        && rec.monitor_device_path == path)
                                        || (cx >= wa.0 && cx <= wa.2 && cy >= wa.1 && cy <= wa.3)
                                });
                            if on_target_monitor {
                                // Avoid the unmaximize+maximize flash on already-maximized background windows
                                // that are already on the intended monitor.
                                continue;
                            }
                        }
                        wp.showCmd = if is_fg {
                            SW_SHOWNORMAL_CMD
                        } else {
                            SW_SHOWNOACTIVATE_CMD
                        };
                        let s1 = SetWindowPlacement(hwnd, &wp) != 0;
                        wp.showCmd = SW_SHOWMAXIMIZED_CMD;
                        let s2 = SetWindowPlacement(hwnd, &wp) != 0;
                        s1 && s2
                    } else if rec.show_cmd == SW_SHOWMINIMIZED_CMD {
                        wp.showCmd = SW_SHOWMINNOACTIVE_CMD;
                        SetWindowPlacement(hwnd, &wp) != 0
                    } else if rec.show_cmd == SW_SHOWNORMAL_CMD
                        && !is_fg
                        && IsIconic(hwnd) == 0
                        && IsZoomed(hwnd) == 0
                    {
                        let w = target_rect.2 - target_rect.0;
                        let h = target_rect.3 - target_rect.1;
                        SetWindowPos(
                            hwnd,
                            std::ptr::null_mut(),
                            target_rect.0,
                            target_rect.1,
                            w,
                            h,
                            SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS_FLAG,
                        ) != 0
                    } else {
                        wp.showCmd = if is_fg {
                            rec.show_cmd
                        } else {
                            SW_SHOWNOACTIVATE_CMD
                        };
                        SetWindowPlacement(hwnd, &wp) != 0
                    };
                    if ok {
                        applied_handles.insert(rec.hwnd);
                        if attempt < 2 {
                            next_pending.push((rec, target_rect));
                        }
                    }
                } else {
                    if IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 {
                        continue;
                    }
                    if attempt > 0 {
                        let mut live_rect: RECT = std::mem::zeroed();
                        if GetWindowRect(hwnd, &mut live_rect) != 0
                            && rects_match(
                                (
                                    live_rect.left,
                                    live_rect.top,
                                    live_rect.right,
                                    live_rect.bottom,
                                ),
                                target_rect,
                                3,
                            )
                        {
                            continue;
                        }
                    }
                    let w = target_rect.2 - target_rect.0;
                    let h = target_rect.3 - target_rect.1;
                    if SetWindowPos(
                        hwnd,
                        std::ptr::null_mut(),
                        target_rect.0,
                        target_rect.1,
                        w,
                        h,
                        SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS_FLAG,
                    ) != 0
                    {
                        applied_handles.insert(rec.hwnd);
                        if attempt < 2 {
                            next_pending.push((rec, target_rect));
                        }
                    }
                }
            }
        }
        pending = next_pending;
    }

    applied_handles.len()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_win32_refresh_hz_maps_default_values_to_60() {
        assert_eq!(normalize_win32_refresh_hz(0), 60);
        assert_eq!(normalize_win32_refresh_hz(1), 60);
        assert_eq!(normalize_win32_refresh_hz(24), 24);
        assert_eq!(normalize_win32_refresh_hz(59), 59);
        assert_eq!(normalize_win32_refresh_hz(240), 240);
    }

    #[test]
    fn fast_path_uses_1hz_tolerance_and_default_60hz_normalization() {
        assert!(win32_mode_matches_fast_path(2560, 1440, 59, 32, 2560, 1440, 60));
        assert!(win32_mode_matches_fast_path(2560, 1440, 60, 32, 2560, 1440, 59));
        assert!(win32_mode_matches_fast_path(1920, 1080, 0, 32, 1920, 1080, 60));
        assert!(win32_mode_matches_fast_path(1920, 1080, 1, 32, 1920, 1080, 59));
        assert!(!win32_mode_matches_fast_path(2560, 1440, 58, 32, 2560, 1440, 60));
        assert!(!win32_mode_matches_fast_path(2560, 1440, 60, 16, 2560, 1440, 60));
    }

    #[cfg(windows)]
    #[test]
    fn resolve_supported_win32_mode_strips_frequency_on_badmode_and_reports_unsupported() {
        use windows_sys::Win32::Graphics::Gdi::{
            DEVMODEW, DISP_CHANGE_BADMODE, DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY,
            DM_PELSHEIGHT, DM_PELSWIDTH,
        };

        let mut fallback: DEVMODEW = unsafe { std::mem::zeroed() };
        fallback.dmPelsWidth = 2560;
        fallback.dmPelsHeight = 1440;
        fallback.dmDisplayFrequency = 120;
        fallback.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;

        let mut seen_fields = Vec::new();
        let resolved = resolve_supported_win32_mode(&[], fallback, |dm| {
            seen_fields.push(dm.dmFields & DM_DISPLAYFREQUENCY);
            if (dm.dmFields & DM_DISPLAYFREQUENCY) != 0 {
                DISP_CHANGE_BADMODE
            } else {
                DISP_CHANGE_SUCCESSFUL
            }
        })
        .expect("fallback without forced DM_DISPLAYFREQUENCY should succeed");
        assert_eq!(seen_fields, vec![DM_DISPLAYFREQUENCY, 0]);
        assert_eq!(resolved.dmFields & DM_DISPLAYFREQUENCY, 0);
        assert_eq!(resolved.dmDisplayFrequency, 0);

        let err = resolve_supported_win32_mode(&[], fallback, |_| DISP_CHANGE_BADMODE)
            .err()
            .expect("persistent BADMODE should return unsupported error");
        assert!(
            err.to_string().contains("display_mode_unsupported"),
            "unexpected error: {err}"
        );
    }
}
