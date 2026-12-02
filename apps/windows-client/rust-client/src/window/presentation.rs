use super::*;
use windows_sys::Win32::UI::Controls::{
    ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, ODT_BUTTON, ODT_LISTBOX,
};

pub(super) unsafe fn animations_enabled() -> bool {
    let mut enabled: i32 = 0;
    SystemParametersInfoW(
        SPI_GETCLIENTAREAANIMATION,
        0,
        (&mut enabled as *mut i32).cast(),
        0,
    ) != 0
        && enabled != 0
}

impl Window {
    pub(super) unsafe fn tick_connection_progress(&mut self) {
        if self.connection_banner
            && self.page == Page::Home
            && self.animate_connection
            && !self.cancelling_stream()
            && IsIconic(self.root) == 0
        {
            self.connection_tick = self.connection_tick.wrapping_add(1);
            let frame = Layout::read(self.root, self.fonts.dpi);
            let track = frame.connection_progress();
            if track.w >= 36 {
                InvalidateRect(self.root, &track.rect(frame.dpi), 0);
            }
        }
    }

    pub(super) unsafe fn paint(&self) {
        let mut paint = PAINTSTRUCT::default();
        let dc = BeginPaint(self.root, &mut paint);
        if dc.is_null() {
            return;
        }
        let brushes = self.brushes.borrow();
        let colors = brushes.colors;
        let frame = Layout::read(self.root, self.fonts.dpi);
        let progress = (self.page == Page::Home && self.connection_banner)
            .then(|| frame.connection_progress());
        if let Some(track) = progress.filter(|track| track.w >= 36) {
            let track = track.rect(frame.dpi);
            if paint.rcPaint.left >= track.left
                && paint.rcPaint.right <= track.right
                && paint.rcPaint.top >= track.top
                && paint.rcPaint.bottom <= track.bottom
            {
                draw_connection_progress(dc, track, self.connection_tick, &brushes);
                EndPaint(self.root, &paint);
                return;
            }
        }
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
        FillRect(dc, &paint.rcPaint, brushes.canvas);
        FillRect(dc, &rect(0, 0, rail, height), brushes.rail);

        let brand = rect(25, 23, 32, 32);
        style::rounded(dc, brand, 10 * dpi / 96, colors.accent, None);
        style::monitor(
            dc,
            Bounds::new(31, 30, 20, 13),
            dpi,
            colors.accent,
            colors.rail,
        );
        style::label(
            dc,
            rect(69, 22, rail - 85, 33),
            "PiuLink",
            self.fonts.emphasis,
            colors.rail_text,
            DT_LEFT,
        );
        let y = 173 * dpi / 96;
        style::stroke(
            dc,
            (22 * dpi / 96, y),
            ((rail - 22) * dpi / 96, y),
            1,
            colors.border,
        );
        style::label(
            dc,
            rect(25, height - 124, rail - 47, 21),
            "本机 · PiuLink 整合端",
            self.fonts.small,
            colors.rail_muted,
            DT_LEFT,
        );
        if self.visible.is_empty() {
            style::label(
                dc,
                rect(25, 232, rail - 50, 23),
                "暂无设备",
                self.fonts.body,
                colors.rail_muted,
                DT_LEFT,
            );
        }

        match self.page {
            Page::Home => {
                card(main, 115, body, 200, colors.hero, None);
                let art_x = width - 158;
                let art_y = 156;
                card(art_x - 11, art_y, 100, 111, colors.rail_light, None);
                style::monitor(
                    dc,
                    Bounds::new(art_x, art_y + 19, 77, 52),
                    dpi,
                    colors.rail,
                    colors.accent,
                );
                if let Some(track) = progress.filter(|track| track.w >= 36) {
                    draw_connection_progress(dc, track.rect(dpi), self.connection_tick, &brushes);
                }
                let apps_y = history::home_apps_y(!self.recent_targets.is_empty());
                card(
                    main,
                    apps_y,
                    body,
                    height - apps_y - 111,
                    colors.card,
                    Some(colors.border),
                );
                if self.app_rows.is_empty() {
                    style::label(
                        dc,
                        rect(main + 21, apps_y + 54, body - 42, 26),
                        self.empty_apps_hint(),
                        self.fonts.body,
                        colors.muted,
                        DT_LEFT,
                    );
                }
            }
            Page::Settings => card(
                main,
                112,
                body,
                height - 226,
                colors.card,
                Some(colors.border),
            ),
            Page::Add => card(main, 112, body, 281, colors.card, Some(colors.border)),
        }
        let y = height - 54;
        style::stroke(
            dc,
            (main * dpi / 96, y * dpi / 96),
            ((width - 30) * dpi / 96, y * dpi / 96),
            1,
            colors.border,
        );
        EndPaint(self.root, &paint);
    }

