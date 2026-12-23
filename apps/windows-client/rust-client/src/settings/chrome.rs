use super::dialog::Dialog;
use super::system::wide;
use super::{access, routes, ssh, update};
use crate::window_style::{self as style, Bounds};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};

pub(super) const WORKER_COMPLETE: u32 = WM_APP + 21;
pub(super) const WIDTH: i32 = 752;
pub(super) const HEIGHT: i32 = 580;
pub(super) const RAIL_WIDTH: i32 = 196;
pub(super) const ACCESS_TAB: u16 = 500;
pub(super) const APPEARANCE_TAB: u16 = 501;
pub(super) const UPDATE_TAB: u16 = 502;
pub(super) const DIAGNOSTIC_TAB: u16 = 503;
pub(super) const GUIDE_TAB: u16 = 504;
pub(super) const CLOSE: u16 = 505;
pub(super) const THEME: u16 = 506;
pub(super) const LAYOUT: u16 = 507;
pub(super) const APPLY_APPEARANCE: u16 = 508;
pub(super) const HOST_LANGUAGE: u16 = 509;
pub(super) const UPDATE: u16 = 510;
pub(super) const UPDATE_RESET: u16 = 511;
pub(super) const PACKAGE_MANAGER: u16 = 512;
pub(super) const UNINSTALL_PACKAGE: u16 = 513;
pub(super) const RELOAD_LOG: u16 = 520;
pub(super) const COPY_LOG: u16 = 521;
pub(super) const OPEN_LOGS: u16 = 522;
pub(super) const CLEAR_LOG: u16 = 523;
pub(super) const UPLOAD: u16 = 524;
pub(super) const REPO: u16 = 530;
pub(super) const SUPPORT: u16 = 531;
pub(super) const SET_HOST_LANGUAGE: u16 = 532;
pub(super) const ACCESS_REFRESH: u16 = 540;
pub(super) const ACCESS_INVITE: u16 = 541;
pub(super) const ACCESS_STOP: u16 = 542;
pub(super) const ACCESS_APPROVE: u16 = 544;
pub(super) const ACCESS_INFO: u16 = 547;
pub(super) const ACCESS_QR: u16 = 548;
pub(super) const ACCESS_BACK: u16 = 549;
pub(super) const ACCESS_QR_COPY: u16 = 550;
pub(super) const STATUS: u16 = 552;
pub(super) const ACCESS_TIMER: usize = 1;
pub(super) const RAIL_ANIM_TIMER: usize = 3;

pub(super) enum Context {
    Settings,
    Routes(routes::Panel),
    Ssh(Box<ssh::Panel>),
}

#[repr(C)]
pub(super) struct WindowState {
    pub(super) dialog: RefCell<Dialog>,
    pub(super) chrome: Rc<RefCell<SharedChrome>>,
}

#[derive(Clone, Copy)]
pub(super) struct ChromeMeta {
    pub(super) hwnd: HWND,
    pub(super) y: i32,
    pub(super) muted: bool,
    pub(super) in_field: bool,
}

pub(super) struct SharedChrome {
    pub(super) palette: Palette,
    pub(super) heading: HWND,
    pub(super) status: HWND,
    pub(super) has_sidebar: bool,
    pub(super) is_qr_page: bool,
    pub(super) controls: Vec<ChromeMeta>,
}

