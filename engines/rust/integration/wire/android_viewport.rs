use std::{ffi::c_void, mem, ptr};

const MAX_ZOOM: f32 = 16.0;

#[repr(C)]
struct Viewport {
    // The first four floats are the transform read by Android's view adapter.
    scale: f32,
    x: f32,
    y: f32,
    zoom: f32,
    width: f32,
    height: f32,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    manual_x: f32,
    manual_y: f32,
    caret_x: f32,
    caret_y: f32,
    pointer_x: f32,
    pointer_y: f32,
    keyboard: bool,
    center_caret: bool,
    keep_keyboard_zoom: bool,
    keyboard_manual_zoom: bool,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            scale: 1.0,
            x: 0.0,
            y: 0.0,
            zoom: 1.0,
            width: 0.0,
            height: 0.0,
            left: 0.0,
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            manual_x: 0.0,
            manual_y: 0.0,
            caret_x: f32::NAN,
            caret_y: 0.0,
            pointer_x: f32::NAN,
            pointer_y: 0.0,
            keyboard: false,
            center_caret: false,
            keep_keyboard_zoom: false,
            keyboard_manual_zoom: false,
        }
    }
}

impl Viewport {
    fn capture_changed(&mut self) {
        self.pointer_x = f32::NAN;
        self.caret_x = f32::NAN;
        self.center_caret = true;
        self.manual_x = (self.left + self.right - self.width * self.zoom) / 2.0;
        self.manual_y = (self.top + self.bottom - self.height * self.zoom) / 2.0;
        self.update();
    }

    fn move_pointer(&mut self, dx: f32, dy: f32) -> bool {
        if self.keyboard
            || self.zoom <= 1.0
            || self.pointer_x.is_nan()
            || (dx == 0.0 && dy == 0.0)
            || !dx.is_finite()
            || !dy.is_finite()
        {
            return false;
        }
        self.position(
            (self.pointer_x + dx).clamp(0.0, 1.0),
            (self.pointer_y + dy).clamp(0.0, 1.0),
            false,
        );
        true
    }

    fn layout(&mut self, bounds: [f32; 6], ime: bool) {
        let [w, h, l, t, r, b] = bounds;
        if !bounds.iter().all(|value| value.is_finite()) || w <= 0.0 || h <= 0.0 || r <= l || b <= t
        {
            return;
        }
        if self.keyboard != ime {
            self.caret_x = f32::NAN;
            if !ime {
                self.pointer_x = f32::NAN;
            }
            self.center_caret = true;
            self.keyboard_manual_zoom = false;
        }
        if self.width != w || self.height != h || self.bottom != b {
            self.center_caret = true;
        }
        self.width = w;
        self.height = h;
        self.left = l;
        self.top = t;
        self.right = r;
        self.bottom = b;
        self.keyboard = ime;
        self.update();
    }

    fn pinch(&mut self, factor: f32, anchor_x: f32, anchor_y: f32) {
        if self.width <= 0.0
            || self.scale <= 0.0
            || factor <= 0.0
            || !factor.is_finite()
            || !anchor_x.is_finite()
            || !anchor_y.is_finite()
        {
            return;
        }
        // While the keyboard is open without keep-zoom, the displayed scale can
        // differ from the saved zoom. Start a manual gesture from what is shown.
        let auto_keyboard = self.keyboard && !self.keep_keyboard_zoom && !self.keyboard_manual_zoom;
        let next = (self.scale * factor).clamp(1.0, MAX_ZOOM);
        self.manual_x = anchor_x - (anchor_x - self.x) * next / self.scale;
        self.manual_y = anchor_y - (anchor_y - self.y) * next / self.scale;
        self.zoom = next;
        if auto_keyboard {
            self.keyboard_manual_zoom = true;
        }
        if self.zoom == 1.0 {
            if self.keyboard && !self.keep_keyboard_zoom {
                // Match the keyboard's minimum auto-sized view while it is open.
                self.manual_x = (self.left + self.right - self.width) / 2.0;
                self.manual_y = (self.top + self.bottom - self.height) / 2.0;
            } else {
                self.manual_x = 0.0;
                self.manual_y = 0.0;
            }
        }
        self.pointer_x = f32::NAN;
        self.pointer_y = f32::NAN;
        self.update();
    }

