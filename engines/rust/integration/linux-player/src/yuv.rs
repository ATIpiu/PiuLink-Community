/// Pixel formats supported by the pure-Rust YUV -> BGRX32 converter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelFormat {
    Yuv420p,
    Yuvj420p,
    Nv12,
    Yuv444p,
    Yuvj444p,
    Yuv420p10le,
    Yuv444p10le,
    P010le,
}

impl PixelFormat {
    /// Converts an FFmpeg `AVPixelFormat` integer to `PixelFormat`.
    /// Note: FFmpeg 7+/8+ (`libavutil.so.59/60`) values are listed here as static fallbacks;
    /// `FfmpegApi` also resolves exact runtime enum values via `av_get_pix_fmt` for FFmpeg 4..8.
    pub fn from_av_pix_fmt(fmt: i32) -> Option<Self> {
        match fmt {
            0 => Some(Self::Yuv420p),      // AV_PIX_FMT_YUV420P
            5 => Some(Self::Yuv444p),      // AV_PIX_FMT_YUV444P
            12 => Some(Self::Yuvj420p),    // AV_PIX_FMT_YUVJ420P
            14 => Some(Self::Yuvj444p),    // AV_PIX_FMT_YUVJ444P
            23 => Some(Self::Nv12),        // AV_PIX_FMT_NV12
            62 => Some(Self::Yuv420p10le), // AV_PIX_FMT_YUV420P10LE
            68 => Some(Self::Yuv444p10le), // AV_PIX_FMT_YUV444P10LE
            158 => Some(Self::P010le),     // AV_PIX_FMT_P010LE (FFmpeg 7+/8+)
            _ => None,
        }
    }

    /// Returns true for deprecated JPEG/full-range pixel formats (`YUVJ*`).
    pub fn is_jpeg_full_range(self) -> bool {
        matches!(self, Self::Yuvj420p | Self::Yuvj444p)
    }
}

#[inline]
fn plane_has_bounds(plane_len: usize, stride: usize, row_bytes: usize, rows: usize) -> bool {
    if rows == 0 || row_bytes == 0 || stride < row_bytes {
        return false;
    }
    match (rows - 1)
        .checked_mul(stride)
        .and_then(|off| off.checked_add(row_bytes))
    {
        Some(required) => plane_len >= required,
        None => false,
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

/// BT.709 full-range YUV to BGRX (matching negotiated SDR Rec.709 color space).
#[inline(always)]
fn yuv_full_to_bgrx(y: u8, u: u8, v: u8) -> [u8; 4] {
    let yy = i32::from(y) << 8;
    let d = i32::from(u) - 128;
    let e = i32::from(v) - 128;
    let r = clamp_u8((yy + 403 * e + 128) >> 8);
    let g = clamp_u8((yy - 48 * d - 120 * e + 128) >> 8);
    let b = clamp_u8((yy + 475 * d + 128) >> 8);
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
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    let chroma_w = width.div_ceil(2);
    let chroma_h = height.div_ceil(2);
    if !plane_has_bounds(y_plane.len(), y_stride, width, height)
        || !plane_has_bounds(u_plane.len(), u_stride, chroma_w, chroma_h)
        || !plane_has_bounds(v_plane.len(), v_stride, chroma_w, chroma_h)
    {
        out_bgrx.clear();
        return;
    }
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + width];
        let uv_row = row / 2;
        let u_line = &u_plane[uv_row * u_stride..uv_row * u_stride + chroma_w];
        let v_line = &v_plane[uv_row * v_stride..uv_row * v_stride + chroma_w];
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
#[allow(clippy::too_many_arguments)]
pub fn nv12_to_bgrx(
    y_plane: &[u8],
    uv_plane: &[u8],
    y_stride: usize,
    uv_stride: usize,
    width: usize,
    height: usize,
    full_range: bool,
    out_bgrx: &mut Vec<u8>,
) {
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    let Some(uv_row_bytes) = width.div_ceil(2).checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    let chroma_h = height.div_ceil(2);
    if !plane_has_bounds(y_plane.len(), y_stride, width, height)
        || !plane_has_bounds(uv_plane.len(), uv_stride, uv_row_bytes, chroma_h)
    {
        out_bgrx.clear();
        return;
    }
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + width];
        let uv_off_row = (row / 2) * uv_stride;
        let uv_line = &uv_plane[uv_off_row..uv_off_row + uv_row_bytes];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let uv_off = (col / 2) * 2;
            let px = if full_range {
                yuv_full_to_bgrx(y_row[col], uv_line[uv_off], uv_line[uv_off + 1])
            } else {
                yuv_limited_to_bgrx(y_row[col], uv_line[uv_off], uv_line[uv_off + 1])
            };
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Converts planar YUV444P (or YUVJ444P when `full_range == true`) into tightly packed BGRX32.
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
    full_range: bool,
    out_bgrx: &mut Vec<u8>,
) {
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    if !plane_has_bounds(y_plane.len(), y_stride, width, height)
        || !plane_has_bounds(u_plane.len(), u_stride, width, height)
        || !plane_has_bounds(v_plane.len(), v_stride, width, height)
    {
        out_bgrx.clear();
        return;
    }
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + width];
        let u_row = &u_plane[row * u_stride..row * u_stride + width];
        let v_row = &v_plane[row * v_stride..row * v_stride + width];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let px = if full_range {
                yuv_full_to_bgrx(y_row[col], u_row[col], v_row[col])
            } else {
                yuv_limited_to_bgrx(y_row[col], u_row[col], v_row[col])
            };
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
    full_range: bool,
    out_bgrx: &mut Vec<u8>,
) {
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    let Some(y_row_bytes) = width.checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    let Some(uv_row_bytes) = width.div_ceil(2).checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    let chroma_h = height.div_ceil(2);
    if !plane_has_bounds(y_plane.len(), y_stride, y_row_bytes, height)
        || !plane_has_bounds(u_plane.len(), u_stride, uv_row_bytes, chroma_h)
        || !plane_has_bounds(v_plane.len(), v_stride, uv_row_bytes, chroma_h)
    {
        out_bgrx.clear();
        return;
    }
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + y_row_bytes];
        let uv_row = row / 2;
        let u_line = &u_plane[uv_row * u_stride..uv_row * u_stride + uv_row_bytes];
        let v_line = &v_plane[uv_row * v_stride..uv_row * v_stride + uv_row_bytes];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let y10 = u16::from_le_bytes([y_row[col * 2], y_row[col * 2 + 1]]);
            let uv_idx = (col / 2) * 2;
            let u10 = u16::from_le_bytes([u_line[uv_idx], u_line[uv_idx + 1]]);
            let v10 = u16::from_le_bytes([v_line[uv_idx], v_line[uv_idx + 1]]);
            let px = if full_range {
                yuv_full_to_bgrx((y10 >> 2) as u8, (u10 >> 2) as u8, (v10 >> 2) as u8)
            } else {
                yuv_limited_to_bgrx((y10 >> 2) as u8, (u10 >> 2) as u8, (v10 >> 2) as u8)
            };
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Converts 10-bit planar YUV444P10LE (LSB-aligned 10-bit per channel, full chroma) into 8-bit BGRX32.
#[allow(clippy::too_many_arguments)]
pub fn yuv444p10le_to_bgrx(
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
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    let Some(row_bytes) = width.checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    if !plane_has_bounds(y_plane.len(), y_stride, row_bytes, height)
        || !plane_has_bounds(u_plane.len(), u_stride, row_bytes, height)
        || !plane_has_bounds(v_plane.len(), v_stride, row_bytes, height)
    {
        out_bgrx.clear();
        return;
    }
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + row_bytes];
        let u_row = &u_plane[row * u_stride..row * u_stride + row_bytes];
        let v_row = &v_plane[row * v_stride..row * v_stride + row_bytes];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let i = col * 2;
            let y10 = u16::from_le_bytes([y_row[i], y_row[i + 1]]);
            let u10 = u16::from_le_bytes([u_row[i], u_row[i + 1]]);
            let v10 = u16::from_le_bytes([v_row[i], v_row[i + 1]]);
            let px = if full_range {
                yuv_full_to_bgrx((y10 >> 2) as u8, (u10 >> 2) as u8, (v10 >> 2) as u8)
            } else {
                yuv_limited_to_bgrx((y10 >> 2) as u8, (u10 >> 2) as u8, (v10 >> 2) as u8)
            };
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Converts 10-bit semi-planar P010LE (MSB-aligned 10-bit Y plane + interleaved UV plane)
/// into 8-bit BGRX32.
#[allow(clippy::too_many_arguments)]
pub fn p010le_to_bgrx(
    y_plane: &[u8],
    uv_plane: &[u8],
    y_stride: usize,
    uv_stride: usize,
    width: usize,
    height: usize,
    full_range: bool,
    out_bgrx: &mut Vec<u8>,
) {
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    let Some(y_row_bytes) = width.checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    let Some(uv_row_bytes) = width.div_ceil(2).checked_mul(4) else {
        out_bgrx.clear();
        return;
    };
    let chroma_h = height.div_ceil(2);
    if !plane_has_bounds(y_plane.len(), y_stride, y_row_bytes, height)
        || !plane_has_bounds(uv_plane.len(), uv_stride, uv_row_bytes, chroma_h)
    {
        out_bgrx.clear();
        return;
    }
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + y_row_bytes];
        let uv_off_row = (row / 2) * uv_stride;
        let uv_line = &uv_plane[uv_off_row..uv_off_row + uv_row_bytes];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            // P010LE stores 10-bit samples in the upper 10 bits (bits 6..15); >> 8 yields 8-bit.
            let y8 = (u16::from_le_bytes([y_row[col * 2], y_row[col * 2 + 1]]) >> 8) as u8;
            let uv_idx = (col / 2) * 4;
            let u8_val = (u16::from_le_bytes([uv_line[uv_idx], uv_line[uv_idx + 1]]) >> 8) as u8;
            let v8_val = (u16::from_le_bytes([uv_line[uv_idx + 2], uv_line[uv_idx + 3]]) >> 8) as u8;
            let px = if full_range {
                yuv_full_to_bgrx(y8, u8_val, v8_val)
            } else {
                yuv_limited_to_bgrx(y8, u8_val, v8_val)
            };
            let off = col * 4;
            dst_row[off..off + 4].copy_from_slice(&px);
        }
    }
}

/// Converts 10-bit PQ HDR semi-planar P010LE (Rec.2020 limited-range, MSB-aligned)
/// to tone-mapped sRGB BGRX32.
#[allow(clippy::too_many_arguments)]
pub fn p010le_hdr_to_bgrx(
    y_plane: &[u8],
    uv_plane: &[u8],
    y_stride: usize,
    uv_stride: usize,
    width: usize,
    height: usize,
    out_bgrx: &mut Vec<u8>,
) {
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    let Some(y_row_bytes) = width.checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    let Some(uv_row_bytes) = width.div_ceil(2).checked_mul(4) else {
        out_bgrx.clear();
        return;
    };
    let chroma_h = height.div_ceil(2);
    if !plane_has_bounds(y_plane.len(), y_stride, y_row_bytes, height)
        || !plane_has_bounds(uv_plane.len(), uv_stride, uv_row_bytes, chroma_h)
    {
        out_bgrx.clear();
        return;
    }
    let pq_lut = pq_eotf_lut();
    let srgb_lut = linear_to_srgb_lut();
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + y_row_bytes];
        let uv_off_row = (row / 2) * uv_stride;
        let uv_line = &uv_plane[uv_off_row..uv_off_row + uv_row_bytes];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let y10 = (u16::from_le_bytes([y_row[col * 2], y_row[col * 2 + 1]]) >> 6) as f32;
            let uv_idx = (col / 2) * 4;
            let u10 = (u16::from_le_bytes([uv_line[uv_idx], uv_line[uv_idx + 1]]) >> 6) as f32;
            let v10 = (u16::from_le_bytes([uv_line[uv_idx + 2], uv_line[uv_idx + 3]]) >> 6) as f32;

            let y_n = ((y10 - 64.0) / 876.0).clamp(0.0, 1.0);
            let cb = (u10 - 512.0) / 896.0;
            let cr = (v10 - 512.0) / 896.0;
            let r_pq = y_n + 1.4746 * cr;
            let g_pq = y_n - 0.164_553 * cb - 0.571_353 * cr;
            let b_pq = y_n + 1.8814 * cb;

            let lr2020 = pq_eotf_to_sdr_scale(r_pq, pq_lut);
            let lg2020 = pq_eotf_to_sdr_scale(g_pq, pq_lut);
            let lb2020 = pq_eotf_to_sdr_scale(b_pq, pq_lut);

            let lr709 = (1.6605 * lr2020 - 0.5876 * lg2020 - 0.0728 * lb2020).max(0.0);
            let lg709 = (-0.1246 * lr2020 + 1.1329 * lg2020 - 0.0083 * lb2020).max(0.0);
            let lb709 = (-0.0182 * lr2020 - 0.1006 * lg2020 + 1.1187 * lb2020).max(0.0);

            let tm_r = lr709 / (1.0 + lr709);
            let tm_g = lg709 / (1.0 + lg709);
            let tm_b = lb709 / (1.0 + lb709);

            let off = col * 4;
            dst_row[off] = linear_to_srgb_u8(tm_b, srgb_lut);
            dst_row[off + 1] = linear_to_srgb_u8(tm_g, srgb_lut);
            dst_row[off + 2] = linear_to_srgb_u8(tm_r, srgb_lut);
            dst_row[off + 3] = 0xFF;
        }
    }
}

/// Precomputed 1024-entry SMPTE ST 2084 (PQ) EOTF LUT mapping normalized `[0.0, 1.0]`
/// to linear luminance `[0.0, 100.0]` (100 nits = 1.0 SDR reference white).
fn pq_eotf_lut() -> &'static [f32; 1024] {
    static LUT: std::sync::OnceLock<[f32; 1024]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        const M1: f32 = 2610.0 / 16384.0;
        const M2: f32 = (2523.0 / 4096.0) * 128.0;
        const C1: f32 = 3424.0 / 4096.0;
        const C2: f32 = (2413.0 / 4096.0) * 32.0;
        const C3: f32 = (2392.0 / 4096.0) * 32.0;
        let mut table = [0.0f32; 1024];
        for (i, slot) in table.iter_mut().enumerate() {
            let n = i as f32 / 1023.0;
            let np = n.powf(1.0 / M2);
            let num = (np - C1).max(0.0);
            let den = (C2 - C3 * np).max(1e-6);
            *slot = (num / den).powf(1.0 / M1) * 100.0;
        }
        table
    })
}

