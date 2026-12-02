use super::*;
use windows_sys::Win32::UI::Controls::{
    ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, ODT_BUTTON, ODT_LISTBOX,
};

impl Window {
    pub(super) unsafe fn paint(&self) {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(self.root, &mut paint);
        if dc.is_null() {
            return;
        }
        let frame = Layout::read(self.root, self.fonts.dpi);
        let Layout {
            dpi,
            width,
            height,
            rail,
            main,
            body,
        } = frame;
        let rect = |x, y, w, h| Bounds::new(x, y, w, h).rect(dpi);
        let card = |x, y, w, h, fill, border| {
            style::rounded(dc, rect(x, y, w, h), 17 * dpi / 96, fill, border);
        };
        FillRect(dc, &paint.rcPaint, self.brushes.canvas);
        FillRect(dc, &rect(0, 0, rail, height), self.brushes.rail);

        let brand = rect(25, 23, 32, 32);
        style::rounded(dc, brand, 10 * dpi / 96, style::ACCENT, None);
        style::monitor(
            dc,
            Bounds::new(31, 30, 20, 13),
            dpi,
            style::ACCENT,
            style::RAIL,
        );
        style::label(
            dc,
            rect(69, 22, rail - 85, 33),
            "PiuLink",
            self.fonts.emphasis,
            style::WHITE,
            DT_LEFT,
        );
        FillRect(
            dc,
            &rect(22, 173, rail - 44, 1),
            GetSysColorBrush(COLOR_3DSHADOW),
        );
        style::label(
            dc,
            rect(25, height - 124, rail - 47, 21),
            "本机 · PiuLink 整合端",
            self.fonts.small,
            style::RAIL_MUTED,
            DT_LEFT,
        );
        if self.visible.is_empty() {
            style::label(
                dc,
                rect(25, 232, rail - 50, 23),
                "暂无设备",
                self.fonts.body,
                style::RAIL_MUTED,
                DT_LEFT,
            );
        }

        match self.page {
            Page::Home => {
                card(main, 115, body, 200, style::HERO, None);
                let art_x = width - 158;
                card(art_x - 11, 156, 100, 111, style::RAIL_LIGHT, None);
                style::monitor(
                    dc,
                    Bounds::new(art_x, 175, 77, 52),
                    dpi,
                    style::RAIL,
                    style::ACCENT,
                );
                card(
                    main,
                    329,
                    body,
                    height - 440,
                    style::WHITE,
                    Some(style::BORDER),
                );
                if self.apps.is_empty() {
                    style::label(
                        dc,
                        rect(main + 21, 383, body - 42, 26),
                        if self.visible.is_empty() {
                            "添加设备后可读取主机发布的应用"
                        } else {
                            "点击「读取应用」查看主机发布的应用"
                        },
                        self.fonts.body,
                        style::MUTED,
                        DT_LEFT,
                    );
                }
            }
            Page::Settings => card(
                main,
                112,
                body,
                height - 226,
                style::WHITE,
                Some(style::BORDER),
            ),
            Page::Add => card(main, 112, body, 281, style::WHITE, Some(style::BORDER)),
        }
        let y = height - 54;
        style::stroke(
            dc,
            (main * dpi / 96, y * dpi / 96),
            ((width - 30) * dpi / 96, y * dpi / 96),
            1,
            style::BORDER,
        );
        EndPaint(self.root, &paint);
    }