    fn pan(&mut self, dx: f32, dy: f32) {
        if self.width <= 0.0 || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        if self.keyboard && !self.keep_keyboard_zoom && !self.keyboard_manual_zoom {
            // A plain pan on the auto-sized keyboard view must begin from the
            // displayed transform instead of silently editing saved state.
            if self.scale <= 1.0 {
                return;
            }
            self.zoom = self.scale;
            self.manual_x = self.x;
            self.manual_y = self.y;
            self.keyboard_manual_zoom = true;
        }
        if self.zoom <= 1.0 {
            return;
        }
        let base_x = if self.keyboard && self.keep_keyboard_zoom {
            self.x
        } else {
            self.manual_x
        };
        let base_y = if self.keyboard && self.keep_keyboard_zoom {
            self.y
        } else {
            self.manual_y
        };
        self.manual_x = bound_free(base_x + dx, self.width * self.zoom, self.left, self.right);
        self.manual_y = bound_free(base_y + dy, self.height * self.zoom, self.top, self.bottom);
        self.pointer_x = f32::NAN;
        self.pointer_y = f32::NAN;
        self.update();
    }

    fn pinch_and_pan(&mut self, factor: f32, anchor_x: f32, anchor_y: f32, dx: f32, dy: f32) {
        if self.width <= 0.0 || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        if self.scale > 0.0
            && factor > 0.0
            && factor.is_finite()
            && anchor_x.is_finite()
            && anchor_y.is_finite()
        {
            let auto_keyboard =
                self.keyboard && !self.keep_keyboard_zoom && !self.keyboard_manual_zoom;
            let next = (self.scale * factor).clamp(1.0, MAX_ZOOM);
            self.manual_x = anchor_x - (anchor_x - self.x) * next / self.scale;
            self.manual_y = anchor_y - (anchor_y - self.y) * next / self.scale;
            self.zoom = next;
            if auto_keyboard {
                self.keyboard_manual_zoom = true;
            }
            if self.zoom == 1.0 {
                if self.keyboard && !self.keep_keyboard_zoom {
                    self.manual_x = (self.left + self.right - self.width) / 2.0;
                    self.manual_y = (self.top + self.bottom - self.height) / 2.0;
                } else {
                    self.manual_x = 0.0;
                    self.manual_y = 0.0;
                }
            }
        }
        if self.zoom > 1.0 {
            self.manual_x = bound_free(self.manual_x + dx, self.width * self.zoom, self.left, self.right);
            self.manual_y = bound_free(self.manual_y + dy, self.height * self.zoom, self.top, self.bottom);
        }
        self.pointer_x = f32::NAN;
        self.pointer_y = f32::NAN;
        self.update();
    }

    fn position(&mut self, nx: f32, ny: f32, caret: bool) {
        if caret != self.keyboard || self.width <= 0.0 {
            return;
        }
        if !(0.0..=1.0).contains(&nx) || !(0.0..=1.0).contains(&ny) {
            if caret {
                self.caret_x = f32::NAN;
                self.center_caret = true;
                self.update();
            } else {
                self.pointer_x = f32::NAN;
            }
            return;
        }
        if caret {
            if self.caret_x.is_nan() {
                self.center_caret = true;
            }
            self.caret_x = nx;
            self.caret_y = ny;
        } else {
            if self.zoom > 1.0
                && !self.pointer_x.is_nan()
                && (self.pointer_x != nx || self.pointer_y != ny)
            {
                self.manual_x = follow(
                    self.x,
                    nx * self.width * self.zoom,
                    self.left,
                    self.right,
                    false,
                );
                self.manual_y = follow(
                    self.y,
                    ny * self.height * self.zoom,
                    self.top,
                    self.bottom,
                    false,
                );
            }
            self.pointer_x = nx;
            self.pointer_y = ny;
        }
        self.update();
    }

