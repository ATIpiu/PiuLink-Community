/// Consumer-owned timing state. The native audio callback is the only writer.
#[repr(C)]
#[derive(Default)]
pub struct Playout {
    previous_us: u64,
    expires_us: u64,
    burst_frames: u32,
}

pub const STORAGE_MS: u32 = 200;

#[no_mangle]
pub extern "C" fn pl_audio_storage_ms() -> u32 {
    STORAGE_MS
}

/// All counts are PCM frames per channel. Keep enough data for a burst of
/// callbacks, while retaining the original 40/20 ms policy on regular routes.
#[no_mangle]
pub extern "C" fn pl_audio_trim_frames(
    state: &mut Playout,
    now_us: u64,
    rate: u32,
    requested: u32,
    available: u32,
) -> u32 {
    if rate == 0 || requested == 0 {
        return 0;
    }
    let rate = u64::from(rate);
    let quantum = u64::from(requested);
    let storage_cap = rate * u64::from(STORAGE_MS) / 1000;
    let margin = rate / 50;
    let gap_us = now_us.saturating_sub(state.previous_us);
    if now_us < state.previous_us {
        state.burst_frames = 0;
        state.expires_us = 0;
    } else if now_us >= state.expires_us && state.burst_frames > 0 {
        let decay = (quantum / 4).max(1) as u32;
        state.burst_frames = state.burst_frames.saturating_sub(decay);
    }
    if state.previous_us != 0 && gap_us > 35_000 && gap_us > 2 * quantum * 1_000_000 / rate {
        let gap_frames = gap_us.min(160_000) * rate / 1_000_000;
        state.burst_frames = state.burst_frames.max(gap_frames as u32);
        state.expires_us = now_us.saturating_add(2_000_000);
    }
    let available = u64::from(available);
    let base_retained = if state.burst_frames > 0 {
        (u64::from(state.burst_frames) + quantum)
            .max(quantum.max(margin))
            .min(storage_cap)
    } else {
        quantum.max(margin)
    };
    // Track producer-side arrival bursts (e.g. 40-60ms virtual audio driver batches)
    // even when consumer callbacks fire regularly.
    let producer_burst_cap = (rate * 50 / 1000).min(storage_cap);
    if state.previous_us != 0 && now_us >= state.previous_us && available > base_retained + margin {
        let target = available.saturating_sub(margin).min(producer_burst_cap);
        if target > u64::from(state.burst_frames) {
            let step = (target - u64::from(state.burst_frames)).div_ceil(2);
            state.burst_frames =
                (u64::from(state.burst_frames) + step).min(producer_burst_cap) as u32;
            state.expires_us = now_us.saturating_add(2_000_000);
        }
    }
    state.previous_us = now_us;
    let retained = if state.burst_frames > 0 {
        (u64::from(state.burst_frames) + quantum)
            .max(quantum.max(margin))
            .min(storage_cap)
    } else {
        quantum.max(margin)
    };
    if available > retained + margin {
        let excess = available - retained;
        let overflow = available.saturating_sub(storage_cap);
        let max_step = quantum.min((rate / 100).max(1)).max(1);
        excess.min(overflow.saturating_add(max_step)) as u32
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regular_callbacks_keep_the_low_latency_cap() {
        let mut s = Playout::default();
        assert_eq!(pl_audio_trim_frames(&mut s, 1000, 48000, 240, 1920), 0);
        // Single-step trim is bounded to a small cut instead of dropping 25ms at once.
        assert_eq!(pl_audio_trim_frames(&mut s, 6000, 48000, 240, 2160), 240);
        assert_eq!(pl_audio_trim_frames(&mut s, 11000, 48000, 240, 240), 0);
    }

    #[test]
    fn split_callbacks_can_consume_the_whole_hundred_ms_batch() {
        let mut s = Playout::default();
        pl_audio_trim_frames(&mut s, 1, 48000, 960, 0);
        for burst in 1..=25 {
            let mut queued = 4800;
            for j in 0..5 {
                let now = 1 + burst * 100_000 + j * 100;
                assert_eq!(pl_audio_trim_frames(&mut s, now, 48000, 960, queued), 0);
                queued -= 960;
            }
        }
        for i in 1..=130 {
            pl_audio_trim_frames(&mut s, 2500401 + i * 20_000, 48000, 960, 960);
        }
        let trim = pl_audio_trim_frames(&mut s, 5120401, 48000, 960, 4800);
        assert!(trim > 0 && trim <= 480, "expected bounded trim, got {trim}");
    }

    #[test]
    fn prolonged_stalls_and_clock_discontinuities_are_bounded() {
        let mut s = Playout::default();
        pl_audio_trim_frames(&mut s, 1000, 48000, 960, 960);
        assert_eq!(
            pl_audio_trim_frames(&mut s, u64::MAX, 48000, 960, 20_000),
            10_880
        );
        assert_eq!(pl_audio_trim_frames(&mut s, 1, 48000, 960, 2400), 480);
    }

    #[test]
    fn producer_bursts_adapt_without_oscillation_or_underrun() {
        let mut s = Playout::default();
        let mut now_us = 1_000u64;
        let mut queued = 0u32;
        let mut late_trims = 0u32;
        let mut late_underruns = 0u32;
        // Virtual audio driver delivers 50ms (2400 frames) every 50ms; consumer pulls 5ms (240 frames).
        for burst in 0..20 {
            queued += 2400;
            for _ in 0..10 {
                let trim = pl_audio_trim_frames(&mut s, now_us, 48000, 240, queued);
                queued = queued.saturating_sub(trim);
                if burst >= 4 {
                    if trim > 0 {
                        late_trims += 1;
                    }
                    if queued < 240 {
                        late_underruns += 1;
                    }
                }
                queued = queued.saturating_sub(240);
                now_us += 5_000;
            }
        }
        assert_eq!(late_trims, 0);
        assert_eq!(late_underruns, 0);
    }
}