/// Precomputed 1024-entry linear-to-sRGB LUT mapping normalized `[0.0, 1.0]` to `u8`.
fn linear_to_srgb_lut() -> &'static [u8; 1024] {
    static LUT: std::sync::OnceLock<[u8; 1024]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0u8; 1024];
        for (i, slot) in table.iter_mut().enumerate() {
            let c = i as f32 / 1023.0;
            let srgb = if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            };
            *slot = (srgb * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
        table
    })
}

#[inline]
fn pq_eotf_to_sdr_scale(n: f32, lut: &[f32; 1024]) -> f32 {
    let idx = (n.clamp(0.0, 1.0) * 1023.0 + 0.5) as usize;
    lut[idx.min(1023)]
}

#[inline]
fn linear_to_srgb_u8(v: f32, lut: &[u8; 1024]) -> u8 {
    let idx = (v.clamp(0.0, 1.0) * 1023.0 + 0.5) as usize;
    lut[idx.min(1023)]
}

/// Converts 10-bit PQ HDR YUV420P10LE (Rec.2020 limited-range) to tone-mapped sRGB BGRX32.
#[allow(clippy::too_many_arguments)]
pub fn yuv420p10le_hdr_to_bgrx(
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
    let Some(out_len) = width.checked_mul(height).and_then(|n| n.checked_mul(4)) else {
        out_bgrx.clear();
        return;
    };
    let Some(y_row_bytes) = width.checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    let Some(uv_row_bytes) = width.div_ceil(2).checked_mul(2) else {
        out_bgrx.clear();
        return;
    };
    let chroma_h = height.div_ceil(2);
    if !plane_has_bounds(y_plane.len(), y_stride, y_row_bytes, height)
        || !plane_has_bounds(u_plane.len(), u_stride, uv_row_bytes, chroma_h)
        || !plane_has_bounds(v_plane.len(), v_stride, uv_row_bytes, chroma_h)
    {
        out_bgrx.clear();
        return;
    }
    let pq_lut = pq_eotf_lut();
    let srgb_lut = linear_to_srgb_lut();
    out_bgrx.resize(out_len, 0);
    for row in 0..height {
        let y_row = &y_plane[row * y_stride..row * y_stride + y_row_bytes];
        let uv_row = row / 2;
        let u_line = &u_plane[uv_row * u_stride..uv_row * u_stride + uv_row_bytes];
        let v_line = &v_plane[uv_row * v_stride..uv_row * v_stride + uv_row_bytes];
        let dst_row = &mut out_bgrx[row * width * 4..(row + 1) * width * 4];
        for col in 0..width {
            let y10 = (u16::from_le_bytes([y_row[col * 2], y_row[col * 2 + 1]]) & 0x03FF) as f32;
            let uv_idx = (col / 2) * 2;
            let u10 = (u16::from_le_bytes([u_line[uv_idx], u_line[uv_idx + 1]]) & 0x03FF) as f32;
            let v10 = (u16::from_le_bytes([v_line[uv_idx], v_line[uv_idx + 1]]) & 0x03FF) as f32;

            // Limited-range 10-bit Rec.2020 YCbCr -> normalized PQ R'G'B'
            let y_n = ((y10 - 64.0) / 876.0).clamp(0.0, 1.0);
            let cb = (u10 - 512.0) / 896.0;
            let cr = (v10 - 512.0) / 896.0;
            let r_pq = y_n + 1.4746 * cr;
            let g_pq = y_n - 0.164_553 * cb - 0.571_353 * cr;
            let b_pq = y_n + 1.8814 * cb;

            // PQ EOTF -> linear Rec.2020 (SDR-relative) -> Rec.2020->709 primaries + Reinhard tone-map
            let lr2020 = pq_eotf_to_sdr_scale(r_pq, pq_lut);
            let lg2020 = pq_eotf_to_sdr_scale(g_pq, pq_lut);
            let lb2020 = pq_eotf_to_sdr_scale(b_pq, pq_lut);

            let lr709 = (1.6605 * lr2020 - 0.5876 * lg2020 - 0.0728 * lb2020).max(0.0);
            let lg709 = (-0.1246 * lr2020 + 1.1329 * lg2020 - 0.0083 * lb2020).max(0.0);
            let lb709 = (-0.0182 * lr2020 - 0.1006 * lg2020 + 1.1187 * lb2020).max(0.0);

            let tm_r = lr709 / (1.0 + lr709);
            let tm_g = lg709 / (1.0 + lg709);
            let tm_b = lb709 / (1.0 + lb709);

            let off = col * 4;
            dst_row[off] = linear_to_srgb_u8(tm_b, srgb_lut);
            dst_row[off + 1] = linear_to_srgb_u8(tm_g, srgb_lut);
            dst_row[off + 2] = linear_to_srgb_u8(tm_r, srgb_lut);
            dst_row[off + 3] = 0xFF;
        }
    }
}

/// Rendered video rectangle inside a destination window after aspect-preserving fit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VideoViewportRect {
    pub off_x: usize,
    pub off_y: usize,
    pub fit_w: usize,
    pub fit_h: usize,
}

/// Supported client-side viewport zoom presets (in percent).
pub const VIEWPORT_ZOOM_LEVELS: [u16; 4] = [100, 125, 150, 200];
pub const DEFAULT_VIEWPORT_ZOOM_PERCENT: u16 = 100;

/// Client-side viewport zoom state (`100%`, `125%`, `150%`, `200%`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewportZoom {
    percent: u16,
}

impl Default for ViewportZoom {
    fn default() -> Self {
        Self {
            percent: DEFAULT_VIEWPORT_ZOOM_PERCENT,
        }
    }
}

impl ViewportZoom {
    /// Normalizes an arbitrary zoom percentage to the nearest supported preset
    /// (`100%`, `125%`, `150%`, `200%`).
    pub fn from_percent(percent: u16) -> Self {
        let snapped = if percent <= 112 {
            100
        } else if percent <= 137 {
            125
        } else if percent <= 175 {
            150
        } else {
            200
        };
        Self { percent: snapped }
    }

    pub fn percent(self) -> u16 {
        self.percent
    }

    pub fn is_zoomed(self) -> bool {
        self.percent != DEFAULT_VIEWPORT_ZOOM_PERCENT
    }

    pub fn zoom_in(self) -> Self {
        let next = match self.percent {
            100 => 125,
            125 => 150,
            _ => 200,
        };
        Self { percent: next }
    }

    pub fn zoom_out(self) -> Self {
        let prev = match self.percent {
            200 => 150,
            150 => 125,
            _ => 100,
        };
        Self { percent: prev }
    }

    pub fn cycle(self) -> Self {
        let next = match self.percent {
            100 => 125,
            125 => 150,
            150 => 200,
            _ => 100,
        };
        Self { percent: next }
    }

    pub fn reset(&mut self) {
        self.percent = DEFAULT_VIEWPORT_ZOOM_PERCENT;
    }

    pub fn label(self) -> &'static str {
        match self.percent {
            125 => "125%",
            150 => "150%",
            200 => "200%",
            _ => "100%",
        }
    }
}

/// Virtual (possibly overflowing) rendered video rectangle in window coordinates
/// after aspect-preserving fit and client-side viewport zoom, plus the visible
/// clipped destination rectangle inside the window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ZoomedViewportRect {
    pub virt_off_x: i32,
    pub virt_off_y: i32,
    pub virt_w: usize,
    pub virt_h: usize,
    pub vis_x: usize,
    pub vis_y: usize,
    pub vis_w: usize,
    pub vis_h: usize,
}

/// Height of the Windows Terminal / UU-style docked multi-display top tab bar in windowed mode.
pub const DOCKED_TOP_BAR_HEIGHT: usize = 36;

/// Returns the active docked top bar height (`36px` in windowed mode when `display_count >= 2`, `0` otherwise).
pub fn docked_top_bar_height(fullscreen: bool, display_count: usize) -> usize {
    if !fullscreen && display_count >= 2 {
        DOCKED_TOP_BAR_HEIGHT
    } else {
        0
    }
}

