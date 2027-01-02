use super::{
    client_area,
    state::{BorderlessWindowState, State},
};
use crate::{
    chrome::{self, Button, Chrome},
    compact::CompactWindow,
};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, HWND, RECT},
    Graphics::Gdi::{
        GetMonitorInfoW, InvalidateRect, MonitorFromRect, MonitorFromWindow, HMONITOR, MONITORINFO,
        MONITOR_DEFAULTTONEAREST,
    },
    UI::{
        HiDpi::{GetDpiForSystem, GetDpiForWindow},
        WindowsAndMessaging::{
            GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, KillTimer, SetTimer,
            SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, SystemParametersInfoW, GWL_STYLE,
            SPI_GETWORKAREA, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
            SWP_NOZORDER, WINDOWPLACEMENT, WS_CAPTION, WS_CLIPCHILDREN, WS_MAXIMIZEBOX,
            WS_OVERLAPPEDWINDOW, WS_POPUP, WS_THICKFRAME, WS_VISIBLE,
        },
    },
};

/// Computes the Win32 style for windowed borderless mode by removing native
/// caption/thick-frame chrome while preserving visibility and child clipping.
pub(super) fn borderless_window_style(current_style: u32) -> u32 {
    (current_style & !(WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZEBOX)) | WS_POPUP | WS_CLIPCHILDREN
}

/// Computes the restored normal windowed Win32 style when leaving windowed
/// borderless mode, falling back to `WS_OVERLAPPEDWINDOW` if the saved style
/// lacked a standard frame.
pub(super) fn restore_windowed_style(saved_style: u32) -> u32 {
    let visible = saved_style & WS_VISIBLE;
    let base = if saved_style & (WS_CAPTION | WS_THICKFRAME) == (WS_CAPTION | WS_THICKFRAME) {
        saved_style
    } else {
        WS_OVERLAPPEDWINDOW | visible
    };
    (base & !WS_POPUP) | WS_CLIPCHILDREN
}

impl State {
    pub(super) unsafe fn viewport(&self, window: HWND) -> RECT {
        let area = client_area(window);
        self.chrome.borrow().as_ref().map_or(area, |chrome| {
            chrome.viewport(area, self.is_frameless())
        })
    }

    pub(super) unsafe fn video_point(&self, window: HWND, (x, y): (i32, i32)) -> bool {
        if !self.playing.get() {
            return false;
        }
        self.video_bounds(window).is_some_and(|video| {
            (video.left..video.right).contains(&x) && (video.top..video.bottom).contains(&y)
        }) && self.local_button(window, (x, y)) == Button::None
    }

    pub(super) unsafe fn video_bounds(&self, window: HWND) -> Option<RECT> {
        self.video_bounds_pair(window).map(|(visible, _)| visible)
    }

    /// Reads `self.picture` once and returns a consistent `(visible, zoomed)`
    /// pair so coordinate mapping never mixes two frames across a resize.
    pub(super) unsafe fn video_bounds_pair(&self, window: HWND) -> Option<(RECT, RECT)> {
        let viewport = self.viewport(window);
        let zoom = self.zoom_percent.get();
        let zoomed = self.picture.lock().ok()?.as_ref().map(|frame| {
            zoomed_video_rect(viewport, frame.width as i32, frame.height as i32, zoom)
        })?;
        Some((visible_video_rect(viewport, zoomed), zoomed))
    }

