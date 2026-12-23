//! Modern Mist-Teal glass floating stream control panel for Windows.
//!
//! Replaces the legacy Win32 `TrackPopupMenuEx` white popup with a custom-painted,
//! DPI-aware dark rounded control center featuring:
//! - 4-tile quick action strip (Fullscreen / Mute / Privacy Screen / Compact)
//! - Creative 3-card visual mini-preview HUD picker (Off / Simple / Detailed+REC)
//! - Mouse mode segmented pill (Desktop / Locked Game Mouse)
//! - Shortcut keycap grid (Ctrl+Alt+Del, Win+L, Alt+Tab, TaskMgr, Win+D, Alt+F4)
//! - Control & session toggles (View-only, Lock-on-disconnect, System keys, Mic, Files, Quality)
//! - Coral-red Disconnect footer pill

use crate::chrome::{dot, fill, rect, rgb, rounded, scale, text};
use crate::stream_bar::{self, MenuAction};
use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
        },
        Gdi::{
            BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
            CreateFontW, DeleteDC, DeleteObject, EndPaint, GetMonitorInfoW, InvalidateRect,
            MonitorFromPoint, SelectObject, DT_CENTER, DT_LEFT, DT_RIGHT, HDC, HFONT, MONITORINFO,
            MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
        },
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::VK_ESCAPE,
        WindowsAndMessaging::*,
    },
};

pub const SET_HUD_MODE: i32 = 19;
pub const OPEN_LEGACY_QUALITY_MENU: i32 = 20;
pub const SET_MOUSE_MODE: i32 = 21;

const BG_PANEL: u32 = rgb(20, 29, 36);
const BG_CARD: u32 = rgb(28, 41, 50);
const BG_CARD_HOVER: u32 = rgb(38, 55, 67);
const BG_MINI_SCREEN: u32 = rgb(13, 20, 26);
const BORDER: u32 = rgb(52, 68, 79);
const ACCENT: u32 = rgb(142, 197, 208); // Glacier #8EC5D0
const ACCENT_HOVER: u32 = rgb(166, 214, 223);
const ON_ACCENT: u32 = rgb(15, 28, 34);
const DANGER_BG: u32 = rgb(57, 46, 54);
const DANGER_RIM: u32 = rgb(120, 62, 68);
const DANGER_TEXT: u32 = rgb(248, 113, 113);
const DANGER_HOVER: u32 = rgb(239, 68, 68);
const FG: u32 = rgb(241, 245, 249);
const MUTED: u32 = rgb(156, 176, 191);
const REC_RED: u32 = rgb(248, 113, 113);
const EMERALD: u32 = rgb(74, 222, 128);

