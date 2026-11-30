use std::collections::VecDeque;
use std::ffi::c_void;

const MIN_KBPS: u32 = 500;
const SAFE_FLOOR_KBPS: u32 = 8_000;
const MAX_KBPS: u32 = 150_000;
const PRESSURE_WINDOWS: usize = 3;
const DOWNGRADE_COOLDOWN_MS: u64 = 5_000;
const RECOVERY_WINDOWS: u32 = 15;

#[derive(Debug)]
pub struct AutoBitrate {
    initial: u32,
    ceiling: u32,
    fps: u32,
    target: u32,
    pending: Option<u32>,
    confirmed_startup: bool,
    pressure: VecDeque<bool>,
    healthy: u32,
    last_change_ms: Option<u64>,
}

impl AutoBitrate {
    fn new(initial: u32, ceiling: u32, fps: u32) -> Option<Self> {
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
            target: initial,
            pending: None,
            confirmed_startup: false,
            pressure: VecDeque::with_capacity(PRESSURE_WINDOWS),
            healthy: 0,
            last_change_ms: None,
        })
    }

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
        if acknowledged < MIN_KBPS
            || acknowledged > self.ceiling
            || received > MAX_KBPS.saturating_mul(4)
            || !finite_range(rendered_fps, 0.0, self.fps as f32 * 2.0)
            || !finite_range(network_loss, 0.0, 100.0)
            || !finite_range(jitter_loss, 0.0, 100.0)
            || !finite_range(decode_ms, 0.0, 10_000.0)
            || !finite_range(render_ms, 0.0, 10_000.0)
            || rtt_ms > 10_000
        {
            self.pressure.clear();
            self.healthy = 0;
            return 0;
        }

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

        if let Some(pending) = self.pending {
            if acknowledged == pending {
                self.target = pending;
                self.pending = None;
                self.last_change_ms = Some(now_ms);
                self.pressure.clear();
                self.healthy = 0;
            } else {
                // Do not stack commands while the Host is still applying one.
                return 0;
            }
        } else {
            self.target = acknowledged;
        }

        let frame_ms = 1000.0 / self.fps as f32;
        let severe =
            rendered_fps < self.fps as f32 * 0.35 || decode_ms + render_ms > frame_ms * 1.5;
        let pressure = severe
            || rendered_fps < self.fps as f32 * 0.88
            || network_loss >= 2.0
            || jitter_loss >= 2.0
            || decode_ms + render_ms > frame_ms * 0.85
            || rtt_ms >= 250;
        self.pressure.push_back(pressure);
        while self.pressure.len() > PRESSURE_WINDOWS {
            self.pressure.pop_front();
        }

        if self.pressure.iter().filter(|&&value| value).count() >= 2 {
            self.healthy = 0;
            if self
                .last_change_ms
                .is_some_and(|last| now_ms.saturating_sub(last) < DOWNGRADE_COOLDOWN_MS)
            {
                return 0;
            }
            let floor = (self.initial / 2).clamp(MIN_KBPS, SAFE_FLOOR_KBPS);
            let next = if severe {
                // A collapsed renderer such as 1.2/60 FPS needs a decisive cut.
                (acknowledged / 4)
                    .min(10_000)
                    .max(floor.min(acknowledged))
            } else {
                (acknowledged * 3 / 4).max(floor.min(acknowledged))
            };
            if next < acknowledged {
                self.pending = Some(next);
                self.pressure.clear();
                return next;
            }
        }

        if !pressure {
            self.healthy = self.healthy.saturating_add(1);
        } else {
            self.healthy = 0;
        }
        if self.target < self.ceiling
            && self.healthy >= RECOVERY_WINDOWS
            && self
                .last_change_ms
                .is_none_or(|last| now_ms.saturating_sub(last) >= DOWNGRADE_COOLDOWN_MS)
        {
            let next = (self.target + (self.target / 10).max(500)).min(self.ceiling);
            self.healthy = 0;
            self.pending = Some(next);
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
                15_000
            } else if pixels_per_second >= p1080 {
                10_000
            } else {
                8_000
            }
        }
        (1, 1) => 8_000,
        (1, 2) => {
            if pixels_per_second >= p4k {
                20_000
            } else if pixels_per_second >= p1440 {
                15_000
            } else {
                12_000
            }
        }
        (0 | 2, _) => 8_000,
        _ => 8_000,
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

#[no_mangle]
pub unsafe extern "C" fn pl_client_auto_bitrate_free(state: *mut c_void) {
    if !state.is_null() {
        drop(Box::from_raw(state.cast::<AutoBitrate>()));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_client_auto_bitrate_observe(
    state: *mut c_void,
    now_ms: u64,
    acknowledged_kbps: u32,
    received_kbps: u32,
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
    state.observe(
        now_ms,
        acknowledged_kbps,
        received_kbps,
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
        state.observe(t, ack, 0, fps, loss, jitter, decode, render, 20)
    }

    #[test]
    fn startup_caps_are_conservative_and_respect_manual_ceiling() {
        assert_eq!(
            pl_client_auto_bitrate_startup(2560, 1440, 60, 1, 0, 45000),
            10000
        );
        assert_eq!(
            pl_client_auto_bitrate_startup(1920, 1080, 60, 1, 0, 45000),
            10000
        );
        assert_eq!(
            pl_client_auto_bitrate_startup(3840, 2160, 60, 1, 0, 45000),
            15000
        );
        assert_eq!(
            pl_client_auto_bitrate_startup(2560, 1440, 60, 0, 2, 45000),
            8000
        );
        assert_eq!(
            pl_client_auto_bitrate_startup(2560, 1440, 60, 1, 2, 12000),
            12000
        );
        assert_eq!(pl_client_auto_bitrate_startup(2560, 1440, 60, 1, 0, 499), 0);
    }

    #[test]
    fn collapsed_45mbps_session_downgrades_after_two_of_three_windows() {
        let mut state = AutoBitrate::new(45000, 45000, 60).unwrap();
        assert_eq!(sample(&mut state, 0, 45000, 1.2, 0.0, 0.0, 40.0, 10.0), 0);
        let request = sample(&mut state, 1000, 45000, 1.2, 0.0, 0.0, 40.0, 10.0);
        assert_eq!(request, 10000);
        // Pending command is not stacked while waiting for the Host ACK.
        assert_eq!(
            sample(&mut state, 2000, 45000, 1.2, 0.0, 0.0, 40.0, 10.0),
            0
        );
        assert_eq!(sample(&mut state, 3000, 10000, 58.0, 0.0, 0.0, 5.0, 3.0), 0);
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
                sample(&mut fixed, 7000 + u64::from(i) * 1000, 7500, 60.0, 0.0, 0.0, 2.0, 2.0),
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
        assert_eq!(sample(&mut state, 1000, 7500, 60.0, 5.0, 0.0, 2.0, 2.0), 5625);
        assert_eq!(state.ceiling, 7500);
    }

    #[test]
    fn invalid_telemetry_is_ignored_and_received_rate_never_drives_policy() {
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
}
