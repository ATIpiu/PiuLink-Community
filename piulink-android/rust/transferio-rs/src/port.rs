//! The Rust port of `src/main/java/com/limelight/piulink/transfer/TransferIo.java`.

#![forbid(unsafe_code)]

fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c as u32) <= 0x20)
}

fn is_forbidden_or_cntrl(c: char) -> bool {
    matches!(
        c,
        '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{0000}'..='\u{001F}' | '\u{007F}'
    )
}

fn is_reserved_windows_stem(stem: &str) -> bool {
    if matches!(stem, "CON" | "PRN" | "AUX" | "NUL") {
        return true;
    }
    let rest = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    if let Some(suffix) = rest {
        let mut chars = suffix.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            return matches!(ch, '1'..='9' | '¹' | '²' | '³');
        }
    }
    false
}

/// Port of `safeName` (`src/main/java/com/limelight/piulink/transfer/TransferIo.java:16`).
pub fn safe_name(value: Option<String>) -> Result<String, String> {
    let Some(raw) = value else {
        return Ok("shared-file".to_string());
    };
    if java_trim(&raw).is_empty() {
        return Ok("shared-file".to_string());
    }

    let replaced: String = raw
        .chars()
        .map(|c| if is_forbidden_or_cntrl(c) { '_' } else { c })
        .collect();
    let trimmed = java_trim(&replaced).trim_end_matches(['.', ' ']);
    let mut name = if trimmed.is_empty() {
        "shared-file".to_string()
    } else {
        trimmed.to_string()
    };

    let stem = java_trim(name.split('.').next().unwrap_or("")).to_uppercase();
    if is_reserved_windows_stem(&stem) {
        name.insert(0, '_');
    }

    let mut utf16_len = 0usize;
    let mut utf8_bytes = 0usize;
    let mut cut_byte_idx = 0usize;
    for (idx, ch) in name.char_indices() {
        let chars = ch.len_utf16();
        let count = ch.len_utf8();
        if utf8_bytes + count > 240 || utf16_len + chars > 180 {
            break;
        }
        utf8_bytes += count;
        utf16_len += chars;
        cut_byte_idx = idx + count;
    }

    let final_name = name[..cut_byte_idx].trim_end_matches(['.', ' ']);
    if final_name.is_empty() {
        Ok("shared-file".to_string())
    } else {
        Ok(final_name.to_string())
    }
}
