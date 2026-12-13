//! The Rust port of `src/main/java/com/limelight/piulink/MonitorSelectionPolicy.java`.

#![forbid(unsafe_code)]

const MAX_MONITOR_COUNT: i32 = 12;

/// Port of `normalize` (`src/main/java/com/limelight/piulink/MonitorSelectionPolicy.java:7`).
pub fn normalize(index: i64) -> Result<i64, String> {
    let idx = index as i32;
    let res = if (0..MAX_MONITOR_COUNT).contains(&idx) {
        idx
    } else {
        -1
    };
    Ok(res as i64)
}

/// Port of `functionKeyOffset` (`src/main/java/com/limelight/piulink/MonitorSelectionPolicy.java:8`).
pub fn function_key_offset(index: i64) -> Result<i64, String> {
    let idx = index as i32;
    if normalize(idx as i64)? < 0 {
        return Err("IllegalArgumentException: Invalid monitor selection".to_string());
    }
    Ok(idx as i64)
}
