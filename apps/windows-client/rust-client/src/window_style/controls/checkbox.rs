use super::{
    control_font, ctrl_prop_name, install_wnd_hook, query_parent_surface, silent_call_orig,
    start_leave_tracking, uninstall_wnd_hook, window_text, WndHook, ANIM_TIMER_ID, WM_MOUSELEAVE,
};
use crate::{
    settings::Appearance,
    window_style::{
        aa_line, animations_enabled, brighten, dot_f32, lerp_color, paint_buffered, rgb, rounded,
        stroke, Color, Colors, FrameClock, Spring, WHITE,
    },
};
use std::{cell::RefCell, ptr::null};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    UI::{
        Controls::{BST_CHECKED, BST_UNCHECKED},
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetCapture, GetFocus, IsWindowEnabled, ReleaseCapture, SetCapture, SetFocus, VK_SPACE,
        },
        WindowsAndMessaging::*,
    },
};

// ============================================================================
// 4. Control-Center Illuminated Bento Tile (BS_AUTOCHECKBOX Subclass)
// ============================================================================

struct SwitchAnim {
    thumb: Spring,
    hover: Spring,
    press: Spring,
    bounce: Spring,
    tracking: bool,
    clock: FrameClock,
}

pub unsafe fn subclass_checkbox(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let checked = SendMessageW(hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
    let initial = if checked { 1.0 } else { 0.0 };
    let _ = install_wnd_hook(
        hwnd,
        Some(checkbox_proc),
        RefCell::new(SwitchAnim {
            thumb: Spring::new(initial),
            hover: Spring::new(0.0),
            press: Spring::new(0.0),
            bounce: Spring::new(1.0),
            tracking: false,
            clock: FrameClock::new(),
        }),
    );
}

fn tile_subtitle(label: &str, active: bool) -> &'static str {
    match label {
        "HDR" => {
            if active {
                "已开启 · 高动态原彩"
            } else {
                "10-bit 高动态范围"
            }
        }
        "垂直同步" => {
            if active {
                "已开启 · 防撕裂同步"
            } else {
                "消除高速画面撕裂"
            }
        }
        "隐私屏" => {
            if active {
                "已开启 · 远端黑屏保护"
            } else {
                "遮蔽被控端物理屏幕"
            }
        }
        "主机播放声音" => {
            if active {
                "已开启 · 双端同时发声"
            } else {
                "仅在控制端播放声音"
            }
        }
        "桌面鼠标" => {
            if active {
                "已开启 · 原生光标加速"
            } else {
                "游戏相对鼠标模式"
            }
        }
        "文本剪贴板" => {
            if active {
                "已开启 · 双向复制粘贴"
            } else {
                "点击开启剪贴板同步"
            }
        }
        _ => {
            if active {
                "已开启"
            } else {
                "点击开启"
            }
        }
    }
}

