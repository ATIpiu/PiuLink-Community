use piulink_wire::android_auto_bitrate::{
    pl_android_auto_bitrate_feedback_init, pl_android_auto_bitrate_feedback_set_local_lan,
    pl_android_auto_bitrate_feedback_step, pl_android_auto_bitrate_startup, FEEDBACK_STATE_BYTES,
    MIN_BITRATE_KBPS, ROUTE_LOCAL,
};

const SET: i32 = 1;
const READ: i32 = 2;
const MAX_BITRATE_KBPS: i32 = 500_000;
const ACK_TIMEOUT_MS: i64 = 8_000;
const MAX_CONSECUTIVE_FAILURES: u8 = 4;
const INITIAL_RETRY_BACKOFF_MS: i64 = 2_000;
const MAX_RETRY_BACKOFF_MS: i64 = 16_000;

#[derive(Clone, Copy)]
pub(crate) struct VideoRateSample {
    pub kbps: i32,
    pub lost: i32,
    pub frames: i32,
}

pub(crate) struct LiveBitrate {
    feedback: [u8; FEEDBACK_STATE_BYTES],
    cap: i32,
    initial: i32,
    applied: i32,
    pending: Option<(i32, i64)>,
    last_poll_ms: i64,
    consecutive_failures: u8,
    retry_after_ms: Option<i64>,
    unavailable: bool,
}

impl LiveBitrate {
    #[cfg(test)]
    pub fn new(width: i32, height: i32, fps: i32, cap: i32, tuning: i32) -> Option<Self> {
        Self::new_for_route(width, height, fps, cap, tuning, true)
    }

    pub fn new_for_route(
        width: i32,
        height: i32,
        fps: i32,
        cap: i32,
        tuning: i32,
        slash_initial: bool,
    ) -> Option<Self> {
        if cap < MIN_BITRATE_KBPS || !(0..=2).contains(&tuning) {
            return None;
        }
        let budgets = pl_android_auto_bitrate_startup(
            ROUTE_LOCAL,
            width,
            height,
            fps,
            0,
            false,
            tuning,
            false,
        );
        let effective_cap = if slash_initial {
            cap.min((budgets >> 32) as i32)
        } else {
            cap
        };
        let initial = if slash_initial {
            (budgets as u32 as i32).min(effective_cap)
        } else {
            effective_cap
        };
        let mut feedback = [0; FEEDBACK_STATE_BYTES];
        // The wire API initializes and updates the complete, owned buffer.
        unsafe {
            pl_android_auto_bitrate_feedback_init(
                feedback.as_mut_ptr(),
                feedback.len(),
                false,
                initial,
                effective_cap,
                tuning == 1,
            );
            if !slash_initial {
                pl_android_auto_bitrate_feedback_set_local_lan(
                    feedback.as_mut_ptr(),
                    feedback.len(),
                    true,
                );
            }
        }
        Some(Self {
            feedback,
            cap: effective_cap,
            initial,
            applied: 0,
            pending: None,
            last_poll_ms: 0,
            consecutive_failures: 0,
            retry_after_ms: None,
            unavailable: false,
        })
    }

    pub fn initial(&self) -> i32 {
        self.initial
    }