impl SharedChrome {
    pub(super) unsafe fn control_color(&self, message: u32, dc: HDC, child: HWND) -> HBRUSH {
        let meta = self.controls.iter().find(|c| c.hwnd == child).copied();
        if meta.is_some_and(|m| m.in_field)
            || matches!(message, WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX)
        {
            SetTextColor(dc, self.palette.text);
            SetBkColor(dc, self.palette.colors.rail_light);
            return self.palette.field_brush;
        }
        let on_canvas = child == self.heading
            || child == self.status
            || (!self.has_sidebar && !self.is_qr_page && meta.is_some_and(|c| c.y < 102));
        let muted = meta.is_some_and(|c| c.muted);
        SetTextColor(
            dc,
            if muted {
                self.palette.colors.muted
            } else {
                self.palette.text
            },
        );
        SetBkColor(
            dc,
            if on_canvas {
                self.palette.background
            } else {
                self.palette.card
            },
        );
        if message == WM_CTLCOLORSTATIC {
            SetBkMode(dc, TRANSPARENT as i32);
        }
        if on_canvas {
            self.palette.background_brush
        } else {
            self.palette.card_brush
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    Appearance,
    Update,
    Diagnostics,
    Guide,
    Access,
    AuthorizedDevices,
    InviteCode,
    Routes,
    Ssh,
    SshTerminal,
    SshFiles,
}

pub(super) struct Control {
    pub(super) hwnd: HWND,
    pub(super) id: u16,
    pub(super) bounds: Bounds,
    pub(super) capsule: Option<(Bounds, bool)>,
    pub(super) font: Typography,
    pub(super) page: Option<Page>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Typography {
    Body,
    Section,
    Emphasis,
    SmallMuted,
    Title,
    Mono,
}

pub(super) struct Palette {
    pub(super) colors: style::Colors,
    pub(super) background: u32,
    pub(super) text: u32,
    pub(super) card: u32,
    pub(super) border: u32,
    pub(super) background_brush: HBRUSH,
    pub(super) card_brush: HBRUSH,
    pub(super) rail_brush: HBRUSH,
    pub(super) field_brush: HBRUSH,
}

impl Palette {
    pub(super) unsafe fn new(dark: bool) -> Self {
        let colors = style::Colors::load(dark);
        let (background, text, card, border) =
            (colors.canvas, colors.ink, colors.card, colors.border);
        Self {
            colors,
            background,
            text,
            card,
            border,
            background_brush: CreateSolidBrush(background),
            card_brush: CreateSolidBrush(card),
            rail_brush: CreateSolidBrush(colors.rail),
            field_brush: CreateSolidBrush(colors.rail_light),
        }
    }
}

impl Drop for Palette {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.background_brush);
            DeleteObject(self.card_brush);
            DeleteObject(self.rail_brush);
            DeleteObject(self.field_brush);
        }
    }
}

pub(super) enum Work {
    Checked(Option<update::Release>),
    Downloaded(update::Prepared),
    Verified(PathBuf, std::fs::File),
    Logs(String),
    Uploaded(String),
    AccessUpdated(access::State, AccessReply),
    AuthorizedDevices(Vec<access::AuthorizedDevice>, Option<access::DeviceOutcome>),
    Languages(Option<access::Languages>, bool),
    Routes(routes::Outcome),
    SshPublicKey(String),
}

#[derive(Clone, Copy)]
pub(super) enum AccessReply {
    Quiet,
    Refreshed,
    Enabled,
    Disabled,
    Approved,
}

pub(super) enum UpdateStage {
    Ready,
    Available(update::Release),
    Downloaded(update::Prepared),
}

pub(super) fn tab_target_y(page: Page) -> f32 {
    let idx = match page {
        Page::Appearance => 0,
        Page::Access | Page::AuthorizedDevices => 1,
        Page::Update => 2,
        Page::Diagnostics => 3,
        Page::Guide => 4,
        _ => 0,
    };
    (72 + idx * 43) as f32
}


pub(super) unsafe fn set_text(child: HWND, value: &str) {
    SetWindowTextW(child, wide(value).as_ptr());
}

pub(super) unsafe fn get_text(child: HWND) -> String {
    let mut value = [0; 501];
    let length = GetWindowTextW(child, value.as_mut_ptr(), value.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&value[..length])
}

pub(super) unsafe fn get_text_large(child: HWND) -> String {
    let length = GetWindowTextLengthW(child);
    if length <= 0 {
        return String::new();
    }
    let mut value = vec![0u16; length as usize + 1];
    let copied = GetWindowTextW(child, value.as_mut_ptr(), value.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&value[..copied])
}

pub(super) unsafe fn confirm(owner: HWND, message: &str, title: &str) -> bool {
    crate::auth_dialog::confirm_connection(owner, title, message, "确定")
}
