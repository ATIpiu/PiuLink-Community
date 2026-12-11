//! HEVC / H.265 Annex-B splitting, RBSP unescaping, and VPS/SPS/PPS (including
//! Range Extension 4:4:4) + scaling list syntax parsing.

use windows::{
    core::{Error, Result},
    Win32::Media::MediaFoundation::MF_E_INVALIDMEDIATYPE,
};

use super::dpb::{parse_short_term_rps, HevcShortTermRps};

pub const NAL_IDR_W_RADL: u8 = 19;
pub const NAL_IDR_N_LP: u8 = 20;
pub const NAL_VPS: u8 = 32;
pub const NAL_SPS: u8 = 33;
pub const NAL_PPS: u8 = 34;
pub const NAL_EOS: u8 = 36;

const DEFAULT_INTRA_64: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19, 20,
    21, 20, 19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35, 35, 31,
    29, 36, 41, 44, 41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
];
const DEFAULT_INTER_64: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20, 20,
    20, 20, 20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28, 28, 28,
    28, 33, 33, 33, 33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
];

pub(crate) fn syntax_err(msg: impl Into<String>) -> Error {
    Error::new(MF_E_INVALIDMEDIATYPE, msg.into())
}

pub(crate) fn pack_bits(pairs: &[(u32, u8)]) -> u32 {
    pairs.iter().fold(0, |acc, &(v, shift)| acc | (v << shift))
}

/// Extract the 6-bit `nal_unit_type` from a 2-byte HEVC NAL header (validating `forbidden_zero_bit == 0`).
pub const fn hevc_nal_type(nal: &[u8]) -> Option<u8> {
    if nal.len() < 2 || (nal[0] & 0x80) != 0 {
        None
    } else {
        Some((nal[0] >> 1) & 0x3F)
    }
}

/// True for IRAP NAL unit types (`16..=23`).
pub const fn is_hevc_irap(t: u8) -> bool {
    t >= 16 && t <= 23
}

/// True for IDR NAL unit types (`19 | 20`).
pub const fn is_hevc_idr(t: u8) -> bool {
    t == NAL_IDR_W_RADL || t == NAL_IDR_N_LP
}

/// True for defined VCL slice NAL unit types (`0..=9` or `16..=21`).
pub const fn is_hevc_vcl_slice(t: u8) -> bool {
    t <= 9 || (t >= 16 && t <= 21)
}

/// Split an Annex-B bitstream (3-byte `00 00 01` or 4-byte `00 00 00 01` start codes)
/// into raw NAL payloads with trailing zero bytes stripped.
pub fn split_hevc_annex_b_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 {
            if data[i + 2] == 1 {
                starts.push((i, 3));
                i += 3;
                continue;
            }
            if i + 4 <= data.len() && data[i + 2] == 0 && data[i + 3] == 1 {
                starts.push((i, 4));
                i += 4;
                continue;
            }
        }
        i += 1;
    }

    let mut nals = Vec::with_capacity(starts.len());
    for idx in 0..starts.len() {
        let (start, sc_len) = starts[idx];
        let end = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        if end > start + sc_len {
            let body = &data[start + sc_len..end];
            let trimmed_end = body.iter().rposition(|&b| b != 0).map_or(0, |pos| pos + 1);
            if trimmed_end >= 2 {
                nals.push(&body[..trimmed_end]);
            }
        }
    }
    nals
}

/// Remove HEVC emulation prevention bytes (`00 00 03` -> `00 00`) up to `max_bytes`.
pub fn unescape_rbsp(payload: &[u8], max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len().min(max_bytes));
    let mut zeros = 0u32;
    for &b in payload {
        if out.len() >= max_bytes {
            break;
        }
        if zeros >= 2 && b == 0x03 {
            zeros = 0;
            continue;
        }
        out.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// Big-endian RBSP bit reader supporting fixed-width unsigned integers and `ue(v)` / `se(v)`.
pub struct BitReader<'a> {
    buf: &'a [u8],
    pub pos: usize,
}

impl<'a> BitReader<'a> {
    pub const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn flag(&mut self) -> Result<bool> {
        Ok(self.bits(1)? != 0)
    }

