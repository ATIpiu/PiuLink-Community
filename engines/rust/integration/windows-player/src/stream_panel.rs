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
            MonitorFromPoint, MonitorFromWindow, SelectObject, DT_CENTER, DT_LEFT, DT_RIGHT, HDC,
            HFONT, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, SRCCOPY,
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
#[allow(dead_code)]
pub const OPEN_LEGACY_QUALITY_MENU: i32 = 20;
pub const SET_MOUSE_MODE: i32 = 21;
pub const SET_VIDEO_CODEC: i32 = 22;

pub const CODEC_H264: u8 = 0;
pub const CODEC_HEVC: u8 = 1;
pub const CODEC_AV1: u8 = 2;

pub fn codec_label(code: u8) -> &'static str {
    match code {
        CODEC_HEVC => "HEVC",
        CODEC_AV1 => "AV1",
        _ => "H.264",
    }
}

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
    pub borderless_window: bool,
    pub zoom_percent: u16,
    pub remote_scale_percent: u16,
    pub hud_mode: u8, // 0=Off, 1=Simple, 2=Detailed
    pub muted: bool,
    pub desktop_mouse: bool,
    pub local_cursor_hidden: bool,
    pub compact: bool,
    pub view_only: bool,
    pub host_screen_off: bool,
    pub lock_on_disconnect: bool,
    pub auto_fit_display: bool,
    pub capture_system_keys: bool,
    pub mic_available: bool,
    pub mic_enabled: bool,
    pub has_quality_submenu: bool,
    pub is_macos_host: bool,
    pub live_display: bool,
    pub ceiling_kbps: i32,
    pub requested_kbps: i32,
    pub auto_active: bool,
    pub active_codec: u8, // 0=H.264, 1=HEVC, 2=AV1
    pub hevc_supported: bool,
    pub av1_supported: bool,
    pub can_switch_codec: bool,
    pub display_status: i32,
    pub display_items: Vec<stream_bar::DisplayItem>,
    pub status_summary: String,
    pub custom_shortcuts: Vec<stream_bar::CustomShortcut>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelView {
    Main,
    Quality,
}

