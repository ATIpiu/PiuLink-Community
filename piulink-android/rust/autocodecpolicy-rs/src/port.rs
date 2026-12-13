//! The Rust port of `com.limelight.piulink.AutoCodecPolicy`.

#![forbid(unsafe_code)]

use std::net::IpAddr;

const FULL_HD_PIXELS: i64 = 1920 * 1080;

fn java_trim(s: &str) -> &str {
    s.trim_matches(|c: char| (c as u32) <= 0x20)
}

fn is_tailscale_address(host: &str) -> bool {
    let mut value = java_trim(host);
    if value.to_ascii_lowercase().ends_with(".ts.net") {
        return true;
    }
    if value.starts_with('[') && value.ends_with(']') && value.len() >= 2 {
        value = &value[1..value.len() - 1];
    }
    if !value.contains(':')
        && (value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
    {
        return false;
    }
    let Ok(addr) = value.parse::<IpAddr>() else {
        return false;
    };
    match addr {
        IpAddr::V4(v4) => {
            let [first, second, ..] = v4.octets();
            first == 100 && (64..=127).contains(&second)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                let [first, second, ..] = v4.octets();
                return first == 100 && (64..=127).contains(&second);
            }
            let b = v6.octets();
            b[0] == 0xfd
                && b[1] == 0x7a
                && b[2] == 0x11
                && b[3] == 0x5c
                && b[4] == 0xa1
                && b[5] == 0xe0
        }
    }
}

/// Port of `preferAv1`.
pub fn prefer_av1(
    host: String,
    width: i64,
    height: i64,
    metered_network: bool,
) -> Result<bool, String> {
    let w = width as i32 as i64;
    let h = height as i32 as i64;
    Ok(metered_network || w.wrapping_mul(h) > FULL_HD_PIXELS || is_tailscale_address(&host))
}
