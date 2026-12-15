use super::super::{animations_enabled, premul_bgra, rgb, Colors, FrameClock, Spring, WHITE};
use super::layered::{draw_layered_box, draw_layered_text, present_layered_argb};
use super::POPOVER_TIMER;
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::{DataExchange::GetClipboardSequenceNumber, LibraryLoader::GetModuleHandleW},
    UI::{
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{EnableWindow, VK_ESCAPE},
        WindowsAndMessaging::*,
    },
};

// ============================================================================
// 2. 120Hz Fluid Frosted QR Sheet (`show_qr_sheet`)
// ============================================================================

struct QrSheet {
    pc_name: String,
    link: String,
    qr: qrcode::QrCode,
    copied: bool,
    hovered_btn: u8, // 0=none, 1=copy, 2=close
    closed: bool,
    colors: Colors,
    dpi: i32,
    screen_x: i32,
    screen_y: i32,
    win_w: i32,
    win_h: i32,
    shadow: i32,
    entrance: Spring,
    clock: FrameClock,
    scrim: HWND,
    font_title: HFONT,
    font_body: HFONT,
    font_bold: HFONT,
    buffer: Vec<u32>,
}

impl QrSheet {
    fn button_rects(&self) -> (RECT, RECT) {
        let s = |v: i32| v * self.dpi / 96;
        let card_left = self.shadow;
        let card_top = self.shadow;
        let card_w = self.win_w - self.shadow * 2;
        let btn_y = card_top + s(394);
        let copy_w = s(172);
        let close_w = s(96);
        let gap = s(10);
        let start_x = card_left + (card_w - (copy_w + gap + close_w)) / 2;
        (
            RECT {
                left: start_x,
                top: btn_y,
                right: start_x + copy_w,
                bottom: btn_y + s(38),
            },
            RECT {
                left: start_x + copy_w + gap,
                top: btn_y,
                right: start_x + copy_w + gap + close_w,
                bottom: btn_y + s(38),
            },
        )
    }