    fn record_failure(&mut self, now_ms: i64, reason: &str) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            self.unavailable = true;
            self.retry_after_ms = None;
            eprintln!(
                "PiuLink live bitrate control unavailable after {} consecutive failures: {reason}",
                self.consecutive_failures
            );
        } else {
            let shift = u32::from(self.consecutive_failures.saturating_sub(1)).min(4);
            let backoff_ms = (INITIAL_RETRY_BACKOFF_MS << shift).min(MAX_RETRY_BACKOFF_MS);
            self.retry_after_ms = Some(now_ms.saturating_add(backoff_ms));
            eprintln!(
                "PiuLink live bitrate control attempt {}/{} failed ({reason}); retrying in {} ms",
                self.consecutive_failures, MAX_CONSECUTIVE_FAILURES, backoff_ms
            );
        }
    }

    pub fn poll(
        &mut self,
        now_ms: i64,
        sample: Option<VideoRateSample>,
        rtt_ms: i32,
    ) -> Option<(i32, i32)> {
        self.last_poll_ms = now_ms;
        if let Some((_, sent)) = self.pending {
            if now_ms - sent >= ACK_TIMEOUT_MS {
                self.pending = None;
                self.record_failure(now_ms, "host did not acknowledge");
            }
            return None;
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
        let command = if self.applied == 0 {
            (READ, READ)
        } else {
            let sample = sample?;
            let target = unsafe {
                pl_android_auto_bitrate_feedback_step(
                    self.feedback.as_mut_ptr(),
                    self.feedback.len(),
                    self.applied,
                    sample.kbps,
                    sample.lost,
                    sample.frames,
                    rtt_ms,
                    now_ms,
                )
            };
            if target <= 0 {
                return None;
            }
            let target = target.min(self.cap).min(MAX_BITRATE_KBPS);
            if target == self.applied {
                return None;
            }
            (SET, target)
        };
        self.pending = Some((command.0, now_ms));
        Some(command)
    }

    pub fn is_pending(&self, op: i32) -> bool {
        self.pending.is_some_and(|(expected, _)| expected == op)
    }

    pub fn cancel_pending(&mut self) {
        self.pending = None;
    }

    pub fn note_manual_set(&mut self, kbps: i32) {
        if (500..=MAX_BITRATE_KBPS).contains(&kbps) {
            if kbps > self.cap {
                self.cap = kbps;
            }
            self.applied = kbps;
            self.pending = None;
            self.consecutive_failures = 0;
            self.retry_after_ms = None;
            self.unavailable = false;
        }
    }

    pub fn acknowledge(&mut self, op: i32, kbps: i32) {
        let Some((expected, sent)) = self.pending else {
            return;
        };
        if expected != op {
            return;
        }
        self.pending = None;
        if !(500..=MAX_BITRATE_KBPS).contains(&kbps) {
            let now_ms = self.last_poll_ms.max(sent);
            self.record_failure(now_ms, "host returned no encoder rate");
            return;
        }
        self.consecutive_failures = 0;
        self.retry_after_ms = None;
        self.applied = kbps.min(self.cap);
        eprintln!("PiuLink live bitrate host confirmed {kbps} kbps (operation {op})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_startup_and_waits_for_the_matching_host_reply() {
        let mut rate = LiveBitrate::new(1280, 720, 60, 10_000, 0).unwrap();
        assert_eq!(rate.initial(), 10_000);
        assert_eq!(rate.poll(0, None, 0), Some((READ, READ)));
        rate.acknowledge(SET, 9_000);
        assert_eq!(rate.applied, 0);
        assert_eq!(rate.poll(10, None, 0), None);
        rate.acknowledge(READ, 9_000);
        assert_eq!(rate.applied, 9_000);
        assert_eq!(rate.poll(11, None, 0), None);
    }

    #[test]
    fn transient_timeout_and_bad_readback_retry_with_backoff_before_disabling() {
        let mut rate = LiveBitrate::new(1920, 1080, 60, 45_000, 2).unwrap();
        assert_eq!(rate.initial(), 22_500);

        // First READ times out at ACK_TIMEOUT_MS -> enters 2s backoff, not unavailable.
        assert_eq!(rate.poll(0, None, 0), Some((READ, READ)));
        assert_eq!(rate.poll(ACK_TIMEOUT_MS, None, 0), None);
        assert!(!rate.unavailable);
        // Late ACK for timed-out attempt is ignored.
        rate.acknowledge(READ, 20_000);
        assert_eq!(rate.applied, 0);
        // Still inside 2s backoff window.
        assert_eq!(rate.poll(ACK_TIMEOUT_MS + 1_999, None, 0), None);
        // Retries once backoff elapses.
        let t1 = ACK_TIMEOUT_MS + INITIAL_RETRY_BACKOFF_MS;
        assert_eq!(rate.poll(t1, None, 0), Some((READ, READ)));

        // Bad initial readback (0 kbps) enters 4s backoff rather than disabling immediately.
        rate.acknowledge(READ, 0);
        assert!(!rate.unavailable);
        assert_eq!(rate.poll(t1 + 3_999, None, 0), None);
        let t2 = t1 + INITIAL_RETRY_BACKOFF_MS * 2;
        assert_eq!(rate.poll(t2, None, 0), Some((READ, READ)));

        // Valid ACK succeeds and resets consecutive failure counter.
        rate.acknowledge(READ, 20_000);
        assert_eq!(rate.applied, 20_000);
        assert_eq!(rate.consecutive_failures, 0);
    }

    #[test]
    fn repeated_missing_confirmations_disable_live_changes() {
        let mut rate = LiveBitrate::new(1920, 1080, 60, 45_000, 2).unwrap();
        let mut now = 0i64;
        for attempt in 0..MAX_CONSECUTIVE_FAILURES {
            assert_eq!(rate.poll(now, None, 0), Some((READ, READ)));
            now += ACK_TIMEOUT_MS;
            assert_eq!(rate.poll(now, None, 0), None);
            if attempt + 1 < MAX_CONSECUTIVE_FAILURES {
                assert!(!rate.unavailable);
                let backoff = (INITIAL_RETRY_BACKOFF_MS << u32::from(attempt)).min(MAX_RETRY_BACKOFF_MS);
                now += backoff;
            }
        }
        assert!(rate.unavailable);
        assert_eq!(rate.poll(now + 60_000, None, 0), None);
        assert_eq!(rate.applied, 0);
    }

    #[test]
    fn frame_loss_reduces_balanced_rate_after_confirmed_readback() {
        let mut rate = LiveBitrate::new(1280, 720, 60, 10_000, 0).unwrap();
        assert_eq!(rate.poll(0, None, 0), Some((READ, READ)));
        rate.acknowledge(READ, 10_000);
        let lossy = VideoRateSample {
            kbps: 7_500,
            lost: 8,
            frames: 60,
        };
        assert_eq!(rate.poll(1_000, Some(lossy), 15), Some((SET, 7_500)));
        assert_eq!(rate.applied, 10_000);
        assert_eq!(rate.poll(2_000, Some(lossy), 15), None);
        rate.acknowledge(SET, 7_500);
        assert_eq!(rate.applied, 7_500);
    }

    #[test]
    fn supports_high_bitrate_ceiling_up_to_500000_kbps() {
        let mut rate = LiveBitrate::new_for_route(3840, 2160, 120, 300_000, 0, false).unwrap();
        assert_eq!(rate.initial(), 300_000);
        rate.note_manual_set(250_000);
        assert_eq!(rate.applied, 250_000);
        rate.note_manual_set(500_000);
        assert_eq!(rate.applied, 500_000);
        assert_eq!(rate.cap, 500_000);
        // Above MAX_BITRATE_KBPS is rejected.
        rate.note_manual_set(500_001);
        assert_eq!(rate.applied, 500_000);
    }
}
