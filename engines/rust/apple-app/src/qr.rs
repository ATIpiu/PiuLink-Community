//! Self-contained Byte-mode QR Code encoder (ECC Level M, quiet zone = 4)
//! producing compact SVG path data matching `MatteWorkspace.html`.

/// (version, total_data_codewords, ec_codewords_per_block, group1_blocks, group1_data_cw, group2_blocks, group2_data_cw)
/// Standard ISO/IEC 18004 Table 9 for Error Correction Level M, Versions 1..=20.
const ECC_M_TABLE: &[(u8, usize, usize, usize, usize, usize, usize)] = &[
    (1, 16, 10, 1, 16, 0, 0),
    (2, 28, 16, 1, 28, 0, 0),
    (3, 44, 26, 1, 44, 0, 0),
    (4, 64, 18, 2, 32, 0, 0),
    (5, 86, 24, 2, 43, 0, 0),
    (6, 108, 16, 4, 27, 0, 0),
    (7, 124, 18, 4, 31, 0, 0),
    (8, 154, 22, 2, 38, 2, 39),
    (9, 182, 22, 3, 36, 2, 37),
    (10, 216, 26, 4, 43, 1, 44),
    (11, 254, 30, 1, 50, 4, 51),
    (12, 290, 22, 6, 36, 2, 37),
    (13, 334, 22, 8, 37, 1, 38),
    (14, 365, 24, 4, 40, 5, 41),
    (15, 415, 24, 5, 41, 5, 42),
    (16, 453, 28, 7, 45, 3, 46),
    (17, 507, 28, 10, 46, 1, 47),
    (18, 563, 26, 9, 43, 4, 44),
    (19, 627, 26, 3, 44, 11, 45),
    (20, 669, 26, 3, 41, 13, 42),
];

/// Alignment pattern center coordinates for Versions 1..=20 (ISO/IEC 18004 Annex E).
fn alignment_positions(version: u8) -> &'static [usize] {
    match version {
        1 => &[],
        2 => &[6, 18],
        3 => &[6, 22],
        4 => &[6, 26],
        5 => &[6, 30],
        6 => &[6, 34],
        7 => &[6, 22, 38],
        8 => &[6, 24, 42],
        9 => &[6, 26, 46],
        10 => &[6, 28, 50],
        11 => &[6, 30, 54],
        12 => &[6, 32, 58],
        13 => &[6, 34, 62],
        14 => &[6, 26, 46, 66],
        15 => &[6, 26, 48, 70],
        16 => &[6, 26, 50, 74],
        17 => &[6, 30, 54, 78],
        18 => &[6, 30, 56, 82],
        19 => &[6, 30, 58, 86],
        20 => &[6, 34, 62, 90],
        _ => &[],
    }
}

/// GF(256) with primitive polynomial 0x11D.
fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1d;
        }
        b >>= 1;
    }
    res
}

fn rs_generator(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &coeff) in poly.iter().enumerate() {
            next[i] ^= coeff;
            next[i + 1] ^= gf_mul(coeff, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_remainder(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen = rs_generator(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for i in 0..ec_len {
            rem[i] ^= gf_mul(gen[i + 1], factor);
        }
    }
    rem
}

struct BitBuf {
    bytes: Vec<u8>,
    bit_len: usize,
}

impl BitBuf {
    fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_len: 0,
        }
    }

    fn push_bits(&mut self, val: u32, count: usize) {
        for i in (0..count).rev() {
            let bit = ((val >> i) & 1) as u8;
            if self.bit_len % 8 == 0 {
                self.bytes.push(0);
            }
            if bit != 0 {
                let idx = self.bit_len / 8;
                let shift = 7 - (self.bit_len % 8);
                self.bytes[idx] |= 1 << shift;
            }
            self.bit_len += 1;
        }
    }
}

fn select_version(byte_len: usize) -> Option<&'static (u8, usize, usize, usize, usize, usize, usize)> {
    ECC_M_TABLE.iter().find(|&&(ver, total_cw, _, _, _, _, _)| {
        let header_bits = 4 + if ver <= 9 { 8 } else { 16 };
        let needed_bits = header_bits + byte_len * 8;
        needed_bits <= total_cw * 8
    })
}