#[derive(Clone, Debug)]
pub struct PanelSnapshot {
    pub fullscreen: bool,
    pub hud_mode: u8, // 0=Off, 1=Simple, 2=Detailed
    pub muted: bool,
    pub desktop_mouse: bool,
    pub compact: bool,
    pub view_only: bool,
    pub host_screen_off: bool,
    pub lock_on_disconnect: bool,
    pub capture_system_keys: bool,
    pub mic_available: bool,
    pub mic_enabled: bool,
    pub has_quality_submenu: bool,
    pub status_summary: String,
    pub custom_shortcuts: Vec<stream_bar::CustomShortcut>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelItem {
    Fullscreen,
    Mute,
    PrivacyScreen,
    Compact,
    HudOff,
    HudSimple,
    HudDetailed,
    MouseDesktop,
    MouseLocked,
    Shortcut(usize),
    CustomShortcut(usize),
    ViewOnly,
    LockOnDisconnect,
    SystemKeys,
    Microphone,
    FileTransfer,
    QualityMenu,
    Minimize,
    Disconnect,
}

impl PanelItem {
    pub fn to_action(self) -> MenuAction {
        match self {
            Self::Fullscreen => MenuAction { kind: 1, value: 0 },
            Self::Mute => MenuAction { kind: 3, value: 0 },
            Self::PrivacyScreen => MenuAction {
                kind: stream_bar::TOGGLE_HOST_SCREEN_OFF,
                value: 0,
            },
            Self::Compact => MenuAction {
                kind: stream_bar::TOGGLE_COMPACT,
                value: 0,
            },
            Self::HudOff => MenuAction {
                kind: SET_HUD_MODE,
                value: 0,
            },
            Self::HudSimple => MenuAction {
                kind: SET_HUD_MODE,
                value: 1,
            },
            Self::HudDetailed => MenuAction {
                kind: SET_HUD_MODE,
                value: 2,
            },
            Self::MouseDesktop => MenuAction {
                kind: SET_MOUSE_MODE,
                value: 1,
            },
            Self::MouseLocked => MenuAction {
                kind: SET_MOUSE_MODE,
                value: 0,
            },
            Self::Shortcut(idx) => MenuAction {
                kind: stream_bar::SEND_SHORTCUT_PRESET,
                value: idx as i32,
            },
            Self::CustomShortcut(idx) => MenuAction {
                kind: stream_bar::SEND_CUSTOM_SHORTCUT,
                value: idx as i32,
            },
            Self::ViewOnly => MenuAction {
                kind: stream_bar::TOGGLE_VIEW_ONLY,
                value: 0,
            },
            Self::LockOnDisconnect => MenuAction {
                kind: stream_bar::TOGGLE_LOCK_ON_DISCONNECT,
                value: 0,
            },
            Self::SystemKeys => MenuAction {
                kind: stream_bar::TOGGLE_SYSTEM_KEYS,
                value: 0,
            },
            Self::Microphone => MenuAction { kind: 9, value: 0 },
            Self::FileTransfer => MenuAction {
                kind: stream_bar::OPEN_FILE_TRANSFER,
                value: 0,
            },
            Self::QualityMenu => MenuAction {
                kind: OPEN_LEGACY_QUALITY_MENU,
                value: 0,
            },
            Self::Minimize => MenuAction { kind: 4, value: 0 },
            Self::Disconnect => MenuAction { kind: 8, value: 0 },
        }
    }
}

#[derive(Clone, Copy)]
struct HitSlot {
    item: PanelItem,
    bounds: RECT,
}

pub struct PanelLayout {
    pub width: i32,
    pub height: i32,
    header_rect: RECT,
    hud_label_rect: RECT,
    hud_hint_rect: RECT,
    mouse_track_rect: RECT,
    mouse_hint_rect: RECT,
    shortcut_label_rect: RECT,
    slots: Vec<HitSlot>,
}

impl PanelLayout {
    pub fn build(dpi: i32, snap: &PanelSnapshot) -> Self {
        let s = |v: i32| scale(dpi, v);
        let pad = s(14);
        let width = s(388);
        let inner_w = width - pad * 2;
        let mut y = s(12);
        let mut slots = Vec::with_capacity(24);

        // Header
        let header_rect = rect(pad, y, inner_w, s(28));
        y += s(36);

        // Row 1: 4 quick action tiles
        let q_gap = s(8);
        let q_w = (inner_w - q_gap * 3) / 4;
        let q_h = s(44);
        for (idx, item) in [
            PanelItem::Fullscreen,
            PanelItem::Mute,
            PanelItem::PrivacyScreen,
            PanelItem::Compact,
        ]
        .into_iter()
        .enumerate()
        {
            let x = pad + (idx as i32) * (q_w + q_gap);
            slots.push(HitSlot {
                item,
                bounds: rect(x, y, q_w, q_h),
            });
        }
        y += q_h + s(14);

        // Row 2: Creative 3-Card Visual Mini-Preview HUD Picker
        let hud_label_rect = rect(pad, y, inner_w, s(18));
        y += s(22);
        let h_gap = s(8);
        let h_w = (inner_w - h_gap * 2) / 3;
        let h_h = s(76);
        for (idx, item) in [PanelItem::HudOff, PanelItem::HudSimple, PanelItem::HudDetailed]
            .into_iter()
            .enumerate()
        {
            let x = pad + (idx as i32) * (h_w + h_gap);
            slots.push(HitSlot {
                item,
                bounds: rect(x, y, h_w, h_h),
            });
        }
        y += h_h + s(6);
        let hud_hint_rect = rect(pad, y, inner_w, s(18));
        y += s(24);

        // Row 3: Mouse Mode Segmented Pill
        let m_h = s(32);
        let mouse_track_rect = rect(pad, y, inner_w, m_h);
        let seg_pad = s(3);
        let seg_w = (inner_w - seg_pad * 2) / 2;
        slots.push(HitSlot {
            item: PanelItem::MouseDesktop,
            bounds: rect(pad + seg_pad, y + seg_pad, seg_w, m_h - seg_pad * 2),
        });
        slots.push(HitSlot {
            item: PanelItem::MouseLocked,
            bounds: rect(
                pad + seg_pad + seg_w,
                y + seg_pad,
                inner_w - seg_pad * 2 - seg_w,
                m_h - seg_pad * 2,
            ),
        });
        y += m_h + s(5);
        let mouse_hint_rect = rect(pad, y, inner_w, s(18));
        y += s(24);

        // Row 4: Shortcut keycaps (2 rows x 3 cols)
        let shortcut_label_rect = rect(pad, y, inner_w, s(18));
        y += s(22);
        let k_gap = s(6);
        let k_w = (inner_w - k_gap * 2) / 3;
        let k_h = s(28);
        for idx in 0..6 {
            let row = (idx / 3) as i32;
            let col = (idx % 3) as i32;
            slots.push(HitSlot {
                item: PanelItem::Shortcut(idx),
                bounds: rect(pad + col * (k_w + k_gap), y + row * (k_h + k_gap), k_w, k_h),
            });
        }
        y += k_h * 2 + k_gap;
        let custom_count = snap.custom_shortcuts.len().min(12);
        if custom_count > 0 {
            y += k_gap;
            let c_rows = custom_count.div_ceil(3) as i32;
            for idx in 0..custom_count {
                let row = (idx / 3) as i32;
                let col = (idx % 3) as i32;
                slots.push(HitSlot {
                    item: PanelItem::CustomShortcut(idx),
                    bounds: rect(pad + col * (k_w + k_gap), y + row * (k_h + k_gap), k_w, k_h),
                });
            }
            y += c_rows * k_h + (c_rows - 1) * k_gap;
        }
        y += s(14);

        // Row 5: Toggles & Tools (2 columns)
        let t_gap = s(8);
        let t_w = (inner_w - t_gap) / 2;
        let t_h = s(32);
        let mut tool_items = vec![
            PanelItem::ViewOnly,
            PanelItem::LockOnDisconnect,
            PanelItem::SystemKeys,
            PanelItem::FileTransfer,
        ];
        if snap.mic_available {
            tool_items.push(PanelItem::Microphone);
        }
        if snap.has_quality_submenu {
            tool_items.push(PanelItem::QualityMenu);
        }
        let rows = tool_items.len().div_ceil(2) as i32;
        for (idx, item) in tool_items.into_iter().enumerate() {
            let row = (idx / 2) as i32;
            let col = (idx % 2) as i32;
            slots.push(HitSlot {
                item,
                bounds: rect(pad + col * (t_w + t_gap), y + row * (t_h + s(6)), t_w, t_h),
            });
        }
        y += rows * (t_h + s(6)) + s(10);

        // Footer: Minimize + Disconnect
        let f_h = s(34);
        let min_w = s(96);
        slots.push(HitSlot {
            item: PanelItem::Minimize,
            bounds: rect(pad, y, min_w, f_h),
        });
        slots.push(HitSlot {
            item: PanelItem::Disconnect,
            bounds: rect(pad + min_w + s(10), y, inner_w - min_w - s(10), f_h),
        });
        y += f_h + s(14);

        Self {
            width,
            height: y,
            header_rect,
            hud_label_rect,
            hud_hint_rect,
            mouse_track_rect,
            mouse_hint_rect,
            shortcut_label_rect,
            slots,
        }
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<PanelItem> {
        self.slots.iter().find_map(|slot| {
            ((slot.bounds.left..slot.bounds.right).contains(&x)
                && (slot.bounds.top..slot.bounds.bottom).contains(&y))
            .then_some(slot.item)
        })
    }
}

struct PanelState {
    dpi: i32,
    snap: PanelSnapshot,
    layout: PanelLayout,
    hovered: Cell<Option<PanelItem>>,
    selected: Cell<Option<PanelItem>>,
    done: Cell<bool>,
    title_font: HFONT,
    body_font: HFONT,
    small_font: HFONT,
}

impl Drop for PanelState {
    fn drop(&mut self) {
        unsafe {
            for f in [self.title_font, self.body_font, self.small_font] {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
    }
}

unsafe fn make_font(dpi: i32, size: i32, weight: i32) -> HFONT {
    let face: Vec<u16> = "Microsoft YaHei UI".encode_utf16().chain([0]).collect();
    CreateFontW(
        -scale(dpi, size),
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        5,
        0,
        face.as_ptr(),
    )
}

pub unsafe fn show_stream_panel(
    owner: HWND,
    anchor_client: (i32, i32),
    snap: PanelSnapshot,
) -> MenuAction {
    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let layout = PanelLayout::build(dpi, &snap);

    let mut pt = POINT {
        x: anchor_client.0,
        y: anchor_client.1,
    };
    ClientToScreen(owner, &mut pt);

    let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut x, mut y) = (pt.x - layout.width / 3, pt.y + scale(dpi, 4));
    if GetMonitorInfoW(monitor, &mut mi) != 0 {
        let wa = mi.rcWork;
        let margin = scale(dpi, 8);
        x = x.clamp(wa.left + margin, (wa.right - layout.width - margin).max(wa.left));
        y = y.clamp(wa.top + margin, (wa.bottom - layout.height - margin).max(wa.top));
    }

    let instance = GetModuleHandleW(null());
    let class_name: Vec<u16> = "PiuLinkStreamPanel".encode_utf16().chain([0]).collect();
    let wc = WNDCLASSW {
        style: CS_DROPSHADOW,
        lpfnWndProc: Some(panel_wndproc),
        hInstance: instance,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);

    let panel_state = Box::new(PanelState {
        dpi,
        snap,
        layout,
        hovered: Cell::new(None),
        selected: Cell::new(None),
        done: Cell::new(false),
        title_font: make_font(dpi, 13, 650),
        body_font: make_font(dpi, 12, 500),
        small_font: make_font(dpi, 11, 400),
    });

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        class_name.as_ptr(),
        null(),
        WS_POPUP,
        x,
        y,
        panel_state.layout.width,
        panel_state.layout.height,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return MenuAction::default();
    }