    pub(super) unsafe fn toggle_compact(&self, window: HWND) {
        if let Some(was_fullscreen) = self.restore_compact(window) {
            if was_fullscreen {
                self.toggle_fullscreen(window);
            }
            return;
        }
        let Some(size) = self
            .picture
            .lock()
            .ok()
            .and_then(|frame| frame.as_ref().map(|frame| (frame.width, frame.height)))
        else {
            return;
        };
        let Some(bounds) = CompactWindow::bounds(window, size) else {
            return;
        };
        let was_fullscreen = self.windowed.get().is_some();
        let pointer_was_suspended = self.pointer_lock_suspended.replace(true);
        if was_fullscreen {
            self.toggle_fullscreen(window);
        }
        self.restore_borderless_window(window, false);
        let Some(previous) = CompactWindow::save(window, was_fullscreen) else {
            self.pointer_lock_suspended.set(pointer_was_suspended);
            if was_fullscreen {
                self.toggle_fullscreen(window);
            }
            return;
        };
        self.release(window);
        self.compact.set(Some(previous));
        self.update_system_keys(window);
        let shown = CompactWindow::show(window, bounds);
        self.pointer_lock_suspended.set(pointer_was_suspended);
        if !shown {
            self.restore_compact(window);
            if was_fullscreen {
                self.toggle_fullscreen(window);
            }
        }
        InvalidateRect(window, null(), 0);
    }

    pub(super) unsafe fn restore_compact(&self, window: HWND) -> Option<bool> {
        let previous = self.compact.take()?;
        self.release(window);
        previous.restore(window);
        self.update_system_keys(window);
        self.update_pointer_lock(window);
        Some(previous.was_fullscreen)
    }

    pub(super) unsafe fn show_entry_guide(&self, window: HWND) {
        self.show_guide.set(true);
        if self.windowed.get().is_some() {
            self.show_toolbar.set(true);
        }
        SetTimer(window, super::GUIDE_HIDE, super::GUIDE_DURATION_MS, None);
        InvalidateRect(window, null(), 0);
    }

    pub(super) unsafe fn dismiss_guide(&self, window: HWND) {
        KillTimer(window, super::GUIDE_HIDE);
        let changed = self.show_guide.replace(false);
        if changed {
            InvalidateRect(window, null(), 0);
        }
    }

    pub(super) unsafe fn toggle_borderless_window(&self, window: HWND) {
        if self.restore_borderless_window(window, true) {
            return;
        }
        if self.windowed.get().is_some() {
            self.toggle_fullscreen(window);
        }
        self.restore_compact(window);
        self.release(window);
        let mut rect = RECT::default();
        if GetWindowRect(window, &mut rect) == 0 {
            return;
        }
        let previous_style = GetWindowLongPtrW(window, GWL_STYLE) as u32;
        let next_style = borderless_window_style(previous_style);
        self.borderless_window
            .set(Some(BorderlessWindowState { previous_style }));
        self.show_toolbar.set(false);
        SetLastError(0);
        let prev = SetWindowLongPtrW(window, GWL_STYLE, next_style as isize);
        if prev == 0 && GetLastError() != 0 {
            self.borderless_window.set(None);
            return;
        }
        if SetWindowPos(
            window,
            null_mut(),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        ) == 0
        {
            SetWindowLongPtrW(window, GWL_STYLE, previous_style as isize);
            self.borderless_window.set(None);
            return;
        }
        Chrome::set_fullscreen(window, true);
        self.update_system_keys(window);
        crate::stream_bar::push_hot_apply_toast("无边框窗口 · 已开启（移至顶部居中呼出控制栏）");
        self.schedule_auto_fit(window, true);
        InvalidateRect(window, null(), 0);
    }

    pub(super) unsafe fn restore_borderless_window(
        &self,
        window: HWND,
        notify_toast: bool,
    ) -> bool {
        let Some(saved) = self.borderless_window.take() else {
            return false;
        };
        let mut rect = RECT::default();
        self.release(window);
        let has_rect = GetWindowRect(window, &mut rect) != 0;
        let restored_style = restore_windowed_style(saved.previous_style);
        self.show_toolbar.set(false);
        SetLastError(0);
        let prev = SetWindowLongPtrW(window, GWL_STYLE, restored_style as isize);
        if prev == 0 && GetLastError() != 0 {
            self.borderless_window.set(Some(saved));
            return false;
        }
        let pos_ok = if has_rect {
            SetWindowPos(
                window,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            ) != 0
        } else {
            SetWindowPos(
                window,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            ) != 0
        };
        if !pos_ok {
            SetWindowLongPtrW(
                window,
                GWL_STYLE,
                borderless_window_style(saved.previous_style) as isize,
            );
            self.borderless_window.set(Some(saved));
            return false;
        }
        Chrome::set_fullscreen(window, false);
        self.update_system_keys(window);
        self.update_pointer_lock(window);
        if notify_toast {
            crate::stream_bar::push_hot_apply_toast("无边框窗口 · 已关闭");
        }
        self.schedule_auto_fit(window, true);
        InvalidateRect(window, null(), 0);
        true
    }

