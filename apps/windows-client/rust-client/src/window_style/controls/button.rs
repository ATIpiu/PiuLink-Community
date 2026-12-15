use super::{
    btn_data_prop_name, ctrl_prop_name, install_wnd_hook, silent_call_orig, start_leave_tracking,
    uninstall_wnd_hook, WndHook, ANIM_TIMER_ID, WM_MOUSELEAVE,
};
use crate::window_style::{animations_enabled, FrameClock, Spring};
use std::{cell::RefCell, ptr::null};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::InvalidateRect,
    UI::WindowsAndMessaging::*,
};

// ============================================================================
// 3. Tactile 120Hz Spring Subclass for BS_OWNERDRAW Buttons
// ============================================================================

struct ButtonAnim {
    hover: Spring,
    press: Spring,
    tracking: bool,
    clock: FrameClock,
}

pub unsafe fn subclass_owner_button(hwnd: HWND) {
    let anim = RefCell::new(ButtonAnim {
        hover: Spring::new(0.0),
        press: Spring::new(0.0),
        tracking: false,
        clock: FrameClock::new(),
    });
    if let Some(hook_ptr) = install_wnd_hook(hwnd, Some(owner_button_proc), anim) {
        let _ = SetPropW(hwnd, btn_data_prop_name().as_ptr(), hook_ptr.cast_mut().cast());
    }
}

pub unsafe fn button_motion(hwnd: HWND) -> (f32, f32) {
    if hwnd.is_null() {
        return (0.0, 0.0);
    }
    let hook = GetPropW(hwnd, btn_data_prop_name().as_ptr()) as *const WndHook<RefCell<ButtonAnim>>;
    if !hook.is_null() {
        if let Ok(anim) = (*hook).data.try_borrow() {
            return (
                anim.hover.pos.clamp(0.0, 1.0),
                anim.press.pos.clamp(0.0, 1.0),
            );
        }
    }
    (0.0, 0.0)
}

pub fn squish_rect(mut rect: RECT, press: f32, dpi: i32) -> RECT {
    let p = press.clamp(0.0, 1.0);
    if p <= 0.01 {
        return rect;
    }
    let dx = ((1.6 * dpi as f32 / 96.0) * p).round() as i32;
    let dy = ((1.0 * dpi as f32 / 96.0) * p).round() as i32;
    if rect.right - rect.left > dx * 2 + 6 && rect.bottom - rect.top > dy * 2 + 6 {
        rect.left += dx;
        rect.right -= dx;
        rect.top += dy;
        rect.bottom -= dy;
    }
    rect
}

unsafe extern "system" fn owner_button_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hook = GetPropW(hwnd, ctrl_prop_name().as_ptr()) as *const WndHook<RefCell<ButtonAnim>>;
    if hook.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let orig = (*hook).orig;
    let cell = &(*hook).data;
    match message {
        WM_ERASEBKGND => return 1,
        WM_SETTEXT | WM_ENABLE => return silent_call_orig(orig, hwnd, message, wparam, lparam),
        WM_MOUSEMOVE => {
            if let Ok(mut anim) = cell.try_borrow_mut() {
                start_leave_tracking(hwnd, &mut anim.tracking);
                if (anim.hover.target - 1.0).abs() > 0.01 {
                    anim.hover.set_target(1.0);
                    if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                        anim.clock.reset();
                        SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                    } else {
                        anim.hover.snap(1.0);
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
        }
        WM_MOUSELEAVE => {
            if let Ok(mut anim) = cell.try_borrow_mut() {
                anim.tracking = false;
                anim.hover.set_target(0.0);
                anim.press.set_target(0.0);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.hover.snap(0.0);
                    anim.press.snap(0.0);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            if let Ok(mut anim) = cell.try_borrow_mut() {
                anim.press.set_target(1.0);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.press.snap(1.0);
                }
            }
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED | WM_KILLFOCUS => {
            if let Ok(mut anim) = cell.try_borrow_mut() {
                anim.press.set_target(0.0);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.press.snap(0.0);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
        }
        WM_TIMER if wparam == ANIM_TIMER_ID => {
            let mut keep = false;
            if let Ok(mut anim) = cell.try_borrow_mut() {
                let dt = anim.clock.dt();
                let h_mov = anim.hover.step(dt, 420.0, 28.0);
                let p_mov = anim.press.step(dt, 520.0, 32.0);
                keep = h_mov || p_mov;
            }
            if !keep {
                KillTimer(hwnd, ANIM_TIMER_ID);
            }
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_NCDESTROY => {
            KillTimer(hwnd, ANIM_TIMER_ID);
            RemovePropW(hwnd, btn_data_prop_name().as_ptr());
            let _ = uninstall_wnd_hook::<RefCell<ButtonAnim>>(hwnd);
            return CallWindowProcW(orig, hwnd, message, wparam, lparam);
        }
        _ => {}
    }
    CallWindowProcW(orig, hwnd, message, wparam, lparam)
}
