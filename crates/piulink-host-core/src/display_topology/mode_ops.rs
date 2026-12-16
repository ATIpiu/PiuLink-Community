use super::*;
use crate::recovery::WindowPlacementRecord;
use anyhow::{bail, Result};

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
pub(super) fn apply_win32_display_mode(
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

#[cfg(windows)]
unsafe fn is_manageable_app_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetWindowLongW, IsIconic, IsWindowVisible, IsZoomed, GWL_EXSTYLE,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || IsZoomed(hwnd) != 0 {
        return false;
    }
    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)) != 0 {
        return false;
    }
    let mut cls_buf = [0u16; 64];
    let cls_len = GetClassNameW(hwnd, cls_buf.as_mut_ptr(), cls_buf.len() as i32);
    if cls_len > 0 {
        let cls = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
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
    }
    true
}

#[cfg(windows)]
pub(super) fn capture_windows_impl() -> Vec<WindowPlacementRecord> {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !is_manageable_app_window(hwnd) {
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
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        // Skip tiny helper/minimized-sentinel rects (e.g. 160x28 at -32000,-32000) so
        // display recovery never shrinks normal app windows into a strip.
        if w < 200 || h < 120 || rect.left <= -30000 || rect.top <= -30000 {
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
pub(super) fn gather_windows_impl() -> usize {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetSystemMetrics, GetWindowRect, GetWindowTextLengthW, SetWindowPos,
        SystemParametersInfoW, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SWP_NOACTIVATE,
        SWP_NOSIZE, SWP_NOZORDER,
    };

    struct GatherCtx {
        work: RECT,
        moved: usize,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if !is_manageable_app_window(hwnd) || GetWindowTextLengthW(hwnd) <= 0 {
            return 1;
        }
        let mut rect: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return 1;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w < 120 || h < 80 || rect.left <= -30000 || rect.top <= -30000 {
            return 1;
        }
        let ctx = &mut *(lparam as *mut GatherCtx);
        if let Some((new_x, new_y, new_w, new_h)) = clamp_window_rect_to_work_area(
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            ctx.work.left,
            ctx.work.top,
            ctx.work.right,
            ctx.work.bottom,
        ) {
            let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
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
    let mut ctx = GatherCtx { work, moved: 0 };
    unsafe {
        EnumWindows(Some(enum_proc), &mut ctx as *mut _ as LPARAM);
    }
    ctx.moved
}

#[cfg(windows)]
pub(super) fn restore_windows_impl(records: &[WindowPlacementRecord]) -> usize {
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindow, IsWindowVisible, IsZoomed, SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
    };

    let mut restored = 0usize;
    for rec in records {
        let hwnd = rec.hwnd as usize as HWND;
        let w = rec.right - rec.left;
        let h = rec.bottom - rec.top;
        if w < 200 || h < 120 || rec.left <= -30000 || rec.top <= -30000 {
            continue;
        }
        unsafe {
            if IsWindow(hwnd) != 0
                && IsWindowVisible(hwnd) != 0
                && IsIconic(hwnd) == 0
                && IsZoomed(hwnd) == 0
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