    fn update(&mut self) {
        if self.width <= 0.0 {
            return;
        }
        if self.keyboard && (self.keep_keyboard_zoom || self.keyboard_manual_zoom) {
            // Keep the user's current zoom and pan while the keyboard is open,
            // then continue from the displayed state after a manual gesture.
            self.scale = self.zoom;
            let w = self.width * self.scale;
            let h = self.height * self.scale;
            if self.zoom > 1.0 {
                self.x = bound_free(self.manual_x, w, self.left, self.right);
                self.y = bound_free(self.manual_y, h, self.top, self.bottom);
            } else {
                self.x = bound(self.manual_x, w, self.left, self.right);
                self.y = bound(self.manual_y, h, self.top, self.bottom);
            }
        } else if self.keyboard && !self.caret_x.is_finite() {
            // With keep-zoom off, opening the keyboard resets the presentation to
            // a stable full-width view instead of silently preserving the previous
            // zoom. Center on the last pointer (or screen center).
            let width_fit = (self.right - self.left) / self.width;
            self.scale = width_fit;
            let focus_x = if self.pointer_x.is_finite() {
                self.pointer_x
            } else {
                0.5
            };
            let focus_y = if self.pointer_x.is_finite() {
                self.pointer_y
            } else {
                0.5
            };
            let w = self.width * self.scale;
            let h = self.height * self.scale;
            self.x = bound(
                follow(self.x, focus_x * w, self.left, self.right, true),
                w,
                self.left,
                self.right,
            );
            self.y = bound(
                follow(self.y, focus_y * h, self.top, self.bottom, true),
                h,
                self.top,
                self.bottom,
            );
        } else if self.keyboard {
            // With keep-zoom off, a host caret gets a fixed comfortable zoom.
            // Using max(1.35, zoom) here made the internal zoom and displayed
            // scale diverge below 1.35, causing a jump on keyboard close.
            self.scale = 1.35;
            let w = self.width * self.scale;
            let h = self.height * self.scale;
            self.x = bound(
                follow(
                    self.x,
                    self.caret_x * w,
                    self.left,
                    self.right,
                    self.center_caret,
                ),
                w,
                self.left,
                self.right,
            );
            self.y = bound(
                follow(
                    self.y,
                    self.caret_y * h,
                    self.top,
                    self.bottom,
                    self.center_caret,
                ),
                h,
                self.top,
                self.bottom,
            );
            self.center_caret = false;
        } else {
            self.scale = self.zoom;
            let w = self.width * self.scale;
            let h = self.height * self.scale;
            if self.zoom > 1.0 {
                self.manual_x = bound_free(self.manual_x, w, self.left, self.right);
                self.manual_y = bound_free(self.manual_y, h, self.top, self.bottom);
            } else {
                self.manual_x = bound(self.manual_x, w, self.left, self.right);
                self.manual_y = bound(self.manual_y, h, self.top, self.bottom);
            }
            self.x = self.manual_x;
            self.y = self.manual_y;
        }
    }
}

fn follow(offset: f32, point: f32, start: f32, end: f32, center: bool) -> f32 {
    if center {
        return (start + end) / 2.0 - point;
    }
    let margin = (end - start) * 0.14;
    (start + margin - point).max((end - margin - point).min(offset))
}

fn bound(offset: f32, size: f32, start: f32, end: f32) -> f32 {
    if size <= end - start {
        return (start + end - size) / 2.0;
    }
    (end - size).max(start.min(offset))
}

fn bound_free(offset: f32, size: f32, start: f32, end: f32) -> f32 {
    let view_len = end - start;
    let min_visible = (view_len * 0.25).min(size * 0.5);
    let min_offset = start + min_visible - size;
    let max_offset = end - min_visible;
    if min_offset > max_offset {
        return (start + end - size) / 2.0;
    }
    offset.clamp(min_offset, max_offset)
}

#[no_mangle]
pub extern "C" fn pl_android_viewport_size() -> usize {
    mem::size_of::<Viewport>()
}

#[no_mangle]
pub extern "C" fn pl_android_viewport_approach(
    shown: f32,
    target: f32,
    elapsed_ms: f32,
    response_ms: f32,
) -> f32 {
    if !target.is_finite() {
        return if shown.is_finite() { shown } else { 0.0 };
    }
    if !shown.is_finite()
        || !elapsed_ms.is_finite()
        || !response_ms.is_finite()
        || response_ms <= 0.0
    {
        return target;
    }
    if elapsed_ms <= 0.0 {
        return shown;
    }
    let remaining = target - shown;
    if remaining.abs() <= 0.4 {
        return target;
    }
    target - remaining * f64::from(-elapsed_ms / response_ms).exp() as f32
}

