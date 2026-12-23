//! Native high-DPI PiuLink Matte Glass owner-approval dialog for Windows.
//!
//! Replaces the legacy Win32 `MessageBoxW` with a borderless, DWM-rounded,
//! double-buffered custom-drawn dialog matching PiuLink's `#F5F9F8` / `#234B53`
//! design system, using `WS_EX_TOOLWINDOW` so no generic taskbar icon appears.

#![cfg(windows)]

use piulink_host_core::companion::ApprovalDecision;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreatePen,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect,
    RoundRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    DEFAULT_CHARSET, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_BOLD,
    FW_NORMAL, FW_SEMIBOLD, HDC, OUT_TT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetCursor, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, SystemParametersInfoW,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTCAPTION, HWND_TOPMOST, IDC_ARROW,
    IDC_HAND, MSG, SPI_GETWORKAREA, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_CLOSE,
    WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_NCLBUTTONDOWN, WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: HWND,
        dw_attribute: u32,
        pv_attribute: *const c_void,
        cb_attribute: u32,
    ) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetDpiForSystem() -> u32;
    fn ReleaseCapture() -> i32;
    fn TrackMouseEvent(lp_event_track: *mut TrackMouseEventStruct) -> i32;
    fn FlashWindowEx(pfwi: *mut FlashWInfo) -> i32;
}

#[repr(C)]
struct FlashWInfo {
    cb_size: u32,
    hwnd: HWND,
    dw_flags: u32,
    u_count: u32,
    dw_timeout: u32,
}

const FLASHW_ALL: u32 = 0x0000_0003;
const FLASHW_TIMERNOFG: u32 = 0x0000_000C;

#[repr(C)]
struct TrackMouseEventStruct {
    cb_size: u32,
    dw_flags: u32,
    hwnd_track: HWND,
    dw_hover_time: u32,
}

const TME_LEAVE: u32 = 0x0000_0002;
const WM_MOUSELEAVE: u32 = 0x02A3;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWCP_ROUND: u32 = 2;

// PiuLink Matte Glass palette (Win32 COLORREF is 0x00BBGGRR)
const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

const COL_BG: COLORREF = rgb(0xF5, 0xF9, 0xF8); // --piu-solid-modal
const COL_CARD_BG: COLORREF = rgb(0xEA, 0xF1, 0xF0);
const COL_CARD_BORDER: COLORREF = rgb(0xD3, 0xE0, 0xE2);
const COL_OUTER_BORDER: COLORREF = rgb(0xCC, 0xDC, 0xDF);
const COL_PRIMARY: COLORREF = rgb(0x23, 0x4B, 0x53); // --piu-primary
const COL_PRIMARY_HOVER: COLORREF = rgb(0x1B, 0x3B, 0x42); // --piu-primary-hover
const COL_PRIMARY_PRESS: COLORREF = rgb(0x14, 0x2E, 0x34);
const COL_SECONDARY: COLORREF = rgb(0xE3, 0xEC, 0xEE);
const COL_SECONDARY_HOVER: COLORREF = rgb(0xD4, 0xE2, 0xE5);
const COL_SECONDARY_PRESS: COLORREF = rgb(0xC5, 0xD6, 0xDA);
const COL_CLOSE_HOVER: COLORREF = rgb(0xE3, 0xEC, 0xEE);
const COL_TEXT_PRIMARY: COLORREF = rgb(0x1F, 0x32, 0x38); // --piu-text-primary
const COL_TEXT_SECONDARY: COLORREF = rgb(0x56, 0x6B, 0x73); // --piu-text-secondary
const COL_WHITE: COLORREF = rgb(0xFF, 0xFF, 0xFF);
const COL_BADGE_BG: COLORREF = rgb(0xDC, 0xEA, 0xEC);

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitTarget {
    None,
    Close,
    Deny,
    Allow,
}

