//! Codec-aligned adaptive viewport resolution & trailing debounce state machine.
//!
//! Used by desktop stream players (Windows / macOS / Linux) to translate
//! window resize, DPI change, and borderless fullscreen events into smooth,
//! storm-free `auto-fit-stream` requests.

use std::time::{Duration, Instant};

/// Default trailing debounce interval for non-drag resize / DPI transitions.
pub const DEFAULT_RESIZE_DEBOUNCE: Duration = Duration::from_millis(300);

/// Default cooldown before an unconfirmed dispatched auto-fit request expires
/// and the same target becomes eligible for retry.
pub const DEFAULT_DISPATCH_RETRY_COOLDOWN: Duration = Duration::from_secs(2);

/// Minimum adaptive target width in physical pixels.
pub const MIN_ADAPTIVE_WIDTH: u32 = 640;
/// Minimum adaptive target height in physical pixels.
pub const MIN_ADAPTIVE_HEIGHT: u32 = 360;
/// Default maximum adaptive width envelope (4K).
pub const DEFAULT_MAX_ADAPTIVE_WIDTH: u32 = 4096;
/// Default maximum adaptive height envelope (4K+).
pub const DEFAULT_MAX_ADAPTIVE_HEIGHT: u32 = 2304;

/// Pixel alignment required by the active video codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecAlignment {
    /// H.264 / HEVC (4:2:0 NV12 / P010 chroma planes require 2px even alignment).
    TwoPx,
    /// AV1 (8px alignment avoids right/bottom encoder padding artifacts).
    EightPx,
}

impl CodecAlignment {
    /// Selects codec alignment from a codec identifier string (`"av1"`, `"hevc"`, `"h264"`, etc.).
    pub fn from_codec_name(codec: &str) -> Self {
        if codec.trim().eq_ignore_ascii_case("av1") {
            Self::EightPx
        } else {
            Self::TwoPx
        }
    }

    /// Alignment step in pixels (`2` or `8`).
    pub const fn step(self) -> u32 {
        match self {
            Self::TwoPx => 2,
            Self::EightPx => 8,
        }
    }
}

/// Aligns raw physical pixel dimensions to the codec's required granularity and
/// clamps to `[MIN_ADAPTIVE_WIDTH..=max_w]` x `[MIN_ADAPTIVE_HEIGHT..=max_h]`.
pub fn align_stream_dimensions(
    raw_width: u32,
    raw_height: u32,
    alignment: CodecAlignment,
    max_width: u32,
    max_height: u32,
) -> (u32, u32) {
    let step = alignment.step();
    let max_w = (max_width.max(MIN_ADAPTIVE_WIDTH) / step) * step;
    let max_h = (max_height.max(MIN_ADAPTIVE_HEIGHT) / step) * step;
    let min_w = MIN_ADAPTIVE_WIDTH.div_ceil(step) * step;
    let min_h = MIN_ADAPTIVE_HEIGHT.div_ceil(step) * step;

    let align_nearest = |value: u32, min_v: u32, max_v: u32| -> u32 {
        let clamped = value.clamp(min_v, max_v);
        let rounded = ((clamped + step / 2) / step) * step;
        rounded.clamp(min_v, max_v)
    };

    (
        align_nearest(raw_width, min_w, max_w),
        align_nearest(raw_height, min_h, max_h),
    )
}

/// Converts a Win32 DPI value (96 = 100%) to a clamped DPI percentage (`100..=300`).
pub fn dpi_percent_from_dpi(dpi: u32) -> u16 {
    let safe_dpi = dpi.clamp(96, 480);
    let pct = ((safe_dpi * 100) + 48) / 96;
    pct.clamp(100, 300) as u16
}

/// Converts a backing scale factor (e.g. macOS `backingScaleFactor` 1.0, 2.0) to `100..=300`.
pub fn dpi_percent_from_scale(scale: f64) -> u16 {
    if !scale.is_finite() || scale <= 0.0 {
        return 100;
    }
    let pct = (scale * 100.0).round() as i64;
    pct.clamp(100, 300) as u16
}

/// Target viewport parameters for an `auto-fit-stream` request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoFitTarget {
    pub width: u32,
    pub height: u32,
    pub dpi_percent: u16,
    pub fullscreen: bool,
}