/// # Safety
/// memory is an exclusive, suitably aligned storage block of the given size. Operation zero
/// initializes it. Subsequent operations reuse that storage. A non-init call provides six floats.
#[no_mangle]
pub unsafe extern "C" fn pl_android_viewport_update(
    memory: *mut c_void,
    size: usize,
    operation: i32,
    values: *const [f32; 6],
    flag: bool,
) -> bool {
    let viewport = memory.cast::<Viewport>();
    if viewport.is_null() || !viewport.is_aligned() || size != mem::size_of::<Viewport>() {
        return false;
    }
    if operation == 0 {
        ptr::write(viewport, Viewport::default());
        return true;
    }
    let Some(values) = values.as_ref() else {
        return false;
    };
    let [a, b, c, d, e, _] = *values;
    let viewport = &mut *viewport;
    match operation {
        1 => viewport.layout(*values, flag),
        2 => viewport.pinch(a, b, c),
        3 => viewport.position(a, b, flag),
        4 => return viewport.move_pointer(a, b),
        5 => viewport.capture_changed(),
        6 => viewport.pan(a, b),
        7 => {
            if flag && !viewport.keep_keyboard_zoom && viewport.keyboard
                && !viewport.keyboard_manual_zoom
            {
                viewport.zoom = viewport.scale.max(1.0);
                viewport.manual_x = viewport.x;
                viewport.manual_y = viewport.y;
            }
            viewport.keep_keyboard_zoom = flag;
            viewport.update();
        }
        8 => viewport.pinch_and_pan(a, b, c, d, e),
        _ => return false,
    }
    true
}

