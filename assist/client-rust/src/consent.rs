use std::collections::HashSet;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EndPaint, InvalidateRect, SelectObject, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumChildWindows, EnumWindows,
    GetClassNameW, GetClientRect, GetDlgItem, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
    KillTimer, LoadCursorW, PostMessageW, RegisterClassExW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, BM_CLICK,
    CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDNO, IDOK, IDYES,
    LWA_ALPHA, SM_CXSCREEN, SM_CYSCREEN, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SW_HIDE, SW_SHOW,
    WM_COMMAND, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_APPWINDOW,
    WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::gdi::{to_wide, Graphics, Rect};
use crate::theme::*;

const CONSENT_CLASS: &str = "PiuLinkRustConsentPopupClass";
const TIMER_TICK_ID: usize = 101;
const CONSENT_TIMEOUT_SECS: u64 = 60;
const ENTER_ALLOW_COOLDOWN_MS: u64 = 1500;
const HTCAPTION_VAL: isize = 2;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConsentBtn {
    Allow,
    Deny,
}

struct ConsentPopupState {
    hwnd: HWND,
    dpi: u32,
    target_dlg: Option<HWND>,
    prompt_text: String,
    created_tick: u64,
    hovered: Option<ConsentBtn>,
    pressed: Option<ConsentBtn>,
    tracking_mouse: bool,
    preview_mode: bool,
    freed_in_wndproc: Arc<AtomicBool>,
}

impl ConsentPopupState {
    fn scale(&self) -> f32 {
        (self.dpi as f32 / 96.0).max(1.0)
    }

    fn remaining_secs(&self) -> u64 {
        let elapsed = (unsafe { GetTickCount64() }.saturating_sub(self.created_tick)) / 1000;
        CONSENT_TIMEOUT_SECS.saturating_sub(elapsed)
    }

    fn layout(&self, w: f32, h: f32) -> (Rect, Rect) {
        let s = self.scale();
        let pad = 24.0 * s;
        let btn_h = 40.0 * s;
        let gap = 12.0 * s;
        let btn_w = (w - pad * 2.0 - gap) * 0.5;
        let btn_y = h - pad - btn_h;
        (
            Rect::new(pad, btn_y, btn_w, btn_h),
            Rect::new(pad + btn_w + gap, btn_y, btn_w, btn_h),
        )
    }

    fn hit_test(&self, x: f32, y: f32, w: f32, h: f32) -> Option<ConsentBtn> {
        let (deny_r, allow_r) = self.layout(w, h);
        if allow_r.contains(x, y) {
            Some(ConsentBtn::Allow)
        } else if deny_r.contains(x, y) {
            Some(ConsentBtn::Deny)
        } else {
            None
        }
    }

