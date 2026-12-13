//! The Rust port of `com.limelight.piulink.VirtualResolutionPolicy`.

#![forbid(unsafe_code)]

const RECOMMENDED: &str = "2560x1440";
const SAFE_FALLBACK: &str = "1920x1080";

/// Port of `preferredIndex`.
pub fn preferred_index(mode_ids: Vec<String>, remembered_mode: String) -> Result<i64, String> {
    if mode_ids.is_empty() {
        return Ok(-1);
    }
    let mut recommended: i64 = -1;
    let mut safe_fallback: i64 = -1;
    for (i, mode_id) in mode_ids.iter().enumerate() {
        if mode_id == &remembered_mode {
            return Ok(i as i64);
        }
        if mode_id == RECOMMENDED {
            recommended = i as i64;
        }
        if mode_id == SAFE_FALLBACK {
            safe_fallback = i as i64;
        }
    }
    if recommended >= 0 {
        return Ok(recommended);
    }
    if safe_fallback >= 0 {
        return Ok(safe_fallback);
    }
    Ok(0)
}
