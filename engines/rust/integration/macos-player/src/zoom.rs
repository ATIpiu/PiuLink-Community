//! Client-side viewport zoom state (`100%`, `125%`, `150%`, `200%`) and
//! aspect-preserving video rect / pointer coordinate mapping.
//!
//! The exact same geometry math is mirrored in `native/macos_player_bridge.m`
//! (`PLPlayerView -videoContentRect` and `-emitMouseMove:`) so that mouse
//! clicks stay 100% aligned with the rendered video at every zoom level.

/// Supported viewport zoom presets in integer percentage.
pub const ZOOM_LEVELS: [u16; 4] = [100, 125, 150, 200];

/// Default (unzoomed) viewport zoom percentage.
pub const DEFAULT_ZOOM_PERCENT: u16 = 100;

/// Client-side viewport zoom level constrained to [`ZOOM_LEVELS`].
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct ViewportZoom {
    percent: u16,
}

impl Default for ViewportZoom {
    fn default() -> Self {
        Self {
            percent: DEFAULT_ZOOM_PERCENT,
        }
    }
}

impl ViewportZoom {
    /// Parses an exact supported zoom percentage (`100`, `125`, `150`, or `200`).
    pub const fn from_percent(percent: u16) -> Option<Self> {
        match percent {
            100 | 125 | 150 | 200 => Some(Self { percent }),
            _ => None,
        }
    }

    /// Snaps any percentage to the nearest supported zoom level in [`ZOOM_LEVELS`].
    pub fn snap_percent(percent: u16) -> Self {
        let mut best = ZOOM_LEVELS[0];
        let mut best_dist = percent.abs_diff(best);
        for &lvl in &ZOOM_LEVELS[1..] {
            let dist = percent.abs_diff(lvl);
            if dist < best_dist {
                best = lvl;
                best_dist = dist;
            }
        }
        Self { percent: best }
    }

    pub const fn percent(self) -> u16 {
        self.percent
    }

    pub fn scale(self) -> f64 {
        f64::from(self.percent) / 100.0
    }

    pub const fn is_zoomed(self) -> bool {
        self.percent != DEFAULT_ZOOM_PERCENT
    }

    /// Steps to the next higher zoom preset, saturating at `200%`.
    pub fn zoom_in(self) -> Self {
        for &lvl in &ZOOM_LEVELS {
            if lvl > self.percent {
                return Self { percent: lvl };
            }
        }
        Self {
            percent: *ZOOM_LEVELS.last().unwrap(),
        }
    }

    /// Steps to the next lower zoom preset, saturating at `100%`.
    pub fn zoom_out(self) -> Self {
        for &lvl in ZOOM_LEVELS.iter().rev() {
            if lvl < self.percent {
                return Self { percent: lvl };
            }
        }
        Self::default()
    }

    /// Resets zoom back to `100%`.
    pub const fn reset(self) -> Self {
        Self {
            percent: DEFAULT_ZOOM_PERCENT,
        }
    }

    pub fn label(self) -> String {
        format!("{}%", self.percent)
    }
}

/// Rendered video rectangle in AppKit view coordinates (origin at bottom-left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Computes the rendered video rectangle inside a view of `(view_w, view_h)`
/// for a video stream of `(video_w, video_h)` at `zoom`.
///
/// Mirrors `PLPlayerView -videoContentRect` in `native/macos_player_bridge.m`.
pub fn compute_video_content_rect(
    view_w: f64,
    view_h: f64,
    video_w: i32,
    video_h: i32,
    zoom: ViewportZoom,
) -> VideoRect {
    let bw = if view_w > 1.0 { view_w } else { 1.0 };
    let bh = if view_h > 1.0 { view_h } else { 1.0 };
    let vw = if video_w > 0 { f64::from(video_w) } else { bw };
    let vh = if video_h > 0 { f64::from(video_h) } else { bh };
    let scale = (bw / vw).min(bh / vh) * zoom.scale();
    let rw = (vw * scale).max(1.0);
    let rh = (vh * scale).max(1.0);
    let rx = (bw - rw) * 0.5;
    let ry = (bh - rh) * 0.5;
    VideoRect {
        x: rx,
        y: ry,
        width: rw,
        height: rh,
    }
}

/// Remote absolute pointer coordinates (origin at top-left, inclusive `0..ref-1`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappedMousePosition {
    pub x: i32,
    pub y: i32,
    pub ref_width: i32,
    pub ref_height: i32,
}