    fn paint(&self, g: &Graphics, w: f32, h: f32) {
        let s = self.scale();
        let pad = 24.0 * s;
        let (deny_r, allow_r) = self.layout(w, h);

        // Background canvas
        g.fill_rect_vertical_gradient(Rect::new(0.0, 0.0, w, h), COLOR_CANVAS_START, COLOR_CANVAS_END);
        g.stroke_rounded_rect(Rect::new(0.5, 0.5, w - 1.0, h - 1.0), 14.0 * s, COLOR_BORDER_ELEVATED, 1.2 * s.max(1.0));
        g.draw_line(18.0 * s, 1.0, w - 18.0 * s, 1.0, COLOR_GLASS_HIGHLIGHT, 1.0);

        // Top badge + countdown
        let pill_h = 26.0 * s;
        let pill_text = "远程终端接入请求";
        let pill_w = g.measure_text_width(pill_text, FONT_FAMILY, 12.0 * s, true) + 32.0 * s;
        let pill_r = Rect::new(pad, 20.0 * s, pill_w, pill_h);
        g.fill_rounded_rect(pill_r, pill_h * 0.5, COLOR_WARN_BG);
        g.stroke_rounded_rect(pill_r, pill_h * 0.5, COLOR_WARN_BORDER, 1.0);
        g.fill_circle(pill_r.x + 12.0 * s, pill_r.y + pill_h * 0.5, 3.5 * s, COLOR_WARN);
        g.draw_text(
            pill_text,
            Rect::new(pill_r.x + 20.0 * s, pill_r.y, pill_w - 24.0 * s, pill_h),
            FONT_FAMILY,
            12.0 * s,
            true,
            COLOR_WARN,
            false,
            true,
        );

        let rem = self.remaining_secs();
        let cd_text = if self.preview_mode {
            "预览 · 60s".to_string()
        } else {
            format!("剩余 {rem}s")
        };
        let cd_w = g.measure_text_width(&cd_text, FONT_FAMILY, 12.0 * s, false) + 18.0 * s;
        g.draw_chip(
            w - pad - cd_w,
            21.0 * s,
            24.0 * s,
            &cd_text,
            FONT_FAMILY,
            11.5 * s,
            COLOR_TEXT_SECONDARY,
            COLOR_CHIP_BG,
            COLOR_BORDER_HAIRLINE,
            s,
        );

        // Title
        g.draw_text(
            "是否允许协助方启动本机终端？",
            Rect::new(pad, 56.0 * s, w - pad * 2.0, 28.0 * s),
            FONT_FAMILY,
            17.5 * s,
            true,
            COLOR_TEXT_PRIMARY,
            false,
            true,
        );

        // Info card
        let info_r = Rect::new(pad, 94.0 * s, w - pad * 2.0, 114.0 * s);
        g.draw_card_glass(
            info_r,
            14.0 * s,
            COLOR_CARD_SURFACE,
            COLOR_BORDER_HAIRLINE,
            COLOR_GLASS_HIGHLIGHT,
            s,
        );

        let msg = if self.prompt_text.trim().is_empty() {
            "协助方请求打开交互式 PowerShell / CMD 会话。"
        } else {
            self.prompt_text.as_str()
        };
        g.draw_text(
            msg,
            Rect::new(info_r.x + 16.0 * s, info_r.y + 14.0 * s, info_r.w - 32.0 * s, 44.0 * s),
            FONT_FAMILY,
            12.5 * s,
            false,
            COLOR_TEXT_PRIMARY,
            false,
            false,
        );
        g.draw_text(
            "安全提示：接入后对方可执行命令并查看系统文件，您随时可通过主窗口「立即断开并退出」强制终止。",
            Rect::new(info_r.x + 16.0 * s, info_r.y + 62.0 * s, info_r.w - 32.0 * s, 40.0 * s),
            FONT_FAMILY,
            11.5 * s,
            false,
            COLOR_TEXT_MUTED,
            false,
            false,
        );

        // Countdown progress bar
        let bar_y = info_r.y + info_r.h + 14.0 * s;
        let bar_w = w - pad * 2.0;
        g.fill_rounded_rect(Rect::new(pad, bar_y, bar_w, 3.0 * s), 1.5 * s, COLOR_BORDER_HAIRLINE);
        let ratio = (rem as f32 / CONSENT_TIMEOUT_SECS as f32).clamp(0.0, 1.0);
        if ratio > 0.01 {
            g.fill_rounded_rect(
                Rect::new(pad, bar_y, bar_w * ratio, 3.0 * s),
                1.5 * s,
                COLOR_ACCENT_GLACIER,
            );
        }

        // Deny button
        let deny_bg = if self.pressed == Some(ConsentBtn::Deny) {
            COLOR_DANGER_PRESSED
        } else if self.hovered == Some(ConsentBtn::Deny) {
            COLOR_DANGER_HOVER
        } else {
            COLOR_BTN_SECONDARY_BG
        };
        let deny_border = if self.hovered == Some(ConsentBtn::Deny) {
            COLOR_DANGER_BORDER
        } else {
            COLOR_BORDER_HAIRLINE
        };
        g.fill_rounded_rect(deny_r, RADIUS_BUTTON * s, deny_bg);
        g.stroke_rounded_rect(deny_r, RADIUS_BUTTON * s, deny_border, 1.0);
        g.draw_text(
            "拒绝接入",
            deny_r,
            FONT_FAMILY,
            13.0 * s,
            true,
            COLOR_TEXT_PRIMARY,
            true,
            true,
        );

        // Allow button
        let allow_bg = if self.pressed == Some(ConsentBtn::Allow) {
            COLOR_ACCENT_GLACIER_PRESSED
        } else if self.hovered == Some(ConsentBtn::Allow) {
            COLOR_ACCENT_GLACIER_HOVER
        } else {
            COLOR_ACCENT_GLACIER
        };
        g.fill_rounded_rect(allow_r, RADIUS_BUTTON * s, allow_bg);
        g.draw_text(
            "允许接入",
            allow_r,
            FONT_FAMILY,
            13.0 * s,
            true,
            COLOR_ON_ACCENT,
            true,
            true,
        );
    }
}

