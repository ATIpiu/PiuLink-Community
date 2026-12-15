use super::super::{animations_enabled, rgb, Colors, FrameClock, Spring, WHITE};
use super::layered::{draw_layered_box, draw_layered_line, draw_layered_text, present_layered_argb};
use super::POPOVER_TIMER;
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_UP},
        WindowsAndMessaging::*,
    },
};

// ============================================================================
// 1. 120Hz Spring Frosted Popover Menu (`UpdateLayeredWindow`)
// ============================================================================

struct PopoverMenu {
    items: Vec<String>,
    active: Option<usize>,
    hovered: Option<usize>,
    chosen: Option<usize>,
    closed: bool,
    scroll: usize,
    visible_rows: usize,
    colors: Colors,
    dpi: i32,
    screen_x: i32,
    screen_y: i32,
    win_w: i32,
    win_h: i32,
    shadow: i32,
    row_h: i32,
    pad_y: i32,
    open_upward: bool,
    entrance: Spring,
    hover_y: Spring,
    hover_alpha: Spring,
    clock: FrameClock,
    font_body: HFONT,
    font_bold: HFONT,
    buffer: Vec<u32>,
}

impl PopoverMenu {
    unsafe fn render(&mut self, hwnd: HWND) {
        self.buffer.fill(0);
        let p = self.entrance.pos.clamp(0.0, 1.15);
        let opacity = p.clamp(0.0, 1.0);
        let scale = 0.94 + 0.06 * p;
        let y_shift = if self.open_upward {
            6.0 * (1.0 - p)
        } else {
            -6.0 * (1.0 - p)
        } * (self.dpi as f32 / 96.0);

        let base_w = (self.win_w - self.shadow * 2) as f32;
        let base_h = (self.win_h - self.shadow * 2) as f32;
        let cw = base_w * scale;
        let ch = base_h * scale;
        let cx = self.shadow as f32 + (base_w - cw) * 0.5;
        let cy = self.shadow as f32 + (base_h - ch) * 0.5 + y_shift;
        let s = self.dpi as f32 / 96.0;

        let card_fill = if self.colors.dark {
            rgb(34, 36, 41) // #222429 Frosted Graphite
        } else {
            WHITE
        };
        let card_rim = if self.colors.dark {
            rgb(60, 63, 72)
        } else {
            self.colors.border
        };
        draw_layered_box(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            (cx, cy, cw, ch),
            14.0 * s,
            card_fill,
            Some(card_rim),
            opacity,
            self.shadow as f32,
        );

        let ha = self.hover_alpha.pos.clamp(0.0, 1.0) * opacity;
        if ha > 0.01 {
            let hy = cy + self.pad_y as f32 * scale + self.hover_y.pos * scale;
            let pad_x = 6.0 * s * scale;
            draw_layered_box(
                &mut self.buffer,
                self.win_w,
                self.win_h,
                (
                    cx + pad_x,
                    hy,
                    cw - pad_x * 2.0,
                    (self.row_h as f32 - 2.0 * s) * scale,
                ),
                9.0 * s,
                self.colors.selected,
                None,
                ha,
                0.0,
            );
        }

        for vis in 0..self.visible_rows {
            let idx = self.scroll + vis;
            let Some(label) = self.items.get(idx) else {
                break;
            };
            let ry = (cy + (self.pad_y + vis as i32 * self.row_h) as f32 * scale).round() as i32;
            let rh = (self.row_h as f32 * scale).round() as i32;
            let is_active = self.active == Some(idx);
            let is_hover = self.hovered == Some(idx);

            if is_active {
                let ckx = cx + 17.0 * s * scale;
                let cky = ry as f32 + rh as f32 * 0.52;
                draw_layered_line(
                    &mut self.buffer,
                    self.win_w,
                    self.win_h,
                    (ckx - 4.0 * s, cky - 0.2 * s),
                    (ckx - 1.0 * s, cky + 3.0 * s),
                    1.8 * s,
                    self.colors.online,
                    opacity,
                );
                draw_layered_line(
                    &mut self.buffer,
                    self.win_w,
                    self.win_h,
                    (ckx - 1.0 * s, cky + 3.0 * s),
                    (ckx + 4.8 * s, cky - 3.6 * s),
                    1.8 * s,
                    self.colors.online,
                    opacity,
                );
            }

            let text_rect = RECT {
                left: (cx + 31.0 * s * scale).round() as i32,
                top: ry,
                right: (cx + cw - 12.0 * s * scale).round() as i32,
                bottom: ry + rh,
            };
            let ink = if is_hover || is_active {
                self.colors.ink
            } else if self.colors.dark {
                rgb(218, 220, 226)
            } else {
                self.colors.ink
            };
            draw_layered_text(
                &mut self.buffer,
                self.win_w,
                self.win_h,
                text_rect,
                label,
                if is_active {
                    self.font_bold
                } else {
                    self.font_body
                },
                ink,
                opacity,
                DT_LEFT,
            );
        }

        // Scrollbar thumb when scrollable
        if self.items.len() > self.visible_rows {
            let track_h = (self.visible_rows as i32 * self.row_h) as f32 * scale;
            let thumb_h = (track_h * (self.visible_rows as f32 / self.items.len() as f32))
                .max(18.0 * s);
            let max_scroll = (self.items.len() - self.visible_rows).max(1) as f32;
            let thumb_y = cy
                + self.pad_y as f32 * scale
                + (track_h - thumb_h) * (self.scroll as f32 / max_scroll);
            draw_layered_box(
                &mut self.buffer,
                self.win_w,
                self.win_h,
                (cx + cw - 6.0 * s, thumb_y, 3.0 * s, thumb_h),
                2.0 * s,
                self.colors.muted,
                None,
                opacity * 0.65,
                0.0,
            );
        }

        present_layered_argb(hwnd, self.screen_x, self.screen_y, self.win_w, self.win_h, &self.buffer);
    }

