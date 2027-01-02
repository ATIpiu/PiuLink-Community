use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::sync::OnceLock;
use std::thread;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_CANCELLED, HWND, LPARAM, LRESULT, POINT,
    RECT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetMonitorInfoW,
    MonitorFromPoint, MonitorFromWindow, RoundRect, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    FF_SWISS, FW_MEDIUM, FW_NORMAL, HBRUSH, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::WaitForSingleObject;
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForSystem, GetDpiForWindow, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteExW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, EnumWindows,
    GetClientRect, GetCursorPos, GetMessageW, GetWindowPlacement, GetWindowRect, IsIconic,
    IsWindow, LoadCursorW, LoadIconW, LoadImageW, MessageBoxW, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, SetWindowPos, ShowWindow,
    TranslateMessage, CS_DROPSHADOW, HICON, IDC_ARROW, IDI_APPLICATION, IMAGE_ICON,
    LR_DEFAULTSIZE, LR_LOADFROMFILE, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MSG, SWP_NOACTIVATE,
    SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, WA_INACTIVE, WINDOWPLACEMENT,
    WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
const WM_MOUSELEAVE: u32 = 0x02A3;

const WM_TRAY_ICON: u32 = WM_APP + 42;
const CMD_OPEN: usize = 1001;
const CMD_OPEN_HOST: usize = 1002;
const CMD_EXIT: usize = 1003;
const CMD_EXIT_STOP_SERVICE: usize = 1004;
const TRAY_ICON_ID: u32 = 1;

static STARTED: OnceLock<()> = OnceLock::new();
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED_MSG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub(crate) fn start() {
    if std::env::var_os("PIULINK_MATTE_SMOKE").is_some() {
        return;
    }
    STARTED.get_or_init(|| {
        let _ = thread::Builder::new()
            .name("piulink-tray".into())
            .spawn(run_tray_loop);
    });
}

pub(crate) fn stop() {
    let raw = TRAY_HWND.swap(0, Ordering::AcqRel);
    if raw != 0 {
        unsafe {
            PostMessageW(raw as HWND, WM_CLOSE, 0, 0);
        }
    }
}

pub(crate) fn exit_requested() -> bool {
    EXIT_REQUESTED.load(Ordering::Acquire)
}

fn find_current_main_window() -> HWND {
    let mut target: HWND = null_mut();
    unsafe {
        EnumWindows(
            Some(find_main_window),
            (&mut target as *mut HWND) as isize,
        );
    }
    target
}

fn compute_recovered_rect(
    live: (i32, i32, i32, i32),
    normal: Option<(i32, i32, i32, i32)>,
    work_area: (i32, i32, i32, i32),
    dpi: i32,
) -> Option<(i32, i32, i32, i32)> {
    let dpi = dpi.max(96);
    let wa_w = (work_area.2 - work_area.0).max(1);
    let wa_h = (work_area.3 - work_area.1).max(1);
    let min_w = (880 * dpi / 96).min(wa_w);
    let min_h = (600 * dpi / 96).min(wa_h);
    let live_w = live.2 - live.0;
    let live_h = live.3 - live.1;
    // Only step in when the window is collapsed well below its minimum size
    // (e.g. stuck at the Windows minimized bar size ~160x28 after cross-DPI restore).
    if live_w >= min_w / 2 && live_h >= min_h / 2 {
        return None;
    }
    if let Some((nl, nt, nr, nb)) = normal {
        let nw = nr - nl;
        let nh = nb - nt;
        if nw >= min_w && nh >= min_h {
            return Some((nl, nt, nw, nh));
        }
    }
    let w = (1120 * dpi / 96).min(wa_w);
    let h = (760 * dpi / 96).min(wa_h);
    let x = work_area.0 + (wa_w - w) / 2;
    let y = work_area.1 + (wa_h - h) / 2;
    Some((x, y, w, h))
}