    pub(super) unsafe fn toggle_fullscreen(&self, window: HWND) {
        self.restore_compact(window);
        let previous_borderless = self.borderless_window.take();
        self.release(window);
        self.show_toolbar.set(false);
        let entered_fullscreen = if let Some(placement) = self.windowed.take() {
            SetWindowLongPtrW(
                window,
                GWL_STYLE,
                (WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN) as isize,
            );
            SetWindowPlacement(window, &placement);
            SetWindowPos(
                window,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_NOZORDER | SWP_FRAMECHANGED,
            );
            Chrome::set_fullscreen(window, false);
            false
        } else {
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(window, &mut placement) == 0 {
                self.borderless_window.set(previous_borderless);
                return;
            }
            let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                self.borderless_window.set(previous_borderless);
                return;
            }
            self.windowed.set(Some(placement));
            SetWindowLongPtrW(
                window,
                GWL_STYLE,
                (WS_POPUP | WS_VISIBLE | WS_CLIPCHILDREN) as isize,
            );
            let rect = info.rcMonitor;
            SetWindowPos(
                window,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_FRAMECHANGED,
            );
            Chrome::set_fullscreen(window, true);
            true
        };
        if entered_fullscreen {
            self.show_entry_guide(window);
        } else {
            self.dismiss_guide(window);
        }
        self.update_system_keys(window);
        self.update_pointer_lock(window);
        self.schedule_auto_fit(window, true);
    }

    pub(super) unsafe fn compute_auto_fit_target(
        &self,
        window: HWND,
    ) -> Option<piulink_client_app::AutoFitTarget> {
        let fullscreen = self.windowed.get().is_some();
        let rect = if fullscreen {
            Self::monitor_rect(window).unwrap_or_else(|| self.viewport(window))
        } else {
            self.viewport(window)
        };
        let raw_w = (rect.right - rect.left).max(0) as u32;
        let raw_h = (rect.bottom - rect.top).max(0) as u32;
        if raw_w < 320 || raw_h < 240 {
            return None;
        }
        let dpi = GetDpiForWindow(window);
        let dpi_percent = piulink_client_app::dpi_percent_from_dpi(if dpi == 0 { 96 } else { dpi });
        Some(piulink_client_app::AutoFitTarget::from_physical(
            raw_w,
            raw_h,
            dpi_percent,
            fullscreen,
            self.codec_alignment,
        ))
    }

    pub(super) unsafe fn schedule_auto_fit(&self, window: HWND, immediate: bool) {
        if !self.controls.live_display
            || !self.controls.auto_fit_display.load(std::sync::atomic::Ordering::Acquire)
            || !self.playing.get()
            || self.compact.get().is_some()
        {
            return;
        }
        let Some(target) = self.compute_auto_fit_target(window) else {
            return;
        };
        let now = std::time::Instant::now();
        let mut debouncer = self.auto_fit_debouncer.borrow_mut();
        if immediate && !debouncer.is_in_interactive_drag() {
            KillTimer(window, super::AUTO_FIT_DEBOUNCE);
            if let Some(ready) = debouncer.observe_immediate(target, now) {
                if let Ok(mut slot) = self.controls.auto_fit_intent.lock() {
                    *slot = Some(ready);
                    debouncer.mark_dispatched(ready, now);
                } else {
                    debouncer.mark_failed();
                }
            }
        } else {
            debouncer.observe(target, now);
            if !debouncer.is_in_interactive_drag() {
                SetTimer(
                    window,
                    super::AUTO_FIT_DEBOUNCE,
                    super::AUTO_FIT_DEBOUNCE_MS,
                    None,
                );
            }
        }
    }

    pub(super) unsafe fn end_interactive_resize(&self, window: HWND) {
        if !self.controls.live_display
            || !self.controls.auto_fit_display.load(std::sync::atomic::Ordering::Acquire)
            || !self.playing.get()
            || self.compact.get().is_some()
        {
            self.auto_fit_debouncer
                .borrow_mut()
                .end_interactive_drag(std::time::Instant::now());
            return;
        }
        let now = std::time::Instant::now();
        let mut debouncer = self.auto_fit_debouncer.borrow_mut();
        // WM_SIZE already queued the last size. A title-bar move has no resize intent.
        KillTimer(window, super::AUTO_FIT_DEBOUNCE);
        if let Some(ready) = debouncer.end_interactive_drag(now) {
            if let Ok(mut slot) = self.controls.auto_fit_intent.lock() {
                *slot = Some(ready);
                debouncer.mark_dispatched(ready, now);
            } else {
                debouncer.mark_failed();
            }
        }
    }

    pub(super) unsafe fn flush_auto_fit(&self, window: HWND) {
        KillTimer(window, super::AUTO_FIT_DEBOUNCE);
        if !self.controls.live_display
            || !self.controls.auto_fit_display.load(std::sync::atomic::Ordering::Acquire)
            || !self.playing.get()
            || self.compact.get().is_some()
        {
            return;
        }
        let now = std::time::Instant::now();
        let mut debouncer = self.auto_fit_debouncer.borrow_mut();
        if let Some(ready) = debouncer.poll_ready(now) {
            if let Ok(mut slot) = self.controls.auto_fit_intent.lock() {
                *slot = Some(ready);
                debouncer.mark_dispatched(ready, now);
            } else {
                debouncer.mark_failed();
            }
        }
    }

    pub(super) unsafe fn toggle_auto_fit_display(&self, window: HWND) {
        let next = !self
            .controls
            .auto_fit_display
            .load(std::sync::atomic::Ordering::Acquire);
        self.controls
            .auto_fit_display
            .store(next, std::sync::atomic::Ordering::Release);
        super::state::save_auto_fit_display(next);
        if !next {
            KillTimer(window, super::AUTO_FIT_DEBOUNCE);
            if let Ok(mut slot) = self.controls.auto_fit_intent.lock() {
                *slot = None;
            }
            crate::stream_bar::push_hot_apply_toast("已锁定远端分辨率 · 缩放窗口不再修改分辨率");
        } else {
            crate::stream_bar::push_hot_apply_toast("已开启跟随窗口自动调整分辨率");
            self.schedule_auto_fit(window, false);
        }
        InvalidateRect(window, null(), 0);
    }

    unsafe fn monitor_rect_from_handle(monitor: HMONITOR) -> Option<RECT> {
        if monitor.is_null() {
            return None;
        }
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcMonitor)
    }

    unsafe fn monitor_rect(window: HWND) -> Option<RECT> {
        Self::monitor_rect_from_handle(MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST))
    }

    pub(super) unsafe fn monitor_rect_for_dpi_change(
        window: HWND,
        suggested: Option<RECT>,
    ) -> Option<RECT> {
        suggested
            .and_then(|rect| {
                Self::monitor_rect_from_handle(MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST))
            })
            .or_else(|| Self::monitor_rect(window))
    }

    pub(super) unsafe fn fit_fullscreen_monitor(&self, window: HWND) {
        if let Some(rect) = Self::monitor_rect(window) {
            SetWindowPos(
                window,
                null_mut(),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }
}

pub(super) unsafe fn initial_size(render_width: u32, render_height: u32) -> (i32, i32) {
    let dpi = GetDpiForSystem().max(96) as i32;
    let mut work = RECT::default();
    let bounds = (SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0)
        != 0)
        .then_some((work.right - work.left, work.bottom - work.top));
    initial_size_for_work_area(render_width, render_height, dpi, bounds)
}