#[no_mangle]
pub extern "C" fn pl_android_pinch_classify(change: f32, travel: f64, slop: i32) -> i32 {
    let change = f64::from(change);
    let slop = f64::from(slop);
    if change.max(travel) < slop {
        0
    } else if change < slop || change < travel * 1.25 {
        1
    } else {
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_pan_and_frame_time() {
        let mut v = Viewport::default();
        v.layout([1000., 600., 0., 0., 1000., 600.], false);
        v.pinch(2., 500., 300.);
        assert!(!v.move_pointer(0.1, 0.));
        v.position(0.65, 0.5, false);
        let start = v.x;
        assert!(v.move_pointer(0.1, 0.));
        assert!(v.x < start);
        let first = pl_android_viewport_approach(start, v.x, 8., 24.);
        assert!(first < start && first > v.x);
        assert!(
            (pl_android_viewport_approach(start, v.x, 16., 24.)
                - pl_android_viewport_approach(first, v.x, 8., 24.))
            .abs()
                < 0.001
        );
        v.layout([1000., 600., 0., 0., 1000., 300.], true);
        assert!(!v.move_pointer(0.1, 0.));
    }

    #[test]
    fn caret_tracks_keyboard_and_restores_zoom() {
        let mut v = Viewport::default();
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        v.pinch(2., 300., 600.);
        let (x, y) = (v.x, v.y);
        v.layout([1200., 800., 0., 0., 1200., 400.], true);
        // Without a reported caret, manual IME keeps full-width scale instead of shrinking into letterboxes.
        assert!(v.scale >= 1.0);
        // Even if a ROM shrinks the video view vertically (e.g. adjustResize), manual IME scales up to fill width.
        let mut shrunk = Viewport::default();
        shrunk.layout([2400., 1080., 0., 0., 2400., 1080.], false);
        shrunk.layout([640., 360., 0., 0., 2400., 360.], true);
        assert!(
            (shrunk.scale - 3.75).abs() < 0.01,
            "expected width_fit scale ~3.75, got {}",
            shrunk.scale
        );
        v.position(0.5, 0.92, true);
        assert!((0.0..=350.).contains(&(0.92 * 800. * v.scale + v.y)));
        v.position(0.5, 0.1, true);
        v.layout([1200., 800., 0., 0., 1200., 300.], true);
        assert!((0.0..300.).contains(&(0.1 * 800. * v.scale + v.y)));
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        assert_eq!((v.scale, v.x, v.y), (2., x, y));
    }

    #[test]
    fn manual_keyboard_pinch_reverses_at_the_visible_edge() {
        let mut v = Viewport::default();
        v.layout([1200., 800., 0., 0., 1200., 400.], true);
        v.pinch_and_pan(2., 300., 300., 5000., 5000.);
        assert_eq!((v.x, v.y), (v.manual_x, v.manual_y));
        let edge = (v.x, v.y);
        v.pan(-10., -8.);
        assert_eq!((v.x, v.y), (edge.0 - 10., edge.1 - 8.));
    }

    #[test]
    fn keep_keyboard_zoom_preserves_zoom_and_pan() {
        let mut v = Viewport::default();
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        v.pinch(2., 300., 600.);
        let (x, y) = (v.x, v.y);
        v.keep_keyboard_zoom = true;
        v.layout([1200., 800., 0., 0., 1200., 400.], true);
        assert_eq!(2., v.scale);
        v.position(0.5, 0.92, true);
        assert_eq!(2., v.scale);
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        assert_eq!((2., x, y), (v.scale, v.x, v.y));
        // B298: panning past an edge while keep_keyboard_zoom is active responds immediately on reverse drag.
        v.layout([1200., 800., 0., 0., 1200., 400.], true);
        v.pan(3000., 0.);
        assert_eq!(900., v.x);
        v.pan(-10., 0.);
        assert_eq!(890., v.x);
    }

    #[test]
    fn keyboard_without_keep_zoom_resets_view_and_restores_without_gesture() {
        let mut v = Viewport::default();
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        v.pinch(2., 300., 600.);
        let (x, y) = (v.x, v.y);
        v.layout([1200., 800., 0., 0., 1200., 400.], true);
        // Keeping zoom off must not silently keep the previous 2x zoom.
        assert_eq!((1., 0., -200.), (v.scale, v.x, v.y));
        assert_eq!(2., v.zoom);
        // A plain pan on the minimum auto view must not edit the saved state.
        v.pan(0., 20.);
        assert_eq!((1., 0., -200.), (v.scale, v.x, v.y));
        assert_eq!(2., v.zoom);
        v.position(0.5, 0.3, true);
        assert!((v.scale - 1.35).abs() < 0.00001);
        assert!((0.0..=400.0).contains(&(0.3 * 800. * v.scale + v.y)));
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        assert_eq!((2., x, y), (v.scale, v.x, v.y));
    }

    #[test]
    fn pinching_to_minimum_with_auto_keyboard_is_stable() {
        let mut v = Viewport::default();
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        v.pinch(2., 300., 600.);
        v.layout([1200., 800., 0., 0., 1200., 400.], true);
        v.position(0.5, 0.3, true);
        assert!((v.scale - 1.35).abs() < 0.00001);
        let (anchor_x, anchor_y) = (520., 260.);
        let content_x = (anchor_x - v.x) / v.scale;
        let content_y = (anchor_y - v.y) / v.scale;
        // Start from the displayed 1.35x, not the saved pre-keyboard 2x.
        v.pinch(0.8, anchor_x, anchor_y);
        assert!((v.scale - 1.08).abs() < 0.00001);
        assert!((content_x * v.scale + v.x - anchor_x).abs() < 0.02);
        assert!((content_y * v.scale + v.y - anchor_y).abs() < 0.02);
        // Reaching 1x centers in the available area without a vertical jump.
        v.pinch(0.5, anchor_x, anchor_y);
        assert_eq!((1., 0., -200.), (v.scale, v.x, v.y));
        // Further inward pinches at minimum are idempotent: no jitter/right drift.
        for _ in 0..3 {
            v.pinch(0.5, 900., 120.);
            assert_eq!((1., 0., -200.), (v.scale, v.x, v.y));
        }
        v.layout([1200., 800., 0., 0., 1200., 800.], false);
        assert_eq!((1., 0., 0.), (v.scale, v.x, v.y));
    }

    #[test]
    fn pinch_anchors_then_follows_edges() {
        let mut v = Viewport::default();
        v.layout([1000., 600., 0., -100., 1000., 700.], false);
        v.pinch(2., 300., 200.);
        assert_eq!(300., 300. * v.scale + v.x);
        v.position(0.3, 0.4, false);
        v.position(0.97, 0.98, false);
        assert!(0.97 * 2000. + v.x <= 1000. && 0.98 * 1200. + v.y <= 700.);
        v.position(0.02, 0.02, false);
        assert!(0.02 * 2000. + v.x >= 0. && 0.02 * 1200. + v.y >= -100.);
        v.pinch(0.1, 300., 200.);
        assert_eq!((1., 0., 0.), (v.scale, v.x, v.y));
    }

    #[test]
    fn classifies_translation_and_scale_without_changing_thresholds() {
        assert_eq!(pl_android_pinch_classify(4., 6., 8), 0);
        assert_eq!(pl_android_pinch_classify(7., 60., 8), 1);
        assert_eq!(pl_android_pinch_classify(9., 8., 8), 1);
        assert_eq!(pl_android_pinch_classify(10., 8., 8), 2);
    }

    #[test]
    fn approach_guards_non_finite_and_non_positive_durations() {
        assert_eq!(pl_android_viewport_approach(10.0, 100.0, 8.0, 0.0), 100.0);
        assert_eq!(pl_android_viewport_approach(10.0, 100.0, 8.0, -5.0), 100.0);
        assert_eq!(pl_android_viewport_approach(10.0, 100.0, 0.0, 24.0), 10.0);
        assert_eq!(pl_android_viewport_approach(10.0, 100.0, -4.0, 24.0), 10.0);
        assert_eq!(
            pl_android_viewport_approach(f32::NAN, 100.0, 8.0, 24.0),
            100.0
        );
        assert_eq!(
            pl_android_viewport_approach(10.0, f32::INFINITY, 8.0, 24.0),
            10.0
        );
        assert_eq!(
            pl_android_viewport_approach(f32::NAN, f32::NAN, 8.0, 24.0),
            0.0
        );
        assert_eq!(
            pl_android_viewport_approach(10.0, 100.0, f32::NAN, 24.0),
            100.0
        );
        assert_eq!(
            pl_android_viewport_approach(10.0, 100.0, 8.0, f32::INFINITY),
            100.0
        );
    }

    #[test]
    fn max_zoom_reaches_sixteen_and_pins_finger_focal_point() {
        let mut v = Viewport::default();
        v.layout([1000., 600., 0., 0., 1000., 600.], false);

        let (anchor_x, anchor_y) = (760.0f32, 420.0f32);
        v.pinch(2.5, anchor_x, anchor_y);
        assert!((v.scale - 2.5).abs() < 0.0001);
        assert!((anchor_x * v.scale + v.x - anchor_x).abs() < 0.01);
        assert!((anchor_y * v.scale + v.y - anchor_y).abs() < 0.01);

        v.pinch(8.0, anchor_x, anchor_y);
        assert!((v.scale - MAX_ZOOM).abs() < 0.0001);
        assert!((v.scale - 16.0).abs() < 0.0001);
        assert!((anchor_x * v.scale + v.x - anchor_x).abs() < 0.01);
        assert!((anchor_y * v.scale + v.y - anchor_y).abs() < 0.01);

        let (clamped_x, clamped_y) = (v.x, v.y);
        v.pinch(1.5, 200.0, 100.0);
        assert!((v.scale - MAX_ZOOM).abs() < 0.0001);
        assert_eq!((v.x, v.y), (clamped_x, clamped_y));

        // Pinch anchored at previous midpoint followed by pan tracks moving fingers exactly.
        let mut v2 = Viewport::default();
        v2.layout([1000., 600., 0., 0., 1000., 600.], false);
        let (prev_x, prev_y) = (300.0f32, 200.0f32);
        let (next_x, next_y) = (340.0f32, 230.0f32);
        let content_x = (prev_x - v2.x) / v2.scale;
        let content_y = (prev_y - v2.y) / v2.scale;
        v2.pinch(2.0, prev_x, prev_y);
        v2.pan(next_x - prev_x, next_y - prev_y);
        assert!((content_x * v2.scale + v2.x - next_x).abs() < 0.01);
        assert!((content_y * v2.scale + v2.y - next_y).abs() < 0.01);

        // Bounds remain clamped at 16x extremes while allowing letterbox margin up to 75% of view.
        v2.pinch(8.0, 20.0, 20.0);
        assert!((v2.scale - 16.0).abs() < 0.0001);
        v2.pan(99999.0, 99999.0);
        assert_eq!((v2.x, v2.y), (1000.0 - 250.0, 600.0 - 150.0));
        v2.pan(-99999.0, -99999.0);
        assert_eq!((v2.x, v2.y), (250.0 - 16000.0, 150.0 - 9600.0));
    }

    #[test]
    fn portrait_taskbar_pinch_preserves_black_bar_and_zooms_to_sixteen() {
        let mut v = Viewport::default();
        // Portrait phone 1080x2400 with centered 16:9 video 1080x608 (top=-896, bottom=1504).
        v.layout([1080., 608., 0., -896., 1080., 1504.], false);
        let anchor_x = 540.0f32;
        let anchor_y = 580.0f32;

        // Zoom to 2x, 5x, 12x, 16x directly at the bottom taskbar.
        let targets = [2.0f32, 5.0, 12.0, 16.0];
        let mut prev_scale = 1.0f32;
        for target in targets {
            v.pinch(target / prev_scale, anchor_x, anchor_y);
            prev_scale = target;
            assert!((v.scale - target).abs() < 0.001);
            // The taskbar pixel under fingers stays pinned right at anchor_y (580).
            assert!((anchor_y * v.scale + v.y - anchor_y).abs() < 0.05);
            // Bottom black letterbox margin is preserved (not slammed to 1504).
            let video_bottom = 608.0 * v.scale + v.y;
            assert!(
                video_bottom < 1504.0 - 450.0,
                "at {}x expected preserved bottom black bar, got video_bottom={}",
                target,
                video_bottom
            );
        }
        assert!((v.scale - 16.0).abs() < 0.001);

        // User can also pan taskbar upward into mid-screen while preserving bottom black bar.
        v.pan(0.0, -200.0);
        assert!(608.0 * v.scale + v.y < 1504.0 - 650.0);

        // Pinching back down to 1x resets cleanly to (0, 0).
        v.pinch(1.0 / 16.0, anchor_x, anchor_y);
        assert_eq!((v.scale, v.x, v.y), (1.0, 0.0, 0.0));
    }

    #[test]
    fn manual_gestures_reanchor_pointer_without_snapback() {
        // 1. pan +200px clears pointer anchor so the next absolute pointer report re-anchors
        //    without snapping the viewport back, while move_pointer returns false until re-anchored,
        //    and a second real pointer report resumes following.
        let mut panned = Viewport::default();
        panned.layout([1000., 600., 0., 0., 1000., 600.], false);
        panned.pinch(2., 500., 300.);
        panned.position(0.95, 0.5, false);
        panned.pan(200., 0.);
        let (x_after_pan, y_after_pan) = (panned.x, panned.y);
        assert!(panned.pointer_x.is_nan() && panned.pointer_y.is_nan());
        // move_pointer after pan must be a no-op until a fresh pointer anchor is reported.
        assert!(!panned.move_pointer(0.05, 0.));
        assert_eq!((panned.x, panned.y), (x_after_pan, y_after_pan));
        // First absolute pointer report after pan only establishes a fresh anchor.
        panned.position(0.96, 0.5, false);
        assert_eq!((panned.x, panned.y), (x_after_pan, y_after_pan));
        // Second real pointer report continues following normally.
        panned.position(0.97, 0.5, false);
        assert!(panned.x < x_after_pan);
        assert!(panned.move_pointer(0.01, 0.));

        // 2. pinch 1.25x clears pointer anchor so the next absolute pointer report does not snap back.
        let mut pinched = Viewport::default();
        pinched.layout([1000., 600., 0., 0., 1000., 600.], false);
        pinched.pinch(2., 500., 300.);
        pinched.position(0.95, 0.5, false);
        pinched.pinch(1.25, 500., 300.);
        let (x_after_pinch, y_after_pinch) = (pinched.x, pinched.y);
        assert!(pinched.pointer_x.is_nan() && pinched.pointer_y.is_nan());
        pinched.position(0.96, 0.5, false);
        assert_eq!((pinched.x, pinched.y), (x_after_pinch, y_after_pinch));

        // 3. pinch_and_pan clears pointer anchor so the next absolute pointer report does not snap back.
        let mut combo = Viewport::default();
        combo.layout([1000., 600., 0., 0., 1000., 600.], false);
        combo.pinch(2., 500., 300.);
        combo.position(0.95, 0.5, false);
        combo.pinch_and_pan(1.25, 500., 300., 200., 0.);
        let (x_after_combo, y_after_combo) = (combo.x, combo.y);
        assert!(combo.pointer_x.is_nan() && combo.pointer_y.is_nan());
        combo.position(0.96, 0.5, false);
        assert_eq!((combo.x, combo.y), (x_after_combo, y_after_combo));

        // 4. Control group (no manual op): pointer movement immediately follows.
        let mut control = Viewport::default();
        control.layout([1000., 600., 0., 0., 1000., 600.], false);
        control.pinch(2., 500., 300.);
        control.position(0.95, 0.5, false);
        let x_before = control.x;
        control.position(0.96, 0.5, false);
        assert!(control.x < x_before);
    }
}
