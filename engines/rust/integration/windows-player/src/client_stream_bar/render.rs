use std::slice;
#[cfg(target_os = "windows")]
use std::{ffi::c_void, ptr::null_mut};

#[cfg(target_os = "windows")]
use super::theme::PLAN_B_TEXT_PRIMARY;
use super::theme::{
    BUTTONS, HEIGHT, PLAN_B_ACCENT_GLACIER, PLAN_B_BAR_BG, PLAN_B_BAR_EDGE, PLAN_B_CARD_BG,
    PLAN_B_DANGER_BG, PLAN_B_DANGER_RIM, PLAN_B_DANGER_TEXT, PLAN_B_DRAWER_RADIUS_PX,
    PLAN_B_HAIRLINE, PLAN_B_ON_GLACIER, WIDTH,
};
#[cfg(target_os = "windows")]
use super::win32::*;

#[no_mangle]
pub extern "C" fn pl_client_stream_bar_width() -> i32 {
    WIDTH
}

#[no_mangle]
pub extern "C" fn pl_client_stream_bar_height() -> i32 {
    HEIGHT
}

#[no_mangle]
pub extern "C" fn pl_client_stream_bar_hit(window_width: i32, x: i32, y: i32) -> i32 {
    if window_width < WIDTH || !(5..HEIGHT - 5).contains(&y) {
        return 0;
    }
    let Some(x) = x.checked_sub((window_width - WIDTH) / 2) else {
        return 0;
    };
    BUTTONS
        .iter()
        .position(|&(left, right, _, _)| (left..right).contains(&x))
        .map_or(0, |index| index as i32 + 1)
}

#[cfg(target_os = "windows")]
unsafe fn label(dc: Handle, text: &str, left: i32, right: i32) {
    const DT_CENTER_VCENTER_SINGLELINE_NOPREFIX: u32 = 0x825;
    let mut rect = Rect {
        left,
        top: 0,
        right,
        bottom: HEIGHT,
    };
    let text: Vec<u16> = text.encode_utf16().collect();
    DrawTextW(
        dc,
        text.as_ptr(),
        text.len() as i32,
        &mut rect,
        DT_CENTER_VCENTER_SINGLELINE_NOPREFIX,
    );
}