struct DialogState {
    device_name: String,
    short_fp: String,
    dpi: i32,
    hover: HitTarget,
    pressed: HitTarget,
    tracking_leave: bool,
    decision: ApprovalDecision,
    cancelled: bool,
    should_cancel: Option<Box<dyn Fn() -> bool>>,
    rect_close: RECT,
    rect_deny: RECT,
    rect_allow: RECT,
    header_height: i32,
    opened_at: std::time::Instant,
    #[allow(dead_code)]
    default_focus: HitTarget,
}

impl DialogState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi + 48) / 96
    }

    fn hit_test(&self, x: i32, y: i32) -> HitTarget {
        if pt_in_rect(&self.rect_allow, x, y) {
            HitTarget::Allow
        } else if pt_in_rect(&self.rect_deny, x, y) {
            HitTarget::Deny
        } else if pt_in_rect(&self.rect_close, x, y) {
            HitTarget::Close
        } else {
            HitTarget::None
        }
    }
}

fn pt_in_rect(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalPromptOutcome {
    Decision(ApprovalDecision),
    Cancelled,
    WindowFailed,
}

const WINDOW_RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_secs(2);
const APPROVAL_COOLDOWN: std::time::Duration = std::time::Duration::from_millis(1000);

fn can_approve(opened_at: std::time::Instant, now: std::time::Instant) -> bool {
    now.saturating_duration_since(opened_at) >= APPROVAL_COOLDOWN
}

pub struct ApprovalPromptTracker {
    last_prompted: Option<uuid::Uuid>,
    retry_after: Option<std::time::Instant>,
}

impl Default for ApprovalPromptTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl ApprovalPromptTracker {
    pub fn new() -> Self {
        Self {
            last_prompted: None,
            retry_after: None,
        }
    }

    pub fn should_prompt(&self, req_id: uuid::Uuid, now: std::time::Instant) -> bool {
        if self.last_prompted == Some(req_id) {
            return false;
        }
        self.retry_after.is_none_or(|t| now >= t)
    }

    pub fn record_outcome(
        &mut self,
        req_id: uuid::Uuid,
        outcome: ApprovalPromptOutcome,
        now: std::time::Instant,
    ) {
        match outcome {
            ApprovalPromptOutcome::Decision(_) | ApprovalPromptOutcome::Cancelled => {
                self.last_prompted = Some(req_id);
                self.retry_after = None;
            }
            ApprovalPromptOutcome::WindowFailed => {
                // Do not permanently suppress retries on transient window creation failure
                // (e.g. lock screen or Session 0 desktop unavailable).
                self.last_prompted = None;
                self.retry_after = Some(now + WINDOW_RETRY_BACKOFF);
            }
        }
    }

    pub fn clear(&mut self) {
        self.last_prompted = None;
        self.retry_after = None;
    }
}

fn keydown_decision(vk: u16) -> Option<ApprovalDecision> {
    match vk {
        // Bare Enter must not approve incoming connections because the topmost dialog
        // can steal focus while the user is typing in another window.
        VK_ESCAPE => Some(ApprovalDecision::Deny),
        _ => None,
    }
}

#[allow(dead_code)]
pub fn prompt_windows_owner_approval(device_name: &str, device_fp: &str) -> ApprovalDecision {
    prompt_windows_owner_approval_cancellable(device_name, device_fp, || false)
        .unwrap_or(ApprovalDecision::Deny)
}

#[allow(dead_code)]
pub fn prompt_windows_owner_approval_cancellable<F>(
    device_name: &str,
    device_fp: &str,
    should_cancel: F,
) -> Option<ApprovalDecision>
where
    F: Fn() -> bool + 'static,
{
    match prompt_windows_owner_approval_with_outcome(device_name, device_fp, should_cancel) {
        ApprovalPromptOutcome::Decision(decision) => Some(decision),
        ApprovalPromptOutcome::Cancelled | ApprovalPromptOutcome::WindowFailed => None,
    }
}

pub fn prompt_windows_owner_approval_with_outcome<F>(
    device_name: &str,
    device_fp: &str,
    should_cancel: F,
) -> ApprovalPromptOutcome
where
    F: Fn() -> bool + 'static,
{
    let short_fp = device_fp[..12.min(device_fp.len())].to_string();
    let dpi = unsafe {
        let d = GetDpiForSystem() as i32;
        if d >= 96 {
            d
        } else {
            96
        }
    };
    let s = |px: i32| (px * dpi + 48) / 96;
    let width = s(440);
    let height = s(258);

    let pad = s(24);
    let btn_h = s(38);
    let btn_y = height - pad - btn_h;
    let allow_w = s(132);
    let deny_w = s(86);
    let btn_gap = s(10);

    let rect_allow = RECT {
        left: width - pad - allow_w,
        top: btn_y,
        right: width - pad,
        bottom: btn_y + btn_h,
    };
    let rect_deny = RECT {
        left: rect_allow.left - btn_gap - deny_w,
        top: btn_y,
        right: rect_allow.left - btn_gap,
        bottom: btn_y + btn_h,
    };
    let close_sz = s(28);
    let rect_close = RECT {
        left: width - s(16) - close_sz,
        top: s(14),
        right: width - s(16),
        bottom: s(14) + close_sz,
    };

    let mut state = Box::new(DialogState {
        device_name: device_name.to_string(),
        short_fp,
        dpi,
        hover: HitTarget::None,
        pressed: HitTarget::None,
        tracking_leave: false,
        decision: ApprovalDecision::Deny,
        cancelled: false,
        should_cancel: Some(Box::new(should_cancel)),
        rect_close,
        rect_deny,
        rect_allow,
        header_height: s(52),
        opened_at: std::time::Instant::now(),
        default_focus: HitTarget::Deny,
    });

    unsafe {
        let hinstance = GetModuleHandleW(null());
        let class_name = to_wide("PiuLinkApprovalDialogClassV1");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);

        let mut work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
        let x = work.left + ((work.right - work.left) - width) / 2;
        let y = work.top + ((work.bottom - work.top) - height) / 2;

        let title = to_wide("PiuLink 连接审批");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            x,
            y,
            width,
            height,
            null_mut(),
            null_mut(),
            hinstance,
            null_mut(),
        );
        if hwnd.is_null() {
            return ApprovalPromptOutcome::WindowFailed;
        }

        let state_ptr: *mut DialogState = &mut *state;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);

        // Apply Windows 11 native DWM rounded corners + subtle border.
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&pref as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let border = COL_OUTER_BORDER;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&border as *const COLORREF).cast(),
            std::mem::size_of::<COLORREF>() as u32,
        );

        state.opened_at = std::time::Instant::now();
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let mut flash = FlashWInfo {
            cb_size: std::mem::size_of::<FlashWInfo>() as u32,
            hwnd,
            dw_flags: FLASHW_ALL | FLASHW_TIMERNOFG,
            u_count: 3,
            dw_timeout: 0,
        };
        FlashWindowEx(&mut flash);
        InvalidateRect(hwnd, null(), 0);
        SetTimer(hwnd, 1, 200, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        KillTimer(hwnd, 1);
    }

    if state.cancelled {
        ApprovalPromptOutcome::Cancelled
    } else {
        ApprovalPromptOutcome::Decision(state.decision)
    }
}