fn build_codewords(data: &[u8], spec: &(u8, usize, usize, usize, usize, usize, usize)) -> Vec<u8> {
    let (ver, total_data_cw, ec_cw, g1_blocks, g1_cw, g2_blocks, g2_cw) = *spec;
    let mut bits = BitBuf::new();
    // Byte mode = 0100
    bits.push_bits(0b0100, 4);
    let count_bits = if ver <= 9 { 8 } else { 16 };
    bits.push_bits(data.len() as u32, count_bits);
    for &b in data {
        bits.push_bits(b as u32, 8);
    }

    let max_bits = total_data_cw * 8;
    let term_bits = (max_bits - bits.bit_len).min(4);
    bits.push_bits(0, term_bits);
    let align_bits = (8 - (bits.bit_len % 8)) % 8;
    bits.push_bits(0, align_bits);

    let mut pad_idx = 0usize;
    while bits.bytes.len() < total_data_cw {
        bits.bytes.push(if pad_idx % 2 == 0 { 0xEC } else { 0x11 });
        pad_idx += 1;
    }

    // Split into blocks and compute RS ECC.
    let mut data_blocks: Vec<&[u8]> = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut offset = 0usize;
    for _ in 0..g1_blocks {
        let slice = &bits.bytes[offset..offset + g1_cw];
        data_blocks.push(slice);
        ec_blocks.push(rs_remainder(slice, ec_cw));
        offset += g1_cw;
    }
    for _ in 0..g2_blocks {
        let slice = &bits.bytes[offset..offset + g2_cw];
        data_blocks.push(slice);
        ec_blocks.push(rs_remainder(slice, ec_cw));
        offset += g2_cw;
    }

    let max_data_len = g1_cw.max(g2_cw);
    let mut out = Vec::with_capacity(total_data_cw + ec_cw * (g1_blocks + g2_blocks));
    for i in 0..max_data_len {
        for blk in &data_blocks {
            if i < blk.len() {
                out.push(blk[i]);
            }
        }
    }
    for i in 0..ec_cw {
        for blk in &ec_blocks {
            out.push(blk[i]);
        }
    }
    out
}

#[derive(Clone)]
struct Matrix {
    n: usize,
    modules: Vec<bool>,
    is_func: Vec<bool>,
}

impl Matrix {
    fn new(n: usize) -> Self {
        Self {
            n,
            modules: vec![false; n * n],
            is_func: vec![false; n * n],
        }
    }

    fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.n + x]
    }

    fn set_func(&mut self, x: usize, y: usize, dark: bool) {
        let idx = y * self.n + x;
        self.modules[idx] = dark;
        self.is_func[idx] = true;
    }

    fn draw_finder(&mut self, cx: usize, cy: usize) {
        for dy in -4isize..=4 {
            for dx in -4isize..=4 {
                let x = cx as isize + dx;
                let y = cy as isize + dy;
                if x < 0 || y < 0 || x >= self.n as isize || y >= self.n as isize {
                    continue;
                }
                let dist = dx.abs().max(dy.abs());
                let dark = dist != 2 && dist != 4;
                self.set_func(x as usize, y as usize, dark);
            }
        }
    }

    fn draw_alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2isize..=2 {
            for dx in -2isize..=2 {
                let dist = dx.abs().max(dy.abs());
                self.set_func((cx as isize + dx) as usize, (cy as isize + dy) as usize, dist != 1);
            }
        }
    }

    fn draw_function_patterns(&mut self, version: u8) {
        let n = self.n;
        // Timing patterns
        for i in 0..n {
            let dark = i % 2 == 0;
            self.set_func(i, 6, dark);
            self.set_func(6, i, dark);
        }
        // Finder patterns + separators
        self.draw_finder(3, 3);
        self.draw_finder(n - 4, 3);
        self.draw_finder(3, n - 4);

        // Alignment patterns
        let pos = alignment_positions(version);
        for &ay in pos {
            for &ax in pos {
                let overlaps_tl = ax <= 8 && ay <= 8;
                let overlaps_tr = ax >= n - 9 && ay <= 8;
                let overlaps_bl = ax <= 8 && ay >= n - 9;
                if !overlaps_tl && !overlaps_tr && !overlaps_bl {
                    self.draw_alignment(ax, ay);
                }
            }
        }

        // Dark module
        self.set_func(8, 4 * version as usize + 9, true);

        // Reserve format info areas
        for i in 0..9 {
            if i != 6 {
                self.set_func(8, i, false);
                self.set_func(i, 8, false);
            }
        }
        for i in 0..8 {
            self.set_func(n - 1 - i, 8, false);
            self.set_func(8, n - 1 - i, false);
        }

        // Version info (versions >= 7)
        if version >= 7 {
            let mut rem = version as u32;
            for _ in 0..12 {
                rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
            }
            let bits = ((version as u32) << 12) | rem;
            for i in 0..18 {
                let dark = ((bits >> i) & 1) != 0;
                let a = n - 11 + (i % 3);
                let b = i / 3;
                self.set_func(a, b, dark);
                self.set_func(b, a, dark);
            }
        }
    }

    fn place_codewords(&mut self, codewords: &[u8]) {
        let n = self.n;
        let total_bits = codewords.len() * 8;
        let mut bit_idx = 0usize;
        let mut right = n as isize - 1;
        while right >= 1 {
            if right == 6 {
                right -= 1;
            }
            let upward = ((right + 1) / 2) % 2 == (n as isize / 2) % 2;
            // Standard QR: first column pair (n-1, n-2) goes upward, next goes downward, etc.
            let pair_idx = if right > 6 { (n as isize - 1 - right) / 2 } else { (n as isize - 2 - right) / 2 };
            let _ = upward;
            let going_up = pair_idx % 2 == 0;
            for step in 0..n {
                let y = if going_up { n - 1 - step } else { step };
                for dx in 0..2isize {
                    let x = (right - dx) as usize;
                    if !self.is_func[y * n + x] {
                        let dark = if bit_idx < total_bits {
                            let byte = codewords[bit_idx / 8];
                            ((byte >> (7 - (bit_idx % 8))) & 1) != 0
                        } else {
                            false
                        };
                        self.modules[y * n + x] = dark;
                        bit_idx += 1;
                    }
                }
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u8) {
        let n = self.n;
        for y in 0..n {
            for x in 0..n {
                if self.is_func[y * n + x] {
                    continue;
                }
                let invert = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (y / 2 + x / 3) % 2 == 0,
                    5 => (x * y) % 2 + (x * y) % 3 == 0,
                    6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
                    7 => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
                    _ => false,
                };
                if invert {
                    self.modules[y * n + x] = !self.modules[y * n + x];
                }
            }
        }
    }

    fn draw_format_bits(&mut self, mask: u8) {
        // ECC Level M = 00
        let data = (0b00 << 3) | (mask as u32 & 0b111);
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = ((data << 10) | rem) ^ 0x5412;
        let n = self.n;
        for i in 0..15 {
            let dark = ((bits >> i) & 1) != 0;
            // First copy (top-left)
            if i < 6 {
                self.set_func(8, i, dark);
            } else if i < 8 {
                self.set_func(8, i + 1, dark);
            } else {
                self.set_func(14 - i, 8, dark);
            }
            // Second copy (bottom-left & top-right)
            if i < 8 {
                self.set_func(n - 1 - i, 8, dark);
            } else {
                self.set_func(8, n - 15 + i, dark);
            }
        }
    }

    fn penalty_score(&self) -> u32 {
        let n = self.n;
        let mut penalty = 0u32;

        // Rule 1: 5+ consecutive same-color modules in row/col
        for y in 0..n {
            let mut run_color = self.get(0, y);
            let mut run_len = 1u32;
            for x in 1..n {
                let c = self.get(x, y);
                if c == run_color {
                    run_len += 1;
                } else {
                    if run_len >= 5 {
                        penalty += 3 + (run_len - 5);
                    }
                    run_color = c;
                    run_len = 1;
                }
            }
            if run_len >= 5 {
                penalty += 3 + (run_len - 5);
            }
        }
        for x in 0..n {
            let mut run_color = self.get(x, 0);
            let mut run_len = 1u32;
            for y in 1..n {
                let c = self.get(x, y);
                if c == run_color {
                    run_len += 1;
                } else {
                    if run_len >= 5 {
                        penalty += 3 + (run_len - 5);
                    }
                    run_color = c;
                    run_len = 1;
                }
            }
            if run_len >= 5 {
                penalty += 3 + (run_len - 5);
            }
        }

        // Rule 2: 2x2 blocks of same color
        for y in 0..(n - 1) {
            for x in 0..(n - 1) {
                let c = self.get(x, y);
                if c == self.get(x + 1, y) && c == self.get(x, y + 1) && c == self.get(x + 1, y + 1) {
                    penalty += 3;
                }
            }
        }

        // Rule 3: 1:1:3:1:1 finder-like patterns
        let check_pattern = |line: &[bool]| -> u32 {
            let mut count = 0u32;
            for w in line.windows(11) {
                if w == [true, false, true, true, true, false, true, false, false, false, false]
                    || w == [false, false, false, false, true, false, true, true, true, false, true]
                {
                    count += 40;
                }
            }
            count
        };
        let mut row_buf = vec![false; n];
        for y in 0..n {
            for x in 0..n {
                row_buf[x] = self.get(x, y);
            }
            penalty += check_pattern(&row_buf);
        }
        for x in 0..n {
            for y in 0..n {
                row_buf[y] = self.get(x, y);
            }
            penalty += check_pattern(&row_buf);
        }

        // Rule 4: dark module ratio
        let dark_count = self.modules.iter().filter(|&&b| b).count();
        let total = n * n;
        let percent = (dark_count * 100) / total;
        let prev5 = (percent / 5) * 5;
        let next5 = prev5 + 5;
        let diff = prev5.abs_diff(50).min(next5.abs_diff(50)) / 5;
        penalty += (diff as u32) * 10;

        penalty
    }
}

