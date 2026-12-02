use crate::loading;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, HWND, RECT},
    Graphics::{
        Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_COLOR_NONE,
            DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND, DWMWCP_ROUNDSMALL,
        },
        Gdi::*,
    },
    System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD},
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

const TITLE: u32 = rgb(19, 48, 48);
const VIDEO_MATTE: u32 = rgb(11, 22, 23);
const CARD: u32 = rgb(38, 73, 71);
const BORDER: u32 = rgb(55, 85, 82);
const ACCENT: u32 = rgb(151, 238, 195);
const FG: u32 = rgb(248, 253, 250);
const MUTED: u32 = rgb(180, 208, 200);
const TITLE_HEIGHT: i32 = 44;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    None,
    Minimize,
    Maximize,
    Close,
    Leave,
    Controls,
}

pub struct Chrome {
    dpi: i32,
    title: HFONT,
    body: HFONT,
    heading: HFONT,
    waiting: loading::Palette,
}

impl Chrome {
    pub unsafe fn new(window: HWND) -> Self {
        let dpi = GetDpiForWindow(window).max(96) as i32;
        let face = wide("Microsoft YaHei UI");
        let font = |size, weight| {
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
        };
        Self {
            dpi,
            title: font(14, 650),
            body: font(14, 400),
            heading: font(25, 700),
            waiting: loading::Palette::new(dark_appearance()),
        }
    }

    pub fn viewport(&self, mut area: RECT, fullscreen: bool) -> RECT {
        if !fullscreen {
            area.top = title_height(self.dpi).min(area.bottom);
        }
        area
    }

    pub unsafe fn apply(window: HWND) {
        Self::set_fullscreen(window, false);
        SetWindowPos(
            window,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
        );
    }

