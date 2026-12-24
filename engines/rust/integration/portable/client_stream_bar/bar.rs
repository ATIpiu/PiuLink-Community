#[cfg(target_os = "windows")]
use super::win32::*;
use super::{BUTTONS, HEIGHT, WIDTH};
#[cfg(target_os = "windows")]
use std::ffi::c_void;
#[cfg(target_os = "windows")]
use std::ptr::null_mut;
use std::slice;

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
fn draw_software_label(surface: &mut [u32], text: &str, left: i32, right: i32, chinese_style: bool) {
    // Render crisp 3x5 indicator blocks centered in [left, right) using 0xfff3fbf8 so
    // software surfaces on macOS match the Windows palette and distinguish locales.
    const TEXT_COLOR: u32 = 0xfff3fbf8;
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
                        surface[(py * WIDTH + px) as usize] = TEXT_COLOR;
                    }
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
    let Some(required) = WIDTH.checked_mul(HEIGHT).and_then(|v| usize::try_from(v).ok()) else {
        return false;
    };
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
            surface.fill(0xff141d1c);
            for (index, &(left, right, _, _)) in BUTTONS.iter().enumerate() {
                let color = if index == 1 { 0xff623635 } else { 0xff2a453f };
                for row in surface
                    .chunks_exact_mut(WIDTH as usize)
                    .skip(5)
                    .take((HEIGHT - 10) as usize)
                {
                    row[left as usize..right as usize].fill(color);
                }
            }
        }

        SetBkMode(dc, 1); // TRANSPARENT
        SetTextColor(dc, 0x00f8fbf3); // GDI COLORREF stores RGB in low-to-high byte order.
        label(dc, "PiuLink", 0, BUTTONS[0].0);
        for &(left, right, english, chinese_label) in &BUTTONS {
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
        surface.fill(0xff141d1c);
        for (index, &(left, right, _, _)) in BUTTONS.iter().enumerate() {
            let color = if index == 1 { 0xff623635 } else { 0xff2a453f };
            for row in surface
                .chunks_exact_mut(WIDTH as usize)
                .skip(5)
                .take((HEIGHT - 10) as usize)
            {
                row[left as usize..right as usize].fill(color);
            }
        }
        draw_software_label(surface, "PiuLink", 0, BUTTONS[0].0, false);
        for &(left, right, english, chinese_label) in &BUTTONS {
            draw_software_label(
                surface,
                if chinese { chinese_label } else { english },
                left,
                right,
                chinese,
            );
        }
        true
    }
}