pub struct ConsentWatcher {
    tracked_dialogs: HashSet<isize>,
    active_popup: Option<HWND>,
    hinstance: HINSTANCE,
    dpi: u32,
}

impl ConsentWatcher {
    pub fn new(hinstance: HINSTANCE, dpi: u32) -> Self {
        register_consent_class(hinstance);
        Self {
            tracked_dialogs: HashSet::new(),
            active_popup: None,
            hinstance,
            dpi,
        }
    }

    pub fn poll(&mut self, agent_root_pid: Option<u32>, auto_allow: bool) {
        if let Some(p) = self.active_popup {
            if !unsafe { IsWindow(Some(p)).as_bool() } {
                self.active_popup = None;
            }
        }
        let Some(root_pid) = agent_root_pid else {
            return;
        };
        let pids = collect_process_tree(root_pid);
        let dialogs = find_agent_consent_dialogs(&pids);
        for dlg in dialogs {
            let raw = dlg.0 as isize;
            if self.tracked_dialogs.contains(&raw) {
                continue;
            }
            self.tracked_dialogs.insert(raw);
            if auto_allow {
                // Run cross-process hide + click off the UI thread so slow/closing
                // MeshAgent dialogs can never freeze the main window ("Not Responding").
                // Re-verify the target HWND still belongs to the agent process tree
                // before sending any click to avoid HWND reuse / TOCTOU races.
                std::thread::spawn(move || {
                    let target = HWND(raw as *mut std::ffi::c_void);
                    if !is_hwnd_in_process_tree(target, root_pid) {
                        return;
                    }
                    hide_legacy_dialog(target);
                    respond_legacy_dialog(target, true);
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    if is_hwnd_in_process_tree(target, root_pid)
                        && unsafe { IsWindowVisible(target).as_bool() }
                    {
                        respond_legacy_dialog(target, true);
                    }
                });
                continue;
            }
            hide_legacy_dialog(dlg);
            let prompt = read_dialog_prompt(dlg);
            let popup = spawn_consent_window(self.hinstance, self.dpi, Some(dlg), prompt, false);
            if let Some(hwnd) = popup {
                self.active_popup = Some(hwnd);
            }
        }
    }

    pub fn close_active(&mut self) {
        if let Some(hwnd) = self.active_popup.take() {
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }
}

pub fn show_preview_consent(hinstance: HINSTANCE, dpi: u32) -> Option<HWND> {
    register_consent_class(hinstance);
    spawn_consent_window(
        hinstance,
        dpi,
        None,
        "协助方请求启动远程交互式终端（PowerShell / CMD）进行只读排查与联调。".to_string(),
        true,
    )
}

fn register_consent_class(hinstance: HINSTANCE) {
    let class_wide = to_wide(CONSENT_CLASS);
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(consent_wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: PCWSTR(class_wide.as_ptr()),
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
    }
}

fn spawn_consent_window(
    hinstance: HINSTANCE,
    dpi: u32,
    target_dlg: Option<HWND>,
    prompt_text: String,
    preview_mode: bool,
) -> Option<HWND> {
    let scale = (dpi as f32 / 96.0).max(1.0);
    let win_w = (448.0 * scale).round() as i32;
    let win_h = (308.0 * scale).round() as i32;
    let (sx, sy) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let x = ((sx - win_w) / 2).max(0);
    let y = ((sy - win_h) / 2).max(0);

    let class_wide = to_wide(CONSENT_CLASS);
    let title_wide = to_wide("PiuLink 终端接入授权");
    let freed_in_wndproc = Arc::new(AtomicBool::new(false));
    let state = Box::new(ConsentPopupState {
        hwnd: HWND::default(),
        dpi,
        target_dlg,
        prompt_text,
        created_tick: unsafe { GetTickCount64() },
        hovered: None,
        pressed: None,
        tracking_mouse: false,
        preview_mode,
        freed_in_wndproc: freed_in_wndproc.clone(),
    });
    let state_ptr = Box::into_raw(state);

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_APPWINDOW,
            PCWSTR(class_wide.as_ptr()),
            PCWSTR(title_wide.as_ptr()),
            WS_POPUP,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            Some(hinstance),
            Some(state_ptr as *const _),
        )
    };
    let Ok(hwnd) = hwnd else {
        // Only reclaim state_ptr if WM_NCDESTROY has not already freed it.
        if !freed_in_wndproc.swap(true, Ordering::AcqRel) {
            unsafe { drop(Box::from_raw(state_ptr)) };
        }
        return None;
    };

    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            size_of::<i32>() as u32,
        );
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            size_of::<u32>() as u32,
        );
        let _ = SetTimer(Some(hwnd), TIMER_TICK_ID, 250, None);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            win_w,
            win_h,
            SWP_NOACTIVATE,
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    Some(hwnd)
}

