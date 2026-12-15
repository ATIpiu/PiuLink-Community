use super::super::{blend_over, channels, premul_bgra, sdf_rounded_box, Color, WHITE};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT, SIZE},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA},
};

// ============================================================================
// Layered Premultiplied ARGB Helpers (`UpdateLayeredWindow`)
// ============================================================================

pub(super) unsafe fn present_layered_argb(
    hwnd: HWND,
    screen_x: i32,
    screen_y: i32,
    w: i32,
    h: i32,
    pixels: &[u32],
) {
    if w <= 0 || h <= 0 || pixels.len() < (w * h) as usize {
        return;
    }
    let screen_dc = GetDC(null_mut());
    if screen_dc.is_null() {
        return;
    }
    let mem_dc = CreateCompatibleDC(screen_dc);
    if !mem_dc.is_null() {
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
        if !dib.is_null() && !bits.is_null() {
            let old = SelectObject(mem_dc, dib);
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u32>(), (w * h) as usize);
            let dst_pt = POINT {
                x: screen_x,
                y: screen_y,
            };
            let size = SIZE { cx: w, cy: h };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                screen_dc,
                &dst_pt,
                &size,
                mem_dc,
                &src_pt,
                0,
                &blend,
                ULW_ALPHA,
            );
            SelectObject(mem_dc, old);
            DeleteObject(dib);
        }
        DeleteDC(mem_dc);
    }
    ReleaseDC(null_mut(), screen_dc);
}

pub(super) fn draw_layered_box(
    buf: &mut [u32],
    buf_w: i32,
    buf_h: i32,
    rect: (f32, f32, f32, f32),
    radius: f32,
    fill: Color,
    outline: Option<Color>,
    opacity: f32,
    shadow_px: f32,
) {
    let (rx, ry, rw, rh) = rect;
    if rw <= 1.0 || rh <= 1.0 || opacity <= 0.001 {
        return;
    }
    let half_w = rw * 0.5;
    let half_h = rh * 0.5;
    let r = radius.min(half_w).min(half_h).max(0.0);
    let (fr, fg, fb) = {
        let (r8, g8, b8) = channels(fill);
        (r8 as f32, g8 as f32, b8 as f32)
    };
    let border_rgb = outline.map(|bc| {
        let (br, bg, bb) = channels(bc);
        (br as f32, bg as f32, bb as f32)
    });
    let dark_sheen = outline.is_some() && (fr * 0.299 + fg * 0.587 + fb * 0.114) < 95.0;

    let min_x = ((rx - shadow_px - 2.0).floor() as i32).max(0);
    let max_x = ((rx + rw + shadow_px + 2.0).ceil() as i32).min(buf_w);
    let min_y = ((ry - shadow_px - 2.0).floor() as i32).max(0);
    let max_y = ((ry + rh + shadow_px + 6.0).ceil() as i32).min(buf_h);

    for py in min_y..max_y {
        let row = (py * buf_w) as usize;
        let local_y = py as f32 + 0.5 - ry;
        for px in min_x..max_x {
            let local_x = px as f32 + 0.5 - rx;
            if shadow_px > 0.5 {
                let d_sh = sdf_rounded_box(local_x, local_y - shadow_px * 0.22, half_w, half_h, r);
                if d_sh > -1.0 && d_sh < shadow_px {
                    let t = (1.0 - (d_sh.max(0.0) / shadow_px)).clamp(0.0, 1.0);
                    let sh_a = t * t * t * 0.42 * opacity;
                    if sh_a > 0.002 {
                        let sh_px = premul_bgra(0.0, 0.0, 0.0, sh_a);
                        buf[row + px as usize] = blend_over(buf[row + px as usize], sh_px);
                    }
                }
            }
            let d = sdf_rounded_box(local_x, local_y, half_w, half_h, r);
            let outer_a = ((0.5 - d).clamp(0.0, 1.0)) * opacity;
            if outer_a <= 0.002 {
                continue;
            }
            let sheen = if dark_sheen && (local_y - 1.5).abs() < 0.8 {
                12.0
            } else {
                0.0
            };
            let (cr, cg, cb) = (fr + sheen, fg + sheen, fb + sheen);
            let src = if let Some((br, bg, bb)) = border_rgb {
                let inner_a = (0.5 - (d + 1.0)).clamp(0.0, 1.0);
                premul_bgra(
                    br + (cr - br) * inner_a,
                    bg + (cg - bg) * inner_a,
                    bb + (cb - bb) * inner_a,
                    outer_a,
                )
            } else {
                premul_bgra(cr, cg, cb, outer_a)
            };
            buf[row + px as usize] = blend_over(buf[row + px as usize], src);
        }
    }
}