    let dark: u32 = 1;
    let round: u32 = DWMWCP_ROUND as u32;
    let border: u32 = BORDER;
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&dark as *const u32).cast(), 4);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, (&round as *const u32).cast(), 4);
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, (&border as *const u32).cast(), 4);

    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*panel_state as *const PanelState) as isize);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);

    let mut msg = MSG::default();
    let mut quit_code: Option<i32> = None;
    while !panel_state.done.get() {
        let ret = GetMessageW(&mut msg, null_mut(), 0, 0);
        if ret == 0 {
            quit_code = Some(msg.wParam as i32);
            break;
        }
        if ret < 0 {
            break;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    DestroyWindow(hwnd);
    if let Some(code) = quit_code {
        PostQuitMessage(code);
    }

    match panel_state.selected.get() {
        Some(PanelItem::MouseDesktop) if panel_state.snap.desktop_mouse => MenuAction::default(),
        Some(PanelItem::MouseLocked) if !panel_state.snap.desktop_mouse => MenuAction::default(),
        Some(item) => item.to_action(),
        None => MenuAction::default(),
    }
}

unsafe extern "system" fn panel_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let Some(state) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const PanelState).as_ref() else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };
    match msg {
        WM_ERASEBKGND => return 1,
        WM_ACTIVATE if (wparam & 0xffff) == WA_INACTIVE as usize => {
            state.done.set(true);
            return 0;
        }
        WM_KEYDOWN if wparam == VK_ESCAPE as usize => {
            state.done.set(true);
            return 0;
        }
        WM_MOUSEMOVE => {
            let x = i32::from(lparam as i16);
            let y = i32::from((lparam >> 16) as i16);
            let next = state.layout.hit(x, y);
            if state.hovered.replace(next) != next {
                InvalidateRect(hwnd, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let x = i32::from(lparam as i16);
            let y = i32::from((lparam >> 16) as i16);
            if let Some(item) = state.layout.hit(x, y) {
                state.selected.set(Some(item));
                state.done.set(true);
            }
            return 0;
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let w = state.layout.width;
                let h = state.layout.height;
                let mem_dc = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, w, h);
                if !mem_dc.is_null() && !bmp.is_null() {
                    let old = SelectObject(mem_dc, bmp);
                    paint_panel(mem_dc, state);
                    BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
                    SelectObject(mem_dc, old);
                }
                if !bmp.is_null() {
                    DeleteObject(bmp);
                }
                if !mem_dc.is_null() {
                    DeleteDC(mem_dc);
                }
                EndPaint(hwnd, &ps);
            }
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

unsafe fn paint_panel(dc: HDC, state: &PanelState) {
    let s = |v: i32| scale(state.dpi, v);
    let snap = &state.snap;
    let layout = &state.layout;
    let hovered = state.hovered.get();

    fill(dc, rect(0, 0, layout.width, layout.height), BG_PANEL);

    // Header
    let hr = layout.header_rect;
    dot(dc, hr.left + s(6), (hr.top + hr.bottom) / 2, s(4), EMERALD);
    text(
        dc,
        RECT {
            left: hr.left + s(16),
            ..hr
        },
        state.title_font,
        "串流控制中心",
        FG,
        DT_LEFT,
    );
    text(dc, hr, state.small_font, &snap.status_summary, MUTED, DT_RIGHT);

    // Section labels
    text(dc, layout.hud_label_rect, state.small_font, "性能浮层 (HUD)", MUTED, DT_LEFT);
    let hud_hint = match snap.hud_mode {
        1 => "左上角显示 1 行核心帧率、延迟与码率",
        2 => "● 展示编码/解码/渲染耗时，并自动每秒记录诊断日志",
        _ => "隐藏性能浮层，远端画面零遮挡",
    };
    let hud_hint_color = if snap.hud_mode == 2 { ACCENT } else { MUTED };
    text(dc, layout.hud_hint_rect, state.small_font, hud_hint, hud_hint_color, DT_LEFT);

    // Mouse mode track + hint
    rounded(dc, layout.mouse_track_rect, s(14), BG_MINI_SCREEN, Some(BORDER));
    let mouse_hint = if snap.desktop_mouse {
        "桌面直达：指针随系统移动，适合日常办公"
    } else {
        "游戏锁鼠：相对视角控制 · 按 Ctrl+Alt+Shift+Z 释放"
    };
    text(dc, layout.mouse_hint_rect, state.small_font, mouse_hint, MUTED, DT_LEFT);

    // Shortcut label
    text(
        dc,
        layout.shortcut_label_rect,
        state.small_font,
        "快捷组合键（点按即发送到远端）",
        MUTED,
        DT_LEFT,
    );

    const SHORTCUT_LABELS: [&str; 6] = [
        "Ctrl+Alt+Del",
        "Win+L 锁屏",
        "Alt+Tab",
        "任务管理器",
        "Win+D 桌面",
        "Alt+F4",
    ];

    for slot in &layout.slots {
        let is_hover = hovered == Some(slot.item);
        let r = slot.bounds;
        match slot.item {
            PanelItem::Fullscreen => {
                paint_tile(
                    dc,
                    state,
                    r,
                    if snap.fullscreen { "退出全屏" } else { "进入全屏" },
                    snap.fullscreen,
                    is_hover,
                );
            }
            PanelItem::Mute => {
                paint_tile(
                    dc,
                    state,
                    r,
                    if snap.muted { "已静音" } else { "静音" },
                    snap.muted,
                    is_hover,
                );
            }
            PanelItem::PrivacyScreen => {
                paint_tile(dc, state, r, "隐私屏", snap.host_screen_off, is_hover);
            }
            PanelItem::Compact => {
                paint_tile(dc, state, r, "精简小窗", snap.compact, is_hover);
            }
            PanelItem::HudOff => {
                paint_hud_card(dc, state, r, 0, "关闭", "纯净画面", snap.hud_mode == 0, is_hover);
            }
            PanelItem::HudSimple => {
                paint_hud_card(dc, state, r, 1, "简洁", "FPS · 延迟", snap.hud_mode == 1, is_hover);
            }
            PanelItem::HudDetailed => {
                paint_hud_card(dc, state, r, 2, "详细 · REC", "全链路+日志", snap.hud_mode == 2, is_hover);
            }
            PanelItem::MouseDesktop => {
                paint_segment(dc, state, r, "桌面直达鼠标", snap.desktop_mouse, is_hover);
            }
            PanelItem::MouseLocked => {
                paint_segment(dc, state, r, "游戏锁定鼠标", !snap.desktop_mouse, is_hover);
            }
            PanelItem::Shortcut(idx) => {
                let bg = if is_hover { BG_CARD_HOVER } else { BG_CARD };
                let rim = if is_hover { ACCENT } else { BORDER };
                rounded(dc, r, s(8), bg, Some(rim));
                let label = SHORTCUT_LABELS.get(idx).copied().unwrap_or("");
                text(dc, r, state.small_font, label, FG, DT_CENTER);
            }
            PanelItem::CustomShortcut(idx) => {
                let bg = if is_hover { BG_CARD_HOVER } else { BG_CARD };
                let rim = if is_hover { ACCENT } else { BORDER };
                rounded(dc, r, s(8), bg, Some(rim));
                let label = snap
                    .custom_shortcuts
                    .get(idx)
                    .map(|sc| sc.label.as_str())
                    .unwrap_or("");
                text(dc, r, state.small_font, label, ACCENT, DT_CENTER);
            }
            PanelItem::ViewOnly => {
                paint_toggle_pill(dc, state, r, "只看模式", snap.view_only, is_hover);
            }
            PanelItem::LockOnDisconnect => {
                paint_toggle_pill(dc, state, r, "断开后锁屏", snap.lock_on_disconnect, is_hover);
            }
            PanelItem::SystemKeys => {
                paint_toggle_pill(dc, state, r, "拦截系统键", snap.capture_system_keys, is_hover);
            }
            PanelItem::Microphone => {
                paint_toggle_pill(dc, state, r, "麦克风回传", snap.mic_enabled, is_hover);
            }
            PanelItem::FileTransfer => {
                paint_action_pill(dc, state, r, "文件传输", is_hover);
            }
            PanelItem::QualityMenu => {
                paint_action_pill(dc, state, r, "画质与切屏 ▾", is_hover);
            }
            PanelItem::Minimize => {
                paint_action_pill(dc, state, r, "最小化", is_hover);
            }
            PanelItem::Disconnect => {
                let (bg, fg, rim) = if is_hover {
                    (DANGER_HOVER, FG, None)
                } else {
                    (DANGER_BG, DANGER_TEXT, Some(DANGER_RIM))
                };
                rounded(dc, r, s(14), bg, rim);
                text(dc, r, state.title_font, "断开串流", fg, DT_CENTER);
            }
        }
    }
}

unsafe fn paint_tile(
    dc: HDC,
    state: &PanelState,
    r: RECT,
    label: &str,
    active: bool,
    hovered: bool,
) {
    let s = |v: i32| scale(state.dpi, v);
    let (bg, fg, rim) = if active {
        (if hovered { ACCENT_HOVER } else { ACCENT }, ON_ACCENT, None)
    } else if hovered {
        (BG_CARD_HOVER, FG, Some(ACCENT))
    } else {
        (BG_CARD, FG, Some(BORDER))
    };
    rounded(dc, r, s(12), bg, rim);
    text(dc, r, state.body_font, label, fg, DT_CENTER);
}

unsafe fn paint_hud_card(
    dc: HDC,
    state: &PanelState,
    r: RECT,
    mode: u8,
    title: &str,
    subtitle: &str,
    active: bool,
    hovered: bool,
) {
    let s = |v: i32| scale(state.dpi, v);
    let bg = if active {
        rgb(24, 44, 54)
    } else if hovered {
        BG_CARD_HOVER
    } else {
        BG_CARD
    };
    let rim = if active {
        ACCENT
    } else if hovered {
        rgb(92, 124, 138)
    } else {
        BORDER
    };
    rounded(dc, r, s(12), bg, Some(rim));

    // Miniature screen preview inside top half of card
    let screen = rect(
        r.left + s(8),
        r.top + s(7),
        (r.right - r.left) - s(16),
        s(30),
    );
    rounded(dc, screen, s(6), BG_MINI_SCREEN, Some(rgb(36, 48, 56)));

    match mode {
        0 => {
            // Clean screen: subtle centered horizontal bar
            let bar = rect(
                (screen.left + screen.right) / 2 - s(10),
                (screen.top + screen.bottom) / 2 - s(1),
                s(20),
                s(2),
            );
            rounded(dc, bar, s(2), rgb(64, 82, 94), None);
        }
        1 => {
            // Compact HUD: single crisp Glacier pill in top-left
            let pill = rect(screen.left + s(5), screen.top + s(5), s(34), s(6));
            rounded(dc, pill, s(4), ACCENT, None);
        }
        _ => {
            // Detailed HUD: 4-line mini telemetry block + red REC indicator
            let box_r = rect(screen.left + s(4), screen.top + s(4), s(40), s(21));
            rounded(dc, box_r, s(4), rgb(26, 38, 47), Some(rgb(64, 96, 108)));
            for line_i in 0..3 {
                let lw = if line_i == 0 { s(28) } else { s(22 + (line_i % 2) * 8) };
                let lr = rect(box_r.left + s(4), box_r.top + s(4 + line_i * 5), lw, s(2));
                fill(dc, lr, if line_i == 0 { EMERALD } else { ACCENT });
            }
            dot(dc, screen.right - s(8), screen.top + s(8), s(3), REC_RED);
        }
    }

    let title_r = rect(r.left + s(4), screen.bottom + s(3), r.right - r.left - s(8), s(16));
    let sub_r = rect(r.left + s(4), title_r.bottom, r.right - r.left - s(8), s(14));
    text(dc, title_r, state.body_font, title, if active { ACCENT } else { FG }, DT_CENTER);
    text(dc, sub_r, state.small_font, subtitle, MUTED, DT_CENTER);
}

unsafe fn paint_segment(
    dc: HDC,
    state: &PanelState,
    r: RECT,
    label: &str,
    active: bool,
    hovered: bool,
) {
    let s = |v: i32| scale(state.dpi, v);
    if active {
        rounded(dc, r, s(11), if hovered { ACCENT_HOVER } else { ACCENT }, None);
        text(dc, r, state.body_font, label, ON_ACCENT, DT_CENTER);
    } else {
        if hovered {
            rounded(dc, r, s(11), BG_CARD_HOVER, None);
        }
        text(dc, r, state.body_font, label, MUTED, DT_CENTER);
    }
}

unsafe fn paint_toggle_pill(
    dc: HDC,
    state: &PanelState,
    r: RECT,
    label: &str,
    enabled: bool,
    hovered: bool,
) {
    let s = |v: i32| scale(state.dpi, v);
    let bg = if enabled {
        rgb(24, 44, 54)
    } else if hovered {
        BG_CARD_HOVER
    } else {
        BG_CARD
    };
    let rim = if enabled { ACCENT } else { BORDER };
    rounded(dc, r, s(10), bg, Some(rim));
    let dot_color = if enabled { ACCENT } else { rgb(78, 94, 106) };
    dot(dc, r.left + s(13), (r.top + r.bottom) / 2, s(4), dot_color);
    text(
        dc,
        RECT {
            left: r.left + s(24),
            right: r.right - s(8),
            ..r
        },
        state.body_font,
        label,
        if enabled { FG } else { MUTED },
        DT_LEFT,
    );
}

unsafe fn paint_action_pill(dc: HDC, state: &PanelState, r: RECT, label: &str, hovered: bool) {
    let s = |v: i32| scale(state.dpi, v);
    let bg = if hovered { BG_CARD_HOVER } else { BG_CARD };
    let rim = if hovered { ACCENT } else { BORDER };
    rounded(dc, r, s(10), bg, Some(rim));
    text(dc, r, state.body_font, label, FG, DT_CENTER);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_panel_layout_hits_all_hud_cards_and_quick_tiles() {
        let snap = PanelSnapshot {
            fullscreen: true,
            hud_mode: 1,
            muted: false,
            desktop_mouse: true,
            compact: false,
            view_only: false,
            host_screen_off: false,
            lock_on_disconnect: false,
            capture_system_keys: false,
            mic_available: true,
            mic_enabled: false,
            has_quality_submenu: true,
            status_summary: "2560x1440 · 120Hz".into(),
            custom_shortcuts: vec![stream_bar::CustomShortcut {
                id: "sc-1".into(),
                label: "Ctrl+Alt+F12".into(),
                vk: 0x7B,
                modifiers: stream_bar::MOD_CTRL | stream_bar::MOD_ALT,
            }],
        };
        let layout = PanelLayout::build(96, &snap);
        assert!(layout.width > 300 && layout.height > 360);
        for slot in &layout.slots {
            let cx = (slot.bounds.left + slot.bounds.right) / 2;
            let cy = (slot.bounds.top + slot.bounds.bottom) / 2;
            assert_eq!(layout.hit(cx, cy), Some(slot.item));
        }
        assert!(layout
            .slots
            .iter()
            .any(|slot| slot.item == PanelItem::CustomShortcut(0)));
        assert_eq!(
            PanelItem::CustomShortcut(0).to_action(),
            MenuAction {
                kind: stream_bar::SEND_CUSTOM_SHORTCUT,
                value: 0
            }
        );
        assert_eq!(
            PanelItem::HudDetailed.to_action(),
            MenuAction {
                kind: SET_HUD_MODE,
                value: 2
            }
        );
    }
}