    pub unsafe fn set_fullscreen(window: HWND, fullscreen: bool) {
        let corners = if fullscreen {
            DWMWCP_DONOTROUND
        } else {
            DWMWCP_ROUNDSMALL
        };
        for (property, value) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, corners as u32),
            (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
            (DWMWA_USE_IMMERSIVE_DARK_MODE, 1),
            (DWMWA_CAPTION_COLOR, TITLE),
            (DWMWA_TEXT_COLOR, FG),
        ] {
            let _ =
                DwmSetWindowAttribute(window, property as u32, (&value as *const u32).cast(), 4);
        }
    }

    pub fn button(
        &self,
        area: RECT,
        (x, y): (i32, i32),
        fullscreen: bool,
        loading: bool,
        show_toolbar: bool,
    ) -> Button {
        if !fullscreen && (0..self.s(TITLE_HEIGHT)).contains(&y) {
            for button in [Button::Close, Button::Maximize, Button::Minimize] {
                if inside(self.title_button(area, button), x, y) {
                    return button;
                }
            }
            if !loading && inside(self.title_controls(area), x, y) {
                return Button::Controls;
            }
        }
        if fullscreen && !loading && show_toolbar {
            let (controls, disconnect) = self.fullscreen_buttons(area);
            if inside(controls, x, y) {
                return Button::Controls;
            }
            if inside(disconnect, x, y) {
                return Button::Close;
            }
        }
        if loading && loading::leave_contains(self.viewport(area, fullscreen), self.dpi, x, y) {
            return Button::Leave;
        }
        Button::None
    }

    pub fn hit(
        &self,
        area: RECT,
        x: i32,
        y: i32,
        fullscreen: bool,
        maximized: bool,
        playing: bool,
    ) -> i32 {
        if fullscreen {
            return HTCLIENT as i32;
        }
        if !maximized {
            let edge = self.s(7);
            let side = if x < edge {
                -1
            } else if x >= area.right - edge {
                1
            } else {
                0
            };
            let level = if y < edge {
                -1
            } else if y >= area.bottom - edge {
                1
            } else {
                0
            };
            match (side, level) {
                (-1, -1) => return HTTOPLEFT as i32,
                (1, -1) => return HTTOPRIGHT as i32,
                (-1, 1) => return HTBOTTOMLEFT as i32,
                (1, 1) => return HTBOTTOMRIGHT as i32,
                (-1, _) => return HTLEFT as i32,
                (1, _) => return HTRIGHT as i32,
                (_, -1) => return HTTOP as i32,
                (_, 1) => return HTBOTTOM as i32,
                _ => {}
            }
        }
        match self.button(area, (x, y), false, !playing, false) {
            Button::Maximize => HTMAXBUTTON as i32,
            Button::None if y < self.s(TITLE_HEIGHT) => HTCAPTION as i32,
            _ => HTCLIENT as i32,
        }
    }

    pub unsafe fn paint_title(
        &self,
        dc: HDC,
        area: RECT,
        hovered: Button,
        pressed: Button,
        maximized: bool,
        playing: bool,
    ) {
        let s = |n| self.s(n);
        let bottom = s(TITLE_HEIGHT);
        fill(dc, RECT { bottom, ..area }, TITLE);
        monitor(dc, rect(s(16), s(12), s(20), s(20)), s(6));
        text(
            dc,
            rect(s(45), 0, s(63), bottom),
            self.title,
            "PiuLink",
            FG,
            DT_LEFT,
        );
        let controls = self.title_controls(area);
        let content_right = if playing {
            controls.left
        } else {
            self.title_button(area, Button::Minimize).left
        };
        if content_right >= s(186) {
            text(
                dc,
                rect(s(113), 0, s(68), bottom),
                self.body,
                "远程桌面",
                MUTED,
                DT_LEFT,
            );
        }
        if playing {
            self.action(dc, controls, "串流控制", hovered == Button::Controls, true);
        }
        for button in [Button::Minimize, Button::Maximize, Button::Close] {
            let region = self.title_button(area, button);
            let active = hovered == button;
            let background = match (active, pressed == button, button) {
                (true, true, Button::Close) => rgb(126, 43, 53),
                (true, _, Button::Close) => rgb(158, 56, 67),
                (true, true, _) => rgb(28, 59, 57),
                (true, _, _) => CARD,
                _ => TITLE,
            };
            if active {
                rounded(dc, region, s(9), background, None);
            }
            let x = (region.left + region.right) / 2;
            let y = (region.top + region.bottom) / 2;
            let e = s(5);
            match button {
                Button::Minimize => line(dc, (x - e, y + e - 1), (x + e + 1, y + e - 1), FG),
                Button::Maximize => {
                    if maximized {
                        let offset = s(2);
                        rounded(
                            dc,
                            rect(x - e + offset, y - e - offset, e * 2, e * 2),
                            1,
                            background,
                            Some(FG),
                        );
                    }
                    rounded(
                        dc,
                        rect(x - e, y - e, e * 2, e * 2),
                        1,
                        background,
                        Some(FG),
                    );
                }
                Button::Close => {
                    line(dc, (x - e, y - e), (x + e + 1, y + e + 1), FG);
                    line(dc, (x + e, y - e), (x - e - 1, y + e + 1), FG);
                }
                _ => {}
            }
        }
    }

    pub fn fullscreen_hover(&self, area: RECT, (x, y): (i32, i32), shown: bool) -> bool {
        let panel = self.fullscreen_panel(area);
        let bottom = if shown {
            panel.bottom + self.s(4)
        } else {
            self.s(8)
        };
        inside(
            RECT {
                top: 0,
                bottom,
                ..panel
            },
            x,
            y,
        )
    }

    pub unsafe fn paint_fullscreen_controls(&self, dc: HDC, area: RECT, hovered: Button) {
        rounded(
            dc,
            self.fullscreen_panel(area),
            self.s(12),
            TITLE,
            Some(BORDER),
        );
        let (controls, disconnect) = self.fullscreen_buttons(area);
        self.action(dc, controls, "串流控制", hovered == Button::Controls, true);
        self.action(dc, disconnect, "断开连接", hovered == Button::Close, false);
    }

    unsafe fn action(&self, dc: HDC, area: RECT, label: &str, focused: bool, menu: bool) {
        let color = if focused { ACCENT } else { FG };
        rounded(
            dc,
            area,
            self.s(8),
            if focused { CARD } else { TITLE },
            Some(if focused { ACCENT } else { BORDER }),
        );
        if menu {
            let x = area.right - self.s(13);
            let y = (area.top + area.bottom) / 2;
            let arrow = self.s(3);
            line(dc, (x - arrow, y - 1), (x, y + arrow - 1), color);
            line(dc, (x, y + arrow - 1), (x + arrow + 1, y - 2), color);
        }
        let label_area = RECT {
            right: area.right - if menu { self.s(15) } else { 0 },
            ..area
        };
        text(dc, label_area, self.title, label, color, DT_CENTER);
    }

    fn title_controls(&self, area: RECT) -> RECT {
        let right = self.title_button(area, Button::Minimize).left - self.s(9);
        rect(right - self.s(94), self.s(7), self.s(94), self.s(30))
    }

    pub fn menu_anchor(&self, area: RECT, fullscreen: bool) -> (i32, i32) {
        let control = if fullscreen {
            self.fullscreen_buttons(area).0
        } else {
            self.title_controls(area)
        };
        (control.left, control.bottom + self.s(3))
    }

    pub fn fullscreen_panel(&self, area: RECT) -> RECT {
        let width = self.s(216);
        rect(
            (area.left + area.right - width) / 2,
            self.s(5),
            width,
            self.s(41),
        )
    }

    pub fn performance_panel(&self, area: RECT, toolbar: Option<RECT>) -> Option<RECT> {
        let margin = self.s(12);
        let width = self.s(318).min(area.right - area.left - 2 * margin);
        let height = self.s(94);
        let mut top = area.top;
        if let Some(toolbar) = toolbar {
            if toolbar.left < area.left + margin + width {
                top = top.max(toolbar.bottom);
            }
        }
        top += margin;
        (width >= self.s(240) && top + height + margin <= area.bottom)
            .then(|| rect(area.left + margin, top, width, height))
    }

    pub unsafe fn paint_performance(&self, dc: HDC, panel: RECT, lines: &[String; 4]) {
        rounded(dc, panel, self.s(8), TITLE, Some(BORDER));
        for (index, line) in lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let left = panel.left + self.s(12);
            let row = rect(
                left,
                panel.top + self.s(6 + 20 * index as i32),
                panel.right - left - self.s(10),
                self.s(20),
            );
            let (font, color) = if index == 0 {
                (self.title, ACCENT)
            } else {
                (self.body, FG)
            };
            text(dc, row, font, line, color, DT_LEFT);
        }
    }

    pub fn microphone_panel(&self, area: RECT) -> RECT {
        rect(
            area.right - self.s(154),
            area.bottom - self.s(39),
            self.s(142),
            self.s(27),
        )
    }

    pub unsafe fn paint_microphone(&self, dc: HDC, panel: RECT, label: &str) {
        rounded(dc, panel, self.s(8), TITLE, Some(BORDER));
        text(dc, panel, self.body, label, ACCENT, DT_CENTER);
    }

    fn fullscreen_buttons(&self, area: RECT) -> (RECT, RECT) {
        let panel = self.fullscreen_panel(area);
        let width = self.s(96);
        let top = panel.top + self.s(6);
        (
            rect(panel.left + self.s(8), top, width, self.s(29)),
            rect(panel.right - self.s(8) - width, top, width, self.s(29)),
        )
    }

    pub unsafe fn paint_wait(
        &self,
        dc: HDC,
        viewport: RECT,
        phase: loading::Phase,
        failure: Option<&str>,
        tick: u8,
        hovered: Button,
    ) {
        loading::paint(
            dc,
            viewport,
            self.dpi,
            self.heading,
            self.body,
            self.title,
            self.waiting,
            phase,
            failure,
            tick,
            hovered == Button::Leave,
        );
    }

    pub unsafe fn paint_video_matte(dc: HDC, viewport: RECT) {
        fill(dc, viewport, VIDEO_MATTE);
    }

    fn title_button(&self, area: RECT, button: Button) -> RECT {
        let step = self.s(38);
        let offset = match button {
            Button::Close => 1,
            Button::Maximize => 2,
            _ => 3,
        };
        rect(
            area.right - self.s(5) - offset * step,
            self.s(7),
            self.s(35),
            self.s(30),
        )
    }

    fn s(&self, logical: i32) -> i32 {
        scale(self.dpi, logical)
    }
}