    unsafe fn render(&mut self, hwnd: HWND) {
        self.buffer.fill(0);
        let p = self.entrance.pos.clamp(0.0, 1.08);
        let opacity = p.clamp(0.0, 1.0);
        let scale = 0.93 + 0.07 * p;
        let s = self.dpi as f32 / 96.0;
        let y_shift = 12.0 * (1.0 - p) * s;

        if !self.scrim.is_null() {
            let scrim_alpha = (opacity * 128.0) as u8;
            SetLayeredWindowAttributes(self.scrim, 0, scrim_alpha, LWA_ALPHA);
        }

        let base_w = (self.win_w - self.shadow * 2) as f32;
        let base_h = (self.win_h - self.shadow * 2) as f32;
        let cw = base_w * scale;
        let ch = base_h * scale;
        let cx = self.shadow as f32 + (base_w - cw) * 0.5;
        let cy = self.shadow as f32 + (base_h - ch) * 0.5 + y_shift;

        let card_fill = if self.colors.dark {
            rgb(30, 32, 37)
        } else {
            WHITE
        };
        let card_rim = if self.colors.dark {
            rgb(62, 65, 74)
        } else {
            self.colors.border
        };
        draw_layered_box(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            (cx, cy, cw, ch),
            22.0 * s,
            card_fill,
            Some(card_rim),
            opacity,
            self.shadow as f32,
        );

        // Title & Subtitle
        let title_rect = RECT {
            left: (cx + 24.0 * s).round() as i32,
            top: (cy + 20.0 * s * scale).round() as i32,
            right: (cx + cw - 24.0 * s).round() as i32,
            bottom: (cy + 52.0 * s * scale).round() as i32,
        };
        draw_layered_text(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            title_rect,
            &format!("扫码连接 · {}", self.pc_name),
            self.font_title,
            self.colors.ink,
            opacity,
            DT_CENTER,
        );

        let sub_rect = RECT {
            left: (cx + 20.0 * s).round() as i32,
            top: (cy + 52.0 * s * scale).round() as i32,
            right: (cx + cw - 20.0 * s).round() as i32,
            bottom: (cy + 76.0 * s * scale).round() as i32,
        };
        draw_layered_text(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            sub_rect,
            "使用手机、平板或另一台电脑的 PiuLink 扫码直连",
            self.font_body,
            self.colors.muted,
            opacity,
            DT_CENTER,
        );

        // White QR Plate + Exact 4-module Quiet Zone
        let plate_side = 286.0 * s * scale;
        let plate_x = cx + (cw - plate_side) * 0.5;
        let plate_y = cy + 88.0 * s * scale;
        draw_layered_box(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            (plate_x, plate_y, plate_side, plate_side),
            18.0 * s,
            WHITE,
            Some(self.colors.border),
            opacity,
            0.0,
        );

        let modules = self.qr.width() as i32;
        let total_mods = modules + 8;
        let mod_px = ((plate_side as i32 - (12.0 * s) as i32) / total_mods).max(1);
        let qr_total = mod_px * total_mods;
        let qr_left = (plate_x + (plate_side - qr_total as f32) * 0.5).round() as i32 + mod_px * 4;
        let qr_top = (plate_y + (plate_side - qr_total as f32) * 0.5).round() as i32 + mod_px * 4;
        let dark_px = premul_bgra(16.0, 17.0, 20.0, opacity);

        for my in 0..modules {
            for mx in 0..modules {
                if self.qr[(mx as usize, my as usize)] == qrcode::Color::Dark {
                    let x0 = (qr_left + mx * mod_px).max(0);
                    let y0 = (qr_top + my * mod_px).max(0);
                    let x1 = (x0 + mod_px).min(self.win_w);
                    let y1 = (y0 + mod_px).min(self.win_h);
                    for py in y0..y1 {
                        let row = (py * self.win_w) as usize;
                        for px in x0..x1 {
                            self.buffer[row + px as usize] = dark_px;
                        }
                    }
                }
            }
        }

        // Action Capsules: Copy Invite + Close
        let (copy_r, close_r) = self.button_rects();
        let map_btn = |r: RECT| {
            let bx = cx + ((r.left - self.shadow) as f32) * scale;
            let by = cy + ((r.top - self.shadow) as f32) * scale;
            let bw = (r.right - r.left) as f32 * scale;
            let bh = (r.bottom - r.top) as f32 * scale;
            (bx, by, bw, bh)
        };
        let (c_bx, c_by, c_bw, c_bh) = map_btn(copy_r);
        let (copy_fill, copy_ink, copy_text) = if self.copied {
            (self.colors.online_pill, self.colors.online, "✓ 已复制连接码")
        } else if self.hovered_btn == 1 {
            (super::super::brighten(self.colors.accent, -10), self.colors.on_accent, "复制本机连接码")
        } else {
            (self.colors.accent, self.colors.on_accent, "复制本机连接码")
        };
        draw_layered_box(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            (c_bx, c_by, c_bw, c_bh),
            c_bh * 0.5,
            copy_fill,
            self.copied.then_some(self.colors.online),
            opacity,
            0.0,
        );
        draw_layered_text(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            RECT {
                left: c_bx.round() as i32,
                top: c_by.round() as i32,
                right: (c_bx + c_bw).round() as i32,
                bottom: (c_by + c_bh).round() as i32,
            },
            copy_text,
            self.font_bold,
            copy_ink,
            opacity,
            DT_CENTER,
        );

        let (x_bx, x_by, x_bw, x_bh) = map_btn(close_r);
        let close_fill = if self.hovered_btn == 2 {
            self.colors.selected
        } else {
            self.colors.rail_light
        };
        draw_layered_box(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            (x_bx, x_by, x_bw, x_bh),
            x_bh * 0.5,
            close_fill,
            Some(self.colors.border),
            opacity,
            0.0,
        );
        draw_layered_text(
            &mut self.buffer,
            self.win_w,
            self.win_h,
            RECT {
                left: x_bx.round() as i32,
                top: x_by.round() as i32,
                right: (x_bx + x_bw).round() as i32,
                bottom: (x_by + x_bh).round() as i32,
            },
            "关闭",
            self.font_body,
            self.colors.ink,
            opacity,
            DT_CENTER,
        );

        present_layered_argb(hwnd, self.screen_x, self.screen_y, self.win_w, self.win_h, &self.buffer);
    }
}