/// Computes the aspect-preserving fitted video rectangle `(off_x, off_y, fit_w, fit_h)`
/// for placing a `src_w x src_h` frame inside a `dst_w x dst_h` window.
pub fn compute_video_viewport(
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> VideoViewportRect {
    compute_video_viewport_with_top_bar(src_w, src_h, dst_w, dst_h, 0)
}

/// Computes the aspect-preserving fitted video rectangle inside the region below `top_bar_h`.
pub fn compute_video_viewport_with_top_bar(
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    top_bar_h: usize,
) -> VideoViewportRect {
    let clamped_bar = top_bar_h.min(dst_h.saturating_sub(1));
    let avail_h = dst_h.saturating_sub(clamped_bar);
    if src_w == 0 || src_h == 0 || dst_w == 0 || avail_h == 0 {
        return VideoViewportRect {
            off_x: 0,
            off_y: clamped_bar,
            fit_w: dst_w,
            fit_h: avail_h,
        };
    }
    let (fit_w, fit_h) = if src_w.saturating_mul(avail_h) >= dst_w.saturating_mul(src_h) {
        let fh = (dst_w.saturating_mul(src_h) / src_w).max(1);
        (dst_w, fh.min(avail_h))
    } else {
        let fw = (avail_h.saturating_mul(src_w) / src_h).max(1);
        (fw.min(dst_w), avail_h)
    };
    VideoViewportRect {
        off_x: (dst_w - fit_w) / 2,
        off_y: clamped_bar + (avail_h - fit_h) / 2,
        fit_w,
        fit_h,
    }
}

/// Normalizes a window-space pointer coordinate against the actual rendered video rect,
/// subtracting letterbox/pillarbox offsets and clamping to `[0, fit_w - 1] x [0, fit_h - 1]`.
pub fn normalize_pointer_to_viewport(
    win_x: i32,
    win_y: i32,
    viewport: VideoViewportRect,
) -> (i16, i16, i16, i16) {
    let ref_w = viewport.fit_w.clamp(1, i16::MAX as usize) as i16;
    let ref_h = viewport.fit_h.clamp(1, i16::MAX as usize) as i16;
    let x = win_x
        .saturating_sub(viewport.off_x as i32)
        .clamp(0, i32::from(ref_w).saturating_sub(1)) as i16;
    let y = win_y
        .saturating_sub(viewport.off_y as i32)
        .clamp(0, i32::from(ref_h).saturating_sub(1)) as i16;
    (x, y, ref_w, ref_h)
}

/// Computes the centered zoomed video viewport inside a `dst_w x dst_h` window.
pub fn compute_zoomed_video_viewport(
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    zoom_percent: u16,
) -> ZoomedViewportRect {
    compute_zoomed_video_viewport_with_top_bar(src_w, src_h, dst_w, dst_h, 0, zoom_percent)
}

/// Computes the centered zoomed video viewport inside the region below `top_bar_h`.
pub fn compute_zoomed_video_viewport_with_top_bar(
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    top_bar_h: usize,
    zoom_percent: u16,
) -> ZoomedViewportRect {
    let clamped_bar = top_bar_h.min(dst_h.saturating_sub(1));
    let avail_h = dst_h.saturating_sub(clamped_bar);
    let base = compute_video_viewport_with_top_bar(src_w, src_h, dst_w, dst_h, top_bar_h);
    if base.fit_w == 0 || base.fit_h == 0 || dst_w == 0 || avail_h == 0 {
        return ZoomedViewportRect {
            virt_off_x: 0,
            virt_off_y: clamped_bar as i32,
            virt_w: dst_w,
            virt_h: avail_h,
            vis_x: 0,
            vis_y: clamped_bar,
            vis_w: dst_w,
            vis_h: avail_h,
        };
    }

    let zoom = usize::from(ViewportZoom::from_percent(zoom_percent).percent());
    let virt_w = ((base.fit_w.saturating_mul(zoom)) + 50) / 100;
    let virt_h = ((base.fit_h.saturating_mul(zoom)) + 50) / 100;
    let virt_w = virt_w.max(1);
    let virt_h = virt_h.max(1);

    let virt_off_x = (dst_w as i32 - virt_w as i32) / 2;
    let virt_off_y = clamped_bar as i32 + (avail_h as i32 - virt_h as i32) / 2;

    let vis_x0 = virt_off_x.max(0).min(dst_w as i32) as usize;
    let vis_x1 = (virt_off_x.saturating_add(virt_w as i32))
        .max(0)
        .min(dst_w as i32) as usize;
    let vis_y0 = virt_off_y.max(clamped_bar as i32).min(dst_h as i32) as usize;
    let vis_y1 = (virt_off_y.saturating_add(virt_h as i32))
        .max(clamped_bar as i32)
        .min(dst_h as i32) as usize;

    ZoomedViewportRect {
        virt_off_x,
        virt_off_y,
        virt_w,
        virt_h,
        vis_x: vis_x0,
        vis_y: vis_y0,
        vis_w: vis_x1.saturating_sub(vis_x0),
        vis_h: vis_y1.saturating_sub(vis_y0),
    }
}

/// Normalizes a window-space pointer coordinate against a zoomed video viewport so
/// clicks remain 100% accurate at `100%`, `125%`, `150%`, and `200%` zoom.
pub fn normalize_pointer_to_zoomed_viewport(
    win_x: i32,
    win_y: i32,
    viewport: ZoomedViewportRect,
) -> (i16, i16, i16, i16) {
    let map_axis = |pos: i32, off: i32, virt_len: usize| -> (i16, i16) {
        let len = virt_len.max(1);
        let rel = pos.saturating_sub(off);
        if len <= i16::MAX as usize {
            let ref_len = len as i16;
            let coord = rel.clamp(0, i32::from(ref_len).saturating_sub(1)) as i16;
            (coord, ref_len)
        } else {
            let ref_len = i16::MAX;
            let norm = (f64::from(rel) / len as f64).clamp(0.0, 1.0);
            let coord = (norm * f64::from(ref_len - 1)).round() as i16;
            (coord, ref_len)
        }
    };
    let (x, ref_w) = map_axis(win_x, viewport.virt_off_x, viewport.virt_w);
    let (y, ref_h) = map_axis(win_y, viewport.virt_off_y, viewport.virt_h);
    (x, y, ref_w, ref_h)
}

/// Zeroes only the letterbox/pillarbox margins outside `vp` so full-viewport scaling
/// avoids redundantly clearing the entire output buffer (e.g. 33 MB at 4K).
fn clear_letterbox_bars(out: &mut [u8], dst_w: usize, dst_h: usize, vp: VideoViewportRect) {
    let row_bytes = dst_w * 4;
    if vp.off_y > 0 {
        out[..vp.off_y * row_bytes].fill(0);
    }
    let bottom_y = vp.off_y + vp.fit_h;
    if bottom_y < dst_h {
        out[bottom_y * row_bytes..].fill(0);
    }
    if vp.off_x > 0 || vp.off_x + vp.fit_w < dst_w {
        let left_bytes = vp.off_x * 4;
        let right_start = (vp.off_x + vp.fit_w) * 4;
        for dy in 0..vp.fit_h {
            let row_start = (vp.off_y + dy) * row_bytes;
            if left_bytes > 0 {
                out[row_start..row_start + left_bytes].fill(0);
            }
            if right_start < row_bytes {
                out[row_start + right_start..row_start + row_bytes].fill(0);
            }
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
    let Some(src_bytes) = src_w.checked_mul(src_h).and_then(|n| n.checked_mul(4)) else {
        out.clear();
        return;
    };
    let Some(dst_bytes) = dst_w.checked_mul(dst_h).and_then(|n| n.checked_mul(4)) else {
        out.clear();
        return;
    };
    if src_bytes == 0 || dst_bytes == 0 || src.len() < src_bytes {
        out.clear();
        return;
    }
    if src_w == dst_w && src_h == dst_h {
        out.resize(src_bytes, 0);
        out.copy_from_slice(&src[..src_bytes]);
        return;
    }
    out.resize(dst_bytes, 0);
    let vp = compute_video_viewport(src_w, src_h, dst_w, dst_h);
    clear_letterbox_bars(out, dst_w, dst_h, vp);
    let fit_w = vp.fit_w;
    let fit_h = vp.fit_h;
    let off_x = vp.off_x;
    let off_y = vp.off_y;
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

/// Bilinear aspect-preserving BGRX32 scaler for crisp text and smooth HUD/desktop resize.
pub fn scale_bgrx_bilinear(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    out: &mut Vec<u8>,
) {
    scale_bgrx_bilinear_with_top_bar(src, src_w, src_h, dst_w, dst_h, 0, out);
}

/// Bilinear aspect-preserving BGRX32 scaler reserving `top_bar_h` pixels at the top of `out`.
pub fn scale_bgrx_bilinear_with_top_bar(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    top_bar_h: usize,
    out: &mut Vec<u8>,
) {
    let Some(src_bytes) = src_w.checked_mul(src_h).and_then(|n| n.checked_mul(4)) else {
        out.clear();
        return;
    };
    let Some(dst_bytes) = dst_w.checked_mul(dst_h).and_then(|n| n.checked_mul(4)) else {
        out.clear();
        return;
    };
    if src_bytes == 0 || dst_bytes == 0 || src.len() < src_bytes {
        out.clear();
        return;
    }
    if top_bar_h == 0 && src_w == dst_w && src_h == dst_h {
        out.resize(src_bytes, 0);
        out.copy_from_slice(&src[..src_bytes]);
        return;
    }
    out.resize(dst_bytes, 0);
    let vp = compute_video_viewport_with_top_bar(src_w, src_h, dst_w, dst_h, top_bar_h);
    clear_letterbox_bars(out, dst_w, dst_h, vp);
    let fit_w = vp.fit_w;
    let fit_h = vp.fit_h;
    let off_x = vp.off_x;
    let off_y = vp.off_y;

    let max_sx = src_w - 1;
    let max_sy = src_h - 1;
    let x_step_fp = if fit_w > 1 && src_w > 1 {
        ((max_sx << 8) + (fit_w - 1) / 2) / (fit_w - 1)
    } else {
        0
    };
    let y_step_fp = if fit_h > 1 && src_h > 1 {
        ((max_sy << 8) + (fit_h - 1) / 2) / (fit_h - 1)
    } else {
        0
    };

    for dy in 0..fit_h {
        let fy = (dy * y_step_fp).min(max_sy << 8);
        let y0 = fy >> 8;
        let y1 = (y0 + 1).min(max_sy);
        let wy1 = (fy & 0xFF) as u32;
        let wy0 = 256 - wy1;
        let row0 = &src[y0 * src_w * 4..(y0 + 1) * src_w * 4];
        let row1 = &src[y1 * src_w * 4..(y1 + 1) * src_w * 4];
        let dst_row = &mut out[(off_y + dy) * dst_w * 4..(off_y + dy + 1) * dst_w * 4];

        for dx in 0..fit_w {
            let fx = (dx * x_step_fp).min(max_sx << 8);
            let x0 = fx >> 8;
            let x1 = (x0 + 1).min(max_sx);
            let wx1 = (fx & 0xFF) as u32;
            let wx0 = 256 - wx1;

            let o00 = x0 * 4;
            let o10 = x1 * 4;
            let w00 = wx0 * wy0;
            let w10 = wx1 * wy0;
            let w01 = wx0 * wy1;
            let w11 = wx1 * wy1;

            let doff = (off_x + dx) * 4;
            for c in 0..3 {
                let acc = u32::from(row0[o00 + c]) * w00
                    + u32::from(row0[o10 + c]) * w10
                    + u32::from(row1[o00 + c]) * w01
                    + u32::from(row1[o10 + c]) * w11;
                dst_row[doff + c] = ((acc + 32768) >> 16) as u8;
            }
            dst_row[doff + 3] = 0xFF;
        }
    }
}

/// Bilinear aspect-preserving BGRX32 scaler reserving `top_bar_h` pixels at the top of `out`
/// and applying centered client-side viewport zoom (`100%`, `125%`, `150%`, `200%`).
#[allow(clippy::too_many_arguments)]
pub fn scale_bgrx_bilinear_with_top_bar_and_zoom(
    src: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    top_bar_h: usize,
    zoom_percent: u16,
    out: &mut Vec<u8>,
) {
    let zoom = ViewportZoom::from_percent(zoom_percent);
    if !zoom.is_zoomed() {
        scale_bgrx_bilinear_with_top_bar(src, src_w, src_h, dst_w, dst_h, top_bar_h, out);
        return;
    }

    let Some(src_bytes) = src_w.checked_mul(src_h).and_then(|n| n.checked_mul(4)) else {
        out.clear();
        return;
    };
    let Some(dst_bytes) = dst_w.checked_mul(dst_h).and_then(|n| n.checked_mul(4)) else {
        out.clear();
        return;
    };
    if src_bytes == 0 || dst_bytes == 0 || src.len() < src_bytes {
        out.clear();
        return;
    }

    out.resize(dst_bytes, 0);
    let zvp = compute_zoomed_video_viewport_with_top_bar(
        src_w,
        src_h,
        dst_w,
        dst_h,
        top_bar_h,
        zoom.percent(),
    );
    clear_letterbox_bars(
        out,
        dst_w,
        dst_h,
        VideoViewportRect {
            off_x: zvp.vis_x,
            off_y: zvp.vis_y,
            fit_w: zvp.vis_w,
            fit_h: zvp.vis_h,
        },
    );
    if zvp.vis_w == 0 || zvp.vis_h == 0 {
        return;
    }

    let max_sx = src_w - 1;
    let max_sy = src_h - 1;
    let x_step_fp = if zvp.virt_w > 1 && src_w > 1 {
        ((max_sx << 8) + (zvp.virt_w - 1) / 2) / (zvp.virt_w - 1)
    } else {
        0
    };
    let y_step_fp = if zvp.virt_h > 1 && src_h > 1 {
        ((max_sy << 8) + (zvp.virt_h - 1) / 2) / (zvp.virt_h - 1)
    } else {
        0
    };

    for dy in 0..zvp.vis_h {
        let dst_y = zvp.vis_y + dy;
        let vy = (dst_y as i32 - zvp.virt_off_y).clamp(0, (zvp.virt_h - 1) as i32) as usize;
        let fy = (vy * y_step_fp).min(max_sy << 8);
        let y0 = fy >> 8;
        let y1 = (y0 + 1).min(max_sy);
        let wy1 = (fy & 0xFF) as u32;
        let wy0 = 256 - wy1;
        let row0 = &src[y0 * src_w * 4..(y0 + 1) * src_w * 4];
        let row1 = &src[y1 * src_w * 4..(y1 + 1) * src_w * 4];
        let dst_row = &mut out[dst_y * dst_w * 4..(dst_y + 1) * dst_w * 4];

        for dx in 0..zvp.vis_w {
            let dst_x = zvp.vis_x + dx;
            let vx = (dst_x as i32 - zvp.virt_off_x).clamp(0, (zvp.virt_w - 1) as i32) as usize;
            let fx = (vx * x_step_fp).min(max_sx << 8);
            let x0 = fx >> 8;
            let x1 = (x0 + 1).min(max_sx);
            let wx1 = (fx & 0xFF) as u32;
            let wx0 = 256 - wx1;

            let o00 = x0 * 4;
            let o10 = x1 * 4;
            let w00 = wx0 * wy0;
            let w10 = wx1 * wy0;
            let w01 = wx0 * wy1;
            let w11 = wx1 * wy1;

            let doff = dst_x * 4;
            for c in 0..3 {
                let acc = u32::from(row0[o00 + c]) * w00
                    + u32::from(row0[o10 + c]) * w10
                    + u32::from(row1[o00 + c]) * w01
                    + u32::from(row1[o10 + c]) * w11;
                dst_row[doff + c] = ((acc + 32768) >> 16) as u8;
            }
            dst_row[doff + 3] = 0xFF;
        }
    }
}

const SINGLE_GUIDE_FULLSCREEN: &str =
    "TOP-CENTER: BAR | F11: EXIT FULLSCREEN | CTRL+ALT+SHIFT+Q: QUIT";
const SINGLE_GUIDE_WINDOWED: &str = "FULLSCREEN: TOP-CENTER BAR OR F11 TO EXIT";
const MULTI_GUIDE_FULLSCREEN: &str =
    "TOP-CENTER: TABS | CTRL+ALT+SHIFT+1..9: SCREEN | F11: EXIT";
const MULTI_GUIDE_WINDOWED: &str =
    "CLICK TABS OR CTRL+ALT+SHIFT+1..9 TO SWITCH REMOTE SCREEN";

fn guide_pill_width(hint: &str, max_width: usize) -> usize {
    // 5x7 ASCII glyph at scale 1 advances 6px per char; reserve 68px for left/right padding + 38px [OK] button.
    let desired = hint.len() * 6 + 68;
    desired.min(max_width)
}

pub fn wrap_stats_lines(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(1);
    if text.chars().count() <= limit {
        return vec![text.to_string()];
    }
    let push_long_word =
        |word: &str, lines: &mut Vec<String>, current: &mut String, current_chars: &mut usize| {
            let mut rest = word;
            loop {
                match rest.char_indices().nth(limit) {
                    Some((split_at, _)) => {
                        lines.push(rest[..split_at].to_string());
                        rest = &rest[split_at..];
                    }
                    None => {
                        if !rest.is_empty() {
                            current.push_str(rest);
                            *current_chars = rest.chars().count();
                        }
                        break;
                    }
                }
            }
        };
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    for word in text.split_whitespace() {
        let word_chars = word.chars().count();
        if current.is_empty() {
            if word_chars <= limit {
                current.push_str(word);
                current_chars = word_chars;
            } else {
                push_long_word(word, &mut lines, &mut current, &mut current_chars);
            }
        } else if current_chars + 1 + word_chars <= limit {
            current.push(' ');
            current.push_str(word);
            current_chars += 1 + word_chars;
        } else {
            lines.push(std::mem::take(&mut current));
            current_chars = 0;
            if word_chars <= limit {
                current.push_str(word);
                current_chars = word_chars;
            } else {
                push_long_word(word, &mut lines, &mut current, &mut current_chars);
            }
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Computes the top Y offset below any visible top bar / guide banner so the stats HUD never overlaps them.
pub fn stats_banner_top_offset(
    width: usize,
    height: usize,
    fullscreen: bool,
    show_bar: bool,
    show_guide: bool,
    displays: &[crate::ipc::DisplayTabInfo],
    pending_display: Option<i32>,
) -> usize {
    if let Some(layout) =
        compute_multi_display_bar_layout(width, height, fullscreen, show_guide, displays, pending_display)
    {
        let mut bottom = if layout.docked || show_bar {
            layout.bar.y + layout.bar.h
        } else {
            0
        };
        if show_guide {
            if let Some(g) = layout.guide {
                bottom = bottom.max(g.y + g.h);
            }
        }
        return bottom;
    }
    if show_bar || show_guide {
        if let Some(layout) = compute_floating_bar_layout(width, height, fullscreen, show_guide) {
            let mut bottom = if show_bar {
                layout.bar.y + layout.bar.h
            } else {
                0
            };
            if show_guide {
                if let Some(g) = layout.guide {
                    bottom = bottom.max(g.y + g.h);
                }
            }
            return bottom;
        }
    }
    0
}

/// Draws a dark translucent banner in the top-left corner of a BGRX32 buffer for the stats HUD.
pub fn draw_stats_banner(buf: &mut [u8], width: usize, height: usize, text: &str) {
    draw_stats_banner_with_top_offset(buf, width, height, text, 0);
}

/// Draws the stats HUD banner shifted below `top_offset` so docked tabs / guide banners never overlap.
/// Automatically scales down and wraps onto multiple lines in narrow windows so text never clips off the right edge.
pub fn draw_stats_banner_with_top_offset(
    buf: &mut [u8],
    width: usize,
    height: usize,
    text: &str,
    top_offset: usize,
) {
    if width < 64 || height <= top_offset + 24 {
        return;
    }
    let ox = 12usize;
    let oy = top_offset + 12;
    let max_box_w = width.saturating_sub(ox * 2);
    if max_box_w < 32 {
        return;
    }

    let fits_scale2 = text.len() * 12 + 16 <= max_box_w;
    let scale = if fits_scale2 { 2usize } else { 1usize };
    let pad = if scale == 2 { 8usize } else { 6usize };
    let char_w = 6 * scale;
    let char_h = 8 * scale;
    let line_gap = if scale == 2 { 4usize } else { 3usize };
    let max_chars = max_box_w.saturating_sub(pad * 2) / char_w;
    let lines = wrap_stats_lines(text, max_chars.max(1));
    let longest_chars = lines.iter().map(|l| l.len()).max().unwrap_or(0);
    let box_w = (longest_chars * char_w + pad * 2).min(max_box_w);
    let total_text_h = lines.len() * char_h + lines.len().saturating_sub(1) * line_gap;
    let box_h = (total_text_h + pad * 2).min(height.saturating_sub(oy + 8));

    // Darken background box (alpha blend 75% dark slate)
    for y in oy..(oy + box_h).min(height) {
        for x in ox..(ox + box_w).min(width) {
            let idx = (y * width + x) * 4;
            buf[idx] = (buf[idx] >> 2).saturating_add(16);
            buf[idx + 1] = (buf[idx + 1] >> 2).saturating_add(12);
            buf[idx + 2] = (buf[idx + 2] >> 2).saturating_add(10);
        }
    }

    // Draw crisp 5x7 ASCII glyphs line by line
    for (line_idx, line) in lines.iter().enumerate() {
        let cy = oy + pad + line_idx * (char_h + line_gap);
        if cy + 7 * scale > oy + box_h {
            break;
        }
        let mut cx = ox + pad;
        for ch in line.chars() {
            if cx + 5 * scale > ox + box_w {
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
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x04],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        '#' => [0x0A, 0x1F, 0x0A, 0x0A, 0x1F, 0x0A, 0x00],
        '%' => [0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        _ => [0x00; 7],
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FloatingBarAction {
    SelectDisplay(i32),
    ToggleFullscreen,
    CycleZoom,
    ToggleHud,
    Disconnect,
    DismissGuide,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OverlayRect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl OverlayRect {
    pub fn contains(&self, px: i32, py: i32) -> bool {
        if px < 0 || py < 0 {
            return false;
        }
        let x = px as usize;
        let y = py as usize;
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FloatingBarLayout {
    pub bar: OverlayRect,
    pub fullscreen_btn: OverlayRect,
    pub zoom_btn: OverlayRect,
    pub hud_btn: OverlayRect,
    pub disconnect_btn: OverlayRect,
    pub guide: Option<OverlayRect>,
    pub dismiss_btn: Option<OverlayRect>,
}

pub fn compute_floating_bar_layout(
    width: usize,
    height: usize,
    fullscreen: bool,
    show_guide: bool,
) -> Option<FloatingBarLayout> {
    if width < 320 || height < 120 {
        return None;
    }
    let bar_w = 400usize.min(width.saturating_sub(16));
    let bar_h = 34usize;
    let bar_x = (width - bar_w) / 2;
    let bar_y = 8usize;
    let bar = OverlayRect {
        x: bar_x,
        y: bar_y,
        w: bar_w,
        h: bar_h,
    };

    let pad = 6usize;
    let gap = 6usize;
    let btn_h = bar_h.saturating_sub(pad * 2);
    let inner_w = bar_w.saturating_sub(pad * 2 + gap * 3);
    let fs_w = (inner_w * 38) / 100;
    let zoom_w = (inner_w * 18) / 100;
    let hud_w = (inner_w * 16) / 100;
    let disc_w = inner_w.saturating_sub(fs_w + zoom_w + hud_w);

    let fullscreen_btn = OverlayRect {
        x: bar_x + pad,
        y: bar_y + pad,
        w: fs_w,
        h: btn_h,
    };
    let zoom_btn = OverlayRect {
        x: fullscreen_btn.x + fullscreen_btn.w + gap,
        y: bar_y + pad,
        w: zoom_w,
        h: btn_h,
    };
    let hud_btn = OverlayRect {
        x: zoom_btn.x + zoom_btn.w + gap,
        y: bar_y + pad,
        w: hud_w,
        h: btn_h,
    };
    let disconnect_btn = OverlayRect {
        x: hud_btn.x + hud_btn.w + gap,
        y: bar_y + pad,
        w: disc_w,
        h: btn_h,
    };

    let (guide, dismiss_btn) = if show_guide {
        let hint = if fullscreen {
            SINGLE_GUIDE_FULLSCREEN
        } else {
            SINGLE_GUIDE_WINDOWED
        };
        let guide_w = guide_pill_width(hint, width.saturating_sub(16));
        let guide_h = 28usize;
        let guide_x = (width - guide_w) / 2;
        let guide_y = bar_y + bar_h + 6;
        if guide_y + guide_h + 8 <= height {
            let g = OverlayRect {
                x: guide_x,
                y: guide_y,
                w: guide_w,
                h: guide_h,
            };
            let ok_w = 38usize;
            let ok_h = 20usize;
            let d = OverlayRect {
                x: g.x + g.w - ok_w - 6,
                y: g.y + (g.h - ok_h) / 2,
                w: ok_w,
                h: ok_h,
            };
            (Some(g), Some(d))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    Some(FloatingBarLayout {
        bar,
        fullscreen_btn,
        zoom_btn,
        hud_btn,
        disconnect_btn,
        guide,
        dismiss_btn,
    })
}

pub fn is_in_floating_bar_hot_zone(
    width: usize,
    height: usize,
    px: i32,
    py: i32,
    currently_shown: bool,
    fullscreen: bool,
    show_guide: bool,
) -> bool {
    let Some(layout) = compute_floating_bar_layout(width, height, fullscreen, show_guide) else {
        return false;
    };
    if px < 0 || py < 0 {
        return false;
    }
    let x = px as usize;
    let y = py as usize;
    if currently_shown {
        let bar_hit = x >= layout.bar.x.saturating_sub(12)
            && x <= layout.bar.x + layout.bar.w + 12
            && y <= layout.bar.y + layout.bar.h + 12;
        let guide_hit = layout.guide.is_some_and(|g| {
            x >= g.x.saturating_sub(8) && x <= g.x + g.w + 8 && y >= g.y.saturating_sub(8) && y <= g.y + g.h + 8
        });
        bar_hit || guide_hit
    } else {
        x >= layout.bar.x && x <= layout.bar.x + layout.bar.w && y <= 14
    }
}

pub fn is_in_visible_floating_bar_overlay(
    width: usize,
    height: usize,
    px: i32,
    py: i32,
    fullscreen: bool,
    show_bar: bool,
    show_guide: bool,
) -> bool {
    if !show_bar && !show_guide {
        return false;
    }
    let Some(layout) = compute_floating_bar_layout(width, height, fullscreen, show_guide) else {
        return false;
    };
    (show_bar && layout.bar.contains(px, py))
        || (show_guide && layout.guide.is_some_and(|g| g.contains(px, py)))
}

pub fn is_in_visible_multi_display_bar_overlay(
    width: usize,
    height: usize,
    px: i32,
    py: i32,
    fullscreen: bool,
    show_bar: bool,
    show_guide: bool,
    displays: &[crate::ipc::DisplayTabInfo],
    pending_display: Option<i32>,
) -> bool {
    if displays.len() < 2 {
        return is_in_visible_floating_bar_overlay(
            width,
            height,
            px,
            py,
            fullscreen,
            show_bar,
            show_guide,
        );
    }
    let effective_show_bar = if fullscreen { show_bar } else { true };
    if !effective_show_bar && !show_guide {
        return false;
    }
    let Some(layout) = compute_multi_display_bar_layout(
        width,
        height,
        fullscreen,
        show_guide,
        displays,
        pending_display,
    ) else {
        return is_in_visible_floating_bar_overlay(
            width,
            height,
            px,
            py,
            fullscreen,
            show_bar,
            show_guide,
        );
    };
    (effective_show_bar && layout.bar.contains(px, py))
        || (show_guide && layout.guide.is_some_and(|g| g.contains(px, py)))
}

pub fn hit_test_floating_bar(
    width: usize,
    height: usize,
    px: i32,
    py: i32,
    fullscreen: bool,
    show_bar: bool,
    show_guide: bool,
) -> Option<FloatingBarAction> {
    if !show_bar && !show_guide {
        return None;
    }
    let layout = compute_floating_bar_layout(width, height, fullscreen, show_guide)?;
    if show_bar {
        if layout.fullscreen_btn.contains(px, py) {
            return Some(FloatingBarAction::ToggleFullscreen);
        }
        if layout.zoom_btn.contains(px, py) {
            return Some(FloatingBarAction::CycleZoom);
        }
        if layout.hud_btn.contains(px, py) {
            return Some(FloatingBarAction::ToggleHud);
        }
        if layout.disconnect_btn.contains(px, py) {
            return Some(FloatingBarAction::Disconnect);
        }
    }
    if show_guide {
        if let Some(dismiss) = layout.dismiss_btn {
            if dismiss.contains(px, py) {
                return Some(FloatingBarAction::DismissGuide);
            }
        }
    }
    None
}

fn blend_rect_bgrx(
    buf: &mut [u8],
    width: usize,
    height: usize,
    rect: OverlayRect,
    bgr: [u8; 3],
    alpha_num: u16,
    border_bgr: Option<[u8; 3]>,
) {
    let x0 = rect.x.min(width);
    let y0 = rect.y.min(height);
    let x1 = (rect.x + rect.w).min(width);
    let y1 = (rect.y + rect.h).min(height);
    let inv = 256u16.saturating_sub(alpha_num);
    for y in y0..y1 {
        let on_y_edge = y == y0 || y + 1 == y1;
        for x in x0..x1 {
            let idx = (y * width + x) * 4;
            if idx + 3 >= buf.len() {
                continue;
            }
            if let Some(edge) = border_bgr {
                if on_y_edge || x == x0 || x + 1 == x1 {
                    buf[idx] = edge[0];
                    buf[idx + 1] = edge[1];
                    buf[idx + 2] = edge[2];
                    buf[idx + 3] = 0xFF;
                    continue;
                }
            }
            buf[idx] = ((u16::from(buf[idx]) * inv + u16::from(bgr[0]) * alpha_num) >> 8) as u8;
            buf[idx + 1] =
                ((u16::from(buf[idx + 1]) * inv + u16::from(bgr[1]) * alpha_num) >> 8) as u8;
            buf[idx + 2] =
                ((u16::from(buf[idx + 2]) * inv + u16::from(bgr[2]) * alpha_num) >> 8) as u8;
            buf[idx + 3] = 0xFF;
        }
    }
}

fn draw_ascii_text_centered(
    buf: &mut [u8],
    width: usize,
    height: usize,
    rect: OverlayRect,
    text: &str,
    scale: usize,
    bgr: [u8; 3],
) {
    let char_w = 6 * scale;
    let char_h = 7 * scale;
    let max_chars = rect.w.saturating_sub(6) / char_w.max(1);
    let count = text.chars().count().min(max_chars);
    if count == 0 || rect.h < char_h {
        return;
    }
    let total_w = count * char_w - scale;
    let start_x = rect.x + (rect.w.saturating_sub(total_w)) / 2;
    let start_y = rect.y + (rect.h.saturating_sub(char_h)) / 2;
    for (i, ch) in text.chars().take(count).enumerate() {
        let cx = start_x + i * char_w;
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (row_idx, &bits) in glyph.iter().enumerate() {
            for col_idx in 0..5 {
                if (bits & (1 << (4 - col_idx))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + col_idx * scale + sx;
                            let py = start_y + row_idx * scale + sy;
                            if px < width && py < height {
                                let idx = (py * width + px) * 4;
                                if idx + 3 < buf.len() {
                                    buf[idx] = bgr[0];
                                    buf[idx + 1] = bgr[1];
                                    buf[idx + 2] = bgr[2];
                                    buf[idx + 3] = 0xFF;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Draws the top-center floating control bar, optional onboarding/exit guide pill,
/// or subtle top-center grabber handle when collapsed in fullscreen.
#[allow(clippy::too_many_arguments)]
pub fn draw_floating_bar_overlay(
    buf: &mut [u8],
    width: usize,
    height: usize,
    fullscreen: bool,
    show_bar: bool,
    show_guide: bool,
    hovered: Option<FloatingBarAction>,
    zoom_percent: u16,
) {
    if width < 320 || height < 120 {
        return;
    }
    if !show_bar && !show_guide {
        if fullscreen {
            let handle = OverlayRect {
                x: (width.saturating_sub(56)) / 2,
                y: 4,
                w: 56,
                h: 5,
            };
            blend_rect_bgrx(buf, width, height, handle, [0xE2, 0xEC, 0xF4], 150, None);
        }
        return;
    }
    let Some(layout) = compute_floating_bar_layout(width, height, fullscreen, show_guide) else {
        return;
    };
    if show_bar {
        // Mist-Teal glass bar background (#16222B -> BGR [0x2B, 0x22, 0x16])
        blend_rect_bgrx(
            buf,
            width,
            height,
            layout.bar,
            [0x2B, 0x22, 0x16],
            232,
            Some([0x49, 0x41, 0x37]),
        );

        let fs_hovered = hovered == Some(FloatingBarAction::ToggleFullscreen);
        let (fs_bg, fs_fg, fs_label) = if fullscreen {
            let bg = if fs_hovered {
                [0xE2, 0xD8, 0xA8]
            } else {
                [0xD0, 0xC5, 0x8E] // Glacier accent #8EC5D0
            };
            (bg, [0x22, 0x1C, 0x0F], "EXIT FULLSCREEN")
        } else {
            let bg = if fs_hovered {
                [0x56, 0x4A, 0x3C]
            } else {
                [0x3E, 0x33, 0x27]
            };
            (bg, [0xF9, 0xF5, 0xF1], "FULLSCREEN")
        };
        blend_rect_bgrx(buf, width, height, layout.fullscreen_btn, fs_bg, 244, None);
        draw_ascii_text_centered(buf, width, height, layout.fullscreen_btn, fs_label, 1, fs_fg);

        let zoom = ViewportZoom::from_percent(zoom_percent);
        let zoom_hovered = hovered == Some(FloatingBarAction::CycleZoom);
        let (zoom_bg, zoom_fg) = if zoom.is_zoomed() {
            let bg = if zoom_hovered {
                [0xE2, 0xD8, 0xA8]
            } else {
                [0xD0, 0xC5, 0x8E]
            };
            (bg, [0x22, 0x1C, 0x0F])
        } else if zoom_hovered {
            ([0x56, 0x4A, 0x3C], [0xF9, 0xF5, 0xF1])
        } else {
            ([0x3E, 0x33, 0x27], [0xF9, 0xF5, 0xF1])
        };
        blend_rect_bgrx(buf, width, height, layout.zoom_btn, zoom_bg, 242, None);
        draw_ascii_text_centered(buf, width, height, layout.zoom_btn, zoom.label(), 1, zoom_fg);

        let hud_bg = if hovered == Some(FloatingBarAction::ToggleHud) {
            [0x56, 0x4A, 0x3C]
        } else {
            [0x3E, 0x33, 0x27]
        };
        blend_rect_bgrx(buf, width, height, layout.hud_btn, hud_bg, 240, None);
        draw_ascii_text_centered(
            buf,
            width,
            height,
            layout.hud_btn,
            "HUD",
            1,
            [0xF9, 0xF5, 0xF1],
        );

        let disc_hovered = hovered == Some(FloatingBarAction::Disconnect);
        let (disc_bg, disc_fg) = if disc_hovered {
            ([0x61, 0x69, 0xFF], [0x14, 0x15, 0x17])
        } else {
            ([0x36, 0x2E, 0x39], [0x71, 0x71, 0xF8])
        };
        blend_rect_bgrx(
            buf,
            width,
            height,
            layout.disconnect_btn,
            disc_bg,
            242,
            Some([0x41, 0x3A, 0x5A]),
        );
        draw_ascii_text_centered(
            buf,
            width,
            height,
            layout.disconnect_btn,
            "DISCONNECT",
            1,
            disc_fg,
        );
    }

    if show_guide {
        if let (Some(guide), Some(dismiss)) = (layout.guide, layout.dismiss_btn) {
            blend_rect_bgrx(
                buf,
                width,
                height,
                guide,
                [0x1B, 0x15, 0x0E],
                234,
                Some([0x49, 0x41, 0x37]),
            );
            let text_rect = OverlayRect {
                x: guide.x + 8,
                y: guide.y,
                w: dismiss.x.saturating_sub(guide.x + 12),
                h: guide.h,
            };
            let hint = if fullscreen {
                SINGLE_GUIDE_FULLSCREEN
            } else {
                SINGLE_GUIDE_WINDOWED
            };
            draw_ascii_text_centered(buf, width, height, text_rect, hint, 1, [0xE8, 0xF2, 0xF8]);

            let ok_bg = if hovered == Some(FloatingBarAction::DismissGuide) {
                [0xD0, 0xC5, 0x8E]
            } else {
                [0x46, 0x3A, 0x2E]
            };
            let ok_fg = if hovered == Some(FloatingBarAction::DismissGuide) {
                [0x22, 0x1C, 0x0F]
            } else {
                [0xF9, 0xF5, 0xF1]
            };
            blend_rect_bgrx(buf, width, height, dismiss, ok_bg, 245, None);
            draw_ascii_text_centered(buf, width, height, dismiss, "OK", 1, ok_fg);
        }
    }
}

/// Draws a bottom-center Mist-Teal floating toast pill (e.g. HUD / mouse-lock / view-only feedback).
pub fn draw_toast_pill(buf: &mut [u8], width: usize, height: usize, text: &str) {
    if width < 240 || height < 120 || text.is_empty() {
        return;
    }
    let text_w = text.chars().count() * 6 + 24;
    let pill_w = text_w.min(width.saturating_sub(24)).max(120);
    let pill_h = 28usize;
    let pill = OverlayRect {
        x: (width - pill_w) / 2,
        y: height.saturating_sub(pill_h + 22),
        w: pill_w,
        h: pill_h,
    };
    blend_rect_bgrx(
        buf,
        width,
        height,
        pill,
        [0x2B, 0x22, 0x16],
        236,
        Some([0xD0, 0xC5, 0x8E]),
    );
    draw_ascii_text_centered(buf, width, height, pill, text, 1, [0xF9, 0xF5, 0xF1]);
}

#[derive(Clone, Debug)]
pub struct MultiDisplayTabSlot {
    pub display_index: i32,
    pub rect: OverlayRect,
    pub label: String,
    pub active: bool,
    pub primary: bool,
    pub pending: bool,
}

#[derive(Clone, Debug)]
pub struct MultiDisplayBarLayout {
    pub docked: bool,
    pub bar: OverlayRect,
    pub capsule_track: Option<OverlayRect>,
    pub tabs: Vec<MultiDisplayTabSlot>,
    pub fullscreen_btn: OverlayRect,
    pub zoom_btn: OverlayRect,
    pub hud_btn: OverlayRect,
    pub disconnect_btn: OverlayRect,
    pub guide: Option<OverlayRect>,
    pub dismiss_btn: Option<OverlayRect>,
}

fn format_display_tab_label(
    slot_num: usize,
    tab: &crate::ipc::DisplayTabInfo,
    tier: u8,
) -> String {
    let star = if tab.primary { "*" } else { "" };
    match tier {
        0 => {
            if let (Some(w), Some(h)) = (tab.width, tab.height) {
                format!("SCREEN {slot_num}{star} {w}X{h}")
            } else if tab.is_virtual {
                format!("SCREEN {slot_num}{star} VIRT")
            } else {
                format!("SCREEN {slot_num}{star}")
            }
        }
        1 => format!("SCREEN {slot_num}{star}"),
        _ => format!("{slot_num}{star}"),
    }
}

pub fn compute_multi_display_bar_layout(
    width: usize,
    height: usize,
    fullscreen: bool,
    show_guide: bool,
    displays: &[crate::ipc::DisplayTabInfo],
    pending_display: Option<i32>,
) -> Option<MultiDisplayBarLayout> {
    if width < 320 || height < 120 || displays.len() < 2 {
        return None;
    }
    let visible_count = displays.len().min(9);
    if !fullscreen {
        let bar = OverlayRect {
            x: 0,
            y: 0,
            w: width,
            h: DOCKED_TOP_BAR_HEIGHT,
        };
        let right_pad = 8usize;
        let btn_gap = 6usize;
        let btn_h = 24usize;
        let btn_y = (DOCKED_TOP_BAR_HEIGHT - btn_h) / 2;
        let disc_w = if width >= 620 { 84usize } else { 62usize };
        let hud_w = if width >= 620 { 44usize } else { 36usize };
        let zoom_w = if width >= 620 { 48usize } else { 38usize };
        let fs_w = if width >= 620 { 84usize } else { 52usize };
        let disconnect_btn = OverlayRect {
            x: width.saturating_sub(right_pad + disc_w),
            y: btn_y,
            w: disc_w,
            h: btn_h,
        };
        let hud_btn = OverlayRect {
            x: disconnect_btn.x.saturating_sub(btn_gap + hud_w),
            y: btn_y,
            w: hud_w,
            h: btn_h,
        };
        let zoom_btn = OverlayRect {
            x: hud_btn.x.saturating_sub(btn_gap + zoom_w),
            y: btn_y,
            w: zoom_w,
            h: btn_h,
        };
        let fullscreen_btn = OverlayRect {
            x: zoom_btn.x.saturating_sub(btn_gap + fs_w),
            y: btn_y,
            w: fs_w,
            h: btn_h,
        };

        let brand_w = if width >= 720 { 92usize } else { 14usize };
        let tabs_end = fullscreen_btn.x.saturating_sub(10);
        let tab_gap = 2usize;
        let total_gaps = visible_count.saturating_sub(1).saturating_mul(tab_gap);
        let avail_tabs_w = tabs_end
            .saturating_sub(brand_w)
            .saturating_sub(total_gaps);
        let per_tab = avail_tabs_w / visible_count.max(1);
        if per_tab < 28 {
            return None;
        }
        let tier = if per_tab >= 156 {
            0
        } else if per_tab >= 92 {
            1
        } else {
            2
        };
        let tab_w = per_tab.min(if tier == 0 { 184 } else if tier == 1 { 122 } else { 56 });
        let mut tabs = Vec::with_capacity(visible_count);
        for (idx, d) in displays.iter().take(visible_count).enumerate() {
            let tx = brand_w + idx * (tab_w + tab_gap);
            if tx + tab_w > tabs_end {
                break;
            }
            let is_pending = pending_display == Some(d.index);
            let is_active = if let Some(p) = pending_display {
                p == d.index
            } else {
                d.current
            };
            tabs.push(MultiDisplayTabSlot {
                display_index: d.index,
                rect: OverlayRect {
                    x: tx,
                    y: 5,
                    w: tab_w,
                    h: DOCKED_TOP_BAR_HEIGHT - 5,
                },
                label: format_display_tab_label(idx + 1, d, tier),
                active: is_active,
                primary: d.primary,
                pending: is_pending,
            });
        }
        let (guide, dismiss_btn) = if show_guide && height >= DOCKED_TOP_BAR_HEIGHT + 44 {
            let gw = guide_pill_width(MULTI_GUIDE_WINDOWED, width.saturating_sub(16));
            let gh = 28usize;
            let gx = (width - gw) / 2;
            let gy = DOCKED_TOP_BAR_HEIGHT + 8;
            let d = OverlayRect {
                x: gx + gw - 44,
                y: gy + 4,
                w: 38,
                h: 20,
            };
            (
                Some(OverlayRect {
                    x: gx,
                    y: gy,
                    w: gw,
                    h: gh,
                }),
                Some(d),
            )
        } else {
            (None, None)
        };
        return Some(MultiDisplayBarLayout {
            docked: true,
            bar,
            capsule_track: None,
            tabs,
            fullscreen_btn,
            zoom_btn,
            hud_btn,
            disconnect_btn,
            guide,
            dismiss_btn,
        });
    }

    // Fullscreen: widened Mist-Teal glass floating bar with UU-style segmented display capsule
    let tier = if width >= 860 && visible_count <= 3 { 1 } else { 2 };
    let chip_w = if tier == 1 { 78usize } else { 36usize };
    let track_pad = 3usize;
    let chip_gap = 3usize;
    let track_w = track_pad * 2 + visible_count * chip_w + visible_count.saturating_sub(1) * chip_gap;
    let controls_w = 330usize;
    let pad = 6usize;
    let gap = 6usize;
    let bar_w = (pad * 2 + track_w + gap + controls_w).min(width.saturating_sub(16));
    let bar_h = 36usize;
    let bar_x = (width - bar_w) / 2;
    let bar_y = 8usize;
    let bar = OverlayRect {
        x: bar_x,
        y: bar_y,
        w: bar_w,
        h: bar_h,
    };
    let actual_track_w = track_w.min(bar_w.saturating_sub(pad * 2 + 180));
    let track = OverlayRect {
        x: bar_x + pad,
        y: bar_y + 5,
        w: actual_track_w,
        h: bar_h - 10,
    };
    let actual_chip_w = actual_track_w
        .saturating_sub(track_pad * 2 + visible_count.saturating_sub(1) * chip_gap)
        / visible_count.max(1);
    let mut tabs = Vec::with_capacity(visible_count);
    for (idx, d) in displays.iter().take(visible_count).enumerate() {
        let cx = track.x + track_pad + idx * (actual_chip_w + chip_gap);
        let is_pending = pending_display == Some(d.index);
        let is_active = if let Some(p) = pending_display {
            p == d.index
        } else {
            d.current
        };
        tabs.push(MultiDisplayTabSlot {
            display_index: d.index,
            rect: OverlayRect {
                x: cx,
                y: track.y + 2,
                w: actual_chip_w,
                h: track.h.saturating_sub(4),
            },
            label: format_display_tab_label(idx + 1, d, tier),
            active: is_active,
            primary: d.primary,
            pending: is_pending,
        });
    }
    let btn_y = bar_y + pad;
    let btn_h = bar_h - pad * 2;
    let rem_x = track.x + track.w + gap;
    let rem_w = (bar_x + bar_w - pad).saturating_sub(rem_x);
    let inner_rem = rem_w.saturating_sub(gap * 3);
    let fs_w = (inner_rem * 36) / 100;
    let zoom_w = (inner_rem * 18) / 100;
    let hud_w = (inner_rem * 16) / 100;
    let disc_w = inner_rem.saturating_sub(fs_w + zoom_w + hud_w);
    let fullscreen_btn = OverlayRect {
        x: rem_x,
        y: btn_y,
        w: fs_w,
        h: btn_h,
    };
    let zoom_btn = OverlayRect {
        x: fullscreen_btn.x + fullscreen_btn.w + gap,
        y: btn_y,
        w: zoom_w,
        h: btn_h,
    };
    let hud_btn = OverlayRect {
        x: zoom_btn.x + zoom_btn.w + gap,
        y: btn_y,
        w: hud_w,
        h: btn_h,
    };
    let disconnect_btn = OverlayRect {
        x: hud_btn.x + hud_btn.w + gap,
        y: btn_y,
        w: disc_w,
        h: btn_h,
    };
    let (guide, dismiss_btn) = if show_guide && bar_y + bar_h + 42 <= height {
        let gw = guide_pill_width(MULTI_GUIDE_FULLSCREEN, width.saturating_sub(16));
        let gh = 28usize;
        let gx = (width - gw) / 2;
        let gy = bar_y + bar_h + 6;
        let d = OverlayRect {
            x: gx + gw - 44,
            y: gy + 4,
            w: 38,
            h: 20,
        };
        (
            Some(OverlayRect {
                x: gx,
                y: gy,
                w: gw,
                h: gh,
            }),
            Some(d),
        )
    } else {
        (None, None)
    };
    Some(MultiDisplayBarLayout {
        docked: false,
        bar,
        capsule_track: Some(track),
        tabs,
        fullscreen_btn,
        zoom_btn,
        hud_btn,
        disconnect_btn,
        guide,
        dismiss_btn,
    })
}

pub fn is_in_multi_display_bar_hot_zone(
    width: usize,
    height: usize,
    px: i32,
    py: i32,
    currently_shown: bool,
    fullscreen: bool,
    show_guide: bool,
    displays: &[crate::ipc::DisplayTabInfo],
) -> bool {
    if displays.len() < 2 {
        return is_in_floating_bar_hot_zone(
            width,
            height,
            px,
            py,
            currently_shown,
            fullscreen,
            show_guide,
        );
    }
    if px < 0 || py < 0 {
        return false;
    }
    let Some(layout) =
        compute_multi_display_bar_layout(width, height, fullscreen, show_guide, displays, None)
    else {
        return is_in_floating_bar_hot_zone(
            width,
            height,
            px,
            py,
            currently_shown,
            fullscreen,
            show_guide,
        );
    };
    if !fullscreen {
        let y = py as usize;
        if y < DOCKED_TOP_BAR_HEIGHT {
            return true;
        }
        if show_guide {
            if let Some(g) = layout.guide {
                return g.contains(px, py);
            }
        }
        return false;
    }
    let x = px as usize;
    let y = py as usize;
    if currently_shown {
        let bar_hit = x >= layout.bar.x.saturating_sub(12)
            && x <= layout.bar.x + layout.bar.w + 12
            && y <= layout.bar.y + layout.bar.h + 12;
        let guide_hit = layout.guide.is_some_and(|g| g.contains(px, py));
        bar_hit || guide_hit
    } else {
        x >= layout.bar.x && x <= layout.bar.x + layout.bar.w && y <= 14
    }
}

pub fn hit_test_multi_display_bar(
    width: usize,
    height: usize,
    px: i32,
    py: i32,
    fullscreen: bool,
    show_bar: bool,
    show_guide: bool,
    displays: &[crate::ipc::DisplayTabInfo],
    pending_display: Option<i32>,
) -> Option<FloatingBarAction> {
    if displays.len() < 2 {
        return hit_test_floating_bar(width, height, px, py, fullscreen, show_bar, show_guide);
    }
    let effective_show_bar = if fullscreen { show_bar } else { true };
    if !effective_show_bar && !show_guide {
        return None;
    }
    let Some(layout) = compute_multi_display_bar_layout(
        width,
        height,
        fullscreen,
        show_guide,
        displays,
        pending_display,
    ) else {
        return hit_test_floating_bar(width, height, px, py, fullscreen, show_bar, show_guide);
    };
    if effective_show_bar {
        for tab in &layout.tabs {
            if tab.rect.contains(px, py) {
                return Some(FloatingBarAction::SelectDisplay(tab.display_index));
            }
        }
        if layout.fullscreen_btn.contains(px, py) {
            return Some(FloatingBarAction::ToggleFullscreen);
        }
        if layout.zoom_btn.contains(px, py) {
            return Some(FloatingBarAction::CycleZoom);
        }
        if layout.hud_btn.contains(px, py) {
            return Some(FloatingBarAction::ToggleHud);
        }
        if layout.disconnect_btn.contains(px, py) {
            return Some(FloatingBarAction::Disconnect);
        }
    }
    if show_guide {
        if let Some(dismiss) = layout.dismiss_btn {
            if dismiss.contains(px, py) {
                return Some(FloatingBarAction::DismissGuide);
            }
        }
    }
    None
}

fn draw_mini_monitor_icon(
    buf: &mut [u8],
    width: usize,
    height: usize,
    ox: usize,
    oy: usize,
    frame_bgr: [u8; 3],
    core_bgr: Option<[u8; 3]>,
) {
    // Crisp 10x8 mini monitor outline + 4px stand base
    let put = |buf: &mut [u8], x: usize, y: usize, bgr: [u8; 3]| {
        if x < width && y < height {
            let idx = (y * width + x) * 4;
            if idx + 3 < buf.len() {
                buf[idx] = bgr[0];
                buf[idx + 1] = bgr[1];
                buf[idx + 2] = bgr[2];
                buf[idx + 3] = 0xFF;
            }
        }
    };
    for dx in 1..9 {
        put(buf, ox + dx, oy, frame_bgr);
        put(buf, ox + dx, oy + 6, frame_bgr);
    }
    for dy in 1..6 {
        put(buf, ox, oy + dy, frame_bgr);
        put(buf, ox + 9, oy + dy, frame_bgr);
    }
    put(buf, ox + 4, oy + 7, frame_bgr);
    put(buf, ox + 5, oy + 7, frame_bgr);
    for dx in 3..7 {
        put(buf, ox + dx, oy + 8, frame_bgr);
    }
    if let Some(core) = core_bgr {
        for dy in 2..5 {
            for dx in 3..7 {
                put(buf, ox + dx, oy + dy, core);
            }
        }
    }
}

/// Renders the Windows Terminal / UU Remote multi-display tab bar (docked in windowed mode,
/// Mist-Teal segmented capsule in fullscreen mode), falling back to single-display floating bar
/// when `displays.len() < 2`.
#[allow(clippy::too_many_arguments)]
pub fn draw_multi_display_bar_overlay(
    buf: &mut [u8],
    width: usize,
    height: usize,
    fullscreen: bool,
    show_bar: bool,
    show_guide: bool,
    hovered: Option<FloatingBarAction>,
    displays: &[crate::ipc::DisplayTabInfo],
    pending_display: Option<i32>,
    zoom_percent: u16,
) {
    if displays.len() < 2 {
        draw_floating_bar_overlay(
            buf,
            width,
            height,
            fullscreen,
            show_bar,
            show_guide,
            hovered,
            zoom_percent,
        );
        return;
    }
    let effective_show_bar = if fullscreen { show_bar } else { true };
    if !effective_show_bar && !show_guide {
        if fullscreen {
            let handle = OverlayRect {
                x: (width.saturating_sub(56)) / 2,
                y: 4,
                w: 56,
                h: 5,
            };
            blend_rect_bgrx(buf, width, height, handle, [0xE2, 0xEC, 0xF4], 150, None);
        }
        return;
    }
    let Some(layout) = compute_multi_display_bar_layout(
        width,
        height,
        fullscreen,
        show_guide,
        displays,
        pending_display,
    ) else {
        draw_floating_bar_overlay(
            buf,
            width,
            height,
            fullscreen,
            show_bar,
            show_guide,
            hovered,
            zoom_percent,
        );
        return;
    };

    if effective_show_bar {
        if layout.docked {
            // Windowed Matte Dark title strip (#101113 -> BGR [0x13, 0x11, 0x10]) + bottom hairline (#2E3138)
            blend_rect_bgrx(buf, width, height, layout.bar, [0x13, 0x11, 0x10], 256, None);
            let hairline = OverlayRect {
                x: 0,
                y: layout.bar.h.saturating_sub(1),
                w: width,
                h: 1,
            };
            blend_rect_bgrx(buf, width, height, hairline, [0x38, 0x31, 0x2E], 256, None);

            if width >= 720 {
                // Emerald live status dot (#30D158 -> BGR [0x58, 0xD1, 0x30]) + PIULINK brand
                let dot_rect = OverlayRect {
                    x: 12,
                    y: (DOCKED_TOP_BAR_HEIGHT - 4) / 2,
                    w: 4,
                    h: 4,
                };
                blend_rect_bgrx(buf, width, height, dot_rect, [0x58, 0xD1, 0x30], 256, None);
                draw_ascii_text_centered(
                    buf,
                    width,
                    height,
                    OverlayRect {
                        x: 20,
                        y: 0,
                        w: 64,
                        h: DOCKED_TOP_BAR_HEIGHT,
                    },
                    "PIULINK",
                    1,
                    [0xF6, 0xF4, 0xF4],
                );
            }

            for (i, tab) in layout.tabs.iter().enumerate() {
                let is_hovered =
                    hovered == Some(FloatingBarAction::SelectDisplay(tab.display_index));
                if tab.active {
                    // Connected Windows Terminal leaf tab (#22272E -> BGR [0x2E, 0x27, 0x22])
                    let border = if tab.pending {
                        Some([0xD0, 0xC5, 0x8E])
                    } else {
                        Some([0x3F, 0x37, 0x30])
                    };
                    blend_rect_bgrx(
                        buf,
                        width,
                        height,
                        tab.rect,
                        [0x2E, 0x27, 0x22],
                        256,
                        border,
                    );
                    // Erase bottom 1px border so active leaf merges seamlessly with viewport
                    // and draw 2px Glacier accent light bar (#8EC5D0 -> BGR [0xD0, 0xC5, 0x8E])
                    let accent = OverlayRect {
                        x: tab.rect.x + 1,
                        y: tab.rect.y + tab.rect.h.saturating_sub(2),
                        w: tab.rect.w.saturating_sub(2),
                        h: 2,
                    };
                    blend_rect_bgrx(buf, width, height, accent, [0xD0, 0xC5, 0x8E], 256, None);
                } else if is_hovered {
                    let hover_rect = OverlayRect {
                        x: tab.rect.x,
                        y: tab.rect.y + 2,
                        w: tab.rect.w,
                        h: tab.rect.h.saturating_sub(5),
                    };
                    blend_rect_bgrx(
                        buf,
                        width,
                        height,
                        hover_rect,
                        [0x29, 0x22, 0x1D],
                        256,
                        None,
                    );
                } else if i + 1 < layout.tabs.len() && !layout.tabs[i + 1].active {
                    // 1px x 14px breathing divider (#2E3138) between adjacent inactive tabs
                    let div = OverlayRect {
                        x: tab.rect.x + tab.rect.w,
                        y: tab.rect.y + (tab.rect.h.saturating_sub(14)) / 2,
                        w: 1,
                        h: 14,
                    };
                    blend_rect_bgrx(buf, width, height, div, [0x38, 0x31, 0x2E], 256, None);
                }

                let fg = if tab.active {
                    [0xF6, 0xF4, 0xF4]
                } else if is_hovered {
                    [0xF2, 0xEC, 0xE6]
                } else {
                    [0xA7, 0x9F, 0x9E]
                };
                if tab.rect.w >= 72 {
                    let icon_x = tab.rect.x + 9;
                    let icon_y = tab.rect.y + (tab.rect.h.saturating_sub(9)) / 2;
                    let core = if tab.active {
                        Some([0xD0, 0xC5, 0x8E])
                    } else if tab.primary {
                        Some([0x58, 0xD1, 0x30])
                    } else {
                        None
                    };
                    draw_mini_monitor_icon(buf, width, height, icon_x, icon_y, fg, core);
                    let label_rect = OverlayRect {
                        x: tab.rect.x + 22,
                        y: tab.rect.y,
                        w: tab.rect.w.saturating_sub(26),
                        h: tab.rect.h,
                    };
                    draw_ascii_text_centered(buf, width, height, label_rect, &tab.label, 1, fg);
                } else {
                    draw_ascii_text_centered(buf, width, height, tab.rect, &tab.label, 1, fg);
                }
            }
        } else {
            // Fullscreen Mist-Teal glass floating bar + UU segmented display capsule
            blend_rect_bgrx(
                buf,
                width,
                height,
                layout.bar,
                [0x2B, 0x22, 0x16],
                234,
                Some([0x49, 0x41, 0x37]),
            );
            if let Some(track) = layout.capsule_track {
                blend_rect_bgrx(
                    buf,
                    width,
                    height,
                    track,
                    [0x20, 0x18, 0x10],
                    245,
                    Some([0x3E, 0x34, 0x28]),
                );
            }
            for tab in &layout.tabs {
                let is_hovered =
                    hovered == Some(FloatingBarAction::SelectDisplay(tab.display_index));
                let (bg, fg, border) = if tab.active {
                    let b = if tab.pending {
                        Some([0xF6, 0xF4, 0xF4])
                    } else {
                        None
                    };
                    ([0xD0, 0xC5, 0x8E], [0x22, 0x1C, 0x0F], b)
                } else if is_hovered {
                    ([0x46, 0x38, 0x28], [0xF6, 0xF4, 0xF4], None)
                } else {
                    ([0x28, 0x1F, 0x15], [0xC2, 0xB8, 0xAE], None)
                };
                blend_rect_bgrx(buf, width, height, tab.rect, bg, 248, border);
                draw_ascii_text_centered(buf, width, height, tab.rect, &tab.label, 1, fg);
            }
        }

        // Right-side quick controls (Fullscreen / HUD / Disconnect)
        let fs_hovered = hovered == Some(FloatingBarAction::ToggleFullscreen);
        let (fs_bg, fs_fg, fs_label) = if fullscreen {
            let bg = if fs_hovered {
                [0xE2, 0xD8, 0xA8]
            } else {
                [0x4A, 0x3D, 0x2E]
            };
            (
                bg,
                if fs_hovered {
                    [0x22, 0x1C, 0x0F]
                } else {
                    [0xF9, 0xF5, 0xF1]
                },
                "EXIT FS",
            )
        } else {
            let bg = if fs_hovered {
                [0x3E, 0x36, 0x2E]
            } else {
                [0x27, 0x22, 0x1E]
            };
            let lbl = if layout.fullscreen_btn.w >= 72 {
                "FULLSCREEN"
            } else {
                "FS"
            };
            (bg, [0xF6, 0xF4, 0xF4], lbl)
        };
        blend_rect_bgrx(buf, width, height, layout.fullscreen_btn, fs_bg, 246, None);
        draw_ascii_text_centered(buf, width, height, layout.fullscreen_btn, fs_label, 1, fs_fg);

        let zoom = ViewportZoom::from_percent(zoom_percent);
        let zoom_hovered = hovered == Some(FloatingBarAction::CycleZoom);
        let (zoom_bg, zoom_fg) = if zoom.is_zoomed() {
            let bg = if zoom_hovered {
                [0xE2, 0xD8, 0xA8]
            } else {
                [0xD0, 0xC5, 0x8E]
            };
            (bg, [0x22, 0x1C, 0x0F])
        } else if zoom_hovered {
            ([0x3E, 0x36, 0x2E], [0xF6, 0xF4, 0xF4])
        } else {
            ([0x27, 0x22, 0x1E], [0xF6, 0xF4, 0xF4])
        };
        blend_rect_bgrx(buf, width, height, layout.zoom_btn, zoom_bg, 245, None);
        draw_ascii_text_centered(buf, width, height, layout.zoom_btn, zoom.label(), 1, zoom_fg);

        let hud_bg = if hovered == Some(FloatingBarAction::ToggleHud) {
            [0x3E, 0x36, 0x2E]
        } else {
            [0x27, 0x22, 0x1E]
        };
        blend_rect_bgrx(buf, width, height, layout.hud_btn, hud_bg, 244, None);
        draw_ascii_text_centered(
            buf,
            width,
            height,
            layout.hud_btn,
            "HUD",
            1,
            [0xF6, 0xF4, 0xF4],
        );

        let disc_hovered = hovered == Some(FloatingBarAction::Disconnect);
        let (disc_bg, disc_fg) = if disc_hovered {
            ([0x61, 0x69, 0xFF], [0x14, 0x15, 0x17])
        } else {
            ([0x2B, 0x22, 0x32], [0x71, 0x71, 0xF8])
        };
        let disc_lbl = if layout.disconnect_btn.w >= 72 {
            "DISCONNECT"
        } else {
            "LEAVE"
        };
        blend_rect_bgrx(
            buf,
            width,
            height,
            layout.disconnect_btn,
            disc_bg,
            246,
            Some([0x41, 0x3A, 0x5A]),
        );
        draw_ascii_text_centered(buf, width, height, layout.disconnect_btn, disc_lbl, 1, disc_fg);
    }

    if show_guide {
        if let (Some(guide), Some(dismiss)) = (layout.guide, layout.dismiss_btn) {
            blend_rect_bgrx(
                buf,
                width,
                height,
                guide,
                [0x1B, 0x15, 0x0E],
                236,
                Some([0x49, 0x41, 0x37]),
            );
            let text_rect = OverlayRect {
                x: guide.x + 8,
                y: guide.y,
                w: dismiss.x.saturating_sub(guide.x + 12),
                h: guide.h,
            };
            let hint = if fullscreen {
                MULTI_GUIDE_FULLSCREEN
            } else {
                MULTI_GUIDE_WINDOWED
            };
            draw_ascii_text_centered(buf, width, height, text_rect, hint, 1, [0xE8, 0xF2, 0xF8]);
            let ok_hovered = hovered == Some(FloatingBarAction::DismissGuide);
            let (ok_bg, ok_fg) = if ok_hovered {
                ([0xD0, 0xC5, 0x8E], [0x22, 0x1C, 0x0F])
            } else {
                ([0x46, 0x3A, 0x2E], [0xF9, 0xF5, 0xF1])
            };
            blend_rect_bgrx(buf, width, height, dismiss, ok_bg, 245, None);
            draw_ascii_text_centered(buf, width, height, dismiss, "OK", 1, ok_fg);
        }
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
        nv12_to_bgrx(&[235; 16], &[128; 8], 4, 4, 4, 4, false, &mut out);
        assert_eq!(out.len(), 64);
        assert_eq!(&out[0..4], &[255, 255, 255, 255]);

        // Full-range NV12 maps Y=0 -> black, Y=255 -> white, and Y=16 -> dark gray (not clipped to 0).
        nv12_to_bgrx(&[16; 16], &[128; 8], 4, 4, 4, 4, true, &mut out);
        assert_eq!(&out[0..4], &[16, 16, 16, 255]);

        nv12_to_bgrx(&[235; 16], &[128; 8], 4, 4, 4, 4, false, &mut out);
        let mut scaled = vec![0xAA; 8 * 6 * 4];
        scale_bgrx_nearest(&out, 4, 4, 8, 6, &mut scaled);
        assert_eq!(scaled.len(), 8 * 6 * 4);
        // 4x4 (1:1) inside 8x6 (4:3) produces 1px pillarbox bars on left/right.
        assert_eq!(&scaled[0..4], &[0, 0, 0, 0]);
        assert_eq!(&scaled[4..8], &[255, 255, 255, 255]);
    }

    #[test]
    fn converters_reject_out_of_bounds_slices_and_strides_without_panicking() {
        let mut out = vec![1, 2, 3, 4];
        yuv420p_to_bgrx(&[235; 2], &[128], &[128], 2, 1, 1, 2, 2, false, &mut out);
        assert!(out.is_empty());

        out = vec![1, 2, 3, 4];
        nv12_to_bgrx(&[235; 16], &[128; 2], 4, 4, 4, 4, false, &mut out);
        assert!(out.is_empty());

        out = vec![1, 2, 3, 4];
        yuv444p_to_bgrx(&[235; 4], &[128; 4], &[128; 4], 1, 2, 2, 2, 2, true, &mut out);
        assert!(out.is_empty());

        out = vec![1, 2, 3, 4];
        yuv420p10le_to_bgrx(&[0; 4], &[0; 2], &[0; 2], 4, 2, 2, 2, 2, false, &mut out);
        assert!(out.is_empty());

        out = vec![1, 2, 3, 4];
        yuv420p10le_hdr_to_bgrx(&[0; 4], &[0; 2], &[0; 2], 4, 2, 2, 2, 2, &mut out);
        assert!(out.is_empty());

        out = vec![1, 2, 3, 4];
        p010le_to_bgrx(&[0; 4], &[0; 4], 4, 4, 2, 2, false, &mut out);
        assert!(out.is_empty());

        out = vec![1, 2, 3, 4];
        p010le_hdr_to_bgrx(&[0; 4], &[0; 4], 4, 4, 2, 2, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn converts_p010le_sdr_and_hdr_cleanly() {
        // Limited-range white in P010LE (MSB-aligned): Y10 = 940 (235<<2) -> <<6 = 235<<8
        let mut y = Vec::new();
        for _ in 0..4 {
            y.extend_from_slice(&(940u16 << 6).to_le_bytes());
        }
        let mut uv = Vec::new();
        uv.extend_from_slice(&(512u16 << 6).to_le_bytes());
        uv.extend_from_slice(&(512u16 << 6).to_le_bytes());
        let mut out = Vec::new();
        p010le_to_bgrx(&y, &uv, 4, 4, 2, 2, false, &mut out);
        assert_eq!(out.len(), 16);
        assert_eq!(&out[0..4], &[255, 255, 255, 255]);

        let mut hdr_y = Vec::new();
        hdr_y.extend_from_slice(&(64u16 << 6).to_le_bytes());
        hdr_y.extend_from_slice(&(700u16 << 6).to_le_bytes());
        hdr_y.extend_from_slice(&(64u16 << 6).to_le_bytes());
        hdr_y.extend_from_slice(&(700u16 << 6).to_le_bytes());
        p010le_hdr_to_bgrx(&hdr_y, &uv, 4, 4, 2, 2, &mut out);
        assert_eq!(out[0], 0);
        assert!(out[4] > 200);
    }

    #[test]
    fn draws_stats_banner_without_panic() {
        let mut buf = vec![0u8; 320 * 180 * 4];
        draw_stats_banner(&mut buf, 320, 180, "FPS:60 RTT:4MS H264");
        assert!(buf.iter().any(|&b| b > 0));
    }

    #[test]
    fn floating_bar_layout_hit_tests_and_draws_cleanly() {
        let layout = compute_floating_bar_layout(1280, 720, true, true).unwrap();
        let center = |r: OverlayRect| ((r.x + r.w / 2) as i32, (r.y + r.h / 2) as i32);
        let (fx, fy) = center(layout.fullscreen_btn);
        assert_eq!(
            hit_test_floating_bar(1280, 720, fx, fy, true, true, true),
            Some(FloatingBarAction::ToggleFullscreen)
        );
        let (zx, zy) = center(layout.zoom_btn);
        assert_eq!(
            hit_test_floating_bar(1280, 720, zx, zy, true, true, true),
            Some(FloatingBarAction::CycleZoom)
        );
        let (hx, hy) = center(layout.hud_btn);
        assert_eq!(
            hit_test_floating_bar(1280, 720, hx, hy, true, true, true),
            Some(FloatingBarAction::ToggleHud)
        );
        let (dx, dy) = center(layout.disconnect_btn);
        assert_eq!(
            hit_test_floating_bar(1280, 720, dx, dy, true, true, true),
            Some(FloatingBarAction::Disconnect)
        );
        let (ox, oy) = center(layout.dismiss_btn.unwrap());
        assert_eq!(
            hit_test_floating_bar(1280, 720, ox, oy, true, true, true),
            Some(FloatingBarAction::DismissGuide)
        );
        assert_eq!(
            hit_test_floating_bar(1280, 720, ox, oy, true, true, false),
            None
        );

        let mut buf = vec![0u8; 1280 * 720 * 4];
        draw_floating_bar_overlay(
            &mut buf,
            1280,
            720,
            true,
            true,
            true,
            Some(FloatingBarAction::ToggleFullscreen),
            150,
        );
        assert!(buf.iter().any(|&b| b > 0));
    }

    #[test]
    fn normalizes_pointer_with_letterbox_and_pillarbox_offsets() {
        // 16:9 stream (1920x1080) inside 16:10 window (1920x1200) -> 60px top/bottom letterbox
        let letterbox = compute_video_viewport(1920, 1080, 1920, 1200);
        assert_eq!(
            letterbox,
            VideoViewportRect {
                off_x: 0,
                off_y: 60,
                fit_w: 1920,
                fit_h: 1080,
            }
        );
        // Click in top black bar clamps to y=0
        assert_eq!(
            normalize_pointer_to_viewport(960, 10, letterbox),
            (960, 0, 1920, 1080)
        );
        // Click at top-left of rendered video maps to (0, 0)
        assert_eq!(
            normalize_pointer_to_viewport(0, 60, letterbox),
            (0, 0, 1920, 1080)
        );
        // Click at center of window maps to center of video
        assert_eq!(
            normalize_pointer_to_viewport(960, 600, letterbox),
            (960, 540, 1920, 1080)
        );

        // 16:9 stream (1920x1080) inside ultrawide 21:9 window (2560x1080) -> 320px left/right pillarbox
        let pillarbox = compute_video_viewport(1920, 1080, 2560, 1080);
        assert_eq!(
            pillarbox,
            VideoViewportRect {
                off_x: 320,
                off_y: 0,
                fit_w: 1920,
                fit_h: 1080,
            }
        );
        // Click inside left black bar clamps to x=0
        assert_eq!(
            normalize_pointer_to_viewport(100, 540, pillarbox),
            (0, 540, 1920, 1080)
        );
        // Click at right edge of rendered video maps to (1919, 540)
        assert_eq!(
            normalize_pointer_to_viewport(2239, 540, pillarbox),
            (1919, 540, 1920, 1080)
        );
    }

    #[test]
    fn hdr_pq_tonemap_produces_bright_highlight_without_clipping_black() {
        // Dark PQ (Y=64) vs peak/bright PQ (Y=700) in neutral gray (Cb=512, Cr=512)
        let mut y = Vec::new();
        y.extend_from_slice(&64u16.to_le_bytes());
        y.extend_from_slice(&700u16.to_le_bytes());
        y.extend_from_slice(&64u16.to_le_bytes());
        y.extend_from_slice(&700u16.to_le_bytes());
        let u = 512u16.to_le_bytes().to_vec();
        let v = 512u16.to_le_bytes().to_vec();
        let mut out = Vec::new();
        yuv420p10le_hdr_to_bgrx(&y, &u, &v, 4, 2, 2, 2, 2, &mut out);
        assert_eq!(out[0], 0);
        assert!(out[4] > 200, "HDR highlight should tone-map bright, got {}", out[4]);
    }

    #[test]
    fn bilinear_scaler_interpolates_gradients_and_preserves_aspect_letterbox() {
        let mut src = Vec::with_capacity(2 * 2 * 4);
        // (0,0)=0, (1,0)=200, (0,1)=0, (1,1)=200
        for _y in 0..2 {
            src.extend_from_slice(&[0, 0, 0, 255, 200, 200, 200, 255]);
        }
        let mut out = Vec::new();
        scale_bgrx_bilinear(&src, 2, 2, 4, 4, &mut out);
        assert_eq!(out.len(), 4 * 4 * 4);
        // Middle pixels should be smoothly interpolated around ~67 and ~133 rather than hard 0/200 steps
        assert!(out[4] > 40 && out[4] < 90, "expected interpolated left-mid, got {}", out[4]);
        assert!(out[8] > 110 && out[8] < 160, "expected interpolated right-mid, got {}", out[8]);
    }

    #[test]
    fn multi_display_docked_top_bar_offsets_viewport_and_hit_tests_tabs() {
        let displays = vec![
            crate::ipc::DisplayTabInfo {
                index: 0,
                title: "DP-1".into(),
                primary: true,
                current: true,
                is_virtual: false,
                width: Some(2560),
                height: Some(1440),
            },
            crate::ipc::DisplayTabInfo {
                index: 1,
                title: "HDMI-1".into(),
                primary: false,
                current: false,
                is_virtual: false,
                width: Some(1920),
                height: Some(1080),
            },
        ];
        assert_eq!(docked_top_bar_height(false, 1), 0);
        assert_eq!(docked_top_bar_height(false, 2), DOCKED_TOP_BAR_HEIGHT);
        assert_eq!(docked_top_bar_height(true, 2), 0);

        let vp = compute_video_viewport_with_top_bar(1920, 1080, 1920, 1116, DOCKED_TOP_BAR_HEIGHT);
        assert_eq!(
            vp,
            VideoViewportRect {
                off_x: 0,
                off_y: DOCKED_TOP_BAR_HEIGHT,
                fit_w: 1920,
                fit_h: 1080,
            }
        );
        // Top-left pixel of remote desktop sits right below the 36px docked tab bar
        assert_eq!(normalize_pointer_to_viewport(0, 36, vp), (0, 0, 1920, 1080));

        let layout =
            compute_multi_display_bar_layout(1280, 756, false, false, &displays, None).unwrap();
        assert!(layout.docked);
        assert_eq!(layout.tabs.len(), 2);
        let t1_center = (
            (layout.tabs[1].rect.x + layout.tabs[1].rect.w / 2) as i32,
            (layout.tabs[1].rect.y + layout.tabs[1].rect.h / 2) as i32,
        );
        assert_eq!(
            hit_test_multi_display_bar(
                1280, 756, t1_center.0, t1_center.1, false, false, false, &displays, None
            ),
            Some(FloatingBarAction::SelectDisplay(1))
        );

        // Fullscreen segmented capsule hit-test
        let fs_layout =
            compute_multi_display_bar_layout(1280, 720, true, false, &displays, Some(1)).unwrap();
        assert!(!fs_layout.docked);
        assert!(fs_layout.tabs[1].active && fs_layout.tabs[1].pending);
        let fs_t0 = (
            (fs_layout.tabs[0].rect.x + 4) as i32,
            (fs_layout.tabs[0].rect.y + 4) as i32,
        );
        assert_eq!(
            hit_test_multi_display_bar(
                1280, 720, fs_t0.0, fs_t0.1, true, true, false, &displays, Some(1)
            ),
            Some(FloatingBarAction::SelectDisplay(0))
        );

        let mut buf = vec![0u8; 1280 * 756 * 4];
        draw_multi_display_bar_overlay(
            &mut buf,
            1280,
            756,
            false,
            true,
            false,
            Some(FloatingBarAction::SelectDisplay(1)),
            &displays,
            None,
            125,
        );
        assert!(buf[..1280 * DOCKED_TOP_BAR_HEIGHT * 4].iter().any(|&b| b > 0));

        let zoom_center = (
            (layout.zoom_btn.x + layout.zoom_btn.w / 2) as i32,
            (layout.zoom_btn.y + layout.zoom_btn.h / 2) as i32,
        );
        assert_eq!(
            hit_test_multi_display_bar(
                1280, 756, zoom_center.0, zoom_center.1, false, false, false, &displays, None
            ),
            Some(FloatingBarAction::CycleZoom)
        );
    }

    #[test]
    fn narrow_multi_display_bar_falls_back_to_floating_bar_hit_test_and_hot_zone() {
        let displays: Vec<crate::ipc::DisplayTabInfo> = (0..6)
            .map(|i| crate::ipc::DisplayTabInfo {
                index: i,
                title: format!("DP-{i}"),
                primary: i == 0,
                current: i == 0,
                is_virtual: false,
                width: Some(1920),
                height: Some(1080),
            })
            .collect();

        // At width=360 with 6 displays, per_tab < 28 -> multi-display docked layout returns None
        // and draw_multi_display_bar_overlay falls back to draw_floating_bar_overlay.
        assert!(compute_multi_display_bar_layout(360, 400, false, true, &displays, None).is_none());

        let fallback = compute_floating_bar_layout(360, 400, false, true)
            .expect("floating bar layout should fit at 360x400");
        let center = |r: OverlayRect| ((r.x + r.w / 2) as i32, (r.y + r.h / 2) as i32);

        let (fx, fy) = center(fallback.fullscreen_btn);
        assert_eq!(
            hit_test_multi_display_bar(360, 400, fx, fy, false, true, true, &displays, None),
            Some(FloatingBarAction::ToggleFullscreen)
        );
        let (zx, zy) = center(fallback.zoom_btn);
        assert_eq!(
            hit_test_multi_display_bar(360, 400, zx, zy, false, true, true, &displays, None),
            Some(FloatingBarAction::CycleZoom)
        );
        let (hx, hy) = center(fallback.hud_btn);
        assert_eq!(
            hit_test_multi_display_bar(360, 400, hx, hy, false, true, true, &displays, None),
            Some(FloatingBarAction::ToggleHud)
        );
        let (dx, dy) = center(fallback.disconnect_btn);
        assert_eq!(
            hit_test_multi_display_bar(360, 400, dx, dy, false, true, true, &displays, None),
            Some(FloatingBarAction::Disconnect)
        );
        let (ox, oy) = center(fallback.dismiss_btn.unwrap());
        assert_eq!(
            hit_test_multi_display_bar(360, 400, ox, oy, false, true, true, &displays, None),
            Some(FloatingBarAction::DismissGuide)
        );
        // When the fallback floating bar is hidden (show_bar = false), buttons are not hit-tested.
        assert_eq!(
            hit_test_multi_display_bar(360, 400, zx, zy, false, false, false, &displays, None),
            None
        );

        // Hot-zone detection also aligns with floating bar fallback.
        assert_eq!(
            is_in_multi_display_bar_hot_zone(360, 400, zx, zy, true, false, false, &displays),
            is_in_floating_bar_hot_zone(360, 400, zx, zy, true, false, false)
        );
    }

    #[test]
    fn multi_display_guide_fits_full_text_and_narrow_hud_avoids_guide_and_wraps() {
        let displays = vec![
            crate::ipc::DisplayTabInfo {
                index: 0,
                title: "Display 1".into(),
                primary: true,
                current: true,
                is_virtual: false,
                width: Some(2560),
                height: Some(1600),
            },
            crate::ipc::DisplayTabInfo {
                index: 1,
                title: "Display 2".into(),
                primary: false,
                current: false,
                is_virtual: false,
                width: Some(1920),
                height: Some(1080),
            },
        ];

        // N3: Multi-display docked & fullscreen guide banners must fit the full ASCII hint without clipping.
        let docked = compute_multi_display_bar_layout(1920, 1080, false, true, &displays, None)
            .expect("docked layout");
        let g = docked.guide.unwrap();
        let d = docked.dismiss_btn.unwrap();
        let text_w = d.x.saturating_sub(g.x + 12);
        assert!(
            text_w >= MULTI_GUIDE_WINDOWED.len() * 6,
            "docked guide text_w={text_w} too narrow for {}px",
            MULTI_GUIDE_WINDOWED.len() * 6
        );

        let fs = compute_multi_display_bar_layout(1920, 1080, true, true, &displays, None)
            .expect("fullscreen layout");
        let g_fs = fs.guide.unwrap();
        let d_fs = fs.dismiss_btn.unwrap();
        let text_w_fs = d_fs.x.saturating_sub(g_fs.x + 12);
        assert!(
            text_w_fs >= MULTI_GUIDE_FULLSCREEN.len() * 6,
            "fullscreen guide text_w={text_w_fs} too narrow for {}px",
            MULTI_GUIDE_FULLSCREEN.len() * 6
        );

        // L-N1: In a 360x400 narrow window with guide visible, HUD top offset must clear the guide bottom,
        // and long DETAIL HUD strings must wrap cleanly inside 360px width without clipping.
        let top_off = stats_banner_top_offset(360, 400, false, true, true, &[], None);
        let fb = compute_floating_bar_layout(360, 400, false, true).unwrap();
        let fb_guide = fb.guide.unwrap();
        assert!(
            top_off >= fb_guide.y + fb_guide.h,
            "HUD top_offset={top_off} must clear guide bottom={}",
            fb_guide.y + fb_guide.h
        );
        let detail = "DETAIL FPS:45.6 RTT:8MS 1920X1080 20000KBPS ZOOM:200% LOG:ON";
        let wrapped = wrap_stats_lines(detail, (360usize - 24 - 12) / 6);
        assert!(wrapped.len() >= 2, "expected wrapped lines in 360px window");
        assert!(wrapped.iter().all(|l| l.len() * 6 <= 360 - 24 - 12));
        assert_eq!(wrapped.join(" "), detail);
    }

    #[test]
    fn wrap_stats_lines_handles_utf8_multibyte_characters() {
        // Long non-ASCII token must split on char boundaries without panicking.
        let cjk = "超宽屏显示器缩放测试123";
        let wrapped = wrap_stats_lines(cjk, 4);
        assert_eq!(wrapped, vec!["超宽屏显", "示器缩放", "测试12", "3"]);
        assert!(wrapped.iter().all(|l| l.chars().count() <= 4));

        // Mixed ASCII, CJK, and 4-byte emoji words.
        let mixed = "FPS:60 缩放:150% 🚀✨🔥🎉🌍";
        let wrapped_mixed = wrap_stats_lines(mixed, 5);
        assert_eq!(
            wrapped_mixed,
            vec!["FPS:6", "0", "缩放:15", "0%", "🚀✨🔥🎉🌍"]
        );
        assert!(wrapped_mixed.iter().all(|l| l.chars().count() <= 5));
    }

    #[test]
    fn viewport_zoom_state_transitions_and_snapping() {
        let mut z = ViewportZoom::default();
        assert_eq!(z.percent(), 100);
        assert!(!z.is_zoomed());
        assert_eq!(z.label(), "100%");

        z = z.zoom_in();
        assert_eq!(z.percent(), 125);
        assert!(z.is_zoomed());
        assert_eq!(z.label(), "125%");

        z = z.zoom_in();
        assert_eq!(z.percent(), 150);
        assert_eq!(z.label(), "150%");

        z = z.zoom_in();
        assert_eq!(z.percent(), 200);
        assert_eq!(z.label(), "200%");

        // Clamps at 200%
        assert_eq!(z.zoom_in().percent(), 200);

        // Steps down and clamps at 100%
        assert_eq!(z.zoom_out().percent(), 150);
        assert_eq!(z.zoom_out().zoom_out().percent(), 125);
        assert_eq!(z.zoom_out().zoom_out().zoom_out().percent(), 100);
        assert_eq!(ViewportZoom::default().zoom_out().percent(), 100);

        // Cycle wraps 100 -> 125 -> 150 -> 200 -> 100
        let c1 = ViewportZoom::default().cycle();
        let c2 = c1.cycle();
        let c3 = c2.cycle();
        let c4 = c3.cycle();
        assert_eq!([c1.percent(), c2.percent(), c3.percent(), c4.percent()], [125, 150, 200, 100]);

        // Reset returns to 100%
        let mut zr = ViewportZoom::from_percent(200);
        zr.reset();
        assert_eq!(zr.percent(), 100);

        // Snapping arbitrary values to presets
        assert_eq!(ViewportZoom::from_percent(80).percent(), 100);
        assert_eq!(ViewportZoom::from_percent(112).percent(), 100);
        assert_eq!(ViewportZoom::from_percent(113).percent(), 125);
        assert_eq!(ViewportZoom::from_percent(137).percent(), 125);
        assert_eq!(ViewportZoom::from_percent(138).percent(), 150);
        assert_eq!(ViewportZoom::from_percent(175).percent(), 150);
        assert_eq!(ViewportZoom::from_percent(176).percent(), 200);
        assert_eq!(ViewportZoom::from_percent(300).percent(), 200);
    }

    #[test]
    fn zoomed_viewport_and_pointer_mapping_stay_accurate() {
        // 100% zoom matches unzoomed viewport identically
        let base = compute_video_viewport(1920, 1080, 1920, 1200);
        let z100 = compute_zoomed_video_viewport(1920, 1080, 1920, 1200, 100);
        assert_eq!(z100.virt_off_x, base.off_x as i32);
        assert_eq!(z100.virt_off_y, base.off_y as i32);
        assert_eq!(z100.virt_w, base.fit_w);
        assert_eq!(z100.virt_h, base.fit_h);
        assert_eq!(
            normalize_pointer_to_zoomed_viewport(960, 600, z100),
            normalize_pointer_to_viewport(960, 600, base)
        );

        // 200% zoom on 16:9 stream in 1280x720 window -> virtual 2560x1440 centered at (-640, -360)
        let z200 = compute_zoomed_video_viewport(1920, 1080, 1280, 720, 200);
        assert_eq!(
            z200,
            ZoomedViewportRect {
                virt_off_x: -640,
                virt_off_y: -360,
                virt_w: 2560,
                virt_h: 1440,
                vis_x: 0,
                vis_y: 0,
                vis_w: 1280,
                vis_h: 720,
            }
        );
        // Window top-left (0, 0) corresponds to (25%, 25%) of the remote desktop -> (640, 360) / (2560, 1440)
        assert_eq!(
            normalize_pointer_to_zoomed_viewport(0, 0, z200),
            (640, 360, 2560, 1440)
        );
        // Window center (640, 360) still maps to exact remote center (50%, 50%) -> (1280, 720) / (2560, 1440)
        assert_eq!(
            normalize_pointer_to_zoomed_viewport(640, 360, z200),
            (1280, 720, 2560, 1440)
        );
        // Window bottom-right (1279, 719) maps to (1919, 1079) / (2560, 1440) (~75%, ~75%)
        assert_eq!(
            normalize_pointer_to_zoomed_viewport(1279, 719, z200),
            (1919, 1079, 2560, 1440)
        );

        // 125% zoom on 16:9 stream in ultrawide 2560x1080 -> virtual 2400x1350, still 80px pillarbox on left/right
        let z125_uw = compute_zoomed_video_viewport(1920, 1080, 2560, 1080, 125);
        assert_eq!(z125_uw.virt_off_x, 80);
        assert_eq!(z125_uw.virt_off_y, -135);
        assert_eq!(z125_uw.virt_w, 2400);
        assert_eq!(z125_uw.virt_h, 1350);
        assert_eq!(z125_uw.vis_x, 80);
        assert_eq!(z125_uw.vis_w, 2400);
        assert_eq!(z125_uw.vis_y, 0);
        assert_eq!(z125_uw.vis_h, 1080);
        // Click in left pillarbox clamps to x=0
        assert_eq!(
            normalize_pointer_to_zoomed_viewport(20, 540, z125_uw),
            (0, 675, 2400, 1350)
        );
        // Click at left video edge (x=80) maps to x=0
        assert_eq!(
            normalize_pointer_to_zoomed_viewport(80, 540, z125_uw),
            (0, 675, 2400, 1350)
        );

        // 150% zoom with 36px docked multi-display top bar
        let z150_bar = compute_zoomed_video_viewport_with_top_bar(
            1920,
            1080,
            1280,
            756,
            DOCKED_TOP_BAR_HEIGHT,
            150,
        );
        assert_eq!(z150_bar.vis_y, DOCKED_TOP_BAR_HEIGHT);
        assert_eq!(z150_bar.vis_h, 720);
        assert_eq!(z150_bar.virt_w, 1920);
        assert_eq!(z150_bar.virt_h, 1080);
        // Center of video area below top bar is (640, 36 + 360 = 396) -> maps to exact center (960, 540)
        assert_eq!(
            normalize_pointer_to_zoomed_viewport(640, 396, z150_bar),
            (960, 540, 1920, 1080)
        );
    }

    #[test]
    fn bilinear_zoom_scaler_crops_and_magnifies_center_region() {
        // 4x4 image: outer border is blue (B=200, G=0, R=0), inner 2x2 center is white (255,255,255)
        let mut src = vec![0u8; 4 * 4 * 4];
        for y in 0..4 {
            for x in 0..4 {
                let off = (y * 4 + x) * 4;
                if (1..=2).contains(&x) && (1..=2).contains(&y) {
                    src[off..off + 4].copy_from_slice(&[255, 255, 255, 255]);
                } else {
                    src[off..off + 4].copy_from_slice(&[200, 0, 0, 255]);
                }
            }
        }
        let mut out = Vec::new();
        scale_bgrx_bilinear_with_top_bar_and_zoom(&src, 4, 4, 4, 4, 0, 200, &mut out);
        assert_eq!(out.len(), 4 * 4 * 4);
        // At 200% zoom, the center pixels should be pure white from the inner 2x2 region
        let center_off = (2 * 4 + 2) * 4;
        assert!(
            out[center_off + 1] > 200 && out[center_off + 2] > 200,
            "expected zoomed center to be bright white, got {:?}",
            &out[center_off..center_off + 4]
        );
    }
}