fn initial_size_for_work_area(
    render_width: u32,
    render_height: u32,
    dpi: i32,
    bounds: Option<(i32, i32)>,
) -> (i32, i32) {
    let title = chrome::title_height(dpi);
    let min_width = chrome::scale(dpi, 620);
    let min_height = chrome::scale(dpi, 430);
    let mut width = (render_width.min(1440) as i32).max(min_width);
    let mut height = (render_height.min(960) as i32 + title).max(min_height);
    if let Some((work_width, work_height)) = bounds {
        width = width.min(work_width.max(1));
        height = height.min(work_height.max(1));
    }
    let viewport = chrome::rect(0, 0, width, (height - title).max(1));
    let video = letterbox(
        viewport,
        render_width.clamp(1, 8192) as i32,
        render_height.clamp(1, 8192) as i32,
    );
    (
        (video.right - video.left).max(min_width).min(width),
        (video.bottom - video.top + title)
            .max(min_height)
            .min(height),
    )
}

pub(super) fn normalize_zoom_percent(percent: u16) -> u16 {
    match percent {
        125 | 150 | 200 => percent,
        _ => 100,
    }
}

pub(super) fn zoomed_video_rect(area: RECT, width: i32, height: i32, zoom_percent: u16) -> RECT {
    let base = letterbox(area, width, height);
    let zoom = normalize_zoom_percent(zoom_percent);
    if zoom == 100 {
        return base;
    }
    let base_w = (base.right - base.left).max(1) as i64;
    let base_h = (base.bottom - base.top).max(1) as i64;
    let zoomed_w = ((base_w * i64::from(zoom) + 50) / 100).max(1) as i32;
    let zoomed_h = ((base_h * i64::from(zoom) + 50) / 100).max(1) as i32;
    let center_x = (area.left + area.right) / 2;
    let center_y = (area.top + area.bottom) / 2;
    let left = center_x - zoomed_w / 2;
    let top = center_y - zoomed_h / 2;
    RECT {
        left,
        top,
        right: left + zoomed_w,
        bottom: top + zoomed_h,
    }
}