#[cfg(not(target_os = "windows"))]
fn draw_software_label(
    surface: &mut [u32],
    text: &str,
    left: i32,
    right: i32,
    chinese_style: bool,
    text_color: u32,
) {
    // Render crisp 3x5 indicator blocks centered in [left, right) so
    // software surfaces on macOS match the Windows Plan B IDE Glass palette.
    let count = text.chars().count().min(12) as i32;
    if count == 0 {
        return;
    }
    let step = 5;
    let total_w = count * step - 2;
    let start_x = left + ((right - left - total_w) / 2).max(2);
    let start_y = (HEIGHT - 5) / 2;
    for (idx, ch) in text.chars().take(12).enumerate() {
        let gx = start_x + (idx as i32) * step;
        if gx + 3 > right {
            break;
        }
        let pattern: u16 = if chinese_style {
            // Distinct 3x5 pattern for localized labels.
            ((ch as u16) & 0x7fff) | 0b101_111_101_111_101
        } else {
            ((ch as u16) & 0x7fff) | 0b111_100_110_100_111
        };
        for row in 0..5 {
            for col in 0..3 {
                let bit = 1 << (row * 3 + col);
                if (pattern & bit) != 0 {
                    let px = gx + col;
                    let py = start_y + row;
                    if (0..WIDTH).contains(&px) && (0..HEIGHT).contains(&py) {
                        surface[(py * WIDTH + px) as usize] = text_color;
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
#[inline]
fn argb_to_gdi_colorref(argb: u32) -> u32 {
    let r = (argb >> 16) & 0xff;
    let g = (argb >> 8) & 0xff;
    let b = argb & 0xff;
    (b << 16) | (g << 8) | r
}

fn paint_plan_b_bar_chrome(surface: &mut [u32]) {
    surface.fill(PLAN_B_BAR_BG);
    // 1px Plan B Mist-Teal glass rim (`#24FFFFFF` pre-blended over `#16222B`)
    let w = WIDTH as usize;
    let h = HEIGHT as usize;
    for x in 0..w {
        surface[x] = PLAN_B_BAR_EDGE;
        surface[(h - 1) * w + x] = PLAN_B_BAR_EDGE;
    }
    for y in 0..h {
        surface[y * w] = PLAN_B_BAR_EDGE;
        surface[y * w + (w - 1)] = PLAN_B_BAR_EDGE;
    }
    for (index, &(left, right, _, _)) in BUTTONS.iter().enumerate() {
        let color = if index == 1 {
            PLAN_B_DANGER_BG
        } else {
            PLAN_B_ACCENT_GLACIER
        };
        let l = left as usize;
        let r = right as usize;
        for (row_offset, row) in surface
            .chunks_exact_mut(w)
            .skip(5)
            .take((HEIGHT - 10) as usize)
            .enumerate()
        {
            row[l..r].fill(color);
            if index == 1 && (row_offset == 0 || row_offset == (HEIGHT - 11) as usize) {
                row[l..r].fill(PLAN_B_DANGER_RIM);
            }
        }
        if index == 1 {
            for y in 5..(HEIGHT - 5) as usize {
                surface[y * w + l] = PLAN_B_DANGER_RIM;
                if r > l {
                    surface[y * w + (r - 1)] = PLAN_B_DANGER_RIM;
                }
            }
        }
    }
}

/// Paints a top-down ARGB8888 surface for the active stream renderer.
///
/// # Safety
/// The caller must provide a writable, aligned buffer of at least WIDTH * HEIGHT u32 pixels.
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_bar_draw(
    pixels: *mut u32,
    pixel_count: usize,
    chinese: bool,
) -> bool {
    let required = (WIDTH * HEIGHT) as usize;
    if pixels.is_null() || !pixels.is_aligned() || pixel_count < required {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return false;
        }
        let mut bitmap_pixels: *mut c_void = null_mut();
        let info = BitmapInfo {
            size: 40,
            width: WIDTH,
            height: -HEIGHT,
            planes: 1,
            bits_per_pixel: 32,
            compression: 0,
            image_size: 0,
            horizontal_resolution: 0,
            vertical_resolution: 0,
            colors_used: 0,
            important_colors: 0,
            first_color: 0,
        };
        let bitmap = CreateDIBSection(dc, &info, 0, &mut bitmap_pixels, null_mut(), 0);
        if bitmap.is_null() {
            DeleteDC(dc);
            return false;
        }
        let previous_bitmap = SelectObject(dc, bitmap);
        let previous_font = SelectObject(dc, GetStockObject(17)); // DEFAULT_GUI_FONT
        let bitmap_data = bitmap_pixels.cast::<u32>();
        {
            let surface = slice::from_raw_parts_mut(bitmap_data, required);
            paint_plan_b_bar_chrome(surface);
        }

        SetBkMode(dc, 1); // TRANSPARENT
        SetTextColor(dc, argb_to_gdi_colorref(PLAN_B_TEXT_PRIMARY));
        label(dc, "PiuLink", 0, BUTTONS[0].0);
        for (index, &(left, right, english, chinese_label)) in BUTTONS.iter().enumerate() {
            let fg = if index == 1 {
                PLAN_B_DANGER_TEXT
            } else {
                PLAN_B_ON_GLACIER
            };
            SetTextColor(dc, argb_to_gdi_colorref(fg));
            label(
                dc,
                if chinese { chinese_label } else { english },
                left,
                right,
            );
        }
        GdiFlush();

        let output = slice::from_raw_parts_mut(pixels, required);
        let rendered = slice::from_raw_parts(bitmap_data, required);
        for (pixel, &painted) in output.iter_mut().zip(rendered) {
            *pixel = painted | 0xff000000;
        }
        SelectObject(dc, previous_font);
        SelectObject(dc, previous_bitmap);
        DeleteObject(bitmap);
        DeleteDC(dc);
        true
    }
    #[cfg(not(target_os = "windows"))]
    {
        let surface = slice::from_raw_parts_mut(pixels, required);
        paint_plan_b_bar_chrome(surface);
        draw_software_label(surface, "PiuLink", 0, BUTTONS[0].0, false, PLAN_B_TEXT_PRIMARY);
        for (index, &(left, right, english, chinese_label)) in BUTTONS.iter().enumerate() {
            let fg = if index == 1 {
                PLAN_B_DANGER_TEXT
            } else {
                PLAN_B_ON_GLACIER
            };
            draw_software_label(
                surface,
                if chinese { chinese_label } else { english },
                left,
                right,
                chinese,
                fg,
            );
        }
        true
    }
}

/// Paints a Plan B L2 left-side Mist-Teal IDE glass floating drawer panel (`22px` corner radius,
/// `1px` `#24FFFFFF` rim, `#8EC5D0` Glacier header accent bar, compact 4-action quick strip
/// (`键盘 / 切屏 / HUD / 触控板`), 4-tab Bento strip (`屏幕 / 输入 / 连接 / 会话`), grouped
/// `#1C2A33` Bento card with hairline dividers, and rose-coral `#F87171` exit pill) into a
/// caller-provided ARGB8888 pixel buffer.
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_drawer_draw(
    pixels: *mut u32,
    width: i32,
    height: i32,
) -> bool {
    if pixels.is_null() || !pixels.is_aligned() || width <= 0 || height <= 0 {
        return false;
    }
    let Some(total) = (width as usize).checked_mul(height as usize) else {
        return false;
    };
    let surface = slice::from_raw_parts_mut(pixels, total);
    let r = PLAN_B_DRAWER_RADIUS_PX.min(width / 2).min(height / 2);
    let r_sq = (r * r) as i64;
    let inner_r_sq = (r - 1).max(0) as i64 * (r - 1).max(0) as i64;
    let w = width as usize;

    // Layout bands inside the Mist-Teal drawer:
    // - Header: y = 0..54 (Glacier bar + hairline at y=54)
    // - Quick 4-action strip: y = 64..116 (4 equal Mist-Teal `#1C2A33` tiles)
    // - 4-tab Bento strip: y = 126..158 (4 equal tabs, tab 0 active Glacier `#8EC5D0`)
    // - Bento content card: y = 168..(height - 64) (`#1C2A33` card with hairline)
    // - Footer exit pill: y = (height - 52)..(height - 16) (rose-coral `#392E36` + `#5A3A41` rim)
    let pad = 16;
    let inner_w = (width - pad * 2).max(1);
    let quick_gap = 8;
    let quick_tile_w = ((inner_w - quick_gap * 3) / 4).max(1);
    let tab_gap = 6;
    let tab_w = ((inner_w - tab_gap * 3) / 4).max(1);
    let footer_top = (height - 52).max(176);
    let footer_bottom = (height - 16).max(footer_top + 1);
    let card_top = 168;
    let card_bottom = (footer_top - 12).max(card_top);

    for y in 0..height {
        for x in 0..width {
            let dx = if x < r {
                r - 1 - x
            } else if x >= width - r {
                x - (width - r)
            } else {
                0
            };
            let dy = if y < r {
                r - 1 - y
            } else if y >= height - r {
                y - (height - r)
            } else {
                0
            };
            let dist_sq = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
            let idx = (y as usize) * w + (x as usize);
            if dist_sq > r_sq {
                surface[idx] = 0x00000000;
            } else if y == 0 || y == height - 1 || x == 0 || x == width - 1 || dist_sq >= inner_r_sq
            {
                surface[idx] = PLAN_B_BAR_EDGE;
            } else if y == 54 {
                surface[idx] = PLAN_B_HAIRLINE;
            } else if (16..20).contains(&y) && (20..88).contains(&x) {
                surface[idx] = PLAN_B_ACCENT_GLACIER;
            } else if (64..116).contains(&y) && (pad..width - pad).contains(&x) {
                let rel_x = x - pad;
                let stride = quick_tile_w + quick_gap;
                let col = rel_x / stride;
                let in_tile = col < 4 && (rel_x % stride) < quick_tile_w;
                if in_tile {
                    let tx = rel_x % stride;
                    let on_border = y == 64 || y == 115 || tx == 0 || tx == quick_tile_w - 1;
                    surface[idx] = if on_border {
                        PLAN_B_BAR_EDGE
                    } else {
                        PLAN_B_CARD_BG
                    };
                } else {
                    surface[idx] = PLAN_B_BAR_BG;
                }
            } else if (126..158).contains(&y) && (pad..width - pad).contains(&x) {
                let rel_x = x - pad;
                let stride = tab_w + tab_gap;
                let col = rel_x / stride;
                let in_tab = col < 4 && (rel_x % stride) < tab_w;
                if in_tab {
                    let tx = rel_x % stride;
                    let on_border = y == 126 || y == 157 || tx == 0 || tx == tab_w - 1;
                    surface[idx] = if col == 0 {
                        PLAN_B_ACCENT_GLACIER
                    } else if on_border {
                        PLAN_B_HAIRLINE
                    } else {
                        PLAN_B_CARD_BG
                    };
                } else {
                    surface[idx] = PLAN_B_BAR_BG;
                }
            } else if height >= 240
                && (card_top..card_bottom).contains(&y)
                && (pad..width - pad).contains(&x)
            {
                let on_border =
                    y == card_top || y == card_bottom - 1 || x == pad || x == width - pad - 1;
                let mid_hairline = card_bottom - card_top >= 48 && y == (card_top + card_bottom) / 2;
                surface[idx] = if on_border {
                    PLAN_B_BAR_EDGE
                } else if mid_hairline {
                    PLAN_B_HAIRLINE
                } else {
                    PLAN_B_CARD_BG
                };
            } else if height >= 240
                && (footer_top..footer_bottom).contains(&y)
                && (pad..width - pad).contains(&x)
            {
                let on_border =
                    y == footer_top || y == footer_bottom - 1 || x == pad || x == width - pad - 1;
                surface[idx] = if on_border {
                    PLAN_B_DANGER_RIM
                } else {
                    PLAN_B_DANGER_BG
                };
            } else {
                surface[idx] = PLAN_B_BAR_BG;
            }
        }
    }
    true
}