    fn row_at(&self, pt_x: i32, pt_y: i32) -> Option<usize> {
        let left = self.shadow;
        let right = self.win_w - self.shadow;
        let top = self.shadow + self.pad_y;
        let bottom = top + self.visible_rows as i32 * self.row_h;
        if pt_x < left || pt_x >= right || pt_y < top || pt_y >= bottom {
            return None;
        }
        let vis = ((pt_y - top) / self.row_h) as usize;
        let idx = self.scroll + vis;
        (idx < self.items.len()).then_some(idx)
    }

    fn set_hover(&mut self, idx: Option<usize>) {
        self.hovered = idx;
        if let Some(i) = idx {
            if i >= self.scroll && i < self.scroll + self.visible_rows {
                let target_y = ((i - self.scroll) as i32 * self.row_h) as f32;
                if self.hover_alpha.pos < 0.05 {
                    self.hover_y.snap(target_y);
                } else {
                    self.hover_y.set_target(target_y);
                }
                self.hover_alpha.set_target(1.0);
                return;
            }
        }
        self.hover_alpha.set_target(0.0);
    }
}

fn fit_popover_width(anchor_x: i32, left: i32, right: i32, preferred: i32, inset: i32) -> (i32, i32) {
    let available = (right - left).max(1);
    let margin = inset.min((available - 1) / 2);
    let width = preferred.min(available - margin * 2);
    (anchor_x.clamp(left + margin, right - margin - width), width)
}

#[cfg(test)]
mod tests {
    use super::fit_popover_width;

    #[test]
    fn popover_fits_narrow_and_secondary_monitor_work_areas() {
        assert_eq!(fit_popover_width(60, 0, 720, 850, 16), (16, 688));
        assert_eq!(fit_popover_width(-90, -1920, 0, 330, 4), (-334, 330));
    }
}

