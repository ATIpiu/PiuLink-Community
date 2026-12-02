use crate::chrome::{fill, inside, monitor, rect, rgb, rounded, scale, text};
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

const CANVAS: u32 = rgb(19, 32, 34);
const CARD: u32 = rgb(24, 61, 59);
const BORDER: u32 = rgb(58, 100, 92);
const ACCENT: u32 = rgb(151, 238, 195);
const INK: u32 = rgb(21, 48, 48);
const TEXT: u32 = rgb(244, 253, 248);
const MUTED: u32 = rgb(187, 215, 208);

struct Layout {
    card: RECT,
    badge: RECT,
    heading: RECT,
    phase: RECT,
    progress: RECT,
    leave: RECT,
}

impl Layout {
    fn new(viewport: RECT, dpi: i32) -> Option<Self> {
        let s = |n| scale(dpi, n);
        let width = s(436).min(viewport.right - viewport.left - s(24));
        let height = s(216).min(viewport.bottom - viewport.top - s(16));
        if width < s(248) || height < s(206) {
            return None;
        }
        let left = viewport.left + (viewport.right - viewport.left - width) / 2;
        let top = viewport.top + (viewport.bottom - viewport.top - height) / 2;
        let padding = s(26);
        let content = width - 2 * padding;
        let x = left + padding;
        let badge_top = top + s(19);
        let progress_top = top + height - s(77);
        let phase_top = badge_top + s(50);
        Some(Self {
            card: rect(left, top, width, height),
            badge: rect(x, badge_top, s(42), s(42)),
            heading: rect(x + s(56), badge_top - s(4), content - s(56), s(50)),
            phase: rect(x, phase_top, content, progress_top - phase_top - s(4)),
            progress: rect(x, progress_top, content, s(4)),
            leave: rect(x, top + height - s(57), s(120), s(36)),
        })
    }
}

pub(super) fn leave_contains(viewport: RECT, dpi: i32, x: i32, y: i32) -> bool {
    Layout::new(viewport, dpi).is_some_and(|layout| inside(layout.leave, x, y))
}

pub(super) unsafe fn paint(
    dc: HDC,
    viewport: RECT,
    dpi: i32,
    heading: HFONT,
    body: HFONT,
    action: HFONT,
    phase: &str,
    failure: Option<&str>,
    tick: u8,
    hovered: bool,
) {
    let Some(layout) = Layout::new(viewport, dpi) else {
        fill(dc, viewport, CANVAS);
        return;
    };
    let s = |n| scale(dpi, n);
    let draw = |dc| {
        fill(dc, layout.card, CANVAS);
        rounded(dc, layout.card, s(26), CARD, Some(BORDER));
        monitor(dc, layout.badge, s(14));
        let (title, button) = if failure.is_some() {
            ("连接未完成", "返回设备")
        } else {
            ("正在连接远程桌面", "取消连接")
        };
        paragraph(dc, layout.heading, heading, title, TEXT, true);
        paragraph(
            dc,
            layout.phase,
            body,
            failure.unwrap_or(phase),
            MUTED,
            false,
        );
        if failure.is_none() {
            let track = layout.progress;
            rounded(dc, track, s(4), BORDER, None);
            let width = track.right - track.left;
            let indicator = width / 4;
            let step = i32::from(tick) % 16;
            let offset = (width - indicator) * step.min(16 - step) / 8;
            rounded(
                dc,
                rect(track.left + offset, track.top, indicator, s(4)),
                s(4),
                ACCENT,
                None,
            );
        }
        let primary = failure.is_some() || hovered;
        rounded(
            dc,
            layout.leave,
            s(12),
            if primary { ACCENT } else { CARD },
            Some(if primary { ACCENT } else { BORDER }),
        );
        text(
            dc,
            layout.leave,
            action,
            button,
            if primary { INK } else { TEXT },
            DT_CENTER,
        );
    };
    // Keep the previous card pixels visible until the replacement is ready.
    // A timer tick must not expose the canvas between clearing and redrawing the card.
    let saved = SaveDC(dc);
    if saved != 0 {
        ExcludeClipRect(
            dc,
            layout.card.left,
            layout.card.top,
            layout.card.right,
            layout.card.bottom,
        );
    }
    fill(dc, viewport, CANVAS);
    if saved != 0 {
        RestoreDC(dc, saved);
    }
    if !buffered(dc, layout.card, &draw) {
        draw(dc);
    }
}

unsafe fn buffered(dc: HDC, area: RECT, draw: &impl Fn(HDC)) -> bool {
    let memory = CreateCompatibleDC(dc);
    if memory.is_null() {
        return false;
    }
    let width = area.right - area.left;
    let height = area.bottom - area.top;
    let bitmap = CreateCompatibleBitmap(dc, width, height);
    let mut result = false;
    if !bitmap.is_null() {
        let previous = SelectObject(memory, bitmap);
        if !previous.is_null() {
            if SetWindowOrgEx(memory, area.left, area.top, null_mut()) != 0 {
                draw(memory);
                result = BitBlt(
                    dc, area.left, area.top, width, height, memory, area.left, area.top, SRCCOPY,
                ) != 0;
            }
            SelectObject(memory, previous);
        }
        DeleteObject(bitmap);
    }
    DeleteDC(memory);
    result
}

unsafe fn paragraph(dc: HDC, mut area: RECT, font: HFONT, value: &str, color: u32, center: bool) {
    if font.is_null() {
        return;
    }
    let value: Vec<u16> = value.encode_utf16().collect();
    let font = SelectObject(dc, font);
    let mode = SetBkMode(dc, TRANSPARENT as i32);
    let previous_color = SetTextColor(dc, color);
    let format = DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL;
    if center {
        let mut measured = area;
        DrawTextW(
            dc,
            value.as_ptr(),
            value.len() as i32,
            &mut measured,
            format | DT_CALCRECT,
        );
        area.top += ((area.bottom - area.top - (measured.bottom - measured.top)) / 2).max(0);
    }
    DrawTextW(dc, value.as_ptr(), value.len() as i32, &mut area, format);
    SetTextColor(dc, previous_color);
    SetBkMode(dc, mode);
    SelectObject(dc, font);
}

#[cfg(test)]
mod tests;