/// Maps a local AppKit view point `(loc_x, loc_y)` (origin at bottom-left) to
/// remote absolute mouse coordinates, accounting for letterboxing and viewport zoom.
///
/// Mirrors `PLPlayerView -emitMouseMove:` in `native/macos_player_bridge.m`.
pub fn map_view_point_to_remote_mouse(
    loc_x: f64,
    loc_y: f64,
    view_w: f64,
    view_h: f64,
    video_w: i32,
    video_h: i32,
    zoom: ViewportZoom,
) -> MappedMousePosition {
    let vr = compute_video_content_rect(view_w, view_h, video_w, video_h, zoom);
    let nx = ((loc_x - vr.x) / vr.width).clamp(0.0, 1.0);
    let ny = (1.0 - ((loc_y - vr.y) / vr.height)).clamp(0.0, 1.0);
    let ref_w = if video_w > 0 {
        video_w
    } else {
        vr.width as i32
    }
    .max(1);
    let ref_h = if video_h > 0 {
        video_h
    } else {
        vr.height as i32
    }
    .max(1);
    let x = (nx * f64::from(ref_w - 1)).round() as i32;
    let y = (ny * f64::from(ref_h - 1)).round() as i32;
    MappedMousePosition {
        x,
        y,
        ref_width: ref_w,
        ref_height: ref_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn zoom_state_stepping_snapping_and_reset() {
        let z = ViewportZoom::default();
        assert_eq!(z.percent(), 100);
        assert!(!z.is_zoomed());
        assert_eq!(z.label(), "100%");
        assert!(approx_eq(z.scale(), 1.0));

        // Step up through 100 -> 125 -> 150 -> 200 -> 200 (saturates)
        let z = z.zoom_in();
        assert_eq!(z.percent(), 125);
        assert!(z.is_zoomed());
        let z = z.zoom_in();
        assert_eq!(z.percent(), 150);
        let z = z.zoom_in();
        assert_eq!(z.percent(), 200);
        assert_eq!(z.zoom_in().percent(), 200);

        // Step down through 200 -> 150 -> 125 -> 100 -> 100 (saturates)
        let z = z.zoom_out();
        assert_eq!(z.percent(), 150);
        let z = z.zoom_out();
        assert_eq!(z.percent(), 125);
        let z = z.zoom_out();
        assert_eq!(z.percent(), 100);
        assert_eq!(z.zoom_out().percent(), 100);

        // Reset from any level returns 100%
        assert_eq!(ViewportZoom::from_percent(150).unwrap().reset().percent(), 100);
        assert_eq!(ViewportZoom::from_percent(200).unwrap().reset().percent(), 100);

        // Exact parser accepts only supported presets
        for &lvl in &ZOOM_LEVELS {
            assert_eq!(ViewportZoom::from_percent(lvl).map(ViewportZoom::percent), Some(lvl));
        }
        assert_eq!(ViewportZoom::from_percent(90), None);
        assert_eq!(ViewportZoom::from_percent(110), None);
        assert_eq!(ViewportZoom::from_percent(300), None);

        // Snap maps arbitrary values to nearest preset
        assert_eq!(ViewportZoom::snap_percent(50).percent(), 100);
        assert_eq!(ViewportZoom::snap_percent(112).percent(), 100);
        assert_eq!(ViewportZoom::snap_percent(113).percent(), 125);
        assert_eq!(ViewportZoom::snap_percent(138).percent(), 150);
        assert_eq!(ViewportZoom::snap_percent(176).percent(), 200);
        assert_eq!(ViewportZoom::snap_percent(400).percent(), 200);
    }

    #[test]
    fn video_rect_scales_around_viewport_center_for_all_zoom_levels() {
        // Exact 16:9 match: 1280x720 view, 1920x1080 stream
        for &lvl in &ZOOM_LEVELS {
            let z = ViewportZoom::from_percent(lvl).unwrap();
            let rect = compute_video_content_rect(1280.0, 720.0, 1920, 1080, z);
            let s = f64::from(lvl) / 100.0;
            assert!(approx_eq(rect.width, 1280.0 * s));
            assert!(approx_eq(rect.height, 720.0 * s));
            // Center of video rect always equals center of view (640, 360)
            assert!(approx_eq(rect.x + rect.width * 0.5, 640.0));
            assert!(approx_eq(rect.y + rect.height * 0.5, 360.0));
        }

        // Letterboxed 16:9 stream in 16:10 view (1280x800) at 100% and 150%
        let r100 = compute_video_content_rect(1280.0, 800.0, 1920, 1080, ViewportZoom::default());
        assert!(approx_eq(r100.x, 0.0));
        assert!(approx_eq(r100.y, 40.0));
        assert!(approx_eq(r100.width, 1280.0));
        assert!(approx_eq(r100.height, 720.0));

        let r150 = compute_video_content_rect(
            1280.0,
            800.0,
            1920,
            1080,
            ViewportZoom::from_percent(150).unwrap(),
        );
        assert!(approx_eq(r150.width, 1920.0));
        assert!(approx_eq(r150.height, 1080.0));
        assert!(approx_eq(r150.x, -320.0));
        assert!(approx_eq(r150.y, -140.0));
    }

    #[test]
    fn mouse_coordinate_mapping_stays_accurate_while_zoomed() {
        let z100 = ViewportZoom::default();
        let z200 = ViewportZoom::from_percent(200).unwrap();

        // At 100% on 1280x720 view with 1920x1080 stream:
        // AppKit origin is bottom-left, remote origin is top-left.
        let top_left = map_view_point_to_remote_mouse(0.0, 720.0, 1280.0, 720.0, 1920, 1080, z100);
        assert_eq!(top_left, MappedMousePosition { x: 0, y: 0, ref_width: 1920, ref_height: 1080 });

        let bottom_right = map_view_point_to_remote_mouse(1280.0, 0.0, 1280.0, 720.0, 1920, 1080, z100);
        assert_eq!(
            bottom_right,
            MappedMousePosition { x: 1919, y: 1079, ref_width: 1920, ref_height: 1080 }
        );

        // At 200% centered zoom, the visible window covers [25%, 75%] of both X and Y.
        // Center of view (640, 360) still maps to remote center.
        let center_200 = map_view_point_to_remote_mouse(640.0, 360.0, 1280.0, 720.0, 1920, 1080, z200);
        assert_eq!(center_200.x, (0.5 * 1919.0f64).round() as i32);
        assert_eq!(center_200.y, (0.5 * 1079.0f64).round() as i32);

        // Top-left corner of view (0, 720) maps to (25%, 25%) of remote screen.
        let tl_200 = map_view_point_to_remote_mouse(0.0, 720.0, 1280.0, 720.0, 1920, 1080, z200);
        assert_eq!(tl_200.x, (0.25 * 1919.0f64).round() as i32);
        assert_eq!(tl_200.y, (0.25 * 1079.0f64).round() as i32);

        // Bottom-right corner of view (1280, 0) maps to (75%, 75%) of remote screen.
        let br_200 = map_view_point_to_remote_mouse(1280.0, 0.0, 1280.0, 720.0, 1920, 1080, z200);
        assert_eq!(br_200.x, (0.75 * 1919.0f64).round() as i32);
        assert_eq!(br_200.y, (0.75 * 1079.0f64).round() as i32);

        // Arbitrary point at 125% zoom on letterboxed 16:10 view (1280x800, 1920x1080 stream):
        // vr = (-160, -50, 1600, 900). Clicking view (640, 400) -> center (0.5, 0.5).
        // Clicking view (240, 625) -> nx = (240 - (-160))/1600 = 400/1600 = 0.25,
        // ny = 1 - (625 - (-50))/900 = 1 - 675/900 = 0.25.
        let z125 = ViewportZoom::from_percent(125).unwrap();
        let pt_125 = map_view_point_to_remote_mouse(240.0, 625.0, 1280.0, 800.0, 1920, 1080, z125);
        assert_eq!(pt_125.x, (0.25 * 1919.0f64).round() as i32);
        assert_eq!(pt_125.y, (0.25 * 1079.0f64).round() as i32);
    }

    #[test]
    fn mouse_mapping_clamps_outside_letterbox_bars() {
        // 16:9 stream in 16:10 view (1280x800) at 100%: video occupies y in [40, 760].
        let above = map_view_point_to_remote_mouse(640.0, 795.0, 1280.0, 800.0, 1920, 1080, ViewportZoom::default());
        assert_eq!(above.y, 0);
        let below = map_view_point_to_remote_mouse(640.0, 5.0, 1280.0, 800.0, 1920, 1080, ViewportZoom::default());
        assert_eq!(below.y, 1079);
    }
}
