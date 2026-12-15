use super::{
    control_font, ctrl_prop_name, install_wnd_hook, query_parent_surface, silent_call_orig,
    uninstall_wnd_hook, window_text, WndHook,
};
use crate::{
    settings::Appearance,
    window_style::{lerp_color, paint_buffered, Colors},
};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::IsWindowEnabled,
        WindowsAndMessaging::*,
    },
};

// ============================================================================
// 1. Modern Flicker-Free STATIC Subclass (Zero White Rectangle Flash)
// ============================================================================

pub unsafe fn subclass_static(hwnd: HWND) {
    let _ = install_wnd_hook(hwnd, Some(static_proc), ());
}

unsafe fn paint_static_dc(hwnd: HWND, dc: HDC) {
    let mut rect = RECT::default();
    GetClientRect(hwnd, &mut rect);
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return;
    }
    let dark = Appearance::load().dark();
    let colors = Colors::load(dark);
    SetTextColor(dc, colors.ink);
    SetBkColor(dc, colors.card);
    let (brush, bg_col) = query_parent_surface(hwnd, dc, WM_CTLCOLORSTATIC, colors.card);
    if !brush.is_null() {
        FillRect(dc, &rect, brush);
    } else {
        let fallback = CreateSolidBrush(bg_col);
        FillRect(dc, &rect, fallback);
        DeleteObject(fallback);
    }
    let text = window_text(hwnd);
    if text.is_empty() {
        return;
    }
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let align_bits = style & 0x1f;
    let h_align = if align_bits == 1 {
        DT_CENTER
    } else if align_bits == 2 {
        DT_RIGHT
    } else {
        DT_LEFT
    };
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let single_line = align_bits == 0x0c
        || (style & 0x0200 != 0)
        || (!text.contains('\n') && (rect.bottom - rect.top) <= 30 * dpi / 96);
    let flags = if single_line {
        let v_align = if style & 0x0200 != 0 || (rect.bottom - rect.top) <= 34 * dpi / 96 {
            DT_VCENTER
        } else {
            0
        };
        h_align | v_align | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX
    } else {
        h_align | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX
    };
    let mut ink = GetTextColor(dc);
    if IsWindowEnabled(hwnd) == 0 {
        ink = lerp_color(ink, bg_col, 0.45);
    }
    let old_font = SelectObject(dc, control_font(hwnd));
    let old_mode = SetBkMode(dc, TRANSPARENT as i32);
    let old_color = SetTextColor(dc, ink);
    let wide_text: Vec<u16> = text.encode_utf16().chain([0]).collect();
    DrawTextW(dc, wide_text.as_ptr(), -1, &mut rect, flags);
    SetTextColor(dc, old_color);
    SetBkMode(dc, old_mode);
    SelectObject(dc, old_font);
}

unsafe extern "system" fn static_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hook = GetPropW(hwnd, ctrl_prop_name().as_ptr()) as *const WndHook<()>;
    if hook.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let orig = (*hook).orig;
    match message {
        WM_ERASEBKGND => 1,
        WM_SETTEXT | WM_ENABLE | WM_SETFONT => silent_call_orig(orig, hwnd, message, wparam, lparam),
        WM_PRINTCLIENT => {
            paint_static_dc(hwnd, wparam as HDC);
            0
        }
        WM_PAINT => {
            paint_buffered(hwnd, |dc, _| paint_static_dc(hwnd, dc));
            0
        }
        WM_NCDESTROY => {
            let _ = uninstall_wnd_hook::<()>(hwnd);
            CallWindowProcW(orig, hwnd, message, wparam, lparam)
        }
        _ => CallWindowProcW(orig, hwnd, message, wparam, lparam),
    }
}

// ============================================================================
// 2. Borderless Frosted EDIT Focus-Ring Notifier Subclass
// ============================================================================

pub unsafe fn subclass_edit(hwnd: HWND) {
    let _ = install_wnd_hook(hwnd, Some(edit_proc), ());
}

unsafe fn invalidate_parent_around(hwnd: HWND, pad: i32) {
    let parent = GetParent(hwnd);
    if parent.is_null() {
        return;
    }
    let mut r = RECT::default();
    if GetWindowRect(hwnd, &mut r) != 0 {
        MapWindowPoints(null_mut(), parent, (&mut r as *mut RECT).cast(), 2);
        InflateRect(&mut r, pad, pad);
        InvalidateRect(parent, &r, 0);
    }
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hook = GetPropW(hwnd, ctrl_prop_name().as_ptr()) as *const WndHook<()>;
    if hook.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let orig = (*hook).orig;
    match message {
        WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE => {
            let res = CallWindowProcW(orig, hwnd, message, wparam, lparam);
            invalidate_parent_around(hwnd, 20);
            InvalidateRect(hwnd, null(), 0);
            res
        }
        WM_NCDESTROY => {
            let _ = uninstall_wnd_hook::<()>(hwnd);
            CallWindowProcW(orig, hwnd, message, wparam, lparam)
        }
        _ => CallWindowProcW(orig, hwnd, message, wparam, lparam),
    }
}
