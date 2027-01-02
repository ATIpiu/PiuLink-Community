use super::{
    client_area,
    drop_target::{
        normalize_drop_point_in_zoomed, revoke_drop_target, screen_to_client, DropHoverState,
        DropSignal, DroppedFilesEvent,
    },
    input::{
        compute_key_modifiers, is_non_repeating_key, modifiers, physical_virtual_key,
        tracked_modifier,
    },
    layout::target_rect_for_dpi_change,
    start_wait_animation,
    state::{HotkeyAction, State},
    AUTO_FIT_DEBOUNCE, DROP_EVENT, FINISH_FOR_RECONNECT, GUIDE_HIDE, MOUSE_LEAVE, NEW_FRAME,
    SESSION_ENDED, SPINNER, STARTUP_PHASE, TOAST_EXPIRE,
};
use crate::{
    chrome::{self, Button, Chrome},
    compact::CompactWindow,
    loading::Phase as WaitPhase,
    system_keys::SYSTEM_KEY,
};
use piulink_windows_player::{Input, StartupPhase};
use std::collections::HashMap;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::DwmDefWindowProc,
        Gdi::{InvalidateRect, ScreenToClient, HDC},
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetCapture, GetKeyState, ReleaseCapture, SetFocus, TrackMouseEvent, TME_LEAVE,
            TME_NONCLIENT, TRACKMOUSEEVENT, VK_CONTROL, VK_ESCAPE, VK_F11, VK_F4, VK_MENU,
            VK_PROCESSKEY,
        },
        WindowsAndMessaging::*,
    },
};

fn cursor_scale_percent() -> u16 {
    static SCALE: OnceLock<u16> = OnceLock::new();
    *SCALE.get_or_init(|| {
        std::env::var("PIULINK_CURSOR_SCALE")
            .ok()
            .and_then(|v| v.trim().parse::<u16>().ok())
            .map(|v| v.clamp(1, 200))
            .unwrap_or(100)
    })
}

unsafe fn resolve_scaled_cursor(idc: windows_sys::core::PCWSTR) -> HCURSOR {
    let scale = cursor_scale_percent();
    let base = LoadCursorW(null_mut(), idc);
    if scale == 100 || base.is_null() {
        return base;
    }
    static CACHE: OnceLock<Mutex<HashMap<usize, isize>>> = OnceLock::new();
    let key = idc as usize;
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(&cached) = guard.get(&key) {
            return cached as HCURSOR;
        }
    }
    let base_w = GetSystemMetrics(SM_CXCURSOR).max(16);
    let base_h = GetSystemMetrics(SM_CYCURSOR).max(16);
    let cx = ((base_w as i32 * scale as i32 + 50) / 100).max(1);
    let cy = ((base_h as i32 * scale as i32 + 50) / 100).max(1);
    let scaled = CopyImage(base as _, IMAGE_CURSOR, cx, cy, LR_COPYFROMRESOURCE) as HCURSOR;
    let chosen = if scaled.is_null() { base } else { scaled };
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, chosen as isize);
    }
    chosen
}

pub(super) unsafe extern "system" fn wndproc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        wndproc_inner(window, message, wparam, lparam)
    })) {
        Ok(result) => result,
        Err(_) => {
            eprintln!("PiuLink player: recovered from panic in window callback (msg=0x{message:04x})");
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
    }
}

const WM_NCUAHDRAWCAPTION: u32 = 0x00AE;
const WM_NCUAHDRAWFRAME: u32 = 0x00AF;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ToolbarPinState {
    #[default]
    None,
    /// Explicitly shown via Ctrl+Alt+Shift+T; stays visible across ordinary mouse moves
    /// until toggled off or until the pointer enters and then leaves the toolbar hover zone.
    PinnedAwaitingHover,
    /// Pointer entered the toolbar hover zone after being explicitly pinned; leaving the
    /// hover zone will now auto-hide the toolbar normally.
    HoveredAfterPin,
}

