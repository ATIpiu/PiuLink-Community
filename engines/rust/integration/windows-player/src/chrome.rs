use crate::{loading, stream_bar::DisplayItem};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, HWND, RECT},
    Graphics::{
        Dwm::{
            DwmExtendFrameIntoClientArea, DwmIsCompositionEnabled, DwmSetWindowAttribute,
            DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_COLOR_NONE, DWMWA_TEXT_COLOR,
            DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
            DWMWCP_ROUND,
        },
        Gdi::*,
    },
    System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_SZ},
    UI::{Controls::MARGINS, HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
};

const TITLE: u32 = rgb(16, 17, 19);
const VIDEO_MATTE: u32 = rgb(11, 12, 14);
const CARD: u32 = rgb(28, 30, 34);
const CARD_ACTIVE: u32 = rgb(42, 44, 50);
const BORDER: u32 = rgb(52, 54, 60);
const ACCENT: u32 = rgb(242, 242, 245);
const ON_ACCENT: u32 = rgb(20, 21, 23);
const EMERALD: u32 = rgb(48, 209, 88);
const EMERALD_PILL: u32 = rgb(27, 45, 34);
const DANGER: u32 = rgb(255, 105, 97);
const DANGER_PILL: u32 = rgb(54, 32, 32);
const DANGER_PRESSED: u32 = rgb(78, 38, 38);
const FG: u32 = rgb(244, 244, 246);
const MUTED: u32 = rgb(158, 159, 167);
const TAB_ACTIVE_BG: u32 = rgb(34, 39, 46);
const TAB_ACTIVE_BORDER: u32 = rgb(58, 65, 76);
const TAB_HOVER_BG: u32 = rgb(29, 34, 41);
const TAB_HOVER_FG: u32 = rgb(226, 229, 236);
const TAB_DIVIDER: u32 = rgb(46, 49, 56);
const TAB_PENDING_BG: u32 = rgb(24, 39, 48);
const GLACIER: u32 = rgb(142, 197, 208);
const ON_GLACIER: u32 = rgb(15, 28, 34);
const FS_TRACK_BG: u32 = rgb(18, 20, 24);
const TITLE_HEIGHT: i32 = 44;
const MAX_VISIBLE_DISPLAY_SLOTS: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Button {
    #[default]
    None,
    Minimize,
    Maximize,
    Close,
    Leave,
    Controls,
    ExitFullscreen,
    ShowToolbar,
    DismissGuide,
    DisplayTab(i32),
    MoreDisplays,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabDensity {
    Full,
    Short,
    Compact,
}

#[derive(Clone)]
pub(crate) struct ScreenTabSlot {
    pub button: Button,
    pub bounds: RECT,
    pub label: String,
    #[allow(dead_code)]
    pub ordinal: usize,
    pub active: bool,
    pub pending: bool,
    pub show_icon: bool,
}

#[derive(Clone)]
pub(crate) struct TitleTabsLayout {
    pub show_brand_subtitle: bool,
    #[allow(dead_code)]
    pub density: TabDensity,
    pub slots: Vec<ScreenTabSlot>,
}

#[derive(Clone)]
pub(crate) struct FullscreenBarLayout {
    pub panel: RECT,
    pub tab_track: Option<RECT>,
    pub tab_slots: Vec<ScreenTabSlot>,
    pub divider_x: Option<i32>,
    pub exit_fullscreen: RECT,
    pub controls: RECT,
    pub disconnect: RECT,
}

pub struct Chrome {
    dpi: i32,
    title: HFONT,
    body: HFONT,
    heading: HFONT,
    waiting: loading::Palette,
    host_name: Option<String>,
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
            host_name: None,
        }
    }

    pub fn with_host_name(mut self, host_name: Option<String>) -> Self {
        self.host_name = host_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        self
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

    pub(crate) unsafe fn dwm_composition_enabled() -> bool {
    let mut enabled = 0i32;
    DwmIsCompositionEnabled(&mut enabled) >= 0 && enabled != 0
}

pub unsafe fn set_fullscreen(window: HWND, fullscreen: bool) {
        let margins = if fullscreen {
            MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            }
        } else {
            MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 1,
            }
        };
        let _ = DwmExtendFrameIntoClientArea(window, &margins);
        let corners = if fullscreen {
            DWMWCP_DONOTROUND
        } else {
            DWMWCP_ROUND
        };
        let border = if fullscreen { DWMWA_COLOR_NONE } else { BORDER };
        for (property, value) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, corners as u32),
            (DWMWA_BORDER_COLOR, border),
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
        point: (i32, i32),
        fullscreen: bool,
        loading: bool,
        show_toolbar: bool,
        show_guide: bool,
    ) -> Button {
        self.button_with_hud(area, point, fullscreen, loading, show_toolbar, show_guide, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn button_with_hud(
        &self,
        area: RECT,
        point: (i32, i32),
        fullscreen: bool,
        loading: bool,
        show_toolbar: bool,
        show_guide: bool,
        hud: Option<RECT>,
    ) -> Button {
        let screens = crate::stream_bar::capture_display_items();
        let pending = crate::stream_bar::pending_capture_target();
        self.button_with_displays_and_hud(
            area,
            point,
            fullscreen,
            loading,
            show_toolbar,
            show_guide,
            &screens,
            pending,
            hud,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn button_with_displays(
        &self,
        area: RECT,
        point: (i32, i32),
        fullscreen: bool,
        loading: bool,
        show_toolbar: bool,
        show_guide: bool,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
    ) -> Button {
        self.button_with_displays_and_hud(
            area,
            point,
            fullscreen,
            loading,
            show_toolbar,
            show_guide,
            screens,
            pending,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn button_with_displays_and_hud(
        &self,
        area: RECT,
        (x, y): (i32, i32),
        fullscreen: bool,
        loading: bool,
        show_toolbar: bool,
        show_guide: bool,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
        hud: Option<RECT>,
    ) -> Button {
        if !fullscreen && (0..self.s(TITLE_HEIGHT)).contains(&y) {
            for button in [Button::Close, Button::Maximize, Button::Minimize] {
                if inside(self.title_button(area, button), x, y) {
                    return button;
                }
            }
            if !loading {
                if inside(self.title_controls(area), x, y) {
                    return Button::Controls;
                }
                let tabs = self.title_tabs_layout(area, true, screens, pending);
                for slot in &tabs.slots {
                    if inside(slot.bounds, x, y) {
                        return slot.button;
                    }
                }
            }
        }
        let viewport = self.viewport(area, fullscreen);
        if fullscreen && !loading && !show_toolbar && inside(self.fullscreen_restore_handle(viewport), x, y) {
            return Button::ShowToolbar;
        }
        let fs_layout =
            (fullscreen && !loading && show_toolbar).then(|| self.fullscreen_layout(viewport, screens, pending));
        let toolbar = fs_layout.as_ref().map(|layout| layout.panel);
        if let Some(layout) = &fs_layout {
            let hit = hit_test_fullscreen_bar(layout, x, y);
            if hit != Button::None {
                return hit;
            }
        }
        if !loading && show_guide {
            if let Some(panel) = self.guide_panel_avoiding_hud(viewport, fullscreen, toolbar, hud) {
                if inside(self.guide_dismiss_button(panel), x, y) {
                    return Button::DismissGuide;
                }
            }
        }
        if loading && loading::leave_contains(viewport, self.dpi, x, y) {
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
        self.hit_for_mode(area, x, y, fullscreen, false, maximized, playing)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn hit_for_mode(
        &self,
        area: RECT,
        x: i32,
        y: i32,
        fullscreen: bool,
        borderless: bool,
        maximized: bool,
        playing: bool,
    ) -> i32 {
        let screens = crate::stream_bar::capture_display_items();
        let pending = crate::stream_bar::pending_capture_target();
        self.hit_with_displays_for_mode(
            area, x, y, fullscreen, borderless, maximized, playing, &screens, pending,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hit_with_displays(
        &self,
        area: RECT,
        x: i32,
        y: i32,
        fullscreen: bool,
        maximized: bool,
        playing: bool,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
    ) -> i32 {
        self.hit_with_displays_for_mode(
            area, x, y, fullscreen, false, maximized, playing, screens, pending,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn hit_with_displays_for_mode(
        &self,
        area: RECT,
        x: i32,
        y: i32,
        fullscreen: bool,
        borderless: bool,
        maximized: bool,
        playing: bool,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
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
            let in_borderless_top_trigger = borderless
                && level == -1
                && side == 0
                && {
                    let panel = self.fullscreen_layout(area, screens, pending).panel;
                    x >= panel.left && x < panel.right
                };
            if !in_borderless_top_trigger {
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
        }
        if borderless {
            return HTCLIENT as i32;
        }
        match self.button_with_displays(area, (x, y), false, !playing, false, false, screens, pending) {
            Button::Maximize => HTMAXBUTTON as i32,
            Button::None if y < self.s(TITLE_HEIGHT) => HTCAPTION as i32,
            _ => HTCLIENT as i32,
        }
    }

    pub(crate) fn title_tabs_layout(
        &self,
        area: RECT,
        playing: bool,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
    ) -> TitleTabsLayout {
        let s = |n| self.s(n);
        let controls = self.title_controls(area);
        if !playing {
            let show_brand_subtitle = self.title_button(area, Button::Minimize).left >= s(192);
            return TitleTabsLayout {
                show_brand_subtitle,
                density: TabDensity::Full,
                slots: Vec::new(),
            };
        }
        if screens.len() < 2 {
            return TitleTabsLayout {
                show_brand_subtitle: controls.left >= s(192),
                density: TabDensity::Full,
                slots: Vec::new(),
            };
        }

        let win_w = area.right - area.left;
        let drag_gap = if win_w >= s(640) {
            s(36)
        } else if win_w >= s(410) {
            s(18)
        } else {
            s(12)
        };
        let visible_goal = screens.len().min(MAX_VISIBLE_DISPLAY_SLOTS) as i32;
        let show_brand_subtitle = controls.left >= s(198) + drag_gap + visible_goal * s(76);
        let start_x = if show_brand_subtitle { s(200) } else { s(112) };
        let avail_w = controls.left - drag_gap - start_x;
        let tab_top = s(8);
        let tab_h = (s(TITLE_HEIGHT) - tab_top).max(1);
        let min_tab_w = s(34);
        let overflow_w = s(34);
        if avail_w < overflow_w {
            return TitleTabsLayout {
                show_brand_subtitle,
                density: TabDensity::Compact,
                slots: Vec::new(),
            };
        }

        let focus_idx = focus_screen_index(screens, pending);
        let has_overflow = screens.len() > MAX_VISIBLE_DISPLAY_SLOTS
            || (screens.len() as i32) * min_tab_w > avail_w;

        let mut slots = Vec::new();
        if !has_overflow {
            let count = screens.len() as i32;
            let unit_w = avail_w / count;
            let (density, tab_w, show_icon) = if unit_w >= s(114) {
                (TabDensity::Full, unit_w.min(s(152)), true)
            } else if unit_w >= s(72) {
                (TabDensity::Short, unit_w, true)
            } else {
                (TabDensity::Compact, unit_w.min(s(52)).max(min_tab_w), false)
            };
            let mut cur_x = start_x;
            for (idx, item) in screens.iter().enumerate() {
                let ordinal = idx + 1;
                let is_pending = is_tab_pending(idx, item.token, pending);
                slots.push(ScreenTabSlot {
                    button: Button::DisplayTab(item.token),
                    bounds: rect(cur_x, tab_top, tab_w, tab_h),
                    label: format_display_tab_label(&item.title, ordinal, density),
                    ordinal,
                    active: item.current,
                    pending: is_pending,
                    show_icon,
                });
                cur_x += tab_w;
            }
            return TitleTabsLayout {
                show_brand_subtitle,
                density,
                slots,
            };
        }

        let max_tabs = (((avail_w - overflow_w) / min_tab_w).max(0) as usize)
            .min(MAX_VISIBLE_DISPLAY_SLOTS - 1);
        if max_tabs == 0 {
            slots.push(ScreenTabSlot {
                button: Button::MoreDisplays,
                bounds: rect(start_x, tab_top, overflow_w, tab_h),
                label: "⋯".to_owned(),
                ordinal: 0,
                active: false,
                pending: false,
                show_icon: false,
            });
            return TitleTabsLayout {
                show_brand_subtitle,
                density: TabDensity::Compact,
                slots,
            };
        }

        let indices = select_visible_screen_indices(screens.len(), max_tabs, focus_idx);
        let rem_w = avail_w - overflow_w;
        let unit_w = rem_w / (indices.len() as i32);
        let (density, tab_w, show_icon) = if unit_w >= s(114) {
            (TabDensity::Full, unit_w.min(s(152)), true)
        } else if unit_w >= s(72) {
            (TabDensity::Short, unit_w, true)
        } else {
            (TabDensity::Compact, unit_w.min(s(52)).max(min_tab_w), false)
        };
        let mut cur_x = start_x;
        for idx in indices {
            let item = &screens[idx];
            let ordinal = idx + 1;
            let is_pending = is_tab_pending(idx, item.token, pending);
            slots.push(ScreenTabSlot {
                button: Button::DisplayTab(item.token),
                bounds: rect(cur_x, tab_top, tab_w, tab_h),
                label: format_display_tab_label(&item.title, ordinal, density),
                ordinal,
                active: item.current,
                pending: is_pending,
                show_icon,
            });
            cur_x += tab_w;
        }
        slots.push(ScreenTabSlot {
            button: Button::MoreDisplays,
            bounds: rect(cur_x, tab_top, overflow_w, tab_h),
            label: "⋯".to_owned(),
            ordinal: 0,
            active: false,
            pending: false,
            show_icon: false,
        });
        TitleTabsLayout {
            show_brand_subtitle,
            density,
            slots,
        }
    }

    pub(crate) fn fullscreen_layout(
        &self,
        area: RECT,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
    ) -> FullscreenBarLayout {
        let s = |n| self.s(n);
        if screens.len() < 2 {
            let width = s(324).min((area.right - area.left - s(16)).max(s(220)));
            let panel = rect((area.left + area.right - width) / 2, s(6), width, s(42));
            let pad = s(8);
            let gap = s(8);
            let inner_w = (panel.right - panel.left - pad * 2 - gap * 2).max(s(180));
            let btn_w = inner_w / 3;
            let top = panel.top + s(6);
            let height = s(29);
            let first = rect(panel.left + pad, top, btn_w, height);
            let second = rect(first.right + gap, top, btn_w, height);
            let third = rect(panel.right - pad - btn_w, top, btn_w, height);
            return FullscreenBarLayout {
                panel,
                tab_track: None,
                tab_slots: Vec::new(),
                divider_x: None,
                exit_fullscreen: first,
                controls: second,
                disconnect: third,
            };
        }

        let avail_outer = (area.right - area.left - s(16)).max(s(220));
        let narrow = avail_outer < s(380);
        let pad = if narrow { s(6) } else { s(8) };
        let gap = if narrow { s(4) } else { s(8) };
        let top = s(6);
        let panel_h = s(42);
        let row_top = top + s(6);
        let row_h = s(30);
        let divider_gap = if narrow { s(5) } else { s(8) };
        let divider_span = divider_gap * 2 + 1;

        let use_short_label = screens.len() <= 3 && avail_outer >= s(490);
        let density = if use_short_label {
            TabDensity::Short
        } else {
            TabDensity::Compact
        };
        let pill_w = if use_short_label {
            s(64)
        } else if avail_outer >= s(430) {
            s(32)
        } else {
            s(26)
        };
        let overflow_pill_w = if avail_outer >= s(430) { s(30) } else { s(24) };
        let track_pad = s(3);
        let pill_gap = s(2);

        // Reserve enough horizontal space for all 3 action buttons so narrow
        // borderless windows never overlap Control & Disconnect; shed extra
        // display tabs into the overflow "⋯" pill when space is tight.
        let min_actions_total_w = s(144) + gap * 2;
        let max_track_w = (avail_outer - pad * 2 - divider_span - min_actions_total_w).max(0);
        let track_width_for = |visible_tabs: usize, overflow: bool| -> i32 {
            let total_pills = visible_tabs + usize::from(overflow);
            if total_pills == 0 {
                return 0;
            }
            let pills_sum = (visible_tabs as i32) * pill_w
                + if overflow { overflow_pill_w } else { 0 }
                + (total_pills.saturating_sub(1) as i32) * pill_gap;
            pills_sum + track_pad * 2
        };

        let mut has_overflow = screens.len() > MAX_VISIBLE_DISPLAY_SLOTS;
        let mut max_tabs = if has_overflow {
            MAX_VISIBLE_DISPLAY_SLOTS - 1
        } else {
            screens.len()
        };
        while max_tabs > 1 && track_width_for(max_tabs, has_overflow) > max_track_w {
            has_overflow = true;
            max_tabs -= 1;
        }
        if has_overflow && max_tabs == 1 && track_width_for(1, true) > max_track_w {
            // Even 1 tab + overflow is tight: keep overflow pill only when
            // still wider than budget, otherwise keep 1 tab + overflow.
            if track_width_for(0, true) <= max_track_w {
                max_tabs = 0;
            }
        }

        let focus_idx = focus_screen_index(screens, pending);
        let indices = if max_tabs == 0 {
            Vec::new()
        } else {
            select_visible_screen_indices(screens.len(), max_tabs, focus_idx)
        };
        let total_pills = indices.len() + usize::from(has_overflow);
        let track_w = track_width_for(indices.len(), has_overflow);
        let ideal_btn_w = s(96);
        let ideal_total_w = pad * 2 + track_w + divider_span + ideal_btn_w * 3 + gap * 2;
        let panel_w = ideal_total_w.min(avail_outer);
        let panel_left = (area.left + area.right - panel_w) / 2;
        let panel = rect(panel_left, top, panel_w, panel_h);
        let track = rect(panel.left + pad, row_top, track_w, row_h);

        let pill_top = track.top + track_pad;
        let pill_h = (row_h - track_pad * 2).max(1);
        let mut cur_x = track.left + track_pad;
        let mut tab_slots = Vec::with_capacity(total_pills);
        for idx in indices {
            let item = &screens[idx];
            let ordinal = idx + 1;
            let is_pending = is_tab_pending(idx, item.token, pending);
            tab_slots.push(ScreenTabSlot {
                button: Button::DisplayTab(item.token),
                bounds: rect(cur_x, pill_top, pill_w, pill_h),
                label: format_display_tab_label(&item.title, ordinal, density),
                ordinal,
                active: item.current,
                pending: is_pending,
                show_icon: false,
            });
            cur_x += pill_w + pill_gap;
        }
        if has_overflow {
            tab_slots.push(ScreenTabSlot {
                button: Button::MoreDisplays,
                bounds: rect(cur_x, pill_top, overflow_pill_w, pill_h),
                label: "⋯".to_owned(),
                ordinal: 0,
                active: false,
                pending: false,
                show_icon: false,
            });
        }

        let div_x = track.right + divider_gap;
        let actions_left = div_x + 1 + divider_gap;
        let actions_span = (panel.right - pad - actions_left - gap * 2).max(3);
        let btn_w = (actions_span / 3).max(1);
        let act_top = panel.top + s(6);
        let act_h = s(29);
        let first = rect(actions_left, act_top, btn_w, act_h);
        let second = rect(first.right + gap, act_top, btn_w, act_h);
        let third_left = second.right + gap;
        let third_w = (panel.right - pad - third_left).max(1);
        let third = rect(third_left, act_top, third_w, act_h);

        FullscreenBarLayout {
            panel,
            tab_track: Some(track),
            tab_slots,
            divider_x: Some(div_x),
            exit_fullscreen: first,
            controls: second,
            disconnect: third,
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
        let screens = crate::stream_bar::capture_display_items();
        let pending = crate::stream_bar::pending_capture_target();
        self.paint_title_with_displays(
            dc, area, hovered, pressed, maximized, playing, &screens, pending,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn paint_title_with_displays(
        &self,
        dc: HDC,
        area: RECT,
        hovered: Button,
        pressed: Button,
        maximized: bool,
        playing: bool,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
    ) {
        let s = |n| self.s(n);
        let bottom = s(TITLE_HEIGHT);
        let tabs_layout = self.title_tabs_layout(area, playing, screens, pending);

        fill(dc, RECT { bottom, ..area }, TITLE);
        line(dc, (area.left, bottom - 1), (area.right, bottom - 1), BORDER);
        monitor_colored(dc, rect(s(16), s(12), s(20), s(20)), s(7), ACCENT, ON_ACCENT);
        text(
            dc,
            rect(s(45), 0, s(63), bottom),
            self.title,
            "PiuLink",
            FG,
            DT_LEFT,
        );
        let controls = self.title_controls(area);
        if tabs_layout.show_brand_subtitle {
            let subtitle = self.host_name.as_deref().unwrap_or("远程桌面");
            let max_sub_right = if let Some(first_slot) = tabs_layout.slots.first() {
                (first_slot.bounds.left - s(10)).max(s(124))
            } else {
                (controls.left - s(12)).max(s(124))
            };
            let sub_w = (max_sub_right - s(124)).clamp(s(68), s(260));
            if playing {
                dot(dc, s(115), bottom / 2, s(3).max(2), EMERALD);
                text(
                    dc,
                    rect(s(124), 0, sub_w, bottom),
                    self.body,
                    subtitle,
                    MUTED,
                    DT_LEFT | DT_END_ELLIPSIS,
                );
            } else {
                text(
                    dc,
                    rect(s(113), 0, sub_w, bottom),
                    self.body,
                    subtitle,
                    MUTED,
                    DT_LEFT | DT_END_ELLIPSIS,
                );
            }
        }
        if playing && !tabs_layout.slots.is_empty() {
            self.paint_title_tabs(dc, &tabs_layout, hovered, pressed);
        }
        if playing {
            self.action(dc, controls, "串流控制", hovered == Button::Controls, true, false);
        }
        for button in [Button::Minimize, Button::Maximize, Button::Close] {
            let region = self.title_button(area, button);
            let active = hovered == button;
            let background = match (active, pressed == button, button) {
                (true, true, Button::Close) => DANGER_PRESSED,
                (true, _, Button::Close) => DANGER,
                (true, true, _) => CARD_ACTIVE,
                (true, _, _) => CARD,
                _ => TITLE,
            };
            let icon_color = if active && button == Button::Close {
                ON_ACCENT
            } else {
                FG
            };
            if active {
                let pill = (region.bottom - region.top).max(2);
                rounded(dc, region, pill, background, None);
            }
            let x = (region.left + region.right) / 2;
            let y = (region.top + region.bottom) / 2;
            let e = s(5);
            match button {
                Button::Minimize => line(dc, (x - e, y + e - 1), (x + e + 1, y + e - 1), icon_color),
                Button::Maximize => {
                    if maximized {
                        let offset = s(2);
                        rounded(
                            dc,
                            rect(x - e + offset, y - e - offset, e * 2, e * 2),
                            1,
                            background,
                            Some(icon_color),
                        );
                    }
                    rounded(
                        dc,
                        rect(x - e, y - e, e * 2, e * 2),
                        1,
                        background,
                        Some(icon_color),
                    );
                }
                Button::Close => {
                    line(dc, (x - e, y - e), (x + e + 1, y + e + 1), icon_color);
                    line(dc, (x + e, y - e), (x - e - 1, y + e + 1), icon_color);
                }
                _ => {}
            }
        }
    }

    unsafe fn paint_title_tabs(
        &self,
        dc: HDC,
        layout: &TitleTabsLayout,
        hovered: Button,
        pressed: Button,
    ) {
        let s = |n| self.s(n);
        let bar_h = s(2).max(2);
        let top_radius = s(8);
        let divider_h = s(14).max(4);

        let is_visually_framed = |slot: &ScreenTabSlot| {
            slot.active || slot.pending || hovered == slot.button || pressed == slot.button
        };

        // Pass 1: 1px × 14px hairline dividers between adjacent frameless inactive tabs.
        for pair in layout.slots.windows(2) {
            if !is_visually_framed(&pair[0]) && !is_visually_framed(&pair[1]) {
                let x = pair[1].bounds.left;
                let mid_y = (pair[0].bounds.top + pair[0].bounds.bottom) / 2;
                line(
                    dc,
                    (x, mid_y - divider_h / 2),
                    (x, mid_y + (divider_h + 1) / 2),
                    TAB_DIVIDER,
                );
            }
        }

        // Pass 2: paint each tab slot (inactive/hover, pending pulse frame, or active leaf tab).
        for slot in &layout.slots {
            let is_hover = hovered == slot.button;
            let is_press = pressed == slot.button;
            let bounds = slot.bounds;
            if slot.active {
                leaf_tab_top_rounded(
                    dc,
                    bounds,
                    top_radius,
                    TAB_ACTIVE_BG,
                    if slot.pending { GLACIER } else { TAB_ACTIVE_BORDER },
                    Some((GLACIER, bar_h)),
                );
            } else if slot.pending {
                // Pending switch target: Glacier Cyan pulse border + bottom indicator bar.
                let pending_box = RECT {
                    left: bounds.left + s(1),
                    top: bounds.top + s(1),
                    right: bounds.right - s(1),
                    bottom: bounds.bottom - s(3),
                };
                rounded(dc, pending_box, s(7), TAB_PENDING_BG, Some(GLACIER));
                let indicator = RECT {
                    left: pending_box.left + s(6),
                    top: pending_box.bottom - bar_h,
                    right: pending_box.right - s(6),
                    bottom: pending_box.bottom,
                };
                if indicator.right > indicator.left {
                    fill(dc, indicator, GLACIER);
                }
            } else if is_hover || is_press {
                let hover_box = RECT {
                    left: bounds.left + s(2),
                    top: bounds.top + s(2),
                    right: bounds.right - s(2),
                    bottom: bounds.bottom - s(4),
                };
                let bg = if is_press { CARD_ACTIVE } else { TAB_HOVER_BG };
                rounded(dc, hover_box, s(7), bg, None);
            }

            let fg = if slot.active {
                FG
            } else if slot.pending {
                GLACIER
            } else if is_hover || is_press {
                TAB_HOVER_FG
            } else {
                MUTED
            };
            let icon_color = if slot.active || slot.pending {
                GLACIER
            } else {
                fg
            };
            let font = if slot.active || slot.pending || slot.button == Button::MoreDisplays {
                self.title
            } else {
                self.body
            };

            let icon_bg = if slot.active {
                TAB_ACTIVE_BG
            } else if slot.pending {
                TAB_PENDING_BG
            } else if is_press {
                CARD_ACTIVE
            } else if is_hover {
                TAB_HOVER_BG
            } else {
                TITLE
            };

            if slot.show_icon {
                let pad_x = s(10);
                let icon_w = s(13).max(8);
                let icon_h = s(11).max(7);
                let mid_y = (bounds.top + bounds.bottom - s(1)) / 2;
                let icon_rect = rect(bounds.left + pad_x, mid_y - icon_h / 2, icon_w, icon_h);
                mini_monitor_glyph(dc, icon_rect, icon_bg, icon_color, self.dpi);

                let right_pad = if slot.pending { s(14) } else { s(8) };
                let text_rect = RECT {
                    left: icon_rect.right + s(6),
                    top: bounds.top,
                    right: (bounds.right - right_pad).max(icon_rect.right + s(6)),
                    bottom: bounds.bottom - s(1),
                };
                text(dc, text_rect, font, &slot.label, fg, DT_LEFT);
                if slot.pending {
                    dot(
                        dc,
                        bounds.right - s(8),
                        (bounds.top + bounds.bottom - s(2)) / 2,
                        s(2).max(2),
                        GLACIER,
                    );
                }
            } else {
                let text_rect = RECT {
                    top: bounds.top,
                    bottom: bounds.bottom - s(1),
                    ..bounds
                };
                text(dc, text_rect, font, &slot.label, fg, DT_CENTER);
            }
        }
    }

    pub fn fullscreen_restore_handle(&self, area: RECT) -> RECT {
        let width = self.s(56).min((area.right - area.left - self.s(16)).max(self.s(28)));
        let height = self.s(6).max(4);
        rect((area.left + area.right - width) / 2, self.s(2), width, height)
    }

    pub unsafe fn paint_fullscreen_restore_handle(&self, dc: HDC, area: RECT, hovered: bool) {
        let handle = self.fullscreen_restore_handle(area);
        let pill = (handle.bottom - handle.top).max(2);
        let fill_color = if hovered { CARD_ACTIVE } else { CARD };
        let rim = if hovered { GLACIER } else { BORDER };
        rounded(dc, handle, pill, fill_color, Some(rim));
    }

    pub fn fullscreen_hover(&self, area: RECT, (x, y): (i32, i32), shown: bool) -> bool {
        let panel = self.fullscreen_panel(area);
        let enter_pad = self.s(24);
        let (left, right, bottom) = if shown {
            let exit_pad = enter_pad + self.s(8);
            (
                (panel.left - exit_pad).max(area.left),
                (panel.right + exit_pad).min(area.right),
                (panel.bottom + self.s(8)).max(self.s(16)),
            )
        } else {
            (
                (panel.left - enter_pad).max(area.left),
                (panel.right + enter_pad).min(area.right),
                self.s(16),
            )
        };
        inside(
            RECT {
                left,
                top: 0,
                right,
                bottom,
            },
            x,
            y,
        )
    }

    #[allow(dead_code)]
    pub unsafe fn paint_fullscreen_controls(&self, dc: HDC, area: RECT, hovered: Button) {
        self.paint_floating_controls(dc, area, hovered, false);
    }

    pub unsafe fn paint_floating_controls(
        &self,
        dc: HDC,
        area: RECT,
        hovered: Button,
        borderless_window: bool,
    ) {
        let screens = crate::stream_bar::capture_display_items();
        let pending = crate::stream_bar::pending_capture_target();
        self.paint_floating_controls_with_displays(
            dc,
            area,
            hovered,
            borderless_window,
            &screens,
            pending,
        );
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn paint_fullscreen_controls_with_displays(
        &self,
        dc: HDC,
        area: RECT,
        hovered: Button,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
    ) {
        self.paint_floating_controls_with_displays(dc, area, hovered, false, screens, pending);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn paint_floating_controls_with_displays(
        &self,
        dc: HDC,
        area: RECT,
        hovered: Button,
        borderless_window: bool,
        screens: &[DisplayItem],
        pending: Option<(Option<usize>, i32)>,
    ) {
        let layout = self.fullscreen_layout(area, screens, pending);
        let pill = (layout.panel.bottom - layout.panel.top).max(2);
        rounded(dc, layout.panel, pill, CARD, Some(BORDER));

        if let Some(track) = layout.tab_track {
            let track_pill = (track.bottom - track.top).max(2);
            rounded(dc, track, track_pill, FS_TRACK_BG, Some(BORDER));
            for slot in &layout.tab_slots {
                let is_hover = hovered == slot.button;
                let item_pill = (slot.bounds.bottom - slot.bounds.top).max(2);
                let (fg, font) = if slot.active {
                    rounded(dc, slot.bounds, item_pill, GLACIER, None);
                    (ON_GLACIER, self.title)
                } else if slot.pending {
                    rounded(dc, slot.bounds, item_pill, TAB_PENDING_BG, Some(GLACIER));
                    (GLACIER, self.title)
                } else if is_hover {
                    rounded(dc, slot.bounds, item_pill, CARD_ACTIVE, None);
                    (FG, self.title)
                } else {
                    (MUTED, self.body)
                };
                text(dc, slot.bounds, font, &slot.label, fg, DT_CENTER);
            }
        }
        if let Some(div_x) = layout.divider_x {
            line(
                dc,
                (div_x, layout.panel.top + self.s(11)),
                (div_x, layout.panel.bottom - self.s(11)),
                BORDER,
            );
        }

        self.action(
            dc,
            layout.exit_fullscreen,
            if borderless_window {
                "退出无边框"
            } else {
                "退出全屏"
            },
            hovered == Button::ExitFullscreen,
            false,
            false,
        );
        self.action(
            dc,
            layout.controls,
            "串流控制",
            hovered == Button::Controls,
            true,
            false,
        );
        self.action(
            dc,
            layout.disconnect,
            "断开连接",
            hovered == Button::Close,
            false,
            true,
        );
    }

    unsafe fn action(
        &self,
        dc: HDC,
        area: RECT,
        label: &str,
        focused: bool,
        menu: bool,
        danger: bool,
    ) {
        let (fill_color, ink, outline) = if danger {
            if focused {
                (DANGER, ON_ACCENT, None)
            } else {
                (DANGER_PILL, DANGER, Some(DANGER))
            }
        } else if focused {
            (ACCENT, ON_ACCENT, None)
        } else {
            (CARD_ACTIVE, FG, Some(BORDER))
        };
        let pill = (area.bottom - area.top).max(2);
        rounded(dc, area, pill, fill_color, outline);
        if menu {
            let x = area.right - self.s(13);
            let y = (area.top + area.bottom) / 2;
            let arrow = self.s(3);
            line(dc, (x - arrow, y - 1), (x, y + arrow - 1), ink);
            line(dc, (x, y + arrow - 1), (x + arrow + 1, y - 2), ink);
        }
        let label_area = RECT {
            right: area.right - if menu { self.s(15) } else { 0 },
            ..area
        };
        text(dc, label_area, self.title, label, ink, DT_CENTER);
    }

    fn title_controls(&self, area: RECT) -> RECT {
        let right = self.title_button(area, Button::Minimize).left - self.s(9);
        rect(right - self.s(94), self.s(7), self.s(94), self.s(30))
    }

    pub fn menu_anchor(&self, area: RECT, fullscreen: bool) -> (i32, i32) {
        let control = if fullscreen {
            self.fullscreen_buttons(area).1
        } else {
            self.title_controls(area)
        };
        (control.left, control.bottom + self.s(3))
    }

    pub fn fullscreen_panel(&self, area: RECT) -> RECT {
        let screens = crate::stream_bar::capture_display_items();
        let pending = crate::stream_bar::pending_capture_target();
        self.fullscreen_layout(area, &screens, pending).panel
    }

    pub fn guide_panel(
        &self,
        viewport: RECT,
        fullscreen: bool,
        toolbar: Option<RECT>,
    ) -> Option<RECT> {
        self.guide_panel_avoiding_hud(viewport, fullscreen, toolbar, None)
    }

    pub fn guide_panel_avoiding_hud(
        &self,
        viewport: RECT,
        fullscreen: bool,
        toolbar: Option<RECT>,
        hud: Option<RECT>,
    ) -> Option<RECT> {
        let margin = self.s(12);
        let avail_w = viewport.right - viewport.left - margin * 2;
        let preferred_w = if fullscreen { self.s(620) } else { self.s(540) };
        let width = preferred_w.min(avail_w);
        let height = self.s(36);
        let mut left = (viewport.left + viewport.right - width) / 2;
        let mut top = match toolbar {
            Some(bar) => bar.bottom + self.s(8),
            None => viewport.top + self.s(10),
        };
        if let Some(hud_rect) = hud {
            let gap = self.s(8);
            let horiz_overlap = left < hud_rect.right + gap && left + width > hud_rect.left - gap;
            let vert_overlap = top < hud_rect.bottom + gap && top + height > hud_rect.top - gap;
            if horiz_overlap && vert_overlap {
                let shifted_left = hud_rect.right + self.s(10);
                if shifted_left + width + margin <= viewport.right {
                    left = shifted_left;
                } else {
                    top = hud_rect.bottom + gap;
                }
            }
        }
        (width >= self.s(240) && top + height + margin <= viewport.bottom)
            .then(|| rect(left, top, width, height))
    }

    pub fn guide_dismiss_button(&self, panel: RECT) -> RECT {
        let btn_w = self.s(64);
        let btn_h = self.s(24);
        let pad_x = self.s(8);
        let pad_y = ((panel.bottom - panel.top) - btn_h) / 2;
        rect(panel.right - pad_x - btn_w, panel.top + pad_y, btn_w, btn_h)
    }

    pub unsafe fn paint_guide(
        &self,
        dc: HDC,
        panel: RECT,
        fullscreen: bool,
        hovered: Button,
    ) {
        let pill = (panel.bottom - panel.top).max(2);
        rounded(dc, panel, pill, CARD, Some(BORDER));
        let dismiss = self.guide_dismiss_button(panel);
        let text_area = RECT {
            left: panel.left + self.s(14),
            top: panel.top,
            right: dismiss.left - self.s(8),
            bottom: panel.bottom,
        };
        let hint = if fullscreen {
            "全屏模式 · F11 退出全屏 · Ctrl+Alt+Shift+Z 释放鼠标 · 移至顶部居中打开串流控制"
        } else {
            "点击右上角「串流控制」调画质 · F11 全屏 · Ctrl+Alt+Shift+Z 释放鼠标"
        };
        text(dc, text_area, self.body, hint, FG, DT_LEFT);
        self.action(
            dc,
            dismiss,
            "知道了",
            hovered == Button::DismissGuide,
            false,
            false,
        );
    }

    pub fn performance_panel(
        &self,
        area: RECT,
        simple: bool,
        toolbar: Option<RECT>,
    ) -> Option<RECT> {
        let margin = self.s(12);
        let max_width = if simple { self.s(272) } else { self.s(384) };
        let avail_w = (area.right - area.left - 2 * margin).max(0);
        let width = max_width.min(avail_w);
        let height = if simple { self.s(54) } else { self.s(94) };
        let left = area.left.max(0) + margin;
        let mut top = area.top.max(0) + margin;
        if let Some(bar) = toolbar {
            if left + width + margin > bar.left && top < bar.bottom + self.s(4) {
                top = bar.bottom + self.s(6);
            }
        }
        (width >= self.s(200)
            && left + width + margin <= area.right
            && top + height + margin <= area.bottom)
            .then(|| rect(left, top, width, height))
    }

    pub(crate) fn compact_hud_line(line: &str, narrow: bool) -> std::borrow::Cow<'_, str> {
        if narrow && line.contains("  ·  ") {
            std::borrow::Cow::Owned(line.replace("  ·  ", " · "))
        } else {
            std::borrow::Cow::Borrowed(line)
        }
    }

    pub(crate) fn title_font(&self) -> HFONT {
        self.title
    }

    pub(crate) fn body_font(&self) -> HFONT {
        self.body
    }

    pub(crate) fn scale_px(&self, value: i32) -> i32 {
        self.s(value)
    }

    pub unsafe fn paint_performance(&self, dc: HDC, panel: RECT, lines: &[String; 4]) {
        rounded(dc, panel, self.s(14), CARD, Some(BORDER));
        let narrow = (panel.right - panel.left) < self.s(356);
        for (index, row_text) in lines.iter().enumerate() {
            if row_text.is_empty() {
                continue;
            }
            let display_text = Self::compact_hud_line(row_text, narrow);
            let left = panel.left + self.s(12);
            let row = rect(
                left,
                panel.top + self.s(7 + 20 * index as i32),
                panel.right - left - self.s(10),
                self.s(20),
            );
            let (font, color) = if index == 0 {
                (self.title, EMERALD)
            } else {
                (self.body, FG)
            };
            text(dc, row, font, &display_text, color, DT_LEFT);
        }
    }

    pub fn microphone_panel(&self, area: RECT) -> RECT {
        rect(
            area.right - self.s(158),
            area.bottom - self.s(40),
            self.s(146),
            self.s(28),
        )
    }

    pub unsafe fn paint_microphone(&self, dc: HDC, panel: RECT, label: &str) {
        let pill = (panel.bottom - panel.top).max(2);
        rounded(dc, panel, pill, EMERALD_PILL, Some(EMERALD));
        text(dc, panel, self.body, label, EMERALD, DT_CENTER);
    }

    pub fn toast_panel(&self, viewport: RECT) -> Option<RECT> {
        let margin = self.s(16);
        let avail_w = viewport.right - viewport.left - margin * 2;
        let width = self.s(360).min(avail_w);
        let height = self.s(34);
        let top = viewport.bottom - height - self.s(22);
        (width >= self.s(180) && top >= viewport.top + margin)
            .then(|| rect((viewport.left + viewport.right - width) / 2, top, width, height))
    }

    pub unsafe fn paint_toast(&self, dc: HDC, panel: RECT, message: &str) {
        let pill = (panel.bottom - panel.top).max(2);
        rounded(dc, panel, pill, rgb(20, 31, 40), Some(rgb(142, 197, 208)));
        text(dc, panel, self.body, message, FG, DT_CENTER);
    }

    pub fn format_drop_hover_label(file_count: usize) -> String {
        if file_count > 0 {
            format!("松开复制到远端当前位置（{file_count} 个项目）")
        } else {
            "松开复制到远端当前位置".to_owned()
        }
    }

    pub fn drop_hover_panel(&self, viewport: RECT) -> Option<RECT> {
        let margin = self.s(20);
        let avail_w = viewport.right - viewport.left - margin * 2;
        let width = self.s(380).min(avail_w);
        let height = self.s(44);
        let top = viewport.bottom - height - self.s(32);
        (width >= self.s(200) && top >= viewport.top + margin)
            .then(|| rect((viewport.left + viewport.right - width) / 2, top, width, height))
    }

    pub unsafe fn paint_drop_hover(&self, dc: HDC, panel: RECT, file_count: usize) {
        let pill = (panel.bottom - panel.top).max(2);
        rounded(dc, panel, pill, rgb(16, 35, 44), Some(EMERALD));
        let label = Self::format_drop_hover_label(file_count);
        text(dc, panel, self.title, &label, FG, DT_CENTER);
    }

    fn fullscreen_buttons(&self, area: RECT) -> (RECT, RECT, RECT) {
        let screens = crate::stream_bar::capture_display_items();
        let pending = crate::stream_bar::pending_capture_target();
        let layout = self.fullscreen_layout(area, &screens, pending);
        (layout.exit_fullscreen, layout.controls, layout.disconnect)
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
    let mut theme = [0u16; 16];
    let mut theme_bytes = std::mem::size_of_val(&theme) as u32;
    let saved = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows_sys::core::w!(r"Software\ATIPiu Labs\PiuLink Windows\Appearance"),
            windows_sys::core::w!("Theme"),
            RRF_RT_REG_SZ,
            null_mut(),
            theme.as_mut_ptr().cast(),
            &mut theme_bytes,
        )
    };
    if saved == ERROR_SUCCESS {
        let len = theme.iter().position(|&c| c == 0).unwrap_or(theme.len());
        match String::from_utf16_lossy(&theme[..len]).as_str() {
            "Day" => return false,
            "Night" => return true,
            "System" => {}
            _ => return true,
        }
    } else {
        return true;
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

fn is_tab_pending(idx: usize, token: i32, pending: Option<(Option<usize>, i32)>) -> bool {
    match pending {
        Some((_, target_token)) if target_token == token => true,
        Some((Some(target_idx), _)) if target_idx == idx => true,
        _ => false,
    }
}

fn focus_screen_index(
    screens: &[DisplayItem],
    pending: Option<(Option<usize>, i32)>,
) -> Option<usize> {
    if let Some((idx_opt, token)) = pending {
        if let Some(by_token) = screens.iter().position(|item| item.token == token) {
            return Some(by_token);
        }
        if let Some(idx) = idx_opt.filter(|&i| i < screens.len()) {
            return Some(idx);
        }
    }
    screens.iter().position(|item| item.current)
}

pub(crate) fn select_visible_screen_indices(
    total: usize,
    max_tabs: usize,
    focus_idx: Option<usize>,
) -> Vec<usize> {
    if max_tabs == 0 || total == 0 {
        return Vec::new();
    }
    if total <= max_tabs {
        return (0..total).collect();
    }
    let mut indices: Vec<usize> = (0..max_tabs).collect();
    if let Some(focus) = focus_idx.filter(|&i| i < total && i >= max_tabs) {
        if let Some(last) = indices.last_mut() {
            *last = focus;
        }
    }
    indices
}

pub(crate) fn format_display_tab_label(
    raw_title: &str,
    ordinal: usize,
    density: TabDensity,
) -> String {
    match density {
        TabDensity::Compact => ordinal.to_string(),
        TabDensity::Short => format!("屏幕 {ordinal}"),
        TabDensity::Full => {
            let trimmed = raw_title.trim();
            let stripped = strip_numeric_prefix(trimmed);
            if is_generic_display_name(stripped) {
                return format!("屏幕 {ordinal}");
            }
            if is_virtual_display_name(stripped) {
                return format!("屏幕 {ordinal} · 虚拟");
            }
            let clipped = truncate_chars(stripped, 14);
            format!("{ordinal} · {clipped}")
        }
    }
}

fn strip_numeric_prefix(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0 && i < bytes.len() && bytes[i] == b'.' {
        s[i + 1..].trim()
    } else {
        s
    }
}

fn is_virtual_display_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "虚拟屏幕" | "虚拟显示器" | "virtual display" | "virtual screen" | "piulink virtual display"
    )
}

fn is_generic_display_name(name: &str) -> bool {
    let n = name.trim();
    if n.is_empty() {
        return true;
    }
    let lower = n.to_ascii_lowercase();
    if lower.starts_with(r"\\.\display")
        || matches!(
            lower.as_str(),
            "display"
                | "screen"
                | "monitor"
                | "generic pnp monitor"
                | "通用即插即用监视器"
                | "显示器"
                | "屏幕"
        )
    {
        return true;
    }
    for prefix in ["display", "screen", "monitor", "屏幕", "显示器"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let rest = rest.trim_start_matches([' ', '#', '-', '_', '&']);
            if !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Paints a Windows Terminal-style top-rounded leaf tab whose bottom merges seamlessly
/// into the title-bar bottom edge, topped off with an optional 2px Glacier active indicator.
unsafe fn leaf_tab_top_rounded(
    dc: HDC,
    rect: RECT,
    top_radius: i32,
    fill_color: u32,
    border_color: u32,
    bottom_bar: Option<(u32, i32)>,
) {
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return;
    }
    let half_w = w as f32 * 0.5;
    let r = (top_radius as f32).min(half_w).min(h as f32).max(0.0);
    let ext_h = h as f32 + r + 4.0;
    let half_ext_h = ext_h * 0.5;
    let (fr, fg, fb) = (
        (fill_color & 0xff) as f32,
        ((fill_color >> 8) & 0xff) as f32,
        ((fill_color >> 16) & 0xff) as f32,
    );
    let (br, bg, bb) = (
        (border_color & 0xff) as f32,
        ((border_color >> 8) & 0xff) as f32,
        ((border_color >> 16) & 0xff) as f32,
    );
    let bar_pixel = bottom_bar.map(|(c, bh)| {
        let px = premul_pixel(
            (c & 0xff) as f32,
            ((c >> 8) & 0xff) as f32,
            ((c >> 16) & 0xff) as f32,
            1.0,
        );
        (px, bh.clamp(1, h))
    });
    if alpha_blit(dc, rect.left, rect.top, w, h, |pixels| {
        let bx = half_w - r;
        let by = half_ext_h - r;
        for py in 0..h {
            let row = (py * w) as usize;
            let cy = (py as f32 + 0.5 - half_ext_h).abs();
            let qy = cy - by;
            for px in 0..w {
                let cx = (px as f32 + 0.5 - half_w).abs();
                let qx = cx - bx;
                let out_d = if qx > 0.0 && qy > 0.0 {
                    (qx * qx + qy * qy).sqrt()
                } else {
                    qx.max(0.0) + qy.max(0.0)
                };
                let d = out_d + qx.max(qy).min(0.0) - r;
                let outer_a = (0.5 - d).clamp(0.0, 1.0);
                if outer_a <= 0.0 {
                    continue;
                }
                let inner_a = (0.5 - (d + 1.0)).clamp(0.0, 1.0);
                pixels[row + px as usize] = premul_pixel(
                    br + (fr - br) * inner_a,
                    bg + (fg - bg) * inner_a,
                    bb + (fb - bb) * inner_a,
                    outer_a,
                );
            }
            if let Some((bar_px, bh)) = bar_pixel {
                if py >= h - bh && w > 2 {
                    pixels[row + 1..row + (w - 1) as usize].fill(bar_px);
                }
            }
        }
    }) {
        return;
    }
    fill(dc, rect, fill_color);
    if let Some((bar_c, bh)) = bottom_bar {
        fill(
            dc,
            RECT {
                top: (rect.bottom - bh).max(rect.top),
                ..rect
            },
            bar_c,
        );
    }
}

unsafe fn mini_monitor_glyph(dc: HDC, bounds: RECT, bg_color: u32, color: u32, dpi: i32) {
    let w = bounds.right - bounds.left;
    let h = bounds.bottom - bounds.top;
    if w < 6 || h < 5 {
        return;
    }
    let stand_gap = scale(dpi, 2).max(2);
    let screen_h = (h - stand_gap).max(4);
    let screen = rect(bounds.left, bounds.top, w, screen_h);
    rounded(dc, screen, scale(dpi, 2).max(2), bg_color, Some(color));
    let mid_x = (bounds.left + bounds.right) / 2;
    let base_half = (w / 4).max(2);
    let base_y = bounds.bottom - 1;
    line(dc, (mid_x - base_half, base_y), (mid_x + base_half + 1, base_y), color);
}

fn premul_pixel(r: f32, g: f32, b: f32, alpha: f32) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    if a == 0 {
        return 0;
    }
    let pr = ((r.clamp(0.0, 255.0) * a as f32 / 255.0) + 0.5) as u32;
    let pg = ((g.clamp(0.0, 255.0) * a as f32 / 255.0) + 0.5) as u32;
    let pb = ((b.clamp(0.0, 255.0) * a as f32 / 255.0) + 0.5) as u32;
    (a << 24) | (pr.min(a) << 16) | (pg.min(a) << 8) | pb.min(a)
}

unsafe fn alpha_blit(dc: HDC, x: i32, y: i32, w: i32, h: i32, draw: impl FnOnce(&mut [u32])) -> bool {
    if w <= 0 || h <= 0 || GetDeviceCaps(dc, BITSPIXEL as i32) <= 1 {
        return false;
    }
    let mem_dc = CreateCompatibleDC(dc);
    if mem_dc.is_null() {
        return false;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = null_mut();
    let dib = CreateDIBSection(mem_dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    let mut ok = false;
    if !dib.is_null() && !bits.is_null() {
        let old = SelectObject(mem_dc, dib);
        let slice = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize);
        draw(slice);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        ok = GdiAlphaBlend(dc, x, y, w, h, mem_dc, 0, 0, w, h, blend) != 0;
        SelectObject(mem_dc, old);
        DeleteObject(dib);
    }
    DeleteDC(mem_dc);
    ok
}

pub(super) unsafe fn rounded(dc: HDC, rect: RECT, radius: i32, color: u32, outline: Option<u32>) {
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return;
    }
    let half_w = w as f32 * 0.5;
    let half_h = h as f32 * 0.5;
    let r = (radius as f32).min(half_w).min(half_h).max(0.0);
    let (fr, fg, fb) = (
        (color & 0xff) as f32,
        ((color >> 8) & 0xff) as f32,
        ((color >> 16) & 0xff) as f32,
    );
    let solid_fill = premul_pixel(fr, fg, fb, 1.0);
    let dark_sheen = outline.is_some() && h >= 22 && (fr * 0.299 + fg * 0.587 + fb * 0.114) < 90.0;
    if alpha_blit(dc, rect.left, rect.top, w, h, |pixels| {
        let bx = half_w - r;
        let by = half_h - r;
        let r_int = r.ceil() as i32 + 2;
        for py in 0..h {
            let row = (py * w) as usize;
            let cy = (py as f32 + 0.5 - half_h).abs();
            let qy = cy - by;
            let interior_y = py >= r_int && py < h - r_int;
            if interior_y && w > 2 * r_int + 4 {
                let mid_start = 2usize;
                let mid_end = (w - 2) as usize;
                pixels[row + mid_start..row + mid_end].fill(solid_fill);
                for px in [0, 1, w - 2, w - 1] {
                    let cx = (px as f32 + 0.5 - half_w).abs();
                    let qx = cx - bx;
                    let d = qx.max(0.0) + qx.max(qy).min(0.0) - r;
                    let outer_a = (0.5 - d).clamp(0.0, 1.0);
                    if outer_a > 0.0 {
                        if let Some(bc) = outline {
                            let inner_a = (0.5 - (d + 1.0)).clamp(0.0, 1.0);
                            let (br, bg, bb) = (
                                (bc & 0xff) as f32,
                                ((bc >> 8) & 0xff) as f32,
                                ((bc >> 16) & 0xff) as f32,
                            );
                            pixels[row + px as usize] = premul_pixel(
                                br + (fr - br) * inner_a,
                                bg + (fg - bg) * inner_a,
                                bb + (fb - bb) * inner_a,
                                outer_a,
                            );
                        } else {
                            pixels[row + px as usize] = premul_pixel(fr, fg, fb, outer_a);
                        }
                    }
                }
                continue;
            }
            for px in 0..w {
                let cx = (px as f32 + 0.5 - half_w).abs();
                let qx = cx - bx;
                let out_d = if qx > 0.0 && qy > 0.0 {
                    (qx * qx + qy * qy).sqrt()
                } else {
                    qx.max(0.0) + qy.max(0.0)
                };
                let d = out_d + qx.max(qy).min(0.0) - r;
                let outer_a = (0.5 - d).clamp(0.0, 1.0);
                if outer_a <= 0.0 {
                    continue;
                }
                let sheen = if dark_sheen && py == 1 { 10.0 } else { 0.0 };
                let (cr, cg, cb) = (fr + sheen, fg + sheen, fb + sheen);
                pixels[row + px as usize] = if let Some(bc) = outline {
                    let inner_a = (0.5 - (d + 1.0)).clamp(0.0, 1.0);
                    let (br, bg, bb) = (
                        (bc & 0xff) as f32,
                        ((bc >> 8) & 0xff) as f32,
                        ((bc >> 16) & 0xff) as f32,
                    );
                    premul_pixel(
                        br + (cr - br) * inner_a,
                        bg + (cg - bg) * inner_a,
                        bb + (cb - bb) * inner_a,
                        outer_a,
                    )
                } else {
                    premul_pixel(cr, cg, cb, outer_a)
                };
            }
        }
    }) {
        return;
    }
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

pub(super) unsafe fn dot(dc: HDC, cx: i32, cy: i32, radius: i32, color: u32) {
    if radius <= 0 {
        return;
    }
    let pad = radius + 2;
    let size = pad * 2;
    let r = radius as f32;
    let (fr, fg, fb) = (
        (color & 0xff) as f32,
        ((color >> 8) & 0xff) as f32,
        ((color >> 16) & 0xff) as f32,
    );
    if alpha_blit(dc, cx - pad, cy - pad, size, size, |pixels| {
        let center = pad as f32;
        for py in 0..size {
            let dy = py as f32 + 0.5 - center;
            for px in 0..size {
                let dx = px as f32 + 0.5 - center;
                let d = (dx * dx + dy * dy).sqrt() - r;
                let a = (0.5 - d).clamp(0.0, 1.0);
                if a > 0.0 {
                    pixels[(py * size + px) as usize] = premul_pixel(fr, fg, fb, a);
                }
            }
        }
    }) {
        return;
    }
    let brush = CreateSolidBrush(color);
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    Ellipse(dc, cx - radius, cy - radius, cx + radius, cy + radius);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    DeleteObject(brush);
}

pub(super) unsafe fn monitor_colored(
    dc: HDC,
    tile: RECT,
    corner: i32,
    base: u32,
    glyph: u32,
) {
    rounded(dc, tile, corner, base, None);
    let width = tile.right - tile.left;
    let x = tile.left + width / 2;
    let top = tile.top + width / 4;
    let screen = rect(x - width / 4, top, width / 2, width * 2 / 5);
    rounded(dc, screen, corner / 3, glyph, None);
    let y = screen.bottom + (width / 14).max(1);
    line(dc, (x - width / 9, y), (x + width / 9 + 1, y), glyph);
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
        let _guard = crate::stream_bar::DISPLAY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for dpi in [96, 144, 192] {
            let chrome = Chrome {
                dpi,
                title: null_mut(),
                body: null_mut(),
                heading: null_mut(),
                waiting: loading::Palette::new(false),
                host_name: None,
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

    #[test]
    fn fullscreen_toolbar_and_entry_guide_hit_testing() {
        let _guard = crate::stream_bar::DISPLAY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let area = rect(0, 0, 1280, 720);
        let center = |b: RECT| ((b.left + b.right) / 2, (b.top + b.bottom) / 2);

        let (exit_fs, controls, disconnect) = chrome.fullscreen_buttons(area);
        assert_eq!(
            chrome.button(area, center(exit_fs), true, false, true, true),
            Button::ExitFullscreen
        );
        assert_eq!(
            chrome.button(area, center(controls), true, false, true, true),
            Button::Controls
        );
        assert_eq!(
            chrome.button(area, center(disconnect), true, false, true, true),
            Button::Close
        );

        let fs_toolbar = Some(chrome.fullscreen_panel(area));
        let fs_guide = chrome.guide_panel(area, true, fs_toolbar).unwrap();
        let fs_dismiss = chrome.guide_dismiss_button(fs_guide);
        assert_eq!(
            chrome.button(area, center(fs_dismiss), true, false, true, true),
            Button::DismissGuide
        );
        assert_eq!(
            chrome.button(area, center(fs_dismiss), true, false, true, false),
            Button::None
        );

        let viewport = chrome.viewport(area, false);
        let win_guide = chrome.guide_panel(viewport, false, None).unwrap();
        let win_dismiss = chrome.guide_dismiss_button(win_guide);
        assert_eq!(
            chrome.button(area, center(win_dismiss), false, false, false, true),
            Button::DismissGuide
        );
    }

    #[test]
    fn guide_panel_avoids_detailed_hud_at_150_dpi_and_expands_width() {
        let chrome = Chrome {
            dpi: 144, // 150% DPI
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        // Windowed 1280x780 at 150% DPI
        let area = rect(0, 0, 1280, 780);
        let viewport = chrome.viewport(area, false);
        let hud = chrome.performance_panel(viewport, false, None).unwrap();
        let guide = chrome
            .guide_panel_avoiding_hud(viewport, false, None, Some(hud))
            .unwrap();
        assert!(
            guide.right - guide.left >= chrome.scale_px(540),
            "guide banner should be wide enough at 1280px to avoid truncating Chinese hint"
        );
        let overlaps = guide.left < hud.right
            && guide.right > hud.left
            && guide.top < hud.bottom
            && guide.bottom > hud.top;
        assert!(!overlaps, "guide banner must not overlap detailed HUD");
        let dismiss = chrome.guide_dismiss_button(guide);
        let center = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        assert_eq!(
            chrome.button_with_hud(area, center(dismiss), false, false, false, true, Some(hud)),
            Button::DismissGuide
        );

        // Narrow borderless 520x420 at 150% DPI
        let narrow_vp = rect(0, 0, 520, 420);
        let bar = Some(chrome.fullscreen_panel(narrow_vp));
        let narrow_hud = chrome.performance_panel(narrow_vp, false, bar).unwrap();
        let narrow_guide = chrome
            .guide_panel_avoiding_hud(narrow_vp, true, bar, Some(narrow_hud))
            .unwrap();
        assert!(
            narrow_guide.top >= narrow_hud.bottom,
            "narrow borderless guide banner must drop below detailed HUD"
        );
        assert_eq!(
            Chrome::compact_hud_line("主机 —  ·  解码 0.2 ms  ·  绘制 0.0 ms  ·  日志记录中", true),
            "主机 — · 解码 0.2 ms · 绘制 0.0 ms · 日志记录中"
        );
    }

    #[test]
    fn drop_hover_panel_geometry_and_label_formatting() {
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let viewport = rect(0, 40, 1280, 720);
        let panel = chrome.drop_hover_panel(viewport).expect("drop hover panel");
        assert!(panel.left >= viewport.left && panel.right <= viewport.right);
        assert!(panel.top >= viewport.top && panel.bottom <= viewport.bottom);
        assert_eq!(
            Chrome::format_drop_hover_label(0),
            "松开复制到远端当前位置"
        );
        assert_eq!(
            Chrome::format_drop_hover_label(3),
            "松开复制到远端当前位置（3 个项目）"
        );
    }

    fn make_screens(names: &[(&str, bool)]) -> Vec<DisplayItem> {
        names
            .iter()
            .enumerate()
            .map(|(idx, (title, current))| DisplayItem {
                token: 1000 + idx as i32,
                desktop: false,
                current: *current,
                title: (*title).to_owned(),
            })
            .collect()
    }

    #[test]
    fn single_screen_or_waiting_state_hides_display_tabs_cleanly() {
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let area = rect(0, 0, 1280, 720);
        let single = make_screens(&[("1. DELL U2723QE", true)]);
        assert!(chrome
            .title_tabs_layout(area, true, &single, None)
            .slots
            .is_empty());
        assert!(chrome
            .fullscreen_layout(area, &single, None)
            .tab_slots
            .is_empty());

        let dual = make_screens(&[("1. DELL U2723QE", true), ("2. LG 27GP950", false)]);
        // Not yet playing -> no title tabs rendered or hit-tested.
        assert!(chrome
            .title_tabs_layout(area, false, &dual, None)
            .slots
            .is_empty());
        assert_eq!(
            chrome.hit_with_displays(area, 260, 22, false, false, false, &dual, None) as u32,
            HTCAPTION
        );
    }

    #[test]
    fn smart_tab_label_condenses_generic_and_preserves_model_names() {
        assert_eq!(
            format_display_tab_label("1. Display 1", 1, TabDensity::Full),
            "屏幕 1"
        );
        assert_eq!(
            format_display_tab_label(r"2. \\.\DISPLAY2", 2, TabDensity::Full),
            "屏幕 2"
        );
        assert_eq!(
            format_display_tab_label("2. 虚拟屏幕", 2, TabDensity::Full),
            "屏幕 2 · 虚拟"
        );
        assert_eq!(
            format_display_tab_label("1. DELL U2723QE", 1, TabDensity::Full),
            "1 · DELL U2723QE"
        );
        assert_eq!(
            format_display_tab_label("1. DELL U2723QE", 1, TabDensity::Short),
            "屏幕 1"
        );
        assert_eq!(
            format_display_tab_label("1. DELL U2723QE", 1, TabDensity::Compact),
            "1"
        );
    }

    #[test]
    fn title_tabs_return_htclient_while_preserving_htcaption_drag_and_resize_borders() {
        for dpi in [96, 144, 192] {
            let chrome = Chrome {
                dpi,
                title: null_mut(),
                body: null_mut(),
                heading: null_mut(),
                waiting: loading::Palette::new(true),
                host_name: None,
            };
            let s = |v| scale(dpi, v);
            let area = rect(0, 0, s(1280), s(720));
            let screens = make_screens(&[
                ("1. DELL U2723QE", true),
                ("2. LG 27GP950", false),
                ("3. 虚拟屏幕", false),
            ]);
            let layout = chrome.title_tabs_layout(area, true, &screens, Some((Some(1), 1001)));
            assert_eq!(layout.density, TabDensity::Full);
            assert_eq!(layout.slots.len(), 3);
            assert!(layout.slots[0].active);
            assert!(!layout.slots[0].pending);
            assert!(layout.slots[1].pending);
            assert_eq!(layout.slots[0].ordinal, 1);
            assert_eq!(layout.slots[1].ordinal, 2);

            let center = |b: RECT| ((b.left + b.right) / 2, (b.top + b.bottom) / 2);

            // Clicking/hovering inside any screen tab returns HTCLIENT and maps to DisplayTab(token).
            for (idx, slot) in layout.slots.iter().enumerate() {
                let pt = center(slot.bounds);
                assert_eq!(
                    chrome.hit_with_displays(area, pt.0, pt.1, false, false, true, &screens, None)
                        as u32,
                    HTCLIENT
                );
                assert_eq!(
                    chrome.button_with_displays(
                        area, pt, false, false, false, false, &screens, None
                    ),
                    Button::DisplayTab(1000 + idx as i32)
                );
            }

            // Blank title bar space between the last screen tab and "串流控制" MUST stay HTCAPTION!
            let last_tab_right = layout.slots.last().unwrap().bounds.right;
            let controls_left = chrome.title_controls(area).left;
            assert!(
                controls_left - last_tab_right >= s(36),
                "expected generous draggable HTCAPTION zone between tabs and controls"
            );
            let drag_x = (last_tab_right + controls_left) / 2;
            let drag_y = s(22);
            assert_eq!(
                chrome.hit_with_displays(area, drag_x, drag_y, false, false, true, &screens, None)
                    as u32,
                HTCAPTION
            );

            // Brand area on the left also stays HTCAPTION.
            assert_eq!(
                chrome.hit_with_displays(area, s(60), s(22), false, false, true, &screens, None)
                    as u32,
                HTCAPTION
            );

            // Top 7px border when unmaximized stays HTTOP for native top-edge resize,
            // and becomes HTCAPTION when maximized for Fitts's law top-edge window drag.
            let tab0_cx = center(layout.slots[0].bounds).0;
            assert_eq!(
                chrome.hit_with_displays(area, tab0_cx, s(3), false, false, true, &screens, None)
                    as u32,
                HTTOP
            );
            assert_eq!(
                chrome.hit_with_displays(area, tab0_cx, s(3), false, true, true, &screens, None)
                    as u32,
                HTCAPTION
            );
        }
    }

    #[test]
    fn title_tabs_shrink_responsively_and_overflow_to_more_displays_button() {
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let dual = make_screens(&[("1. DELL U2723QE", true), ("2. LG 27GP950", false)]);

        // Wide window (1280px): Full labels + brand subtitle shown.
        let wide = chrome.title_tabs_layout(rect(0, 0, 1280, 720), true, &dual, None);
        assert!(wide.show_brand_subtitle);
        assert_eq!(wide.density, TabDensity::Full);
        assert_eq!(wide.slots[0].label, "1 · DELL U2723QE");

        // Medium-narrow window (540px): collapses brand subtitle, switches to Short ("屏幕 1").
        let medium = chrome.title_tabs_layout(rect(0, 0, 540, 480), true, &dual, None);
        assert!(!medium.show_brand_subtitle);
        assert_eq!(medium.density, TabDensity::Short);
        assert_eq!(medium.slots[0].label, "屏幕 1");
        assert_eq!(medium.slots[1].label, "屏幕 2");

        // Compact PiP width (420px): shrinks to Compact numeric pills ("1", "2").
        let compact = chrome.title_tabs_layout(rect(0, 0, 420, 300), true, &dual, None);
        assert_eq!(compact.density, TabDensity::Compact);
        assert_eq!(compact.slots.len(), 2);
        assert_eq!(compact.slots[0].label, "1");
        assert_eq!(compact.slots[1].label, "2");

        // 6 screens (with Screen 6 active): caps at 5 visible slots (4 screen tabs + `⋯` MoreDisplays),
        // keeping active Screen 6 visible in the 4th tab slot.
        let six = make_screens(&[
            ("1. Screen 1", false),
            ("2. Screen 2", false),
            ("3. Screen 3", false),
            ("4. Screen 4", false),
            ("5. Screen 5", false),
            ("6. Screen 6", true),
        ]);
        let overflow = chrome.title_tabs_layout(rect(0, 0, 1280, 720), true, &six, None);
        assert_eq!(overflow.slots.len(), 5);
        assert_eq!(overflow.slots[0].button, Button::DisplayTab(1000));
        assert_eq!(overflow.slots[1].button, Button::DisplayTab(1001));
        assert_eq!(overflow.slots[2].button, Button::DisplayTab(1002));
        assert_eq!(overflow.slots[3].button, Button::DisplayTab(1005));
        assert!(overflow.slots[3].active);
        assert_eq!(overflow.slots[4].button, Button::MoreDisplays);
        assert_eq!(overflow.slots[4].label, "⋯");
        let more_pt = (
            (overflow.slots[4].bounds.left + overflow.slots[4].bounds.right) / 2,
            (overflow.slots[4].bounds.top + overflow.slots[4].bounds.bottom) / 2,
        );
        assert_eq!(
            chrome.hit_with_displays(rect(0, 0, 1280, 720), more_pt.0, more_pt.1, false, false, true, &six, None)
                as u32,
            HTCLIENT
        );
    }

    #[test]
    fn fullscreen_floating_pod_embeds_multiscreen_capsules_and_hits_all_actions() {
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let area = rect(0, 0, 1920, 1080);
        let single_layout = chrome.fullscreen_layout(area, &[], None);
        let screens = make_screens(&[
            ("1. 主显示器", false),
            ("2. 副显示器", true),
            ("3. 扩展屏", false),
        ]);
        let multi_layout = chrome.fullscreen_layout(area, &screens, Some((Some(0), 1000)));
        assert!(
            multi_layout.panel.right - multi_layout.panel.left
                > single_layout.panel.right - single_layout.panel.left,
            "fullscreen pod should widen cleanly to embed multi-screen capsule strip"
        );
        assert!(multi_layout.tab_track.is_some());
        assert_eq!(multi_layout.tab_slots.len(), 3);
        assert!(multi_layout.tab_slots[0].pending);
        assert!(multi_layout.tab_slots[1].active);
        assert_eq!(multi_layout.tab_slots[0].label, "屏幕 1");

        let center = |b: RECT| ((b.left + b.right) / 2, (b.top + b.bottom) / 2);
        for (idx, slot) in multi_layout.tab_slots.iter().enumerate() {
            assert_eq!(
                chrome.button_with_displays(
                    area,
                    center(slot.bounds),
                    true,
                    false,
                    true,
                    false,
                    &screens,
                    None,
                ),
                Button::DisplayTab(1000 + idx as i32)
            );
        }
        assert_eq!(
            chrome.button_with_displays(
                area,
                center(multi_layout.exit_fullscreen),
                true,
                false,
                true,
                false,
                &screens,
                None,
            ),
            Button::ExitFullscreen
        );
        assert_eq!(
            chrome.button_with_displays(
                area,
                center(multi_layout.controls),
                true,
                false,
                true,
                false,
                &screens,
                None,
            ),
            Button::Controls
        );
        assert_eq!(
            chrome.button_with_displays(
                area,
                center(multi_layout.disconnect),
                true,
                false,
                true,
                false,
                &screens,
                None,
            ),
            Button::Close
        );
    }

    #[test]
    fn leaf_tab_and_fullscreen_capsule_gdi_rendering_paints_glacier_accent_and_active_surface() {
        let screens = make_screens(&[("1. DELL U2723QE", true), ("2. LG 27GP950", false)]);
        let pending = Some((Some(1), 1001));

        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let w = 900i32;
        let h = 60i32;
        unsafe {
            let mem_dc = CreateCompatibleDC(null_mut());
            assert!(!mem_dc.is_null());
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let dib = CreateDIBSection(mem_dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!dib.is_null() && !bits.is_null());
            let old = SelectObject(mem_dc, dib);

            let area = rect(0, 0, w, 600);
            chrome.paint_title_with_displays(
                mem_dc,
                area,
                Button::DisplayTab(1001),
                Button::None,
                false,
                true,
                &screens,
                pending,
            );
            let pixels = std::slice::from_raw_parts(bits.cast::<u32>(), (w * h) as usize);
            let to_bgra = |c: u32| {
                let r = c & 0xff;
                let g = (c >> 8) & 0xff;
                let b = (c >> 16) & 0xff;
                (r << 16) | (g << 8) | b
            };
            let active_bg_bgra = to_bgra(TAB_ACTIVE_BG);
            let glacier_bgra = to_bgra(GLACIER);
            assert!(
                pixels.iter().any(|&p| (p & 0x00ff_ffff) == active_bg_bgra),
                "expected active leaf tab #22272E surface pixel"
            );
            assert!(
                pixels.iter().any(|&p| (p & 0x00ff_ffff) == glacier_bgra),
                "expected 2px Glacier #8EC5D0 active indicator pixel"
            );

            // Fullscreen pod rendering also paints Glacier active capsule.
            fill(mem_dc, rect(0, 0, w, h), 0);
            chrome.paint_fullscreen_controls_with_displays(
                mem_dc,
                area,
                Button::DisplayTab(1001),
                &screens,
                pending,
            );
            let fs_pixels = std::slice::from_raw_parts(bits.cast::<u32>(), (w * h) as usize);
            assert!(
                fs_pixels
                    .iter()
                    .any(|&p| (p & 0x00ff_ffff) == glacier_bgra),
                "expected Glacier #8EC5D0 active screen capsule in fullscreen pod"
            );

            SelectObject(mem_dc, old);
            DeleteObject(dib);
            DeleteDC(mem_dc);
        }
    }

    #[test]
    fn fullscreen_restore_handle_hits_show_toolbar_and_hover_reveals_controls() {
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let area = rect(0, 0, 1920, 1080);
        let handle = chrome.fullscreen_restore_handle(area);
        let cx = (handle.left + handle.right) / 2;
        let cy = (handle.top + handle.bottom) / 2;
        assert_eq!(
            chrome.button_with_displays(area, (cx, cy), true, false, false, false, &[], None),
            Button::ShowToolbar
        );
        assert!(chrome.fullscreen_hover(area, (cx, cy), false));
        assert!(chrome.fullscreen_hover(area, (cx, 15), false));
        assert!(!chrome.fullscreen_hover(area, (cx, 40), false));
    }

    #[test]
    fn borderless_window_hit_test_preserves_top_center_hover_and_edge_resize() {
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let area = rect(0, 0, 1280, 720);
        let screens: Vec<DisplayItem> = Vec::new();
        let panel = chrome.fullscreen_layout(area, &screens, None).panel;
        let top_center_x = (panel.left + panel.right) / 2;

        // Top-center edge yields HTCLIENT in borderless mode so WM_MOUSEMOVE reveals the floating bar.
        assert_eq!(
            chrome.hit_with_displays_for_mode(
                area,
                top_center_x,
                2,
                false,
                true,
                false,
                true,
                &screens,
                None,
            ) as u32,
            HTCLIENT
        );
        // Top edge outside the floating bar still allows vertical resize.
        assert_eq!(
            chrome.hit_with_displays_for_mode(
                area,
                40,
                2,
                false,
                true,
                false,
                true,
                &screens,
                None,
            ) as u32,
            HTTOP
        );
        // Interior of former 44px titlebar is HTCLIENT (not HTCAPTION) when borderless.
        assert_eq!(
            chrome.hit_with_displays_for_mode(
                area,
                200,
                22,
                false,
                true,
                false,
                true,
                &screens,
                None,
            ) as u32,
            HTCLIENT
        );
        // Left/bottom edges remain resizable in borderless windowed mode.
        assert_eq!(
            chrome.hit_with_displays_for_mode(
                area,
                2,
                300,
                false,
                true,
                false,
                true,
                &screens,
                None,
            ) as u32,
            HTLEFT
        );
        assert_eq!(
            chrome.hit_with_displays_for_mode(
                area,
                1278,
                718,
                false,
                true,
                false,
                true,
                &screens,
                None,
            ) as u32,
            HTBOTTOMRIGHT
        );
    }

    #[test]
    fn narrow_borderless_window_multi_display_buttons_never_overlap_and_hit_test_matches_paint_order()
    {
        let chrome = Chrome {
            dpi: 96,
            title: null_mut(),
            body: null_mut(),
            heading: null_mut(),
            waiting: loading::Palette::new(true),
            host_name: None,
        };
        let center = |r: RECT| ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
        for screen_count in [5usize, 6, 8] {
            let titles: Vec<String> = (1..=screen_count).map(|i| format!("Display {i}")).collect();
            let specs: Vec<(&str, bool)> = titles
                .iter()
                .enumerate()
                .map(|(i, t)| (t.as_str(), i == 2))
                .collect();
            let screens = make_screens(&specs);
            for width in [330, 300, 260] {
                let area = rect(0, 0, width, 600);
                let layout = chrome.fullscreen_layout(area, &screens, None);
                let track = layout.tab_track.expect("multi-display track");
                let div_x = layout.divider_x.expect("divider");

                // Strictly non-overlapping left-to-right geometry within panel.
                assert!(
                    track.left >= layout.panel.left,
                    "w={width} n={screen_count}: track left outside panel"
                );
                assert!(
                    track.right < div_x,
                    "w={width} n={screen_count}: track overlaps divider"
                );
                assert!(
                    div_x < layout.exit_fullscreen.left,
                    "w={width} n={screen_count}: divider overlaps exit button"
                );
                assert!(
                    layout.exit_fullscreen.right < layout.controls.left,
                    "w={width} n={screen_count}: exit overlaps controls"
                );
                assert!(
                    layout.controls.right < layout.disconnect.left,
                    "w={width} n={screen_count}: controls ({:?}) overlaps disconnect ({:?})",
                    (layout.controls.left, layout.controls.right),
                    (layout.disconnect.left, layout.disconnect.right)
                );
                assert!(
                    layout.disconnect.right <= layout.panel.right,
                    "w={width} n={screen_count}: disconnect overflows panel right"
                );

                // Every action button and visible tab/overflow slot is clickable.
                assert_eq!(
                    chrome.button_with_displays(
                        area,
                        center(layout.exit_fullscreen),
                        true,
                        false,
                        true,
                        false,
                        &screens,
                        None,
                    ),
                    Button::ExitFullscreen
                );
                assert_eq!(
                    chrome.button_with_displays(
                        area,
                        center(layout.controls),
                        true,
                        false,
                        true,
                        false,
                        &screens,
                        None,
                    ),
                    Button::Controls
                );
                assert_eq!(
                    chrome.button_with_displays(
                        area,
                        center(layout.disconnect),
                        true,
                        false,
                        true,
                        false,
                        &screens,
                        None,
                    ),
                    Button::Close
                );
                for slot in &layout.tab_slots {
                    assert_eq!(
                        chrome.button_with_displays(
                            area,
                            center(slot.bounds),
                            true,
                            false,
                            true,
                            false,
                            &screens,
                            None,
                        ),
                        slot.button
                    );
                }
            }
        }

        // Verify hit-test priority matches paint order (Disconnect painted on top of Controls).
        let overlapping = FullscreenBarLayout {
            panel: rect(0, 6, 300, 42),
            tab_track: None,
            tab_slots: vec![ScreenTabSlot {
                button: Button::DisplayTab(1000),
                bounds: rect(10, 12, 80, 29),
                label: "1".into(),
                ordinal: 1,
                active: true,
                pending: false,
                show_icon: false,
            }],
            divider_x: None,
            exit_fullscreen: rect(50, 12, 80, 29),
            controls: rect(100, 12, 80, 29),
            disconnect: rect(140, 12, 80, 29),
        };
        assert_eq!(hit_test_fullscreen_bar(&overlapping, 150, 20), Button::Close);
        assert_eq!(hit_test_fullscreen_bar(&overlapping, 110, 20), Button::Controls);
        assert_eq!(hit_test_fullscreen_bar(&overlapping, 60, 20), Button::ExitFullscreen);
        assert_eq!(hit_test_fullscreen_bar(&overlapping, 20, 20), Button::DisplayTab(1000));
    }

    #[test]
    fn fullscreen_hover_exit_region_strictly_contains_enter_region_without_edge_oscillation() {
        let _guard = crate::stream_bar::DISPLAY_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for dpi in [96, 120, 144, 192] {
            let chrome = Chrome {
                dpi,
                title: null_mut(),
                body: null_mut(),
                heading: null_mut(),
                waiting: loading::Palette::new(true),
                host_name: None,
            };
            for width in [800, 1920] {
                let area = rect(0, 0, width, 900);
                let panel = chrome.fullscreen_panel(area);
                let enter_pad = chrome.s(24);
                let enter_left = (panel.left - enter_pad).max(area.left);
                let enter_right = (panel.right + enter_pad).min(area.right);
                let enter_bottom = chrome.s(16);

                // Every point in the left and right 24-lp edge bands that enters hover
                // must remain hovered once shown (no 2-state oscillation).
                let left_band = enter_left..panel.left;
                let right_band = panel.right..enter_right;
                for x in left_band.chain(right_band) {
                    for y in [0, enter_bottom / 2, enter_bottom - 1] {
                        let entered = chrome.fullscreen_hover(area, (x, y), false);
                        assert!(
                            entered,
                            "dpi={dpi} w={width} ({x},{y}) should enter hover"
                        );
                        let stayed = chrome.fullscreen_hover(area, (x, y), true);
                        assert!(
                            stayed,
                            "dpi={dpi} w={width} ({x},{y}) flickered: entered=true but stayed=false"
                        );
                    }
                }

                // Exhaustively verify hysteresis invariant across the top band:
                // fullscreen_hover(pt, false) => fullscreen_hover(pt, true).
                for y in 0..=(enter_bottom + 4) {
                    let scan_left = (enter_left - 4).max(area.left);
                    let scan_right = (enter_right + 4).min(area.right);
                    for x in scan_left..scan_right {
                        if chrome.fullscreen_hover(area, (x, y), false) {
                            assert!(
                                chrome.fullscreen_hover(area, (x, y), true),
                                "dpi={dpi} w={width} ({x},{y}) violated hysteresis superset invariant"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Hit-tests the fullscreen/borderless floating bar in reverse paint order
/// (Disconnect -> Controls -> ExitFullscreen -> display tabs in reverse),
/// so the topmost painted element always receives the click.
pub(crate) fn hit_test_fullscreen_bar(layout: &FullscreenBarLayout, x: i32, y: i32) -> Button {
    if inside(layout.disconnect, x, y) {
        return Button::Close;
    }
    if inside(layout.controls, x, y) {
        return Button::Controls;
    }
    if inside(layout.exit_fullscreen, x, y) {
        return Button::ExitFullscreen;
    }
    for slot in layout.tab_slots.iter().rev() {
        if inside(slot.bounds, x, y) {
            return slot.button;
        }
    }
    Button::None
}