impl AutoFitTarget {
    pub fn from_physical(
        raw_width: u32,
        raw_height: u32,
        dpi_percent: u16,
        fullscreen: bool,
        alignment: CodecAlignment,
    ) -> Self {
        let (width, height) = align_stream_dimensions(
            raw_width,
            raw_height,
            alignment,
            DEFAULT_MAX_ADAPTIVE_WIDTH,
            DEFAULT_MAX_ADAPTIVE_HEIGHT,
        );
        Self {
            width,
            height,
            dpi_percent: dpi_percent.clamp(100, 300),
            fullscreen,
        }
    }
}

/// Single-flight trailing debouncer for adaptive viewport resize requests.
///
/// - Suppresses RPC emissions while the user is actively dragging a window border
///   (`WM_ENTERSIZEMOVE` .. `WM_EXITSIZEMOVE`).
/// - Coalesces rapid `WM_SIZE` / `WM_DPICHANGED` storms into a single request
///   after `debounce` elapses.
/// - Emits immediately on `end_interactive_drag` (`WM_EXITSIZEMOVE`) or
///   `observe_immediate` (borderless fullscreen toggle / maximize).
/// - Guarantees at most one in-flight request at a time; newer targets overwrite
///   `pending` and flush once `mark_completed` is called.
#[derive(Debug)]
pub struct AdaptiveResizeDebouncer {
    debounce: Duration,
    retry_cooldown: Duration,
    in_interactive_drag: bool,
    pending: Option<(AutoFitTarget, Instant)>,
    in_flight: Option<AutoFitTarget>,
    /// Most recently dispatched (but unconfirmed) target and its dispatch timestamp.
    /// Suppresses duplicate emissions for the same target only during `retry_cooldown`,
    /// rather than permanently recording it in `last_applied`.
    unconfirmed_dispatch: Option<(AutoFitTarget, Instant)>,
    last_applied: Option<AutoFitTarget>,
}

impl Default for AdaptiveResizeDebouncer {
    fn default() -> Self {
        Self::new(DEFAULT_RESIZE_DEBOUNCE)
    }
}

impl AdaptiveResizeDebouncer {
    pub fn new(debounce: Duration) -> Self {
        Self {
            debounce,
            retry_cooldown: DEFAULT_DISPATCH_RETRY_COOLDOWN,
            in_interactive_drag: false,
            pending: None,
            in_flight: None,
            unconfirmed_dispatch: None,
            last_applied: None,
        }
    }

    /// Overrides the bounded cooldown before an unconfirmed dispatch expires
    /// and the same target becomes eligible for retry.
    pub fn with_retry_cooldown(mut self, retry_cooldown: Duration) -> Self {
        self.retry_cooldown = retry_cooldown;
        self
    }

    pub fn in_flight(&self) -> Option<AutoFitTarget> {
        self.in_flight
    }

    pub fn last_applied(&self) -> Option<AutoFitTarget> {
        self.last_applied
    }

    fn is_suppressed(&self, target: AutoFitTarget, now: Instant) -> bool {
        if self.last_applied == Some(target) {
            return true;
        }
        if let Some((dispatched, dispatched_at)) = self.unconfirmed_dispatch {
            if dispatched == target
                && now.saturating_duration_since(dispatched_at) < self.retry_cooldown
            {
                return true;
            }
        }
        false
    }

    pub fn is_in_interactive_drag(&self) -> bool {
        self.in_interactive_drag
    }

    /// Called on `WM_ENTERSIZEMOVE`: suspends emissions until drag ends.
    pub fn begin_interactive_drag(&mut self) {
        self.in_interactive_drag = true;
    }

    /// Called on `WM_EXITSIZEMOVE`: ends interactive drag and immediately flushes
    /// any pending target if no request is in flight.
    pub fn end_interactive_drag(&mut self, now: Instant) -> Option<AutoFitTarget> {
        self.in_interactive_drag = false;
        if let Some((target, _)) = self.pending {
            self.pending = Some((target, now.checked_sub(self.debounce).unwrap_or(now)));
        }
        self.poll_ready(now)
    }

    /// Records a new viewport target subject to trailing debounce.
    pub fn observe(&mut self, target: AutoFitTarget, now: Instant) {
        if self.in_flight.is_none() && self.is_suppressed(target, now) {
            self.pending = None;
            return;
        }
        self.pending = Some((target, now));
    }