const CUSTOM_SHORTCUTS_PER_PAGE: usize = 12;
const DESKTOP_MODES_PER_PAGE: usize = 12;
const CAPTURE_DISPLAYS_PER_PAGE: usize = 6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PanelPages {
    pub custom: usize,
    pub desktop: usize,
    pub capture: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelItem {
    Fullscreen,
    BorderlessWindow,
    Mute,
    PrivacyScreen,
    Compact,
    HudOff,
    HudSimple,
    HudDetailed,
    MouseDesktop,
    MouseLocked,
    LocalCursor,
    Shortcut(usize),
    CustomShortcut(usize),
    CustomShortcutPage(i32),
    ViewOnly,
    LockOnDisconnect,
    AutoFitDisplay,
    SystemKeys,
    Microphone,
    FileTransfer,
    UnlockScreen,
    QualityMenu,
    BackToMain,
    DisplayToken(i32),
    DesktopModePage(i32),
    CaptureDisplayPage(i32),
    SizeEdge(i32),
    FrameRate(i32),
    BitrateChoice(i32),
    VideoCodec(u8),
    ViewportZoom(u16),
    RemoteScale(u16),
    RefreshDisplays,
    Minimize,
    Disconnect,
}

impl PanelItem {
    pub fn to_action(self) -> MenuAction {
        match self {
            Self::Fullscreen => MenuAction { kind: 1, value: 0 },
            Self::BorderlessWindow => MenuAction {
                kind: stream_bar::TOGGLE_BORDERLESS_WINDOW,
                value: 0,
            },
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
            Self::LocalCursor => MenuAction { kind: 5, value: 0 },
            Self::Shortcut(idx) => MenuAction {
                kind: stream_bar::SEND_SHORTCUT_PRESET,
                value: idx as i32,
            },
            Self::CustomShortcut(idx) => MenuAction {
                kind: stream_bar::SEND_CUSTOM_SHORTCUT,
                value: idx as i32,
            },
            Self::CustomShortcutPage(_)
            | Self::DesktopModePage(_)
            | Self::CaptureDisplayPage(_) => MenuAction::default(),
            Self::ViewOnly => MenuAction {
                kind: stream_bar::TOGGLE_VIEW_ONLY,
                value: 0,
            },
            Self::LockOnDisconnect => MenuAction {
                kind: stream_bar::TOGGLE_LOCK_ON_DISCONNECT,
                value: 0,
            },
            Self::AutoFitDisplay => MenuAction {
                kind: stream_bar::TOGGLE_AUTO_FIT_DISPLAY,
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
            Self::UnlockScreen => MenuAction {
                kind: stream_bar::OPEN_UNLOCK_SCREEN,
                value: 0,
            },
            Self::QualityMenu => MenuAction {
                kind: OPEN_LEGACY_QUALITY_MENU,
                value: 0,
            },
            Self::BackToMain => MenuAction::default(),
            Self::DisplayToken(token) => MenuAction {
                kind: stream_bar::DISPLAY_MODE,
                value: token,
            },
            Self::SizeEdge(edge) => MenuAction {
                kind: stream_bar::DISPLAY_MODE,
                value: -edge,
            },
            Self::FrameRate(fps) => MenuAction {
                kind: stream_bar::DISPLAY_MODE,
                value: fps,
            },
            Self::BitrateChoice(kbps) => MenuAction {
                kind: stream_bar::BITRATE,
                value: kbps,
            },
            Self::VideoCodec(code) => MenuAction {
                kind: SET_VIDEO_CODEC,
                value: i32::from(code),
            },
            Self::ViewportZoom(percent) => MenuAction {
                kind: stream_bar::SET_VIEWPORT_ZOOM,
                value: i32::from(percent),
            },
            Self::RemoteScale(percent) => MenuAction {
                kind: stream_bar::SET_REMOTE_SCALE,
                value: i32::from(percent),
            },
            Self::RefreshDisplays => MenuAction {
                kind: stream_bar::DISPLAY_MODE,
                value: stream_bar::REFRESH_DISPLAY_MENU,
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
    pub view: PanelView,
    pub width: i32,
    pub height: i32,
    /// Top Y coordinate of the pinned footer band in `PanelView::Main` (or `height` when none).
    pub footer_top: i32,
    header_rect: RECT,
    hud_label_rect: RECT,
    hud_hint_rect: RECT,
    mouse_track_rect: RECT,
    mouse_hint_rect: RECT,
    shortcut_label_rect: RECT,
    section_labels: Vec<(RECT, String)>,
    /// Bold group headings (画面与画质 / 鼠标与键盘 / 会话工具 / 性能浮层) in `PanelView::Main`.
    group_labels: Vec<(RECT, String)>,
    page_indicators: Vec<(RECT, String)>,
    slots: Vec<HitSlot>,
}

/// Label-left chip row geometry used by the grouped main panel (`分辨率  [720p][1080p]…`).
#[derive(Clone, Copy)]
struct ChipRowMetrics {
    pad: i32,
    inner_w: i32,
    label_w: i32,
    gap: i32,
    height: i32,
}

impl ChipRowMetrics {
    fn push(
        &self,
        slots: &mut Vec<HitSlot>,
        labels: &mut Vec<(RECT, String)>,
        y: i32,
        label: &str,
        items: &[PanelItem],
    ) -> i32 {
        if items.is_empty() {
            return y;
        }
        labels.push((rect(self.pad, y, self.label_w, self.height), label.to_string()));
        let x0 = self.pad + self.label_w;
        let avail = self.inner_w - self.label_w;
        let n = items.len() as i32;
        let w = (avail - self.gap * (n - 1)) / n;
        for (idx, item) in items.iter().enumerate() {
            slots.push(HitSlot {
                item: *item,
                bounds: rect(x0 + idx as i32 * (w + self.gap), y, w, self.height),
            });
        }
        y + self.height + self.height / 4
    }
}

impl PanelLayout {
    pub fn build(dpi: i32, snap: &PanelSnapshot) -> Self {
        Self::build_for_view_paged(dpi, snap, PanelView::Main, PanelPages::default())
    }

    #[allow(dead_code)]
    pub fn build_for_view(dpi: i32, snap: &PanelSnapshot, view: PanelView) -> Self {
        Self::build_for_view_paged(dpi, snap, view, PanelPages::default())
    }

    pub fn is_item_disabled(snap: &PanelSnapshot, item: PanelItem) -> bool {
        if let PanelItem::VideoCodec(code) = item {
            let supported = match code {
                CODEC_HEVC => snap.hevc_supported,
                CODEC_AV1 => snap.av1_supported,
                _ => true,
            };
            return !snap.can_switch_codec || !supported;
        }
        snap.display_status == stream_bar::DISPLAY_PENDING
            && matches!(
                item,
                PanelItem::DisplayToken(_)
                    | PanelItem::SizeEdge(_)
                    | PanelItem::FrameRate(_)
                    | PanelItem::RefreshDisplays
            )
    }

    pub fn build_for_view_paged(
        dpi: i32,
        snap: &PanelSnapshot,
        view: PanelView,
        pages: PanelPages,
    ) -> Self {
        if view == PanelView::Quality {
            return Self::build_quality(dpi, snap, pages);
        }
        let s = |v: i32| scale(dpi, v);
        let pad = s(12);
        let width = s(388);
        let inner_w = width - pad * 2;
        let mut y = s(10);
        let mut slots = Vec::with_capacity(40);
        let mut page_indicators = Vec::new();
        let mut section_labels = Vec::new();
        let mut group_labels = Vec::new();
        let group_h = s(18);
        let row = ChipRowMetrics {
            pad,
            inner_w,
            label_w: s(58),
            gap: s(5),
            height: s(24),
        };

        // Header
        let header_rect = rect(pad, y, inner_w, s(24));
        y += s(30);

        // Everyday actions: 4 quick tiles (always at the top, one click away)
        let q_gap = s(8);
        let q_w = (inner_w - q_gap * 3) / 4;
        let q_h = s(46);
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
        y += q_h + s(12);

        // Group 1: 画面与画质 (label-left chip rows, most frequently tuned first)
        group_labels.push((rect(pad, y, inner_w, group_h), "画面与画质".to_string()));
        if snap.has_quality_submenu {
            let more_w = s(112);
            slots.push(HitSlot {
                item: PanelItem::QualityMenu,
                bounds: rect(pad + inner_w - more_w, y - s(2), more_w, group_h + s(4)),
            });
        }
        y += group_h + s(6);
        if snap.has_quality_submenu && snap.live_display {
            const QUICK_EDGES: [i32; 5] = [1280, 1920, 2560, 3840, 5120];
            let items: Vec<PanelItem> = QUICK_EDGES
                .iter()
                .map(|edge| {
                    let prefix = format!("{edge} ");
                    snap.display_items
                        .iter()
                        .find(|d| d.desktop && d.title.starts_with(&prefix))
                        .map(|d| PanelItem::DisplayToken(d.token))
                        .unwrap_or(PanelItem::SizeEdge(*edge))
                })
                .collect();
            y = row.push(&mut slots, &mut section_labels, y, "分辨率", &items);
            const QUICK_FPS: [i32; 6] = [30, 60, 90, 120, 144, 165];
            let items: Vec<PanelItem> = QUICK_FPS.iter().map(|f| PanelItem::FrameRate(*f)).collect();
            y = row.push(&mut slots, &mut section_labels, y, "帧率", &items);
        }
        if snap.has_quality_submenu && snap.ceiling_kbps > 0 {
            let mut items = vec![PanelItem::BitrateChoice(0)];
            for &r in &[15000, 35000, 50000, 100000] {
                if r <= snap.ceiling_kbps {
                    items.push(PanelItem::BitrateChoice(r));
                }
            }
            y = row.push(&mut slots, &mut section_labels, y, "码率上限", &items);
        }
        if snap.can_switch_codec {
            let items = [
                PanelItem::VideoCodec(CODEC_H264),
                PanelItem::VideoCodec(CODEC_HEVC),
                PanelItem::VideoCodec(CODEC_AV1),
            ];
            y = row.push(&mut slots, &mut section_labels, y, "编码", &items);
        }
        if snap.is_macos_host && snap.live_display {
            let items: Vec<PanelItem> = stream_bar::REMOTE_SCALE_LEVELS
                .iter()
                .map(|pct| PanelItem::RemoteScale(*pct))
                .collect();
            y = row.push(&mut slots, &mut section_labels, y, "Mac 缩放", &items);
        }
        {
            let items: Vec<PanelItem> = stream_bar::VIEWPORT_ZOOM_LEVELS
                .iter()
                .map(|pct| PanelItem::ViewportZoom(*pct))
                .collect();
            y = row.push(&mut slots, &mut section_labels, y, "本地放大", &items);
        }
        y += s(8);

        // Group 2: 鼠标与键盘 (mouse mode + shortcut keycaps)
        group_labels.push((rect(pad, y, inner_w, group_h), "鼠标与键盘".to_string()));
        y += group_h + s(6);
        let m_h = s(28);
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
        y += m_h + s(3);
        let mouse_hint_rect = rect(pad, y, inner_w, s(16));
        y += s(20);

        let shortcut_label_rect = rect(pad, y, inner_w, s(16));
        y += s(18);
        let k_gap = s(5);
        let k_w = (inner_w - k_gap * 2) / 3;
        let k_h = s(25);
        let preset_count = if snap.is_macos_host {
            stream_bar::MACOS_BUILTIN_SHORTCUTS.len()
        } else {
            stream_bar::BUILTIN_SHORTCUTS.len()
        };
        let b_rows = preset_count.div_ceil(3) as i32;
        for idx in 0..preset_count {
            let r_i = (idx / 3) as i32;
            let col = (idx % 3) as i32;
            slots.push(HitSlot {
                item: PanelItem::Shortcut(idx),
                bounds: rect(pad + col * (k_w + k_gap), y + r_i * (k_h + k_gap), k_w, k_h),
            });
        }
        y += b_rows * k_h + (b_rows.saturating_sub(1)) * k_gap;
        let custom_total = snap.custom_shortcuts.len();
        if custom_total > 0 {
            y += k_gap;
            let total_pages = custom_total.div_ceil(CUSTOM_SHORTCUTS_PER_PAGE);
            let page = pages.custom.min(total_pages.saturating_sub(1));
            let start = page * CUSTOM_SHORTCUTS_PER_PAGE;
            let end = (start + CUSTOM_SHORTCUTS_PER_PAGE).min(custom_total);
            let slice_len = end - start;
            let c_rows = slice_len.div_ceil(3) as i32;
            for (local_idx, global_idx) in (start..end).enumerate() {
                let r_i = (local_idx / 3) as i32;
                let col = (local_idx % 3) as i32;
                slots.push(HitSlot {
                    item: PanelItem::CustomShortcut(global_idx),
                    bounds: rect(pad + col * (k_w + k_gap), y + r_i * (k_h + k_gap), k_w, k_h),
                });
            }
            y += c_rows * k_h + (c_rows - 1) * k_gap;
            if total_pages > 1 {
                y += k_gap;
                let nav_h = s(22);
                let btn_w = s(68);
                if page > 0 {
                    slots.push(HitSlot {
                        item: PanelItem::CustomShortcutPage(-1),
                        bounds: rect(pad, y, btn_w, nav_h),
                    });
                }
                page_indicators.push((
                    rect(pad + btn_w, y, inner_w - btn_w * 2, nav_h),
                    format!("自定义 {}/{} 页（共 {} 项）", page + 1, total_pages, custom_total),
                ));
                if page + 1 < total_pages {
                    slots.push(HitSlot {
                        item: PanelItem::CustomShortcutPage(1),
                        bounds: rect(pad + inner_w - btn_w, y, btn_w, nav_h),
                    });
                }
                y += nav_h;
            }
        }
        y += s(12);

        // Group 3: 会话工具 (toggles & tools, 2 columns)
        group_labels.push((rect(pad, y, inner_w, group_h), "会话工具".to_string()));
        y += group_h + s(6);
        let t_gap = s(8);
        let t_w = (inner_w - t_gap) / 2;
        let t_h = s(26);
        let t_row_gap = s(4);
        let mut tool_items = vec![
            PanelItem::FileTransfer,
            PanelItem::UnlockScreen,
            PanelItem::ViewOnly,
            PanelItem::LockOnDisconnect,
            PanelItem::SystemKeys,
            PanelItem::BorderlessWindow,
        ];
        if snap.live_display {
            tool_items.push(PanelItem::AutoFitDisplay);
        }
        if snap.desktop_mouse {
            tool_items.push(PanelItem::LocalCursor);
        }
        if snap.mic_available {
            tool_items.push(PanelItem::Microphone);
        }
        let rows = tool_items.len().div_ceil(2) as i32;
        for (idx, item) in tool_items.into_iter().enumerate() {
            let r_i = (idx / 2) as i32;
            let col = (idx % 2) as i32;
            slots.push(HitSlot {
                item,
                bounds: rect(
                    pad + col * (t_w + t_gap),
                    y + r_i * (t_h + t_row_gap),
                    t_w,
                    t_h,
                ),
            });
        }
        y += rows * (t_h + t_row_gap) + s(8);

        // Group 4: 性能浮层 (compact 3-card HUD picker)
        group_labels.push((rect(pad, y, inner_w, group_h), "性能浮层".to_string()));
        let hud_label_rect = rect(pad, y, inner_w, group_h);
        y += group_h + s(6);
        let h_gap = s(8);
        let h_w = (inner_w - h_gap * 2) / 3;
        let h_h = s(50);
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
        y += h_h + s(4);
        let hud_hint_rect = rect(pad, y, inner_w, s(16));
        y += s(22);

        // Footer: Minimize + Disconnect (pinned at bottom when panel scrolls)
        let footer_top = (y - s(6)).max(0);
        let f_h = s(32);
        let min_w = s(96);
        slots.push(HitSlot {
            item: PanelItem::Minimize,
            bounds: rect(pad, y, min_w, f_h),
        });
        slots.push(HitSlot {
            item: PanelItem::Disconnect,
            bounds: rect(pad + min_w + s(10), y, inner_w - min_w - s(10), f_h),
        });
        y += f_h + s(10);

        Self {
            view: PanelView::Main,
            width,
            height: y,
            footer_top,
            header_rect,
            hud_label_rect,
            hud_hint_rect,
            mouse_track_rect,
            mouse_hint_rect,
            shortcut_label_rect,
            section_labels,
            group_labels,
            page_indicators,
            slots,
        }
    }

    fn build_quality(dpi: i32, snap: &PanelSnapshot, pages: PanelPages) -> Self {
        let s = |v: i32| scale(dpi, v);
        let pad = s(14);
        let width = s(388);
        let inner_w = width - pad * 2;
        let mut y = s(12);
        let mut slots = Vec::with_capacity(32);
        let mut section_labels = Vec::new();
        let mut page_indicators = Vec::new();

        // Header: Back pill + Title + Status
        let back_w = s(68);
        let header_rect = rect(pad + back_w + s(10), y, inner_w - back_w - s(10), s(28));
        slots.push(HitSlot {
            item: PanelItem::BackToMain,
            bounds: rect(pad, y, back_w, s(28)),
        });
        y += s(38);

        let gap = s(6);
        let row_h = s(28);

        if snap.live_display {
            // Section 1: Resolution
            section_labels.push((rect(pad, y, inner_w, s(18)), "分辨率".to_string()));
            y += s(22);
            let all_desktop_items: Vec<&stream_bar::DisplayItem> = snap
                .display_items
                .iter()
                .filter(|item| item.desktop)
                .collect();
            if !all_desktop_items.is_empty() {
                let total_pages = all_desktop_items.len().div_ceil(DESKTOP_MODES_PER_PAGE);
                let page = pages.desktop.min(total_pages.saturating_sub(1));
                let start = page * DESKTOP_MODES_PER_PAGE;
                let end = (start + DESKTOP_MODES_PER_PAGE).min(all_desktop_items.len());
                let desktop_items = &all_desktop_items[start..end];
                let cols = 3i32;
                let cell_w = (inner_w - gap * (cols - 1)) / cols;
                for (idx, item) in desktop_items.iter().enumerate() {
                    let row = (idx as i32) / cols;
                    let col = (idx as i32) % cols;
                    slots.push(HitSlot {
                        item: PanelItem::DisplayToken(item.token),
                        bounds: rect(
                            pad + col * (cell_w + gap),
                            y + row * (row_h + gap),
                            cell_w,
                            row_h,
                        ),
                    });
                }
                let rows = (desktop_items.len() as i32 + cols - 1) / cols;
                y += rows * row_h + (rows - 1) * gap;
                if total_pages > 1 {
                    y += gap;
                    let nav_h = s(24);
                    let btn_w = s(68);
                    if page > 0 {
                        slots.push(HitSlot {
                            item: PanelItem::DesktopModePage(-1),
                            bounds: rect(pad, y, btn_w, nav_h),
                        });
                    }
                    page_indicators.push((
                        rect(pad + btn_w, y, inner_w - btn_w * 2, nav_h),
                        format!("第 {}/{} 页（共 {} 项）", page + 1, total_pages, all_desktop_items.len()),
                    ));
                    if page + 1 < total_pages {
                        slots.push(HitSlot {
                            item: PanelItem::DesktopModePage(1),
                            bounds: rect(pad + inner_w - btn_w, y, btn_w, nav_h),
                        });
                    }
                    y += nav_h;
                }
                y += s(12);
            } else {
                let cols = 3i32;
                let cell_w = (inner_w - gap * (cols - 1)) / cols;
                for (idx, edge) in stream_bar::SIZE_EDGES.iter().enumerate() {
                    let row = (idx as i32) / cols;
                    let col = (idx as i32) % cols;
                    slots.push(HitSlot {
                        item: PanelItem::SizeEdge(*edge),
                        bounds: rect(
                            pad + col * (cell_w + gap),
                            y + row * (row_h + gap),
                            cell_w,
                            row_h,
                        ),
                    });
                }
                let rows = (stream_bar::SIZE_EDGES.len() as i32 + cols - 1) / cols;
                y += rows * row_h + (rows - 1) * gap + s(12);
            }

            // Section 2: Frame rate
            section_labels.push((rect(pad, y, inner_w, s(18)), "帧率 (FPS)".to_string()));
            y += s(22);
            let cols = 4i32;
            let cell_w = (inner_w - gap * (cols - 1)) / cols;
            for (idx, rate) in stream_bar::FRAME_RATES.iter().enumerate() {
                let row = (idx as i32) / cols;
                let col = (idx as i32) % cols;
                slots.push(HitSlot {
                    item: PanelItem::FrameRate(*rate),
                    bounds: rect(
                        pad + col * (cell_w + gap),
                        y + row * (row_h + gap),
                        cell_w,
                        row_h,
                    ),
                });
            }
            let rows = (stream_bar::FRAME_RATES.len() as i32 + cols - 1) / cols;
            y += rows * row_h + (rows - 1) * gap + s(12);

            // Section 3: Capture display (if any)
            let all_capture_items: Vec<&stream_bar::DisplayItem> = snap
                .display_items
                .iter()
                .filter(|item| !item.desktop)
                .collect();
            if !all_capture_items.is_empty() {
                section_labels.push((rect(pad, y, inner_w, s(18)), "切换显示器".to_string()));
                y += s(22);
                let total_pages = all_capture_items.len().div_ceil(CAPTURE_DISPLAYS_PER_PAGE);
                let page = pages.capture.min(total_pages.saturating_sub(1));
                let start = page * CAPTURE_DISPLAYS_PER_PAGE;
                let end = (start + CAPTURE_DISPLAYS_PER_PAGE).min(all_capture_items.len());
                for item in &all_capture_items[start..end] {
                    slots.push(HitSlot {
                        item: PanelItem::DisplayToken(item.token),
                        bounds: rect(pad, y, inner_w, row_h),
                    });
                    y += row_h + gap;
                }
                if total_pages > 1 {
                    let nav_h = s(24);
                    let btn_w = s(68);
                    if page > 0 {
                        slots.push(HitSlot {
                            item: PanelItem::CaptureDisplayPage(-1),
                            bounds: rect(pad, y, btn_w, nav_h),
                        });
                    }
                    page_indicators.push((
                        rect(pad + btn_w, y, inner_w - btn_w * 2, nav_h),
                        format!("第 {}/{} 页（共 {} 块）", page + 1, total_pages, all_capture_items.len()),
                    ));
                    if page + 1 < total_pages {
                        slots.push(HitSlot {
                            item: PanelItem::CaptureDisplayPage(1),
                            bounds: rect(pad + inner_w - btn_w, y, btn_w, nav_h),
                        });
                    }
                    y += nav_h + gap;
                }
                y += s(6);
            }
        }

        // Section 4: Bitrate
        if snap.ceiling_kbps > 0 {
            section_labels.push((rect(pad, y, inner_w, s(18)), "码率上限".to_string()));
            y += s(22);
            let mut choices: Vec<i32> = vec![0]; // 0 = auto
            for &b in &stream_bar::BITRATES {
                if b <= snap.ceiling_kbps && b >= 5000 {
                    choices.push(b);
                }
            }
            choices.push(-1); // -1 = max ceiling
            let cols = 4i32;
            let cell_w = (inner_w - gap * (cols - 1)) / cols;
            for (idx, kbps) in choices.iter().enumerate() {
                let row = (idx as i32) / cols;
                let col = (idx as i32) % cols;
                slots.push(HitSlot {
                    item: PanelItem::BitrateChoice(*kbps),
                    bounds: rect(
                        pad + col * (cell_w + gap),
                        y + row * (row_h + gap),
                        cell_w,
                        row_h,
                    ),
                });
            }
            let rows = (choices.len() as i32 + cols - 1) / cols;
            y += rows * row_h + (rows - 1) * gap + s(12);
        }

        // Section 5: Video Codec (triggers seamless client reconfigure)
        if snap.can_switch_codec {
            section_labels.push((rect(pad, y, inner_w, s(18)), "编解码器（切换自动重连）".to_string()));
            y += s(22);
            const CODECS: [u8; 3] = [CODEC_H264, CODEC_HEVC, CODEC_AV1];
            let cell_w = (inner_w - gap * (CODECS.len() as i32 - 1)) / CODECS.len() as i32;
            for (idx, code) in CODECS.iter().enumerate() {
                slots.push(HitSlot {
                    item: PanelItem::VideoCodec(*code),
                    bounds: rect(pad + idx as i32 * (cell_w + gap), y, cell_w, row_h),
                });
            }
            y += row_h + s(12);
        }

        // Footer: Refresh + Status
        if snap.live_display {
            let status_note = match snap.display_status {
                stream_bar::DISPLAY_PENDING => "正在应用显示设置…",
                stream_bar::DISPLAY_APPLIED => "主机已确认显示设置",
                stream_bar::DISPLAY_FAILED => "主机未确认显示设置变更",
                _ => "",
            };
            if !status_note.is_empty() {
                section_labels.push((rect(pad, y, inner_w, s(18)), status_note.to_string()));
                y += s(22);
            }
            slots.push(HitSlot {
                item: PanelItem::RefreshDisplays,
                bounds: rect(pad, y, inner_w, s(32)),
            });
            y += s(32) + s(12);
        }

        let empty = rect(0, 0, 0, 0);
        let height = y.max(s(120));
        Self {
            view: PanelView::Quality,
            width,
            height,
            footer_top: height,
            header_rect,
            hud_label_rect: empty,
            hud_hint_rect: empty,
            mouse_track_rect: empty,
            mouse_hint_rect: empty,
            shortcut_label_rect: empty,
            section_labels,
            group_labels: Vec::new(),
            page_indicators,
            slots,
        }
    }

    pub fn footer_height(&self) -> i32 {
        (self.height - self.footer_top).max(0)
    }

    pub fn body_viewport_height(&self, window_height: i32) -> i32 {
        (window_height - self.footer_height()).max(0)
    }

    pub fn max_scroll(&self, window_height: i32) -> i32 {
        (self.footer_top - self.body_viewport_height(window_height)).max(0)
    }

    pub fn hit(&self, x: i32, y: i32) -> Option<PanelItem> {
        self.slots.iter().find_map(|slot| {
            ((slot.bounds.left..slot.bounds.right).contains(&x)
                && (slot.bounds.top..slot.bounds.bottom).contains(&y))
            .then_some(slot.item)
        })
    }

    /// Hit-tests a window-space point `(x, y)` against a possibly scrolled
    /// popup of height `window_height`, keeping the footer pinned at the bottom.
    pub fn hit_scrolled(&self, x: i32, y: i32, window_height: i32, scroll_y: i32) -> Option<PanelItem> {
        if window_height >= self.height {
            return self.hit(x, y);
        }
        let body_vp = self.body_viewport_height(window_height);
        if y >= body_vp {
            let layout_y = self.footer_top + (y - body_vp);
            return self.slots.iter().find_map(|slot| {
                (slot.bounds.top >= self.footer_top
                    && (slot.bounds.left..slot.bounds.right).contains(&x)
                    && (slot.bounds.top..slot.bounds.bottom).contains(&layout_y))
                .then_some(slot.item)
            });
        }
        let clamped_scroll = scroll_y.clamp(0, self.max_scroll(window_height));
        let layout_y = y + clamped_scroll;
        if layout_y >= self.footer_top {
            return None;
        }
        self.slots.iter().find_map(|slot| {
            (slot.bounds.bottom <= self.footer_top
                && (slot.bounds.left..slot.bounds.right).contains(&x)
                && (slot.bounds.top..slot.bounds.bottom).contains(&layout_y))
            .then_some(slot.item)
        })
    }
}

struct PanelState {
    dpi: i32,
    snap: PanelSnapshot,
    layout: std::cell::RefCell<PanelLayout>,
    window_height: Cell<i32>,
    scroll_y: Cell<i32>,
    pages: Cell<PanelPages>,
    hovered: Cell<Option<PanelItem>>,
    selected: Cell<Option<PanelItem>>,
    done: Cell<bool>,
    title_font: HFONT,
    body_font: HFONT,
    small_font: HFONT,
    /// Segoe MDL2 Assets glyph font for quick-tile / footer icons (null-safe: text() skips null fonts).
    icon_font: HFONT,
}

fn compute_panel_window_height(
    content_height: i32,
    work_area: RECT,
    margin: i32,
    min_height: i32,
) -> i32 {
    let max_h = (work_area.bottom - work_area.top - margin * 2).max(min_height);
    content_height.min(max_h)
}

fn clamp_panel_origin(
    cur_x: i32,
    cur_y: i32,
    width: i32,
    height: i32,
    work_area: RECT,
    margin: i32,
) -> (i32, i32) {
    let max_x = (work_area.right - width - margin).max(work_area.left);
    let max_y = (work_area.bottom - height - margin).max(work_area.top);
    let min_x = (work_area.left + margin).min(max_x);
    let min_y = (work_area.top + margin).min(max_y);
    (cur_x.clamp(min_x, max_x), cur_y.clamp(min_y, max_y))
}

impl PanelState {
    unsafe fn rebuild_and_resize(&self, hwnd: HWND, view: PanelView) {
        let next_layout =
            PanelLayout::build_for_view_paged(self.dpi, &self.snap, view, self.pages.get());
        let (w, content_h) = (next_layout.width, next_layout.height);
        *self.layout.borrow_mut() = next_layout;
        self.scroll_y.set(0);
        self.hovered.set(None);
        let mut wr = RECT::default();
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let margin = scale(self.dpi, 8);
        if GetWindowRect(hwnd, &mut wr) != 0 && GetMonitorInfoW(monitor, &mut mi) != 0 {
            let win_h =
                compute_panel_window_height(content_h, mi.rcWork, margin, scale(self.dpi, 240));
            self.window_height.set(win_h);
            let (x, y) = clamp_panel_origin(wr.left, wr.top, w, win_h, mi.rcWork, margin);
            SetWindowPos(hwnd, null_mut(), x, y, w, win_h, SWP_NOZORDER | SWP_NOACTIVATE);
        } else {
            self.window_height.set(content_h);
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                w,
                content_h,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

impl Drop for PanelState {
    fn drop(&mut self) {
        unsafe {
            for f in [self.title_font, self.body_font, self.small_font, self.icon_font] {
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

#[allow(dead_code)]
pub unsafe fn show_stream_panel(
    owner: HWND,
    anchor_client: (i32, i32),
    snap: PanelSnapshot,
) -> MenuAction {
    show_stream_panel_with_view(owner, anchor_client, snap, PanelView::Main, &Cell::new(false))
}

pub unsafe fn show_stream_panel_with_view(
    owner: HWND,
    anchor_client: (i32, i32),
    snap: PanelSnapshot,
    initial_view: PanelView,
    pending_close: &Cell<bool>,
) -> MenuAction {
    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let layout = if initial_view == PanelView::Main {
        PanelLayout::build(dpi, &snap)
    } else {
        PanelLayout::build_for_view(dpi, &snap, initial_view)
    };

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
    let mut panel_h = layout.height;
    if GetMonitorInfoW(monitor, &mut mi) != 0 {
        let margin = scale(dpi, 8);
        panel_h = compute_panel_window_height(layout.height, mi.rcWork, margin, scale(dpi, 240));
        (x, y) = clamp_panel_origin(x, y, layout.width, panel_h, mi.rcWork, margin);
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

    let panel_w = layout.width;
    let panel_state = Box::new(PanelState {
        dpi,
        snap,
        layout: std::cell::RefCell::new(layout),
        window_height: Cell::new(panel_h),
        scroll_y: Cell::new(0),
        pages: Cell::new(PanelPages::default()),
        hovered: Cell::new(None),
        selected: Cell::new(None),
        done: Cell::new(false),
        title_font: make_font(dpi, 13, 650),
        body_font: make_font(dpi, 12, 500),
        small_font: make_font(dpi, 11, 400),
        icon_font: make_icon_font(dpi, 15),
    });

    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        class_name.as_ptr(),
        null(),
        WS_POPUP,
        x,
        y,
        panel_w,
        panel_h,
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
    while !panel_state.done.get() && !pending_close.get() {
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
        Some(PanelItem::VideoCodec(code)) if code == panel_state.snap.active_codec => {
            MenuAction::default()
        }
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
        WM_MOUSEWHEEL => {
            let delta = (wparam >> 16) as i16 as i32;
            let win_h = state.window_height.get();
            let max_scroll = state.layout.borrow().max_scroll(win_h);
            if max_scroll > 0 && delta != 0 {
                let step = scale(state.dpi, 40);
                let next = (state.scroll_y.get() - (delta * step) / 120).clamp(0, max_scroll);
                if state.scroll_y.replace(next) != next {
                    state.hovered.set(None);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            return 0;
        }
        WM_MOUSEMOVE => {
            let x = i32::from(lparam as i16);
            let y = i32::from((lparam >> 16) as i16);
            let next = state
                .layout
                .borrow()
                .hit_scrolled(x, y, state.window_height.get(), state.scroll_y.get())
                .filter(|&item| !PanelLayout::is_item_disabled(&state.snap, item));
            if state.hovered.replace(next) != next {
                InvalidateRect(hwnd, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let x = i32::from(lparam as i16);
            let y = i32::from((lparam >> 16) as i16);
            let hit = state.layout.borrow().hit_scrolled(
                x,
                y,
                state.window_height.get(),
                state.scroll_y.get(),
            );
            if let Some(item) = hit {
                if PanelLayout::is_item_disabled(&state.snap, item) {
                    match item {
                        PanelItem::VideoCodec(code) => {
                            let msg = if !state.snap.can_switch_codec {
                                "独立播放模式不支持热切换编解码器".to_string()
                            } else {
                                format!("当前主机不支持 {}", codec_label(code))
                            };
                            stream_bar::push_hot_apply_toast(msg);
                        }
                        _ => stream_bar::push_hot_apply_toast("正在应用上一项显示设置，请稍候…"),
                    }
                    InvalidateRect(hwnd, null(), 0);
                    return 0;
                }
                match item {
                    PanelItem::QualityMenu => {
                        state.rebuild_and_resize(hwnd, PanelView::Quality);
                    }
                    PanelItem::BackToMain => {
                        state.rebuild_and_resize(hwnd, PanelView::Main);
                    }
                    PanelItem::CustomShortcutPage(delta) => {
                        let mut pages = state.pages.get();
                        pages.custom = pages.custom.saturating_add_signed(delta as isize);
                        state.pages.set(pages);
                        state.rebuild_and_resize(hwnd, PanelView::Main);
                    }
                    PanelItem::DesktopModePage(delta) => {
                        let mut pages = state.pages.get();
                        pages.desktop = pages.desktop.saturating_add_signed(delta as isize);
                        state.pages.set(pages);
                        state.rebuild_and_resize(hwnd, PanelView::Quality);
                    }
                    PanelItem::CaptureDisplayPage(delta) => {
                        let mut pages = state.pages.get();
                        pages.capture = pages.capture.saturating_add_signed(delta as isize);
                        state.pages.set(pages);
                        state.rebuild_and_resize(hwnd, PanelView::Quality);
                    }
                    _ => {
                        state.selected.set(Some(item));
                        state.done.set(true);
                    }
                }
            }
            return 0;
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            if !hdc.is_null() {
                let (w, content_h, footer_top, footer_h, body_vp, max_scroll) = {
                    let layout = state.layout.borrow();
                    let win_h = state.window_height.get();
                    (
                        layout.width,
                        layout.height,
                        layout.footer_top,
                        layout.footer_height(),
                        layout.body_viewport_height(win_h),
                        layout.max_scroll(win_h),
                    )
                };
                let win_h = state.window_height.get();
                let mem_dc = CreateCompatibleDC(hdc);
                let bmp = CreateCompatibleBitmap(hdc, w, content_h);
                if !mem_dc.is_null() && !bmp.is_null() {
                    let old = SelectObject(mem_dc, bmp);
                    paint_panel(mem_dc, state);
                    if max_scroll <= 0 {
                        BitBlt(hdc, 0, 0, w, win_h, mem_dc, 0, 0, SRCCOPY);
                    } else {
                        let scroll_y = state.scroll_y.get().clamp(0, max_scroll);
                        // Scrollable body slice
                        if body_vp > 0 {
                            BitBlt(hdc, 0, 0, w, body_vp, mem_dc, 0, scroll_y, SRCCOPY);
                        }
                        // Pinned footer slice (Minimize + Disconnect always visible)
                        if footer_h > 0 {
                            BitBlt(hdc, 0, body_vp, w, footer_h, mem_dc, 0, footer_top, SRCCOPY);
                            fill(hdc, rect(0, body_vp, w, 1), BORDER);
                        }
                        // Subtle scrollbar thumb on the right edge of the scrollable body
                        if body_vp > scale(state.dpi, 24) && footer_top > 0 {
                            let track_pad = scale(state.dpi, 6);
                            let track_h = (body_vp - track_pad * 2).max(1);
                            let thumb_h = ((track_h as i64 * body_vp as i64)
                                / footer_top.max(1) as i64)
                                .clamp(scale(state.dpi, 24) as i64, track_h as i64)
                                as i32;
                            let travel = (track_h - thumb_h).max(0);
                            let thumb_y = track_pad
                                + ((travel as i64 * scroll_y as i64) / max_scroll.max(1) as i64)
                                    as i32;
                            let thumb_w = scale(state.dpi, 4).max(3);
                            rounded(
                                hdc,
                                rect(w - thumb_w - scale(state.dpi, 2), thumb_y, thumb_w, thumb_h),
                                thumb_w,
                                BORDER,
                                None,
                            );
                        }
                    }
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
    let layout = state.layout.borrow();
    let hovered = state.hovered.get();

    fill(dc, rect(0, 0, layout.width, layout.height), BG_PANEL);

    if layout.view == PanelView::Quality {
        let hr = layout.header_rect;
        text(dc, hr, state.title_font, "画质与切屏", FG, DT_LEFT);
        text(dc, hr, state.small_font, &snap.status_summary, MUTED, DT_RIGHT);

        for (label_r, label_text) in &layout.section_labels {
            text(dc, *label_r, state.small_font, label_text, MUTED, DT_LEFT);
        }
        for (ind_r, ind_text) in &layout.page_indicators {
            text(dc, *ind_r, state.small_font, ind_text, MUTED, DT_CENTER);
        }

        let display_pending = snap.display_status == stream_bar::DISPLAY_PENDING;
        for slot in &layout.slots {
            let disabled = PanelLayout::is_item_disabled(snap, slot.item);
            let is_hover = !disabled && hovered == Some(slot.item);
            let r = slot.bounds;
            match slot.item {
                PanelItem::BackToMain => {
                    paint_action_pill(dc, state, r, "← 返回", is_hover);
                }
                PanelItem::DesktopModePage(delta) | PanelItem::CaptureDisplayPage(delta) => {
                    let label = if delta < 0 { "‹ 上一页" } else { "下一页 ›" };
                    paint_action_pill(dc, state, r, label, is_hover);
                }
                PanelItem::DisplayToken(token) => {
                    if let Some(item) = snap.display_items.iter().find(|d| d.token == token) {
                        let bg = if disabled {
                            BG_MINI_SCREEN
                        } else if item.current {
                            rgb(24, 44, 54)
                        } else if is_hover {
                            BG_CARD_HOVER
                        } else {
                            BG_CARD
                        };
                        let rim = if disabled {
                            BORDER
                        } else if item.current || is_hover {
                            ACCENT
                        } else {
                            BORDER
                        };
                        rounded(dc, r, s(8), bg, Some(rim));
                        let fg = if disabled {
                            MUTED
                        } else if item.current {
                            ACCENT
                        } else {
                            FG
                        };
                        let label = if item.current {
                            format!("● {}", item.title)
                        } else {
                            item.title.clone()
                        };
                        text(
                            dc,
                            r,
                            state.small_font,
                            &label,
                            fg,
                            if item.desktop { DT_CENTER } else { DT_LEFT },
                        );
                    }
                }
                PanelItem::SizeEdge(edge) => {
                    let label = match edge {
                        1280 => "720p (1280)",
                        1920 => "1080p (1920)",
                        2560 => "2K (2560)",
                        3840 => "4K (3840)",
                        5120 => "5K (5120)",
                        7680 => "8K (7680)",
                        _ => "自定义",
                    };
                    if disabled {
                        rounded(dc, r, s(10), BG_MINI_SCREEN, Some(BORDER));
                        text(dc, r, state.body_font, label, MUTED, DT_CENTER);
                    } else {
                        paint_action_pill(dc, state, r, label, is_hover);
                    }
                }
                PanelItem::FrameRate(fps) => {
                    let bg = if disabled {
                        BG_MINI_SCREEN
                    } else if is_hover {
                        BG_CARD_HOVER
                    } else {
                        BG_CARD
                    };
                    let rim = if is_hover { ACCENT } else { BORDER };
                    rounded(dc, r, s(8), bg, Some(rim));
                    let label = format!("{fps} FPS");
                    text(dc, r, state.small_font, &label, if disabled { MUTED } else { FG }, DT_CENTER);
                }
                PanelItem::BitrateChoice(kbps) => {
                    let active = match kbps {
                        0 => snap.auto_active,
                        -1 => !snap.auto_active && snap.requested_kbps == snap.ceiling_kbps,
                        val => !snap.auto_active && snap.requested_kbps == val,
                    };
                    let bg = if active {
                        rgb(24, 44, 54)
                    } else if is_hover {
                        BG_CARD_HOVER
                    } else {
                        BG_CARD
                    };
                    let rim = if active || is_hover { ACCENT } else { BORDER };
                    rounded(dc, r, s(8), bg, Some(rim));
                    let label = match kbps {
                        0 => "自动".to_string(),
                        -1 => format!("{}M 上限", snap.ceiling_kbps / 1000),
                        val => format!("{}M", val / 1000),
                    };
                    text(dc, r, state.small_font, &label, if active { ACCENT } else { FG }, DT_CENTER);
                }
                PanelItem::VideoCodec(code) => {
                    let active = snap.active_codec == code;
                    let bg = if disabled {
                        BG_MINI_SCREEN
                    } else if active {
                        rgb(24, 44, 54)
                    } else if is_hover {
                        BG_CARD_HOVER
                    } else {
                        BG_CARD
                    };
                    let rim = if disabled {
                        BORDER
                    } else if active || is_hover {
                        ACCENT
                    } else {
                        BORDER
                    };
                    rounded(dc, r, s(8), bg, Some(rim));
                    let fg = if disabled {
                        MUTED
                    } else if active {
                        ACCENT
                    } else {
                        FG
                    };
                    let label = if active {
                        format!("● {}", codec_label(code))
                    } else {
                        codec_label(code).to_string()
                    };
                    text(dc, r, state.small_font, &label, fg, DT_CENTER);
                }
                PanelItem::RefreshDisplays => {
                    if display_pending {
                        rounded(dc, r, s(10), BG_MINI_SCREEN, Some(BORDER));
                        text(dc, r, state.body_font, "正在应用显示设置…", MUTED, DT_CENTER);
                    } else {
                        paint_action_pill(dc, state, r, "刷新显示器列表", is_hover);
                    }
                }
                _ => {}
            }
        }
        return;
    }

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

    // Group headings: accent bar + bold label (画面与画质 / 鼠标与键盘 / 会话工具 / 性能浮层)
    for (gr, label) in &layout.group_labels {
        let bar_h = s(12);
        let bar_top = gr.top + ((gr.bottom - gr.top) - bar_h) / 2;
        rounded(dc, rect(gr.left, bar_top, s(3), bar_h), s(2), ACCENT, None);
        text(
            dc,
            RECT {
                left: gr.left + s(9),
                ..*gr
            },
            state.body_font,
            label,
            FG,
            DT_LEFT,
        );
    }

    let hud_hint = match snap.hud_mode {
        1 => "简洁：左上角显示帧率、延迟与码率",
        2 => "● 详细：显示编解码与渲染耗时，并每秒记录诊断日志",
        _ => "关闭：远端画面零遮挡（排查卡顿时可切到「详细」）",
    };
    let hud_hint_color = if snap.hud_mode == 2 { ACCENT } else { MUTED };
    text(dc, layout.hud_hint_rect, state.small_font, hud_hint, hud_hint_color, DT_LEFT);

    // Mouse mode track + hint
    rounded(dc, layout.mouse_track_rect, s(14), BG_MINI_SCREEN, Some(BORDER));
    let mouse_hint = if snap.desktop_mouse {
        "桌面模式：指针随系统移动，适合办公与日常使用"
    } else {
        "游戏模式：鼠标锁在画面内 · 按 Ctrl+Alt+Shift+Z 释放"
    };
    text(dc, layout.mouse_hint_rect, state.small_font, mouse_hint, MUTED, DT_LEFT);

    // Shortcut label
    let shortcut_heading = if snap.is_macos_host {
        "快捷键（macOS 专属 · 点按即发送到远端）"
    } else {
        "快捷键（点按即发送到远端）"
    };
    text(
        dc,
        layout.shortcut_label_rect,
        state.small_font,
        shortcut_heading,
        MUTED,
        DT_LEFT,
    );

    const WIN_SHORTCUT_LABELS: [&str; 7] = [
        "Ctrl+Alt+Del",
        "Win+L 锁屏",
        "Alt+Tab",
        "任务管理器",
        "Win+D 桌面",
        "Alt+F4",
        "主机键盘",
    ];
    const MAC_SHORTCUT_LABELS: [&str; 6] = [
        "Cmd+Space",
        "Ctrl+Cmd+Q 锁屏",
        "Cmd+Tab",
        "强退应用",
        "F11 桌面",
        "Cmd+Q 退出",
    ];
    let shortcut_labels: &[&str] = if snap.is_macos_host {
        &MAC_SHORTCUT_LABELS
    } else {
        &WIN_SHORTCUT_LABELS
    };

    let display_pending = snap.display_status == stream_bar::DISPLAY_PENDING;
    for (label_r, label_text) in &layout.section_labels {
        text(dc, *label_r, state.small_font, label_text, MUTED, DT_LEFT);
    }

    for (ind_r, ind_text) in &layout.page_indicators {
        text(dc, *ind_r, state.small_font, ind_text, MUTED, DT_CENTER);
    }

    for slot in &layout.slots {
        let is_hover = hovered == Some(slot.item);
        let r = slot.bounds;
        match slot.item {
            PanelItem::Fullscreen => {
                paint_tile(
                    dc,
                    state,
                    r,
                    if snap.fullscreen { "\u{E73F}" } else { "\u{E740}" },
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
                    if snap.muted { "\u{E74F}" } else { "\u{E767}" },
                    if snap.muted { "已静音" } else { "静音" },
                    snap.muted,
                    is_hover,
                );
            }
            PanelItem::PrivacyScreen => {
                paint_tile(dc, state, r, "\u{ED1A}", "隐私屏", snap.host_screen_off, is_hover);
            }
            PanelItem::Compact => {
                paint_tile(dc, state, r, "\u{E923}", "精简小窗", snap.compact, is_hover);
            }
            PanelItem::HudOff => {
                paint_hud_card(dc, state, r, 0, "关闭", "纯净画面", snap.hud_mode == 0, is_hover);
            }
            PanelItem::HudSimple => {
                paint_hud_card(dc, state, r, 1, "简洁", "FPS · 延迟", snap.hud_mode == 1, is_hover);
            }
            PanelItem::HudDetailed => {
                paint_hud_card(dc, state, r, 2, "详细", "全链路+日志", snap.hud_mode == 2, is_hover);
            }
            PanelItem::MouseDesktop => {
                paint_segment(dc, state, r, "桌面模式", snap.desktop_mouse, is_hover);
            }
            PanelItem::MouseLocked => {
                paint_segment(dc, state, r, "游戏模式（锁鼠）", !snap.desktop_mouse, is_hover);
            }
            PanelItem::Shortcut(idx) => {
                let bg = if is_hover { BG_CARD_HOVER } else { BG_CARD };
                let rim = if is_hover { ACCENT } else { BORDER };
                rounded(dc, r, s(8), bg, Some(rim));
                let label = shortcut_labels.get(idx).copied().unwrap_or("");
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
            PanelItem::CustomShortcutPage(delta) => {
                let label = if delta < 0 { "‹ 上一页" } else { "下一页 ›" };
                paint_action_pill(dc, state, r, label, is_hover);
            }
            PanelItem::BorderlessWindow => {
                paint_toggle_pill(
                    dc,
                    state,
                    r,
                    "无边框窗口",
                    snap.borderless_window,
                    is_hover,
                );
            }
            PanelItem::ViewOnly => {
                paint_toggle_pill(dc, state, r, "只看模式", snap.view_only, is_hover);
            }
            PanelItem::LockOnDisconnect => {
                paint_toggle_pill(dc, state, r, "断开后锁屏", snap.lock_on_disconnect, is_hover);
            }
            PanelItem::AutoFitDisplay => {
                paint_toggle_pill(dc, state, r, "缩放改分辨率", snap.auto_fit_display, is_hover);
            }
            PanelItem::SystemKeys => {
                paint_toggle_pill(dc, state, r, "拦截系统键", snap.capture_system_keys, is_hover);
            }
            PanelItem::LocalCursor => {
                let shown = !snap.local_cursor_hidden;
                paint_toggle_pill(dc, state, r, "本地光标", shown, is_hover);
            }
            PanelItem::Microphone => {
                paint_toggle_pill(dc, state, r, "麦克风回传", snap.mic_enabled, is_hover);
            }
            PanelItem::FileTransfer => {
                paint_action_pill(dc, state, r, "文件传输", is_hover);
            }
            PanelItem::UnlockScreen => {
                paint_action_pill(dc, state, r, "解锁屏幕", is_hover);
            }
            PanelItem::QualityMenu => {
                if is_hover {
                    rounded(dc, r, s(8), BG_CARD_HOVER, None);
                }
                text(
                    dc,
                    r,
                    state.small_font,
                    "更多画质与切屏 ›",
                    if is_hover { ACCENT_HOVER } else { ACCENT },
                    DT_CENTER,
                );
            }
            PanelItem::RemoteScale(pct) => {
                let active = snap.remote_scale_percent == pct;
                let bg = if active {
                    rgb(24, 44, 54)
                } else if is_hover {
                    BG_CARD_HOVER
                } else {
                    BG_CARD
                };
                let rim = if active || is_hover { ACCENT } else { BORDER };
                rounded(dc, r, s(8), bg, Some(rim));
                let fg = if active { ACCENT } else { FG };
                let text_label = match pct {
                    100 => "更多空间",
                    125 => "125%",
                    150 => "150%",
                    200 => "较大文字",
                    _ => "自定义",
                };
                let label = if active {
                    format!("● {text_label}")
                } else {
                    text_label.to_string()
                };
                text(dc, r, state.small_font, &label, fg, DT_CENTER);
            }
            PanelItem::ViewportZoom(pct) => {
                let active = snap.zoom_percent == pct;
                let bg = if active {
                    rgb(24, 44, 54)
                } else if is_hover {
                    BG_CARD_HOVER
                } else {
                    BG_CARD
                };
                let rim = if active || is_hover { ACCENT } else { BORDER };
                rounded(dc, r, s(8), bg, Some(rim));
                let fg = if active { ACCENT } else { FG };
                let label = if pct == 100 {
                    if active {
                        "● 100%".to_string()
                    } else {
                        "100% 重置".to_string()
                    }
                } else if active {
                    format!("● {pct}%")
                } else {
                    format!("{pct}%")
                };
                text(dc, r, state.small_font, &label, fg, DT_CENTER);
            }
            PanelItem::DisplayToken(token) => {
                let disabled = display_pending;
                if let Some(item) = snap.display_items.iter().find(|d| d.token == token) {
                    let short = if item.title.starts_with("1280 ") {
                        "720p"
                    } else if item.title.starts_with("1920 ") {
                        "1080p"
                    } else if item.title.starts_with("2560 ") {
                        "2K"
                    } else if item.title.starts_with("3840 ") {
                        "4K"
                    } else if item.title.starts_with("5120 ") {
                        "5K"
                    } else {
                        item.title.as_str()
                    };
                    let bg = if item.current {
                        rgb(24, 44, 54)
                    } else if is_hover && !disabled {
                        BG_CARD_HOVER
                    } else {
                        BG_CARD
                    };
                    let rim = if item.current || (is_hover && !disabled) {
                        ACCENT
                    } else {
                        BORDER
                    };
                    rounded(dc, r, s(8), bg, Some(rim));
                    let fg = if disabled {
                        MUTED
                    } else if item.current {
                        ACCENT
                    } else {
                        FG
                    };
                    text(dc, r, state.small_font, short, fg, DT_CENTER);
                }
            }
            PanelItem::SizeEdge(edge) => {
                let label = match edge {
                    1280 => "720p",
                    1920 => "1080p",
                    2560 => "2K",
                    3840 => "4K",
                    5120 => "5K",
                    7680 => "8K",
                    _ => "自定义",
                };
                let bg = if is_hover && !display_pending {
                    BG_CARD_HOVER
                } else {
                    BG_CARD
                };
                let rim = if is_hover && !display_pending {
                    ACCENT
                } else {
                    BORDER
                };
                rounded(dc, r, s(8), bg, Some(rim));
                text(dc, r, state.small_font, label, if display_pending { MUTED } else { FG }, DT_CENTER);
            }
            PanelItem::FrameRate(fps) => {
                let bg = if is_hover && !display_pending {
                    BG_CARD_HOVER
                } else {
                    BG_CARD
                };
                let rim = if is_hover && !display_pending {
                    ACCENT
                } else {
                    BORDER
                };
                rounded(dc, r, s(8), bg, Some(rim));
                let label = format!("{fps}");
                text(dc, r, state.small_font, &label, if display_pending { MUTED } else { FG }, DT_CENTER);
            }
            PanelItem::BitrateChoice(kbps) => {
                let active = match kbps {
                    0 => snap.auto_active,
                    -1 => !snap.auto_active && snap.requested_kbps == snap.ceiling_kbps,
                    val => !snap.auto_active && snap.requested_kbps == val,
                };
                let bg = if active {
                    rgb(24, 44, 54)
                } else if is_hover {
                    BG_CARD_HOVER
                } else {
                    BG_CARD
                };
                let rim = if active || is_hover { ACCENT } else { BORDER };
                rounded(dc, r, s(8), bg, Some(rim));
                let label = match kbps {
                    0 => "自动".to_string(),
                    -1 => format!("{}M", snap.ceiling_kbps / 1000),
                    val => format!("{}M", val / 1000),
                };
                text(dc, r, state.small_font, &label, if active { ACCENT } else { FG }, DT_CENTER);
            }
            PanelItem::VideoCodec(code) => {
                let disabled = PanelLayout::is_item_disabled(snap, slot.item);
                let active = snap.active_codec == code;
                let bg = if disabled {
                    BG_MINI_SCREEN
                } else if active {
                    rgb(24, 44, 54)
                } else if is_hover {
                    BG_CARD_HOVER
                } else {
                    BG_CARD
                };
                let rim = if disabled {
                    BORDER
                } else if active || is_hover {
                    ACCENT
                } else {
                    BORDER
                };
                rounded(dc, r, s(8), bg, Some(rim));
                let fg = if disabled {
                    MUTED
                } else if active {
                    ACCENT
                } else {
                    FG
                };
                let label = if active {
                    format!("● {}", codec_label(code))
                } else {
                    codec_label(code).to_string()
                };
                text(dc, r, state.small_font, &label, fg, DT_CENTER);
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
                let cx = (r.left + r.right) / 2;
                text(
                    dc,
                    RECT { left: cx - s(50), right: cx - s(30), ..r },
                    state.icon_font,
                    "\u{E7E8}",
                    fg,
                    DT_CENTER,
                );
                text(
                    dc,
                    RECT { left: cx - s(26), right: r.right - s(8), ..r },
                    state.title_font,
                    "断开串流",
                    fg,
                    DT_LEFT,
                );
            }
            PanelItem::BackToMain
            | PanelItem::DesktopModePage(_)
            | PanelItem::CaptureDisplayPage(_)
            | PanelItem::RefreshDisplays => {}
        }
    }
}

unsafe fn paint_tile(
    dc: HDC,
    state: &PanelState,
    r: RECT,
    glyph: &str,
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
    // Stacked tile: MDL2 glyph on top, label below (falls back to label-only without the icon font).
    if state.icon_font.is_null() {
        text(dc, r, state.body_font, label, fg, DT_CENTER);
        return;
    }
    let icon_color = if active { ON_ACCENT } else { ACCENT };
    let icon_r = RECT { top: r.top + s(5), bottom: r.top + s(23), ..r };
    let label_r = RECT { top: r.top + s(23), bottom: r.bottom - s(4), ..r };
    text(dc, icon_r, state.icon_font, glyph, icon_color, DT_CENTER);
    text(dc, label_r, state.small_font, label, fg, DT_CENTER);
}

unsafe fn make_icon_font(dpi: i32, size: i32) -> HFONT {
    let face: Vec<u16> = "Segoe MDL2 Assets".encode_utf16().chain([0]).collect();
    CreateFontW(
        -scale(dpi, size),
        0,
        0,
        0,
        400,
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

    // Miniature screen preview inside the card (compact: subtitle only when there is room)
    let card_h = r.bottom - r.top;
    let roomy = card_h >= s(64);
    let screen_h = if roomy { s(28) } else { s(18) };
    let screen = rect(
        r.left + s(8),
        r.top + s(6),
        (r.right - r.left) - s(16),
        screen_h,
    );
    rounded(dc, screen, s(5), BG_MINI_SCREEN, Some(rgb(36, 48, 56)));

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
            let pill = rect(screen.left + s(5), screen.top + s(4), s(30), s(5));
            rounded(dc, pill, s(3), ACCENT, None);
        }
        _ => {
            // Detailed HUD: mini telemetry block + red REC indicator
            let box_h = (screen_h - s(6)).max(s(8));
            let box_r = rect(screen.left + s(4), screen.top + s(3), s(36), box_h);
            rounded(dc, box_r, s(3), rgb(26, 38, 47), Some(rgb(64, 96, 108)));
            let lines = if roomy { 3 } else { 2 };
            for line_i in 0..lines {
                let lw = if line_i == 0 { s(24) } else { s(18 + (line_i % 2) * 6) };
                let lr = rect(box_r.left + s(4), box_r.top + s(3 + line_i * 4), lw, s(2).max(1));
                fill(dc, lr, if line_i == 0 { EMERALD } else { ACCENT });
            }
            dot(dc, screen.right - s(7), screen.top + s(6), s(3), REC_RED);
        }
    }

    let title_r = rect(r.left + s(4), screen.bottom + s(3), r.right - r.left - s(8), s(16));
    text(dc, title_r, state.body_font, title, if active { ACCENT } else { FG }, DT_CENTER);
    if roomy {
        let sub_r = rect(r.left + s(4), title_r.bottom + s(1), r.right - r.left - s(8), s(14));
        text(dc, sub_r, state.small_font, subtitle, MUTED, DT_CENTER);
    }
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

    /// Paints the main panel into an off-screen DIB and writes a 32-bit BMP for visual review.
    /// Run with `cargo test -p piulink-windows-player dump_stream_panel_preview -- --ignored`.
    #[test]
    #[ignore]
    fn dump_stream_panel_preview_bmp() {
        use windows_sys::Win32::Graphics::Gdi::{
            GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        };
        let out_dir = std::env::var("PIULINK_PANEL_DUMP_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        std::fs::create_dir_all(&out_dir).unwrap();
        let display_items = [1280, 1920, 2560, 3840]
            .iter()
            .enumerate()
            .map(|(i, edge)| stream_bar::DisplayItem {
                token: 100 + i as i32,
                title: format!("{edge} x {}", edge * 9 / 16),
                desktop: true,
                current: *edge == 2560,
            })
            .collect::<Vec<_>>();
        let base = PanelSnapshot {
            fullscreen: false,
            borderless_window: false,
            zoom_percent: 100,
            remote_scale_percent: 0,
            hud_mode: 1,
            muted: false,
            desktop_mouse: true,
            local_cursor_hidden: false,
            compact: false,
            view_only: false,
            host_screen_off: true,
            lock_on_disconnect: true,
            auto_fit_display: false,
            capture_system_keys: false,
            mic_available: true,
            mic_enabled: false,
            has_quality_submenu: true,
            is_macos_host: false,
            live_display: true,
            ceiling_kbps: 100_000,
            requested_kbps: 0,
            auto_active: true,
            active_codec: CODEC_HEVC,
            hevc_supported: true,
            av1_supported: false,
            can_switch_codec: true,
            display_status: 0,
            display_items,
            status_summary: "2560x1440 · 120Hz · HEVC".into(),
            custom_shortcuts: vec![],
        };
        let mut mac = base.clone();
        mac.is_macos_host = true;
        mac.desktop_mouse = false;
        for (name, snap) in [("panel_main_win", base), ("panel_main_mac", mac)] {
            let dpi = 144;
            let layout = PanelLayout::build(dpi, &snap);
            let (w, h) = (layout.width, layout.height);
            unsafe {
                let state = PanelState {
                    dpi,
                    snap,
                    layout: std::cell::RefCell::new(layout),
                    window_height: Cell::new(h),
                    scroll_y: Cell::new(0),
                    pages: Cell::new(PanelPages::default()),
                    hovered: Cell::new(Some(PanelItem::Mute)),
                    selected: Cell::new(None),
                    done: Cell::new(false),
                    title_font: make_font(dpi, 13, 650),
                    body_font: make_font(dpi, 12, 500),
                    small_font: make_font(dpi, 11, 400),
                    icon_font: make_icon_font(dpi, 15),
                };
                let screen = GetDC(null_mut());
                let mem = CreateCompatibleDC(screen);
                let bmp = CreateCompatibleBitmap(screen, w, h);
                let old = SelectObject(mem, bmp);
                paint_panel(mem, &state);
                SelectObject(mem, old);
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                bi.bmiHeader.biWidth = w;
                bi.bmiHeader.biHeight = -h;
                bi.bmiHeader.biPlanes = 1;
                bi.bmiHeader.biBitCount = 32;
                bi.bmiHeader.biCompression = BI_RGB;
                let mut px = vec![0u8; (w * h * 4) as usize];
                GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
                DeleteObject(bmp);
                DeleteDC(mem);
                ReleaseDC(null_mut(), screen);
                let mut file = Vec::with_capacity(54 + px.len());
                let size = (54 + px.len()) as u32;
                file.extend_from_slice(b"BM");
                file.extend_from_slice(&size.to_le_bytes());
                file.extend_from_slice(&0u32.to_le_bytes());
                file.extend_from_slice(&54u32.to_le_bytes());
                file.extend_from_slice(&40u32.to_le_bytes());
                file.extend_from_slice(&w.to_le_bytes());
                file.extend_from_slice(&(-h).to_le_bytes());
                file.extend_from_slice(&1u16.to_le_bytes());
                file.extend_from_slice(&32u16.to_le_bytes());
                file.extend_from_slice(&[0u8; 24]);
                file.extend_from_slice(&px);
                std::fs::write(out_dir.join(format!("{name}.bmp")), file).unwrap();
            }
        }
    }

    #[test]
    fn stream_panel_layout_hits_all_hud_cards_and_quick_tiles() {
        let snap = PanelSnapshot {
            fullscreen: true,
            borderless_window: false,
            zoom_percent: 150,
            remote_scale_percent: 0,
            hud_mode: 1,
            muted: false,
            desktop_mouse: true,
            local_cursor_hidden: false,
            compact: false,
            view_only: false,
            host_screen_off: false,
            lock_on_disconnect: false,
            auto_fit_display: false,
            capture_system_keys: false,
            mic_available: true,
            mic_enabled: false,
            has_quality_submenu: true,
            is_macos_host: true,
            live_display: true,
            ceiling_kbps: 100_000,
            requested_kbps: 0,
            auto_active: true,
            active_codec: CODEC_HEVC,
            hevc_supported: true,
            av1_supported: false,
            can_switch_codec: true,
            display_status: 0,
            display_items: vec![],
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
        assert!(layout
            .slots
            .iter()
            .any(|slot| slot.item == PanelItem::BorderlessWindow));
        assert_eq!(
            PanelItem::BorderlessWindow.to_action(),
            MenuAction {
                kind: stream_bar::TOGGLE_BORDERLESS_WINDOW,
                value: 0
            }
        );
        assert!(layout
            .slots
            .iter()
            .any(|slot| slot.item == PanelItem::VideoCodec(CODEC_H264)));
        assert!(layout
            .slots
            .iter()
            .any(|slot| slot.item == PanelItem::VideoCodec(CODEC_HEVC)));
        assert!(layout
            .slots
            .iter()
            .any(|slot| slot.item == PanelItem::VideoCodec(CODEC_AV1)));
        assert!(!PanelLayout::is_item_disabled(&snap, PanelItem::VideoCodec(CODEC_HEVC)));
        assert!(PanelLayout::is_item_disabled(&snap, PanelItem::VideoCodec(CODEC_AV1)));
        assert_eq!(
            PanelItem::VideoCodec(CODEC_HEVC).to_action(),
            MenuAction {
                kind: SET_VIDEO_CODEC,
                value: i32::from(CODEC_HEVC),
            }
        );
        let quality = PanelLayout::build_for_view(96, &snap, PanelView::Quality);
        assert!(quality
            .slots
            .iter()
            .any(|slot| slot.item == PanelItem::VideoCodec(CODEC_HEVC)));
        let mut standalone = snap.clone();
        standalone.can_switch_codec = false;
        let standalone_layout = PanelLayout::build(96, &standalone);
        assert!(!standalone_layout
            .slots
            .iter()
            .any(|slot| matches!(slot.item, PanelItem::VideoCodec(_))));
        assert!(PanelLayout::is_item_disabled(
            &standalone,
            PanelItem::VideoCodec(CODEC_H264)
        ));
    }

    #[test]
    fn stream_panel_paginates_large_lists_clamps_origin_and_disables_pending() {
        let custom_shortcuts = (0..15)
            .map(|i| stream_bar::CustomShortcut {
                id: format!("sc-{i}"),
                label: format!("Key {i}"),
                vk: 0x70,
                modifiers: stream_bar::MOD_CTRL,
            })
            .collect();
        let mut display_items: Vec<stream_bar::DisplayItem> = (0..15)
            .map(|i| stream_bar::DisplayItem {
                token: 100 + i,
                title: format!("Mode {i}"),
                desktop: true,
                current: i == 0,
            })
            .collect();
        for i in 0..8 {
            display_items.push(stream_bar::DisplayItem {
                token: 200 + i,
                title: format!("Display {i}"),
                desktop: false,
                current: i == 0,
            });
        }
        let snap = PanelSnapshot {
            fullscreen: false,
            borderless_window: true,
            zoom_percent: 100,
            remote_scale_percent: 0,
            hud_mode: 0,
            muted: false,
            desktop_mouse: true,
            local_cursor_hidden: false,
            compact: false,
            view_only: false,
            host_screen_off: false,
            lock_on_disconnect: false,
            auto_fit_display: false,
            capture_system_keys: false,
            mic_available: false,
            mic_enabled: false,
            has_quality_submenu: true,
            is_macos_host: false,
            live_display: true,
            ceiling_kbps: 50_000,
            requested_kbps: 0,
            auto_active: true,
            active_codec: CODEC_H264,
            hevc_supported: true,
            av1_supported: true,
            can_switch_codec: true,
            display_status: stream_bar::DISPLAY_PENDING,
            display_items,
            status_summary: "1920x1080 · 60Hz".into(),
            custom_shortcuts,
        };
        let main_p2 = PanelLayout::build_for_view_paged(
            96,
            &snap,
            PanelView::Main,
            PanelPages {
                custom: 1,
                ..Default::default()
            },
        );
        assert!(main_p2
            .slots
            .iter()
            .any(|s| s.item == PanelItem::CustomShortcut(14)));
        assert!(main_p2
            .slots
            .iter()
            .any(|s| s.item == PanelItem::CustomShortcutPage(-1)));

        let qual_p2 = PanelLayout::build_for_view_paged(
            96,
            &snap,
            PanelView::Quality,
            PanelPages {
                custom: 0,
                desktop: 1,
                capture: 1,
            },
        );
        assert!(qual_p2
            .slots
            .iter()
            .any(|s| s.item == PanelItem::DisplayToken(114)));
        assert!(qual_p2
            .slots
            .iter()
            .any(|s| s.item == PanelItem::DisplayToken(207)));
        assert!(PanelLayout::is_item_disabled(&snap, PanelItem::DisplayToken(114)));
        assert!(PanelLayout::is_item_disabled(&snap, PanelItem::RefreshDisplays));
        assert!(!PanelLayout::is_item_disabled(&snap, PanelItem::BackToMain));

        let wa = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let (cx, cy) = clamp_panel_origin(1700, 900, 388, 600, wa, 8);
        assert_eq!(cx, 1920 - 388 - 8);
        assert_eq!(cy, 1040 - 600 - 8);
    }

    #[test]
    fn stream_panel_fits_1080p_at_125_and_150_dpi_without_clipping_footer() {
        let snap = PanelSnapshot {
            fullscreen: false,
            borderless_window: false,
            zoom_percent: 125,
            remote_scale_percent: 0,
            hud_mode: 1,
            muted: false,
            desktop_mouse: true,
            local_cursor_hidden: false,
            compact: false,
            view_only: false,
            host_screen_off: false,
            lock_on_disconnect: false,
            auto_fit_display: false,
            capture_system_keys: false,
            mic_available: true,
            mic_enabled: false,
            has_quality_submenu: true,
            is_macos_host: false,
            live_display: true,
            ceiling_kbps: 100_000,
            requested_kbps: 0,
            auto_active: true,
            active_codec: CODEC_HEVC,
            hevc_supported: true,
            av1_supported: true,
            can_switch_codec: true,
            display_status: 0,
            display_items: vec![],
            status_summary: "1920x1080 · 60Hz".into(),
            custom_shortcuts: vec![],
        };

        // 1080p work area at 125% DPI (50px taskbar -> 1030px height, 10px margin -> 1010px usable)
        let wa_125 = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1030,
        };
        let layout_125 = PanelLayout::build(120, &snap);
        let margin_125 = scale(120, 8);
        let win_h_125 =
            compute_panel_window_height(layout_125.height, wa_125, margin_125, scale(120, 240));
        assert!(
            layout_125.height <= wa_125.bottom - margin_125 * 2,
            "125% DPI panel height {} should fit cleanly inside 1080p work area {}",
            layout_125.height,
            wa_125.bottom - margin_125 * 2
        );
        assert_eq!(win_h_125, layout_125.height);
        assert_eq!(layout_125.max_scroll(win_h_125), 0);

        // 1080p work area at 150% DPI (60px taskbar -> 1020px height, 12px margin -> 996px usable)
        let wa_150 = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1020,
        };
        let layout_150 = PanelLayout::build(144, &snap);
        let margin_150 = scale(144, 8);
        let win_h_150 =
            compute_panel_window_height(layout_150.height, wa_150, margin_150, scale(144, 240));
        assert!(win_h_150 <= wa_150.bottom - margin_150 * 2);

        // Footer Minimize & Disconnect buttons are always reachable within [0, win_h_150)
        // at both scroll_y = 0 and max_scroll.
        let min_slot = layout_150
            .slots
            .iter()
            .find(|s| s.item == PanelItem::Minimize)
            .expect("Minimize slot");
        let disc_slot = layout_150
            .slots
            .iter()
            .find(|s| s.item == PanelItem::Disconnect)
            .expect("Disconnect slot");
        let body_vp = layout_150.body_viewport_height(win_h_150);
        let min_win_y = body_vp + ((min_slot.bounds.top + min_slot.bounds.bottom) / 2 - layout_150.footer_top);
        let disc_win_y = body_vp + ((disc_slot.bounds.top + disc_slot.bounds.bottom) / 2 - layout_150.footer_top);
        assert!(min_win_y >= body_vp && min_win_y < win_h_150);
        assert!(disc_win_y >= body_vp && disc_win_y < win_h_150);

        for scroll in [0, layout_150.max_scroll(win_h_150)] {
            assert_eq!(
                layout_150.hit_scrolled(
                    (min_slot.bounds.left + min_slot.bounds.right) / 2,
                    min_win_y,
                    win_h_150,
                    scroll,
                ),
                Some(PanelItem::Minimize)
            );
            assert_eq!(
                layout_150.hit_scrolled(
                    (disc_slot.bounds.left + disc_slot.bounds.right) / 2,
                    disc_win_y,
                    win_h_150,
                    scroll,
                ),
                Some(PanelItem::Disconnect)
            );
        }
    }
}