/// Encodes `text` as a Byte-mode QR Code (ECC Level M, quiet zone = 4).
/// Returns `(size, svg_path)` where `size = module_count + 8` and `svg_path` uses
/// `M{x+4},{y+4}h1v1h-1z` for each dark module, matching `MatteWorkspace.html`.
pub fn encode_qr_svg_path(text: &str) -> Result<(u32, String), String> {
    let bytes = text.as_bytes();
    let spec = select_version(bytes.len())
        .ok_or_else(|| format!("QR payload too large ({} bytes)", bytes.len()))?;
    let version = spec.0;
    let n = 17 + 4 * version as usize;
    let codewords = build_codewords(bytes, spec);

    let mut base = Matrix::new(n);
    base.draw_function_patterns(version);
    base.place_codewords(&codewords);

    let mut best_matrix: Option<Matrix> = None;
    let mut best_score = u32::MAX;
    for mask in 0..8u8 {
        let mut candidate = base.clone();
        candidate.apply_mask(mask);
        candidate.draw_format_bits(mask);
        let score = candidate.penalty_score();
        if score < best_score {
            best_score = score;
            best_matrix = Some(candidate);
        }
    }

    let matrix = best_matrix.ok_or_else(|| "QR encoding produced no mask matrix".to_owned())?;
    let mut path = String::with_capacity(n * n * 10);
    for y in 0..n {
        for x in 0..n {
            if matrix.get(x, y) {
                use std::fmt::Write;
                let _ = write!(path, "M{},{}h1v1h-1z", x + 4, y + 4);
            }
        }
    }
    Ok(((n + 8) as u32, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_short_string_with_quiet_zone_and_valid_svg_path() {
        let (size, path) = encode_qr_svg_path("https://example.com").expect("qr encode");
        // Version 2 = 25x25 + 8 quiet = 33 (19 bytes fits in V2 ECC M: 28 data cw)
        assert_eq!(size, 33);
        assert!(!path.is_empty());
        // Must match MatteWorkspace.html regex: /^[MmHhVvZz0-9.,\s-]+$/
        assert!(path
            .chars()
            .all(|c| matches!(c, 'M' | 'm' | 'H' | 'h' | 'V' | 'v' | 'Z' | 'z' | '0'..='9' | '.' | ',' | '-' | ' ')));
        // Top-left finder outer corner at (0,0) -> (4,4)
        assert!(path.contains("M4,4h1v1h-1z"));
        // Center of top-left finder at (3,3) -> (7,7)
        assert!(path.contains("M7,7h1v1h-1z"));
        // Separator at (7,0) -> (11,4) must be light (absent)
        assert!(!path.contains("M11,4h1v1h-1z"));
    }

    #[test]
    fn encodes_full_host_invite_link() {
        let link = "https://atipiu.org:8443/piulink/join#0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d.A2229C298603E1C3F7C2C36D9E4B76A9E8A5A4D568E2CD1E90A4C9F1016F4A04.FEDCBA9876543210FEDCBA9876543210FEDCBA9876543210FEDCBA9876543210.192.168.1.8";
        let (size, path) = encode_qr_svg_path(link).expect("invite qr encode");
        assert!(size >= 57, "expected >= V10 (57+8=65) for 252-byte invite, got {size}");
        assert!(path.starts_with("M4,4h1v1h-1z"));
        assert!(path.ends_with('z'));
    }

    #[test]
    fn rejects_oversized_payload() {
        let huge = "a".repeat(1000);
        assert!(encode_qr_svg_path(&huge).is_err());
    }
}
