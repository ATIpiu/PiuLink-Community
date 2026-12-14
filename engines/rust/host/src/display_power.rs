use std::{
    marker::PhantomData,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc,
    thread::{self, JoinHandle},
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{BeginPaint, EndPaint, FillRect, GetStockObject, UpdateWindow, BLACK_BRUSH, PAINTSTRUCT},
    System::{
        LibraryLoader::GetModuleHandleW,
        Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        },
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetSystemMetrics, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
        SendNotifyMessageW, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity,
        SetWindowPos, ShowWindow, TranslateMessage, HTTRANSPARENT, HWND_BROADCAST, HWND_TOPMOST,
        LWA_ALPHA, MA_NOACTIVATE, MSG, SC_MONITORPOWER, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
        WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_MOUSEACTIVATE,
        WM_NCHITTEST, WM_PAINT, WM_SYSCOMMAND, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    },
};

pub(crate) fn wake() {
    unsafe {
        if SetThreadExecutionState(ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED) == 0 {
            eprintln!("Could not request display wake");
        }
        let _ = SendNotifyMessageW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER as usize, -1);
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let _ = SendInput(&[input], size_of::<INPUT>() as i32);
    }
}

// Win32 tracks this request on the thread that owns the capture loop.
pub(crate) struct DisplayAwake(PhantomData<Rc<()>>);

impl DisplayAwake {
    pub(crate) fn acquire() -> Option<Self> {
        if unsafe {
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)
        } == 0
        {
            eprintln!("Could not keep the capture display awake");
            return None;
        }
        Some(Self(PhantomData))
    }
}

impl Drop for DisplayAwake {
    fn drop(&mut self) {
        if unsafe { SetThreadExecutionState(ES_CONTINUOUS) } == 0 {
            eprintln!("Could not release the capture display power request");
        }
    }
}

#[allow(dead_code)]
const BLANKER_CLASS: &[u16] = &[
    b'P' as u16, b'i' as u16, b'u' as u16, b'L' as u16, b'i' as u16, b'n' as u16, b'k' as u16,
    b'S' as u16, b'c' as u16, b'r' as u16, b'e' as u16, b'e' as u16, b'n' as u16, b'B' as u16,
    b'l' as u16, b'a' as u16, b'n' as u16, b'k' as u16, b'e' as u16, b'r' as u16, 0,
];
#[allow(dead_code)]
const BLANKER_TIMER_ID: usize = 1;
#[allow(dead_code)]
const BLANKER_TIMER_MS: u32 = 1000;

#[allow(dead_code)]
unsafe fn virtual_screen_bounds() -> (i32, i32, i32, i32) {
    let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
    let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
    (x, y, w, h)
}

#[allow(dead_code)]
unsafe extern "system" fn blanker_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let mut rect: RECT = std::mem::zeroed();
                if GetClientRect(hwnd, &mut rect) != 0 {
                    FillRect(hdc, &rect, GetStockObject(BLACK_BRUSH));
                }
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_TIMER => {
            let (x, y, w, h) = virtual_screen_bounds();
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            0
        }
        WM_CLOSE => {
            let _ = KillTimer(hwnd, BLANKER_TIMER_ID);
            let _ = DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Covers all physical displays on the host with a click-through solid black overlay
/// marked `WDA_EXCLUDEFROMCAPTURE` so DXGI/WGC streaming continues uninterrupted while
/// the physical screen remains blank. Automatically torn down on drop.
#[allow(dead_code)]
#[derive(Default)]
pub(crate) struct HostScreenBlanker {
    active: Option<(isize, JoinHandle<()>)>,
}

#[allow(dead_code)]
impl HostScreenBlanker {
    pub(crate) fn set_enabled(&mut self, enabled: bool) -> bool {
        if enabled {
            if self.active.is_some() {
                return true;
            }
            let (tx, rx) = mpsc::sync_channel::<Result<isize, &'static str>>(1);
            let Ok(handle) = thread::Builder::new()
                .name("piulink-screen-blanker".into())
                .spawn(move || unsafe {
                    let hinstance = GetModuleHandleW(null());
                    let wc = WNDCLASSW {
                        style: 0,
                        lpfnWndProc: Some(blanker_wndproc),
                        cbClsExtra: 0,
                        cbWndExtra: 0,
                        hInstance: hinstance,
                        hIcon: null_mut(),
                        hCursor: null_mut(),
                        hbrBackground: GetStockObject(BLACK_BRUSH),
                        lpszMenuName: null(),
                        lpszClassName: BLANKER_CLASS.as_ptr(),
                    };
                    let _ = RegisterClassW(&wc);
                    let (x, y, w, h) = virtual_screen_bounds();
                    let ex_style = WS_EX_TOPMOST
                        | WS_EX_TOOLWINDOW
                        | WS_EX_NOACTIVATE
                        | WS_EX_TRANSPARENT
                        | WS_EX_LAYERED;
                    let hwnd = CreateWindowExW(
                        ex_style,
                        BLANKER_CLASS.as_ptr(),
                        BLANKER_CLASS.as_ptr(),
                        WS_POPUP,
                        x,
                        y,
                        w,
                        h,
                        null_mut(),
                        null_mut(),
                        hinstance,
                        null_mut(),
                    );
                    if hwnd.is_null() {
                        let _ = tx.send(Err("CreateWindowExW failed"));
                        return;
                    }
                    if SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0 {
                        let _ = DestroyWindow(hwnd);
                        let _ = tx.send(Err("SetLayeredWindowAttributes failed"));
                        return;
                    }
                    // Exclude the blanking overlay from DXGI/WGC capture BEFORE showing it.
                    if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0 {
                        let _ = DestroyWindow(hwnd);
                        let _ = tx.send(Err("SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) failed"));
                        return;
                    }
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        w,
                        h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                    let _ = UpdateWindow(hwnd);
                    let _ = SetTimer(hwnd, BLANKER_TIMER_ID, BLANKER_TIMER_MS, None);
                    let _ = tx.send(Ok(hwnd as isize));

                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                        let _ = TranslateMessage(&msg);
                        let _ = DispatchMessageW(&msg);
                    }
                })
            else {
                eprintln!("Host screen blanker: failed to spawn worker thread");
                return false;
            };

            match rx.recv() {
                Ok(Ok(hwnd)) => {
                    self.active = Some((hwnd, handle));
                    eprintln!("Host screen blanker: enabled (WDA_EXCLUDEFROMCAPTURE)");
                    true
                }
                Ok(Err(reason)) => {
                    eprintln!("Host screen blanker: declined ({reason})");
                    let _ = handle.join();
                    false
                }
                Err(_) => {
                    eprintln!("Host screen blanker: worker exited unexpectedly");
                    let _ = handle.join();
                    false
                }
            }
        } else {
            if let Some((hwnd, handle)) = self.active.take() {
                unsafe {
                    let _ = PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
                }
                let _ = handle.join();
                eprintln!("Host screen blanker: disabled");
            }
            true
        }
    }
}

impl Drop for HostScreenBlanker {
    fn drop(&mut self) {
        let _ = self.set_enabled(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "uses a real Windows thread execution state"]
    fn display_request_is_present_inside_the_capture_scope_and_released_on_exit() {
        std::thread::spawn(|| {
            let awake = DisplayAwake::acquire().expect("display power request was refused");
            let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
            assert_ne!(previous & ES_DISPLAY_REQUIRED, 0);
            drop(awake);
            let previous = unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            assert_ne!(previous, 0);
            assert_eq!(previous & ES_DISPLAY_REQUIRED, 0);
        })
        .join()
        .unwrap();
    }
}