pub(crate) fn restore_and_focus_window(target: HWND, open_host: bool) {
    if target.is_null() {
        return;
    }
    unsafe {
        if IsIconic(target) != 0 {
            ShowWindow(target, SW_RESTORE);
        } else {
            ShowWindow(target, SW_SHOW);
        }
        let mut live = RECT::default();
        if GetWindowRect(target, &mut live) != 0 {
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            let normal = (GetWindowPlacement(target, &mut wp) != 0).then_some((
                wp.rcNormalPosition.left,
                wp.rcNormalPosition.top,
                wp.rcNormalPosition.right,
                wp.rcNormalPosition.bottom,
            ));
            let dpi = GetDpiForWindow(target);
            let dpi = if dpi >= 96 {
                dpi as i32
            } else {
                GetDpiForSystem().max(96) as i32
            };
            let mut monitor_info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let hmon = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            let work_area = if !hmon.is_null() && GetMonitorInfoW(hmon, &mut monitor_info) != 0 {
                let wa = monitor_info.rcWork;
                (wa.left, wa.top, wa.right, wa.bottom)
            } else {
                (0, 0, 1920, 1080)
            };
            if let Some((x, y, w, h)) = compute_recovered_rect(
                (live.left, live.top, live.right, live.bottom),
                normal,
                work_area,
                dpi,
            ) {
                SetWindowPos(target, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_SHOWWINDOW);
            }
        }
        SetForegroundWindow(target);
        if open_host {
            PostMessageW(target, crate::window::ACTIVATE, 1, 0);
        }
    }
}

pub(crate) fn show_main_window(open_host: bool) {
    let target = find_current_main_window();
    restore_and_focus_window(target, open_host);
}

fn close_main_window() {
    EXIT_REQUESTED.store(true, Ordering::Release);
    let raw = TRAY_HWND.swap(0, Ordering::AcqRel);
    if raw != 0 {
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = raw as HWND;
            nid.uID = TRAY_ICON_ID;
            Shell_NotifyIconW(NIM_DELETE, &nid);
            PostMessageW(raw as HWND, WM_CLOSE, 0, 0);
        }
    }
    let target = find_current_main_window();
    let posted = !target.is_null() && unsafe { PostMessageW(target, WM_CLOSE, 0, 0) != 0 };
    if posted {
        let _ = thread::Builder::new()
            .name("piulink-exit-watchdog".into())
            .spawn(|| {
                thread::sleep(std::time::Duration::from_millis(2500));
                std::process::exit(0);
            });
    } else {
        std::process::exit(0);
    }
}