pub unsafe fn show_qr_sheet(owner: HWND, pc_name: &str, invite_link: &str, dark: bool) -> bool {
    let Ok(qr) = qrcode::QrCode::new(invite_link.as_bytes()) else {
        return false;
    };
    let instance = GetModuleHandleW(null());
    let scrim_class = crate::window::wide("PiuLinkQrScrim");
    let sheet_class = crate::window::wide("PiuLinkQrSheet");
    let _ = RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(scrim_proc),
        hInstance: instance,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
        lpszClassName: scrim_class.as_ptr(),
        ..Default::default()
    });
    let _ = RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(qr_sheet_proc),
        hInstance: instance,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: sheet_class.as_ptr(),
        ..Default::default()
    });

    let dpi = GetDpiForWindow(owner).max(96) as i32;
    let s = |v: i32| v * dpi / 96;
    let mut owner_rect = RECT::default();
    GetWindowRect(owner, &mut owner_rect);

    let scrim = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW,
        scrim_class.as_ptr(),
        crate::window::wide("").as_ptr(),
        WS_POPUP,
        owner_rect.left,
        owner_rect.top,
        (owner_rect.right - owner_rect.left).max(1),
        (owner_rect.bottom - owner_rect.top).max(1),
        owner,
        null_mut(),
        instance,
        null(),
    );
    if !scrim.is_null() {
        SetLayeredWindowAttributes(scrim, 0, 0, LWA_ALPHA);
        ShowWindow(scrim, SW_SHOWNOACTIVATE);
    }

    let shadow = s(22);
    let card_w = s(376);
    let card_h = s(452);
    let win_w = card_w + shadow * 2;
    let win_h = card_h + shadow * 2;
    let screen_x = owner_rect.left + (owner_rect.right - owner_rect.left - win_w) / 2;
    let screen_y = owner_rect.top + (owner_rect.bottom - owner_rect.top - win_h) / 2;

    let face = crate::window::wide("Microsoft YaHei UI");
    let make_font = |sz: i32, wt: i32| {
        CreateFontW(
            -(sz * dpi / 96),
            0,
            0,
            0,
            wt,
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
    let font_title = make_font(19, FW_BOLD as i32);
    let font_body = make_font(13, FW_NORMAL as i32);
    let font_bold = make_font(14, FW_SEMIBOLD as i32);

    let mut entrance = Spring::new(if animations_enabled() { 0.0 } else { 1.0 });
    entrance.set_target(1.0);

    let state = Box::new(RefCell::new(QrSheet {
        pc_name: pc_name.to_owned(),
        link: invite_link.to_owned(),
        qr,
        copied: false,
        hovered_btn: 0,
        closed: false,
        colors: Colors::load(dark),
        dpi,
        screen_x,
        screen_y,
        win_w,
        win_h,
        shadow,
        entrance,
        clock: FrameClock::new(),
        scrim,
        font_title,
        font_body,
        font_bold,
        buffer: vec![0u32; (win_w * win_h) as usize],
    }));

    let hwnd = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW,
        sheet_class.as_ptr(),
        crate::window::wide("PiuLink · 扫码连接本机").as_ptr(),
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
        if !scrim.is_null() {
            DestroyWindow(scrim);
        }
        DeleteObject(font_title);
        DeleteObject(font_body);
        DeleteObject(font_bold);
        return false;
    }

    if !scrim.is_null() {
        SetWindowLongPtrW(scrim, GWLP_USERDATA, hwnd as isize);
    }
    SetWindowLongPtrW(
        hwnd,
        GWLP_USERDATA,
        (&*state as *const RefCell<QrSheet>) as isize,
    );
    EnableWindow(owner, 0);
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
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }

    KillTimer(hwnd, POPOVER_TIMER);
    EnableWindow(owner, 1);
    if IsWindow(hwnd) != 0 {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
    }
    if !scrim.is_null() && IsWindow(scrim) != 0 {
        DestroyWindow(scrim);
    }
    SetForegroundWindow(owner);
    DeleteObject(font_title);
    DeleteObject(font_body);
    DeleteObject(font_bold);
    let copied = state.borrow().copied;
    copied
}

unsafe extern "system" fn scrim_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN) {
            let sheet = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as HWND;
            if !sheet.is_null() && IsWindow(sheet) != 0 {
                PostMessageW(sheet, WM_CLOSE, 0, 0);
            }
            return 0;
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }))
    .unwrap_or_else(|_| DefWindowProcW(hwnd, message, wparam, lparam))
}

unsafe extern "system" fn qr_sheet_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<QrSheet>;
        let Some(cell) = ptr.as_ref() else {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        };
        let in_rect = |r: RECT, x: i32, y: i32| x >= r.left && x < r.right && y >= r.top && y < r.bottom;
        match message {
            WM_MOUSEMOVE => {
                let x = (lparam as i16) as i32;
                let y = ((lparam >> 16) as i16) as i32;
                if let Ok(mut sheet) = cell.try_borrow_mut() {
                    let (copy_r, close_r) = sheet.button_rects();
                    let h = if in_rect(copy_r, x, y) {
                        1
                    } else if in_rect(close_r, x, y) {
                        2
                    } else {
                        0
                    };
                    if h != sheet.hovered_btn {
                        sheet.hovered_btn = h;
                        sheet.render(hwnd);
                    }
                }
                return 0;
            }
            WM_LBUTTONDOWN => {
                let x = (lparam as i16) as i32;
                let y = ((lparam >> 16) as i16) as i32;
                if let Ok(mut sheet) = cell.try_borrow_mut() {
                    let (copy_r, close_r) = sheet.button_rects();
                    if in_rect(copy_r, x, y) {
                        let seq = GetClipboardSequenceNumber();
                        if crate::clipboard::exchange(hwnd, Some(seq), Some(&sheet.link))
                            .is_some_and(|s| s.applied)
                        {
                            sheet.copied = true;
                            sheet.render(hwnd);
                        }
                    } else if in_rect(close_r, x, y)
                        || x < sheet.shadow
                        || x >= sheet.win_w - sheet.shadow
                        || y < sheet.shadow
                        || y >= sheet.win_h - sheet.shadow
                    {
                        sheet.closed = true;
                    }
                }
                return 0;
            }
            WM_KEYDOWN if wparam as u16 == VK_ESCAPE => {
                if let Ok(mut sheet) = cell.try_borrow_mut() {
                    sheet.closed = true;
                }
                return 0;
            }
            WM_CLOSE => {
                if let Ok(mut sheet) = cell.try_borrow_mut() {
                    sheet.closed = true;
                }
                return 0;
            }
            WM_TIMER if wparam == POPOVER_TIMER => {
                let mut keep = false;
                if let Ok(mut sheet) = cell.try_borrow_mut() {
                    let dt = sheet.clock.dt();
                    keep = sheet.entrance.step(dt, 440.0, 30.0);
                    sheet.render(hwnd);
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