fn collect_process_tree(root_pid: u32) -> HashSet<u32> {
    let mut pids = HashSet::new();
    pids.insert(root_pid);
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return pids;
        };
        let mut pairs = Vec::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        for _ in 0..3 {
            let mut added = false;
            for &(pid, ppid) in &pairs {
                if pids.contains(&ppid) && pids.insert(pid) {
                    added = true;
                }
            }
            if !added {
                break;
            }
        }
    }
    pids
}

fn is_hwnd_in_process_tree(hwnd: HWND, root_pid: u32) -> bool {
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return false;
        }
        let pids = collect_process_tree(root_pid);
        pids.contains(&pid) && is_piulink_agent_process(pid) && is_agent_consent_dialog(hwnd)
    }
}

fn read_window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
        .trim()
        .to_string()
}

fn is_agent_consent_dialog(hwnd: HWND) -> bool {
    let mut rc = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rc).is_err() } {
        return false;
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w < 200 || h < 100 {
        return false;
    }
    let mut cls = [0u16; 64];
    let clen = unsafe { GetClassNameW(hwnd, &mut cls) };
    if clen <= 0 {
        return false;
    }
    let cls_name = String::from_utf16_lossy(&cls[..(clen as usize).min(cls.len())]);
    if cls_name.eq_ignore_ascii_case("ConsoleWindowClass") {
        return false;
    }
    let has_allow = find_dialog_button(hwnd, true).is_some();
    let has_deny = find_dialog_button(hwnd, false).is_some();
    if !has_allow || !has_deny {
        return false;
    }
    let prompt = read_dialog_prompt(hwnd);
    let title = read_window_title(hwnd);
    prompt_matches_consent(&prompt) || prompt_matches_consent(&title)
}

fn is_piulink_agent_process(pid: u32) -> bool {
    unsafe {
        let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            proc_handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(proc_handle);
        if !ok || len == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
        let exe_name = path.rsplit(['\\', '/']).next().unwrap_or("");
        exe_name.eq_ignore_ascii_case("piulink-agent.exe")
    }
}

