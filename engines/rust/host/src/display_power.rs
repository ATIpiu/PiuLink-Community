use std::{
    cell::Cell,
    marker::PhantomData,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
    sync::mpsc,
    thread::{self, JoinHandle},
};
use windows::Win32::Foundation::HWND as WinHwnd;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_0, INPUT_MOUSE, MOD_ALT,
    MOD_CONTROL, MOD_NOREPEAT, MOUSEEVENTF_MOVE, MOUSEINPUT,
};
use windows_sys::core::BOOL;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{
        BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse,
        EndPaint, EnumDisplayMonitors, FillRect, RoundRect, SelectObject, SetBkMode, SetTextColor,
        UpdateWindow, CLEARTYPE_QUALITY, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_SINGLELINE,
        DT_VCENTER, DT_WORDBREAK, FF_SWISS, FW_NORMAL, FW_SEMIBOLD, HDC, HMONITOR,
        InvalidateRect, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
    },
    System::{
        LibraryLoader::GetModuleHandleW,
        Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        },
    },
    UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
        GetMessageW, GetSystemMetrics, GetWindowRect, IsWindow, IsWindowVisible, KillTimer,
        PostMessageW, PostQuitMessage, RegisterClassW, SendNotifyMessageW,
        SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
        TranslateMessage, HTTRANSPARENT, HWND_BROADCAST, HWND_TOPMOST, LWA_ALPHA, MA_NOACTIVATE,
        MSG, SC_MONITORPOWER, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
        WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_HOTKEY, WM_MOUSEACTIVATE,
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
        let inputs = [
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 1,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_MOVE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: -1,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_MOVE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

const DISPLAY_AWAKE_FLAGS: u32 = ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED;
const DISPLAY_AWAKE_RELEASE_RETRIES: usize = 3;

struct DisplayAwakeThreadState {
    refs: Cell<usize>,
    release_failed: Cell<bool>,
}

impl DisplayAwakeThreadState {
    const fn new() -> Self {
        Self {
            refs: Cell::new(0),
            release_failed: Cell::new(false),
        }
    }

    fn has_pending_release_failure(&self) -> bool {
        self.release_failed.get()
    }
}

thread_local! {
    static DISPLAY_AWAKE_STATE: DisplayAwakeThreadState = const { DisplayAwakeThreadState::new() };
}

fn acquire_display_awake_ref(
    state: &DisplayAwakeThreadState,
    mut set_state: impl FnMut(u32) -> u32,
) -> bool {
    if set_state(DISPLAY_AWAKE_FLAGS) == 0 {
        return false;
    }
    state.refs.set(state.refs.get().saturating_add(1));
    state.release_failed.set(false);
    true
}

fn release_display_awake_ref(
    state: &DisplayAwakeThreadState,
    mut set_state: impl FnMut(u32) -> u32,
) -> bool {
    let prev = state.refs.get();
    if prev == 0 {
        if state.release_failed.get() {
            return retry_pending_display_awake_release(state, set_state);
        }
        return true;
    }
    let next = prev - 1;
    state.refs.set(next);
    if next == 0 {
        for _ in 0..DISPLAY_AWAKE_RELEASE_RETRIES {
            if set_state(ES_CONTINUOUS) != 0 {
                state.release_failed.set(false);
                return true;
            }
        }
        state.release_failed.set(true);
        false
    } else {
        true
    }
}

fn retry_pending_display_awake_release(
    state: &DisplayAwakeThreadState,
    mut set_state: impl FnMut(u32) -> u32,
) -> bool {
    if !state.release_failed.get() || state.refs.get() > 0 {
        return true;
    }
    for _ in 0..DISPLAY_AWAKE_RELEASE_RETRIES {
        if set_state(ES_CONTINUOUS) != 0 {
            state.release_failed.set(false);
            return true;
        }
    }
    false
}

// Win32 tracks SetThreadExecutionState per-thread; ref-count on the owning
// thread so nested guards never prematurely clear ES_CONTINUOUS.
pub(crate) struct DisplayAwake(PhantomData<Rc<()>>);

impl DisplayAwake {
    pub(crate) fn acquire() -> Option<Self> {
        let acquired = DISPLAY_AWAKE_STATE.with(|state| {
            acquire_display_awake_ref(state, |flags| unsafe { SetThreadExecutionState(flags) })
        });
        if !acquired {
            eprintln!("Could not keep the capture display awake");
            return None;
        }
        Some(Self(PhantomData))
    }

    #[allow(dead_code)]
    pub(crate) fn has_pending_release_failure() -> bool {
        DISPLAY_AWAKE_STATE.with(DisplayAwakeThreadState::has_pending_release_failure)
    }

    #[allow(dead_code)]
    pub(crate) fn retry_pending_release() -> bool {
        DISPLAY_AWAKE_STATE.with(|state| {
            retry_pending_display_awake_release(state, |flags| unsafe {
                SetThreadExecutionState(flags)
            })
        })
    }
}

impl Drop for DisplayAwake {
    fn drop(&mut self) {
        let released = DISPLAY_AWAKE_STATE.with(|state| {
            release_display_awake_ref(state, |flags| unsafe { SetThreadExecutionState(flags) })
        });
        if !released {
            eprintln!(
                "Could not release the capture display power request after {DISPLAY_AWAKE_RELEASE_RETRIES} attempts; pending release failure recorded on owning thread"
            );
        }
    }
}

const BLANKER_CLASS: &[u16] = &[
    b'P' as u16, b'i' as u16, b'u' as u16, b'L' as u16, b'i' as u16, b'n' as u16, b'k' as u16,
    b'S' as u16, b'c' as u16, b'r' as u16, b'e' as u16, b'e' as u16, b'n' as u16, b'B' as u16,
    b'l' as u16, b'a' as u16, b'n' as u16, b'k' as u16, b'e' as u16, b'r' as u16, 0,
];
const BLANKER_TIMER_ID: usize = 1;
const BLANKER_TIMER_MS: u32 = 1000;
const BLANKER_UNLOCK_HOTKEY_ID: i32 = 1;

const PRIVACY_BG_COLOR: u32 = 0x0014_100C; // RGB(12, 16, 20)
const PRIVACY_CARD_COLOR: u32 = 0x0024_1D17; // RGB(23, 29, 36)
const PRIVACY_BORDER_COLOR: u32 = 0x0046_392F; // RGB(47, 57, 70)
const PRIVACY_ACCENT_COLOR: u32 = 0x00F5_A538; // RGB(56, 165, 245)
const PRIVACY_TITLE_COLOR: u32 = 0x00FA_F7F4; // RGB(244, 247, 250)
const PRIVACY_SUBTITLE_COLOR: u32 = 0x00C4_B8AE; // RGB(174, 184, 196)
const PRIVACY_HINT_COLOR: u32 = 0x0096_887C; // RGB(124, 136, 150)

fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn monitor_rect_to_client(monitor: RECT, origin_x: i32, origin_y: i32) -> RECT {
    RECT {
        left: monitor.left - origin_x,
        top: monitor.top - origin_y,
        right: monitor.right - origin_x,
        bottom: monitor.bottom - origin_y,
    }
}

fn compute_privacy_scale(width: i32, height: i32) -> f32 {
    let min_side = width.min(height).max(1) as f32;
    (min_side / 1080.0).clamp(0.6, 2.2)
}

unsafe fn virtual_screen_bounds() -> (i32, i32, i32, i32) {
    let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
    let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
    let w = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
    let h = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
    (x, y, w, h)
}

unsafe extern "system" fn collect_monitor_rect(
    _hmon: HMONITOR,
    _hdc: HDC,
    rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    if !rect.is_null() && lparam != 0 {
        let out = &mut *(lparam as *mut Vec<RECT>);
        out.push(*rect);
    }
    1
}

unsafe fn collect_client_monitor_rects(hwnd: HWND, fallback: RECT) -> Vec<RECT> {
    let mut win_rect: RECT = std::mem::zeroed();
    if GetWindowRect(hwnd, &mut win_rect) == 0 {
        return vec![fallback];
    }
    let mut raw: Vec<RECT> = Vec::new();
    let _ = EnumDisplayMonitors(
        null_mut(),
        null(),
        Some(collect_monitor_rect),
        (&mut raw as *mut Vec<RECT>) as LPARAM,
    );
    if raw.is_empty() {
        return vec![fallback];
    }
    raw.into_iter()
        .map(|r| monitor_rect_to_client(r, win_rect.left, win_rect.top))
        .collect()
}

unsafe fn create_privacy_font(height_px: i32, weight: i32) -> windows_sys::Win32::Graphics::Gdi::HFONT {
    let face = to_wide_null("Microsoft YaHei UI");
    CreateFontW(
        -height_px.max(10),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET.into(),
        0,
        0,
        CLEARTYPE_QUALITY.into(),
        (DEFAULT_PITCH | FF_SWISS).into(),
        face.as_ptr(),
    )
}

unsafe fn draw_privacy_card(hdc: HDC, area: RECT) {
    let width = area.right - area.left;
    let height = area.bottom - area.top;
    if width < 160 || height < 120 {
        return;
    }

    let scale = compute_privacy_scale(width, height);
    let card_w = ((560.0 * scale) as i32).min(width - 48).max(260);
    let card_h = ((270.0 * scale) as i32).min(height - 48).max(160);
    let cx = area.left + width / 2;
    let cy = area.top + height / 2;
    let card = RECT {
        left: cx - card_w / 2,
        top: cy - card_h / 2,
        right: cx + card_w / 2,
        bottom: cy + card_h / 2,
    };

    let card_brush = CreateSolidBrush(PRIVACY_CARD_COLOR);
    let border_pen = CreatePen(PS_SOLID, (1.5 * scale).round().max(1.0) as i32, PRIVACY_BORDER_COLOR);
    let old_brush = SelectObject(hdc, card_brush);
    let old_pen = SelectObject(hdc, border_pen);
    let radius = (22.0 * scale).round() as i32;
    let _ = RoundRect(hdc, card.left, card.top, card.right, card.bottom, radius, radius);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    let _ = DeleteObject(card_brush);
    let _ = DeleteObject(border_pen);

    // Subtle status indicator dot above the title.
    let dot_r = (8.0 * scale).round().max(4.0) as i32;
    let dot_cy = card.top + (50.0 * scale).round() as i32;
    let dot_brush = CreateSolidBrush(PRIVACY_ACCENT_COLOR);
    let dot_pen = CreatePen(PS_SOLID, 1, PRIVACY_ACCENT_COLOR);
    let prev_b = SelectObject(hdc, dot_brush);
    let prev_p = SelectObject(hdc, dot_pen);
    let _ = Ellipse(hdc, cx - dot_r, dot_cy - dot_r, cx + dot_r, dot_cy + dot_r);
    SelectObject(hdc, prev_b);
    SelectObject(hdc, prev_p);
    let _ = DeleteObject(dot_brush);
    let _ = DeleteObject(dot_pen);

    let _ = SetBkMode(hdc, TRANSPARENT as i32);

    let pad_x = (32.0 * scale).round() as i32;
    let title_font = create_privacy_font((34.0 * scale).round() as i32, FW_SEMIBOLD as i32);
    let prev_font = SelectObject(hdc, title_font);
    let _ = SetTextColor(hdc, PRIVACY_TITLE_COLOR);
    let mut title_rect = RECT {
        left: card.left + pad_x,
        top: card.top + (78.0 * scale).round() as i32,
        right: card.right - pad_x,
        bottom: card.top + (134.0 * scale).round() as i32,
    };
    let mut title_w: Vec<u16> = "正在被远控中".encode_utf16().collect();
    let _ = DrawTextW(
        hdc,
        title_w.as_mut_ptr(),
        title_w.len() as i32,
        &mut title_rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
    SelectObject(hdc, prev_font);
    let _ = DeleteObject(title_font);

    let sub_font = create_privacy_font((17.0 * scale).round() as i32, FW_NORMAL as i32);
    SelectObject(hdc, sub_font);
    let _ = SetTextColor(hdc, PRIVACY_SUBTITLE_COLOR);
    let mut sub_rect = RECT {
        left: card.left + pad_x,
        top: card.top + (142.0 * scale).round() as i32,
        right: card.right - pad_x,
        bottom: card.top + (200.0 * scale).round() as i32,
    };
    let mut sub_w: Vec<u16> = "PiuLink 隐私屏已开启，画面已隐藏，远程操作正常进行中"
        .encode_utf16()
        .collect();
    let _ = DrawTextW(
        hdc,
        sub_w.as_mut_ptr(),
        sub_w.len() as i32,
        &mut sub_rect,
        DT_CENTER | DT_WORDBREAK,
    );
    SelectObject(hdc, prev_font);
    let _ = DeleteObject(sub_font);

    let hint_font = create_privacy_font((14.0 * scale).round() as i32, FW_NORMAL as i32);
    SelectObject(hdc, hint_font);
    let _ = SetTextColor(hdc, PRIVACY_HINT_COLOR);
    let mut hint_rect = RECT {
        left: card.left + pad_x,
        top: card.bottom - (56.0 * scale).round() as i32,
        right: card.right - pad_x,
        bottom: card.bottom - (22.0 * scale).round() as i32,
    };
    let mut hint_w: Vec<u16> = "本地紧急解除：Ctrl + Alt + P".encode_utf16().collect();
    let _ = DrawTextW(
        hdc,
        hint_w.as_mut_ptr(),
        hint_w.len() as i32,
        &mut hint_rect,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );
    SelectObject(hdc, prev_font);
    let _ = DeleteObject(hint_font);
}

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
                    let bg_brush = CreateSolidBrush(PRIVACY_BG_COLOR);
                    FillRect(hdc, &rect, bg_brush);
                    let _ = DeleteObject(bg_brush);
                    for area in collect_client_monitor_rects(hwnd, rect) {
                        draw_privacy_card(hdc, area);
                    }
                }
                EndPaint(hwnd, &ps);
            }
            0
        }
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_HOTKEY => {
            if wparam as i32 == BLANKER_UNLOCK_HOTKEY_ID {
                eprintln!("Host screen blanker: dismissed by local hotkey Ctrl+Alt+P");
                let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
            0
        }
        WM_TIMER => {
            let (x, y, w, h) = virtual_screen_bounds();
            let mut cur: RECT = std::mem::zeroed();
            let resized = GetWindowRect(hwnd, &mut cur) == 0
                || cur.left != x
                || cur.top != y
                || (cur.right - cur.left) != w
                || (cur.bottom - cur.top) != h;
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            if resized {
                let _ = InvalidateRect(hwnd, null(), 1);
            }
            0
        }
        WM_CLOSE => {
            let _ = KillTimer(hwnd, BLANKER_TIMER_ID);
            let _ = UnregisterHotKey(Some(WinHwnd(hwnd)), BLANKER_UNLOCK_HOTKEY_ID);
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

fn is_overlay_window_live(hwnd: isize) -> bool {
    let hwnd = hwnd as HWND;
    !hwnd.is_null() && unsafe { IsWindow(hwnd) != 0 && IsWindowVisible(hwnd) != 0 }
}

/// Maps a host screen-off request and its verified Win32 outcome to the
/// control-channel acknowledgement value (`2` = screen off active, `1` = screen
/// on / overlay torn down, `0` = declined / unverified).
pub(crate) fn screen_off_ack(off: bool, applied: bool) -> u32 {
    if !applied {
        0
    } else if off {
        2
    } else {
        1
    }
}

/// Covers all physical displays on the host with a click-through solid black overlay
/// marked `WDA_EXCLUDEFROMCAPTURE` so DXGI/WGC streaming continues uninterrupted while
/// the physical screen remains blank. Automatically torn down on drop.
#[derive(Default)]
pub(crate) struct HostScreenBlanker {
    active: Option<(isize, JoinHandle<()>)>,
}

impl HostScreenBlanker {
    pub(crate) fn is_active(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|(hwnd, handle)| !handle.is_finished() && is_overlay_window_live(*hwnd))
    }

    pub(crate) fn set_enabled(&mut self, enabled: bool) -> bool {
        if enabled {
            if self.is_active() {
                return true;
            }
            // Reap any stale/closed overlay worker before creating a new one so
            // we never optimistically ack an already-destroyed blanker window.
            if let Some((hwnd, handle)) = self.active.take() {
                if !handle.is_finished() {
                    unsafe {
                        let _ = PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
                    }
                }
                let _ = handle.join();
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
                        hbrBackground: null_mut(),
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
                    if SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        x,
                        y,
                        w,
                        h,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    ) == 0
                    {
                        let _ = DestroyWindow(hwnd);
                        let _ = tx.send(Err("SetWindowPos failed"));
                        return;
                    }
                    if IsWindowVisible(hwnd) == 0 {
                        let _ = DestroyWindow(hwnd);
                        let _ = tx.send(Err("blanker window is not visible after ShowWindow/SetWindowPos"));
                        return;
                    }
                    let _ = UpdateWindow(hwnd);
                    static BLANKER_HOTKEY_ERR_LOGGED: std::sync::atomic::AtomicBool =
                        std::sync::atomic::AtomicBool::new(false);
                    match RegisterHotKey(
                        Some(WinHwnd(hwnd)),
                        BLANKER_UNLOCK_HOTKEY_ID,
                        MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
                        b'P' as u32,
                    ) {
                        Ok(()) => {
                            BLANKER_HOTKEY_ERR_LOGGED
                                .store(false, std::sync::atomic::Ordering::Relaxed);
                        }
                        Err(err) => {
                            if !BLANKER_HOTKEY_ERR_LOGGED
                                .swap(true, std::sync::atomic::Ordering::Relaxed)
                            {
                                eprintln!(
                                    "Host screen blanker: RegisterHotKey(Ctrl+Alt+P) failed: {err} (suppressing repeats)"
                                );
                            }
                        }
                    }
                    if SetTimer(hwnd, BLANKER_TIMER_ID, BLANKER_TIMER_MS, None) == 0 {
                        eprintln!("Host screen blanker: SetTimer failed (topmost refresh disabled)");
                    }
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
                    if !handle.is_finished() && is_overlay_window_live(hwnd) {
                        self.active = Some((hwnd, handle));
                        eprintln!("Host screen blanker: enabled (WDA_EXCLUDEFROMCAPTURE)");
                        true
                    } else {
                        if !handle.is_finished() {
                            unsafe {
                                let _ = PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0);
                            }
                        }
                        let _ = handle.join();
                        eprintln!("Host screen blanker: declined (overlay not live after creation)");
                        false
                    }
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
                if !handle.is_finished() {
                    let posted = unsafe { PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0) != 0 };
                    if !posted && unsafe { IsWindow(hwnd as HWND) != 0 } {
                        eprintln!("Host screen blanker: failed to close active overlay");
                        self.active = Some((hwnd, handle));
                        return false;
                    }
                }
                let _ = handle.join();
                if is_overlay_window_live(hwnd) {
                    eprintln!("Host screen blanker: overlay still visible after teardown");
                    return false;
                }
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
    fn screen_off_ack_reflects_verified_state_without_optimism() {
        assert_eq!(screen_off_ack(true, true), 2);
        assert_eq!(screen_off_ack(false, true), 1);
        assert_eq!(screen_off_ack(true, false), 0);
        assert_eq!(screen_off_ack(false, false), 0);
    }

    #[test]
    fn privacy_scale_clamps_for_small_and_4k_displays() {
        assert!((compute_privacy_scale(1920, 1080) - 1.0).abs() < 0.01);
        assert!((compute_privacy_scale(3840, 2160) - 2.0).abs() < 0.01);
        assert_eq!(compute_privacy_scale(640, 480), 0.6);
        assert_eq!(compute_privacy_scale(7680, 4320), 2.2);
    }

    #[test]
    fn monitor_rect_converts_negative_virtual_origin_to_client_coords() {
        let secondary = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let converted = monitor_rect_to_client(secondary, -1920, 0);
        assert_eq!(converted.left, 0);
        assert_eq!(converted.top, 0);
        assert_eq!(converted.right, 1920);
        assert_eq!(converted.bottom, 1080);

        let primary = RECT {
            left: 0,
            top: 0,
            right: 2560,
            bottom: 1440,
        };
        let converted_primary = monitor_rect_to_client(primary, -1920, 0);
        assert_eq!(converted_primary.left, 1920);
        assert_eq!(converted_primary.right, 4480);
    }

    #[test]
    fn blanker_reports_inactive_when_worker_exited_or_hwnd_invalid() {
        let dead_worker = thread::spawn(|| {});
        while !dead_worker.is_finished() {
            thread::yield_now();
        }
        let blanker = HostScreenBlanker {
            active: Some((0, dead_worker)),
        };
        assert!(!blanker.is_active());
    }

    #[test]
    fn display_awake_refcount_keeps_es_continuous_until_last_guard_drops() {
        let state = DisplayAwakeThreadState::new();
        let mut calls = Vec::new();

        assert!(acquire_display_awake_ref(&state, |f| {
            calls.push(f);
            1
        }));
        assert_eq!(state.refs.get(), 1);
        assert!(!state.has_pending_release_failure());
        assert_eq!(calls, vec![DISPLAY_AWAKE_FLAGS]);

        // Nested acquire on the same thread refreshes and increments refcount.
        assert!(acquire_display_awake_ref(&state, |f| {
            calls.push(f);
            1
        }));
        assert_eq!(state.refs.get(), 2);

        // Failed acquire must not increment refcount.
        assert!(!acquire_display_awake_ref(&state, |f| {
            calls.push(f);
            0
        }));
        assert_eq!(state.refs.get(), 2);

        // Dropping inner guard must NOT clear ES_CONTINUOUS while outer is active.
        let calls_before_inner_drop = calls.len();
        assert!(release_display_awake_ref(&state, |f| {
            calls.push(f);
            1
        }));
        assert_eq!(state.refs.get(), 1);
        assert_eq!(calls.len(), calls_before_inner_drop);

        // Dropping final guard clears with ES_CONTINUOUS.
        assert!(release_display_awake_ref(&state, |f| {
            calls.push(f);
            1
        }));
        assert_eq!(state.refs.get(), 0);
        assert!(!state.has_pending_release_failure());
        assert_eq!(calls.last().copied(), Some(ES_CONTINUOUS));
    }

    #[test]
    fn display_awake_final_release_retries_and_preserves_recoverable_failure_state() {
        let state = DisplayAwakeThreadState::new();

        // Transient failure on first attempt succeeds on retry.
        assert!(acquire_display_awake_ref(&state, |_| 1));
        let mut attempts = 0usize;
        assert!(release_display_awake_ref(&state, |flags| {
            assert_eq!(flags, ES_CONTINUOUS);
            attempts += 1;
            if attempts < 2 { 0 } else { 1 }
        }));
        assert_eq!(attempts, 2);
        assert_eq!(state.refs.get(), 0);
        assert!(!state.has_pending_release_failure());

        // Persistent failure exhausts retries, records release_failed, and remains recoverable on same thread.
        assert!(acquire_display_awake_ref(&state, |_| 1));
        let mut fail_attempts = 0usize;
        assert!(!release_display_awake_ref(&state, |flags| {
            assert_eq!(flags, ES_CONTINUOUS);
            fail_attempts += 1;
            0
        }));
        assert_eq!(fail_attempts, DISPLAY_AWAKE_RELEASE_RETRIES);
        assert_eq!(state.refs.get(), 0);
        assert!(state.has_pending_release_failure());

        // Same-thread explicit recovery clears release_failed once SetThreadExecutionState succeeds.
        assert!(retry_pending_display_awake_release(&state, |flags| {
            assert_eq!(flags, ES_CONTINUOUS);
            1
        }));
        assert!(!state.has_pending_release_failure());
    }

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