    pub fn bits(&mut self, n: u32) -> Result<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let Some(&b) = self.buf.get(self.pos >> 3) else {
                return Err(syntax_err("RBSP truncated"));
            };
            v = (v << 1) | u32::from((b >> (7 - (self.pos & 7))) & 1);
            self.pos += 1;
        }
        Ok(v)
    }

    pub fn skip(&mut self, n: usize) -> Result<()> {
        let next = self
            .pos
            .checked_add(n)
            .ok_or_else(|| syntax_err("bit offset overflow"))?;
        if next <= self.buf.len().saturating_mul(8) {
            self.pos = next;
            Ok(())
        } else {
            Err(syntax_err("RBSP out of bounds"))
        }
    }

    pub fn ue_max(&mut self, max: u32) -> Result<u32> {
        let mut zeros = 0u32;
        while !self.flag()? {
            zeros += 1;
            if zeros > 31 {
                return Err(syntax_err("ue(v) leading zero count exceeded"));
            }
        }
        let v = if zeros == 0 {
            0
        } else {
            ((1u64 << zeros) - 1 + u64::from(self.bits(zeros)?)).min(u64::from(u32::MAX)) as u32
        };
        if v <= max {
            Ok(v)
        } else {
            Err(syntax_err("ue(v) value exceeded limit"))
        }
    }

    pub fn se_range(&mut self, min: i32, max: i32) -> Result<i32> {
        let k = i64::from(self.ue_max(u32::MAX)?);
        let v = (if (k & 1) == 1 { (k + 1) / 2 } else { -(k / 2) }) as i32;
        if v >= min && v <= max {
            Ok(v)
        } else {
            Err(syntax_err("se(v) value out of range"))
        }
    }

    fn skip_if_flag(&mut self, bits: usize, ues: usize) -> Result<bool> {
        let on = self.flag()?;
        if on {
            self.skip(bits)?;
            for _ in 0..ues {
                let _ = self.ue_max(u32::MAX)?;
            }
        }
        Ok(on)
    }
}

/// HEVC Video Parameter Set summary.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HevcVps {
    pub id: u8,
    pub max_sub_layers_minus1: u8,
    pub profile_idc: u8,
}

impl HevcVps {
    pub fn parse(nal: &[u8]) -> Result<Self> {
        let rb = unescape_rbsp(
            nal.get(2..).ok_or_else(|| syntax_err("VPS too short"))?,
            512,
        );
        let mut r = BitReader::new(&rb);
        let id = r.bits(4)? as u8;
        r.skip(8)?;
        let max_sub = r.bits(3)? as u8;
        if max_sub > 6 {
            return Err(syntax_err("invalid VPS max_sub_layers_minus1"));
        }
        r.skip(17)?;
        Ok(Self {
            id,
            max_sub_layers_minus1: max_sub,
            profile_idc: parse_ptl(&mut r, max_sub as usize)?,
        })
    }
}

/// HEVC SPS Range Extension (7.3.2.2.2) 9 syntax flags stored in syntax order (bits 0..=8).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HevcSpsRangeExt {
    pub sps_flags: u16,
}

impl HevcSpsRangeExt {
    pub fn parse(r: &mut BitReader<'_>) -> Result<Self> {
        let mut sps_flags = 0u16;
        for bit in 0..9 {
            sps_flags |= u16::from(r.flag()?) << bit;
        }
        Ok(Self { sps_flags })
    }

    #[cfg(test)]
    pub const fn bit(self, idx: u8) -> bool {
        ((self.sps_flags >> idx) & 1) != 0
    }

    /// Convert to `DXVA_PicParams_HEVC_Rext::dwRangeExtensionFlags` low 9 bits.
    /// `dxva.h` swaps bit 6 (`persistent_rice_adaptation_enabled_flag`) and
    /// bit 7 (`high_precision_offsets_enabled_flag`) relative to ITU-T H.265 syntax order.
    pub const fn to_dxva_low9_flags(self) -> u16 {
        let keep = self.sps_flags & 0b1_0011_1111;
        keep | (((self.sps_flags >> 7) & 1) << 6) | (((self.sps_flags >> 6) & 1) << 7)
    }
}

/// HEVC scaling list (7.3.4, up-right diagonal scan order matching `DXVA_Qmatrix_HEVC`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HevcScalingList {
    pub lists: [[[u8; 64]; 6]; 4],
    pub dc_coefs: [[u8; 6]; 2],
}