    /// Records a target that should be emitted immediately (e.g. fullscreen toggle
    /// or maximize) unless an interactive drag or in-flight RPC is active.
    pub fn observe_immediate(
        &mut self,
        target: AutoFitTarget,
        now: Instant,
    ) -> Option<AutoFitTarget> {
        if self.in_flight.is_none() && self.is_suppressed(target, now) {
            self.pending = None;
            return None;
        }
        let ready_at = now.checked_sub(self.debounce).unwrap_or(now);
        self.pending = Some((target, ready_at));
        self.poll_ready(now)
    }

    /// Polls whether a pending target is ready to emit now.
    pub fn poll_ready(&mut self, now: Instant) -> Option<AutoFitTarget> {
        if self.in_interactive_drag || self.in_flight.is_some() {
            return None;
        }
        let (target, observed_at) = self.pending?;
        if now.saturating_duration_since(observed_at) < self.debounce {
            return None;
        }
        self.pending = None;
        if self.is_suppressed(target, now) {
            return None;
        }
        self.in_flight = Some(target);
        Some(target)
    }

    /// Marks the currently in-flight request complete. If another target arrived
    /// while in flight and differs from `applied`, returns it when ready.
    pub fn mark_completed(
        &mut self,
        applied: Option<AutoFitTarget>,
        now: Instant,
    ) -> Option<AutoFitTarget> {
        let finished = self.in_flight.take();
        self.unconfirmed_dispatch = None;
        if let Some(effective) = applied.or(finished) {
            self.last_applied = Some(effective);
        }
        self.poll_ready(now)
    }

    /// Records that `target` was handed off to an asynchronous IPC channel
    /// without an explicit host ack.
    ///
    /// Clears `in_flight` so newer targets are not blocked, but does **not** set
    /// `last_applied`: the same target is suppressed only for `retry_cooldown`,
    /// after which it becomes eligible for retry if still unconfirmed.
    pub fn mark_dispatched(&mut self, target: AutoFitTarget, now: Instant) {
        self.in_flight = None;
        self.unconfirmed_dispatch = Some((target, now));
    }

