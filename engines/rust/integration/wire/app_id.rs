/// GameStream app IDs use the signed decimal form of the absolute CRC-32.
/// The media engine appends either a validated image digest or its fallback path
/// to the name. Only a duplicate ID uses the catalog index as an extra suffix.
pub fn application_ids(name_and_image: &[u8], index: i32) -> [i32; 2] {
    let initial = update_crc32(u32::MAX, name_and_image);
    let indexed = update_crc32(initial, index.to_string().as_bytes());
    [initial, indexed].map(|crc| ((!crc) as i32).wrapping_abs())
}

fn update_crc32(mut crc: u32, bytes: &[u8]) -> u32 {
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let polynomial = if crc & 1 == 0 { 0 } else { 0xedb8_8320 };
            crc = (crc >> 1) ^ polynomial;
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_id_and_standard_crc_vector() {
        assert_eq!(application_ids(b"Desktop", 0)[0], 958645192);
        assert_eq!(!update_crc32(u32::MAX, b"123456789"), 0xcbf43926);
        assert_eq!(application_ids(b"Desktop", 1)[1], application_ids(b"Desktop1", 0)[0]);
    }
}