impl HevcScalingList {
    pub fn defaults() -> Self {
        let mut s = Self {
            lists: [[[16; 64]; 6]; 4],
            dc_coefs: [[16; 6]; 2],
        };
        for size in 1..4 {
            for m in 0..6 {
                s.lists[size][m] = [DEFAULT_INTRA_64, DEFAULT_INTER_64][usize::from(m >= 3)];
            }
        }
        s
    }

    pub fn parse(r: &mut BitReader<'_>) -> Result<Self> {
        let mut s = Self::defaults();
        for size in 0..4 {
            let (step, coefs) = (
                if size == 3 { 3 } else { 1 },
                (16usize << (size * 2)).min(64),
            );
            let mut m = 0usize;
            while m < 6 {
                if !r.flag()? {
                    let delta = (r.ue_max(5)? as usize) * step;
                    if delta > m {
                        return Err(syntax_err("invalid scaling_list pred matrix id delta"));
                    } else if delta > 0 {
                        s.lists[size][m] = s.lists[size][m - delta];
                        if size > 1 {
                            s.dc_coefs[size - 2][m] = s.dc_coefs[size - 2][m - delta];
                        }
                    }
                } else {
                    let mut next = if size > 1 {
                        let dc = r.se_range(-7, 247)? + 8;
                        s.dc_coefs[size - 2][m] = dc as u8;
                        dc
                    } else {
                        8
                    };
                    for i in 0..coefs {
                        next = (next + r.se_range(-128, 127)? + 256).rem_euclid(256);
                        s.lists[size][m][i] = next as u8;
                    }
                }
                m += step;
            }
        }
        Ok(s)
    }
}

/// HEVC Sequence Parameter Set (including conformance crop window and RExt 4:4:4 fields).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HevcSps {
    pub id: u8,
    pub vps_id: u8,
    pub profile_idc: u8,
    pub chroma_format_idc: u8,
    pub separate_colour_plane: bool,
    pub coded_width: u32,
    pub coded_height: u32,
    pub conf_win_left: u32,
    pub conf_win_top: u32,
    pub display_width: u32,
    pub display_height: u32,
    pub bit_depth_luma: u8,
    pub bit_depth_chroma: u8,
    pub log2_max_poc_lsb: u8,
    pub max_dec_pic_buffering: u8,
    pub max_num_reorder: u8,
    /// `[log2_min_cb, log2_diff_max_min_cb, log2_min_tb, log2_diff_max_min_tb, max_th_inter, max_th_intra]`.
    pub cb_tb_hierarchy: [u8; 6],
    pub scaling_list: Option<HevcScalingList>,
    pub st_rps: Vec<HevcShortTermRps>,
    pub lt_ref_pics: Vec<(u32, bool)>,
    pub sps_tool_flags: u32,
    pub range_ext: Option<HevcSpsRangeExt>,
}