pub unsafe fn open_popover_menu(
    owner: HWND,
    anchor_screen: RECT,
    items: &[String],
    active_index: Option<usize>,
    dark: bool,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let monitor = MonitorFromRect(&anchor_screen, MONITOR_DEFAULTTONEAREST);
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(monitor, &mut mi) == 0 || mi.rcWork.right <= mi.rcWork.left || mi.rcWork.bottom <= mi.rcWork.top {
        return None;
    }
    let work = mi.rcWork;
    let class_name = crate::window::wide("PiuLinkFrostedPopover");
    let instance = GetModuleHandleW(null());
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(popover_proc),
        hInstance: instance,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: class_name.as_ptr(),
        ..Default::default()
    };
    let _ = RegisterClassW(&class);

    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let px = |v: i32| v * dpi / 96;
    let colors = Colors::load(dark);
    let face = crate::window::wide("Microsoft YaHei UI");
    let make_font = |size: i32, weight: i32| {
        CreateFontW(
            -(size * dpi / 96),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            face.as_ptr(),
        )
    };
    let font_body = make_font(14, FW_NORMAL as i32);
    let font_bold = make_font(14, FW_SEMIBOLD as i32);

    // Measure item widths for crisp popover sizing
    let meas_dc = CreateCompatibleDC(null_mut());
    let mut max_text_w = px(96);
    if !meas_dc.is_null() {
        let old = SelectObject(meas_dc, font_bold);
        for item in items {
            let mut r = RECT::default();
            let w_str: Vec<u16> = item.encode_utf16().chain([0]).collect();
            DrawTextW(meas_dc, w_str.as_ptr(), -1, &mut r, DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX);
            max_text_w = max_text_w.max(r.right - r.left);
        }
        SelectObject(meas_dc, old);
        DeleteDC(meas_dc);
    }

    let shadow = px(18);
    let row_h = px(34);
    let pad_y = px(6);
    let available_height = (work.bottom - anchor_screen.bottom).max(anchor_screen.top - work.top);
    let rows_that_fit = ((available_height - px(4) - 2 * pad_y) / row_h).max(1) as usize;
    let visible_rows = items.len().min(8).min(rows_that_fit);
    let anchor_w = (anchor_screen.right - anchor_screen.left).max(px(120));
    let preferred_width = anchor_w.max(max_text_w + px(54)).min(px(380));
    let (card_x, card_w) = fit_popover_width(anchor_screen.left, work.left, work.right, preferred_width, px(4));
    let card_h = pad_y * 2 + visible_rows as i32 * row_h;
    let win_w = card_w + shadow * 2;
    let win_h = card_h + shadow * 2;

    let open_upward = anchor_screen.bottom + px(4) + card_h > work.bottom
        && anchor_screen.top - px(4) - card_h >= work.top;
    let card_y = if open_upward {
        anchor_screen.top - px(4) - card_h
    } else {
        anchor_screen.bottom + px(4)
    };
    let screen_x = card_x - shadow;
    let screen_y = card_y.clamp(work.top, (work.bottom - card_h).max(work.top)) - shadow;

    let initial_scroll = active_index
        .map(|idx| idx.saturating_sub(visible_rows / 2))
        .unwrap_or(0)
        .min(items.len().saturating_sub(visible_rows));
    let initial_hover_y = active_index
        .filter(|&i| i >= initial_scroll && i < initial_scroll + visible_rows)
        .map(|i| ((i - initial_scroll) as i32 * row_h) as f32)
        .unwrap_or(0.0);

    let mut entrance = Spring::new(if animations_enabled() { 0.0 } else { 1.0 });
    entrance.set_target(1.0);

    let state = Box::new(RefCell::new(PopoverMenu {
        items: items.to_vec(),
        active: active_index,
        hovered: active_index,
        chosen: None,
        closed: false,
        scroll: initial_scroll,
        visible_rows,
        colors,
        dpi,
        screen_x,
        screen_y,
        win_w,
        win_h,
        shadow,
        row_h,
        pad_y,
        open_upward,
        entrance,
        hover_y: Spring::new(initial_hover_y),
        hover_alpha: Spring::new(if active_index.is_some() { 1.0 } else { 0.0 }),
        clock: FrameClock::new(),
        font_body,
        font_bold,
        buffer: vec![0u32; (win_w * win_h) as usize],
    }));

    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        class_name.as_ptr(),
        crate::window::wide("").as_ptr(),
        WS_POPUP,
        screen_x,
        screen_y,
        win_w,
        win_h,
        owner,
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        DeleteObject(font_body);
        DeleteObject(font_bold);
        return None;
    }

    SetWindowLongPtrW(
        hwnd,
        GWLP_USERDATA,
        (&*state as *const RefCell<PopoverMenu>) as isize,
    );
    state.borrow_mut().render(hwnd);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetTimer(hwnd, POPOVER_TIMER, 8, None);

    let mut msg = MSG::default();
    while !state.borrow().closed && IsWindow(hwnd) != 0 {
        let ret = GetMessageW(&mut msg, null_mut(), 0, 0);
        if ret <= 0 {
            if ret == 0 {
                PostQuitMessage(msg.wParam as i32);
            }
            break;
        }
        if matches!(
            msg.message,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN
        ) && msg.hwnd != hwnd
        {
            state.borrow_mut().closed = true;
            break;
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    KillTimer(hwnd, POPOVER_TIMER);
    if IsWindow(hwnd) != 0 {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
    }
    DeleteObject(font_body);
    DeleteObject(font_bold);
    let chosen = state.borrow().chosen;
    chosen
}

unsafe extern "system" fn popover_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<PopoverMenu>;
        let Some(cell) = ptr.as_ref() else {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        };
        match message {
            WM_ACTIVATE if (wparam & 0xffff) == WA_INACTIVE as usize => {
                if let Ok(mut menu) = cell.try_borrow_mut() {
                    menu.closed = true;
                }
                return 0;
            }
            WM_MOUSEMOVE => {
                let x = (lparam as i16) as i32;
                let y = ((lparam >> 16) as i16) as i32;
                if let Ok(mut menu) = cell.try_borrow_mut() {
                    let row = menu.row_at(x, y);
                    if row != menu.hovered {
                        menu.set_hover(row);
                        menu.clock.reset();
                        SetTimer(hwnd, POPOVER_TIMER, 8, None);
                    }
                }
                return 0;
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam >> 16) as i16) as i32;
                if let Ok(mut menu) = cell.try_borrow_mut() {
                    if menu.items.len() > menu.visible_rows {
                        let max_scroll = menu.items.len() - menu.visible_rows;
                        if delta < 0 {
                            menu.scroll = (menu.scroll + 1).min(max_scroll);
                        } else if delta > 0 {
                            menu.scroll = menu.scroll.saturating_sub(1);
                        }
                        menu.render(hwnd);
                    }
                }
                return 0;
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP => {
                let x = (lparam as i16) as i32;
                let y = ((lparam >> 16) as i16) as i32;
                if let Ok(mut menu) = cell.try_borrow_mut() {
                    if let Some(idx) = menu.row_at(x, y) {
                        if message == WM_LBUTTONDOWN || menu.entrance.pos > 0.6 {
                            menu.chosen = Some(idx);
                            menu.closed = true;
                        }
                    } else if message == WM_LBUTTONDOWN {
                        menu.closed = true;
                    }
                }
                return 0;
            }
            WM_KEYDOWN => {
                if let Ok(mut menu) = cell.try_borrow_mut() {
                    match wparam as u16 {
                        VK_ESCAPE => menu.closed = true,
                        VK_RETURN | VK_SPACE => {
                            menu.chosen = menu.hovered.or(menu.active);
                            menu.closed = true;
                        }
                        VK_UP => {
                            let next = menu
                                .hovered
                                .or(menu.active)
                                .unwrap_or(0)
                                .saturating_sub(1);
                            if next < menu.scroll {
                                menu.scroll = next;
                            }
                            menu.set_hover(Some(next));
                            menu.clock.reset();
                            SetTimer(hwnd, POPOVER_TIMER, 8, None);
                        }
                        VK_DOWN => {
                            let max_idx = menu.items.len().saturating_sub(1);
                            let next = (menu.hovered.or(menu.active).unwrap_or(0) + 1).min(max_idx);
                            if next >= menu.scroll + menu.visible_rows {
                                menu.scroll = next + 1 - menu.visible_rows;
                            }
                            menu.set_hover(Some(next));
                            menu.clock.reset();
                            SetTimer(hwnd, POPOVER_TIMER, 8, None);
                        }
                        _ => {}
                    }
                }
                return 0;
            }
            WM_TIMER if wparam == POPOVER_TIMER => {
                let mut keep = false;
                if let Ok(mut menu) = cell.try_borrow_mut() {
                    let dt = menu.clock.dt();
                    let e_mov = menu.entrance.step(dt, 460.0, 30.0);
                    let y_mov = menu.hover_y.step(dt, 520.0, 34.0);
                    let a_mov = menu.hover_alpha.step(dt, 460.0, 30.0);
                    keep = e_mov || y_mov || a_mov;
                    menu.render(hwnd);
                }
                if !keep {
                    KillTimer(hwnd, POPOVER_TIMER);
                }
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }))
    .unwrap_or_else(|_| DefWindowProcW(hwnd, message, wparam, lparam))
}
