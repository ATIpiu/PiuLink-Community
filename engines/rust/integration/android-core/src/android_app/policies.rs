//! Pure-Rust Android streaming, codec, bitrate, display & touch policies.
//! 1:1 port of `AutoCodecPolicy`, `AutoBitratePolicy`, and `TouchpadDelta`.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

const FULL_HD_PIXELS: u64 = 1920 * 1080;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayMode {
    pub width: i32,
    pub height: i32,
    pub fps: i32,
}

pub fn is_tailscale_address(host: &str) -> bool {
    let mut value = host.trim();
    if value.is_empty() {
        return false;
    }
    if value.to_ascii_lowercase().ends_with(".ts.net") {
        return true;
    }
    if value.starts_with('[') && value.ends_with(']') && value.len() > 2 {
        value = &value[1..value.len() - 1];
    }
    if !value.contains(':') && !value.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return false;
    }
    match value.parse::<IpAddr>() {
        Ok(IpAddr::V4(v4)) => {
            let o = v4.octets();
            o[0] == 100 && (64..=127).contains(&o[1])
        }
        Ok(IpAddr::V6(v6)) => {
            let o = v6.octets();
            o[0] == 0xfd
                && o[1] == 0x7a
                && o[2] == 0x11
                && o[3] == 0x5c
                && o[4] == 0xa1
                && o[5] == 0xe0
        }
        Err(_) => false,
    }
}

pub fn prefer_av1(host: &str, width: i32, height: i32, metered_network: bool) -> bool {
    let pixels = (width.max(0) as u64).saturating_mul(height.max(0) as u64);
    metered_network || pixels > FULL_HD_PIXELS || is_tailscale_address(host)
}

pub fn fit_tv_output(stream: DisplayMode, outputs: &[DisplayMode]) -> DisplayMode {
    if stream.width <= 0 || stream.height <= 0 {
        return stream;
    }
    let mut best_scale = 0.0_f64;
    let mut best_fps = 0_i32;
    for output in outputs {
        if output.width <= 0 || output.height <= 0 || output.fps <= 0 {
            continue;
        }
        let fps = stream.fps.min(output.fps);
        let scale = 1.0_f64.min(
            (output.width as f64 / stream.width as f64)
                .min(output.height as f64 / stream.height as f64),
        );
        if fps > best_fps || (fps == best_fps && scale > best_scale) {
            best_fps = fps;
            best_scale = scale;
        }
    }
    if best_fps == 0 || (best_scale == 1.0 && best_fps == stream.fps) {
        return stream;
    }
    let w = (((stream.width as f64 * best_scale) as i32) & !1).max(2);
    let h = (((stream.height as f64 * best_scale) as i32) & !1).max(2);
    DisplayMode {
        width: w,
        height: h,
        fps: best_fps,
    }
}

pub fn physical_mode(
    route: &str,
    width: i32,
    height: i32,
    configured_fps: i32,
    automatic: bool,
    preference: &str,
    save_data: bool,
) -> DisplayMode {
    let preferred_fps = if configured_fps > 0 { configured_fps } else { 60 };
    if !automatic || route == "local" || width <= 0 || height <= 0 {
        return DisplayMode {
            width,
            height,
            fps: preferred_fps,
        };
    }
    let saving = preference == "stable" || (route == "metered" && save_data);
    let quality = !saving && preference == "quality";
    let long_edge = if saving {
        1280
    } else if quality {
        2560
    } else {
        1920
    };
    let short_edge = if saving {
        720
    } else if quality {
        1440
    } else {
        1080
    };
    let scale = 1.0_f64.min(
        (long_edge as f64 / width.max(height) as f64)
            .min(short_edge as f64 / width.min(height) as f64),
    );
    let w = (((width as f64 * scale) as i32) & !1).max(2);
    let h = (((height as f64 * scale) as i32) & !1).max(2);
    let fps = if quality {
        preferred_fps
    } else {
        preferred_fps.min(30)
    };
    DisplayMode {
        width: w,
        height: h,
        fps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tailscale_detection_matches_java() {
        assert!(is_tailscale_address("100.64.0.1"));
        assert!(is_tailscale_address("100.127.255.254"));
        assert!(!is_tailscale_address("192.168.1.8"));
        assert!(is_tailscale_address("pc.tail1234.ts.net"));
        assert!(is_tailscale_address("[fd7a:115c:a1e0::1]"));
    }

    #[test]
    fn physical_mode_clamps_non_local() {
        let m = physical_mode("metered", 3840, 2160, 60, true, "balanced", true);
        assert_eq!(m, DisplayMode { width: 1280, height: 720, fps: 30 });
    }
}