unsafe fn get_state<'a>(hwnd: HWND) -> Option<&'a mut DialogState> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DialogState;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
}

unsafe fn create_ui_font(height_px: i32, weight: i32, face: &str) -> *mut c_void {
    let face_w = to_wide(face);
    CreateFontW(
        -height_px,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_TT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        0,
        face_w.as_ptr(),
    )
}

unsafe fn draw_round_box(
    hdc: HDC,
    r: &RECT,
    radius: i32,
    fill: COLORREF,
    border: Option<COLORREF>,
) {
    let brush = CreateSolidBrush(fill);
    let pen = CreatePen(PS_SOLID, 1, border.unwrap_or(fill));
    let old_brush = SelectObject(hdc, brush);
    let old_pen = SelectObject(hdc, pen);
    RoundRect(hdc, r.left, r.top, r.right, r.bottom, radius, radius);
    SelectObject(hdc, old_brush);
    SelectObject(hdc, old_pen);
    DeleteObject(brush);
    DeleteObject(pen);
}

unsafe fn draw_text_in(
    hdc: HDC,
    text: &str,
    r: &RECT,
    color: COLORREF,
    font: *mut c_void,
    flags: u32,
) {
    let mut rect = *r;
    let wide: Vec<u16> = text.encode_utf16().collect();
    let old_font = SelectObject(hdc, font);
    SetTextColor(hdc, color);
    DrawTextW(hdc, wide.as_ptr(), wide.len() as i32, &mut rect, flags);
    SelectObject(hdc, old_font);
}

