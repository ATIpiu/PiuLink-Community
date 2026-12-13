//! The Rust port of `src/PiuLink.Host.Core/WakeOnLan/`.

#![forbid(unsafe_code)]

use std::collections::HashSet;

/// Port of `ParseWakeArmedDevices` (`src/PiuLink.Host.Core/WakeOnLan/WakeOnLanService.cs:73`).
pub fn parse_wake_armed_devices(output: String) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for raw_line in output.split(['\r', '\n']) {
        let line = raw_line.trim();
        if line.is_empty() || line.eq_ignore_ascii_case("NONE") {
            continue;
        }
        // C# StringComparer.OrdinalIgnoreCase uses simple Unicode case folding / uppercasing.
        let key = line.to_uppercase();
        if seen.insert(key) {
            result.push(line.to_string());
        }
    }
    Ok(result)
}
