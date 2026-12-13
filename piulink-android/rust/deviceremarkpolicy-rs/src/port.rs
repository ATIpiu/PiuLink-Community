//! The Rust port of `src/main/java/com/limelight/piulink/DeviceRemarkPolicy.java`.

#![forbid(unsafe_code)]

const MAX_LENGTH: usize = 40;

fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c as u32) <= 0x20)
}

fn is_java_iso_control(u: u16) -> bool {
    u <= 0x1F || (0x7F..=0x9F).contains(&u)
}

/// Port of `sanitize` (`src/main/java/com/limelight/piulink/DeviceRemarkPolicy.java:9`).
pub fn sanitize(raw: String) -> Result<String, String> {
    let trimmed = java_trim(&raw);
    let mut units: Vec<u16> = Vec::with_capacity(MAX_LENGTH);
    for u in trimmed.encode_utf16() {
        if units.len() >= MAX_LENGTH {
            break;
        }
        if !is_java_iso_control(u) {
            units.push(u);
        }
    }
    let out = String::from_utf16_lossy(&units);
    Ok(java_trim(&out).to_string())
}

/// Port of `resolveDisplayName` (`src/main/java/com/limelight/piulink/DeviceRemarkPolicy.java:20`).
pub fn resolve_display_name(remark: String, fallback_name: String) -> Result<String, String> {
    if !remark.is_empty() {
        Ok(remark)
    } else {
        Ok(fallback_name)
    }
}
