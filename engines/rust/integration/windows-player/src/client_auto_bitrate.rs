use std::collections::VecDeque;
use std::ffi::c_void;

const MIN_KBPS: u32 = 500;
const SAFE_FLOOR_KBPS: u32 = 8_000;
const MAX_KBPS: u32 = 150_000;
const PRESSURE_WINDOWS: usize = 3;
const DOWNGRADE_COOLDOWN_MS: u64 = 5_000;
const COMMAND_CONFIRMATION_MS: u64 = 8_000;
const RECOVERY_WINDOWS: u32 = 15;
const HIGH_RTT_MS: u32 = 200;
const HIGH_RTT_RECOVERY_WINDOWS: u32 = 18;
const PROBE_FAILURE_MS: u64 = 15_000;
const PROBE_BACKOFF_WINDOWS: u32 = 10;
const MAX_PROBE_BACKOFF_WINDOWS: u32 = 40;
const MAX_SAMPLE_GAP_MS: u64 = 2_500;
const QUEUE_DELAY_WINDOWS: u32 = 3;
const THROUGHPUT_WINDOW_MS: u64 = 60_000;
const QOS_CEILING_HOLD_MS: u64 = 120_000;

#[derive(Default)]
pub struct ThroughputHistory {
    samples: VecDeque<(u64, u32)>,
}

impl ThroughputHistory {
    pub(crate) fn observe(&mut self, now_ms: u64, received_kbps: u32) -> u32 {
        while self
            .samples
            .front()
            .is_some_and(|&(time, _)| now_ms.saturating_sub(time) >= THROUGHPUT_WINDOW_MS)
        {
            self.samples.pop_front();
        }
        if received_kbps > 0 {
            self.samples.push_back((now_ms, received_kbps));
        }
        if self.samples.is_empty() {
            return 0;
        }
        let mut rates: Vec<_> = self.samples.iter().map(|&(_, rate)| rate).collect();
        let quartile = (rates.len() - 1) / 4;
        *rates.select_nth_unstable(quartile).1
    }
}

