pub fn char_events(ch: char) -> impl Iterator<Item = (u16, bool)> {
    let mut units = [0u16; 2];
    let len = ch.encode_utf16(&mut units).len();
    (0..len * 2).map(move |idx| {
        let up = idx >= len;
        let unit = units[if up { idx - len } else { idx }];
        (unit, up)
    })
}

#[cfg(test)]
pub fn events(bytes: &[u8]) -> impl Iterator<Item = (u16, bool)> + '_ {
    let text = std::str::from_utf8(bytes).unwrap_or_default();
    // Emit each scalar as a complete press/release cycle (keeping UTF-16
    // surrogate pairs paired together on down then up) so repeated or
    // multi-character commits are not coalesced or dropped by target windows.
    text.chars().flat_map(char_events)
}

#[cfg(test)]
mod tests {
    use super::events;

    #[test]
    fn repeated_and_surrogate_characters_emit_per_char_press_release_cycles() {
        let actual: Vec<_> = events("哈哈🚀".as_bytes()).collect();
        let ha = '哈' as u16;
        let mut rocket = [0u16; 2];
        let rocket = '🚀'.encode_utf16(&mut rocket);
        assert_eq!(
            actual,
            vec![
                (ha, false),
                (ha, true),
                (ha, false),
                (ha, true),
                (rocket[0], false),
                (rocket[1], false),
                (rocket[0], true),
                (rocket[1], true),
            ]
        );
    }
}