unsafe fn draw_bento_glyph(dc: HDC, box_rect: RECT, dpi: i32, label: &str, glyph_col: Color) {
    let cx = (box_rect.left + box_rect.right) as f32 * 0.5;
    let cy = (box_rect.top + box_rect.bottom) as f32 * 0.5;
    let s = dpi as f32 / 96.0;
    let th = (1.6 * s).max(1.2);

    if label.contains("HDR") || label.contains("4:4:4") || label.contains("画质") {
        // Sunburst / HDR sparkle glyph
        dot_f32(dc, cx, cy, 3.0 * s, 3.0 * s, glyph_col);
        for &(dx, dy) in &[
            (0.0f32, -6.2f32),
            (0.0, 6.2),
            (-6.2, 0.0),
            (6.2, 0.0),
            (-4.4, -4.4),
            (4.4, 4.4),
            (-4.4, 4.4),
            (4.4, -4.4),
        ] {
            aa_line(
                dc,
                (cx + dx * 0.68 * s, cy + dy * 0.68 * s),
                (cx + dx * s, cy + dy * s),
                th,
                glyph_col,
            );
        }
    } else if label.contains("同步") || label.contains("帧率") {
        // Dual sync wave / arrows
        aa_line(dc, (cx - 5.5 * s, cy - 2.2 * s), (cx + 4.5 * s, cy - 2.2 * s), th, glyph_col);
        aa_line(dc, (cx + 2.0 * s, cy - 4.6 * s), (cx + 5.0 * s, cy - 2.2 * s), th, glyph_col);
        aa_line(dc, (cx + 5.5 * s, cy + 2.2 * s), (cx - 4.5 * s, cy + 2.2 * s), th, glyph_col);
        aa_line(dc, (cx - 2.0 * s, cy + 4.6 * s), (cx - 5.0 * s, cy + 2.2 * s), th, glyph_col);
    } else if label.contains("隐私") {
        // Shield / eye-guard outline
        aa_line(dc, (cx, cy - 6.0 * s), (cx + 5.2 * s, cy - 3.5 * s), th, glyph_col);
        aa_line(dc, (cx, cy - 6.0 * s), (cx - 5.2 * s, cy - 3.5 * s), th, glyph_col);
        aa_line(dc, (cx - 5.2 * s, cy - 3.5 * s), (cx - 4.2 * s, cy + 2.0 * s), th, glyph_col);
        aa_line(dc, (cx + 5.2 * s, cy - 3.5 * s), (cx + 4.2 * s, cy + 2.0 * s), th, glyph_col);
        aa_line(dc, (cx - 4.2 * s, cy + 2.0 * s), (cx, cy + 6.2 * s), th, glyph_col);
        aa_line(dc, (cx + 4.2 * s, cy + 2.0 * s), (cx, cy + 6.2 * s), th, glyph_col);
    } else if label.contains("声") || label.contains("静音") || label.contains("麦克风") {
        // Speaker + soundwaves
        aa_line(dc, (cx - 5.5 * s, cy - 2.2 * s), (cx - 5.5 * s, cy + 2.2 * s), th * 1.3, glyph_col);
        aa_line(dc, (cx - 5.5 * s, cy - 2.0 * s), (cx - 1.2 * s, cy - 5.0 * s), th, glyph_col);
        aa_line(dc, (cx - 5.5 * s, cy + 2.0 * s), (cx - 1.2 * s, cy + 5.0 * s), th, glyph_col);
        aa_line(dc, (cx - 1.2 * s, cy - 5.0 * s), (cx - 1.2 * s, cy + 5.0 * s), th, glyph_col);
        aa_line(dc, (cx + 2.2 * s, cy - 2.6 * s), (cx + 3.6 * s, cy), th, glyph_col);
        aa_line(dc, (cx + 3.6 * s, cy), (cx + 2.2 * s, cy + 2.6 * s), th, glyph_col);
        aa_line(dc, (cx + 4.6 * s, cy - 4.5 * s), (cx + 6.2 * s, cy), th, glyph_col);
        aa_line(dc, (cx + 6.2 * s, cy), (cx + 4.6 * s, cy + 4.5 * s), th, glyph_col);
    } else if label.contains("鼠标") {
        // Crisp pointer arrow
        aa_line(dc, (cx - 3.5 * s, cy - 5.8 * s), (cx - 3.5 * s, cy + 4.6 * s), th, glyph_col);
        aa_line(dc, (cx - 3.5 * s, cy - 5.8 * s), (cx + 4.2 * s, cy + 1.4 * s), th, glyph_col);
        aa_line(dc, (cx - 3.5 * s, cy + 4.6 * s), (cx - 0.3 * s, cy + 2.0 * s), th, glyph_col);
        aa_line(dc, (cx - 0.3 * s, cy + 2.0 * s), (cx + 2.2 * s, cy + 6.0 * s), th, glyph_col);
    } else if label.contains("剪贴板") {
        // Clipboard frame + top clip
        let r = RECT {
            left: (cx - 4.8 * s).round() as i32,
            top: (cy - 5.0 * s).round() as i32,
            right: (cx + 4.8 * s).round() as i32,
            bottom: (cy + 6.0 * s).round() as i32,
        };
        rounded(dc, r, (3.0 * s) as i32, rgb(0, 0, 0), Some(glyph_col));
        // Overdraw interior with parent squircle color is tricky, so draw 4 clean SDF edges + clip bar:
        aa_line(dc, (cx - 2.4 * s, cy - 5.8 * s), (cx + 2.4 * s, cy - 5.8 * s), th * 1.3, glyph_col);
        aa_line(dc, (cx - 2.4 * s, cy - 0.5 * s), (cx + 2.4 * s, cy - 0.5 * s), th, glyph_col);
        aa_line(dc, (cx - 2.4 * s, cy + 2.5 * s), (cx + 1.6 * s, cy + 2.5 * s), th, glyph_col);
    } else if label.contains("手柄") || label.contains("A/B") {
        // D-pad cross + face dot
        aa_line(dc, (cx - 5.2 * s, cy), (cx - 0.8 * s, cy), th * 1.2, glyph_col);
        aa_line(dc, (cx - 3.0 * s, cy - 2.2 * s), (cx - 3.0 * s, cy + 2.2 * s), th * 1.2, glyph_col);
        dot_f32(dc, cx + 3.4 * s, cy - 1.6 * s, 1.4 * s, 1.4 * s, glyph_col);
        dot_f32(dc, cx + 1.6 * s, cy + 1.6 * s, 1.4 * s, 1.4 * s, glyph_col);
    } else {
        // Clean check / status glyph
        aa_line(dc, (cx - 4.2 * s, cy + 0.3 * s), (cx - 1.0 * s, cy + 3.5 * s), th * 1.2, glyph_col);
        aa_line(dc, (cx - 1.0 * s, cy + 3.5 * s), (cx + 4.6 * s, cy - 3.2 * s), th * 1.2, glyph_col);
    }
}