#[no_mangle]
pub extern "C" fn pl_client_throughput_new() -> *mut ThroughputHistory {
    Box::into_raw(Box::new(ThroughputHistory::default()))
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_throughput_free(state: *mut ThroughputHistory) {
    if !state.is_null() {
        drop(Box::from_raw(state));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_throughput_observe(
    state: *mut ThroughputHistory,
    now_ms: u64,
    received_kbps: u32,
) -> u32 {
    state.as_mut().map_or(0, |history| history.observe(now_ms, received_kbps))
}

#[derive(Debug, Default)]
struct QueueDelay {
    history: [u32; 2],
    baseline_ms: f64,
    elevated_windows: u32,
    clear_windows: u32,
    rate_reduced: bool,
}

impl QueueDelay {
    fn observe(&mut self, rtt_ms: u32, carrying_video: bool) -> bool {
        if rtt_ms == 0 {
            self.reset_windows();
            return false;
        }
        let elevated = self.baseline_ms > 0.0
            && f64::from(rtt_ms) > self.baseline_ms + (self.baseline_ms * 0.5).max(25.0);
        if self.history[0] != 0 {
            let mut samples = [self.history[0], self.history[1], rtt_ms];
            samples.sort_unstable();
            let median = f64::from(samples[1]);
            if self.baseline_ms == 0.0 || median < self.baseline_ms {
                self.baseline_ms = median;
            } else {
                self.baseline_ms += ((median - self.baseline_ms) * 0.04).min(1.0);
            }
        }
        self.history = [self.history[1], rtt_ms];
        if elevated {
            self.clear_windows = 0;
            self.elevated_windows = if carrying_video {
                self.elevated_windows.saturating_add(1)
            } else {
                0
            };
        } else {
            self.elevated_windows = 0;
            self.clear_windows = self.clear_windows.saturating_add(1);
            if self.clear_windows >= QUEUE_DELAY_WINDOWS {
                self.rate_reduced = false;
            }
        }
        elevated
    }

    fn reset_windows(&mut self) {
        self.elevated_windows = 0;
        self.clear_windows = 0;
    }

    fn should_reduce(&self) -> bool {
        !self.rate_reduced && self.elevated_windows >= QUEUE_DELAY_WINDOWS
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AutoBitratePreference {
    #[default]
    Balanced,
    Stable,
    Quality,
}

impl AutoBitratePreference {
    pub fn from_str_loose(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "stable" => Self::Stable,
            "quality" => Self::Quality,
            _ => Self::Balanced,
        }
    }

    fn loss_threshold(self) -> f32 {
        match self {
            Self::Stable => 1.0,
            Self::Balanced => 2.0,
            Self::Quality => 3.5,
        }
    }

    fn render_fps_ratio(self) -> f32 {
        match self {
            Self::Stable => 0.92,
            Self::Balanced => 0.88,
            Self::Quality => 0.82,
        }
    }

    fn processing_frame_ratio(self) -> f32 {
        match self {
            Self::Stable => 0.75,
            Self::Balanced => 0.85,
            Self::Quality => 0.95,
        }
    }

    fn downgrade_factor(self) -> (u32, u32) {
        match self {
            Self::Stable => (7, 10),
            Self::Balanced => (3, 4),
            Self::Quality => (4, 5),
        }
    }

    fn recovery_windows(self, high_rtt: bool) -> u32 {
        match (self, high_rtt) {
            (Self::Stable, false) => 22,
            (Self::Stable, true) => 26,
            (Self::Balanced, false) => RECOVERY_WINDOWS,
            (Self::Balanced, true) => HIGH_RTT_RECOVERY_WINDOWS,
            (Self::Quality, false) => 10,
            (Self::Quality, true) => 13,
        }
    }

    fn recovery_step_divisor(self) -> u32 {
        match self {
            Self::Stable => 14,   // ~7%
            Self::Balanced => 10, // 10%
            Self::Quality => 7,   // ~14%
        }
    }
}

#[derive(Debug)]
pub struct AutoBitrate {
    initial: u32,
    ceiling: u32,
    fps: u32,
    hold_quality_on_loss: bool,
    preference: AutoBitratePreference,
    target: u32,
    pending: Option<(u32, u64)>,
    confirmed_startup: bool,
    pressure: VecDeque<bool>,
    queue_delay: QueueDelay,
    healthy: u32,
    last_sample_ms: Option<u64>,
    last_change_ms: Option<u64>,
    last_unacked_ms: Option<u64>,
    last_probe_ms: Option<u64>,
    recovery_backoff: u32,
    last_policer_hit_ms: Option<u64>,
    qos_ceiling: Option<u32>,
    qos_ceiling_until_ms: Option<u64>,
}

impl AutoBitrate {
    fn new(initial: u32, ceiling: u32, fps: u32) -> Option<Self> {
        Self::new_with_options(initial, ceiling, fps, false)
    }

    pub(crate) fn new_with_options(
        initial: u32,
        ceiling: u32,
        fps: u32,
        hold_quality_on_loss: bool,
    ) -> Option<Self> {
        Self::new_with_preference(
            initial,
            ceiling,
            fps,
            hold_quality_on_loss,
            AutoBitratePreference::Balanced,
        )
    }

    pub(crate) fn new_with_preference(
        initial: u32,
        ceiling: u32,
        fps: u32,
        hold_quality_on_loss: bool,
        preference: AutoBitratePreference,
    ) -> Option<Self> {
        if !(MIN_KBPS..=MAX_KBPS).contains(&initial) || fps == 0 || fps > 480 {
            return None;
        }
        let ceiling = if ceiling == 0 {
            initial
        } else {
            ceiling.min(MAX_KBPS).max(initial)
        };
        Some(Self {
            initial,
            ceiling,
            fps,
            hold_quality_on_loss,
            preference,
            target: initial,
            pending: None,
            confirmed_startup: false,
            pressure: VecDeque::with_capacity(PRESSURE_WINDOWS),
            queue_delay: QueueDelay::default(),
            healthy: 0,
            last_sample_ms: None,
            last_change_ms: None,
            last_unacked_ms: None,
            last_probe_ms: None,
            recovery_backoff: 0,
            last_policer_hit_ms: None,
            qos_ceiling: None,
            qos_ceiling_until_ms: None,
        })
    }

    pub(crate) fn set_fps(&mut self, fps: u32) {
        if !(15..=240).contains(&fps) || self.fps == fps {
            return;
        }
        self.fps = fps;
        self.pressure.clear();
        self.healthy = 0;
        self.queue_delay.reset_windows();
    }

    #[cfg(test)]
    fn observe(
        &mut self,
        now_ms: u64,
        acknowledged: u32,
        received: u32,
        rendered_fps: f32,
        network_loss: f32,
        jitter_loss: f32,
        decode_ms: f32,
        render_ms: f32,
        rtt_ms: u32,
    ) -> u32 {
        self.observe_with_received_fps(
            now_ms,
            acknowledged,
            received,
            0.0,
            rendered_fps,
            network_loss,
            jitter_loss,
            decode_ms,
            render_ms,
            rtt_ms,
        )
    }

    pub(crate) fn note_command_timeout(&mut self, now_ms: u64) {
        if self.pending.take().is_some() {
            self.last_change_ms = Some(now_ms);
            self.last_unacked_ms = Some(now_ms);
            self.pressure.clear();
            self.healthy = 0;
        }
    }

    pub(crate) fn observe_with_received_fps(
        &mut self,
        now_ms: u64,
        acknowledged: u32,
        received: u32,
        received_fps: f32,
        rendered_fps: f32,
        network_loss: f32,
        jitter_loss: f32,
        decode_ms: f32,
        render_ms: f32,
        rtt_ms: u32,
    ) -> u32 {
        if acknowledged < MIN_KBPS
            || acknowledged > self.ceiling
            || received > MAX_KBPS.saturating_mul(4)
            || !finite_range(received_fps, 0.0, self.fps as f32 * 2.0)
            || !finite_range(rendered_fps, 0.0, self.fps as f32 * 2.0)
            || !finite_range(network_loss, 0.0, 100.0)
            || !finite_range(jitter_loss, 0.0, 100.0)
            || !finite_range(decode_ms, 0.0, 10_000.0)
            || !finite_range(render_ms, 0.0, 10_000.0)
            || rtt_ms > 10_000
        {
            self.pressure.clear();
            self.queue_delay.reset_windows();
            self.healthy = 0;
            return 0;
        }

        if let Some(last) = self.last_sample_ms {
            if now_ms <= last {
                return 0;
            }
            if now_ms - last > MAX_SAMPLE_GAP_MS {
                self.pressure.clear();
                self.queue_delay.reset_windows();
                self.healthy = 0;
            }
        }
        self.last_sample_ms = Some(now_ms);

        if !self.confirmed_startup {
            // The startup budget includes repair packets and audio. If the
            // launch allocated no probe headroom, stop recovery at the
            // encoder target that the Host actually started with.
            if self.ceiling == self.initial {
                self.ceiling = acknowledged;
            }
            self.initial = self.initial.min(acknowledged);
            self.confirmed_startup = true;
        }

        if let Some((requested, sent_ms)) = self.pending {
            let waiting = acknowledged != requested && acknowledged == self.target;
            if waiting && now_ms.saturating_sub(sent_ms) < COMMAND_CONFIRMATION_MS {
                return 0;
            }
            if requested > self.target && acknowledged > self.target {
                if self.last_probe_ms.is_some() {
                    self.recovery_backoff = self.recovery_backoff.saturating_sub(PROBE_BACKOFF_WINDOWS);
                }
                self.last_probe_ms = Some(now_ms);
            }
            // A changed acknowledgement is authoritative even when the encoder
            // chose a different rate. A stale one must not freeze the policy,
            // though an unresponsive Host still gets one cooldown pause before
            // resending another unacknowledged command.
            self.pending = None;
            self.last_change_ms = Some(now_ms);
            self.last_unacked_ms = waiting.then_some(now_ms);
            self.pressure.clear();
            self.healthy = 0;
        }
        self.target = acknowledged;

        let frame_ms = 1000.0 / self.fps as f32;
        let processing_ms = decode_ms + render_ms;
        // A static desktop may use only a fraction of its configured bitrate.
        // A low render count alone is meaningful only with enough video demand.
        let carrying_video = received * 100 >= acknowledged * 55;
        // The frame counter measures decode units accepted in the preceding
        // stats window. High accepted cadence can reveal a presentation stall
        // even when compressed byte volume is low. RTT and recovery still use
        // the original byte-based demand signal.
        let incoming_video = received_fps >= self.fps as f32 * 0.55;
        let delayed = self.queue_delay.observe(rtt_ms, carrying_video);
        let queue_cut = self.queue_delay.should_reduce();
        let loss_threshold = self.preference.loss_threshold();
        let transport_loss = network_loss >= loss_threshold || jitter_loss >= loss_threshold;
        let hold_loss_window =
            self.hold_quality_on_loss && (network_loss > 0.0 || jitter_loss > 0.0);
        let transport_pressure =
            (!self.hold_quality_on_loss && network_loss >= loss_threshold)
                || (delayed && carrying_video);
        // A near-stall in rendered output while the receiver is still carrying
        // video is sufficient evidence of receiver-side overload. Requiring
        // transport loss or RTT growth here delays the corrective trial when
        // packets arrive normally but decode/render cannot keep up.
        // When received_fps is known and the client is rendering virtually every
        // frame the host actually sent (e.g. 10 Hz static desktop keepalives or
        // 30 fps desktop video), low rendered_fps is host cadence, not decode overload.
        let receiver_keeping_up = received_fps > 0.0 && rendered_fps >= received_fps * 0.85;
        let proc_ratio = self.preference.processing_frame_ratio();
        // Passive ISP UDP QoS policer detection (zero extra packets or CPU/GPU load
        // when healthy): heavy packet loss (>= 35%) paired with a received bitrate
        // capped well below the encoder target (< 75%) indicates a hard UDP ceiling.
        let qos_policer_hit = !self.hold_quality_on_loss
            && network_loss >= 35.0
            && received >= MIN_KBPS
            && received.saturating_mul(100) < acknowledged.saturating_mul(75)
            && (rendered_fps < self.fps as f32 * 0.35 || network_loss >= 50.0);
        // A burst can justify an immediate cut. Reserve the long cap for repeated evidence.
        let confirmed_policer = qos_policer_hit && self.last_policer_hit_ms
            .is_some_and(|prev| now_ms.saturating_sub(prev) <= MAX_SAMPLE_GAP_MS);
        self.last_policer_hit_ms = qos_policer_hit.then_some(now_ms);
        let emergency = qos_policer_hit
            || processing_ms > frame_ms * 1.5
            || (!receiver_keeping_up
                && (if self.hold_quality_on_loss {
                    incoming_video || processing_ms > frame_ms * proc_ratio
                } else {
                    transport_pressure || carrying_video || incoming_video
                })
                && rendered_fps < self.fps as f32 * 0.35);
        let pressure = emergency
            || (!hold_loss_window
                && !receiver_keeping_up
                && carrying_video
                && rendered_fps < self.fps as f32 * self.preference.render_fps_ratio())
            || (transport_loss && !self.hold_quality_on_loss)
            || processing_ms > frame_ms * proc_ratio;
        self.pressure.push_back(pressure);
        while self.pressure.len() > PRESSURE_WINDOWS {
            self.pressure.pop_front();
        }

        if emergency || queue_cut || self.pressure.iter().filter(|&&value| value).count() >= 2 {
            self.healthy = 0;
            let failed_probe = self
                .last_probe_ms
                .is_some_and(|probe| now_ms - probe < PROBE_FAILURE_MS);
            let unacked_cooldown = self
                .last_unacked_ms
                .is_some_and(|last| now_ms.saturating_sub(last) < DOWNGRADE_COOLDOWN_MS);
            if unacked_cooldown
                || (self
                    .last_change_ms
                    .is_some_and(|last| now_ms.saturating_sub(last) < DOWNGRADE_COOLDOWN_MS)
                    && !(emergency || failed_probe))
            {
                return 0;
            }
            let standard_floor = (self.initial / 2).clamp(MIN_KBPS, SAFE_FLOOR_KBPS);
            let floor = if emergency && acknowledged <= standard_floor {
                MIN_KBPS
            } else {
                standard_floor
            };
            let (downgrade_num, downgrade_den) = self.preference.downgrade_factor();
            let mut next = if emergency {
                (acknowledged / 4).min(10_000).max(floor.min(acknowledged))
            } else if queue_cut {
                (acknowledged * 4 / 5).max(floor.min(acknowledged))
            } else {
                (acknowledged * downgrade_num / downgrade_den).max(floor.min(acknowledged))
            };
            if qos_policer_hit {
                let qos_target = (received.saturating_mul(3) / 4).clamp(MIN_KBPS, acknowledged);
                let soft_ceiling = (received.saturating_mul(4) / 5).clamp(MIN_KBPS, self.ceiling);
                if confirmed_policer {
                    self.qos_ceiling = Some(self.qos_ceiling.map_or(soft_ceiling, |prev| prev.min(soft_ceiling)));
                    self.qos_ceiling_until_ms = Some(now_ms.saturating_add(QOS_CEILING_HOLD_MS));
                }
                next = next.min(qos_target);
            }
            if next < acknowledged {
                if failed_probe {
                    self.recovery_backoff = (self.recovery_backoff + PROBE_BACKOFF_WINDOWS)
                        .min(MAX_PROBE_BACKOFF_WINDOWS);
                }
                self.last_probe_ms = None;
                if delayed {
                    self.queue_delay.rate_reduced = true;
                }
                self.pending = Some((next, now_ms));
                self.pressure.clear();
                return next;
            }
        }

        if self
            .qos_ceiling_until_ms
            .is_some_and(|until| now_ms >= until)
        {
            self.qos_ceiling = None;
            self.qos_ceiling_until_ms = None;
        }
        let effective_ceiling = self
            .qos_ceiling
            .map_or(self.ceiling, |cap| self.ceiling.min(cap));

        // Allow static desktop keepalives (~10 Hz) to recover bitrate back toward
        // the initial budget once loss and queue delay have cleared.
        let low_motion_recovery = self.target < self.initial
            && received > 0
            && (rendered_fps >= 5.0 || rendered_fps >= self.fps as f32 * 0.5);
        if !pressure && !delayed && !hold_loss_window && (carrying_video || low_motion_recovery) {
            self.healthy = self.healthy.saturating_add(1);
        } else {
            self.healthy = 0;
        }
        let recovery_windows = self.preference.recovery_windows(rtt_ms >= HIGH_RTT_MS);
        if self.target < effective_ceiling
            && self.healthy >= recovery_windows + self.recovery_backoff
            && self
                .last_change_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= DOWNGRADE_COOLDOWN_MS)
        {
            let step = (self.target / self.preference.recovery_step_divisor()).max(500);
            let next = (self.target + step).min(effective_ceiling);
            self.healthy = 0;
            self.pending = Some((next, now_ms));
            return next;
        }
        0
    }
}

fn finite_range(value: f32, min: f32, max: f32) -> bool {
    value.is_finite() && (min..=max).contains(&value)
}

/// Returns a conservative launch bitrate. Preference values are 0 balanced,
/// 1 stable, 2 quality; route values are 0 unknown, 1 LAN, 2 managed overlay.
#[no_mangle]
pub extern "C" fn pl_client_auto_bitrate_startup(
    width: u32,
    height: u32,
    fps: u32,
    route: u32,
    preference: u32,
    cap_kbps: u32,
) -> u32 {
    if width < 64 || height < 64 || fps == 0 || fps > 480 || cap_kbps < MIN_KBPS {
        return 0;
    }
    let pixels_per_second = (u64::from(width) * u64::from(height)).saturating_mul(u64::from(fps));
    let p1080 = 1920u64 * 1080 * 60;
    let p1440 = 2560u64 * 1440 * 60;
    let p4k = 3840u64 * 2160 * 60;
    let base = match (route, preference) {
        (1, 0) => {
            if pixels_per_second >= p4k {
                45_000
            } else if pixels_per_second >= p1440 {
                30_000
            } else if pixels_per_second >= p1080 {
                22_000
            } else {
                15_000
            }
        }
        (1, 1) => {
            if pixels_per_second >= p1080 {
                12_000
            } else {
                8_000
            }
        }
        (1, 2) => {
            if pixels_per_second >= p4k {
                60_000
            } else if pixels_per_second >= p1440 {
                40_000
            } else {
                28_000
            }
        }
        // Managed overlay / virtual LAN (e.g. Tailscale/EasyTier/ZeroTier 100.x).
        (2, 0) => {
            if pixels_per_second >= p1440 {
                15_000
            } else if pixels_per_second >= p1080 {
                12_000
            } else {
                10_000
            }
        }
        (2, 1) => 8_000,
        (2, 2) => 20_000,
        // Unknown / public / P2P routes.
        (0, 1) => 8_000,
        (0, 2) => 18_000,
        (0, _) => {
            if pixels_per_second >= p1080 {
                12_000
            } else {
                10_000
            }
        }
        _ => 10_000,
    };
    base.min(cap_kbps).clamp(MIN_KBPS, MAX_KBPS)
}

#[no_mangle]
pub extern "C" fn pl_client_auto_bitrate_new(
    initial_budget_kbps: u32,
    ceiling_kbps: u32,
    fps: u32,
) -> *mut c_void {
    AutoBitrate::new(initial_budget_kbps, ceiling_kbps, fps).map_or(std::ptr::null_mut(), |state| {
        Box::into_raw(Box::new(state)).cast()
    })
}

/// Creates a controller with optional loss handling. Bit zero of `options`
/// holds the selected quality against transport loss while preserving the
/// independent decoder/render overload response.
#[no_mangle]
pub extern "C" fn pl_client_auto_bitrate_new_with_options(
    initial_budget_kbps: u32,
    ceiling_kbps: u32,
    fps: u32,
    options: u32,
) -> *mut c_void {
    AutoBitrate::new_with_options(
        initial_budget_kbps,
        ceiling_kbps,
        fps,
        options & 1 != 0,
    )
    .map_or(std::ptr::null_mut(), |state| {
        Box::into_raw(Box::new(state)).cast()
    })
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_auto_bitrate_free(state: *mut c_void) {
    if !state.is_null() {
        drop(Box::from_raw(state.cast::<AutoBitrate>()));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_auto_bitrate_set_fps(state: *mut c_void, fps: u32) {
    if let Some(state) = state.cast::<AutoBitrate>().as_mut() {
        state.set_fps(fps);
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_auto_bitrate_observe(
    state: *mut c_void,
    now_ms: u64,
    acknowledged_kbps: u32,
    received_kbps: u32,
    received_fps: f32,
    rendered_fps: f32,
    network_loss_percent: f32,
    jitter_loss_percent: f32,
    decode_ms: f32,
    render_ms: f32,
    rtt_ms: u32,
) -> u32 {
    let Some(state) = state.cast::<AutoBitrate>().as_mut() else {
        return 0;
    };
    state.observe_with_received_fps(
        now_ms,
        acknowledged_kbps,
        received_kbps,
        received_fps,
        rendered_fps,
        network_loss_percent,
        jitter_loss_percent,
        decode_ms,
        render_ms,
        rtt_ms,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(
        state: &mut AutoBitrate,
        t: u64,
        ack: u32,
        fps: f32,
        loss: f32,
        jitter: f32,
        decode: f32,
        render: f32,
    ) -> u32 {
        state.observe(t, ack, ack, fps, loss, jitter, decode, render, 20)
    }

    #[test]
    fn startup_caps_are_conservative_and_respect_manual_ceiling() {
        assert_eq!(
            pl_client_auto_bitrate_startup(2560, 1440, 60, 1, 0, 45000),
            30000
        );
        assert_eq!(
            pl_client_auto_bitrate_startup(1920, 1080, 60, 1, 0, 45000),
            22000
        );
        assert_eq!(
            pl_client_auto_bitrate_startup(3840, 2160, 60, 1, 0, 45000),
            45000
        );
        assert_eq!(
            pl_client_auto_bitrate_startup(2560, 1440, 60, 0, 2, 45000),
            18000
        );
        assert_eq!(pl_client_auto_bitrate_startup(2560, 1440, 60, 2, 0, 45000), 15000);
        assert_eq!(pl_client_auto_bitrate_startup(2560, 1440, 60, 2, 1, 45000), 8000);
        assert_eq!(pl_client_auto_bitrate_startup(2560, 1440, 60, 2, 2, 45000), 20000);
        // Both the configured ceiling and protocol minimum still bound the result.
        assert_eq!(pl_client_auto_bitrate_startup(1280, 720, 30, 2, 2, 9000), 9000);
        assert_eq!(pl_client_auto_bitrate_startup(1280, 720, 30, 2, 1, 5000), 5000);
        assert_eq!(
            pl_client_auto_bitrate_startup(2560, 1440, 60, 1, 2, 12000),
            12000
        );
        assert_eq!(pl_client_auto_bitrate_startup(2560, 1440, 60, 1, 0, 499), 0);
    }

    #[test]
    fn optional_hold_quality_suppresses_loss_only_changes_but_keeps_receiver_emergency() {
        let state = pl_client_auto_bitrate_new_with_options(45_000, 45_000, 60, 1);
        assert!(!state.is_null());
        for second in 0..12 {
            assert_eq!(
                unsafe {
                    pl_client_auto_bitrate_observe(
                        state,
                        second * 1000,
                        45_000,
                        40_000,
                        0.0,
                        if second % 3 == 1 { 30.0 } else { 60.0 },
                        if second % 3 == 1 { 5.0 } else { 0.0 },
                        0.0,
                        2.0,
                        2.0,
                        30,
                    )
                },
                0,
                "loss-only sample {second} must preserve the current quality"
            );
        }

        // Real decode overload remains actionable even while loss is present.
        assert_eq!(
            unsafe {
                pl_client_auto_bitrate_observe(
                    state, 12_000, 45_000, 40_000, 0.0, 30.0, 5.0, 0.0, 30.0, 2.0, 30,
                )
            },
            10_000
        );
        unsafe { pl_client_auto_bitrate_free(state) };
    }

    #[test]
    fn throughput_expires_on_the_sixty_second_boundary_and_ignores_empty_windows() {
        let mut history = ThroughputHistory::default();
        assert_eq!(history.observe(0, 2_000), 2_000);
        assert_eq!(history.observe(1000, 10_000), 2_000);
        assert_eq!(history.observe(2000, 8_000), 2_000);
        assert_eq!(history.observe(3000, 3_000), 2_000);
        assert_eq!(history.observe(4000, 6_000), 3_000);
        assert_eq!(history.observe(59999, 0), 3_000);
        assert_eq!(history.observe(60000, 0), 3_000);
        assert_eq!(history.observe(63000, 0), 6_000);
        assert_eq!(history.observe(64000, 0), 0);
    }

    #[test]
    fn collapse_after_confirmed_probe_cuts_immediately_and_delays_another_increase() {
        let mut state = AutoBitrate::new(10_000, 45_000, 60).unwrap();
        for second in 0..RECOVERY_WINDOWS - 1 {
            assert_eq!(sample(&mut state, u64::from(second) * 1000, 10_000, 60.0, 0.0, 0.0, 2.0, 2.0), 0);
        }
        assert_eq!(sample(&mut state, 14_000, 10_000, 60.0, 0.0, 0.0, 2.0, 2.0), 11_000);
        assert_eq!(sample(&mut state, 15_000, 11_000, 60.0, 0.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(sample(&mut state, 16_000, 11_000, 1.2, 0.0, 0.0, 2.0, 2.0), 5_000);

        let clean_windows = RECOVERY_WINDOWS + PROBE_BACKOFF_WINDOWS;
        for second in 0..clean_windows - 1 {
            assert_eq!(sample(&mut state, 17_000 + u64::from(second) * 1000, 5_000, 60.0, 0.0, 0.0, 2.0, 2.0), 0);
        }
        let next_probe = 17_000 + u64::from(clean_windows - 1) * 1000;
        assert_eq!(sample(&mut state, next_probe, 5_000, 60.0, 0.0, 0.0, 2.0, 2.0), 5_500);
    }

    #[test]
    fn paths_at_two_hundred_ms_rtt_require_eighteen_clean_samples() {
        let mut state = AutoBitrate::new(10_000, 45_000, 60).unwrap();
        for second in 0..HIGH_RTT_RECOVERY_WINDOWS {
            let target = state.observe(u64::from(second) * 1000, 10_000, 10_000, 60.0, 0.0, 0.0, 2.0, 2.0, HIGH_RTT_MS);
            assert_eq!(target, if second + 1 == HIGH_RTT_RECOVERY_WINDOWS { 11_000 } else { 0 });
        }
    }

    #[test]
    fn conservative_45mbps_start_retains_cap_and_reduces_again_on_late_loss() {
        let configured_cap = 45_000;
        let initial = pl_client_auto_bitrate_startup(2560, 1440, 60, 1, 0, configured_cap);
        assert_eq!(initial, 30_000);
        let mut state = AutoBitrate::new(initial, configured_cap, 60).unwrap();

        // Good startup telemetry is not permission to immediately jump back
        // toward the user's configured maximum. Probe only after the full
        // healthy window, then wait for the Host's actual encoder ACK.
        for second in 0..RECOVERY_WINDOWS - 1 {
            assert_eq!(sample(&mut state, u64::from(second) * 1000, initial, 60.0, 0.0, 0.0, 2.0, 2.0), 0);
        }
        assert_eq!(sample(&mut state, 14_000, initial, 60.0, 0.0, 0.0, 2.0, 2.0), 33_000);
        assert_eq!(sample(&mut state, 15_000, 33_000, 60.0, 0.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(state.ceiling, configured_cap);

        // A later poor-delivery/late-frame window with output below 35% FPS
        // triggers the existing emergency trial after its normal cooldown.
        assert_eq!(
            state.observe(20_000, 33_000, 2_000, 8.0, 5.0, 4.0, 2.0, 2.0, 20),
            8_250
        );
    }

    #[test]
    fn collapsed_decoder_at_45mbps_gets_a_prompt_trial_at_10mbps() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        let request = sample(&mut state, 0, 45000, 1.2, 0.0, 0.0, 40.0, 10.0);
        assert_eq!(request, 10000);
        // Pending command is not stacked while waiting for the Host ACK.
        assert_eq!(
            sample(&mut state, 1000, 45000, 1.2, 0.0, 0.0, 40.0, 10.0),
            0
        );
        assert_eq!(sample(&mut state, 2000, 10000, 58.0, 0.0, 0.0, 5.0, 3.0), 0);
        assert!(state.pending.is_none());
    }

    #[test]
    fn low_render_rate_without_processing_or_transport_pressure_needs_demand() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        for i in 0..4 {
            assert_eq!(
                state.observe(i * 1000, 45000, 300, 1.2, 0.0, 0.0, 2.0, 2.0, 20),
                0
            );
        }
        assert_eq!(sample(&mut state, 4000, 45000, 30.0, 0.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(sample(&mut state, 5000, 45000, 30.0, 0.0, 0.0, 2.0, 2.0), 33750);
    }

    #[test]
    fn one_severe_render_starvation_window_cuts_even_when_delivery_is_healthy() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        // The 45 Mbps stream is still delivering >55% of the acknowledged
        // rate, but rendering has collapsed below 35% of the requested FPS.
        // No network loss, RTT spike, or expensive completed decode is needed
        // to identify this as receiver-side starvation.
        assert_eq!(
            state.observe(0, 45000, 30000, 1.2, 0.0, 0.0, 2.0, 2.0, 20),
            10000
        );
    }

    #[test]
    fn incoming_frames_detect_demand_when_decoder_byte_count_is_low() {
        let state = Box::into_raw(Box::new(AutoBitrate::new(45_000, 45_000, 60).unwrap()))
            .cast::<c_void>();

        // Decoder-submitted bytes are below the existing 55% delivery test,
        // but Moonlight saw a full incoming frame cadence before rendering
        // collapsed. Cut immediately from the 45 Mbps ACK to the 10 Mbps trial.
        let requested = unsafe {
            pl_client_auto_bitrate_observe(
                state, 0, 45_000, 8_000, 60.0, 1.2, 0.0, 0.0, 2.0, 2.0, 20,
            )
        };
        assert_eq!(requested, 10_000);
        unsafe { pl_client_auto_bitrate_free(state) };
    }

    #[test]
    fn sparse_incoming_frames_and_low_byte_rate_do_not_mistake_static_content_for_overload() {
        let mut state = AutoBitrate::new(45_000, 45_000, 60).unwrap();
        assert_eq!(
            state.observe_with_received_fps(
                0, 45_000, 8_000, 2.0, 1.2, 0.0, 0.0, 2.0, 2.0, 20
            ),
            0
        );
    }

    #[test]
    fn incoming_frame_cadence_does_not_enable_rtt_only_queue_cuts() {
        let mut state = AutoBitrate::new(10_000, 10_000, 60).unwrap();
        for tick in 0..5 {
            assert_eq!(
                state.observe_with_received_fps(
                    tick * 1000, 10_000, 300, 60.0, 60.0, 0.0, 0.0, 2.0, 2.0, 280
                ),
                0
            );
        }
        for tick in 5..20 {
            assert_eq!(
                state.observe_with_received_fps(
                    tick * 1000, 10_000, 300, 60.0, 60.0, 0.0, 0.0, 2.0, 2.0, 520
                ),
                0
            );
        }
    }

    #[test]
    fn severe_low_fps_without_video_demand_does_not_cut() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        assert_eq!(
            state.observe(0, 45000, 300, 1.2, 0.0, 0.0, 2.0, 2.0, 20),
            0
        );
    }

    #[test]
    fn transport_evidence_allows_prompt_emergency_cut_from_45mbps() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        assert_eq!(sample(&mut state, 0, 45000, 1.2, 5.0, 0.0, 2.0, 2.0), 10000);
        assert_eq!(
            sample(&mut state, 1000, 45000, 1.2, 5.0, 0.0, 2.0, 2.0),
            0
        );
    }

    #[test]
    fn a_confirmed_encoder_rate_can_differ_from_the_request() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        assert_eq!(sample(&mut state, 0, 45000, 1.2, 5.0, 0.0, 2.0, 2.0), 10000);
        assert_eq!(sample(&mut state, 1000, 45000, 1.2, 5.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(sample(&mut state, 2000, 12000, 60.0, 0.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(state.target, 12000);
        assert!(state.pending.is_none());
    }

    #[test]
    fn a_stale_positive_acknowledgement_does_not_freeze_automatic_bitrate() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        let mut observe = |time| sample(&mut state, time, 45000, 1.2, 5.0, 0.0, 2.0, 2.0);
        assert_eq!(observe(0), 10000);
        assert_eq!(observe(1000), 0);
        for tick in 2..13 {
            assert_eq!(observe(tick * 1000), 0);
        }
        assert_eq!(observe(13000), 10000);
        assert_eq!(observe(14000), 0);
    }

    #[test]
    fn sustained_loss_downgrades_and_recovers_to_the_confirmed_ceiling() {
        let mut fixed = AutoBitrate::new(10000, 10000, 60).unwrap();
        assert_eq!(sample(&mut fixed, 0, 10000, 60.0, 5.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(
            sample(&mut fixed, 1000, 10000, 60.0, 5.0, 0.0, 2.0, 2.0),
            7500
        );
        for i in 0..RECOVERY_WINDOWS {
            assert_eq!(
                sample(
                    &mut fixed,
                    7000 + u64::from(i) * 1000,
                    7500,
                    60.0,
                    0.0,
                    0.0,
                    2.0,
                    2.0
                ),
                if i + 1 == RECOVERY_WINDOWS { 8250 } else { 0 }
            );
        }

        let mut adaptive = AutoBitrate::new(10000, 20000, 60).unwrap();
        for i in 0..RECOVERY_WINDOWS {
            let result = sample(
                &mut adaptive,
                i as u64 * 1000,
                10000,
                60.0,
                0.0,
                0.0,
                2.0,
                2.0,
            );
            if i + 1 < RECOVERY_WINDOWS {
                assert_eq!(result, 0);
            } else {
                assert_eq!(result, 11000);
            }
        }
    }

    #[test]
    fn confirmed_encoder_rate_keeps_recovery_inside_the_startup_budget() {
        let mut state = AutoBitrate::new(10000, 10000, 60).unwrap();
        assert_eq!(sample(&mut state, 0, 7500, 60.0, 5.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(
            sample(&mut state, 1000, 7500, 60.0, 5.0, 0.0, 2.0, 2.0),
            5625
        );
        assert_eq!(state.ceiling, 7500);
    }

    #[test]
    fn invalid_telemetry_and_static_content_do_not_trigger_a_rate_change() {
        let mut state = AutoBitrate::new(10000, 10000, 60).unwrap();
        assert_eq!(
            state.observe(0, 10000, 500_000, f32::NAN, 0.0, 0.0, 0.0, 0.0, 10),
            0
        );
        assert_eq!(
            state.observe(1000, 10000, 0, 60.0, 0.0, 0.0, 2.0, 2.0, 10),
            0
        );
        assert_eq!(
            state.observe(2000, 10000, 500, 60.0, 0.0, 0.0, 2.0, 2.0, 10),
            0
        );
    }

    #[test]
    fn persistent_queue_delay_requires_a_session_baseline_and_video_demand() {
        let mut state = AutoBitrate::new(10_000, 10_000, 60).unwrap();
        let observe = |state: &mut AutoBitrate, t, ack, received, rtt| {
            state.observe(t, ack, received, 60.0, 0.0, 0.0, 2.0, 2.0, rtt)
        };
        for tick in 0..5 {
            assert_eq!(observe(&mut state, tick * 1000, 10_000, 7000, 280), 0);
        }
        for tick in 5..8 {
            assert_eq!(observe(&mut state, tick * 1000, 10_000, 300, 520), 0);
        }
        for tick in 8..10 {
            assert_eq!(observe(&mut state, tick * 1000, 10_000, 7000, 520), 0);
        }
        assert_eq!(observe(&mut state, 10_000, 10_000, 7000, 520), 8_000);
        for tick in 11..30 {
            assert_eq!(observe(&mut state, tick * 1000, 8_000, 7000, 520), 0);
        }
    }

    #[test]
    fn duplicated_or_stale_samples_do_not_accumulate_pressure() {
        let mut state = AutoBitrate::new(10_000, 10_000, 60).unwrap();
        // Moderate render pressure uses the ordinary two-window rule, keeping
        // this fixture focused on duplicate/stale sample handling.
        assert_eq!(sample(&mut state, 1000, 10_000, 30.0, 0.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(sample(&mut state, 1000, 10_000, 30.0, 0.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(sample(&mut state, 5000, 10_000, 30.0, 0.0, 0.0, 2.0, 2.0), 0);
        assert_eq!(
            sample(&mut state, 6000, 10_000, 30.0, 0.0, 0.0, 2.0, 2.0),
            7_500
        );
    }

    #[test]
    fn passive_isp_qos_policer_snaps_below_measured_throughput_and_holds_soft_ceiling() {
        let mut state = AutoBitrate::new(23_000, 35_000, 60).unwrap();
        // Healthy first second: zero QoS interference.
        assert_eq!(
            state.observe_with_received_fps(1_000, 23_000, 5_554, 56.0, 53.0, 0.0, 0.0, 1.8, 0.1, 39),
            0
        );
        // Second 2: ISP hard UDP policer caps received throughput at ~2754 kbps with 76.7% loss.
        // ABR must immediately snap to 75% of received (~2065 kbps) instead of 23000/4=5750 kbps.
        let snapped = state.observe_with_received_fps(
            2_000, 23_000, 2_754, 0.0, 0.0, 76.7, 0.0, 0.0, 0.0, 39,
        );
        assert_eq!(snapped, 2_065);
        assert_eq!(state.qos_ceiling, None);
        let reduced = state.observe_with_received_fps(
            3_000, snapped, 1_200, 0.0, 0.0, 76.7, 0.0, 0.0, 0.0, 39,
        );
        assert_eq!(state.qos_ceiling, Some(960));
        // The second loss burst confirms a ceiling after the encoder acknowledged the first cut.
        let mut recovered = 0;
        for sec in 4..30 {
            let next = state.observe_with_received_fps(
                sec * 1_000,
                reduced,
                reduced,
                60.0,
                60.0,
                0.0,
                0.0,
                0.4,
                0.02,
                45,
            );
            if next > 0 {
                recovered = next;
                break;
            }
        }
        assert_eq!(recovered, 960);
    }

    #[test]
    fn emergency_decode_overload_bypasses_cooldown_and_steps_below_safe_floor_when_sustained() {
        let mut state = AutoBitrate::new(45_000, 45_000, 60).unwrap();
        // t=0: severe decode backlog (40ms decode, 5 fps) immediately cuts 45 Mbps -> 10 Mbps.
        assert_eq!(sample(&mut state, 0, 45_000, 5.0, 0.0, 0.0, 40.0, 2.0), 10_000);
        // t=1s (inside 5s DOWNGRADE_COOLDOWN_MS): Host ACKed 10 Mbps, but decode is STILL 40ms.
        // Emergency bypasses cooldown and cuts to standard_floor (8_000 kbps).
        assert_eq!(sample(&mut state, 1_000, 10_000, 5.0, 0.0, 0.0, 40.0, 2.0), 8_000);
        // t=2s (still inside cooldown): Host ACKed 8 Mbps, decode is STILL severely overloaded.
        // Sustained emergency at/below standard_floor drops floor to MIN_KBPS -> 2_000 kbps.
        assert_eq!(sample(&mut state, 2_000, 8_000, 5.0, 0.0, 0.0, 40.0, 2.0), 2_000);
    }

    #[test]
    fn permanent_upward_rtt_route_shift_adapts_baseline_and_recovers_bitrate() {
        let mut state = AutoBitrate::new(30_000, 45_000, 60).unwrap();
        // Establish low-latency baseline at 12ms.
        for tick in 0..5 {
            assert_eq!(
                state.observe_with_received_fps(
                    tick * 1000,
                    30_000,
                    27_000,
                    60.0,
                    60.0,
                    0.0,
                    0.0,
                    2.0,
                    1.0,
                    12,
                ),
                0
            );
        }

        // Route shifts permanently to 45ms (> 12 + 25 = 37ms), triggering initial queue_cut to 24_000.
        let mut ack = 30_000;
        let mut saw_cut = false;
        let mut recovered = 0;
        for tick in 5..80 {
            let req = state.observe_with_received_fps(
                tick * 1000,
                ack,
                ack * 9 / 10,
                60.0,
                60.0,
                0.0,
                0.0,
                2.0,
                1.0,
                45,
            );
            if req > 0 {
                if req < ack {
                    saw_cut = true;
                    ack = req;
                } else if saw_cut && req > ack {
                    recovered = req;
                    break;
                }
            }
        }
        assert!(saw_cut, "expected initial queue_cut on sudden 12ms -> 45ms jump");
        assert!(
            recovered > 24_000,
            "expected bitrate to recover after baseline_ms adapted to 45ms route shift, got {recovered}"
        );
    }
}