    pub(super) unsafe fn draw_item(&self, item: &DRAWITEMSTRUCT) -> bool {
        let brushes = self.brushes.borrow();
        let colors = brushes.colors;
        if item.CtlType == ODT_BUTTON {
            let mut rect = item.rcItem;
            let id = item.CtlID as u16;
            let connect_cancel = id == CANCEL && self.connection_banner && self.page == Page::Home;
            let active_tab = (id == HOME && self.page == Page::Home)
                || (id == SETTINGS && self.page == Page::Settings);
            let rail_button = matches!(id, HOME | SETTINGS | LOAD | DISCOVER | HOST);
            let primary = matches!(id, STREAM | SAVE | SAVE_SETTINGS | ADD);
            let active_filter = (id == APPS_ALL && self.app_view == AppView::All)
                || (id == APPS_RECENT && self.app_view == AppView::Recent)
                || (id == APPS_FAVORITES && self.app_view == AppView::Favorites);
            let preset = preset_index(id);
            let active_preset = preset.is_some_and(|(resolution, index)| {
                if resolution {
                    get_text(self.controls.resolution).trim() == RESOLUTION_PRESETS[index].1
                } else {
                    get_text(self.controls.fps).trim() == FPS_PRESETS[index]
                }
            });
            let background = if rail_button {
                brushes.rail
            } else if id == STREAM || id == FILE_TRANSFER || connect_cancel {
                brushes.hero
            } else if preset.is_some()
                || matches!(
                    id,
                    SAVE | REMOVE
                        | SAVE_SETTINGS
                        | LOAD_APPS
                        | SELECTED_APP
                        | APPS_ALL
                        | APPS_RECENT
                        | APPS_FAVORITES
                        | APP_FAVORITE
                )
            {
                brushes.card
            } else {
                brushes.canvas
            };
            FillRect(item.hDC, &rect, background);
            let pressed = item.itemState & ODS_SELECTED != 0;
            let disabled = item.itemState & ODS_DISABLED != 0;
            let (fill, color, line) = if active_tab || id == HOST {
                (colors.rail_light, colors.accent, Some(colors.border))
            } else if rail_button {
                (
                    colors.rail,
                    colors.rail_muted,
                    if id == DISCOVER {
                        Some(colors.rail_light)
                    } else {
                        None
                    },
                )
            } else if id == FILE_TRANSFER || connect_cancel {
                (colors.rail_light, colors.rail_text, Some(colors.border))
            } else if primary {
                (colors.accent, colors.on_accent, None)
            } else if active_preset || active_filter {
                (colors.selected, colors.on_selected, Some(colors.border))
            } else {
                (colors.card, colors.ink, Some(colors.border))
            };
            let fill = if pressed {
                if rail_button || id == FILE_TRANSFER || connect_cancel {
                    colors.rail_light
                } else {
                    colors.selected
                }
            } else {
                fill
            };
            let color = if disabled {
                if rail_button || id == FILE_TRANSFER || connect_cancel {
                    colors.rail_muted
                } else if primary {
                    colors.on_accent
                } else {
                    colors.muted
                }
            } else if pressed && !rail_button && id != FILE_TRANSFER && !connect_cancel {
                colors.on_selected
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
            FillRect(item.hDC, &rect, brushes.rail);
            let card = RECT {
                bottom: rect.bottom - px(5),
                ..rect
            };
            if selected {
                style::rounded(item.hDC, card, px(10), colors.rail_light, None);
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
                    colors.accent
                } else {
                    colors.rail_light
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
                    colors.rail
                } else {
                    colors.rail_muted
                },
                None,
            );
            style::stroke(
                item.hDC,
                (icon.left + px(12), icon.bottom - px(6)),
                (icon.right - px(12), icon.bottom - px(6)),
                1,
                if selected {
                    colors.rail
                } else {
                    colors.rail_muted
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
                colors.rail_text,
                DT_LEFT,
            );
            style::label(
                item.hDC,
                line(28, 47),
                safe_address(&device.address),
                self.fonts.small,
                colors.rail_muted,
                DT_LEFT,
            );
        } else if let Some(app) = self.app_rows.get(item.itemID as usize) {
            FillRect(item.hDC, &rect, brushes.card);
            if selected {
                style::rounded(item.hDC, rect, px(8), colors.selected, None);
            }
            let favorite = self.app_is_favorite(app);
            let label = RECT {
                left: rect.left + px(12),
                right: rect.right - px(if favorite { 36 } else { 8 }),
                ..rect
            };
            let text_color = if selected {
                colors.on_selected
            } else {
                colors.ink
            };
            style::label(
                item.hDC,
                label,
                &app.name,
                self.fonts.body,
                text_color,
                DT_LEFT,
            );
            if favorite {
                style::label(
                    item.hDC,
                    RECT {
                        left: rect.right - px(33),
                        right: rect.right - px(7),
                        ..rect
                    },
                    "★",
                    self.fonts.body,
                    text_color,
                    DT_CENTER,
                );
            }
        }
        if item.itemState & ODS_FOCUS != 0 && item.itemState & ODS_NOFOCUSRECT == 0 {
            let mut focus = rect;
            InflateRect(&mut focus, -3, -3);
            DrawFocusRect(item.hDC, &focus);
        }
        true
    }
}

unsafe fn draw_connection_progress(dc: HDC, track: RECT, tick: u8, brushes: &Brushes) {
    let colors = brushes.colors;
    let height = track.bottom - track.top;
    let width = track.right - track.left;
    let moving_width = width / 4;
    let step = i32::from(tick) % 16;
    let offset = (width - moving_width) * step.min(16 - step) / 8;
    let marker = RECT {
        left: track.left + offset,
        right: track.left + offset + moving_width,
        ..track
    };
    FillRect(dc, &track, brushes.hero);
    let outline = colors.high_contrast.then_some(colors.border);
    style::rounded(dc, track, height, colors.rail_light, outline);
    style::rounded(dc, marker, height, colors.accent, outline);
}

pub(super) unsafe fn control_color(
    brushes: &Brushes,
    message: u32,
    dc: HDC,
    handle: HWND,
) -> HBRUSH {
    let colors = brushes.colors;
    let (text, background, brush) = match GetDlgCtrlID(handle) as u16 {
        DEVICES | DEVICES_LABEL => (colors.rail_muted, colors.rail, brushes.rail),
        SELECTED_DEVICE => (colors.rail_text, colors.hero, brushes.hero),
        SELECTED_DETAIL => (colors.rail_muted, colors.hero, brushes.hero),
        CONNECTION_HEADING => (
            if colors.high_contrast {
                colors.rail_text
            } else {
                colors.accent
            },
            colors.hero,
            brushes.hero,
        ),
        CONNECTION_STATUS => (colors.rail_muted, colors.hero, brushes.hero),
        TITLE | RECENT_DEVICES_LABEL => (colors.ink, colors.canvas, brushes.canvas),
        SUBTITLE | STATUS => (colors.muted, colors.canvas, brushes.canvas),
        _ => (colors.ink, colors.card, brushes.card),
    };
    SetTextColor(dc, text);
    SetBkColor(dc, background);
    if message == WM_CTLCOLORSTATIC {
        SetBkMode(dc, TRANSPARENT as i32);
    }
    brush
}
