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
    fn prefer_av1_matrix_covers_local_resolution_metered_and_tailscale() {
        // Local LAN at or below Full HD (1920x1080) on unmetered network: stays on H.264/HEVC.
        assert!(!prefer_av1("192.168.1.20", 1920, 1080, false));
        assert!(!prefer_av1("192.168.1.20", 1080, 1920, false)); // Portrait 1080p == FULL_HD_PIXELS
        assert!(!prefer_av1("192.168.1.20", 1280, 720, false));
        assert!(!prefer_av1("192.168.1.20", 0, 0, false));
        assert!(!prefer_av1("192.168.1.20", -1920, -1080, false));
        assert!(!prefer_av1("", 1920, 1080, false));
        assert!(!prefer_av1("localhost", 1920, 1080, false));

        // High-resolution (> FULL_HD_PIXELS) triggers AV1 even on unmetered LAN.
        assert!(prefer_av1("192.168.1.20", 1921, 1080, false));
        assert!(prefer_av1("192.168.1.20", 1920, 1081, false));
        assert!(prefer_av1("192.168.1.20", 2560, 1440, false));
        assert!(prefer_av1("192.168.1.20", 3840, 2160, false));

        // Metered network toggle triggers AV1 regardless of resolution or LAN host.
        assert!(prefer_av1("192.168.1.20", 1920, 1080, true));
        assert!(prefer_av1("192.168.1.20", 1280, 720, true));
        assert!(prefer_av1("", 0, 0, true));

        // Tailscale overlay (CGNAT IPv4, fd7a:115c:a1e0::/48 IPv6, MagicDNS .ts.net) triggers AV1.
        assert!(prefer_av1("100.64.0.1", 1920, 1080, false));
        assert!(prefer_av1("100.100.20.30", 1920, 1080, false));
        assert!(prefer_av1("100.127.255.254", 1280, 720, false));
        assert!(prefer_av1("fd7a:115c:a1e0::20", 1920, 1080, false));
        assert!(prefer_av1("[fd7a:115c:a1e0::1]", 1280, 720, false));
        assert!(prefer_av1("gaming-pc.tail123.ts.net", 1920, 1080, false));
        assert!(prefer_av1("  GAMING-PC.TAIL123.TS.NET  ", 1280, 720, false));

        // Near-Tailscale addresses outside CGNAT / ULA prefix / MagicDNS suffix stay false.
        assert!(!prefer_av1("100.63.255.255", 1920, 1080, false));
        assert!(!prefer_av1("100.128.0.1", 1920, 1080, false));
        assert!(!prefer_av1("fd7a:115c:a1e1::1", 1920, 1080, false));
        assert!(!prefer_av1("pc.ts.net.example.com", 1920, 1080, false));
    }

    #[test]
    fn fit_tv_output_standard_1080p_and_4k_modes() {
        let full_hd_60 = DisplayMode { width: 1920, height: 1080, fps: 60 };
        let uhd_30 = DisplayMode { width: 3840, height: 2160, fps: 30 };
        let uhd_60 = DisplayMode { width: 3840, height: 2160, fps: 60 };
        let hd_60 = DisplayMode { width: 1280, height: 720, fps: 60 };

        // 4K@60 stream with [4K@30, 1080p@60] prefers higher fps (60) and scales to 1080p@60.
        assert_eq!(fit_tv_output(uhd_60, &[uhd_30, full_hd_60]), full_hd_60);

        // 4K@60 stream with [1080p@60, 4K@60] keeps exact 4K@60 without downscaling.
        assert_eq!(fit_tv_output(uhd_60, &[full_hd_60, uhd_60]), uhd_60);

        // Equal fps tie-break picks the larger scale (1080p@60 over 720p@60).
        assert_eq!(fit_tv_output(uhd_60, &[hd_60, full_hd_60]), full_hd_60);

        // Smaller/slower stream (720p@30) on 1080p@60 TV is never upscaled or boosted.
        let remote_720p30 = DisplayMode { width: 1280, height: 720, fps: 30 };
        assert_eq!(fit_tv_output(remote_720p30, &[full_hd_60]), remote_720p30);

        // Same resolution but higher stream fps (1080p@120) is clamped to TV 60 fps.
        let full_hd_120 = DisplayMode { width: 1920, height: 1080, fps: 120 };
        assert_eq!(fit_tv_output(full_hd_120, &[full_hd_60]), full_hd_60);
    }

    #[test]
    fn fit_tv_output_ultra_tall_ultra_wide_and_odd_dimensions() {
        let full_hd_60 = DisplayMode { width: 1920, height: 1080, fps: 60 };
        let hd_60 = DisplayMode { width: 1280, height: 720, fps: 60 };

        // Ultra-tall portrait 1080x1920@60 into 1920x1080@60 preserves aspect and aligns even width (606).
        let portrait = DisplayMode { width: 1080, height: 1920, fps: 60 };
        assert_eq!(
            fit_tv_output(portrait, &[full_hd_60]),
            DisplayMode { width: 606, height: 1080, fps: 60 }
        );

        // Ultra-wide 32:9 (5120x1440@60) into 1920x1080@60 scales width to 1920, height to 540.
        let super_ultrawide = DisplayMode { width: 5120, height: 1440, fps: 60 };
        assert_eq!(
            fit_tv_output(super_ultrawide, &[full_hd_60]),
            DisplayMode { width: 1920, height: 540, fps: 60 }
        );

        // Ultra-wide 21:9 (3440x1440@60) into 1920x1080@60 truncates odd height 803 down to even 802.
        let ultrawide = DisplayMode { width: 3440, height: 1440, fps: 60 };
        assert_eq!(
            fit_tv_output(ultrawide, &[full_hd_60]),
            DisplayMode { width: 1920, height: 802, fps: 60 }
        );

        // Odd source dimensions downscaled into 720p always produce even width and height.
        let odd_stream = DisplayMode { width: 1921, height: 1081, fps: 60 };
        let fitted_odd = fit_tv_output(odd_stream, &[hd_60]);
        assert_eq!(fitted_odd.width % 2, 0);
        assert_eq!(fitted_odd.height % 2, 0);
        assert!(fitted_odd.width <= 1280 && fitted_odd.height <= 720);
        assert_eq!(fitted_odd.fps, 60);

        // Odd source dimensions with scale == 1.0 but fps clamped also align to even dimensions.
        let odd_high_fps = DisplayMode { width: 1921, height: 1081, fps: 120 };
        let odd_tv = DisplayMode { width: 1921, height: 1081, fps: 60 };
        assert_eq!(
            fit_tv_output(odd_high_fps, &[odd_tv]),
            DisplayMode { width: 1920, height: 1080, fps: 60 }
        );

        // Extreme aspect ratio clamps minimum dimension to 2 (never 0).
        let extreme_wide = DisplayMode { width: 10000, height: 4, fps: 60 };
        let small_tv = DisplayMode { width: 100, height: 100, fps: 60 };
        assert_eq!(
            fit_tv_output(extreme_wide, &[small_tv]),
            DisplayMode { width: 100, height: 2, fps: 60 }
        );
    }

    #[test]
    fn fit_tv_output_boundary_and_invalid_inputs() {
        let valid_stream = DisplayMode { width: 3840, height: 2160, fps: 60 };
        let full_hd_60 = DisplayMode { width: 1920, height: 1080, fps: 60 };

        // Empty output list returns stream unchanged.
        assert_eq!(fit_tv_output(valid_stream, &[]), valid_stream);

        // All invalid TV outputs (zero/negative width, height, or fps) are ignored -> unchanged.
        let invalid_outputs = [
            DisplayMode { width: 0, height: 1080, fps: 60 },
            DisplayMode { width: 1920, height: 0, fps: 60 },
            DisplayMode { width: 1920, height: 1080, fps: 0 },
            DisplayMode { width: -1920, height: 1080, fps: 60 },
            DisplayMode { width: 1920, height: -1080, fps: -30 },
        ];
        assert_eq!(fit_tv_output(valid_stream, &invalid_outputs), valid_stream);

        // Invalid outputs mixed with a valid output still select the valid output.
        let mixed = [
            DisplayMode { width: 0, height: 0, fps: 120 },
            full_hd_60,
            DisplayMode { width: 3840, height: 2160, fps: 0 },
        ];
        assert_eq!(fit_tv_output(valid_stream, &mixed), full_hd_60);

        // Zero or negative stream dimensions return stream unchanged immediately.
        let zero_w = DisplayMode { width: 0, height: 1080, fps: 60 };
        let neg_h = DisplayMode { width: 1920, height: -1, fps: 60 };
        assert_eq!(fit_tv_output(zero_w, &[full_hd_60]), zero_w);
        assert_eq!(fit_tv_output(neg_h, &[full_hd_60]), neg_h);

        // Non-positive stream fps results in best_fps == 0 -> returns stream unchanged.
        let zero_fps = DisplayMode { width: 3840, height: 2160, fps: 0 };
        assert_eq!(fit_tv_output(zero_fps, &[full_hd_60]), zero_fps);
    }

    #[test]
    fn physical_mode_clamps_non_local() {
        let m = physical_mode("metered", 3840, 2160, 60, true, "balanced", true);
        assert_eq!(m, DisplayMode { width: 1280, height: 720, fps: 30 });
    }
}