fn run_tray_loop() {
    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide("PiuLinkRustClientTray");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(tray_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };
        if RegisterClassW(&wc) == 0 && GetLastError() != 1410 {
            return;
        }
        let title = to_wide("PiuLinkTrayHost");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        TRAY_HWND.store(hwnd as isize, Ordering::Release);
        let tb_msg = RegisterWindowMessageW(to_wide("TaskbarCreated").as_ptr());
        TASKBAR_CREATED_MSG.store(tb_msg, Ordering::Release);

        let (icon, owned_icon) = load_tray_icon();
        let nid = build_notify_data(hwnd, icon);
        for _ in 0..5 {
            if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        Shell_NotifyIconW(NIM_DELETE, &nid);
        TRAY_HWND.store(0, Ordering::Release);
        if owned_icon && !icon.is_null() {
            DestroyIcon(icon);
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Acquire);
    if tb_msg != 0 && msg == tb_msg {
        let (icon, owned) = load_tray_icon();
        let nid = build_notify_data(hwnd, icon);
        Shell_NotifyIconW(NIM_ADD, &nid);
        if owned && !icon.is_null() {
            DestroyIcon(icon);
        }
        return 0;
    }
    match msg {
        WM_TRAY_ICON => {
            let event = (lparam as u32) & 0xFFFF;
            if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                show_main_window(false);
            } else if event == WM_RBUTTONUP {
                show_context_menu(hwnd);
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                CMD_OPEN => show_main_window(false),
                CMD_OPEN_HOST => show_main_window(true),
                CMD_EXIT => {
                    DestroyWindow(hwnd);
                    close_main_window();
                }
                CMD_EXIT_STOP_SERVICE => {
                    if !EXIT_STOP_IN_PROGRESS.swap(true, Ordering::AcqRel) {
                        std::thread::spawn(|| {
                            struct ResetGuard;
                            impl Drop for ResetGuard {
                                fn drop(&mut self) {
                                    EXIT_STOP_IN_PROGRESS.store(false, Ordering::Release);
                                }
                            }
                            let _guard = ResetGuard;
                            let outcome = stop_host_and_service();
                            // Always clear the in-progress latch BEFORE showing any modal dialog,
                            // so dismissing or retrying never gets stuck ignoring clicks.
                            EXIT_STOP_IN_PROGRESS.store(false, Ordering::Release);
                            match outcome {
                                StopServiceOutcome::Stopped => {
                                    close_main_window();
                                }
                                StopServiceOutcome::UacCancelled => {
                                    show_stop_service_feedback(
                                        "已取消管理员权限授权，PiuLink 后台被控服务仍在运行。\n\n如需完全退出，请再次右键托盘图标选择「完全退出（停止被控服务）」并点击「是」。",
                                    );
                                }
                                StopServiceOutcome::Failed => {
                                    show_stop_service_feedback(
                                        "未能停止后台被控服务，PiuLink 被控服务仍在后台运行。\n\n请再次右键托盘图标选择「完全退出（停止被控服务）」重试，或以管理员身份运行服务管理器停止 PiuLinkRustStream。",
                                    );
                                }
                            }
                        });
                    } else {
                        std::thread::spawn(|| {
                            show_stop_service_feedback(
                                "正在停止 PiuLink 后台被控服务，请先完成当前权限确认或稍候重试。",
                            );
                        });
                    }
                }
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

struct MenuItemSpec {
    cmd: usize,
    label: &'static str,
    danger: bool,
    separator_before: bool,
}

const MENU_ITEMS: &[MenuItemSpec] = &[
    MenuItemSpec {
        cmd: CMD_OPEN,
        label: "打开 PiuLink",
        danger: false,
        separator_before: false,
    },
    MenuItemSpec {
        cmd: CMD_OPEN_HOST,
        label: "本机被控中心",
        danger: false,
        separator_before: false,
    },
    MenuItemSpec {
        cmd: CMD_EXIT,
        label: "退出界面（保持后台被控）",
        danger: false,
        separator_before: true,
    },
    MenuItemSpec {
        cmd: CMD_EXIT_STOP_SERVICE,
        label: "完全退出（停止被控服务）",
        danger: true,
        separator_before: false,
    },
];

static POPUP_HWND: AtomicIsize = AtomicIsize::new(0);
static POPUP_OWNER_HWND: AtomicIsize = AtomicIsize::new(0);
static POPUP_HOVER_IDX: AtomicI32 = AtomicI32::new(-1);
static POPUP_DPI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(96);
static POPUP_CLASS_ONCE: OnceLock<()> = OnceLock::new();
static EXIT_STOP_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

#[inline]
fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

#[inline]
fn scale_for_dpi(dpi: u32) -> f32 {
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

pub(crate) unsafe fn effective_monitor_dpi(monitor: HMONITOR) -> u32 {
    if !monitor.is_null() {
        let mut dpi_x: u32 = 0;
        let mut dpi_y: u32 = 0;
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0 && dpi_x > 0 {
            return dpi_x;
        }
    }
    let sys = GetDpiForSystem();
    if sys > 0 {
        sys
    } else {
        96
    }
}

unsafe fn popup_scale_for_hwnd(hwnd: HWND) -> f32 {
    let tracked = POPUP_DPI.load(Ordering::Acquire);
    if tracked >= 96 {
        return scale_for_dpi(tracked);
    }
    if !hwnd.is_null() {
        let wnd_dpi = GetDpiForWindow(hwnd);
        if wnd_dpi >= 96 {
            return scale_for_dpi(wnd_dpi);
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        return scale_for_dpi(effective_monitor_dpi(mon));
    }
    scale_for_dpi(effective_monitor_dpi(null_mut()))
}

unsafe fn px(base: i32, scale: f32) -> i32 {
    ((base as f32) * scale).round() as i32
}

unsafe fn item_rect(idx: usize, width: i32, scale: f32) -> RECT {
    let pad_x = px(6, scale);
    let pad_y = px(6, scale);
    let item_h = px(34, scale);
    let sep_h = px(9, scale);
    let mut y = pad_y;
    for (i, item) in MENU_ITEMS.iter().enumerate() {
        if item.separator_before {
            y += sep_h;
        }
        if i == idx {
            return RECT {
                left: pad_x,
                top: y,
                right: width - pad_x,
                bottom: y + item_h,
            };
        }
        y += item_h;
    }
    RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    }
}

unsafe fn popup_size(scale: f32) -> (i32, i32) {
    let width = px(236, scale);
    let pad_y = px(6, scale);
    let item_h = px(34, scale);
    let sep_h = px(9, scale);
    let mut height = pad_y * 2;
    for item in MENU_ITEMS {
        if item.separator_before {
            height += sep_h;
        }
        height += item_h;
    }
    (width, height)
}

unsafe fn hit_test_item(y: i32, width: i32, scale: f32) -> i32 {
    for i in 0..MENU_ITEMS.len() {
        let r = item_rect(i, width, scale);
        if y >= r.top && y < r.bottom && width > 0 {
            return i as i32;
        }
    }
    -1
}

unsafe fn paint_popup(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut rc: RECT = std::mem::zeroed();
    GetClientRect(hwnd, &mut rc);
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w <= 0 || h <= 0 {
        EndPaint(hwnd, &mut ps);
        return;
    }

    let scale = popup_scale_for_hwnd(hwnd);
    let mem_dc = CreateCompatibleDC(hdc);
    let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, mem_bmp as _);

    let bg_brush = CreateSolidBrush(rgb(255, 255, 255));
    FillRect(mem_dc, &rc, bg_brush);
    DeleteObject(bg_brush as _);

    let font_h = -px(13, scale);
    let font_name = to_wide("Microsoft YaHei UI");
    let font = CreateFontW(
        font_h,
        0,
        0,
        0,
        FW_MEDIUM as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (DEFAULT_PITCH | FF_SWISS) as u32,
        font_name.as_ptr(),
    );
    let font_regular = CreateFontW(
        font_h,
        0,
        0,
        0,
        FW_NORMAL as i32,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (DEFAULT_PITCH | FF_SWISS) as u32,
        font_name.as_ptr(),
    );
    let old_font = SelectObject(mem_dc, font as _);
    SetBkMode(mem_dc, TRANSPARENT as i32);

    let hovered = POPUP_HOVER_IDX.load(Ordering::Acquire);
    let radius = px(8, scale);
    let pad_text_x = px(12, scale);

    for (i, item) in MENU_ITEMS.iter().enumerate() {
        let ir = item_rect(i, w, scale);
        if item.separator_before {
            let sep_y = ir.top - px(5, scale);
            let sep_rc = RECT {
                left: px(12, scale),
                top: sep_y,
                right: w - px(12, scale),
                bottom: sep_y + 1,
            };
            let sep_brush = CreateSolidBrush(rgb(229, 231, 235));
            FillRect(mem_dc, &sep_rc, sep_brush);
            DeleteObject(sep_brush as _);
        }

        let is_hover = hovered == i as i32;
        if is_hover {
            let fill_color = if item.danger {
                rgb(254, 242, 242)
            } else {
                rgb(241, 245, 249)
            };
            let pen = CreatePen(PS_SOLID as i32, 1, fill_color);
            let brush = CreateSolidBrush(fill_color);
            let old_pen = SelectObject(mem_dc, pen as _);
            let old_brush = SelectObject(mem_dc, brush as _);
            RoundRect(mem_dc, ir.left, ir.top, ir.right, ir.bottom, radius, radius);
            SelectObject(mem_dc, old_brush);
            SelectObject(mem_dc, old_pen);
            DeleteObject(brush as _);
            DeleteObject(pen as _);
        }

        SelectObject(mem_dc, if item.danger { font as _ } else { font_regular as _ });
        let text_color = if item.danger {
            rgb(220, 38, 38)
        } else if is_hover {
            rgb(15, 23, 42)
        } else {
            rgb(30, 41, 59)
        };
        SetTextColor(mem_dc, text_color);

        let mut text_rc = RECT {
            left: ir.left + pad_text_x,
            top: ir.top,
            right: ir.right - pad_text_x,
            bottom: ir.bottom,
        };
        let mut wide: Vec<u16> = OsStr::new(item.label).encode_wide().collect();
        DrawTextW(
            mem_dc,
            wide.as_mut_ptr(),
            wide.len() as i32,
            &mut text_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
    }

    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
    SelectObject(mem_dc, old_font);
    DeleteObject(font as _);
    DeleteObject(font_regular as _);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(mem_bmp as _);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &mut ps);
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint_popup(hwnd);
            0
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam & 0xFFFF) as u32).max(96);
            POPUP_DPI.store(new_dpi, Ordering::Release);
            let suggested = lparam as *const RECT;
            if !suggested.is_null() {
                let r = &*suggested;
                let (w, h) = popup_size(scale_for_dpi(new_dpi));
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_MOUSEMOVE => {
            let mut tme = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut tme);
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let idx = hit_test_item(y, rc.right - rc.left, popup_scale_for_hwnd(hwnd));
            if POPUP_HOVER_IDX.swap(idx, Ordering::AcqRel) != idx {
                windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_MOUSELEAVE => {
            if POPUP_HOVER_IDX.swap(-1, Ordering::AcqRel) != -1 {
                windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, null(), 0);
            }
            0
        }
        WM_LBUTTONUP => {
            let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let mut rc: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut rc);
            let idx = hit_test_item(y, rc.right - rc.left, popup_scale_for_hwnd(hwnd));
            let owner = POPUP_OWNER_HWND.load(Ordering::Acquire) as HWND;
            DestroyWindow(hwnd);
            if idx >= 0 && (idx as usize) < MENU_ITEMS.len() && !owner.is_null() {
                PostMessageW(owner, WM_COMMAND, MENU_ITEMS[idx as usize].cmd, 0);
            }
            0
        }
        WM_KEYDOWN => {
            if wparam as u16 == VK_ESCAPE {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_ACTIVATE => {
            if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            POPUP_HWND.store(0, Ordering::Release);
            POPUP_HOVER_IDX.store(-1, Ordering::Release);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn show_context_menu(hwnd: HWND) {
    let prev = POPUP_HWND.load(Ordering::Acquire) as HWND;
    if !prev.is_null() && IsWindow(prev) != 0 {
        DestroyWindow(prev);
    }

    let hinstance = GetModuleHandleW(null());
    let class_name = to_wide("PiuLinkTrayPopupWindow");
    POPUP_CLASS_ONCE.get_or_init(|| {
        let wc = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(popup_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut() as HBRUSH,
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);
    });

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);

    let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let target_dpi = effective_monitor_dpi(monitor);
    POPUP_DPI.store(target_dpi, Ordering::Release);
    let scale = scale_for_dpi(target_dpi);
    let (w, h) = popup_size(scale);
    let mut mi: MONITORINFO = std::mem::zeroed();
    mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    let (mut x, mut y) = (pt.x, pt.y - h);
    if GetMonitorInfoW(monitor, &mut mi) != 0 {
        let work = mi.rcWork;
        let margin = px(8, scale);
        if x + w > work.right - margin {
            x = work.right - w - margin;
        }
        if x < work.left + margin {
            x = work.left + margin;
        }
        if y < work.top + margin {
            y = pt.y + margin;
        }
        if y + h > work.bottom - margin {
            y = work.bottom - h - margin;
        }
    }

    POPUP_OWNER_HWND.store(hwnd as isize, Ordering::Release);
    POPUP_HOVER_IDX.store(-1, Ordering::Release);

    let popup = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        class_name.as_ptr(),
        null(),
        WS_POPUP,
        x,
        y,
        w,
        h,
        hwnd,
        null_mut(),
        hinstance,
        null(),
    );
    if popup.is_null() {
        return;
    }

    let round: i32 = 2; // DWMWCP_ROUND
    let _ = DwmSetWindowAttribute(
        popup,
        DWMWA_WINDOW_CORNER_PREFERENCE as u32,
        &round as *const i32 as _,
        std::mem::size_of::<i32>() as u32,
    );
    let border_color: u32 = rgb(226, 232, 240);
    let _ = DwmSetWindowAttribute(
        popup,
        DWMWA_BORDER_COLOR as u32,
        &border_color as *const u32 as _,
        std::mem::size_of::<u32>() as u32,
    );

    POPUP_HWND.store(popup as isize, Ordering::Release);
    SetForegroundWindow(popup);
    ShowWindow(popup, SW_SHOWNOACTIVATE);
    SetForegroundWindow(popup);
}

#[derive(PartialEq, Eq)]
enum ServiceQueryState {
    NotInstalled,
    Stopped,
    RunningOrOther,
    Unknown,
}

fn query_rust_stream_service() -> ServiceQueryState {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    match Command::new("sc.exe")
        .args(["query", "PiuLinkRustStream"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(o) => {
            if o.status.code() == Some(1060) {
                return ServiceQueryState::NotInstalled;
            }
            let txt = String::from_utf8_lossy(&o.stdout);
            if txt.contains("STOPPED") {
                ServiceQueryState::Stopped
            } else if txt.contains("1060") {
                ServiceQueryState::NotInstalled
            } else if o.status.success() {
                ServiceQueryState::RunningOrOther
            } else {
                ServiceQueryState::Unknown
            }
        }
        Err(_) => ServiceQueryState::Unknown,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopServiceOutcome {
    Stopped,
    UacCancelled,
    Failed,
}

static FEEDBACK_DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

fn show_stop_service_feedback(text: &str) {
    if FEEDBACK_DIALOG_OPEN.swap(true, Ordering::AcqRel) {
        return;
    }
    struct DialogGuard;
    impl Drop for DialogGuard {
        fn drop(&mut self) {
            FEEDBACK_DIALOG_OPEN.store(false, Ordering::Release);
        }
    }
    let _guard = DialogGuard;
    let title = to_wide("PiuLink");
    let msg = to_wide(text);
    unsafe {
        MessageBoxW(
            null_mut(),
            msg.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONWARNING | MB_SETFOREGROUND | 0x0004_0000, // MB_TOPMOST
        );
    }
}

fn classify_elevation_error(win32_error: u32) -> StopServiceOutcome {
    if win32_error == ERROR_CANCELLED || win32_error == ERROR_ACCESS_DENIED {
        StopServiceOutcome::UacCancelled
    } else {
        StopServiceOutcome::Failed
    }
}

fn wait_for_service_stopped(max_polls: usize) -> bool {
    for _ in 0..max_polls {
        match query_rust_stream_service() {
            ServiceQueryState::NotInstalled | ServiceQueryState::Stopped => return true,
            ServiceQueryState::RunningOrOther | ServiceQueryState::Unknown => {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    }
    matches!(
        query_rust_stream_service(),
        ServiceQueryState::NotInstalled | ServiceQueryState::Stopped
    )
}

fn stop_host_and_service() -> StopServiceOutcome {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let mut stopped = matches!(
        query_rust_stream_service(),
        ServiceQueryState::NotInstalled | ServiceQueryState::Stopped
    );

    // 1. Try direct non-elevated `sc.exe stop PiuLinkRustStream` first (MSI grants IU SERVICE_STOP).
    if !stopped {
        if let Ok(output) = Command::new("sc.exe")
            .args(["stop", "PiuLinkRustStream"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            let code = output.status.code().unwrap_or(-1);
            if output.status.success() || code == 1060 || code == 1062 {
                stopped = wait_for_service_stopped(40);
            }
        }
    }

    // 2. If non-elevated stop was denied or did not complete, request a single UAC elevation.
    //    Do NOT kill PiuLink.Host.exe before UAC succeeds so cancelling UAC leaves Host intact.
    if !stopped {
        let verb = to_wide("runas");
        let file = to_wide("powershell.exe");
        let args = to_wide(
            "-NoProfile -NonInteractive -WindowStyle Hidden -Command \"Stop-Service -Name 'PiuLinkRustStream' -Force -ErrorAction SilentlyContinue; Stop-Process -Name 'PiuLink.Host','piulink-direct','piulink-stream-host','piulink-stream-service' -Force -ErrorAction SilentlyContinue\"",
        );
        unsafe {
            let mut sei: SHELLEXECUTEINFOW = std::mem::zeroed();
            sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            sei.fMask = SEE_MASK_NOCLOSEPROCESS;
            sei.lpVerb = verb.as_ptr();
            sei.lpFile = file.as_ptr();
            sei.lpParameters = args.as_ptr();
            sei.nShow = 0; // SW_HIDE
            if ShellExecuteExW(&mut sei) == 0 {
                return classify_elevation_error(GetLastError());
            }
            if !sei.hProcess.is_null() {
                WaitForSingleObject(sei.hProcess, 25_000);
                CloseHandle(sei.hProcess);
            }
        }
        stopped = wait_for_service_stopped(20);
    }

    if !stopped {
        return StopServiceOutcome::Failed;
    }

    // 3. Service is confirmed stopped (or not installed); clean up remaining user-session Host processes.
    let _ = Command::new("taskkill")
        .args(["/F", "/IM", "PiuLink.Host.exe", "/IM", "piulink-direct.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    StopServiceOutcome::Stopped
}

unsafe fn build_notify_data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY_ICON;
    nid.hIcon = icon;
    let tip = to_wide("PiuLink");
    let copy_len = tip.len().min(nid.szTip.len());
    nid.szTip[..copy_len].copy_from_slice(&tip[..copy_len]);
    nid
}

unsafe fn load_tray_icon() -> (HICON, bool) {
    if let Ok(exe) = std::env::current_exe() {
        let ico = exe.with_file_name("PiuLink.ico");
        if ico.is_file() {
            let wide: Vec<u16> = ico.as_os_str().encode_wide().chain(Some(0)).collect();
            let loaded = LoadImageW(
                null_mut(),
                wide.as_ptr(),
                IMAGE_ICON,
                0,
                0,
                LR_LOADFROMFILE | LR_DEFAULTSIZE,
            );
            if !loaded.is_null() {
                return (loaded as HICON, true);
            }
        }
    }
    (LoadIconW(null_mut(), IDI_APPLICATION), false)
}

unsafe extern "system" fn find_main_window(hwnd: HWND, lparam: LPARAM) -> i32 {
    let mut pid = 0u32;
    windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(hwnd, &mut pid);
    if pid != std::process::id() {
        return 1;
    }
    let has_marker = !windows_sys::Win32::UI::WindowsAndMessaging::GetPropW(
        hwnd,
        windows_sys::w!("PiuLink.NativeController.Window"),
    )
    .is_null();
    let mut buf = [0u16; 64];
    let len = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW(
        hwnd,
        buf.as_mut_ptr(),
        buf.len() as i32,
    );
    if has_marker || (len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == "PiuLink") {
        let out = lparam as *mut HWND;
        if !out.is_null() {
            *out = hwnd;
        }
        return 0;
    }
    1
}

fn to_wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elevation_error_classification_detects_uac_cancel_and_failures() {
        assert_eq!(
            classify_elevation_error(ERROR_CANCELLED),
            StopServiceOutcome::UacCancelled
        );
        assert_eq!(
            classify_elevation_error(ERROR_ACCESS_DENIED),
            StopServiceOutcome::UacCancelled
        );
        assert_eq!(classify_elevation_error(2), StopServiceOutcome::Failed);
        assert_eq!(classify_elevation_error(0), StopServiceOutcome::Failed);
    }

    #[test]
    fn compute_recovered_rect_skips_healthy_window() {
        assert_eq!(
            compute_recovered_rect((-2534, 26, -1399, 823), Some((-2534, 26, -1399, 823)), (-2560, 0, 0, 1392), 96),
            None
        );
    }

    #[test]
    fn compute_recovered_rect_restores_collapsed_window_from_normal_position() {
        // Exact real-world failure: stuck at 107x19 while rcNormalPosition is 1135x797.
        assert_eq!(
            compute_recovered_rect((-2560, 696, -2453, 715), Some((-2534, 26, -1399, 823)), (-2560, 0, 0, 1392), 96),
            Some((-2534, 26, 1135, 797))
        );
    }

    #[test]
    fn compute_recovered_rect_falls_back_when_normal_position_is_also_tiny() {
        assert_eq!(
            compute_recovered_rect((0, 0, 107, 19), Some((0, 0, 160, 28)), (0, 0, 2560, 1392), 144),
            Some((440, 126, 1680, 1140))
        );
    }

    #[test]
    fn per_monitor_dpi_scale_and_popup_geometry_follow_target_monitor_dpi() {
        assert!((scale_for_dpi(96) - 1.0).abs() < f32::EPSILON);
        assert!((scale_for_dpi(144) - 1.5).abs() < f32::EPSILON);
        assert!((scale_for_dpi(0) - 1.0).abs() < f32::EPSILON);
        unsafe {
            let (w96, h96) = popup_size(scale_for_dpi(96));
            let (w144, h144) = popup_size(scale_for_dpi(144));
            assert_eq!(w96, 236);
            assert_eq!(w144, 354);
            assert!(h144 > h96);
        }
    }
}
