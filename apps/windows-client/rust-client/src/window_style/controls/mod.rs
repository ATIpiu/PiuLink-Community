mod button;
mod checkbox;
mod combo;
mod static_edit;

pub use button::{button_motion, squish_rect, subclass_owner_button};
pub use checkbox::subclass_checkbox;
#[allow(unused_imports)]
pub use combo::combo_items;
pub use combo::subclass_combo;
pub use static_edit::{subclass_edit, subclass_static};

use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::*,
    UI::{
        Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT},
        WindowsAndMessaging::*,
    },
};

pub(super) const ANIM_TIMER_ID: usize = 0x7a11;
pub(super) const WM_MOUSELEAVE: u32 = 0x02a3;

pub(super) fn ctrl_prop_name() -> &'static [u16] {
    use std::sync::OnceLock;
    static PROP: OnceLock<Vec<u16>> = OnceLock::new();
    PROP.get_or_init(|| "PiuLinkModernCtrlHook\0".encode_utf16().collect())
}

pub(super) fn btn_data_prop_name() -> &'static [u16] {
    use std::sync::OnceLock;
    static PROP: OnceLock<Vec<u16>> = OnceLock::new();
    PROP.get_or_init(|| "PiuLinkOwnerBtnAnim\0".encode_utf16().collect())
}

pub(super) struct WndHook<T> {
    pub(super) orig: WNDPROC,
    pub(super) data: T,
}

pub(super) unsafe fn install_wnd_hook<T>(
    hwnd: HWND,
    new_proc: WNDPROC,
    data: T,
) -> Option<*const WndHook<T>> {
    if hwnd.is_null() {
        return None;
    }
    let prop = ctrl_prop_name();
    if !GetPropW(hwnd, prop.as_ptr()).is_null() {
        return None;
    }
    let orig_raw = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
    if orig_raw == 0 {
        return None;
    }
    let orig: WNDPROC = std::mem::transmute(orig_raw);
    let boxed = Box::new(WndHook { orig, data });
    let ptr = Box::into_raw(boxed);
    if SetPropW(hwnd, prop.as_ptr(), ptr.cast()) == 0 {
        drop(Box::from_raw(ptr));
        return None;
    }
    SetWindowLongPtrW(
        hwnd,
        GWLP_WNDPROC,
        new_proc.map_or(0, |f| f as usize as isize),
    );
    Some(ptr)
}

pub(super) unsafe fn uninstall_wnd_hook<T>(hwnd: HWND) -> Option<(WNDPROC, Box<WndHook<T>>)> {
    let prop = ctrl_prop_name();
    let raw = RemovePropW(hwnd, prop.as_ptr()) as *mut WndHook<T>;
    if raw.is_null() {
        return None;
    }
    let hook = Box::from_raw(raw);
    if let Some(orig) = hook.orig {
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, orig as usize as isize);
    }
    Some((hook.orig, hook))
}

pub(super) unsafe fn silent_call_orig(
    orig: WNDPROC,
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let style = GetWindowLongW(hwnd, GWL_STYLE);
    if style & (WS_VISIBLE as i32) != 0 {
        SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_VISIBLE as i32));
        let res = CallWindowProcW(orig, hwnd, message, wparam, lparam);
        SetWindowLongW(hwnd, GWL_STYLE, style);
        InvalidateRect(hwnd, null(), 0);
        res
    } else {
        CallWindowProcW(orig, hwnd, message, wparam, lparam)
    }
}

pub(super) unsafe fn window_text(hwnd: HWND) -> String {
    let len = GetWindowTextLengthW(hwnd).clamp(0, 4096) as usize;
    if len == 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len + 1];
    let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&buf[..copied])
}

pub(super) unsafe fn query_parent_surface(
    hwnd: HWND,
    dc: HDC,
    ctl_msg: u32,
    fallback: u32,
) -> (HBRUSH, u32) {
    let parent = GetParent(hwnd);
    if !parent.is_null() {
        let brush = SendMessageW(parent, ctl_msg, dc as WPARAM, hwnd as LPARAM) as HBRUSH;
        if !brush.is_null() {
            let mut lb = LOGBRUSH::default();
            if GetObjectW(
                brush as _,
                std::mem::size_of::<LOGBRUSH>() as i32,
                (&mut lb as *mut LOGBRUSH).cast(),
            ) > 0
            {
                return (brush, lb.lbColor);
            }
            return (brush, GetBkColor(dc));
        }
    }
    (null_mut(), fallback)
}