fn dark_appearance() -> bool {
    match std::env::var("PIULINK_PLAYER_APPEARANCE").as_deref() {
        Ok("dark") => return true,
        Ok("light") => return false,
        _ => {}
    }
    let mut light = 1u32;
    let mut size = std::mem::size_of_val(&light) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::core::w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            windows_sys::core::w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    result == ERROR_SUCCESS && light == 0
}

pub(super) unsafe fn animations_enabled() -> bool {
    let mut enabled = 1i32;
    let _ = SystemParametersInfoW(
        SPI_GETCLIENTAREAANIMATION,
        0,
        (&mut enabled as *mut i32).cast(),
        0,
    );
    enabled != 0
}

impl Drop for Chrome {
    fn drop(&mut self) {
        unsafe {
            for font in [self.title, self.body, self.heading] {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
        }
    }
}

pub unsafe fn work_area(window: HWND, info: &mut MINMAXINFO) {
    let dpi = GetDpiForWindow(window).max(96) as i32;
    info.ptMinTrackSize.x = scale(dpi, 330);
    info.ptMinTrackSize.y = scale(dpi, 370);
    let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
    let mut data = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut data) != 0 {
        info.ptMaxPosition.x = data.rcWork.left - data.rcMonitor.left;
        info.ptMaxPosition.y = data.rcWork.top - data.rcMonitor.top;
        info.ptMaxSize.x = data.rcWork.right - data.rcWork.left;
        info.ptMaxSize.y = data.rcWork.bottom - data.rcWork.top;
    }
}