impl HevcSps {
    pub fn parse(nal: &[u8]) -> Result<Self> {
        let rb = unescape_rbsp(
            nal.get(2..).ok_or_else(|| syntax_err("SPS too short"))?,
            usize::MAX,
        );
        let mut r = BitReader::new(&rb);
        let mut s = Self {
            max_dec_pic_buffering: 1,
            ..Default::default()
        };
        s.vps_id = r.bits(4)? as u8;
        let max_sub = r.bits(3)? as usize;
        if max_sub > 6 {
            return Err(syntax_err("invalid SPS max_sub_layers_minus1"));
        }
        r.skip(1)?;
        s.profile_idc = parse_ptl(&mut r, max_sub)?;
        s.id = r.ue_max(15)? as u8;
        s.chroma_format_idc = r.ue_max(3)? as u8;
        s.separate_colour_plane = s.chroma_format_idc == 3 && r.flag()?;
        s.coded_width = r.ue_max(16888)?;
        s.coded_height = r.ue_max(16888)?;
        s.display_width = s.coded_width;
        s.display_height = s.coded_height;
        if r.flag()? {
            let left = r.ue_max(16888)?;
            let right = r.ue_max(16888)?;
            let top = r.ue_max(16888)?;
            let bottom = r.ue_max(16888)?;
            let sw = 1 + u32::from(matches!(s.chroma_format_idc, 1 | 2));
            let sh = 1 + u32::from(s.chroma_format_idc == 1);
            let crop_x = sw.saturating_mul(left);
            let crop_y = sh.saturating_mul(top);
            let crop_w = sw.saturating_mul(left.saturating_add(right));
            let crop_h = sh.saturating_mul(top.saturating_add(bottom));
            if crop_w < s.coded_width && crop_h < s.coded_height {
                s.conf_win_left = crop_x;
                s.conf_win_top = crop_y;
                s.display_width = s.coded_width - crop_w;
                s.display_height = s.coded_height - crop_h;
            }
        }
        s.bit_depth_luma = r.ue_max(8)? as u8 + 8;
        s.bit_depth_chroma = r.ue_max(8)? as u8 + 8;
        s.log2_max_poc_lsb = r.ue_max(12)? as u8 + 4;
        let sub_layer_ordering = r.flag()?;
        for _ in (if sub_layer_ordering { 0 } else { max_sub })..=max_sub {
            s.max_dec_pic_buffering = r.ue_max(15)? as u8 + 1;
            s.max_num_reorder = r.ue_max(15)? as u8;
            let _ = r.ue_max(u32::MAX)?;
        }
        s.cb_tb_hierarchy = [
            r.ue_max(3)? as u8 + 3,
            r.ue_max(3)? as u8,
            r.ue_max(3)? as u8 + 2,
            r.ue_max(3)? as u8,
            r.ue_max(4)? as u8,
            r.ue_max(4)? as u8,
        ];
        let sl_on = r.flag()?;
        if sl_on && r.flag()? {
            s.scaling_list = Some(HevcScalingList::parse(&mut r)?);
        }
        let (amp, sao, pcm_on) = (r.flag()?, r.flag()?, r.flag()?);
        let pcm_bits = if pcm_on {
            pack_bits(&[
                (r.bits(4)?, 4),
                (r.bits(4)?, 8),
                (r.ue_max(2)?, 12),
                (r.ue_max(3)?, 14),
                (u32::from(r.flag()?), 16),
            ])
        } else {
            0
        };
        let num_st_rps = r.ue_max(64)? as usize;
        for i in 0..num_st_rps {
            s.st_rps
                .push(parse_short_term_rps(&mut r, i, &s.st_rps, false)?.0);
        }
        let lt_on = r.flag()?;
        if lt_on {
            let num_lt = r.ue_max(32)?;
            for _ in 0..num_lt {
                s.lt_ref_pics
                    .push((r.bits(u32::from(s.log2_max_poc_lsb))?, r.flag()?));
            }
        }
        let (tmvp, strong) = (r.flag()?, r.flag()?);
        s.sps_tool_flags = pcm_bits
            | pack_bits(&[
                (u32::from(sl_on), 0),
                (u32::from(amp), 1),
                (u32::from(sao), 2),
                (u32::from(pcm_on), 3),
                (u32::from(lt_on), 17),
                (u32::from(tmvp), 18),
                (u32::from(strong), 19),
            ]);
        if r.flag()? {
            skip_vui(&mut r, max_sub)?;
        }
        if r.flag()? {
            let rext = r.flag()?;
            r.skip(7)?;
            if rext {
                s.range_ext = Some(HevcSpsRangeExt::parse(&mut r)?);
            }
        }
        let align_mask = (1u32 << s.cb_tb_hierarchy[0]) - 1;
        if s.coded_width == 0
            || s.coded_height == 0
            || ((s.coded_width | s.coded_height) & align_mask) != 0
        {
            return Err(syntax_err("invalid HEVC SPS coded dimensions"));
        }
        Ok(s)
    }

    pub const fn scaling_list_enabled(&self) -> bool {
        (self.sps_tool_flags & 1) != 0
    }

    pub const fn long_term_refs_present(&self) -> bool {
        ((self.sps_tool_flags >> 17) & 1) != 0
    }

    pub const fn size_in_ctbs(&self) -> (u32, u32) {
        let shift = (self.cb_tb_hierarchy[0] + self.cb_tb_hierarchy[1]) as u32;
        let m = (1u32 << shift) - 1;
        (
            (self.coded_width + m) >> shift,
            (self.coded_height + m) >> shift,
        )
    }
}

/// HEVC PPS Range Extension (7.3.2.3.2) fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HevcPpsRangeExt {
    pub log2_max_transform_skip_block_size_minus2: u8,
    pub cross_component_prediction_enabled: bool,
    pub chroma_qp_offset_list_enabled: bool,
    pub diff_cu_chroma_qp_offset_depth: u8,
    pub chroma_qp_offset_list_len_minus1: u8,
    pub cb_qp_offset_list: [i8; 6],
    pub cr_qp_offset_list: [i8; 6],
    pub log2_sao_offset_scales: [u8; 2],
}