pub(super) unsafe fn control_font(hwnd: HWND) -> HFONT {
    let f = SendMessageW(hwnd, WM_GETFONT, 0, 0) as HFONT;
    if f.is_null() {
        GetStockObject(DEFAULT_GUI_FONT as i32) as HFONT
    } else {
        f
    }
}

pub(super) unsafe fn start_leave_tracking(hwnd: HWND, tracking: &mut bool) {
    if !*tracking {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        if TrackMouseEvent(&mut tme) != 0 {
            *tracking = true;
        }
    }
}

/// Automatically installs modern subclasses onto all child controls of a dialog or panel.
pub unsafe fn install_modern_controls(parent: HWND) {
    let mut child = GetWindow(parent, GW_CHILD);
    while !child.is_null() {
        subclass_any_control(child);
        child = GetWindow(child, GW_HWNDNEXT);
    }
}

pub unsafe fn subclass_any_control(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let mut class_buf = [0u16; 32];
    let len = GetClassNameW(hwnd, class_buf.as_mut_ptr(), class_buf.len() as i32).max(0) as usize;
    let class = String::from_utf16_lossy(&class_buf[..len]);
    let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    if class.eq_ignore_ascii_case("Static") {
        subclass_static(hwnd);
    } else if class.eq_ignore_ascii_case("ComboBox") {
        subclass_combo(hwnd);
    } else if class.eq_ignore_ascii_case("Edit") {
        if style & (ES_MULTILINE as u32) == 0 {
            subclass_edit(hwnd);
        }
    } else if class.eq_ignore_ascii_case("Button") {
        let btn_type = style & 0x0f;
        if btn_type == BS_AUTOCHECKBOX as u32 || btn_type == BS_CHECKBOX as u32 {
            subclass_checkbox(hwnd);
        } else if btn_type == BS_OWNERDRAW as u32 {
            subclass_owner_button(hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::wide;
    use std::ffi::c_void;
    use windows_sys::Win32::{
        Foundation::RECT,
        System::LibraryLoader::GetModuleHandleW,
    };

    #[test]
    fn segmented_combobox_and_bento_checkbox_preserve_win32_messages_and_selection() {
        unsafe {
            let parent = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("ControlsFixture").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                600,
                400,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!parent.is_null());

            let combo = CreateWindowExW(
                0,
                wide("COMBOBOX").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD | WS_VISIBLE | CBS_DROPDOWNLIST as u32,
                20,
                20,
                280,
                160,
                parent,
                201usize as *mut c_void,
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!combo.is_null());
            subclass_combo(combo);
            for label in ["自动", "H.264", "HEVC", "AV1"] {
                SendMessageW(combo, CB_ADDSTRING, 0, wide(label).as_ptr() as LPARAM);
            }
            SendMessageW(combo, CB_SETCURSEL, 0, 0);

            let mut rc = RECT::default();
            GetClientRect(combo, &mut rc);
            assert!(
                rc.bottom - rc.top >= 30,
                "closed segmented combobox client height ({}) must fit 34px pill track",
                rc.bottom - rc.top
            );

            // Click segment index 2 ("HEVC")
            let seg2_x = ((rc.right - rc.left) * 5 / 8) as u16 as usize;
            let seg_y = ((rc.bottom - rc.top) / 2) as u16 as usize;
            SendMessageW(combo, WM_LBUTTONDOWN, 1, (seg2_x | (seg_y << 16)) as LPARAM);
            assert_eq!(SendMessageW(combo, CB_GETCURSEL, 0, 0), 2);

            // Bento checkbox tile click & BM_GETCHECK roundtrip
            let tile = CreateWindowExW(
                0,
                wide("BUTTON").as_ptr(),
                wide("HDR").as_ptr(),
                WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX as u32,
                20,
                80,
                180,
                54,
                parent,
                202usize as *mut c_void,
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!tile.is_null());
            subclass_checkbox(tile);
            assert_eq!(SendMessageW(tile, BM_GETCHECK, 0, 0), 0);
            let click_lp = (20usize | (20usize << 16)) as LPARAM;
            SendMessageW(tile, WM_LBUTTONDOWN, 1, click_lp);
            SendMessageW(tile, WM_LBUTTONUP, 0, click_lp);
            assert_eq!(SendMessageW(tile, BM_GETCHECK, 0, 0), 1);

            DestroyWindow(parent);
        }
    }
}