unsafe fn paint_dialog(hwnd: HWND, state: &DialogState) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    GetClientRect(hwnd, &mut client);
    let w = (client.right - client.left).max(1);
    let h = (client.bottom - client.top).max(1);

    let mem_dc = CreateCompatibleDC(hdc);
    let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
    let old_bmp = SelectObject(mem_dc, mem_bmp);
    SetBkMode(mem_dc, TRANSPARENT as i32);

    // Background fill
    let bg_brush = CreateSolidBrush(COL_BG);
    FillRect(mem_dc, &client, bg_brush);
    DeleteObject(bg_brush);

    let s = |px: i32| state.scale(px);
    let pad = s(24);

    let font_badge = create_ui_font(s(12), FW_SEMIBOLD as i32, "Microsoft YaHei UI");
    let font_title = create_ui_font(s(18), FW_BOLD as i32, "Microsoft YaHei UI");
    let font_dev = create_ui_font(s(15), FW_BOLD as i32, "Microsoft YaHei UI");
    let font_fp = create_ui_font(s(12), FW_NORMAL as i32, "Consolas");
    let font_hint = create_ui_font(s(12), FW_NORMAL as i32, "Microsoft YaHei UI");
    let font_btn = create_ui_font(s(13), FW_SEMIBOLD as i32, "Microsoft YaHei UI");
    let font_close = create_ui_font(s(16), FW_NORMAL as i32, "Segoe UI");

    // 1. Header pill badge: PiuLink · 连接审批
    let badge_rect = RECT {
        left: pad,
        top: s(18),
        right: pad + s(134),
        bottom: s(18) + s(24),
    };
    draw_round_box(mem_dc, &badge_rect, s(12), COL_BADGE_BG, None);
    draw_text_in(
        mem_dc,
        "PiuLink · 连接审批",
        &badge_rect,
        COL_PRIMARY,
        font_badge,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );

    // Close button (×)
    if state.hover == HitTarget::Close || state.pressed == HitTarget::Close {
        draw_round_box(mem_dc, &state.rect_close, s(14), COL_CLOSE_HOVER, None);
    }
    draw_text_in(
        mem_dc,
        "×",
        &state.rect_close,
        COL_TEXT_SECONDARY,
        font_close,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );

    // 2. Main heading
    let title_rect = RECT {
        left: pad,
        top: s(52),
        right: w - pad,
        bottom: s(80),
    };
    draw_text_in(
        mem_dc,
        "新设备请求连接本机",
        &title_rect,
        COL_TEXT_PRIMARY,
        font_title,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    // 3. Device info card
    let card_rect = RECT {
        left: pad,
        top: s(88),
        right: w - pad,
        bottom: s(152),
    };
    draw_round_box(
        mem_dc,
        &card_rect,
        s(14),
        COL_CARD_BG,
        Some(COL_CARD_BORDER),
    );
    let dev_name_rect = RECT {
        left: card_rect.left + s(16),
        top: card_rect.top + s(11),
        right: card_rect.right - s(16),
        bottom: card_rect.top + s(35),
    };
    draw_text_in(
        mem_dc,
        &state.device_name,
        &dev_name_rect,
        COL_TEXT_PRIMARY,
        font_dev,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );
    let fp_rect = RECT {
        left: card_rect.left + s(16),
        top: card_rect.top + s(37),
        right: card_rect.right - s(16),
        bottom: card_rect.bottom - s(8),
    };
    let fp_label = format!("指纹 {}", state.short_fp);
    draw_text_in(
        mem_dc,
        &fp_label,
        &fp_rect,
        COL_TEXT_SECONDARY,
        font_fp,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE,
    );

    // 4. Helper hint
    let hint_rect = RECT {
        left: pad,
        top: s(160),
        right: w - pad,
        bottom: s(194),
    };
    draw_text_in(
        mem_dc,
        "仅允许本次连接；如需永久信任，请在「安全与已配对设备」中开启。",
        &hint_rect,
        COL_TEXT_SECONDARY,
        font_hint,
        DT_LEFT | DT_WORDBREAK,
    );

    // 5. Secondary button: 拒绝
    let deny_fill = match (state.hover, state.pressed) {
        (_, HitTarget::Deny) => COL_SECONDARY_PRESS,
        (HitTarget::Deny, _) => COL_SECONDARY_HOVER,
        _ => COL_SECONDARY,
    };
    draw_round_box(mem_dc, &state.rect_deny, s(19), deny_fill, None);
    draw_text_in(
        mem_dc,
        "拒绝",
        &state.rect_deny,
        COL_TEXT_PRIMARY,
        font_btn,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );

    // 6. Primary button: 允许本次连接
    let allow_fill = match (state.hover, state.pressed) {
        (_, HitTarget::Allow) => COL_PRIMARY_PRESS,
        (HitTarget::Allow, _) => COL_PRIMARY_HOVER,
        _ => COL_PRIMARY,
    };
    draw_round_box(mem_dc, &state.rect_allow, s(19), allow_fill, None);
    draw_text_in(
        mem_dc,
        "允许本次连接",
        &state.rect_allow,
        COL_WHITE,
        font_btn,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
    );

    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);

    DeleteObject(font_badge);
    DeleteObject(font_title);
    DeleteObject(font_dev);
    DeleteObject(font_fp);
    DeleteObject(font_hint);
    DeleteObject(font_btn);
    DeleteObject(font_close);
    SelectObject(mem_dc, old_bmp);
    DeleteObject(mem_bmp);
    DeleteDC(mem_dc);
    EndPaint(hwnd, &ps);
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            if let Some(state) = get_state(hwnd) {
                paint_dialog(hwnd, state);
                return 0;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            if let Some(state) = get_state(hwnd) {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let hit = state.hit_test(x, y);
                if !state.tracking_leave {
                    let mut tme = TrackMouseEventStruct {
                        cb_size: std::mem::size_of::<TrackMouseEventStruct>() as u32,
                        dw_flags: TME_LEAVE,
                        hwnd_track: hwnd,
                        dw_hover_time: 0,
                    };
                    TrackMouseEvent(&mut tme);
                    state.tracking_leave = true;
                }
                if state.hover != hit {
                    state.hover = hit;
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_MOUSELEAVE => {
            if let Some(state) = get_state(hwnd) {
                state.tracking_leave = false;
                if state.hover != HitTarget::None || state.pressed != HitTarget::None {
                    state.hover = HitTarget::None;
                    state.pressed = HitTarget::None;
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            0
        }
        WM_SETCURSOR => {
            if let Some(state) = get_state(hwnd) {
                let cursor_id = if state.hover != HitTarget::None {
                    IDC_HAND
                } else {
                    IDC_ARROW
                };
                SetCursor(LoadCursorW(null_mut(), cursor_id));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let mut start_drag = false;
            if let Some(state) = get_state(hwnd) {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let hit = state.hit_test(x, y);
                if hit != HitTarget::None {
                    state.pressed = hit;
                    InvalidateRect(hwnd, null(), 0);
                } else if y <= state.header_height {
                    start_drag = true;
                }
            }
            if start_drag {
                // Allow dragging the dialog by its top header area after releasing `&mut DialogState`
                // so synchronous `wnd_proc` re-entry during modal Win32 drag cannot alias `state`.
                ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            }
            0
        }
        WM_LBUTTONUP => {
            let mut should_destroy = false;
            if let Some(state) = get_state(hwnd) {
                let x = (lparam & 0xFFFF) as i16 as i32;
                let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
                let hit = state.hit_test(x, y);
                let pressed = state.pressed;
                state.pressed = HitTarget::None;
                InvalidateRect(hwnd, null(), 0);
                if hit != HitTarget::None && hit == pressed {
                    match hit {
                        HitTarget::Allow => {
                            if can_approve(state.opened_at, std::time::Instant::now()) {
                                state.decision = ApprovalDecision::AllowOnce;
                                should_destroy = true;
                            }
                        }
                        HitTarget::Deny | HitTarget::Close => {
                            state.decision = ApprovalDecision::Deny;
                            should_destroy = true;
                        }
                        HitTarget::None => {}
                    }
                }
            }
            if should_destroy {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_KEYDOWN => {
            let mut should_destroy = false;
            if let Some(state) = get_state(hwnd) {
                if let Some(decision) = keydown_decision(wparam as u16) {
                    state.decision = decision;
                    should_destroy = true;
                }
            }
            if should_destroy {
                DestroyWindow(hwnd);
                return 0;
            }
            0
        }
        WM_TIMER => {
            let mut should_destroy = false;
            if let Some(state) = get_state(hwnd) {
                if state.should_cancel.as_ref().is_some_and(|f| f()) {
                    state.cancelled = true;
                    should_destroy = true;
                }
            }
            if should_destroy {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_enter_does_not_approve_connection() {
        assert_eq!(keydown_decision(VK_RETURN), None);
        assert_eq!(keydown_decision(VK_ESCAPE), Some(ApprovalDecision::Deny));
    }

    #[test]
    fn window_creation_failure_retries_after_backoff() {
        let mut tracker = ApprovalPromptTracker::new();
        let req_id = uuid::Uuid::new_v4();
        let t0 = std::time::Instant::now();

        assert!(tracker.should_prompt(req_id, t0));
        tracker.record_outcome(req_id, ApprovalPromptOutcome::WindowFailed, t0);
        assert!(!tracker.should_prompt(req_id, t0));
        assert!(tracker.should_prompt(req_id, t0 + WINDOW_RETRY_BACKOFF));
    }

    #[test]
    fn decision_and_cancel_suppress_same_request_until_cleared() {
        let mut tracker = ApprovalPromptTracker::new();
        let req_id = uuid::Uuid::new_v4();
        let t0 = std::time::Instant::now();

        tracker.record_outcome(
            req_id,
            ApprovalPromptOutcome::Decision(ApprovalDecision::Deny),
            t0,
        );
        assert!(!tracker.should_prompt(req_id, t0 + std::time::Duration::from_secs(300)));

        tracker.clear();
        assert!(tracker.should_prompt(req_id, t0 + std::time::Duration::from_secs(300)));

        tracker.record_outcome(req_id, ApprovalPromptOutcome::Cancelled, t0);
        assert!(!tracker.should_prompt(req_id, t0 + std::time::Duration::from_secs(300)));
    }

    #[test]
    fn approval_cooldown_blocks_early_clicks() {
        let t0 = std::time::Instant::now();
        assert!(!can_approve(t0, t0));
        assert!(!can_approve(t0, t0 + std::time::Duration::from_millis(999)));
        assert!(can_approve(t0, t0 + APPROVAL_COOLDOWN));
        assert!(can_approve(t0, t0 + std::time::Duration::from_secs(5)));
    }
}