impl HevcPpsRangeExt {
    fn parse(r: &mut BitReader<'_>, tskip: bool) -> Result<Self> {
        let mut ext = Self::default();
        if tskip {
            ext.log2_max_transform_skip_block_size_minus2 = r.ue_max(3)? as u8;
        }
        ext.cross_component_prediction_enabled = r.flag()?;
        ext.chroma_qp_offset_list_enabled = r.flag()?;
        if ext.chroma_qp_offset_list_enabled {
            ext.diff_cu_chroma_qp_offset_depth = r.ue_max(3)? as u8;
            ext.chroma_qp_offset_list_len_minus1 = r.ue_max(5)? as u8;
            for i in 0..=ext.chroma_qp_offset_list_len_minus1 as usize {
                ext.cb_qp_offset_list[i] = r.se_range(-12, 12)? as i8;
                ext.cr_qp_offset_list[i] = r.se_range(-12, 12)? as i8;
            }
        }
        ext.log2_sao_offset_scales = [r.ue_max(6)? as u8, r.ue_max(6)? as u8];
        Ok(ext)
    }
}

/// HEVC Picture Parameter Set (including Tiles / WPP / DXVA flags and RExt extension).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct HevcPps {
    pub id: u8,
    pub sps_id: u8,
    pub num_ref_idx_default_active_minus1: [u8; 2],
    pub init_qp_minus26: i8,
    pub diff_cu_qp_delta_depth: u8,
    pub chroma_qp_offsets: [i8; 2],
    pub tile_dims_minus1: [u8; 2],
    pub column_width_minus1: Vec<u16>,
    pub row_height_minus1: Vec<u16>,
    pub deblock_offsets_div2: [i8; 2],
    pub scaling_list: Option<HevcScalingList>,
    pub log2_parallel_merge_level_minus2: u8,
    pub pps_tool_flags: u32,
    pub pps_pic_prop_flags: u32,
    pub range_ext: Option<HevcPpsRangeExt>,
}

impl HevcPps {
    pub fn parse(nal: &[u8]) -> Result<Self> {
        let rb = unescape_rbsp(
            nal.get(2..).ok_or_else(|| syntax_err("PPS too short"))?,
            usize::MAX,
        );
        let mut r = BitReader::new(&rb);
        let mut p = Self::default();
        p.id = r.ue_max(63)? as u8;
        p.sps_id = r.ue_max(15)? as u8;
        let (dep_sl, out_fl, extra_bits) = (r.flag()?, r.flag()?, r.bits(3)?);
        let (sign_hide, cabac_init) = (r.flag()?, r.flag()?);
        p.pps_tool_flags = pack_bits(&[
            (u32::from(dep_sl), 20),
            (u32::from(out_fl), 21),
            (extra_bits, 22),
            (u32::from(sign_hide), 25),
            (u32::from(cabac_init), 26),
        ]);
        p.num_ref_idx_default_active_minus1 = [r.ue_max(14)? as u8, r.ue_max(14)? as u8];
        p.init_qp_minus26 = r.se_range(-62, 25)? as i8;
        let (cip, tskip, cu_qp) = (r.flag()?, r.flag()?, r.flag()?);
        if cu_qp {
            p.diff_cu_qp_delta_depth = r.ue_max(3)? as u8;
        }
        p.chroma_qp_offsets = [r.se_range(-12, 12)? as i8, r.se_range(-12, 12)? as i8];
        let (sl_chr_qp, wp, wbp, tq_byp) = (r.flag()?, r.flag()?, r.flag()?, r.flag()?);
        let (tiles, wpp) = (r.flag()?, r.flag()?);
        let (mut uniform, mut lf_tiles) = (true, true);
        if tiles {
            p.tile_dims_minus1 = [r.ue_max(19)? as u8, r.ue_max(21)? as u8];
            uniform = r.flag()?;
            if !uniform {
                for _ in 0..p.tile_dims_minus1[0] {
                    p.column_width_minus1.push(r.ue_max(4096)? as u16);
                }
                for _ in 0..p.tile_dims_minus1[1] {
                    p.row_height_minus1.push(r.ue_max(4096)? as u16);
                }
            }
            lf_tiles = r.flag()?;
        }
        let lf_slices = r.flag()?;
        let (mut dblk_ovr, mut dblk_dis) = (false, false);
        if r.flag()? {
            dblk_ovr = r.flag()?;
            dblk_dis = r.flag()?;
            if !dblk_dis {
                p.deblock_offsets_div2 = [r.se_range(-6, 6)? as i8, r.se_range(-6, 6)? as i8];
            }
        }
        if r.flag()? {
            p.scaling_list = Some(HevcScalingList::parse(&mut r)?);
        }
        let lists_mod = r.flag()?;
        p.log2_parallel_merge_level_minus2 = r.ue_max(4)? as u8;
        let sh_ext = r.flag()?;
        p.pps_pic_prop_flags = pack_bits(&[
            (u32::from(cip), 0),
            (u32::from(tskip), 1),
            (u32::from(cu_qp), 2),
            (u32::from(sl_chr_qp), 3),
            (u32::from(wp), 4),
            (u32::from(wbp), 5),
            (u32::from(tq_byp), 6),
            (u32::from(tiles), 7),
            (u32::from(wpp), 8),
            (u32::from(uniform), 9),
            (u32::from(tiles && lf_tiles), 10),
            (u32::from(lf_slices), 11),
            (u32::from(dblk_ovr), 12),
            (u32::from(dblk_dis), 13),
            (u32::from(lists_mod), 14),
            (u32::from(sh_ext), 15),
        ]);
        if r.flag()? {
            let rext = r.flag()?;
            r.skip(7)?;
            if rext {
                p.range_ext = Some(HevcPpsRangeExt::parse(&mut r, tskip)?);
            }
        }
        Ok(p)
    }