    /// Clears `in_flight` and any unconfirmed dispatch suppression after a failed
    /// dispatch or rejected resize so the same target is immediately eligible for retry.
    pub fn mark_failed(&mut self) {
        self.in_flight = None;
        self.unconfirmed_dispatch = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_alignment_aligns_h264_hevc_to_2px_and_av1_to_8px() {
        assert_eq!(CodecAlignment::from_codec_name("h264"), CodecAlignment::TwoPx);
        assert_eq!(CodecAlignment::from_codec_name("HEVC"), CodecAlignment::TwoPx);
        assert_eq!(CodecAlignment::from_codec_name("av1"), CodecAlignment::EightPx);
        assert_eq!(CodecAlignment::from_codec_name("AV1"), CodecAlignment::EightPx);

        assert_eq!(
            align_stream_dimensions(1545, 937, CodecAlignment::TwoPx, 4096, 2304),
            (1546, 938)
        );
        assert_eq!(
            align_stream_dimensions(1545, 937, CodecAlignment::EightPx, 4096, 2304),
            (1544, 936)
        );
        // Clamp below minimum and above maximum while preserving alignment.
        assert_eq!(
            align_stream_dimensions(300, 200, CodecAlignment::EightPx, 4096, 2304),
            (640, 360)
        );
        assert_eq!(
            align_stream_dimensions(9999, 9999, CodecAlignment::EightPx, 4096, 2304),
            (4096, 2304)
        );
    }

    #[test]
    fn dpi_helpers_convert_and_clamp() {
        assert_eq!(dpi_percent_from_dpi(96), 100);
        assert_eq!(dpi_percent_from_dpi(120), 125);
        assert_eq!(dpi_percent_from_dpi(144), 150);
        assert_eq!(dpi_percent_from_dpi(192), 200);
        assert_eq!(dpi_percent_from_dpi(288), 300);
        assert_eq!(dpi_percent_from_dpi(480), 300);
        assert_eq!(dpi_percent_from_dpi(72), 100);

        assert_eq!(dpi_percent_from_scale(2.0), 200);
        assert_eq!(dpi_percent_from_scale(1.5), 150);
        assert_eq!(dpi_percent_from_scale(0.0), 100);
    }

    #[test]
    fn debouncer_suppresses_during_drag_and_flushes_on_exit() {
        let t0 = Instant::now();
        let mut debouncer = AdaptiveResizeDebouncer::new(Duration::from_millis(300));
        let target1 = AutoFitTarget::from_physical(1400, 900, 100, false, CodecAlignment::TwoPx);
        let target2 = AutoFitTarget::from_physical(1600, 1000, 100, false, CodecAlignment::TwoPx);

        debouncer.begin_interactive_drag();
        debouncer.observe(target1, t0);
        assert_eq!(debouncer.poll_ready(t0 + Duration::from_secs(5)), None);

        debouncer.observe(target2, t0 + Duration::from_millis(200));
        assert_eq!(debouncer.poll_ready(t0 + Duration::from_secs(5)), None);

        // Ending interactive drag immediately flushes the latest target.
        assert_eq!(
            debouncer.end_interactive_drag(t0 + Duration::from_millis(250)),
            Some(target2)
        );
    }

    #[test]
    fn debouncer_coalesces_single_flight_and_trailing_window() {
        let t0 = Instant::now();
        let mut debouncer = AdaptiveResizeDebouncer::new(Duration::from_millis(300));
        let a = AutoFitTarget::from_physical(1920, 1080, 125, false, CodecAlignment::TwoPx);
        let b = AutoFitTarget::from_physical(2560, 1600, 150, true, CodecAlignment::TwoPx);

        debouncer.observe(a, t0);
        assert_eq!(debouncer.poll_ready(t0 + Duration::from_millis(299)), None);
        assert_eq!(debouncer.poll_ready(t0 + Duration::from_millis(300)), Some(a));

        // While `a` is in flight, observing `b` queues it without emitting a second RPC.
        assert_eq!(debouncer.observe_immediate(b, t0 + Duration::from_millis(310)), None);

        // Once `a` completes, `b` flushes immediately.
        assert_eq!(
            debouncer.mark_completed(Some(a), t0 + Duration::from_millis(320)),
            Some(b)
        );
        // Completing `b` with no newer target leaves nothing pending.
        assert_eq!(
            debouncer.mark_completed(Some(b), t0 + Duration::from_millis(350)),
            None
        );
        // Re-observing the already-applied target `b` is a no-op.
        assert_eq!(
            debouncer.observe_immediate(b, t0 + Duration::from_millis(400)),
            None
        );
    }

    #[test]
    fn debouncer_allows_same_size_retry_after_failure_or_unconfirmed_cooldown() {
        let t0 = Instant::now();
        let mut debouncer = AdaptiveResizeDebouncer::new(Duration::from_millis(300))
            .with_retry_cooldown(Duration::from_secs(2));
        let target = AutoFitTarget::from_physical(1920, 1080, 125, false, CodecAlignment::TwoPx);
        let other = AutoFitTarget::from_physical(2560, 1440, 125, true, CodecAlignment::TwoPx);

        // 1. Explicit dispatch failure (`mark_failed`) leaves `last_applied` unset and
        // allows immediate same-size retry.
        assert_eq!(debouncer.observe_immediate(target, t0), Some(target));
        assert_eq!(debouncer.in_flight(), Some(target));
        assert_eq!(debouncer.last_applied(), None);
        debouncer.mark_failed();
        assert_eq!(debouncer.in_flight(), None);
        assert_eq!(debouncer.last_applied(), None);
        assert_eq!(
            debouncer.observe_immediate(target, t0 + Duration::from_millis(10)),
            Some(target)
        );

        // 2. Unconfirmed fire-and-forget dispatch (`mark_dispatched`) does NOT set
        // `last_applied`; it suppresses duplicate same-size emissions only within the
        // bounded cooldown window and allows retry once the cooldown expires.
        let t1 = t0 + Duration::from_millis(10);
        debouncer.mark_dispatched(target, t1);
        assert_eq!(debouncer.in_flight(), None);
        assert_eq!(debouncer.last_applied(), None);

        // Suppressed before cooldown elapses.
        assert_eq!(
            debouncer.observe_immediate(target, t1 + Duration::from_millis(1999)),
            None
        );
        // Same target becomes eligible for retry once cooldown elapses.
        assert_eq!(
            debouncer.observe_immediate(target, t1 + Duration::from_secs(2)),
            Some(target)
        );
        debouncer.mark_dispatched(target, t1 + Duration::from_secs(2));

        // A different target is never blocked by an unconfirmed dispatch of `target`.
        assert_eq!(
            debouncer.observe_immediate(other, t1 + Duration::from_millis(2100)),
            Some(other)
        );
    }
}
