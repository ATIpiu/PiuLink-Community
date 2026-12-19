/// Pixel formats supported by the pure-Rust YUV -> BGRX32 converter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelFormat {
    Yuv420p,
    Yuvj420p,
    Nv12,
    Yuv444p,
    Yuv420p10le,
}

impl PixelFormat {
    /// Converts an FFmpeg `AVPixelFormat` integer to `PixelFormat`.
    pub fn from_av_pix_fmt(fmt: i32) -> Option<Self> {
        match fmt {
            0 => Some(Self::Yuv420p),      // AV_PIX_FMT_YUV420P
            5 => Some(Self::Yuv444p),      // AV_PIX_FMT_YUV444P
            12 => Some(Self::Yuvj420p),    // AV_PIX_FMT_YUVJ420P
            14 => Some(Self::Yuv444p),     // AV_PIX_FMT_YUVJ444P
            23 => Some(Self::Nv12),        // AV_PIX_FMT_NV12
            62 => Some(Self::Yuv420p10le), // AV_PIX_FMT_YUV420P10LE
            _ => None,
        }
    }
}

#[inline(always)]
fn clamp_u8(v: i32) -> u8 {
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

/// BT.709 limited-range YUV to BGRX (X11 ZPixmap little-endian 32-bit: B, G, R, 0xFF).
#[inline(always)]
fn yuv_limited_to_bgrx(y: u8, u: u8, v: u8) -> [u8; 4] {
    let c = i32::from(y) - 16;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    let c298 = 298 * c + 128;
    let r = clamp_u8((c298 + 459 * e) >> 8);
    let g = clamp_u8((c298 - 55 * d - 136 * e) >> 8);
    let b = clamp_u8((c298 + 541 * d) >> 8);
    [b, g, r, 0xFF]
}

/// Full-range (JPEG/YUVJ) YUV to BGRX.
#[inline(always)]
fn yuv_full_to_bgrx(y: u8, u: u8, v: u8) -> [u8; 4] {
    let yy = i32::from(y) << 8;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    let r = clamp_u8((yy + 359 * e + 128) >> 8);
    let g = clamp_u8((yy - 88 * d - 183 * e + 128) >> 8);
    let b = clamp_u8((yy + 454 * d + 128) >> 8);
    [b, g, r, 0xFF]
}

/// Converts planar YUV420P (or YUVJ420P when `full_range == true`) into tightly packed BGRX32.
#[allow(clippy::too_many_arguments)]
pub fn yuv420p_to_bgrx(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    width: usize,
    height: usize,
    full_range: bool,
    out_bgrx: &mut Vec<u8>,
) {
    out_bgrx.resize(width * height * 4, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + width];
        let uv_row = row / 2;
        let u_line = &u_plane[uv_row * u_stride..];
        let v_line = &v_plane[uv_row * v_stride..];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let uv_col = col / 2;
            let px = if full_range {
                yuv_full_to_bgrx(y_row[col], u_line[uv_col], v_line[uv_col])
            } else {
                yuv_limited_to_bgrx(y_row[col], u_line[uv_col], v_line[uv_col])
            };
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Converts semi-planar NV12 into tightly packed BGRX32.
pub fn nv12_to_bgrx(
    y_plane: &[u8],
    uv_plane: &[u8],
    y_stride: usize,
    uv_stride: usize,
    width: usize,
    height: usize,
    out_bgrx: &mut Vec<u8>,
) {
    out_bgrx.resize(width * height * 4, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + width];
        let uv_line = &uv_plane[(row / 2) * uv_stride..];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let uv_off = (col / 2) * 2;
            let px = yuv_limited_to_bgrx(y_row[col], uv_line[uv_off], uv_line[uv_off + 1]);
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Converts planar YUV444P into tightly packed BGRX32.
#[allow(clippy::too_many_arguments)]
pub fn yuv444p_to_bgrx(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    width: usize,
    height: usize,
    out_bgrx: &mut Vec<u8>,
) {
    out_bgrx.resize(width * height * 4, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + width];
        let u_row = &u_plane[row * u_stride..row * u_stride + width];
        let v_row = &v_plane[row * v_stride..row * v_stride + width];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let px = yuv_limited_to_bgrx(y_row[col], u_row[col], v_row[col]);
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Converts 10-bit planar YUV420P10LE into 8-bit BGRX32 (downshifting 10 -> 8 bits).
#[allow(clippy::too_many_arguments)]
pub fn yuv420p10le_to_bgrx(
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
    y_stride: usize,
    u_stride: usize,
    v_stride: usize,
    width: usize,
    height: usize,
    out_bgrx: &mut Vec<u8>,
) {
    out_bgrx.resize(width * height * 4, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..];
        let uv_row = row / 2;
        let u_line = &u_plane[uv_row * u_stride..];
        let v_line = &v_plane[uv_row * v_stride..];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let y10 = u16::from_le_bytes([y_row[col * 2], y_row[col * 2 + 1]]);
            let uv_idx = (col / 2) * 2;
            let u10 = u16::from_le_bytes([u_line[uv_idx], u_line[uv_idx + 1]]);
            let v10 = u16::from_le_bytes([v_line[uv_idx], v_line[uv_idx + 1]]);
            let px = yuv_limited_to_bgrx((y10 >> 2) as u8, (u10 >> 2) as u8, (v10 >> 2) as u8);
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Fast nearest-neighbor BGRX32 scaler for window resize / aspect-preserving fit.
pub fn scale_bgrx_nearest(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    out: &mut Vec<u8>,
) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        out.clear();
        return;
    }
    if src_w == dst_w && src_h == dst_h {
        out.resize(src.len(), 0);
        out.copy_from_slice(src);
        return;
    }
    out.fill(0);
    out.resize(dst_w * dst_h * 4, 0);
    let (fit_w, fit_h) = if src_w * dst_h >= dst_w * src_h {
        let fh = (dst_w * src_h / src_w).max(1);
        (dst_w, fh.min(dst_h))
    } else {
        let fw = (dst_h * src_w / src_h).max(1);
        (fw.min(dst_w), dst_h)
    };
    let off_x = (dst_w - fit_w) / 2;
    let off_y = (dst_h - fit_h) / 2;
    for dy in 0..fit_h {
        let sy = dy * src_h / fit_h;
        let src_row = &src[sy * src_w * 4..(sy + 1) * src_w * 4];
        let dst_row = &mut out[(off_y + dy) * dst_w * 4..(off_y + dy + 1) * dst_w * 4];
        for dx in 0..fit_w {
            let sx = dx * src_w / fit_w;
            let soff = sx * 4;
            let doff = (off_x + dx) * 4;
            dst_row[doff..doff + 4].copy_from_slice(&src_row[soff..soff + 4]);
        }
    }
}

/// Draws a dark translucent banner in the top-left corner of a BGRX32 buffer for the stats HUD.
pub fn draw_stats_banner(buf: &mut [u8], width: usize, height: usize, text: &str) {
    if width < 64 || height < 24 {
        return;
    }
    let scale = 2usize;
    let char_w = 6 * scale;
    let char_h = 8 * scale;
    let pad = 8usize;
    let box_w = (text.len() * char_w + pad * 2).min(width.saturating_sub(16));
    let box_h = (char_h + pad * 2).min(height.saturating_sub(16));
    let ox = 12usize;
    let oy = 12usize;

    // Darken background box (alpha blend 75% dark slate)
    for y in oy..(oy + box_h).min(height) {
        for x in ox..(ox + box_w).min(width) {
            let idx = (y * width + x) * 4;
            buf[idx] = (buf[idx] >> 2).saturating_add(16);
            buf[idx + 1] = (buf[idx + 1] >> 2).saturating_add(12);
            buf[idx + 2] = (buf[idx + 2] >> 2).saturating_add(10);
        }
    }

    // Draw crisp 5x7 ASCII glyphs
    let mut cx = ox + pad;
    let cy = oy + pad;
    for ch in text.chars() {
        if cx + 5 * scale >= ox + box_w {
            break;
        }
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (row_idx, &bits) in glyph.iter().enumerate() {
            for col_idx in 0..5 {
                if (bits & (1 << (4 - col_idx))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + col_idx * scale + sx;
                            let py = cy + row_idx * scale + sy;
                            if px < width && py < height {
                                let idx = (py * width + px) * 4;
                                buf[idx] = 0xE8;
                                buf[idx + 1] = 0xF5;
                                buf[idx + 2] = 0xFF;
                                buf[idx + 3] = 0xFF;
                            }
                        }
                    }
                }
            }
        }
        cx += char_w;
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x04],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        _ => [0x00; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_white_and_black_yuv420p_to_bgrx() {
        let mut out = Vec::new();
        // Limited-range white: Y=235, U=128, V=128
        yuv420p_to_bgrx(&[235; 4], &[128], &[128], 2, 1, 1, 2, 2, false, &mut out);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[0..4], &[255, 255, 255, 255]);

        // Limited-range black: Y=16, U=128, V=128
        yuv420p_to_bgrx(&[16; 4], &[128], &[128], 2, 1, 1, 2, 2, false, &mut out);
        assert_eq!(&out[0..4], &[0, 0, 0, 255]);
    }

    #[test]
    fn converts_nv12_and_scales_cleanly() {
        let mut out = Vec::new();
        nv12_to_bgrx(&[235; 16], &[128; 8], 4, 4, 4, 4, &mut out);
        assert_eq!(out.len(), 64);
        assert_eq!(&out[0..4], &[255, 255, 255, 255]);

        let mut scaled = Vec::new();
        scale_bgrx_nearest(&out, 4, 4, 8, 6, &mut scaled);
        assert_eq!(scaled.len(), 8 * 6 * 4);
        // 4x4 (1:1) inside 8x6 (4:3) produces 1px pillarbox bars on left/right.
        assert_eq!(&scaled[0..4], &[0, 0, 0, 0]);
        assert_eq!(&scaled[4..8], &[255, 255, 255, 255]);
    }

    #[test]
    fn draws_stats_banner_without_panic() {
        let mut buf = vec![0u8; 320 * 180 * 4];
        draw_stats_banner(&mut buf, 320, 180, "FPS:60 RTT:4MS H264");
        assert!(buf.iter().any(|&b| b > 0));
    }
}
