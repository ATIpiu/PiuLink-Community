//! The Rust port of `src/main/java/com/limelight/piulink/NetworkPathClassifier.java`.

#![forbid(unsafe_code)]

use std::net::Ipv6Addr;

fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c as u32) <= 0x20)
}

fn parse_java_ipv4(s: &str) -> Option<[u8; 4]> {
    if s.is_empty() || s.starts_with('.') || s.ends_with('.') {
        return None;
    }
    let parts: Vec<&str> = s.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut nums: Vec<u64> = Vec::with_capacity(parts.len());
    for p in &parts {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        nums.push(p.parse::<u64>().ok()?);
    }
    match nums.len() {
        1 => {
            let v = nums[0];
            if v > 0xFFFF_FFFF {
                return None;
            }
            Some((v as u32).to_be_bytes())
        }
        2 => {
            if nums[0] > 0xFF || nums[1] > 0x00FF_FFFF {
                return None;
            }
            Some([
                nums[0] as u8,
                ((nums[1] >> 16) & 0xFF) as u8,
                ((nums[1] >> 8) & 0xFF) as u8,
                (nums[1] & 0xFF) as u8,
            ])
        }
        3 => {
            if nums[0] > 0xFF || nums[1] > 0xFF || nums[2] > 0xFFFF {
                return None;
            }
            Some([
                nums[0] as u8,
                nums[1] as u8,
                ((nums[2] >> 8) & 0xFF) as u8,
                (nums[2] & 0xFF) as u8,
            ])
        }
        4 => {
            if nums.iter().any(|&n| n > 0xFF) {
                return None;
            }
            Some([nums[0] as u8, nums[1] as u8, nums[2] as u8, nums[3] as u8])
        }
        _ => None,
    }
}

fn classify_ipv4(bytes: [u8; 4]) -> &'static str {
    if bytes[0] == 100 && (64..=127).contains(&bytes[1]) {
        "TAILSCALE_MANAGED"
    } else {
        "IPV4_DIRECT"
    }
}

fn classify_ipv6(bytes: [u8; 16]) -> &'static str {
    let tailscale = bytes[0] == 0xfd
        && bytes[1] == 0x7a
        && bytes[2] == 0x11
        && bytes[3] == 0x5c
        && bytes[4] == 0xa1
        && bytes[5] == 0xe0;
    if tailscale {
        "TAILSCALE_MANAGED"
    } else {
        "IPV6_DIRECT"
    }
}

/// Port of `isTailscaleManaged` (`src/main/java/com/limelight/piulink/NetworkPathClassifier.java:25`).
pub fn is_tailscale_managed(host: String) -> Result<bool, String> {
    Ok(classify_name(host)? == "TAILSCALE_MANAGED")
}

/// Port of `classifyName` (`src/main/java/com/limelight/piulink/NetworkPathClassifier.java:29`).
pub fn classify_name(host: String) -> Result<String, String> {
    let mut value = java_trim(&host);
    if value.is_empty() {
        return Ok("HOSTNAME_UNKNOWN".to_string());
    }
    if value.to_lowercase().ends_with(".ts.net") {
        return Ok("TAILSCALE_MANAGED".to_string());
    }
    if value.starts_with('[') && value.ends_with(']') && value.len() >= 2 {
        value = &value[1..value.len() - 1];
    }

    let is_ipv4_chars = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if !value.contains(':') && !is_ipv4_chars {
        return Ok("HOSTNAME_UNKNOWN".to_string());
    }

    if !value.contains(':') {
        if let Some(octets) = parse_java_ipv4(value) {
            return Ok(classify_ipv4(octets).to_string());
        }
        return Ok("HOSTNAME_UNKNOWN".to_string());
    }

    // IPv6 literal (optionally with %zone)
    let addr_part = match value.split_once('%') {
        Some((addr, zone)) if !zone.is_empty() => addr,
        Some(_) => return Ok("HOSTNAME_UNKNOWN".to_string()),
        None => value,
    };
    if let Ok(v6) = addr_part.parse::<Ipv6Addr>() {
        if let Some(v4) = v6.to_ipv4_mapped() {
            return Ok(classify_ipv4(v4.octets()).to_string());
        }
        return Ok(classify_ipv6(v6.octets()).to_string());
    }

    Ok("HOSTNAME_UNKNOWN".to_string())
}
