use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::OnceLock;
use std::thread;

use windows_sys::Win32::Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, DispatchMessageW, EnumWindows, GetCursorPos, GetMessageW, IsIconic, LoadIconW,
    LoadImageW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, ShowWindow, TrackPopupMenu, TranslateMessage, HICON, IDI_APPLICATION,
    IMAGE_ICON, LR_DEFAULTSIZE, LR_LOADFROMFILE, MF_SEPARATOR, MF_STRING, MSG, SW_RESTORE, SW_SHOW,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK,
    WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};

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

pub(crate) fn show_main_window(open_host: bool) {
    let mut target: HWND = null_mut();
    unsafe {
        EnumWindows(
            Some(find_main_window),
            (&mut target as *mut HWND) as isize,
        );
    }
    if target.is_null() {
        return;
    }
    unsafe {
        ShowWindow(target, SW_SHOW);
        if IsIconic(target) != 0 {
            ShowWindow(target, SW_RESTORE);
        }
        SetForegroundWindow(target);
        if open_host {
            PostMessageW(target, crate::window::ACTIVATE, 1, 0);
        }
    }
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
        }
    }
    std::process::exit(0);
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
        enable_dark_tray_menus();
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
                    DestroyWindow(hwnd);
                    std::thread::spawn(|| {
                        if let Ok(exe) = std::env::current_exe() {
                            let stop = AtomicBool::new(false);
                            let _ = crate::settings::run_local_host_action(&exe, "stop", None, &stop);
                        }
                        close_main_window();
                    });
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

unsafe fn show_context_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let open_txt = to_wide("打开 PiuLink");
    let host_txt = to_wide("本机被控中心");
    let exit_txt = to_wide("退出界面（保持后台被控）");
    let exit_stop_txt = to_wide("完全退出（停止被控服务）");
    AppendMenuW(menu, MF_STRING, CMD_OPEN, open_txt.as_ptr());
    AppendMenuW(menu, MF_STRING, CMD_OPEN_HOST, host_txt.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, CMD_EXIT, exit_txt.as_ptr());
    AppendMenuW(menu, MF_STRING, CMD_EXIT_STOP_SERVICE, exit_stop_txt.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    );
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);
}

unsafe fn enable_dark_tray_menus() {
    let lib = LoadLibraryW(to_wide("uxtheme.dll").as_ptr());
    if lib.is_null() {
        return;
    }
    if let Some(proc) = GetProcAddress(lib, 135usize as *const u8) {
        let set_preferred_app_mode: unsafe extern "system" fn(i32) -> i32 =
            std::mem::transmute(proc);
        set_preferred_app_mode(1);
    }
    if let Some(proc) = GetProcAddress(lib, 136usize as *const u8) {
        let flush_menu_themes: unsafe extern "system" fn() = std::mem::transmute(proc);
        flush_menu_themes();
    }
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
    let mut buf = [0u16; 64];
    let len = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW(
        hwnd,
        buf.as_mut_ptr(),
        buf.len() as i32,
    );
    if len > 0 && String::from_utf16_lossy(&buf[..len as usize]) == "PiuLink" {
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