std::thread_local! {
    static TOOLBAR_PIN_STATES: std::cell::RefCell<std::collections::HashMap<usize, ToolbarPinState>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

pub(super) fn set_toolbar_pinned(window: HWND, pinned: bool) {
    let key = window as usize;
    TOOLBAR_PIN_STATES.with(|states| {
        let mut map = states.borrow_mut();
        if pinned {
            map.insert(key, ToolbarPinState::PinnedAwaitingHover);
        } else {
            map.remove(&key);
        }
    });
}

pub(super) fn clear_toolbar_pinned(window: HWND) {
    set_toolbar_pinned(window, false);
}

fn toolbar_pin_state(window: HWND) -> ToolbarPinState {
    let key = window as usize;
    TOOLBAR_PIN_STATES.with(|states| states.borrow().get(&key).copied().unwrap_or_default())
}

fn store_toolbar_pin_state(window: HWND, next: ToolbarPinState) {
    let key = window as usize;
    TOOLBAR_PIN_STATES.with(|states| {
        let mut map = states.borrow_mut();
        if next == ToolbarPinState::None {
            map.remove(&key);
        } else {
            map.insert(key, next);
        }
    });
}

pub(super) fn resolve_toolbar_visibility(
    playing: bool,
    frameless: bool,
    show_guide: bool,
    hovering: bool,
    pin: ToolbarPinState,
) -> (bool, ToolbarPinState) {
    if !playing || !frameless {
        return (false, ToolbarPinState::None);
    }
    let next_pin = match pin {
        ToolbarPinState::None => ToolbarPinState::None,
        ToolbarPinState::PinnedAwaitingHover => {
            if hovering {
                ToolbarPinState::HoveredAfterPin
            } else {
                ToolbarPinState::PinnedAwaitingHover
            }
        }
        ToolbarPinState::HoveredAfterPin => {
            if hovering {
                ToolbarPinState::HoveredAfterPin
            } else {
                ToolbarPinState::None
            }
        }
    };
    let visible = show_guide || hovering || next_pin != ToolbarPinState::None;
    (visible, next_pin)
}

unsafe fn invalidate_title_bar(state: &State, window: HWND) {
    if !state.is_frameless() {
        let mut area = client_area(window);
        if let Some(chrome) = state.chrome.borrow().as_ref() {
            area.bottom = chrome.viewport(area, false).top;
        }
        InvalidateRect(window, &area, 0);
    }
}

unsafe fn wndproc_inner(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(state) = (GetWindowLongPtrW(window, GWLP_USERDATA) as *const State).as_ref() else {
        return DefWindowProcW(window, message, wparam, lparam);
    };
    match message {
        WM_NCCALCSIZE => return 0,
        WM_NCUAHDRAWCAPTION | WM_NCUAHDRAWFRAME => return 0,
        WM_NCPAINT => {
            // WM_NCCALCSIZE returns 0 (entire window is client area), so DefWindowProcW
            // must not paint a native non-client frame/caption over our 44px custom bar.
            invalidate_title_bar(state, window);
            return 0;
        }
        // Keep activation and the native window manager while the client paints the entire frame.
        WM_NCACTIVATE => {
            let res = if Chrome::dwm_composition_enabled() {
                DefWindowProcW(window, message, wparam, -1)
            } else {
                1
            };
            invalidate_title_bar(state, window);
            return res;
        }
        WM_DWMCOMPOSITIONCHANGED => {
            Chrome::set_fullscreen(window, state.is_frameless());
            InvalidateRect(window, null(), 0);
            return 0;
        }
        WM_NCHITTEST => {
            let (x, y) = coordinates(lparam);
            let mut position = POINT { x, y };
            ScreenToClient(window, &mut position);
            let area = client_area(window);
            if let Some(chrome) = state.chrome.borrow().as_ref() {
                return chrome.hit_for_mode(
                    area,
                    position.x,
                    position.y,
                    state.windowed.get().is_some(),
                    state.is_borderless_window(),
                    IsZoomed(window) != 0,
                    state.playing.get(),
                ) as LRESULT;
            }
        }
        WM_NCMOUSEMOVE | WM_NCMOUSELEAVE => {
            if message == WM_NCMOUSEMOVE && wparam == HTMAXBUTTON as usize {
                if state.hovered.replace(Button::Maximize) != Button::Maximize {
                    invalidate_title_bar(state, window);
                }
                track_mouse_leave(window, TME_NONCLIENT);
            } else if state.hovered.get() == Button::Maximize {
                state.hovered.set(Button::None);
                invalidate_title_bar(state, window);
            }
            let mut result = 0;
            if DwmDefWindowProc(window, message, wparam, lparam, &mut result) != 0 {
                return result;
            }
            // Do not fall back to DefWindowProcW: UxTheme would paint native caption buttons over our title bar.
            return 0;
        }
        WM_NCLBUTTONDOWN if wparam == HTMAXBUTTON as usize => {
            state.press_local(window, Button::Maximize);
        }
        WM_NCLBUTTONUP if state.pressed.get() == Button::Maximize => {
            let (x, y) = coordinates(lparam);
            let mut position = POINT { x, y };
            ScreenToClient(window, &mut position);
            state.release_local(window, (position.x, position.y));
        }
        WM_GETMINMAXINFO => {
            if let Some(info) = (lparam as *mut MINMAXINFO).as_mut() {
                chrome::work_area(window, info);
                if state.compact.get().is_some() {
                    info.ptMinTrackSize.y = CompactWindow::min_height(window);
                }
            }
        }
        WM_SYSCOMMAND if wparam & 0xfff0 == SC_MAXIMIZE as usize => {
            state.restore_compact(window);
            return DefWindowProcW(window, message, wparam, lparam);
        }
        WM_DPICHANGED => {
            state.chrome.replace(Some(std::rc::Rc::new(
                Chrome::new(window).with_host_name(state.host_name.clone()),
            )));
            state.reset_surface_retry();
            let suggested = (lparam as *const RECT).as_ref().copied();
            if let Some(next) = target_rect_for_dpi_change(
                state.windowed.get().is_some(),
                State::monitor_rect_for_dpi_change(window, suggested),
                suggested,
            ) {
                SetWindowPos(
                    window,
                    null_mut(),
                    next.left,
                    next.top,
                    next.right - next.left,
                    next.bottom - next.top,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            state.schedule_auto_fit(window, false);
            if state.controls.hud_visible() {
                InvalidateRect(window, null(), 0);
            }
        }
        WM_DISPLAYCHANGE => {
            state.reset_surface_retry();
            if state.windowed.get().is_some() {
                state.fit_fullscreen_monitor(window);
            }
            InvalidateRect(window, null(), 0);
        }
        WM_ENTERMENULOOP => {
            state.release(window);
            return DefWindowProcW(window, message, wparam, lparam);
        }
        WM_ENTERSIZEMOVE => {
            state.release(window);
            state.auto_fit_debouncer.borrow_mut().begin_interactive_drag();
            KillTimer(window, AUTO_FIT_DEBOUNCE);
            return DefWindowProcW(window, message, wparam, lparam);
        }
        WM_EXITSIZEMOVE => {
            state.end_interactive_resize(window);
            return DefWindowProcW(window, message, wparam, lparam);
        }
        WM_SIZE | WM_MOVE => {
            if message == WM_SIZE {
                if wparam == SIZE_MINIMIZED as usize {
                    if let Ok(mut hud) = state.stats_hud.try_borrow_mut() {
                        hud.hide();
                    }
                } else {
                    state.reset_surface_retry_if_failed();
                    state.schedule_auto_fit(window, wparam == SIZE_MAXIMIZED as usize);
                }
                let painting = wparam != SIZE_MINIMIZED as usize;
                state
                    .controls
                    .painting
                    .store(painting, Ordering::Relaxed);
                if let Ok(Some(handle)) = state.gpu_surface.lock().map(|slot| slot.clone()) {
                    handle.set_painting(painting);
                }
                state.update_system_keys(window);
            }
            if let Some(video) = state
                .video_bounds(window)
                .filter(|_| state.relative_mouse.active())
            {
                state.relative_mouse.update_clip(window, video);
            }
            state.update_pointer_lock(window);
            if state.controls.painting.load(Ordering::Relaxed)
                && state.controls.hud_visible()
            {
                InvalidateRect(window, null(), 0);
            }
        }
        WM_PAINT => state.paint(window, null_mut()),
        WM_PRINTCLIENT if wparam != 0 => state.paint(window, wparam as HDC),
        WM_ERASEBKGND => return 1,
        NEW_FRAME => {
            if state.failure.get().is_some() {
                return 0;
            }
            let first_frame = !state.playing.replace(true);
            if first_frame {
                KillTimer(window, SPINNER);
                state.hovered.set(Button::None);
                state.pressed.set(Button::None);
                if GetCapture() == window {
                    ReleaseCapture();
                }
                if state.fullscreen_on_ready.replace(false) {
                    state.toggle_fullscreen(window);
                } else {
                    state.show_entry_guide(window);
                }
                if let Some(pad) = state.virtual_pad.borrow().as_ref() {
                    pad.set_enabled(true);
                }
                state.update_system_keys(window);
            }
            if state.absolute.get() && state.pointer_lock_requested() {
                let size = state
                    .picture
                    .lock()
                    .ok()
                    .and_then(|frame| frame.as_ref().map(|frame| (frame.width, frame.height)));
                if state.pointer_video_size.replace(size) != size {
                    state.update_pointer_lock(window);
                }
            }
            if first_frame || state.present_new_frame_needs_paint(window) {
                InvalidateRect(window, null(), 0);
            }
        }
        STARTUP_PHASE => {
            state
                .phase
                .set(if wparam == StartupPhase::Negotiating as usize {
                    WaitPhase::Negotiating
                } else {
                    WaitPhase::WaitingForFrame
                });
            InvalidateRect(window, null(), 0);
        }
        WM_TIMER if wparam == SPINNER => {
            state.tick.set(state.tick.get().wrapping_add(1));
            InvalidateRect(window, null(), 0);
        }
        WM_TIMER if wparam == FINISH_FOR_RECONNECT => {
            KillTimer(window, FINISH_FOR_RECONNECT);
            state.stop.store(true, Ordering::Release);
            DestroyWindow(window);
        }
        WM_TIMER if wparam == AUTO_FIT_DEBOUNCE => {
            state.flush_auto_fit(window);
        }
        WM_TIMER if wparam == TOAST_EXPIRE => {
            KillTimer(window, TOAST_EXPIRE);
            let armed = state.armed_toast_revision.replace(None);
            if let Some(snap) = crate::stream_bar::peek_hot_apply_toast() {
                if Some(snap.revision) == armed {
                    if let Some(mark) =
                        crate::stream_bar::mark_hot_apply_toast_displayed(snap.revision)
                    {
                        if mark.remaining_ms > 0 {
                            state.arm_toast_expiry_timer(window, snap.revision, mark.remaining_ms);
                            return 0;
                        }
                    }
                }
            }
            InvalidateRect(window, null(), 0);
        }
        WM_TIMER if wparam == GUIDE_HIDE => {
            KillTimer(window, GUIDE_HIDE);
            state.show_guide.set(false);
            if state.is_frameless() {
                let mut pt = POINT::default();
                let hovering = GetCursorPos(&mut pt) != 0
                    && ScreenToClient(window, &mut pt) != 0
                    && state.chrome.borrow().as_ref().is_some_and(|chrome| {
                        chrome.fullscreen_hover(
                            client_area(window),
                            (pt.x, pt.y),
                            state.show_toolbar.get(),
                        )
                    });
                let (visible, next_pin) = resolve_toolbar_visibility(
                    state.playing.get(),
                    true,
                    false,
                    hovering,
                    toolbar_pin_state(window),
                );
                store_toolbar_pin_state(window, next_pin);
                state.show_toolbar.set(visible);
            }
            InvalidateRect(window, null(), 0);
        }
        SESSION_ENDED if wparam == 1 && state.auto_reconnect => {
            if state.menu_open.get() {
                EndMenu();
            }
            state.playing.set(false);
            if let Ok(mut hud) = state.stats_hud.try_borrow_mut() {
                hud.hide();
            }
            state.update_system_keys(window);
            state.release(window);
            state.clear_gpu_surface();
            state.last_gpu_present.set(None);
            state.last_chrome_layout.set(None);
            if let Ok(mut picture) = state.picture.lock() {
                *picture = None;
            }
            if let Some(pad) = state.virtual_pad.borrow().as_ref() {
                pad.set_enabled(false);
            }
            state.phase.set(WaitPhase::Reconnecting);
            start_wait_animation(window);
            if SetTimer(window, FINISH_FOR_RECONNECT, 650, None) == 0 {
                DestroyWindow(window);
            } else {
                InvalidateRect(window, null(), 0);
            }
        }
        SESSION_ENDED if !state.playing.get() || wparam != 0 => {
            if state.menu_open.get() {
                EndMenu();
            }
            KillTimer(window, SPINNER);
            KillTimer(window, GUIDE_HIDE);
            KillTimer(window, TOAST_EXPIRE);
            state.armed_toast_revision.set(None);
            state.show_guide.set(false);
            state.playing.set(false);
            if let Ok(mut hud) = state.stats_hud.try_borrow_mut() {
                hud.hide();
            }
            state.update_system_keys(window);
            if let Some(pad) = state.virtual_pad.borrow().as_ref() {
                pad.set_enabled(false);
            }
            if let Ok(mut picture) = state.picture.lock() {
                *picture = None;
            }
            let description = match wparam {
                1 => "远端画面响应超时，请稍后重试。",
                2 => "当前画质或串流模式无法启动。",
                4 => "当前主机或 Windows 解码器无法使用 4:4:4。可选择 HEVC、AV1 或关闭 4:4:4 后重试。",
                _ => "串流连接已结束，请返回设备页重试。",
            };
            if state.failure.get().is_none() {
                state.failure.set(Some(description));
            }
            state.clear_gpu_surface();
            state.last_gpu_present.set(None);
            state.last_chrome_layout.set(None);
            state.release(window);
            InvalidateRect(window, null(), 0);
        }
        SESSION_ENDED | WM_CLOSE => {
            if message == WM_CLOSE && state.failure.get().is_none() {
                state.user_closed.set(true);
            }
            state.stop.store(true, Ordering::Release);
            if state.menu_open.get() {
                state.pending_close.set(true);
                // Wake the panel's GetMessage even when WM_CLOSE was sent synchronously.
                PostMessageW(window, WM_NULL, 0, 0);
                EndMenu();
                return 0;
            }
            state.restore_borderless_window(window, false);
            state.update_system_keys(window);
            state.release(window);
            state.clear_gpu_surface();
            state.last_gpu_present.set(None);
            state.last_chrome_layout.set(None);
            if let Ok(mut buffer) = state.paint_buffer.try_borrow_mut() {
                buffer.release();
            }
            if let Ok(mut hud) = state.stats_hud.try_borrow_mut() {
                hud.destroy();
            }
            DestroyWindow(window);
        }
        DROP_EVENT => {
            let mut needs_paint = false;
            let signals: Vec<DropSignal> = state
                .drop_receiver
                .borrow()
                .as_ref()
                .map(|rx| rx.try_iter().collect())
                .unwrap_or_default();
            let (visible_rect, zoomed_rect) =
                state.video_bounds_pair(window).unwrap_or_else(|| {
                    let vp = state.viewport(window);
                    (vp, vp)
                });
            for signal in signals {
                match signal {
                    DropSignal::Hover {
                        screen_x,
                        screen_y,
                        file_count,
                    } => {
                        let client_pt = screen_to_client(window, screen_x, screen_y);
                        let (nx, ny) =
                            normalize_drop_point_in_zoomed(client_pt, visible_rect, zoomed_rect);
                        let next = Some(DropHoverState {
                            nx,
                            ny,
                            file_count,
                        });
                        if state.drop_hover.replace(next) != next {
                            needs_paint = true;
                        }
                    }
                    DropSignal::Leave => {
                        if state.drop_hover.replace(None).is_some() {
                            needs_paint = true;
                        }
                    }
                    DropSignal::Dropped {
                        paths,
                        screen_x,
                        screen_y,
                        frozen_norm,
                        failed_items,
                        total_items,
                    } => {
                        if state.drop_hover.replace(None).is_some() {
                            needs_paint = true;
                        }
                        if failed_items > 0 {
                            let ok_count = total_items.saturating_sub(failed_items);
                            crate::stream_bar::push_hot_apply_toast(format!(
                                "部分虚拟文件暂存失败（成功 {ok_count}/{total_items}，失败 {failed_items}）"
                            ));
                            needs_paint = true;
                        }
                        if !paths.is_empty() {
                            let (drop_nx, drop_ny) = frozen_norm.unwrap_or_else(|| {
                                let client_pt = screen_to_client(window, screen_x, screen_y);
                                normalize_drop_point_in_zoomed(client_pt, visible_rect, zoomed_rect)
                            });
                            if let Ok(mut queue) = state.controls.pending_drops.lock() {
                                queue.push_back(DroppedFilesEvent {
                                    paths,
                                    drop_nx,
                                    drop_ny,
                                });
                            }
                        }
                    }
                }
            }
            if needs_paint {
                InvalidateRect(window, null(), 0);
            }
        }
        WM_DESTROY => {
            KillTimer(window, TOAST_EXPIRE);
            state.armed_toast_revision.set(None);
            clear_toolbar_pinned(window);
            revoke_drop_target(window);
            PostQuitMessage(0);
        }
        WM_ACTIVATE => {
            let active = (wparam & 0xffff) != WA_INACTIVE as usize;
            state.controls.focused.store(active, Ordering::Relaxed);
            state.update_system_keys(window);
            if active {
                state.sync_auto_relative_mouse(window);
                state.update_pointer_lock(window);
            } else {
                state.release(window);
                state.shortcut_keys.borrow_mut().clear();
                state.hotkey_keys.borrow_mut().clear();
            }
            invalidate_title_bar(state, window);
        }
        WM_SETFOCUS => {
            state.controls.focused.store(true, Ordering::Relaxed);
            state.update_system_keys(window);
            state.sync_auto_relative_mouse(window);
            state.update_pointer_lock(window);
            invalidate_title_bar(state, window);
        }
        WM_KILLFOCUS => {
            state.controls.focused.store(false, Ordering::Relaxed);
            state.update_system_keys(window);
            state.release(window);
            state.shortcut_keys.borrow_mut().clear();
            state.hotkey_keys.borrow_mut().clear();
            invalidate_title_bar(state, window);
        }
        WM_CAPTURECHANGED => {
            state.release_buttons();
            if state.pressed.replace(Button::None) != Button::None {
                InvalidateRect(window, null(), 0);
            }
        }
        MOUSE_LEAVE => {
            state.mouse.set(None);
            let hover_changed = state.hovered.get() != Button::Maximize
                && state.hovered.replace(Button::None) != Button::None;
            let (toolbar, next_pin) = resolve_toolbar_visibility(
                state.playing.get(),
                state.is_frameless(),
                state.show_guide.get(),
                false,
                toolbar_pin_state(window),
            );
            store_toolbar_pin_state(window, next_pin);
            let toolbar_changed = state.show_toolbar.replace(toolbar) != toolbar;
            if hover_changed || toolbar_changed {
                InvalidateRect(window, null(), 0);
            }
        }
        WM_SETCURSOR if lparam as u16 == HTCLIENT as u16 => {
            state.sync_auto_relative_mouse(window);
            let shape = state
                .controls
                .remote_cursor_shape
                .load(Ordering::Acquire);
            let mut point = POINT::default();
            if GetCursorPos(&mut point) != 0
                && ScreenToClient(window, &mut point) != 0
                && state.video_point(window, (point.x, point.y))
            {
                if state.relative_mouse.active()
                    || state.controls.cursor_hidden.load(Ordering::Relaxed)
                    || state.should_wait_for_remote_cursor_ack()
                {
                    SetCursor(null_mut());
                    return 1;
                }
                if shape == 13 || shape == 14 {
                    SetCursor(null_mut());
                    return 1;
                }
                let idc = match shape {
                    1 => IDC_IBEAM,
                    2 => IDC_HAND,
                    3 => IDC_SIZENS,
                    4 => IDC_SIZEWE,
                    5 => IDC_SIZENWSE,
                    6 => IDC_SIZENESW,
                    7 => IDC_SIZEALL,
                    8 => IDC_WAIT,
                    9 => IDC_APPSTARTING,
                    10 => IDC_CROSS,
                    11 => IDC_NO,
                    12 => IDC_HELP,
                    _ => IDC_ARROW,
                };
                SetCursor(resolve_scaled_cursor(idc));
                return 1;
            }
            return DefWindowProcW(window, message, wparam, lparam);
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP | SYSTEM_KEY => {
            if wparam == VK_PROCESSKEY as usize {
                return DefWindowProcW(window, message, wparam, lparam);
            }
            if message == SYSTEM_KEY
                && (!state.controls.focused.load(Ordering::Relaxed)
                    || state.compact.get().is_some())
            {
                return 0;
            }
            let code = physical_virtual_key(wparam as u8, lparam);
            let released = if message == SYSTEM_KEY {
                lparam & (1isize << 31) != 0
            } else {
                matches!(message, WM_KEYUP | WM_SYSKEYUP)
            };
            let raw_modifiers = modifiers() | if lparam & (1 << 24) != 0 { 0x10 } else { 0 };
            let alt_context = matches!(message, SYSTEM_KEY | WM_SYSKEYDOWN | WM_SYSKEYUP)
                && lparam & (1 << 29) != 0;
            let tracked = state
                .keys
                .borrow()
                .iter()
                .copied()
                .map(tracked_modifier)
                .fold(0, |left, right| left | right);
            let modifiers = compute_key_modifiers(
                raw_modifiers,
                &state.keys.borrow(),
                code,
                released,
                alt_context,
                message == SYSTEM_KEY,
            );
            if message == WM_SYSKEYDOWN
                && wparam == VK_F4 as usize
                && (!state.playing.get()
                    || state.view_only()
                    || !state.key_policy.get().captures(
                        state.windowed.get().is_some() || state.borderless_window.get().is_some(),
                    ))
            {
                return DefWindowProcW(window, message, wparam, lparam);
            }
            let local_modifiers = modifiers | tracked | (u8::from(alt_context) << 2);
            let repeated = lparam & (1 << 30) != 0;
            if state.local_shortcut(window, code, local_modifiers, released, repeated) {
                return 0;
            }
            if released {
                if let Some(action) = state.hotkey_keys.borrow_mut().remove(&code) {
                    match action {
                        HotkeyAction::Close => {
                            PostMessageW(window, WM_CLOSE, 0, 0);
                        }
                        HotkeyAction::Release => {
                            state.auto_capture_escaped.set(true);
                            state.release(window);
                        }
                        HotkeyAction::OpenMenu => state.open_menu(window),
                        HotkeyAction::ToggleFullscreen => {
                            state.toggle_fullscreen(window);
                            super::state::save_display_mode_preference(
                                if state.windowed.get().is_some() {
                                    state.fullscreen_mode_name
                                } else {
                                    "windowed"
                                },
                            );
                        }
                    }
                    return 0;
                }
            } else if state.hotkey_keys.borrow().contains_key(&code) {
                return 0;
            }
            let hotkey = if state.keys.borrow().contains(&code) {
                None
            } else if wparam == VK_ESCAPE as usize && !state.playing.get() {
                Some(HotkeyAction::Close)
            } else if code == b'Z' && modifiers & 7 == 7 && state.playing.get() {
                Some(HotkeyAction::Release)
            } else if code == b'O' && modifiers & 7 == 7 && state.playing.get() {
                Some(HotkeyAction::OpenMenu)
            } else if wparam == VK_F11 as usize && state.playing.get() {
                Some(HotkeyAction::ToggleFullscreen)
            } else if wparam == VK_ESCAPE as usize
                && GetKeyState(VK_CONTROL as i32) < 0
                && GetKeyState(VK_MENU as i32) < 0
            {
                Some(HotkeyAction::Close)
            } else {
                None
            };
            if let Some(action) = hotkey {
                if !released {
                    state.hotkey_keys.borrow_mut().insert(code, action);
                }
                return 0;
            } else if state.playing.get() && !state.view_only() && released {
                if state.keys.borrow_mut().remove(&code) {
                    state.map_key(code, released, modifiers, 0);
                }
            } else if state.playing.get() && !state.view_only() {
                let inserted = state.keys.borrow_mut().insert(code);
                if !(is_non_repeating_key(code) && (repeated || !inserted)) {
                    state.map_key(code, released, modifiers, 0);
                }
            }
        }
        WM_INPUT => {
            if !state.view_only() {
                if let Some((x, y)) = state.relative_mouse.movement(wparam, lparam) {
                    state.enqueue(Input::Relative { x, y });
                }
            }
            return DefWindowProcW(window, message, wparam, lparam);
        }
        WM_MOUSEMOVE => {
            let point = coordinates(lparam);
            track_mouse_leave(window, 0);
            let hovering = state.playing.get()
                && state.is_frameless()
                && state.chrome.borrow().as_ref().is_some_and(|chrome| {
                    chrome.fullscreen_hover(client_area(window), point, state.show_toolbar.get())
                });
            let (toolbar, next_pin) = resolve_toolbar_visibility(
                state.playing.get(),
                state.is_frameless(),
                state.show_guide.get(),
                hovering,
                toolbar_pin_state(window),
            );
            store_toolbar_pin_state(window, next_pin);
            let toolbar_changed = state.show_toolbar.replace(toolbar) != toolbar;
            let hover = state.local_button(window, point);
            if state.hovered.replace(hover) != hover || toolbar_changed {
                InvalidateRect(window, null(), 0);
            }
            if !state.view_only() && state.video_point(window, point) {
                state.sync_auto_relative_mouse(window);
                state.move_mouse(window, point);
            } else {
                state.mouse.set(None);
                // Detect PC-to-PC drag-out: user pressed LMB inside the video viewport in
                // desktop mouse mode and dragged past the streaming window boundary.
                if !state.view_only()
                    && state.playing.get()
                    && state.controls.virtual_file_drag
                    && state.absolute.get()
                    && !state.relative_mouse.active()
                    && !state.drag_out_emitted.get()
                {
                    if let Some((ox, oy)) = state.lmb_drag_origin.get() {
                        let moved = (point.0 - ox).abs() >= 8 || (point.1 - oy).abs() >= 8;
                        let client = client_area(window);
                        let outside_window = point.0 < client.left
                            || point.0 >= client.right
                            || point.1 < client.top
                            || point.1 >= client.bottom;
                        if moved && outside_window && state.buttons.borrow().contains(&1) {
                            state.drag_out_emitted.set(true);
                            state.lmb_drag_origin.set(None);
                            if GetCapture() == window {
                                ReleaseCapture();
                            }
                            if state.buttons.borrow_mut().remove(&1) {
                                state.enqueue(Input::Button {
                                    button: 1,
                                    released: true,
                                });
                            }
                            state.controls.drag_out_intent.store(true, Ordering::Release);
                        }
                    }
                }
            }
        }
        WM_LBUTTONDBLCLK | WM_MBUTTONDBLCLK | WM_RBUTTONDBLCLK | WM_XBUTTONDBLCLK
        | WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN | WM_XBUTTONDOWN | WM_LBUTTONUP
        | WM_MBUTTONUP | WM_RBUTTONUP | WM_XBUTTONUP => {
            let point = coordinates(lparam);
            if message == WM_LBUTTONUP && state.release_local(window, point) {
                return 0;
            }
            if matches!(message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
                let local = state.local_button(window, point);
                if local != Button::None {
                    state.press_local(window, local);
                    return 0;
                }
            }
            if state.view_only() {
                return 0;
            }
            let button = match message {
                WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => 1,
                WM_MBUTTONDOWN | WM_MBUTTONDBLCLK | WM_MBUTTONUP => 2,
                WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_RBUTTONUP => 3,
                _ => 3 + ((wparam >> 16) as u8).clamp(1, 2),
            };
            let released = matches!(
                message,
                WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP | WM_XBUTTONUP
            );
            if released {
                if button == 1 {
                    state.lmb_drag_origin.set(None);
                    state.drag_out_emitted.set(false);
                }
                if !state.buttons.borrow_mut().remove(&button) {
                    return 0;
                }
            } else {
                if !state.video_point(window, point) {
                    return 0;
                }
                if button == 1 && state.absolute.get() && !state.relative_mouse.active() {
                    state.lmb_drag_origin.set(Some(point));
                    state.drag_out_emitted.set(false);
                }
                SetFocus(window);
                state.auto_capture_escaped.set(false);
                state.sync_auto_relative_mouse(window);
                if !state.absolute.get() && !state.relative_mouse.active() {
                    if state.compact.get().is_none()
                        && state
                            .video_bounds(window)
                            .is_some_and(|video| state.relative_mouse.capture(window, video))
                    {
                        SetCursor(null_mut());
                    } else {
                        state.mouse.set(Some(point));
                    }
                }
                if state.absolute.get() && !state.relative_mouse.active() {
                    if state.buttons.borrow().is_empty() {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetCapture(window);
                    }
                    // Sync cursor coordinates right before emitting button DOWN so
                    // clicking immediately after a zoom or viewport change without
                    // moving the mouse lands on the updated remote pixel.
                    state.move_mouse(window, point);
                }
                state.buttons.borrow_mut().insert(button);
            }
            state.enqueue(Input::Button { button, released });
            if released && state.buttons.borrow().is_empty() && GetCapture() == window {
                ReleaseCapture();
            }
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL if state.playing.get() && !state.view_only() => {
            let (x, y) = coordinates(lparam);
            let mut point = POINT { x, y };
            if ScreenToClient(window, &mut point) != 0
                && state.video_point(window, (point.x, point.y))
            {
                state.enqueue(Input::Scroll {
                    amount: (wparam >> 16) as i16,
                    horizontal: message == WM_MOUSEHWHEEL,
                });
            }
        }
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    0
}

unsafe fn track_mouse_leave(window: HWND, flags: u32) {
    let mut tracking = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE | flags,
        hwndTrack: window,
        dwHoverTime: 0,
    };
    TrackMouseEvent(&mut tracking);
}

fn coordinates(value: LPARAM) -> (i32, i32) {
    (i32::from(value as i16), i32::from((value >> 16) as i16))
}

#[cfg(test)]
mod wndproc_tests {
    use super::*;

    fn releases_input_on_modal_message(message: u32) -> bool {
        matches!(message, WM_ENTERMENULOOP | WM_ENTERSIZEMOVE)
    }

    #[test]
    fn modal_loops_release_input() {
        // Modal menu and move/resize loops must release held keys and pointer clip.
        assert!(releases_input_on_modal_message(WM_ENTERMENULOOP));
        assert!(releases_input_on_modal_message(WM_ENTERSIZEMOVE));
        assert!(!releases_input_on_modal_message(WM_PAINT));
    }

    #[test]
    fn explicit_toolbar_pin_survives_ordinary_mouse_move_until_hover_leave_or_toggle_off() {
        // Ctrl+Alt+Shift+T pins toolbar while pointer is outside the hover zone.
        let pin = ToolbarPinState::PinnedAwaitingHover;
        let (visible, pin) = resolve_toolbar_visibility(true, true, false, false, pin);
        assert!(visible);
        assert_eq!(pin, ToolbarPinState::PinnedAwaitingHover);

        // Moving pointer into the toolbar transitions to HoveredAfterPin.
        let (visible, pin) = resolve_toolbar_visibility(true, true, false, true, pin);
        assert!(visible);
        assert_eq!(pin, ToolbarPinState::HoveredAfterPin);

        // Leaving the toolbar after hovering it auto-hides and clears the pin.
        let (visible, pin) = resolve_toolbar_visibility(true, true, false, false, pin);
        assert!(!visible);
        assert_eq!(pin, ToolbarPinState::None);

        // Exiting frameless mode always clears the pin and hides the toolbar.
        let (visible, pin) = resolve_toolbar_visibility(
            true,
            false,
            false,
            false,
            ToolbarPinState::PinnedAwaitingHover,
        );
        assert!(!visible);
        assert_eq!(pin, ToolbarPinState::None);
    }
}