pub(super) fn visible_video_rect(viewport: RECT, zoomed: RECT) -> RECT {
    let left = zoomed.left.max(viewport.left);
    let top = zoomed.top.max(viewport.top);
    let right = zoomed.right.min(viewport.right).max(left);
    let bottom = zoomed.bottom.min(viewport.bottom).max(top);
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

pub(super) fn map_pointer_to_video(
    (x, y): (i32, i32),
    visible: RECT,
    zoomed: RECT,
) -> Option<(i32, i32, i32, i32)> {
    let zoomed_w = zoomed.right - zoomed.left;
    let zoomed_h = zoomed.bottom - zoomed.top;
    if zoomed_w <= 0 || zoomed_h <= 0 {
        return None;
    }
    if x >= visible.left && x < visible.right && y >= visible.top && y < visible.bottom {
        Some((x - zoomed.left, y - zoomed.top, zoomed_w, zoomed_h))
    } else {
        None
    }
}

pub(super) fn letterbox(area: RECT, width: i32, height: i32) -> RECT {
    let wide = (area.right - area.left).max(1);
    let tall = (area.bottom - area.top).max(1);
    let (w, h) = if wide * height <= tall * width {
        (wide, (wide * height / width).max(1))
    } else {
        ((tall * width / height).max(1), tall)
    };
    let x = area.left + (wide - w) / 2;
    let y = area.top + (tall - h) / 2;
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub(super) fn target_rect_for_dpi_change(
    fullscreen: bool,
    monitor_rect: Option<RECT>,
    suggested: Option<RECT>,
) -> Option<RECT> {
    if fullscreen {
        monitor_rect
    } else {
        suggested
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;

    #[test]
    fn initial_window_fits_the_stream_without_unnecessary_letterbox_bands() {
        assert_eq!(
            initial_size_for_work_area(1920, 1080, 96, Some((1920, 1040))),
            (1440, 854)
        );
        assert_eq!(
            initial_size_for_work_area(3840, 2160, 96, Some((1280, 680))),
            (1130, 680)
        );
        assert_eq!(
            initial_size_for_work_area(3440, 1440, 144, Some((980, 650))),
            (980, 645)
        );
        assert_eq!(
            initial_size_for_work_area(8, 8, 96, Some((800, 650))),
            (620, 430)
        );
    }

    #[test]
    fn fullscreen_dpi_change_uses_monitor_rect_instead_of_scaled_suggestion() {
        let monitor = RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        let scaled_suggestion = RECT {
            left: 1920,
            top: 0,
            right: 4480,
            bottom: 1440,
        };
        let fs = target_rect_for_dpi_change(true, Some(monitor), Some(scaled_suggestion)).unwrap();
        assert_eq!((fs.left, fs.top, fs.right, fs.bottom), (1920, 0, 3840, 1080));

        let win =
            target_rect_for_dpi_change(false, Some(monitor), Some(scaled_suggestion)).unwrap();
        assert_eq!(
            (win.left, win.top, win.right, win.bottom),
            (1920, 0, 4480, 1440)
        );
    }

    #[test]
    fn borderless_window_style_strips_frame_and_restores_cleanly() {
        let normal = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_CLIPCHILDREN;
        let borderless = borderless_window_style(normal);
        assert_eq!(borderless & WS_CAPTION, 0);
        assert_eq!(borderless & WS_THICKFRAME, 0);
        assert_eq!(borderless & WS_MAXIMIZEBOX, 0);
        assert_ne!(borderless & WS_POPUP, 0);
        assert_ne!(borderless & WS_VISIBLE, 0);
        assert_ne!(borderless & WS_CLIPCHILDREN, 0);

        let restored = restore_windowed_style(normal);
        assert_eq!(restored & WS_POPUP, 0);
        assert_eq!(restored & WS_CAPTION, WS_CAPTION);
        assert_eq!(restored & WS_THICKFRAME, WS_THICKFRAME);
        assert_ne!(restored & WS_VISIBLE, 0);
        assert_ne!(restored & WS_CLIPCHILDREN, 0);

        // Fallback when saved style already lacked a standard frame
        let fallback = restore_windowed_style(WS_POPUP | WS_VISIBLE);
        assert_eq!(fallback & WS_POPUP, 0);
        assert_eq!(fallback & WS_OVERLAPPEDWINDOW, WS_OVERLAPPEDWINDOW);
    }

    #[test]
    fn viewport_zoom_scales_preserving_aspect_and_maps_pointer_accurately() {
        let viewport = RECT {
            left: 0,
            top: 44,
            right: 1920,
            bottom: 1124,
        };
        assert_eq!(normalize_zoom_percent(100), 100);
        assert_eq!(normalize_zoom_percent(125), 125);
        assert_eq!(normalize_zoom_percent(150), 150);
        assert_eq!(normalize_zoom_percent(200), 200);
        assert_eq!(normalize_zoom_percent(999), 100);

        let z100 = zoomed_video_rect(viewport, 1920, 1080, 100);
        assert_eq!((z100.left, z100.top, z100.right, z100.bottom), (0, 44, 1920, 1124));

        let z200 = zoomed_video_rect(viewport, 1920, 1080, 200);
        assert_eq!((z200.right - z200.left, z200.bottom - z200.top), (3840, 2160));
        let vis = visible_video_rect(viewport, z200);
        // Visible surface never intrudes into title bar (top == 44) or beyond viewport.
        assert_eq!((vis.left, vis.top, vis.right, vis.bottom), (0, 44, 1920, 1124));

        // Clicking exact center of viewport maps to exact center of remote video (0.5, 0.5).
        let center = map_pointer_to_video((960, 584), vis, z200).unwrap();
        assert_eq!(center, (1920, 1080, 3840, 2160));
        // Clicking top-left of visible viewport at 200% zoom maps to (0.25, 0.25) of remote frame.
        let tl = map_pointer_to_video((0, 44), vis, z200).unwrap();
        assert_eq!(tl, (960, 540, 3840, 2160));
        // Clicking inside the title bar (y < 44) is rejected.
        assert_eq!(map_pointer_to_video((500, 20), vis, z200), None);
    }
}