    pub const fn dependent_slice_segments_enabled(&self) -> bool {
        ((self.pps_tool_flags >> 20) & 1) != 0
    }

    pub const fn output_flag_present(&self) -> bool {
        ((self.pps_tool_flags >> 21) & 1) != 0
    }

    pub const fn num_extra_slice_header_bits(&self) -> u8 {
        ((self.pps_tool_flags >> 22) & 0x7) as u8
    }

    pub const fn tiles_enabled(&self) -> bool {
        ((self.pps_pic_prop_flags >> 7) & 1) != 0
    }
}

pub(crate) fn parse_ptl(r: &mut BitReader<'_>, max_sub: usize) -> Result<u8> {
    r.skip(3)?;
    let profile = r.bits(5)? as u8;
    r.skip(88)?;
    let mut sub = [(false, false); 8];
    for slot in sub.iter_mut().take(max_sub) {
        *slot = (r.flag()?, r.flag()?);
    }
    if max_sub > 0 {
        r.skip(2 * (8 - max_sub))?;
    }
    for &(pp, lp) in sub.iter().take(max_sub) {
        r.skip((if pp { 88 } else { 0 }) + (if lp { 8 } else { 0 }))?;
    }
    Ok(profile)
}

fn skip_vui(r: &mut BitReader<'_>, max_sub: usize) -> Result<()> {
    if r.flag()? && r.bits(8)? == 255 {
        r.skip(32)?;
    }
    r.skip_if_flag(1, 0)?;
    if r.skip_if_flag(4, 0)? {
        r.skip_if_flag(24, 0)?;
    }
    r.skip_if_flag(0, 2)?;
    r.skip(3)?;
    r.skip_if_flag(0, 4)?;
    if r.skip_if_flag(64, 0)? {
        r.skip_if_flag(0, 1)?;
        if r.flag()? {
            let (nal_hrd, vcl_hrd) = (r.flag()?, r.flag()?);
            let sub_pic = (nal_hrd || vcl_hrd) && {
                let sp = r.flag()?;
                r.skip(if sp { 46 } else { 23 })?;
                sp
            };
            for _ in 0..=max_sub {
                let low = if r.flag()? || r.flag()? {
                    let _ = r.ue_max(u32::MAX)?;
                    false
                } else {
                    r.flag()?
                };
                let cpb = if low { 0 } else { r.ue_max(31)? as usize };
                for _ in 0..(usize::from(nal_hrd) + usize::from(vcl_hrd)) * (cpb + 1) {
                    for _ in 0..if sub_pic { 4 } else { 2 } {
                        let _ = r.ue_max(u32::MAX)?;
                    }
                    r.skip(1)?;
                }
            }
        }
    }
    r.skip_if_flag(3, 5).map(|_| ())
}
