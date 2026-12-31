#![windows_subsystem = "windows"]

mod agent;
mod consent;
mod gdi;
mod local_service;
mod theme;

use std::mem::size_of;
use std::ptr;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC,
    DeleteObject, EndPaint, InvalidateRect, SelectObject, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::Graphics::GdiPlus::{GdiplusShutdown, GdiplusStartup, GdiplusStartupInput};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_ESCAPE, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
    GetSystemMetrics, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassExW, SetCursor,
    SetTimer, SetWindowPos, ShowWindow, TranslateMessage, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, IDC_ARROW, IDC_HAND, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_SHOW, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCHITTEST, WM_NCDESTROY,
    WM_PAINT, WM_SETCURSOR, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, SetWindowLongPtrW};

use agent::{is_administrator, machine_name, AgentController, WM_APP_CONNECTED, WM_APP_EXITED};
use consent::{show_preview_consent, ConsentWatcher};
use gdi::{to_wide, Graphics, Rect};
use theme::*;

const BASE_WIDTH: i32 = 540;
const BASE_HEIGHT: i32 = 508;
const TIMER_CONSENT_POLL: usize = 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WINDOW_STYLE: windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE =
    windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0,
    );

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionState {
    Idle,
    Connecting,
    Connected,
    Disconnected,
    Error,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonId {
    Start,
    Disconnect,
    ModalConfirm,
    ModalCancel,
}

#[derive(Clone)]
enum ModalKind {
    ConfirmExit,
    Error { title: String, message: String },
}

struct Layout {
    scale: f32,
    start_btn: Rect,
    disconnect_btn: Rect,
    modal_card: Rect,
    modal_primary_btn: Rect,
    modal_secondary_btn: Option<Rect>,
}

struct AppState {
    hwnd: HWND,
    dpi: u32,
    machine: String,
    is_admin: bool,
    conn_state: ConnectionState,
    p2p_active: bool,
    user_consented: bool,
    status_detail: String,
    agent: AgentController,
    consent_watcher: ConsentWatcher,
    modal: Option<ModalKind>,
    hovered: Option<ButtonId>,
    pressed: Option<ButtonId>,
    tracking_mouse: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct StatusChipSpec {
    label: &'static str,
    elevated_accent: bool,
}

fn resolve_status_chips(
    is_admin: bool,
    conn_state: ConnectionState,
    p2p_active: bool,
) -> (StatusChipSpec, StatusChipSpec) {
    match conn_state {
        ConnectionState::Connected if p2p_active => (
            StatusChipSpec {
                label: if is_admin { "UAC 管理员终端" } else { "标准用户终端" },
                elevated_accent: is_admin,
            },
            StatusChipSpec {
                label: "Native P2P 通道",
                elevated_accent: true,
            },
        ),
        ConnectionState::Connected => (
            StatusChipSpec {
                label: if is_admin { "回退通道 · 非提权" } else { "标准用户" },
                elevated_accent: false,
            },
            StatusChipSpec {
                label: "MeshCentral 桌面终端",
                elevated_accent: false,
            },
        ),
        ConnectionState::Connecting => (
            StatusChipSpec {
                label: if is_admin { "本机 UAC 已提权" } else { "标准用户" },
                elevated_accent: is_admin,
            },
            StatusChipSpec {
                label: "通道协商中...",
                elevated_accent: false,
            },
        ),
        ConnectionState::Idle | ConnectionState::Disconnected | ConnectionState::Error => (
            StatusChipSpec {
                label: if is_admin { "本机 UAC 已提权" } else { "标准用户" },
                elevated_accent: is_admin,
            },
            StatusChipSpec {
                label: "待建立通道",
                elevated_accent: false,
            },
        ),
    }
}

fn connected_status_detail(is_admin: bool, p2p_active: bool) -> String {
    if p2p_active {
        if is_admin {
            "Native P2P 通道已就绪，远程终端继承当前管理员权限。随时可点击下方断开。".to_string()
        } else {
            "Native P2P 通道已就绪（标准用户权限）。随时可点击下方断开。".to_string()
        }
    } else if is_admin {
        "已接入 MeshCentral 回退通道（默认非提权桌面终端）。等待 Native P2P 就绪或随时点击下方断开。".to_string()
    } else {
        "已接入 MeshCentral 回退通道（标准用户桌面终端）。随时可点击下方断开。".to_string()
    }
}

fn assist_server_display() -> String {
    std::env::var("PIULINK_ASSIST_SERVER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "piulink.atipiu.org".to_string())
}

impl AppState {
    fn new(hwnd: HWND, dpi: u32, hinstance: windows::Win32::Foundation::HINSTANCE) -> Self {
        let server = assist_server_display();
        Self {
            hwnd,
            dpi,
            machine: machine_name(),
            is_admin: is_administrator(),
            conn_state: ConnectionState::Idle,
            p2p_active: false,
            user_consented: false,
            status_detail: format!("服务器：{server}（TLS 1.3 加密通道）"),
            agent: AgentController::new(),
            consent_watcher: ConsentWatcher::new(hinstance, dpi),
            modal: None,
            hovered: None,
            pressed: None,
            tracking_mouse: false,
        }
    }

    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn layout(&self, client_w: f32, client_h: f32) -> Layout {
        let s = self.scale();
        let pad = 24.0 * s;
        let btn_h = 44.0 * s;
        let btn_gap = 12.0 * s;
        let btn_w = (client_w - pad * 2.0 - btn_gap) * 0.5;
        let btn_y = client_h - pad - btn_h;

        let modal_w = 408.0 * s;
        let modal_h = match &self.modal {
            Some(ModalKind::ConfirmExit) => 206.0 * s,
            Some(ModalKind::Error { .. }) => 196.0 * s,
            None => 200.0 * s,
        };
        let modal_x = (client_w - modal_w) * 0.5;
        let modal_y = (client_h - modal_h) * 0.5;
        let modal_card = Rect::new(modal_x, modal_y, modal_w, modal_h);

        let m_pad = 22.0 * s;
        let m_btn_h = 38.0 * s;
        let m_btn_y = modal_y + modal_h - m_pad - m_btn_h;

        let (modal_primary_btn, modal_secondary_btn) = match &self.modal {
            Some(ModalKind::ConfirmExit) => {
                let m_gap = 10.0 * s;
                let w = (modal_w - m_pad * 2.0 - m_gap) * 0.5;
                let secondary = Rect::new(modal_x + m_pad, m_btn_y, w, m_btn_h);
                let primary = Rect::new(modal_x + m_pad + w + m_gap, m_btn_y, w, m_btn_h);
                (primary, Some(secondary))
            }
            _ => {
                let w = 132.0 * s;
                let primary = Rect::new(modal_x + modal_w - m_pad - w, m_btn_y, w, m_btn_h);
                (primary, None)
            }
        };

        Layout {
            scale: s,
            start_btn: Rect::new(pad, btn_y, btn_w, btn_h),
            disconnect_btn: Rect::new(pad + btn_w + btn_gap, btn_y, btn_w, btn_h),
            modal_card,
            modal_primary_btn,
            modal_secondary_btn,
        }
    }

    fn start_enabled(&self) -> bool {
        !matches!(
            self.conn_state,
            ConnectionState::Connecting | ConnectionState::Connected
        )
    }

    fn hit_test(&self, x: f32, y: f32, layout: &Layout) -> Option<ButtonId> {
        if self.modal.is_some() {
            if layout.modal_primary_btn.contains(x, y) {
                return Some(ButtonId::ModalConfirm);
            }
            if let Some(sec) = layout.modal_secondary_btn {
                if sec.contains(x, y) {
                    return Some(ButtonId::ModalCancel);
                }
            }
            return None;
        }
        if self.start_enabled() && layout.start_btn.contains(x, y) {
            return Some(ButtonId::Start);
        }
        if layout.disconnect_btn.contains(x, y) {
            return Some(ButtonId::Disconnect);
        }
        None
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn begin_assist(&mut self) {
        if !self.start_enabled() {
            return;
        }
        let server = assist_server_display();
        self.conn_state = ConnectionState::Connecting;
        self.p2p_active = false;
        self.user_consented = true;
        self.status_detail = format!("正在初始化临时客户端并连接 {server}...");
        self.invalidate();

        if let Err(err) = self.agent.start(self.hwnd) {
            self.agent.cleanup();
            self.conn_state = ConnectionState::Error;
            self.user_consented = false;
            self.status_detail = err.clone();
            self.modal = Some(ModalKind::Error {
                title: "启动远程协助失败".to_string(),
                message: err,
            });
            self.invalidate();
        }
    }

    fn request_exit(&mut self) {
        if matches!(
            self.conn_state,
            ConnectionState::Connected | ConnectionState::Connecting
        ) {
            self.modal = Some(ModalKind::ConfirmExit);
            self.hovered = None;
            self.pressed = None;
            self.invalidate();
        } else {
            self.perform_cleanup_and_close();
        }
    }

    fn perform_cleanup_and_close(&mut self) {
        self.user_consented = false;
        self.consent_watcher.close_active();
        self.agent.cleanup();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn handle_button_click(&mut self, id: ButtonId) {
        match id {
            ButtonId::Start => self.begin_assist(),
            ButtonId::Disconnect => self.request_exit(),
            ButtonId::ModalConfirm => match &self.modal {
                Some(ModalKind::ConfirmExit) => {
                    self.modal = None;
                    self.perform_cleanup_and_close();
                }
                Some(ModalKind::Error { .. }) => {
                    self.modal = None;
                    self.invalidate();
                }
                None => {}
            },
            ButtonId::ModalCancel => {
                self.modal = None;
                self.invalidate();
            }
        }
    }

    fn paint(&self, g: &Graphics, client_w: f32, client_h: f32) {
        let layout = self.layout(client_w, client_h);
        let s = layout.scale;
        let pad = 24.0 * s;
        let content_w = client_w - pad * 2.0;

        // L0 Canvas Gradient (#16222B -> #0E151B)
        g.fill_rect_vertical_gradient(
            Rect::new(0.0, 0.0, client_w, client_h),
            COLOR_CANVAS_START,
            COLOR_CANVAS_END,
        );

        // Brand Header
        let icon_size = 42.0 * s;
        g.draw_shield_terminal_icon(
            pad,
            22.0 * s,
            icon_size,
            COLOR_ACCENT_GLACIER,
            COLOR_CARD_SURFACE,
            s,
        );
        let text_x = pad + icon_size + 14.0 * s;
        g.draw_text(
            "PiuLink 远程终端协助",
            Rect::new(text_x, 21.0 * s, content_w - icon_size - 14.0 * s, 26.0 * s),
            FONT_FAMILY,
            19.0 * s,
            true,
            COLOR_TEXT_PRIMARY,
            false,
            true,
        );
        g.draw_text(
            "独立临时协助通道 · 退出即销毁 · 不安装后台服务",
            Rect::new(text_x, 47.0 * s, content_w - icon_size - 14.0 * s, 18.0 * s),
            FONT_FAMILY,
            11.5 * s,
            false,
            COLOR_TEXT_MUTED,
            false,
            true,
        );

        // Status Card (L1 Matte Glass)
        let status_card = Rect::new(pad, 82.0 * s, content_w, 148.0 * s);
        g.draw_card_glass(
            status_card,
            RADIUS_CARD * s,
            COLOR_CARD_BG,
            COLOR_BORDER_HAIRLINE,
            COLOR_GLASS_HIGHLIGHT,
            s,
        );

        let (pill_text, pill_fg, pill_bg, pill_border) = match self.conn_state {
            ConnectionState::Idle => (
                "未连接",
                COLOR_TEXT_SECONDARY,
                COLOR_CARD_SURFACE,
                COLOR_BORDER_HAIRLINE,
            ),
            ConnectionState::Connecting => (
                "正在建立加密通道...",
                COLOR_WARN,
                COLOR_WARN_BG,
                COLOR_WARN_BORDER,
            ),
            ConnectionState::Connected => (
                "已连接 · 等待协助人员接入",
                COLOR_OK,
                COLOR_OK_BG,
                COLOR_OK_BORDER,
            ),
            ConnectionState::Disconnected => (
                "已断开",
                COLOR_DANGER,
                COLOR_DANGER_BG,
                COLOR_DANGER_BORDER,
            ),
            ConnectionState::Error => (
                "启动失败",
                COLOR_DANGER,
                COLOR_DANGER_BG,
                COLOR_DANGER_BORDER,
            ),
        };

        let pill_font_px = 12.0 * s;
        let text_w = g.measure_text_width(pill_text, FONT_FAMILY, pill_font_px, true);
        let pill_h = 26.0 * s;
        let pill_w = text_w + 34.0 * s;
        let pill_rect = Rect::new(status_card.x + 18.0 * s, status_card.y + 16.0 * s, pill_w, pill_h);
        g.fill_rounded_rect(pill_rect, pill_h * 0.5, pill_bg);
        g.stroke_rounded_rect(pill_rect, pill_h * 0.5, pill_border, 1.0);
        g.fill_circle(
            pill_rect.x + 13.0 * s,
            pill_rect.y + pill_h * 0.5,
            3.5 * s,
            pill_fg,
        );
        g.draw_text(
            pill_text,
            Rect::new(
                pill_rect.x + 21.0 * s,
                pill_rect.y,
                pill_w - 26.0 * s,
                pill_h,
            ),
            FONT_FAMILY,
            pill_font_px,
            true,
            pill_fg,
            false,
            true,
        );

        let proto_tag = "TLS 1.3 · 零驻留";
        let proto_w = g.measure_text_width(proto_tag, FONT_FAMILY, 11.0 * s, false) + 4.0 * s;
        g.draw_text(
            proto_tag,
            Rect::new(
                status_card.x + status_card.w - 18.0 * s - proto_w,
                status_card.y + 16.0 * s,
                proto_w,
                pill_h,
            ),
            FONT_FAMILY,
            11.0 * s,
            false,
            COLOR_TEXT_MUTED,
            false,
            true,
        );

        // Structured Info Chips
        let chip_y = status_card.y + 54.0 * s;
        let chip_h = 26.0 * s;
        let mut cx = status_card.x + 18.0 * s;
        let w1 = g.draw_chip(
            cx,
            chip_y,
            chip_h,
            &format!("本机：{}", self.machine),
            FONT_FAMILY,
            11.5 * s,
            COLOR_TEXT_PRIMARY,
            COLOR_CHIP_BG,
            COLOR_BORDER_HAIRLINE,
            s,
        );
        cx += w1 + 8.0 * s;
        let (priv_chip, channel_chip) =
            resolve_status_chips(self.is_admin, self.conn_state, self.p2p_active);
        let w2 = g.draw_chip(
            cx,
            chip_y,
            chip_h,
            priv_chip.label,
            FONT_FAMILY,
            11.5 * s,
            if priv_chip.elevated_accent {
                COLOR_ACCENT_GLACIER
            } else {
                COLOR_WARN
            },
            COLOR_CHIP_BG,
            COLOR_BORDER_HAIRLINE,
            s,
        );
        cx += w2 + 8.0 * s;
        g.draw_chip(
            cx,
            chip_y,
            chip_h,
            channel_chip.label,
            FONT_FAMILY,
            11.5 * s,
            if channel_chip.elevated_accent {
                COLOR_ACCENT_GLACIER
            } else {
                COLOR_TEXT_SECONDARY
            },
            COLOR_CHIP_BG,
            COLOR_BORDER_HAIRLINE,
            s,
        );

        g.draw_text(
            &self.status_detail,
            Rect::new(
                status_card.x + 18.0 * s,
                status_card.y + 92.0 * s,
                status_card.w - 36.0 * s,
                42.0 * s,
            ),
            FONT_FAMILY,
            12.0 * s,
            false,
            COLOR_TEXT_SECONDARY,
            false,
            false,
        );

        // Security Notice Card
        let notice_card = Rect::new(pad, 244.0 * s, content_w, 174.0 * s);
        g.draw_card_glass(
            notice_card,
            RADIUS_CARD * s,
            COLOR_CARD_SURFACE,
            COLOR_BORDER_HAIRLINE,
            COLOR_GLASS_HIGHLIGHT,
            s,
        );

        g.fill_circle(
            notice_card.x + 22.0 * s,
            notice_card.y + 24.0 * s,
            4.0 * s,
            COLOR_WARN,
        );
        g.draw_text(
            "安全与授权说明",
            Rect::new(
                notice_card.x + 32.0 * s,
                notice_card.y + 13.0 * s,
                160.0 * s,
                22.0 * s,
            ),
            FONT_FAMILY,
            13.5 * s,
            true,
            COLOR_TEXT_PRIMARY,
            false,
            true,
        );
        let guard_tag = if self.conn_state == ConnectionState::Connected && !self.p2p_active {
            "MeshCentral 回退"
        } else if self.is_admin {
            "管理员免二次确认"
        } else {
            "点击开始即授权"
        };
        let guard_w = g.measure_text_width(guard_tag, FONT_FAMILY, 11.0 * s, false) + 4.0 * s;
        g.draw_text(
            guard_tag,
            Rect::new(
                notice_card.x + notice_card.w - 18.0 * s - guard_w,
                notice_card.y + 14.0 * s,
                guard_w,
                20.0 * s,
            ),
            FONT_FAMILY,
            11.0 * s,
            false,
            COLOR_WARN,
            false,
            true,
        );

        let steps = [
            ("1", "远程终端（PowerShell / CMD）可查看系统数据并修改系统配置。"),
            ("2", "点击「开始远程协助」即建立加密通道并直接允许协助方接入终端，无需二次弹窗确认。"),
            ("3", "点击「立即断开并退出」或关闭窗口后，会话立即终止且不留任何驻留。"),
        ];
        let mut sy = notice_card.y + 46.0 * s;
        for (idx, desc) in steps {
            g.draw_step_badge(
                notice_card.x + 18.0 * s,
                sy + 1.0 * s,
                18.0 * s,
                idx,
                FONT_FAMILY,
                COLOR_ACCENT_GLACIER,
                COLOR_CHIP_BG,
                COLOR_BORDER_ELEVATED,
                s,
            );
            g.draw_text(
                desc,
                Rect::new(
                    notice_card.x + 44.0 * s,
                    sy,
                    notice_card.w - 62.0 * s,
                    36.0 * s,
                ),
                FONT_FAMILY,
                11.8 * s,
                false,
                COLOR_TEXT_SECONDARY,
                false,
                false,
            );
            sy += 38.0 * s;
        }

        // Subtle footer divider above action buttons
        g.draw_line(
            pad,
            layout.start_btn.y - 14.0 * s,
            client_w - pad,
            layout.start_btn.y - 14.0 * s,
            COLOR_BORDER_HAIRLINE,
            1.0,
        );

        // Primary Glacier Accent Button
        let start_bg = if !self.start_enabled() {
            COLOR_BTN_DISABLED_BG
        } else if self.pressed == Some(ButtonId::Start) {
            COLOR_ACCENT_GLACIER_PRESSED
        } else if self.hovered == Some(ButtonId::Start) {
            COLOR_ACCENT_GLACIER_HOVER
        } else {
            COLOR_ACCENT_GLACIER
        };
        let start_fg = if self.start_enabled() {
            COLOR_ON_ACCENT
        } else {
            COLOR_BTN_DISABLED_TEXT
        };
        g.fill_rounded_rect(layout.start_btn, RADIUS_BUTTON * s, start_bg);
        if !self.start_enabled() {
            g.stroke_rounded_rect(layout.start_btn, RADIUS_BUTTON * s, COLOR_BORDER_HAIRLINE, 1.0);
        }
        g.draw_text(
            "开始远程协助",
            layout.start_btn,
            FONT_FAMILY,
            13.5 * s,
            true,
            start_fg,
            true,
            true,
        );

        // Secondary / Danger Button
        let is_active = matches!(
            self.conn_state,
            ConnectionState::Connected | ConnectionState::Connecting
        );
        let (disc_bg, disc_border, disc_fg) = if is_active {
            let bg = if self.pressed == Some(ButtonId::Disconnect) {
                COLOR_DANGER_PRESSED
            } else if self.hovered == Some(ButtonId::Disconnect) {
                COLOR_DANGER_HOVER
            } else {
                COLOR_DANGER_BG
            };
            (bg, COLOR_DANGER, COLOR_DANGER)
        } else {
            let bg = if self.pressed == Some(ButtonId::Disconnect) {
                COLOR_BTN_SECONDARY_PRESSED
            } else if self.hovered == Some(ButtonId::Disconnect) {
                COLOR_BTN_SECONDARY_HOVER
            } else {
                COLOR_BTN_SECONDARY_BG
            };
            (bg, COLOR_BORDER_HAIRLINE, COLOR_TEXT_PRIMARY)
        };
        g.fill_rounded_rect(layout.disconnect_btn, RADIUS_BUTTON * s, disc_bg);
        g.stroke_rounded_rect(layout.disconnect_btn, RADIUS_BUTTON * s, disc_border, 1.0);
        g.draw_text(
            "立即断开并退出",
            layout.disconnect_btn,
            FONT_FAMILY,
            13.5 * s,
            true,
            disc_fg,
            true,
            true,
        );

        // Custom PiuLink-styled Modal Overlay
        if let Some(modal) = &self.modal {
            g.fill_rect_solid(Rect::new(0.0, 0.0, client_w, client_h), COLOR_MODAL_BACKDROP);

            let mc = layout.modal_card;
            g.fill_rounded_rect(mc, RADIUS_MODAL * s, COLOR_CARD_SURFACE);
            g.stroke_rounded_rect(mc, RADIUS_MODAL * s, COLOR_BORDER_ELEVATED, 1.2 * s.max(1.0));

            let m_pad = 22.0 * s;
            let (title, body, primary_label, is_danger) = match modal {
                ModalKind::ConfirmExit => (
                    "确认断开远程协助？",
                    "当前协助通道仍处于活动状态。\n退出后将立即终止临时通道并清理所有临时文件，不留任何后台驻留。",
                    "确认断开并退出",
                    true,
                ),
                ModalKind::Error { title, message } => {
                    (title.as_str(), message.as_str(), "我知道了", false)
                }
            };

            let badge_color = if is_danger { COLOR_DANGER } else { COLOR_WARN };
            g.fill_circle(mc.x + m_pad + 5.0 * s, mc.y + m_pad + 11.0 * s, 4.5 * s, badge_color);
            g.draw_text(
                title,
                Rect::new(
                    mc.x + m_pad + 16.0 * s,
                    mc.y + m_pad,
                    mc.w - m_pad * 2.0 - 16.0 * s,
                    24.0 * s,
                ),
                FONT_FAMILY,
                15.0 * s,
                true,
                COLOR_TEXT_PRIMARY,
                false,
                true,
            );

            g.draw_text(
                body,
                Rect::new(
                    mc.x + m_pad,
                    mc.y + m_pad + 34.0 * s,
                    mc.w - m_pad * 2.0,
                    82.0 * s,
                ),
                FONT_FAMILY,
                12.5 * s,
                false,
                COLOR_TEXT_SECONDARY,
                false,
                false,
            );

            if let Some(sec_rect) = layout.modal_secondary_btn {
                let sec_bg = if self.pressed == Some(ButtonId::ModalCancel) {
                    COLOR_BTN_SECONDARY_PRESSED
                } else if self.hovered == Some(ButtonId::ModalCancel) {
                    COLOR_BTN_SECONDARY_HOVER
                } else {
                    COLOR_CARD_BG
                };
                g.fill_rounded_rect(sec_rect, RADIUS_BUTTON * s, sec_bg);
                g.stroke_rounded_rect(sec_rect, RADIUS_BUTTON * s, COLOR_BORDER_HAIRLINE, 1.0);
                g.draw_text(
                    "继续保持",
                    sec_rect,
                    FONT_FAMILY,
                    13.0 * s,
                    true,
                    COLOR_TEXT_PRIMARY,
                    true,
                    true,
                );
            }

            let pri_rect = layout.modal_primary_btn;
            let (pri_bg, pri_border, pri_fg) = if is_danger {
                let bg = if self.pressed == Some(ButtonId::ModalConfirm) {
                    COLOR_DANGER_PRESSED
                } else if self.hovered == Some(ButtonId::ModalConfirm) {
                    COLOR_DANGER_HOVER
                } else {
                    COLOR_DANGER_BG
                };
                (bg, COLOR_DANGER, COLOR_DANGER)
            } else {
                let bg = if self.pressed == Some(ButtonId::ModalConfirm) {
                    COLOR_ACCENT_GLACIER_PRESSED
                } else if self.hovered == Some(ButtonId::ModalConfirm) {
                    COLOR_ACCENT_GLACIER_HOVER
                } else {
                    COLOR_ACCENT_GLACIER
                };
                (bg, COLOR_ACCENT_GLACIER, COLOR_ON_ACCENT)
            };
            g.fill_rounded_rect(pri_rect, RADIUS_BUTTON * s, pri_bg);
            g.stroke_rounded_rect(pri_rect, RADIUS_BUTTON * s, pri_border, 1.0);
            g.draw_text(
                primary_label,
                pri_rect,
                FONT_FAMILY,
                13.0 * s,
                true,
                pri_fg,
                true,
                true,
            );
        }
    }
}

fn enable_immersive_dark_mode(hwnd: HWND) {
    let dark: i32 = 1;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            size_of::<i32>() as u32,
        );
    }
}

fn client_rect_size(hwnd: HWND) -> (i32, i32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1))
}

fn lparam_xy(lparam: LPARAM) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x, y)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        let state_ptr = cs.lpCreateParams as *mut AppState;
        if !state_ptr.is_null() {
            (*state_ptr).hwnd = hwnd;
            (*state_ptr).dpi = GetDpiForWindow(hwnd).max(96);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        }
        enable_immersive_dark_mode(hwnd);
        let _ = SetTimer(Some(hwnd), TIMER_CONSENT_POLL, 25, None);
        return LRESULT(0);
    }

    let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut AppState;
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state = &mut *state_ptr;

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let (cw, ch) = client_rect_size(hwnd);
            let mem_dc = CreateCompatibleDC(Some(hdc));
            let bmp = CreateCompatibleBitmap(hdc, cw, ch);
            let old_bmp = SelectObject(mem_dc, bmp.into());

            if let Some(g) = Graphics::from_hdc(mem_dc) {
                state.paint(&g, cw as f32, ch as f32);
            }

            let _ = BitBlt(hdc, 0, 0, cw, ch, Some(mem_dc), 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            state.dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let suggested = &*(lparam.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                suggested.left,
                suggested.top,
                suggested.right - suggested.left,
                suggested.bottom - suggested.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            state.invalidate();
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !state.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if TrackMouseEvent(&mut tme).is_ok() {
                    state.tracking_mouse = true;
                }
            }
            let (cw, ch) = client_rect_size(hwnd);
            let layout = state.layout(cw as f32, ch as f32);
            let (mx, my) = lparam_xy(lparam);
            let hit = state.hit_test(mx, my, &layout);
            if hit != state.hovered {
                state.hovered = hit;
                state.invalidate();
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            if state.hovered.is_some() || state.pressed.is_some() {
                state.hovered = None;
                state.pressed = None;
                state.invalidate();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hit_client = (lparam.0 & 0xFFFF) as u32 == 1; // HTCLIENT
            if hit_client && state.hovered.is_some() {
                if let Ok(cursor) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(Some(cursor));
                    return LRESULT(1);
                }
            } else if hit_client {
                if let Ok(cursor) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(Some(cursor));
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_LBUTTONDOWN => {
            let (cw, ch) = client_rect_size(hwnd);
            let layout = state.layout(cw as f32, ch as f32);
            let (mx, my) = lparam_xy(lparam);
            state.pressed = state.hit_test(mx, my, &layout);
            state.invalidate();
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let (cw, ch) = client_rect_size(hwnd);
            let layout = state.layout(cw as f32, ch as f32);
            let (mx, my) = lparam_xy(lparam);
            let released = state.hit_test(mx, my, &layout);
            let was_pressed = state.pressed.take();
            state.invalidate();
            if let (Some(p), Some(r)) = (was_pressed, released) {
                if p == r {
                    state.handle_button_click(r);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if state.modal.is_some() {
                if vk == VK_ESCAPE.0 {
                    state.handle_button_click(ButtonId::ModalCancel);
                } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
                    state.handle_button_click(ButtonId::ModalConfirm);
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 && state.start_enabled() {
                state.begin_assist();
            } else if vk == VK_ESCAPE.0 {
                state.request_exit();
            }
            LRESULT(0)
        }
        WM_APP_CONNECTED => {
            let gen = wparam.0 as u64;
            if gen == state.agent.current_generation()
                && state.conn_state == ConnectionState::Connecting
            {
                state.conn_state = ConnectionState::Connected;
                state.p2p_active = state.agent.is_p2p_active();
                state.status_detail = connected_status_detail(state.is_admin, state.p2p_active);
                state.invalidate();
            }
            LRESULT(0)
        }
        WM_APP_EXITED => {
            let gen = wparam.0 as u64;
            if gen == state.agent.current_generation() {
                let exit_code = lparam.0 as i32;
                state.agent.cleanup();
                state.conn_state = ConnectionState::Disconnected;
                state.p2p_active = false;
                state.user_consented = false;
                state.status_detail = if exit_code == 0 {
                    "协助通道已关闭，未保留任何后台驻留。".to_string()
                } else {
                    format!("底层通道已退出（退出码：{exit_code}），未保留任何后台驻留。")
                };
                state.invalidate();
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_CONSENT_POLL {
                let current_p2p = state.agent.is_p2p_active();
                if current_p2p != state.p2p_active {
                    state.p2p_active = current_p2p;
                    if state.conn_state == ConnectionState::Connected {
                        state.status_detail =
                            connected_status_detail(state.is_admin, state.p2p_active);
                    }
                    state.invalidate();
                }
                let auto_allow = state.user_consented
                    && matches!(
                        state.conn_state,
                        ConnectionState::Connecting | ConnectionState::Connected
                    );
                state.consent_watcher.poll(state.agent.child_pid(), auto_allow);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            state.request_exit();
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), TIMER_CONSENT_POLL);
            state.consent_watcher.close_active();
            state.agent.cleanup();
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(state_ptr));
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_NCHITTEST => DefWindowProcW(hwnd, msg, wparam, lparam),
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mut gdiplus_token: usize = 0;
    let startup_input = GdiplusStartupInput {
        GdiplusVersion: 1,
        ..Default::default()
    };
    unsafe {
        let _ = GdiplusStartup(&mut gdiplus_token, &startup_input, ptr::null_mut());
    }

    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let class_name = to_wide("PiuLinkRemoteAssistWindow");
    let title = to_wide("PiuLink 远程终端协助");

    let bg_brush = unsafe { CreateSolidBrush(COLORREF(0x001B150E)) }; // #0E151B in BGR
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinstance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        hbrBackground: bg_brush,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
    }

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };

    // Estimate 96 DPI first, then adjust after window creation for exact monitor DPI.
    let mut wr = RECT {
        left: 0,
        top: 0,
        right: BASE_WIDTH,
        bottom: BASE_HEIGHT,
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut wr, WINDOW_STYLE, false, Default::default(), 96);
    }
    let win_w = wr.right - wr.left;
    let win_h = wr.bottom - wr.top;
    let pos_x = (screen_w - win_w) / 2;
    let pos_y = (screen_h - win_h) / 2;

    let mut state = Box::new(AppState::new(HWND::default(), 96, hinstance.into()));
    let args: Vec<String> = std::env::args().collect();
    let preview_main = args.iter().any(|a| a == "--preview");
    let preview_consent = args.iter().any(|a| a == "--preview-consent");
    if preview_main {
        state.conn_state = ConnectionState::Connected;
        state.status_detail = "通道已就绪。协助方请求终端时将弹出 Rust 中文授权确认窗口。".to_string();
    }
    let state_ptr = Box::into_raw(state);

    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE,
            pos_x,
            pos_y,
            win_w,
            win_h,
            None,
            None,
            Some(hinstance.into()),
            Some(state_ptr as *const _),
        )
    };

    if let Ok(hwnd) = hwnd {
        let actual_dpi = unsafe { GetDpiForWindow(hwnd).max(96) };
        if actual_dpi != 96 {
            let scaled_w = (BASE_WIDTH as f32 * actual_dpi as f32 / 96.0).round() as i32;
            let scaled_h = (BASE_HEIGHT as f32 * actual_dpi as f32 / 96.0).round() as i32;
            let mut r = RECT {
                left: 0,
                top: 0,
                right: scaled_w,
                bottom: scaled_h,
            };
            unsafe {
                let _ = AdjustWindowRectExForDpi(
                    &mut r,
                    WINDOW_STYLE,
                    false,
                    Default::default(),
                    actual_dpi,
                );
                let w = r.right - r.left;
                let h = r.bottom - r.top;
                let x = (screen_w - w) / 2;
                let y = (screen_h - h) / 2;
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        if preview_consent {
            let _ = show_preview_consent(hinstance.into(), actual_dpi);
        }

        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).into() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe {
        let _ = DeleteObject(bg_brush.into());
        if gdiplus_token != 0 {
            GdiplusShutdown(gdiplus_token);
        }
    }
}

use windows::Win32::UI::WindowsAndMessaging::GetMessageW;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meshcentral_fallback_never_claims_uac_elevated_terminal() {
        let (priv_chip, channel_chip) =
            resolve_status_chips(true, ConnectionState::Connected, false);
        assert_eq!(priv_chip.label, "回退通道 · 非提权");
        assert!(!priv_chip.elevated_accent);
        assert_eq!(channel_chip.label, "MeshCentral 桌面终端");
        assert!(!channel_chip.elevated_accent);
        let detail = connected_status_detail(true, false);
        assert!(detail.contains("MeshCentral"));
        assert!(detail.contains("非提权"));
    }

    #[test]
    fn native_p2p_reflects_actual_admin_or_standard_privilege() {
        let (admin_priv, admin_chan) =
            resolve_status_chips(true, ConnectionState::Connected, true);
        assert_eq!(admin_priv.label, "UAC 管理员终端");
        assert!(admin_priv.elevated_accent);
        assert_eq!(admin_chan.label, "Native P2P 通道");
        assert!(admin_chan.elevated_accent);

        let (std_priv, std_chan) =
            resolve_status_chips(false, ConnectionState::Connected, true);
        assert_eq!(std_priv.label, "标准用户终端");
        assert!(!std_priv.elevated_accent);
        assert_eq!(std_chan.label, "Native P2P 通道");
        assert!(std_chan.elevated_accent);
    }
}
