// WAVEFORMATEXTENSIBLE on Windows is packed and little-endian.
pub fn candidates(channels: u8, wanted_bits: u16) -> Vec<Vec<u8>> {
    const STEREO: [(u16, u16, u32); 5] = [
        (32, 24, 1),
        (24, 24, 1),
        (16, 16, 1),
        (32, 32, 3),
        (32, 32, 1),
    ];
    const SURROUND: [(u16, u16, u32); 5] = [
        (32, 32, 3),
        (32, 32, 1),
        (32, 24, 1),
        (24, 24, 1),
        (16, 16, 1),
    ];
    let (forms, masks): (_, &[u32]) = match channels {
        2 => (&STEREO, &[3]),
        6 => (&SURROUND, &[0x3f, 0x60f]),
        8 => (&SURROUND, &[0x63f]),
        _ => return Vec::new(),
    };
    let mut result = Vec::new();
    for want_match in [true, false] {
        for &(container, valid, subtype) in forms {
            if (valid == wanted_bits) != want_match {
                continue;
            }
            let align = u16::from(channels) * container / 8;
            for mask in masks {
                let mut bytes = Vec::with_capacity(40);
                bytes.extend(0xfffeu16.to_le_bytes());
                bytes.extend(u16::from(channels).to_le_bytes());
                bytes.extend(48000u32.to_le_bytes());
                bytes.extend((48000 * u32::from(align)).to_le_bytes());
                bytes.extend(align.to_le_bytes());
                bytes.extend(container.to_le_bytes());
                bytes.extend(22u16.to_le_bytes());
                bytes.extend(valid.to_le_bytes());
                bytes.extend(mask.to_le_bytes());
                bytes.extend(subtype.to_le_bytes());
                bytes.extend([0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
                result.push(bytes);
            }
        }
    }
    result
}

// Retain the negotiated output layout. WASAPI capture already upmixes
// stereo when the selected endpoint rejects a surround loopback stream.
pub fn virtual_candidates(channels: u8, bits: u16) -> Vec<Vec<u8>> {
    let mut formats = candidates(channels, bits);
    if matches!(channels, 6 | 8) {
        formats.extend(candidates(2, bits));
    }
    formats
}

pub fn valid_bits(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 18
        || bytes.len() != 18 + usize::from(u16::from_le_bytes([bytes[16], bytes[17]]))
    {
        return None;
    }
    let offset = if bytes.starts_with(&[0xfe, 0xff]) {
        if bytes.len() < 40 {
            return None;
        }
        18
    } else {
        14
    };
    Some(u16::from_le_bytes([bytes[offset], bytes[offset + 1]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_prioritize_wanted_bits_then_append_fallbacks() {
        let stereo_16 = candidates(2, 16);
        let depths: Vec<u16> = stereo_16.iter().filter_map(|b| valid_bits(b)).collect();
        assert_eq!(depths, vec![16, 24, 24, 32, 32]);

        let stereo_24 = candidates(2, 24);
        let depths: Vec<u16> = stereo_24.iter().filter_map(|b| valid_bits(b)).collect();
        assert_eq!(depths, vec![24, 24, 16, 32, 32]);

        let surround_16 = candidates(8, 16);
        let depths: Vec<u16> = surround_16.iter().filter_map(|b| valid_bits(b)).collect();
        assert_eq!(depths, vec![16, 32, 32, 24, 24]);
    }

    #[test]
    fn virtual_surround_attempts_native_formats_before_stereo() {
        for layout in [6, 8] {
            let list = virtual_candidates(layout, 16);
            let split = candidates(layout, 16).len();
            assert_eq!(list[..split], candidates(layout, 16));
            assert_eq!(list[split..], candidates(2, 16));
        }
        assert_eq!(virtual_candidates(2, 24), candidates(2, 24));
        assert!(virtual_candidates(4, 24).is_empty());
    }

    #[test]
    fn candidates_fallback_on_unmatched_bit_depth_instead_of_empty() {
        let stereo_unknown = candidates(2, 8);
        let depths: Vec<u16> = stereo_unknown.iter().filter_map(|b| valid_bits(b)).collect();
        assert_eq!(depths, vec![24, 24, 16, 32, 32]);
        assert!(candidates(4, 24).is_empty());
    }
}