pub(super) fn title_height(dpi: i32) -> i32 {
    scale(dpi, TITLE_HEIGHT)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
pub(super) const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}
pub(super) fn scale(dpi: i32, value: i32) -> i32 {
    value * dpi / 96
}
pub(super) fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
pub(super) fn inside(rect: RECT, x: i32, y: i32) -> bool {
    (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
}

pub(super) unsafe fn fill(dc: HDC, rect: RECT, color: u32) {
    let brush = CreateSolidBrush(color);
    FillRect(dc, &rect, brush);
    DeleteObject(brush);
}

pub(super) unsafe fn rounded(dc: HDC, rect: RECT, radius: i32, color: u32, outline: Option<u32>) {
    let brush = CreateSolidBrush(color);
    let pen = outline.map(|color| CreatePen(PS_SOLID, 1, color));
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, pen.unwrap_or_else(|| GetStockObject(NULL_PEN)));
    RoundRect(
        dc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        radius,
        radius,
    );
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    if let Some(pen) = pen {
        DeleteObject(pen);
    }
    DeleteObject(brush);
}

pub(super) unsafe fn monitor(dc: HDC, tile: RECT, corner: i32) {
    rounded(dc, tile, corner, ACCENT, None);
    let width = tile.right - tile.left;
    let x = tile.left + width / 2;
    let top = tile.top + width / 4;
    let screen = rect(x - width / 4, top, width / 2, width * 2 / 5);
    rounded(dc, screen, corner / 3, TITLE, None);
    let y = screen.bottom + (width / 14).max(1);
    line(dc, (x - width / 9, y), (x + width / 9 + 1, y), TITLE);
}

unsafe fn line(dc: HDC, (x, y): (i32, i32), (end_x, end_y): (i32, i32), color: u32) {
    let pen = CreatePen(PS_SOLID, 1, color);
    let old = SelectObject(dc, pen);
    MoveToEx(dc, x, y, null_mut());
    LineTo(dc, end_x, end_y);
    SelectObject(dc, old);
    DeleteObject(pen);
}

pub(super) unsafe fn text(
    dc: HDC,
    mut rect: RECT,
    font: HFONT,
    value: &str,
    color: u32,
    align: u32,
) {
    if font.is_null() || rect.left >= rect.right {
        return;
    }
    let old = SelectObject(dc, font);
    let mode = SetBkMode(dc, TRANSPARENT as i32);
    let previous_color = SetTextColor(dc, color);
    DrawTextW(
        dc,
        wide(value).as_ptr(),
        -1,
        &mut rect,
        align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SetTextColor(dc, previous_color);
    SetBkMode(dc, mode);
    SelectObject(dc, old);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_keeps_window_commands_and_video_separate_at_supported_scales() {
        for dpi in [96, 144, 192] {
            let chrome = Chrome {
                dpi,
                title: null_mut(),
                body: null_mut(),
                heading: null_mut(),
                waiting: loading::Palette::new(false),
            };
            let s = |value| scale(dpi, value);
            let area = rect(0, 0, s(330), s(370));
            let viewport = chrome.viewport(area, false);
            assert_eq!(viewport.top, s(44));
            assert_eq!(chrome.viewport(area, true).top, 0);
            let controls = chrome.title_controls(area);
            assert!(controls.left > s(106));
            assert!(controls.right < chrome.title_button(area, Button::Minimize).left);
            let center = |bounds: RECT| {
                (
                    (bounds.left + bounds.right) / 2,
                    (bounds.top + bounds.bottom) / 2,
                )
            };
            let maximize = center(chrome.title_button(area, Button::Maximize));
            let controls = center(controls);
            let hit = |(x, y), fullscreen, maximized, playing| {
                chrome.hit(area, x, y, fullscreen, maximized, playing) as u32
            };
            assert_eq!(hit(maximize, false, false, false), HTMAXBUTTON);
            assert_eq!(hit(maximize, false, true, true), HTMAXBUTTON);
            assert_eq!(hit(controls, false, false, true), HTCLIENT);
            assert_eq!(hit(controls, false, false, false), HTCAPTION);
            assert_eq!(hit((s(52), s(20)), false, false, true), HTCAPTION);
            assert_eq!(hit((s(50), s(80)), false, false, true), HTCLIENT);
            assert_eq!(hit((0, 0), false, false, true), HTTOPLEFT);
            assert_eq!(
                hit((area.right - 1, area.bottom - 1), false, false, true),
                HTBOTTOMRIGHT
            );
            assert_eq!(
                hit((area.right - 1, area.bottom - 1), false, true, true),
                HTCLIENT
            );
            assert_eq!(hit((0, 0), true, false, true), HTCLIENT);
        }
    }
}