    pub(super) unsafe fn draw_item(&self, item: &DRAWITEMSTRUCT) -> bool {
        if item.CtlType == ODT_BUTTON {
            let mut rect = item.rcItem;
            let id = item.CtlID as u16;
            let active_tab = (id == HOME && self.page == Page::Home)
                || (id == SETTINGS && self.page == Page::Settings);
            let rail_button = matches!(id, HOME | SETTINGS | LOAD | DISCOVER | HOST);
            let primary = matches!(id, STREAM | SAVE | SAVE_SETTINGS | ADD);
            let background = if rail_button {
                self.brushes.rail
            } else if id == STREAM || id == FILE_TRANSFER {
                self.brushes.hero
            } else if matches!(id, SAVE | REMOVE | SAVE_SETTINGS | LOAD_APPS | SELECTED_APP) {
                self.brushes.white
            } else {
                self.brushes.canvas
            };
            FillRect(item.hDC, &rect, background);
            let pressed = item.itemState & ODS_SELECTED != 0;
            let disabled = item.itemState & ODS_DISABLED != 0;
            let (fill, color, line) = if active_tab || id == HOST {
                (style::RAIL_LIGHT, style::ACCENT, None)
            } else if rail_button {
                (
                    style::RAIL,
                    style::RAIL_MUTED,
                    if id == DISCOVER {
                        Some(style::RAIL_LIGHT)
                    } else {
                        None
                    },
                )
            } else if id == FILE_TRANSFER {
                (
                    style::RAIL_LIGHT,
                    style::WHITE,
                    Some(style::rgb(73, 120, 107)),
                )
            } else if primary {
                (style::ACCENT, style::INK, None)
            } else {
                (style::WHITE, style::INK, Some(style::BORDER))
            };
            let fill = if pressed {
                if rail_button || id == FILE_TRANSFER {
                    style::RAIL_LIGHT
                } else {
                    style::PALE
                }
            } else {
                fill
            };
            let color = if disabled {
                if rail_button || id == FILE_TRANSFER {
                    style::RAIL_MUTED
                } else {
                    style::MUTED
                }
            } else {
                color
            };
            style::rounded(item.hDC, rect, 10 * self.fonts.dpi / 96, fill, line);
            if matches!(id, HOME | SETTINGS | DISCOVER | HOST) {
                rect.left += 13 * self.fonts.dpi / 96;
            }
            let label = if id == STREAM && self.visible.is_empty() {
                "添加设备".into()
            } else {
                get_text(item.hwndItem)
            };
            let alignment = if matches!(id, HOME | SETTINGS | DISCOVER | HOST) {
                DT_LEFT
            } else {
                DT_CENTER
            };
            style::label(
                item.hDC,
                rect,
                &label,
                if primary {
                    self.fonts.emphasis
                } else {
                    self.fonts.body
                },
                color,
                alignment,
            );
            if item.itemState & ODS_FOCUS != 0 && item.itemState & ODS_NOFOCUSRECT == 0 {
                let mut focus = item.rcItem;
                InflateRect(&mut focus, -4, -4);
                DrawFocusRect(item.hDC, &focus);
            }
            return true;
        }
        if item.CtlType != ODT_LISTBOX || item.itemID == u32::MAX {
            return false;
        }
        let rect = item.rcItem;
        let dpi = self.fonts.dpi;
        let px = |value| value * dpi / 96;
        let selected = item.itemState & ODS_SELECTED != 0;
        if item.CtlID == DEVICES as u32 {
            let Some(device) = self.visible.get(item.itemID as usize) else {
                return false;
            };
            FillRect(item.hDC, &rect, self.brushes.rail);
            let card = RECT {
                bottom: rect.bottom - px(5),
                ..rect
            };
            if selected {
                style::rounded(item.hDC, card, px(10), style::RAIL_LIGHT, None);
            }
            let icon = RECT {
                left: rect.left + px(10),
                top: rect.top + px(10),
                right: rect.left + px(41),
                bottom: rect.top + px(41),
            };
            style::rounded(
                item.hDC,
                icon,
                px(8),
                if selected {
                    style::ACCENT
                } else {
                    style::RAIL_LIGHT
                },
                None,
            );
            let icon_rect = RECT {
                left: icon.left + px(7),
                right: icon.right - px(7),
                top: icon.top + px(8),
                bottom: icon.bottom - px(9),
            };
            style::rounded(
                item.hDC,
                icon_rect,
                px(3),
                if selected {
                    style::RAIL
                } else {
                    style::RAIL_MUTED
                },
                None,
            );
            style::stroke(
                item.hDC,
                (icon.left + px(12), icon.bottom - px(6)),
                (icon.right - px(12), icon.bottom - px(6)),
                1,
                if selected {
                    style::RAIL
                } else {
                    style::RAIL_MUTED
                },
            );
            let line = |top, bottom| RECT {
                left: rect.left + px(50),
                top: rect.top + px(top),
                right: rect.right - px(9),
                bottom: rect.top + px(bottom),
            };
            style::label(
                item.hDC,
                line(5, 30),
                &device.name,
                self.fonts.emphasis,
                style::WHITE,
                DT_LEFT,
            );
            style::label(
                item.hDC,
                line(28, 47),
                safe_address(&device.address),
                self.fonts.small,
                style::RAIL_MUTED,
                DT_LEFT,
            );
        } else if let Some(app) = self.apps.get(item.itemID as usize) {
            FillRect(item.hDC, &rect, self.brushes.white);
            if selected {
                style::rounded(item.hDC, rect, px(8), style::PALE, None);
            }
            let label = RECT {
                left: rect.left + px(12),
                right: rect.right - px(8),
                ..rect
            };
            style::label(item.hDC, label, app, self.fonts.body, style::INK, DT_LEFT);
        }
        if item.itemState & ODS_FOCUS != 0 && item.itemState & ODS_NOFOCUSRECT == 0 {
            let mut focus = rect;
            InflateRect(&mut focus, -3, -3);
            DrawFocusRect(item.hDC, &focus);
        }
        true
    }
}

pub(super) unsafe fn control_color(
    brushes: &Brushes,
    message: u32,
    dc: HDC,
    handle: HWND,
) -> HBRUSH {
    let (text, background, brush) = match GetDlgCtrlID(handle) as u16 {
        DEVICES | DEVICES_LABEL => (style::RAIL_MUTED, style::RAIL, brushes.rail),
        SELECTED_DEVICE => (style::WHITE, style::HERO, brushes.hero),
        SELECTED_DETAIL => (style::RAIL_MUTED, style::HERO, brushes.hero),
        TITLE => (style::INK, style::CANVAS, brushes.canvas),
        SUBTITLE | STATUS => (style::MUTED, style::CANVAS, brushes.canvas),
        _ => (style::INK, style::WHITE, brushes.white),
    };
    SetTextColor(dc, text);
    SetBkColor(dc, background);
    if message == WM_CTLCOLORSTATIC {
        SetBkMode(dc, TRANSPARENT as i32);
    }
    brush
}
