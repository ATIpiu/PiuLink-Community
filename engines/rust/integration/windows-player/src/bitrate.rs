#[path = "client_auto_bitrate.rs"]
mod policy;

use crate::Input;
pub use policy::AutoBitratePreference;
use policy::{AutoBitrate, ThroughputHistory};

const MIN_KBPS: u32 = 500;
const MAX_LIVE_KBPS: u32 = 150_000;
const MAX_INITIAL_KBPS: u32 = 500_000;
const CONFIRMATION_MS: u64 = 8_000;
const INITIAL_RETRY_BACKOFF_MS: u64 = 2_000;
const MAX_RETRY_BACKOFF_MS: u64 = 16_000;
const MAX_UNCONFIRMED_FAILURES: u8 = 4;
const REPLY: u16 = 0x55a1;
const SET: u32 = 1;
const READBACK: u32 = 2;
const WAN_IDR_STORM: u32 = 6;

/// One measured interval. Optional counters stay unknown until their source reports.
#[derive(Clone, Copy, Debug, Default)]
pub struct BitrateSample {
    pub received_kbps: u32,
    pub received_fps: f32,
    pub rendered_fps: Option<f32>,
    pub network_loss_percent: Option<f32>,
    pub jitter_loss_percent: Option<f32>,
    pub decode_ms: Option<f32>,
    pub render_ms: Option<f32>,
    pub host_ms: Option<f32>,
    pub rtt_ms: Option<u32>,
    pub fec_recovered_source_percent: Option<f32>,
    pub idr_storm_count: u32,
    pub wan_relief_kbps: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct BitrateTelemetry {
    pub auto_selected: bool,
    pub auto_active: bool,
    pub requested_kbps: Option<u32>,
    pub confirmed_kbps: Option<u32>,
    pub lower_quartile_kbps: Option<u32>,
    pub sample: Option<BitrateSample>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Request {
    Read,
    Set(u32),
}

pub struct BitrateController {
    policy: Option<AutoBitrate>,
    history: ThroughputHistory,
    startup: u32,
    ceiling: u32,
    fps: u32,
    hold_quality_on_loss: bool,
    preference: AutoBitratePreference,
    automatic: bool,
    unavailable: bool,
    readback: bool,
    pending: Option<(Request, u64)>,
    consecutive_failures: u8,
    retry_after_ms: Option<u64>,
    target: Option<u32>,
    confirmed: Option<u32>,
    measured: Option<(u64, BitrateSample)>,
    lower_quartile: Option<u32>,
    host_idr_storm_count: u32,
    host_wan_relief_kbps: u32,
}

impl BitrateController {
    pub fn new(
        automatic: bool,
        startup_kbps: u32,
        ceiling_kbps: u32,
        fps: u32,
        hold_quality_on_loss: bool,
    ) -> Self {
        Self::new_with_preference(
            automatic,
            startup_kbps,
            ceiling_kbps,
            fps,
            hold_quality_on_loss,
            AutoBitratePreference::Balanced,
        )
    }

    pub fn new_with_preference(
        automatic: bool,
        startup_kbps: u32,
        ceiling_kbps: u32,
        fps: u32,
        hold_quality_on_loss: bool,
        preference: AutoBitratePreference,
    ) -> Self {
        let ceiling = ceiling_kbps.clamp(MIN_KBPS, MAX_LIVE_KBPS);
        let startup = startup_kbps.clamp(MIN_KBPS, ceiling);
        Self {
            policy: AutoBitrate::new_with_preference(
                startup,
                ceiling,
                fps,
                hold_quality_on_loss,
                preference,
            ),
            history: ThroughputHistory::default(),
            startup,
            ceiling,
            fps,
            hold_quality_on_loss,
            preference,
            automatic,
            unavailable: false,
            readback: true,
            pending: None,
            consecutive_failures: 0,
            retry_after_ms: None,
            target: None,
            confirmed: None,
            measured: None,
            lower_quartile: None,
            host_idr_storm_count: 0,
            host_wan_relief_kbps: 0,
        }
    }

    /// Selects a fixed live bitrate. A newer selection replaces a queued one.
    pub fn select_manual(&mut self, kbps: u32) -> bool {
        if !(MIN_KBPS..=self.ceiling).contains(&kbps) {
            return false;
        }
        self.automatic = false;
        self.unavailable = false;
        self.readback = false;
        self.consecutive_failures = 0;
        self.retry_after_ms = None;
        self.target = Some(kbps);
        if matches!(self.pending, Some((Request::Read, _))) {
            self.pending = None;
        }
        true
    }

    /// Reads the encoder's present video rate before resuming automatic control.
    pub fn restore_auto(&mut self) -> bool {
        let Some(policy) = AutoBitrate::new_with_preference(
            self.startup,
            self.ceiling,
            self.fps,
            self.hold_quality_on_loss,
            self.preference,
        ) else {
            return false;
        };
        self.policy = Some(policy);
        self.automatic = true;
        self.unavailable = false;
        self.consecutive_failures = 0;
        self.retry_after_ms = None;
        self.target = None;
        self.readback = true;
        true
    }

    pub fn set_fps(&mut self, fps: u32) {
        if (15..=480).contains(&fps) {
            self.fps = fps;
            if let Some(policy) = &mut self.policy {
                policy.set_fps(fps);
            }
        }
    }

    fn record_timeout_backoff(&mut self, now_ms: u64, timed_out_req: Request) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if matches!(timed_out_req, Request::Read) && self.confirmed.is_none() {
            if self.consecutive_failures >= MAX_UNCONFIRMED_FAILURES {
                self.unavailable = true;
                self.retry_after_ms = None;
                self.target = None;
                return;
            }
            self.readback = true;
        } else {
            self.target = None;
            if let Some(policy) = &mut self.policy {
                policy.note_command_timeout(now_ms);
            }
        }
        let shift = u32::from(self.consecutive_failures.saturating_sub(1)).min(3);
        let backoff_ms = (INITIAL_RETRY_BACKOFF_MS << shift).min(MAX_RETRY_BACKOFF_MS);
        self.retry_after_ms = Some(now_ms.saturating_add(backoff_ms));
    }

    pub fn poll(&mut self, now_ms: u64) -> Option<Input> {
        if let Some((request, sent)) = self.pending {
            if now_ms.saturating_sub(sent) < CONFIRMATION_MS {
                return None;
            }
            self.pending = None;
            if self.readback
                || self
                    .target
                    .is_some_and(|value| !self.automatic && request != Request::Set(value))
            {
                // An explicit newer UI choice can still proceed after an older timeout.
                self.unavailable = false;
                self.retry_after_ms = None;
            } else if !self.automatic {
                self.unavailable = true;
                self.target = None;
            } else {
                self.record_timeout_backoff(now_ms, request);
                return None;
            }
        }
        if self.unavailable {
            return None;
        }
        if let Some(retry_after) = self.retry_after_ms {
            if now_ms < retry_after {
                return None;
            }
            self.retry_after_ms = None;
        }
        let request = if self.readback {
            self.readback = false;
            Request::Read
        } else {
            let target = self.target?;
            if self.confirmed == Some(target) {
                self.target = None;
                return None;
            }
            Request::Set(target)
        };
        self.pending = Some((request, now_ms));
        let (operation, value) = match request {
            Request::Read => (READBACK, READBACK),
            Request::Set(rate) => (SET, rate),
        };
        Some(Input::Extension { operation, value })
    }

    /// Receives a validated encrypted control message from the session transport.
    pub fn acknowledge(&mut self, kind: u16, payload: &[u8]) {
        let (REPLY, [op, op_b, op_c, op_d, a, b, c, d]) = (kind, payload) else {
            return;
        };
        let operation = u32::from_le_bytes([*op, *op_b, *op_c, *op_d]);
        let value = u32::from_le_bytes([*a, *b, *c, *d]);
        if operation == WAN_IDR_STORM {
            self.host_idr_storm_count = value >> 20;
            self.host_wan_relief_kbps = value & 0xF_FFFF;
            if let Some((_, ref mut sample)) = self.measured {
                sample.idr_storm_count = self.host_idr_storm_count;
                sample.wan_relief_kbps = self.host_wan_relief_kbps;
            }
            return;
        }
        let Some((request, _)) = self.pending else {
            return;
        };
        let kbps = value;
        let matches = match request {
            Request::Read => {
                operation == READBACK
                    && (kbps == 0 || (MIN_KBPS..=MAX_INITIAL_KBPS).contains(&kbps))
            }
            Request::Set(rate) => operation == SET && (kbps == 0 || kbps == rate),
        };
        if !matches {
            return;
        }
        self.pending = None;
        if let Request::Set(requested) = request {
            if self.target == Some(requested) {
                self.target = None;
            }
        }
        if kbps == 0 {
            self.unavailable = !self.readback && self.target.is_none();
            return;
        }
        self.consecutive_failures = 0;
        self.retry_after_ms = None;
        self.confirmed = Some(kbps);
        if self.automatic && kbps > self.ceiling && self.target.is_none()
            && matches!(request, Request::Read)
        {
            self.target = Some(self.ceiling);
        }
    }

    pub fn observe(&mut self, now_ms: u64, mut sample: BitrateSample) {
        if self
            .measured
            .is_some_and(|(previous, _)| now_ms <= previous)
        {
            return;
        }
        if sample.idr_storm_count == 0 {
            sample.idr_storm_count = self.host_idr_storm_count;
        }
        if sample.wan_relief_kbps == 0 {
            sample.wan_relief_kbps = self.host_wan_relief_kbps;
        }
        self.measured = Some((now_ms, sample));
        self.lower_quartile =
            Some(self.history.observe(now_ms, sample.received_kbps)).filter(|rate| *rate != 0);
        if !self.automatic
            || self.unavailable
            || self.readback
            || self.pending.is_some()
            || self.target.is_some()
        {
            return;
        }
        if let Some(retry_after) = self.retry_after_ms {
            if now_ms < retry_after {
                return;
            }
            self.retry_after_ms = None;
        }
        let (Some(acknowledged), Some(policy), Some(rendered_fps)) =
            (self.confirmed, &mut self.policy, sample.rendered_fps)
        else {
            return;
        };
        let target = policy.observe_with_received_fps(
            now_ms,
            acknowledged,
            sample.received_kbps,
            sample.received_fps,
            rendered_fps,
            sample.network_loss_percent.unwrap_or(0.0),
            sample.jitter_loss_percent.unwrap_or(0.0),
            sample.decode_ms.unwrap_or(0.0),
            sample.render_ms.unwrap_or(0.0),
            sample.rtt_ms.unwrap_or(0),
        );
        if (MIN_KBPS..=self.ceiling).contains(&target) && target != acknowledged {
            self.target = Some(target);
        }
    }

    pub fn telemetry(&self) -> BitrateTelemetry {
        BitrateTelemetry {
            auto_selected: self.automatic,
            auto_active: self.automatic
                && !self.unavailable
                && self.retry_after_ms.is_none()
                && self.policy.is_some()
                && !self.readback
                && !matches!(self.pending, Some((Request::Read, _)))
                && self.confirmed.is_some_and(|rate| rate <= self.ceiling),
            requested_kbps: self.target,
            confirmed_kbps: self.confirmed,
            lower_quartile_kbps: self.lower_quartile,
            sample: self.measured.map(|(_, value)| value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(input: Option<Input>) -> Option<(u32, u32)> {
        match input {
            Some(Input::Extension { operation, value }) => Some((operation, value)),
            _ => None,
        }
    }

    fn acknowledge(state: &mut BitrateController, operation: u32, kbps: u32) {
        let mut payload = [0; 8];
        payload[..4].copy_from_slice(&operation.to_le_bytes());
        payload[4..].copy_from_slice(&kbps.to_le_bytes());
        state.acknowledge(REPLY, &payload);
    }

    fn loss_sample() -> BitrateSample {
        BitrateSample {
            received_kbps: 18_000,
            received_fps: 56.0,
            rendered_fps: Some(56.0),
            network_loss_percent: Some(4.0),
            decode_ms: Some(2.0),
            render_ms: Some(2.0),
            rtt_ms: Some(25),
            ..BitrateSample::default()
        }
    }

    #[test]
    fn high_startup_readback_requests_supported_ceiling() {
        let mut state = BitrateController::new(true, 150_000, 150_000, 60, false);
        assert_eq!(command(state.poll(0)), Some((READBACK, READBACK)));
        acknowledge(&mut state, READBACK, 180_000);
        assert_eq!(command(state.poll(1)), Some((SET, 150_000)));
        acknowledge(&mut state, SET, 150_000);
        assert!(state.telemetry().auto_active);
    }

    #[test]
    fn manual_lock_ignores_old_readback_and_restore_queries_encoder_again() {
        let mut state = BitrateController::new(true, 8_000, 32_000, 60, false);
        assert_eq!(command(state.poll(0)), Some((READBACK, READBACK)));
        assert!(state.select_manual(16_000));
        assert!(!state.select_manual(35_000));
        assert_eq!(command(state.poll(10)), Some((SET, 16_000)));
        acknowledge(&mut state, READBACK, 7_100);
        acknowledge(&mut state, SET, 14_000);
        assert_eq!(state.telemetry().confirmed_kbps, None);
        acknowledge(&mut state, SET, 16_000);
        assert_eq!(state.telemetry().confirmed_kbps, Some(16_000));
        assert!(!state.telemetry().auto_selected);
        assert!(state.restore_auto());
        assert_eq!(command(state.poll(11)), Some((READBACK, READBACK)));
        assert!(!state.telemetry().auto_active);
        acknowledge(&mut state, READBACK, 15_600);
        assert!(state.telemetry().auto_active);
        assert_eq!(state.telemetry().confirmed_kbps, Some(15_600));
        assert!(state.poll(12).is_none());
    }

    #[test]
    fn measured_pressure_changes_rate_unless_transport_hold_is_selected() {
        for hold in [false, true] {
            let mut state = BitrateController::new(true, 16_000, 32_000, 60, hold);
            assert_eq!(command(state.poll(0)), Some((READBACK, READBACK)));
            acknowledge(&mut state, READBACK, 16_000);
            state.observe(1_000, loss_sample());
            assert!(state.poll(1_000).is_none());
            state.observe(2_000, loss_sample());
            assert_eq!(command(state.poll(2_000)), (!hold).then_some((SET, 12_000)));
            assert_eq!(state.telemetry().confirmed_kbps, Some(16_000));
            assert_eq!(state.telemetry().lower_quartile_kbps, Some(18_000));
        }
    }

    #[test]
    fn unavailable_feedback_preserves_the_last_confirmed_rate() {
        let mut state = BitrateController::new(true, 16_000, 32_000, 60, false);
        assert_eq!(command(state.poll(0)), Some((READBACK, READBACK)));
        acknowledge(&mut state, READBACK, 16_000);
        let missing_render = BitrateSample {
            rendered_fps: None,
            ..loss_sample()
        };
        for second in 1..=4 {
            state.observe(second * 1_000, missing_render);
            assert!(state.poll(second * 1_000).is_none());
        }
        state.observe(5_000, loss_sample());
        state.observe(6_000, loss_sample());
        assert_eq!(command(state.poll(6_000)), Some((SET, 12_000)));
        assert!(state.poll(14_000).is_none());
        assert!(!state.telemetry().auto_active);
        assert_eq!(state.telemetry().confirmed_kbps, Some(16_000));
        assert_eq!(state.telemetry().requested_kbps, None);
    }

    #[test]
    fn preference_changes_downgrade_sensitivity_at_runtime() {
        let mild_loss = BitrateSample {
            received_kbps: 18_000,
            received_fps: 60.0,
            rendered_fps: Some(60.0),
            network_loss_percent: Some(1.5),
            decode_ms: Some(2.0),
            render_ms: Some(2.0),
            rtt_ms: Some(20),
            ..BitrateSample::default()
        };
        let mut stable = BitrateController::new_with_preference(
            true,
            16_000,
            32_000,
            60,
            false,
            AutoBitratePreference::Stable,
        );
        let mut quality = BitrateController::new_with_preference(
            true,
            16_000,
            32_000,
            60,
            false,
            AutoBitratePreference::Quality,
        );
        assert_eq!(command(stable.poll(0)), Some((READBACK, READBACK)));
        assert_eq!(command(quality.poll(0)), Some((READBACK, READBACK)));
        acknowledge(&mut stable, READBACK, 16_000);
        acknowledge(&mut quality, READBACK, 16_000);

        stable.observe(1_000, mild_loss);
        stable.observe(2_000, mild_loss);
        quality.observe(1_000, mild_loss);
        quality.observe(2_000, mild_loss);

        // 1.5% loss triggers downgrade under Stable (threshold 1.0%) but not Quality (threshold 3.5%).
        assert!(matches!(command(stable.poll(2_000)), Some((SET, rate)) if rate < 16_000));
        assert!(quality.poll(2_000).is_none());
    }

    #[test]
    fn set_confirmation_timeout_backs_off_then_resumes_auto_bitrate_recovery_and_downgrade() {
        let mut state = BitrateController::new(true, 16_000, 32_000, 60, false);
        assert_eq!(command(state.poll(0)), Some((READBACK, READBACK)));
        acknowledge(&mut state, READBACK, 16_000);
        assert!(state.telemetry().auto_active);

        // Trigger loss downgrade -> sends SET 12_000 at t=2_000.
        state.observe(1_000, loss_sample());
        state.observe(2_000, loss_sample());
        assert_eq!(command(state.poll(2_000)), Some((SET, 12_000)));

        // Simulate transient packet loss dropping the 0x55a1 ACK for 8s (t=10_000).
        assert!(state.poll(10_000).is_none());
        // During 2s exponential backoff [10_000, 12_000), controller pauses without permanent disable.
        assert!(!state.unavailable);
        state.observe(11_000, loss_sample());
        assert!(state.poll(11_000).is_none());

        // Once 2s backoff expires and loss persists, controller issues a fresh SET downgrade!
        state.observe(15_000, loss_sample());
        state.observe(16_000, loss_sample());
        assert_eq!(command(state.poll(16_000)), Some((SET, 12_000)));
        acknowledge(&mut state, SET, 12_000);
        assert!(state.telemetry().auto_active);
        assert_eq!(state.telemetry().confirmed_kbps, Some(12_000));

        // Network recovers cleanly -> auto-bitrate probes back upward above 12_000!
        let clean = BitrateSample {
            received_kbps: 11_000,
            received_fps: 60.0,
            rendered_fps: Some(60.0),
            network_loss_percent: Some(0.0),
            decode_ms: Some(1.5),
            render_ms: Some(1.0),
            rtt_ms: Some(18),
            ..BitrateSample::default()
        };
        let mut probed_up = None;
        for sec in 17..45 {
            state.observe(sec * 1_000, clean);
            if let Some((SET, rate)) = command(state.poll(sec * 1_000)) {
                probed_up = Some(rate);
                break;
            }
        }
        assert!(
            probed_up.is_some_and(|r| r > 12_000),
            "expected auto-bitrate to recover upward after transient SET timeout, got {probed_up:?}"
        );
    }
}
