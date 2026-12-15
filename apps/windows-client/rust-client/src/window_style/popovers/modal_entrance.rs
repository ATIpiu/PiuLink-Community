use super::super::animations_enabled;
use super::super::{FrameClock, Spring};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{RedrawWindow, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE},
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::*,
    },
};

const MODAL_TIMER: usize = 0x8b02;

fn modal_prop_name() -> &'static [u16] {
    use std::sync::OnceLock;
    static PROP: OnceLock<Vec<u16>> = OnceLock::new();
    PROP.get_or_init(|| "PiuLinkModalEntranceProp\0".encode_utf16().collect())
}

struct ModalEntrance {
    orig_proc: WNDPROC,
    progress: Spring,
    target_y: i32,
    offset_px: i32,
    started: bool,
    clock: FrameClock,
}

/// Installs a smooth 120Hz glide+fade entrance (`y +10px -> 0`, `alpha 0 -> 255`) on a modal
/// window when it becomes visible (`WM_SHOWWINDOW`), automatically removing `WS_EX_LAYERED`
/// once settled so ClearType text remains 100% razor-sharp. Hidden unit-test windows never trigger.
pub unsafe fn animate_modal_entrance(hwnd: HWND) {
    if hwnd.is_null() || !animations_enabled() {
        return;
    }
    let prop = modal_prop_name();
    if !GetPropW(hwnd, prop.as_ptr()).is_null() {
        return;
    }
    let orig_raw = GetWindowLongPtrW(hwnd, GWLP_WNDPROC);
    if orig_raw == 0 {
        return;
    }
    let orig_proc: WNDPROC = std::mem::transmute(orig_raw);
    let state = Box::new(RefCell::new(ModalEntrance {
        orig_proc,
        progress: Spring::new(0.0),
        target_y: 0,
        offset_px: 10,
        started: false,
        clock: FrameClock::new(),
    }));
    let ptr = Box::into_raw(state);
    if SetPropW(hwnd, prop.as_ptr(), ptr.cast()) == 0 {
        drop(Box::from_raw(ptr));
        return;
    }
    SetWindowLongPtrW(
        hwnd,
        GWLP_WNDPROC,
        modal_entrance_proc as *const () as usize as isize,
    );
}

unsafe fn finish_modal_entrance(hwnd: HWND, cell: *const RefCell<ModalEntrance>) {
    KillTimer(hwnd, MODAL_TIMER);
    let mut orig_proc = None;
    let mut started = false;
    let mut target_y = 0;
    if let Ok(state) = (*cell).try_borrow() {
        orig_proc = state.orig_proc;
        started = state.started;
        target_y = state.target_y;
    }
    if let Some(orig) = orig_proc {
        SetWindowLongPtrW(hwnd, GWLP_WNDPROC, orig as usize as isize);
    }
    if !RemovePropW(hwnd, modal_prop_name().as_ptr()).is_null() {
        drop(Box::from_raw(cell.cast_mut()));
    }
    if started && IsWindow(hwnd) != 0 {
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr) != 0 {
            SetWindowPos(
                hwnd,
                null_mut(),
                wr.left,
                target_y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED as isize));
        RedrawWindow(
            hwnd,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
        );
    }
}

unsafe extern "system" fn modal_entrance_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cell = GetPropW(hwnd, modal_prop_name().as_ptr()) as *const RefCell<ModalEntrance>;
        if cell.is_null() {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let orig_proc = (*cell).try_borrow().ok().and_then(|s| s.orig_proc);
        match message {
            WM_SHOWWINDOW if wparam != 0 => {
                let mut start_y = None;
                if let Ok(mut state) = (*cell).try_borrow_mut() {
                    if !state.started {
                        let mut wr = RECT::default();
                        if GetWindowRect(hwnd, &mut wr) != 0 {
                            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
                            state.target_y = wr.top;
                            state.offset_px = 10 * dpi / 96;
                            state.progress.snap(0.0);
                            state.progress.set_target(1.0);
                            state.clock.reset();
                            state.started = true;
                            start_y = Some((wr.left, state.target_y + state.offset_px));
                        }
                    }
                }
                if let Some((x, y)) = start_y {
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | (WS_EX_LAYERED as isize));
                    SetLayeredWindowAttributes(hwnd, 0, 12, LWA_ALPHA);
                    SetWindowPos(
                        hwnd,
                        null_mut(),
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                let res = CallWindowProcW(orig_proc, hwnd, message, wparam, lparam);
                if start_y.is_some() {
                    SetTimer(hwnd, MODAL_TIMER, 8, None);
                }
                return res;
            }
            WM_TIMER if wparam == MODAL_TIMER => {
                let mut done = true;
                let mut alpha = 255u8;
                let mut next_y = 0;
                if let Ok(mut state) = (*cell).try_borrow_mut() {
                    let dt = state.clock.dt();
                    let moving = state.progress.step(dt, 440.0, 32.0);
                    let p = state.progress.pos.clamp(0.0, 1.0);
                    alpha = (p * 255.0 + 0.5).clamp(16.0, 255.0) as u8;
                    next_y = state.target_y + ((1.0 - p) * state.offset_px as f32).round() as i32;
                    done = !moving || p >= 0.992;
                }
                if done {
                    finish_modal_entrance(hwnd, cell);
                } else {
                    let mut wr = RECT::default();
                    if GetWindowRect(hwnd, &mut wr) != 0 {
                        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
                        SetWindowPos(
                            hwnd,
                            null_mut(),
                            wr.left,
                            next_y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                }
                return 0;
            }
            WM_NCDESTROY => {
                KillTimer(hwnd, MODAL_TIMER);
                if let Some(orig) = orig_proc {
                    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, orig as usize as isize);
                }
                if !RemovePropW(hwnd, modal_prop_name().as_ptr()).is_null() {
                    drop(Box::from_raw(cell.cast_mut()));
                }
                return CallWindowProcW(orig_proc, hwnd, message, wparam, lparam);
            }
            _ => {}
        }
        CallWindowProcW(orig_proc, hwnd, message, wparam, lparam)
    }))
    .unwrap_or_else(|_| DefWindowProcW(hwnd, message, wparam, lparam))
}
