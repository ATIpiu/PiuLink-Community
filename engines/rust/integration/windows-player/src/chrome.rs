use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::{
        Dwm::{
            DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
            DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND,
        },
        Gdi::*,
    },
    UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

const TITLE: u32 = rgb(19, 48, 48);
const CANVAS: u32 = rgb(15, 34, 35);
const CARD: u32 = rgb(25, 62, 59);
const BORDER: u32 = rgb(59, 94, 86);
const ACCENT: u32 = rgb(151, 238, 195);
const FG: u32 = rgb(244, 253, 248);
const MUTED: u32 = rgb(176, 207, 202);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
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
        }
    }

    pub fn viewport(&self, mut area: RECT, fullscreen: bool) -> RECT {
        if !fullscreen {
            area.top = self.s(40);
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
        let (corners, border) = if fullscreen {
            (DWMWCP_DONOTROUND, DWMWA_COLOR_NONE)
        } else {
            (DWMWCP_ROUND, BORDER)
        };
        for (property, value) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, corners as u32),
            (DWMWA_BORDER_COLOR, border),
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
        if !fullscreen && (0..self.s(40)).contains(&y) {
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
        if loading && inside(self.card(self.viewport(area, fullscreen)).1, x, y) {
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
        if y < self.s(40) && self.button(area, (x, y), false, !playing, false) == Button::None {
            HTCAPTION as i32
        } else {
            HTCLIENT as i32
        }
    }

    pub unsafe fn paint_title(
        &self,
        dc: HDC,
        area: RECT,
        hovered: Button,
        maximized: bool,
        playing: bool,
    ) {
        let s = |n| self.s(n);
        let bottom = s(40);
        fill(dc, RECT { bottom, ..area }, TITLE);
        fill(
            dc,
            RECT {
                top: bottom - 1,
                bottom,
                ..area
            },
            BORDER,
        );
        monitor(dc, rect(s(17), s(10), s(20), s(20)), s(5));
        text(
            dc,
            rect(s(47), 0, s(175), bottom),
            self.title,
            "PiuLink  ·  远程桌面",
            FG,
            DT_LEFT,
        );
        if playing {
            self.action(
                dc,
                self.title_controls(area),
                "串流控制",
                hovered == Button::Controls,
            );
        }
        for button in [Button::Minimize, Button::Maximize, Button::Close] {
            let region = self.title_button(area, button);
            if hovered == button {
                fill(
                    dc,
                    region,
                    if button == Button::Close {
                        rgb(151, 57, 62)
                    } else {
                        CARD
                    },
                );
            }
            let x = (region.left + region.right) / 2;
            let y = (region.top + region.bottom) / 2;
            let e = s(5);
            match button {
                Button::Minimize => line(dc, (x - e, y + e - 1), (x + e + 1, y + e - 1), FG),
                Button::Maximize => {
                    if maximized {
                        rounded(
                            dc,
                            rect(x - e + 2, y - e - 2, e * 2, e * 2),
                            1,
                            TITLE,
                            Some(FG),
                        );
                    }
                    rounded(dc, rect(x - e, y - e, e * 2, e * 2), 1, TITLE, Some(FG));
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
        self.action(dc, controls, "串流控制", hovered == Button::Controls);
        self.action(dc, disconnect, "断开连接", hovered == Button::Close);
    }

    unsafe fn action(&self, dc: HDC, area: RECT, label: &str, focused: bool) {
        rounded(
            dc,
            area,
            self.s(8),
            if focused { CARD } else { TITLE },
            Some(if focused { ACCENT } else { BORDER }),
        );
        text(
            dc,
            area,
            self.title,
            label,
            if focused { ACCENT } else { FG },
            DT_CENTER,
        );
    }

    fn title_controls(&self, area: RECT) -> RECT {
        rect(area.right - self.s(226), self.s(7), self.s(86), self.s(26))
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

    pub fn fps_panel(&self, area: RECT) -> RECT {
        rect(
            area.left + self.s(12),
            area.top + self.s(12),
            self.s(95),
            self.s(27),
        )
    }

    pub unsafe fn paint_fps(&self, dc: HDC, panel: RECT, fps: f64) {
        rounded(dc, panel, self.s(8), TITLE, Some(BORDER));
        text(
            dc,
            panel,
            self.body,
            &format!("{fps:.1} FPS"),
            FG,
            DT_CENTER,
        );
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
        phase: &str,
        failure: Option<&str>,
        tick: u8,
        hovered: Button,
    ) {
        let s = |n| self.s(n);
        fill(dc, viewport, CANVAS);
        let (card, leave) = self.card(viewport);
        rounded(dc, card, s(21), CARD, Some(BORDER));
        let x = (card.left + card.right) / 2;
        monitor(dc, rect(x - s(25), card.top + s(25), s(50), s(50)), s(14));
        let heading = if failure.is_some() {
            "连接未完成"
        } else {
            "正在连接远端桌面"
        };
        text(
            dc,
            rect(
                card.left + s(20),
                card.top + s(90),
                card.right - card.left - s(40),
                s(36),
            ),
            self.heading,
            heading,
            FG,
            DT_CENTER,
        );
        text(
            dc,
            rect(
                card.left + s(22),
                card.top + s(132),
                card.right - card.left - s(44),
                s(26),
            ),
            self.body,
            failure.unwrap_or(phase),
            MUTED,
            DT_CENTER,
        );
        if failure.is_none() {
            for index in 0..4 {
                let segment = rect(x - s(35) + s(index * 19), card.top + s(180), s(13), s(4));
                rounded(
                    dc,
                    segment,
                    s(4),
                    if tick % 4 == index as u8 {
                        ACCENT
                    } else {
                        BORDER
                    },
                    None,
                );
            }
        }
        let highlight = hovered == Button::Leave;
        rounded(
            dc,
            leave,
            s(10),
            if highlight { BORDER } else { CARD },
            Some(if highlight { ACCENT } else { MUTED }),
        );
        text(
            dc,
            leave,
            self.title,
            if failure.is_some() {
                "返回设备"
            } else {
                "取消连接"
            },
            FG,
            DT_CENTER,
        );
    }

    fn title_button(&self, area: RECT, button: Button) -> RECT {
        let width = self.s(43);
        let offset = match button {
            Button::Close => 1,
            Button::Maximize => 2,
            _ => 3,
        };
        rect(area.right - offset * width, 0, width, self.s(39))
    }

    fn card(&self, viewport: RECT) -> (RECT, RECT) {
        let width = self
            .s(450)
            .min((viewport.right - viewport.left - 24).max(1));
        let height = self.s(280);
        let left = (viewport.right + viewport.left - width) / 2;
        let top = ((viewport.bottom + viewport.top - height) / 2).max(viewport.top + self.s(8));
        (
            rect(left, top, width, height),
            rect(
                left + (width - self.s(116)) / 2,
                top + self.s(217),
                self.s(116),
                self.s(36),
            ),
        )
    }

    fn s(&self, logical: i32) -> i32 {
        scale(self.dpi, logical)
    }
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
    info.ptMinTrackSize.x = scale(dpi, 500);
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

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}
fn scale(dpi: i32, value: i32) -> i32 {
    value * dpi / 96
}
fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
fn inside(rect: RECT, x: i32, y: i32) -> bool {
    (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
}

unsafe fn fill(dc: HDC, rect: RECT, color: u32) {
    let brush = CreateSolidBrush(color);
    FillRect(dc, &rect, brush);
    DeleteObject(brush);
}

unsafe fn rounded(dc: HDC, rect: RECT, radius: i32, color: u32, outline: Option<u32>) {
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

unsafe fn monitor(dc: HDC, tile: RECT, corner: i32) {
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

unsafe fn text(dc: HDC, mut rect: RECT, font: HFONT, value: &str, color: u32, align: u32) {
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