unsafe fn paint_switch_dc(hwnd: HWND, dc: HDC, anim: &SwitchAnim) {
    let mut rect = RECT::default();
    GetClientRect(hwnd, &mut rect);
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return;
    }
    let dark = Appearance::load().dark();
    let colors = Colors::load(dark);
    let dpi = GetDpiForWindow(hwnd).max(96) as i32;
    let px = |v: i32| v * dpi / 96;
    SetTextColor(dc, colors.ink);
    SetBkColor(dc, colors.card);
    let (brush, bg_col) = query_parent_surface(hwnd, dc, WM_CTLCOLORBTN, colors.card);
    if !brush.is_null() {
        FillRect(dc, &rect, brush);
    } else {
        let b = CreateSolidBrush(bg_col);
        FillRect(dc, &rect, b);
        DeleteObject(b);
    }

    let enabled = IsWindowEnabled(hwnd) != 0;
    let t = anim.thumb.pos.clamp(0.0, 1.0);
    let hov = anim.hover.pos.clamp(0.0, 1.0);
    let prs = anim.press.pos.clamp(0.0, 1.0);
    let scale = (anim.bounce.pos * (1.0 - 0.03 * prs)).clamp(0.94, 1.04);

    let dx = ((w as f32 * (1.0 - scale)) * 0.5).round() as i32;
    let dy = ((h as f32 * (1.0 - scale)) * 0.5).round() as i32;
    let tile = RECT {
        left: rect.left + dx,
        top: rect.top + dy,
        right: rect.right - dx,
        bottom: rect.bottom - dy,
    };
    let tile_h = (tile.bottom - tile.top).max(2);

    // Control-Center Interactive Bento Tile surface
    let off_tile = if colors.high_contrast {
        colors.canvas
    } else if colors.dark {
        rgb(24, 25, 29) // #18191D deep architectural graphite
    } else {
        rgb(245, 246, 249)
    };
    let on_tile = if colors.high_contrast {
        colors.selected
    } else if colors.dark {
        rgb(38, 41, 49) // #262931 elevated brushed titanium (no swamp green!)
    } else {
        rgb(255, 255, 255)
    };
    let mut tile_fill = lerp_color(off_tile, on_tile, t);
    if enabled && hov > 0.01 {
        tile_fill = brighten(tile_fill, (7.0 * hov) as i32);
    }
    if !enabled {
        tile_fill = lerp_color(tile_fill, bg_col, 0.45);
    }

    let off_rim = if colors.dark && !colors.high_contrast {
        rgb(40, 42, 49) // #282A31 subtle hairline
    } else {
        colors.border
    };
    let on_rim = if colors.dark && !colors.high_contrast {
        rgb(76, 81, 95) // #4C515F luminous titanium rim
    } else {
        rgb(180, 186, 198)
    };
    let rim = if GetFocus() == hwnd {
        colors.accent
    } else {
        lerp_color(off_rim, on_rim, t)
    };
    let corner_r = px(14).min(tile_h / 2).max(6);
    rounded(dc, tile, corner_r, tile_fill, Some(rim));
    if colors.dark && !colors.high_contrast && t > 0.05 {
        let spec = lerp_color(rim, rgb(118, 124, 142), t * 0.65);
        let inset = corner_r.max(px(10));
        stroke(
            dc,
            (tile.left + inset, tile.top),
            (tile.right - inset, tile.top),
            1,
            spec,
        );
    }

    // Left rounded icon squircle (Alabaster Pearl when active, Titanium well when inactive)
    let text = window_text(hwnd);
    let sq_size = (tile_h - px(14)).clamp(px(20), px(32));
    let sq_left = tile.left + px(11);
    let sq_top = tile.top + (tile_h - sq_size) / 2;
    let sq_rect = RECT {
        left: sq_left,
        top: sq_top,
        right: sq_left + sq_size,
        bottom: sq_top + sq_size,
    };
    let off_sq = if colors.dark {
        rgb(38, 40, 47)
    } else {
        rgb(232, 235, 241)
    };
    let on_sq = if colors.dark {
        rgb(244, 245, 248) // #F4F5F8 Alabaster Pearl badge
    } else {
        rgb(24, 25, 28)
    };
    let sq_fill = lerp_color(off_sq, on_sq, t);
    let glyph_off = if colors.dark {
        rgb(174, 178, 189)
    } else {
        colors.ink
    };
    let glyph_on = if colors.dark {
        rgb(18, 19, 22)
    } else {
        WHITE
    };
    let glyph_col = lerp_color(glyph_off, glyph_on, t);
    rounded(dc, sq_rect, px(9).max(5), sq_fill, None);
    if !text.contains("剪贴板") {
        draw_bento_glyph(dc, sq_rect, dpi, &text, glyph_col);
    } else {
        // Crisp clipboard card glyph without black interior
        let s = dpi as f32 / 96.0;
        let cx = (sq_rect.left + sq_rect.right) as f32 * 0.5;
        let cy = (sq_rect.top + sq_rect.bottom) as f32 * 0.5;
        let board = RECT {
            left: (cx - 4.8 * s).round() as i32,
            top: (cy - 4.8 * s).round() as i32,
            right: (cx + 4.8 * s).round() as i32,
            bottom: (cy + 5.8 * s).round() as i32,
        };
        rounded(dc, board, (2.5 * s) as i32, sq_fill, Some(glyph_col));
        let th = (1.5 * s).max(1.1);
        aa_line(dc, (cx - 2.4 * s, cy - 5.4 * s), (cx + 2.4 * s, cy - 5.4 * s), th * 1.4, glyph_col);
        aa_line(dc, (cx - 2.2 * s, cy - 0.4 * s), (cx + 2.2 * s, cy - 0.4 * s), th, glyph_col);
        aa_line(dc, (cx - 2.2 * s, cy + 2.4 * s), (cx + 1.5 * s, cy + 2.4 * s), th, glyph_col);
    }

    // Right mini iOS sliding capsule switch (120Hz spring animated!)
    let sw_w = px(28).max(18);
    let sw_h = px(16).max(10);
    let sw_right = tile.right - px(12);
    let sw_left = sw_right - sw_w;
    let sw_top = (tile.top + tile.bottom - sw_h) / 2;
    let sw_rect = RECT {
        left: sw_left,
        top: sw_top,
        right: sw_right,
        bottom: sw_top + sw_h,
    };
    let track_off = if colors.dark {
        rgb(40, 42, 49)
    } else {
        rgb(214, 218, 226)
    };
    let track_on = if colors.dark {
        rgb(242, 243, 247)
    } else {
        rgb(24, 25, 28)
    };
    rounded(dc, sw_rect, sw_h, lerp_color(track_off, track_on, t), None);
    let pad = px(2).max(1);
    let knob_d = (sw_h - pad * 2).max(4);
    let travel = (sw_w - pad * 2 - knob_d).max(0) as f32;
    let knob_x = sw_left + pad + (travel * t).round() as i32;
    let knob_rect = RECT {
        left: knob_x,
        top: sw_top + pad,
        right: knob_x + knob_d,
        bottom: sw_top + pad + knob_d,
    };
    let knob_col = lerp_color(
        if colors.dark { rgb(148, 152, 164) } else { WHITE },
        if colors.dark { rgb(18, 19, 22) } else { WHITE },
        t,
    );
    rounded(dc, knob_rect, knob_d, knob_col, None);

    // Title & optional 2-line subtitle on tall Bento tiles
    let text_left = sq_rect.right + px(10);
    let text_right = sw_left - px(8);
    if !text.is_empty() && text_right > text_left + px(12) {
        let active = t >= 0.5;
        let title_col = if !enabled {
            colors.muted
        } else if colors.dark {
            lerp_color(rgb(226, 227, 232), WHITE, t)
        } else {
            colors.ink
        };
        let old_mode = SetBkMode(dc, TRANSPARENT as i32);
        let old_font = SelectObject(dc, control_font(hwnd));
        let old_col = SetTextColor(dc, title_col);
        let wide_text: Vec<u16> = text.encode_utf16().chain([0]).collect();

        if tile_h >= px(46) {
            let mut top_rect = RECT {
                left: text_left,
                top: tile.top + px(7),
                right: text_right,
                bottom: tile.top + tile_h / 2 + px(2),
            };
            DrawTextW(
                dc,
                wide_text.as_ptr(),
                -1,
                &mut top_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            let sub_face = crate::window::wide("Microsoft YaHei UI");
            let sub_font = CreateFontW(
                -(11 * dpi / 96).max(9),
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as u32,
                OUT_DEFAULT_PRECIS as u32,
                CLIP_DEFAULT_PRECIS as u32,
                CLEARTYPE_QUALITY as u32,
                DEFAULT_PITCH as u32,
                sub_face.as_ptr(),
            );
            let active_sub = if colors.dark {
                rgb(202, 206, 218)
            } else {
                rgb(72, 76, 86)
            };
            let sub_col = lerp_color(colors.muted, active_sub, t);
            SetTextColor(dc, if enabled { sub_col } else { colors.muted });
            if !sub_font.is_null() {
                SelectObject(dc, sub_font);
            }
            let sub_text: Vec<u16> = tile_subtitle(&text, active)
                .encode_utf16()
                .chain([0])
                .collect();
            let mut sub_rect = RECT {
                left: text_left,
                top: tile.top + tile_h / 2 - px(1),
                right: text_right,
                bottom: tile.bottom - px(6),
            };
            DrawTextW(
                dc,
                sub_text.as_ptr(),
                -1,
                &mut sub_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(dc, old_font);
            if !sub_font.is_null() {
                DeleteObject(sub_font);
            }
        } else {
            let mut mid_rect = RECT {
                left: text_left,
                top: tile.top,
                right: text_right,
                bottom: tile.bottom,
            };
            DrawTextW(
                dc,
                wide_text.as_ptr(),
                -1,
                &mut mid_rect,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
            SelectObject(dc, old_font);
        }
        SetTextColor(dc, old_col);
        SetBkMode(dc, old_mode);
    }
}

unsafe fn toggle_checkbox(hwnd: HWND, cell: *const RefCell<SwitchAnim>) {
    if IsWindowEnabled(hwnd) == 0 {
        return;
    }
    if let Ok(mut anim) = (*cell).try_borrow_mut() {
        anim.bounce.pos = 0.96;
        anim.bounce.vel = 1.9;
        anim.bounce.set_target(1.0);
    }
    let current = SendMessageW(hwnd, BM_GETCHECK, 0, 0) == BST_CHECKED as isize;
    let next = if current {
        BST_UNCHECKED as usize
    } else {
        BST_CHECKED as usize
    };
    SendMessageW(hwnd, BM_SETCHECK, next, 0);
    let parent = GetParent(hwnd);
    if !parent.is_null() {
        let id = GetDlgCtrlID(hwnd) as u16 as usize;
        SendMessageW(
            parent,
            WM_COMMAND,
            id | ((BN_CLICKED as usize) << 16),
            hwnd as LPARAM,
        );
    }
}

unsafe extern "system" fn checkbox_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let hook = GetPropW(hwnd, ctrl_prop_name().as_ptr()) as *const WndHook<RefCell<SwitchAnim>>;
    if hook.is_null() {
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let orig = (*hook).orig;
    let cell = &(*hook).data as *const RefCell<SwitchAnim>;
    match message {
        WM_ERASEBKGND => return 1,
        WM_SETTEXT | WM_ENABLE | WM_SETFONT => {
            return silent_call_orig(orig, hwnd, message, wparam, lparam);
        }
        BM_SETCHECK => {
            let res = silent_call_orig(orig, hwnd, message, wparam, lparam);
            let target = if wparam == BST_CHECKED as usize {
                1.0
            } else {
                0.0
            };
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                anim.thumb.set_target(target);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.thumb.snap(target);
                    anim.bounce.snap(1.0);
                }
            }
            InvalidateRect(hwnd, null(), 0);
            return res;
        }
        WM_MOUSEMOVE => {
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                start_leave_tracking(hwnd, &mut anim.tracking);
                if (anim.hover.target - 1.0).abs() > 0.01 {
                    anim.hover.set_target(1.0);
                    if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                        anim.clock.reset();
                        SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                    } else {
                        anim.hover.snap(1.0);
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                anim.tracking = false;
                anim.hover.set_target(0.0);
                anim.press.set_target(0.0);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.hover.snap(0.0);
                    anim.press.snap(0.0);
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            return 0;
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            if IsWindowEnabled(hwnd) != 0 {
                SetFocus(hwnd);
                SetCapture(hwnd);
                if let Ok(mut anim) = (*cell).try_borrow_mut() {
                    anim.press.set_target(1.0);
                    if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                        anim.clock.reset();
                        SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                    } else {
                        anim.press.snap(1.0);
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let had_capture = GetCapture() == hwnd;
            if had_capture {
                ReleaseCapture();
            }
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                anim.press.set_target(0.0);
                if IsWindowVisible(hwnd) != 0 && animations_enabled() {
                    anim.clock.reset();
                    SetTimer(hwnd, ANIM_TIMER_ID, 8, None);
                } else {
                    anim.press.snap(0.0);
                }
            }
            if had_capture && IsWindowEnabled(hwnd) != 0 {
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let pt = POINT {
                    x: (lparam as i16) as i32,
                    y: ((lparam >> 16) as i16) as i32,
                };
                if pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom {
                    toggle_checkbox(hwnd, cell);
                }
            }
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_CAPTURECHANGED => {
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                anim.press.set_target(0.0);
            }
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_KEYDOWN if wparam == VK_SPACE as usize => {
            toggle_checkbox(hwnd, cell);
            return 0;
        }
        WM_KEYUP if wparam == VK_SPACE as usize => return 0,
        WM_SETFOCUS | WM_KILLFOCUS => {
            let res = silent_call_orig(orig, hwnd, message, wparam, lparam);
            InvalidateRect(hwnd, null(), 0);
            return res;
        }
        WM_TIMER if wparam == ANIM_TIMER_ID => {
            let mut keep = false;
            if let Ok(mut anim) = (*cell).try_borrow_mut() {
                let dt = anim.clock.dt();
                let t_mov = anim.thumb.step(dt, 420.0, 26.0);
                let h_mov = anim.hover.step(dt, 420.0, 28.0);
                let p_mov = anim.press.step(dt, 520.0, 32.0);
                let b_mov = anim.bounce.step(dt, 480.0, 19.0);
                keep = t_mov || h_mov || p_mov || b_mov;
            }
            if !keep {
                KillTimer(hwnd, ANIM_TIMER_ID);
            }
            InvalidateRect(hwnd, null(), 0);
            return 0;
        }
        WM_PRINTCLIENT => {
            if let Ok(anim) = (*cell).try_borrow() {
                paint_switch_dc(hwnd, wparam as HDC, &anim);
            }
            return 0;
        }
        WM_PAINT => {
            paint_buffered(hwnd, |dc, _| {
                if let Ok(anim) = (*cell).try_borrow() {
                    paint_switch_dc(hwnd, dc, &anim);
                }
            });
            return 0;
        }
        WM_NCDESTROY => {
            KillTimer(hwnd, ANIM_TIMER_ID);
            let _ = uninstall_wnd_hook::<RefCell<SwitchAnim>>(hwnd);
            return CallWindowProcW(orig, hwnd, message, wparam, lparam);
        }
        _ => {}
    }
    CallWindowProcW(orig, hwnd, message, wparam, lparam)
}