pub(super) fn draw_layered_line(
    buf: &mut [u32],
    buf_w: i32,
    buf_h: i32,
    (x0, y0): (f32, f32),
    (x1, y1): (f32, f32),
    thickness: f32,
    color: Color,
    opacity: f32,
) {
    let pad = thickness * 0.5 + 2.0;
    let min_x = ((x0.min(x1) - pad).floor() as i32).max(0);
    let max_x = ((x0.max(x1) + pad).ceil() as i32).min(buf_w);
    let min_y = ((y0.min(y1) - pad).floor() as i32).max(0);
    let max_y = ((y0.max(y1) + pad).ceil() as i32).min(buf_h);
    let (r8, g8, b8) = channels(color);
    let (fr, fg, fb) = (r8 as f32, g8 as f32, b8 as f32);
    let vx = x1 - x0;
    let vy = y1 - y0;
    let len_sq = (vx * vx + vy * vy).max(0.0001);
    let half_t = (thickness * 0.5).max(0.5);

    for py in min_y..max_y {
        let row = (py * buf_w) as usize;
        let py_c = py as f32 + 0.5;
        for px in min_x..max_x {
            let px_c = px as f32 + 0.5;
            let t = (((px_c - x0) * vx + (py_c - y0) * vy) / len_sq).clamp(0.0, 1.0);
            let dx = px_c - (x0 + vx * t);
            let dy = py_c - (y0 + vy * t);
            let d = (dx * dx + dy * dy).sqrt() - half_t;
            let a = ((0.5 - d).clamp(0.0, 1.0)) * opacity;
            if a > 0.002 {
                buf[row + px as usize] =
                    blend_over(buf[row + px as usize], premul_bgra(fr, fg, fb, a));
            }
        }
    }
}

/// Renders crisp GDI ClearType/antialiased text onto a black coverage DIB and composites
/// its luminance coverage onto a 32-bit premultiplied ARGB buffer (`UpdateLayeredWindow`-safe).
pub(super) unsafe fn draw_layered_text(
    buf: &mut [u32],
    buf_w: i32,
    buf_h: i32,
    rect: RECT,
    text: &str,
    font: HFONT,
    color: Color,
    opacity: f32,
    align: u32,
) {
    let tw = rect.right - rect.left;
    let th = rect.bottom - rect.top;
    if tw <= 0 || th <= 0 || text.is_empty() || opacity <= 0.01 {
        return;
    }
    let dc = CreateCompatibleDC(null_mut());
    if dc.is_null() {
        return;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: tw,
            biHeight: -th,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = null_mut();
    let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !dib.is_null() && !bits.is_null() {
        let old_bmp = SelectObject(dc, dib);
        let old_font = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, WHITE);
        let mut local = RECT {
            left: 0,
            top: 0,
            right: tw,
            bottom: th,
        };
        let wide_str: Vec<u16> = text.encode_utf16().chain([0]).collect();
        DrawTextW(
            dc,
            wide_str.as_ptr(),
            -1,
            &mut local,
            align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        GdiFlush();
        let mask = std::slice::from_raw_parts(bits.cast::<u32>(), (tw * th) as usize);
        let (r8, g8, b8) = channels(color);
        let (fr, fg, fb) = (r8 as f32, g8 as f32, b8 as f32);
        for ly in 0..th {
            let gy = rect.top + ly;
            if gy < 0 || gy >= buf_h {
                continue;
            }
            let dst_row = (gy * buf_w) as usize;
            let src_row = (ly * tw) as usize;
            for lx in 0..tw {
                let gx = rect.left + lx;
                if gx < 0 || gx >= buf_w {
                    continue;
                }
                let px = mask[src_row + lx as usize];
                let cov = (((px >> 16) & 0xff) + ((px >> 8) & 0xff) + (px & 0xff)) as f32
                    / (3.0 * 255.0);
                if cov > 0.01 {
                    let src = premul_bgra(fr, fg, fb, (cov * opacity).clamp(0.0, 1.0));
                    buf[dst_row + gx as usize] = blend_over(buf[dst_row + gx as usize], src);
                }
            }
        }
        SelectObject(dc, old_font);
        SelectObject(dc, old_bmp);
        DeleteObject(dib);
    }
    DeleteDC(dc);
}