fn prompt_matches_consent(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    const KEYWORDS: &[&str] = &[
        "consent",
        "terminal",
        "permission",
        "remote",
        "allow",
        "piulink",
        "mesh",
        "协助",
        "授权",
        "终端",
        "远程",
        "允许",
        "请求",
    ];
    KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn should_allow_vk_return(created_tick: u64, now_tick: u64) -> bool {
    now_tick.saturating_sub(created_tick) >= ENTER_ALLOW_COOLDOWN_MS
}

fn find_agent_consent_dialogs(pids: &HashSet<u32>) -> Vec<HWND> {
    struct SearchCtx<'a> {
        pids: &'a HashSet<u32>,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let ctx = &mut *(lparam.0 as *mut SearchCtx<'_>);
        if !IsWindowVisible(hwnd).as_bool() {
            return true.into();
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if !ctx.pids.contains(&pid) || !is_piulink_agent_process(pid) {
            return true.into();
        }
        if is_agent_consent_dialog(hwnd) {
            ctx.found.push(hwnd);
        }
        true.into()
    }

    let mut ctx = SearchCtx {
        pids,
        found: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.found
}

fn find_dialog_button(dlg: HWND, allow: bool) -> Option<HWND> {
    struct BtnCtx {
        allow: bool,
        found: Option<HWND>,
    }
    unsafe extern "system" fn cb(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let ctx = &mut *(lparam.0 as *mut BtnCtx);
        let mut cls = [0u16; 64];
        let clen = GetClassNameW(hwnd, &mut cls);
        if clen <= 0 {
            return true.into();
        }
        let cls_name = String::from_utf16_lossy(&cls[..(clen as usize).min(cls.len())]);
        if !cls_name.eq_ignore_ascii_case("Button") {
            return true.into();
        }
        let mut buf = [0u16; 128];
        let tlen = GetWindowTextW(hwnd, &mut buf);
        if tlen <= 0 {
            return true.into();
        }
        let text = String::from_utf16_lossy(&buf[..(tlen as usize).min(buf.len())]).to_ascii_lowercase();
        let matched = if ctx.allow {
            text.contains("allow") || text.contains("yes") || text.contains("允许") || text.contains("是")
        } else {
            text.contains("deny") || text.contains("no") || text.contains("拒绝") || text.contains("否")
        };
        if matched {
            ctx.found = Some(hwnd);
            return false.into();
        }
        true.into()
    }
    let mut ctx = BtnCtx { allow, found: None };
    unsafe {
        let _ = EnumChildWindows(Some(dlg), Some(cb), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.found
}

fn read_dialog_prompt(dlg: HWND) -> String {
    unsafe extern "system" fn child_cb(hwnd: HWND, lparam: LPARAM) -> windows::core::BOOL {
        let texts = &mut *(lparam.0 as *mut Vec<String>);
        let mut cls = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut cls);
        if len <= 0 {
            return true.into();
        }
        let cls_name = String::from_utf16_lossy(&cls[..(len as usize).min(cls.len())]);
        if cls_name.eq_ignore_ascii_case("Static") {
            let mut buf = [0u16; 512];
            let tlen = GetWindowTextW(hwnd, &mut buf);
            if tlen > 0 {
                let s = String::from_utf16_lossy(&buf[..(tlen as usize).min(buf.len())]).trim().to_string();
                if !s.is_empty() {
                    texts.push(s);
                }
            }
        }
        true.into()
    }

    let mut texts: Vec<String> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(dlg), Some(child_cb), LPARAM(&mut texts as *mut _ as isize));
    }
    texts.join("\n")
}

fn respond_legacy_dialog(dlg: HWND, allow: bool) {
    unsafe {
        if IsWindow(Some(dlg)).as_bool() {
            if let Some(btn) = find_dialog_button(dlg, allow) {
                let _ = PostMessageW(Some(btn), BM_CLICK, WPARAM(0), LPARAM(0));
            } else {
                let cmd_id = if allow { IDYES.0 } else { IDNO.0 };
                if let Ok(btn) = GetDlgItem(Some(dlg), cmd_id) {
                    let _ = PostMessageW(Some(btn), BM_CLICK, WPARAM(0), LPARAM(0));
                } else if allow {
                    if let Ok(ok_btn) = GetDlgItem(Some(dlg), IDOK.0) {
                        let _ = PostMessageW(Some(ok_btn), BM_CLICK, WPARAM(0), LPARAM(0));
                    } else {
                        let _ = PostMessageW(
                            Some(dlg),
                            WM_COMMAND,
                            WPARAM(IDYES.0 as usize),
                            LPARAM(0),
                        );
                    }
                } else {
                    let _ = PostMessageW(
                        Some(dlg),
                        WM_COMMAND,
                        WPARAM(IDNO.0 as usize),
                        LPARAM(0),
                    );
                }
            }
        }
    }
}

fn hide_legacy_dialog(dlg: HWND) {
    unsafe {
        let _ = ShowWindow(dlg, SW_HIDE);
        let ex = GetWindowLongPtrW(dlg, GWL_EXSTYLE);
        let _ = SetWindowLongPtrW(
            dlg,
            GWL_EXSTYLE,
            ex | WS_EX_LAYERED.0 as isize | WS_EX_TOOLWINDOW.0 as isize,
        );
        let _ = SetLayeredWindowAttributes(dlg, COLORREF(0), 0, LWA_ALPHA);
        let _ = SetWindowPos(
            dlg,
            None,
            -32000,
            -32000,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

unsafe fn respond_and_close(ptr: *mut ConsentPopupState, allow: bool) {
    // Copy target handles out inside a minimal scope and drop the reference
    // before calling DestroyWindow (which dispatches WM_DESTROY/WM_NCDESTROY synchronously).
    let (target_dlg, hwnd) = {
        let state = &*ptr;
        (state.target_dlg, state.hwnd)
    };
    if let Some(dlg) = target_dlg {
        respond_legacy_dialog(dlg, allow);
    }
    let _ = DestroyWindow(hwnd);
}

unsafe extern "system" fn consent_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetCursor, SetWindowLongPtrW, CREATESTRUCTW, GWLP_USERDATA, WM_NCCREATE,
    };

    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        if !cs.lpCreateParams.is_null() {
            let state = &mut *(cs.lpCreateParams as *mut ConsentPopupState);
            state.hwnd = hwnd;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return LRESULT(1);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut ConsentPopupState;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let cw = (rc.right - rc.left).max(1);
            let ch = (rc.bottom - rc.top).max(1);
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mem_dc = CreateCompatibleDC(Some(hdc));
            let mem_bmp = CreateCompatibleBitmap(hdc, cw, ch);
            let old = SelectObject(mem_dc, mem_bmp.into());
            if let Some(g) = Graphics::from_hdc(mem_dc) {
                let state = &*ptr;
                state.paint(&g, cw as f32, ch as f32);
            }
            let _ = BitBlt(hdc, 0, 0, cw, ch, Some(mem_dc), 0, 0, SRCCOPY);
            SelectObject(mem_dc, old);
            let _ = DeleteObject(mem_bmp.into());
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let mut pt = windows::Win32::Foundation::POINT {
                x: x as i32,
                y: y as i32,
            };
            let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
            let (cw, ch) = ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
            let hit = {
                let state = &*ptr;
                state.hit_test(pt.x as f32, pt.y as f32, cw, ch)
            };
            if hit.is_some() {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            } else {
                LRESULT(HTCAPTION_VAL)
            }
        }
        WM_MOUSEMOVE => {
            let tracking = {
                let state = &mut *ptr;
                let was = state.tracking_mouse;
                if !was {
                    state.tracking_mouse = true;
                }
                was
            };
            if !tracking {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let next = {
                let state = &mut *ptr;
                let n = state.hit_test(x, y, (rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
                if n != state.hovered {
                    state.hovered = n;
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                n
            };
            let cur = if next.is_some() { IDC_HAND } else { IDC_ARROW };
            if let Ok(hc) = LoadCursorW(None, cur) {
                let _ = SetCursor(Some(hc));
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let state = &mut *ptr;
            state.tracking_mouse = false;
            if state.hovered.is_some() {
                state.hovered = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let hit = {
                let state = &mut *ptr;
                let h = state.hit_test(x, y, (rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
                state.pressed = h;
                h
            };
            if hit.is_some() {
                let _ = SetCapture(hwnd);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let (hit, pressed) = {
                let state = &mut *ptr;
                let h = state.hit_test(x, y, (rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32);
                let p = state.pressed.take();
                (h, p)
            };
            let _ = InvalidateRect(Some(hwnd), None, false);
            if pressed.is_some() && pressed == hit {
                match hit {
                    Some(ConsentBtn::Allow) => respond_and_close(ptr, true),
                    Some(ConsentBtn::Deny) => respond_and_close(ptr, false),
                    None => {}
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            if vk == 0x1B {
                // Escape -> Deny
                respond_and_close(ptr, false);
            } else if vk == 0x0D {
                let created_tick = {
                    let state = &*ptr;
                    state.created_tick
                };
                if should_allow_vk_return(created_tick, GetTickCount64()) {
                    // Enter -> Allow (only after initial focus-steal cooldown)
                    respond_and_close(ptr, true);
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TICK_ID {
                let (preview_mode, target_dlg, remaining) = {
                    let state = &*ptr;
                    (state.preview_mode, state.target_dlg, state.remaining_secs())
                };
                if !preview_mode {
                    if let Some(dlg) = target_dlg {
                        if !IsWindow(Some(dlg)).as_bool() {
                            let _ = DestroyWindow(hwnd);
                            return LRESULT(0);
                        }
                    }
                    if remaining == 0 {
                        respond_and_close(ptr, false);
                        return LRESULT(0);
                    }
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_TICK_ID);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let guard = (&*ptr).freed_in_wndproc.clone();
            if !guard.swap(true, Ordering::AcqRel) {
                drop(Box::from_raw(ptr));
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_prompt_matching_and_enter_cooldown() {
        assert!(prompt_matches_consent("Remote terminal access request"));
        assert!(prompt_matches_consent("是否允许远程终端接入？"));
        assert!(!prompt_matches_consent("Settings"));
        assert!(!prompt_matches_consent(""));

        assert!(!should_allow_vk_return(10_000, 10_000));
        assert!(!should_allow_vk_return(10_000, 11_499));
        assert!(should_allow_vk_return(10_000, 11_500));
    }
}
