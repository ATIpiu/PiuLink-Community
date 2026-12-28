//! Unified lock-free SPSC PCM playout ring buffer shared across Android, macOS, and Linux clients.
//!
//! Guarantees:
//! - Zero locks, zero heap allocations, and zero syscalls (`Instant::now()` / clocks) on the RT
//!   consumer thread (`pop_into` / `pop_into_f32`).
//! - Single-writer target cushion control: consumer only increments `underrun_seq`; producer
//!   consumes it, updates EWMA jitter / decay / `target_cushion_samples`.
//! - Safe crossfade trim ordering: old-head samples are blended into `out` strictly BEFORE
//!   publishing the advanced `head` index.
//! - Smooth proportional deadzone (±3 ms) + first-order exponential smoothing (`alpha = 0.06`)
//!   micro-resampler with continuous fractional phase `frac_q16`.
//! - Arbitrary sample-rate conversion (e.g., 44.1 kHz <-> 48 kHz <-> 96 kHz) via Q16 fixed-point
//!   stepping in the hot path.
//! - Drop-oldest overflow protection at hard capacity (frame-aligned, UB-free via `AtomicI16`).
//! - Residual `prev_frame` clearing on underrun re-prime and instant `clear()` / `reset_mute()`.

use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, AtomicI16, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::time::Instant;

/// Default ring capacity for mono/stereo/quad streams (power of 2; ~682 ms stereo @ 48 kHz).
pub const PLAYOUT_RING_CAP: usize = 65_536;
/// Expanded ring capacity for 5.1/7.1 surround streams (power of 2; ~341 ms 7.1 @ 48 kHz).
pub const PLAYOUT_RING_SURROUND_CAP: usize = 131_072;
/// Maximum supported interleaved channel count (up to 7.1 surround).
pub const MAX_CHANNELS: usize = 8;

const RESAMPLE_UNIT_Q16: u32 = 65_536;
const DEADZONE_MS: f64 = 3.0;
const DRIFT_KP_PER_MS: f64 = 0.00025; // ±32 ms outside deadzone -> ±0.8%
const MAX_REGULAR_DRIFT: f64 = 0.008; // ±0.8%
const URGENT_SLOW_DRIFT: f64 = -0.015; // -1.5% near underrun
const SMOOTH_ALPHA: f64 = 0.06; // first-order smoothing per callback
const DRIFT_SNAP_EPS: f64 = 1.0e-5;
const TRIM_EXTRA_MS: usize = 140;
const TRIM_XFADE_FRAMES: usize = 32;
const FADE_IN_FRAMES: usize = 16;
const FADE_OUT_FRAMES: usize = 16;
const HEADROOM_GUARD_SAMPLES: usize = 4_096;
const UNDERRUN_BOOST_STEP_MS: usize = 25;
const BOOST_DECAY_HOLD_MS: u64 = 25_000;
const BOOST_DECAY_INTERVAL_MS: u64 = 10_000;
const BOOST_DECAY_STEP_MS: usize = 5;

/// Tiered playout latency profile matched to output transport characteristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PlayoutProfile {
    /// Wired headphones, built-in speakers, or desktop output (~32 ms base, up to 160 ms adaptive).
    LowLatencyWired = 0,
    /// Bluetooth A2DP or wireless audio (~80 ms base, up to 220 ms adaptive).
    BluetoothOrWireless = 1,
}

impl PlayoutProfile {
    #[inline]
    fn from_u8(val: u8) -> Self {
        match val {
            1 => Self::BluetoothOrWireless,
            _ => Self::LowLatencyWired,
        }
    }

    #[inline]
    pub const fn base_ms(self) -> usize {
        match self {
            Self::LowLatencyWired => 32,
            Self::BluetoothOrWireless => 80,
        }
    }

    #[inline]
    pub const fn max_base_ms(self) -> usize {
        match self {
            Self::LowLatencyWired => 90,
            Self::BluetoothOrWireless => 140,
        }
    }

    #[inline]
    pub const fn max_jitter_margin_ms(self) -> usize {
        match self {
            Self::LowLatencyWired => 70,
            Self::BluetoothOrWireless => 90,
        }
    }

    #[inline]
    pub const fn max_underrun_boost_ms(self) -> usize {
        match self {
            Self::LowLatencyWired => 70,
            Self::BluetoothOrWireless => 90,
        }
    }

    #[inline]
    pub const fn max_target_ms(self) -> usize {
        match self {
            Self::LowLatencyWired => 160,
            Self::BluetoothOrWireless => 220,
        }
    }
}

/// Lock-free Single-Producer Single-Consumer (SPSC) PCM playout ring with adaptive jitter buffer,
/// smooth proportional micro-resampling, and arbitrary sample-rate conversion.
pub struct AudioPlayoutRing {
    buf: Box<[AtomicI16]>,
    mask: usize,
    cap: usize,
    hard_cap_samples: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
    primed: AtomicBool,
    needs_fade_in: AtomicBool,
    channels: usize,
    src_rate: AtomicU32,
    dst_rate: AtomicU32,
    profile: AtomicU8,
    base_prime_samples: AtomicUsize,
    target_cushion_samples: AtomicUsize,
    burst_samples: AtomicUsize,
    // Single-writer underrun signaling: consumer ONLY increments `underrun_seq`.
    underrun_seq: AtomicU64,
    // Producer-only adaptive jitter / boost tracking.
    last_seen_underrun_seq: AtomicU64,
    underrun_boost_ms: AtomicUsize,
    last_underrun_ms: AtomicU64,
    last_decay_ms: AtomicU64,
    last_push_us: AtomicU64,
    ewma_jitter_us: AtomicU64,
    started_at: Instant,
    // Generation bumped by `clear()` / `reset_mute()` so the consumer resets its private state
    // cleanly without any data race.
    clear_gen: AtomicU64,
    // Exclusive consumer-side lock guarding `consumer_state` so overlapping callbacks across
    // device switches/reconnects cannot cause data races even when `&AudioPlayoutRing` is `Sync`.
    consumer_active: AtomicBool,
    consumer_state: UnsafeCell<ConsumerState>,
}

struct ConsumerState {
    clear_gen: u64,
    frac_q16: u32,
    smoothed_drift: f64,
    prev_frame: [i16; MAX_CHANNELS],
}

impl Default for ConsumerState {
    fn default() -> Self {
        Self {
            clear_gen: 0,
            frac_q16: 0,
            smoothed_drift: 0.0,
            prev_frame: [0i16; MAX_CHANNELS],
        }
    }
}

struct ConsumerGuard<'a> {
    ring: &'a AudioPlayoutRing,
}

impl<'a> ConsumerGuard<'a> {
    fn try_acquire(ring: &'a AudioPlayoutRing) -> Option<Self> {
        ring.consumer_active
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Self { ring })
    }

    #[inline]
    fn state_mut(&mut self) -> &mut ConsumerState {
        // SAFETY: `consumer_active` was atomically transitioned from `false` to `true`,
        // granting exclusive access to `consumer_state` for the lifetime of this guard.
        unsafe { &mut *self.ring.consumer_state.get() }
    }
}

impl Drop for ConsumerGuard<'_> {
    fn drop(&mut self) {
        self.ring.consumer_active.store(false, Ordering::Release);
    }
}

unsafe impl Send for AudioPlayoutRing {}
unsafe impl Sync for AudioPlayoutRing {}

impl AudioPlayoutRing {
    /// Creates a new playout ring using `PlayoutProfile::LowLatencyWired`.
    pub fn new(src_rate: u32, dst_rate: u32, channels: usize) -> Self {
        Self::with_profile(src_rate, dst_rate, channels, PlayoutProfile::LowLatencyWired)
    }

    /// Creates a new playout ring configured for the specified `PlayoutProfile`.
    pub fn with_profile(
        src_rate: u32,
        dst_rate: u32,
        channels: usize,
        profile: PlayoutProfile,
    ) -> Self {
        let sr = src_rate.max(8_000);
        let dr = dst_rate.max(8_000);
        let ch = channels.clamp(1, MAX_CHANNELS);
        let cap = if ch > 4 {
            PLAYOUT_RING_SURROUND_CAP
        } else {
            PLAYOUT_RING_CAP
        };
        debug_assert!(cap.is_power_of_two());

        let mut vec = Vec::with_capacity(cap);
        for _ in 0..cap {
            vec.push(AtomicI16::new(0));
        }
        let align = |samples: usize| (samples / ch) * ch;
        let base = align(((sr as usize * profile.base_ms() / 1000) * ch).min(cap / 3));
        let burst = align((sr as usize * 20 / 1000) * ch);
        let hard_cap_samples = align(cap.saturating_sub(HEADROOM_GUARD_SAMPLES).max(ch * 4));

        Self {
            buf: vec.into_boxed_slice(),
            mask: cap - 1,
            cap,
            hard_cap_samples,
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            primed: AtomicBool::new(false),
            needs_fade_in: AtomicBool::new(true),
            channels: ch,
            src_rate: AtomicU32::new(sr),
            dst_rate: AtomicU32::new(dr),
            profile: AtomicU8::new(profile as u8),
            base_prime_samples: AtomicUsize::new(base),
            target_cushion_samples: AtomicUsize::new(base),
            burst_samples: AtomicUsize::new(burst),
            underrun_seq: AtomicU64::new(0),
            last_seen_underrun_seq: AtomicU64::new(0),
            underrun_boost_ms: AtomicUsize::new(0),
            last_underrun_ms: AtomicU64::new(0),
            last_decay_ms: AtomicU64::new(0),
            last_push_us: AtomicU64::new(0),
            ewma_jitter_us: AtomicU64::new(0),
            started_at: Instant::now(),
            clear_gen: AtomicU64::new(0),
            consumer_active: AtomicBool::new(false),
            consumer_state: UnsafeCell::new(ConsumerState::default()),
        }
    }

    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
    }

    #[inline]
    pub fn src_rate(&self) -> u32 {
        self.src_rate.load(Ordering::Acquire)
    }

    #[inline]
    pub fn dst_rate(&self) -> u32 {
        self.dst_rate.load(Ordering::Acquire)
    }

    #[inline]
    pub fn profile(&self) -> PlayoutProfile {
        PlayoutProfile::from_u8(self.profile.load(Ordering::Acquire))
    }

    /// Switches the target latency profile (e.g., when Bluetooth A2DP connects or disconnects).
    pub fn set_profile(&self, profile: PlayoutProfile) {
        self.profile.store(profile as u8, Ordering::Release);
        let base = self
            .ms_to_samples(profile.base_ms())
            .min((self.cap / 3 / self.channels) * self.channels);
        self.base_prime_samples.store(base, Ordering::Release);
        let cur_boost = self.underrun_boost_ms.load(Ordering::Relaxed);
        self.underrun_boost_ms
            .store(cur_boost.min(profile.max_underrun_boost_ms()), Ordering::Relaxed);
        self.recompute_target();
    }

    /// Updates the source and/or destination sample rates dynamically (e.g., device switch).
    pub fn set_sample_rates(&self, src_rate: u32, dst_rate: u32) {
        let sr = src_rate.max(8_000);
        let dr = dst_rate.max(8_000);
        self.src_rate.store(sr, Ordering::Release);
        self.dst_rate.store(dr, Ordering::Release);
        let profile = self.profile();
        let base = self
            .ms_to_samples(profile.base_ms())
            .min((self.cap / 3 / self.channels) * self.channels);
        self.base_prime_samples.store(base, Ordering::Release);
        self.recompute_target();
    }

    /// Raises the minimum base cushion to cover the hardware output burst plus safety margin.
    pub fn configure_for_burst(&self, burst_frames: usize) {
        if burst_frames == 0 {
            return;
        }
        let ch = self.channels;
        let profile = self.profile();
        let burst = burst_frames.saturating_mul(ch);
        self.burst_samples.store(burst, Ordering::Release);
        let extra = self.ms_to_samples(profile.base_ms().min(35));
        let max_base = self
            .ms_to_samples(profile.max_base_ms())
            .min((self.cap / 3 / ch) * ch);
        let base_target = burst.saturating_add(extra).min(max_base);
        let _ = self.base_prime_samples.fetch_max(base_target, Ordering::Release);
        self.recompute_target();
    }

    #[inline]
    pub fn available_samples(&self) -> usize {
        let head = self.head.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Acquire);
        tail.wrapping_sub(head)
    }

    #[inline]
    pub fn target_cushion_samples(&self) -> usize {
        self.target_cushion_samples.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_primed(&self) -> bool {
        self.primed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn underrun_count(&self) -> u64 {
        self.underrun_seq.load(Ordering::Acquire)
    }

    /// Monotonically advances `self.head` forward toward `target_head` when `target_head` is
    /// ahead of the current `head` within the ring capacity window, preventing concurrent
    /// `clear()`, consumer `pop_into()`, or producer overflow drops from ever rolling `head`
    /// backward.
    #[inline]
    fn advance_head_monotonic(&self, target_head: usize) {
        let cap = self.buf.len();
        loop {
            let cur = self.head.load(Ordering::Acquire);
            let delta = target_head.wrapping_sub(cur);
            if delta == 0 || delta > cap {
                break;
            }
            if self
                .head
                .compare_exchange_weak(cur, target_head, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        }
    }

    /// Instant mute flush: drops all buffered PCM and instructs the consumer to reset its
    /// resampler phase and `prev_frame` state on the next callback.
    pub fn clear(&self) {
        self.primed.store(false, Ordering::Release);
        self.needs_fade_in.store(true, Ordering::Release);
        self.clear_gen.fetch_add(1, Ordering::Release);
        let tail = self.tail.load(Ordering::Acquire);
        self.advance_head_monotonic(tail);
        self.last_push_us.store(0, Ordering::Relaxed);
    }

    /// Alias for [`clear`](Self::clear) for mute/unmute call sites.
    #[inline]
    pub fn reset_mute(&self) {
        self.clear();
    }

    #[inline]
    fn align_down(&self, samples: usize) -> usize {
        (samples / self.channels) * self.channels
    }

    #[inline]
    fn ms_to_samples(&self, ms: usize) -> usize {
        let sr = self.src_rate.load(Ordering::Relaxed) as usize;
        self.align_down((sr.saturating_mul(ms) / 1000).saturating_mul(self.channels))
    }

    #[inline]
    fn recompute_target(&self) {
        let profile = self.profile();
        let base = self.base_prime_samples.load(Ordering::Acquire);
        let jitter_ms = (self.ewma_jitter_us.load(Ordering::Relaxed) / 1000) as usize;
        let jitter_margin_ms = jitter_ms
            .saturating_mul(3)
            .min(profile.max_jitter_margin_ms());
        let boost_ms = self.underrun_boost_ms.load(Ordering::Relaxed);
        let extra = self.ms_to_samples(jitter_margin_ms.max(boost_ms));
        let max_target = self
            .ms_to_samples(profile.max_target_ms())
            .min(self.align_down(self.cap / 2));
        let target = base.saturating_add(extra).min(max_target);
        self.target_cushion_samples.store(target, Ordering::Release);
    }

    /// Producer-side helper: consumes any new underrun ticks signaled by the RT consumer and
    /// updates `underrun_boost_ms` and `target_cushion_samples`.
    #[inline]
    fn sync_underruns(&self, now_ms: u64) {
        let profile = self.profile();
        let seq = self.underrun_seq.load(Ordering::Acquire);
        let seen = self.last_seen_underrun_seq.load(Ordering::Relaxed);
        if seq > seen {
            let delta = (seq - seen).min(4) as usize;
            self.last_seen_underrun_seq.store(seq, Ordering::Relaxed);
            self.last_underrun_ms.store(now_ms, Ordering::Relaxed);
            let cur = self.underrun_boost_ms.load(Ordering::Relaxed);
            let next = cur
                .saturating_add(UNDERRUN_BOOST_STEP_MS.saturating_mul(delta))
                .min(profile.max_underrun_boost_ms());
            self.underrun_boost_ms.store(next, Ordering::Relaxed);
        } else {
            // Gently decay underrun boost after 25s of clean playback (5 ms every 10s).
            let boost = self.underrun_boost_ms.load(Ordering::Relaxed);
            if boost > 0 {
                let last_u = self.last_underrun_ms.load(Ordering::Relaxed);
                let last_d = self.last_decay_ms.load(Ordering::Relaxed);
                if now_ms.saturating_sub(last_u) >= BOOST_DECAY_HOLD_MS
                    && now_ms.saturating_sub(last_d) >= BOOST_DECAY_INTERVAL_MS
                {
                    self.last_decay_ms.store(now_ms, Ordering::Relaxed);
                    self.underrun_boost_ms
                        .store(boost.saturating_sub(BOOST_DECAY_STEP_MS), Ordering::Relaxed);
                }
            }
        }
        self.recompute_target();
    }

    /// Pushes interleaved PCM (`i16`) frames from the producer thread.
    ///
    /// On hard-cap overflow, drops the **oldest** frame-aligned samples instead of the newest
    /// incoming PCM so latency never grows unboundedly.
    pub fn push(&self, pcm: &[i16]) {
        let ch = self.channels;
        let to_write_total = self.align_down(pcm.len());
        if to_write_total == 0 {
            return;
        }

        let sr = self.src_rate.load(Ordering::Relaxed).max(8_000) as u64;
        let now_us = self.started_at.elapsed().as_micros() as u64;
        let prev_us = self.last_push_us.swap(now_us, Ordering::Relaxed);
        if prev_us > 0 && now_us > prev_us {
            let delta_us = now_us - prev_us;
            let expected_us = ((to_write_total / ch) as u64 * 1_000_000) / sr;
            // Ignore long idle gaps (> 500 ms) so silence pauses don't inflate jitter.
            if delta_us < 500_000 {
                let diff = delta_us.abs_diff(expected_us);
                let prev_j = self.ewma_jitter_us.load(Ordering::Relaxed);
                // RFC 3550 EWMA: J += (D - J) / 16
                let next_j = if diff >= prev_j {
                    prev_j + (diff - prev_j) / 16
                } else {
                    prev_j - (prev_j - diff) / 16
                };
                self.ewma_jitter_us.store(next_j, Ordering::Relaxed);
            }
        }

        self.sync_underruns(now_us / 1000);

        // If a single push exceeds hard_cap_samples, keep only its newest tail.
        let src_slice = if to_write_total > self.hard_cap_samples {
            &pcm[to_write_total - self.hard_cap_samples..to_write_total]
        } else {
            &pcm[..to_write_total]
        };

        let tail = self.tail.load(Ordering::Relaxed);
        let max_avail_before_write = self.hard_cap_samples.saturating_sub(src_slice.len());

        // Drop oldest frame-aligned samples if pushing `src_slice` would exceed `hard_cap_samples`.
        let mut head = self.head.load(Ordering::Acquire);
        loop {
            let avail = tail.wrapping_sub(head);
            if avail <= max_avail_before_write {
                break;
            }
            let drop_samples = self.align_down(avail - max_avail_before_write);
            if drop_samples == 0 {
                break;
            }
            let new_head = head.wrapping_add(drop_samples);
            match self.head.compare_exchange_weak(
                head,
                new_head,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => head = actual,
            }
        }

        let mut cur_tail = tail;
        for &sample in src_slice {
            self.buf[cur_tail & self.mask].store(sample, Ordering::Relaxed);
            cur_tail = cur_tail.wrapping_add(1);
        }
        self.tail.store(cur_tail, Ordering::Release);

        if !self.primed.load(Ordering::Relaxed) {
            let cur_head = self.head.load(Ordering::Acquire);
            let new_avail = cur_tail.wrapping_sub(cur_head);
            let threshold = self.target_cushion_samples.load(Ordering::Acquire);
            if new_avail >= threshold {
                self.needs_fade_in.store(true, Ordering::Relaxed);
                self.primed.store(true, Ordering::Release);
            }
        }
    }

    #[inline]
    fn reset_consumer_state(state: &mut ConsumerState) {
        state.frac_q16 = 0;
        state.smoothed_drift = 0.0;
        state.prev_frame = [0i16; MAX_CHANNELS];
    }

    #[inline]
    fn sync_consumer_clear(&self, state: &mut ConsumerState) {
        let gen = self.clear_gen.load(Ordering::Acquire);
        if gen != state.clear_gen {
            state.clear_gen = gen;
            Self::reset_consumer_state(state);
        }
    }

    /// Pulls resampled interleaved `i16` PCM into `out` from the real-time audio callback thread.
    ///
    /// Never locks, allocates, calls clocks, or writes `target_cushion_samples`.
    pub fn pop_into(&self, out: &mut [i16]) {
        let Some(mut consumer) = ConsumerGuard::try_acquire(self) else {
            // Overlapping consumer invocation during reconnect/device switch: emit silence
            // without blocking or racing on consumer resampling state.
            out.fill(0);
            return;
        };
        let state = consumer.state_mut();
        self.sync_consumer_clear(state);
        let ch = self.channels;
        let out_len = self.align_down(out.len());
        if out_len < out.len() {
            out[out_len..].fill(0);
        }
        let out = &mut out[..out_len];
        if out.is_empty() {
            return;
        }

        if !self.primed.load(Ordering::Acquire) {
            out.fill(0);
            return;
        }

        let mut head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        let avail = tail.wrapping_sub(head);
        let target = self.target_cushion_samples.load(Ordering::Acquire);
        let trim_trigger = target
            .saturating_add(self.ms_to_samples(TRIM_EXTRA_MS))
            .min(self.hard_cap_samples);

        // Extreme backlog trim: remember old head so we can crossfade BEFORE publishing `head`.
        let mut crossfade_old_head: Option<usize> = None;
        if avail > trim_trigger {
            let skip = self.align_down(avail.saturating_sub(target));
            if skip > 0 {
                crossfade_old_head = Some(head);
                head = head.wrapping_add(skip);
                state.frac_q16 = 0;
                state.smoothed_drift = 0.0;
            }
        }

        let remaining = tail.wrapping_sub(head);
        if remaining == 0 {
            out.fill(0);
            Self::reset_consumer_state(state);
            self.primed.store(false, Ordering::Release);
            self.underrun_seq.fetch_add(1, Ordering::Release);
            return;
        }

        let src_rate = self.src_rate.load(Ordering::Relaxed).max(8_000) as f64;
        let dst_rate = self.dst_rate.load(Ordering::Relaxed).max(8_000) as f64;
        let samples_per_ms = (src_rate * ch as f64) / 1000.0;
        let avail_ms = remaining as f64 / samples_per_ms;
        let target_ms = target as f64 / samples_per_ms;
        let crit_thresh = self
            .burst_samples
            .load(Ordering::Relaxed)
            .saturating_add(self.ms_to_samples(10));

        // Smooth proportional deadzone (±3 ms) with first-order exponential smoothing (alpha = 0.06).
        let target_drift = if crossfade_old_head.is_some() {
            0.0
        } else if remaining < crit_thresh {
            URGENT_SLOW_DRIFT
        } else {
            let err_ms = avail_ms - target_ms;
            if err_ms.abs() <= DEADZONE_MS {
                0.0
            } else {
                let effective = err_ms - err_ms.signum() * DEADZONE_MS;
                (effective * DRIFT_KP_PER_MS).clamp(-MAX_REGULAR_DRIFT, MAX_REGULAR_DRIFT)
            }
        };

        let smoothed = {
            state.smoothed_drift += SMOOTH_ALPHA * (target_drift - state.smoothed_drift);
            if target_drift == 0.0 && state.smoothed_drift.abs() < DRIFT_SNAP_EPS {
                state.smoothed_drift = 0.0;
            }
            state.smoothed_drift
        };

        let nominal_step = (src_rate / dst_rate) * (1.0 + smoothed);
        let step_q16 = (nominal_step * RESAMPLE_UNIT_Q16 as f64)
            .round()
            .clamp(1.0, (4 * RESAMPLE_UNIT_Q16) as f64) as u32;

        let out_frames = out.len() / ch;
        let cur_frac = state.frac_q16;
        let to_read: usize;

        if step_q16 == RESAMPLE_UNIT_Q16 && cur_frac == 0 {
            // Bit-exact 1:1 fast path.
            to_read = self.align_down(out.len().min(remaining));
            for slot in &mut out[..to_read] {
                *slot = self.buf[head & self.mask].load(Ordering::Relaxed);
                head = head.wrapping_add(1);
            }
            if to_read >= ch {
                for c in 0..ch {
                    state.prev_frame[c] = out[to_read - ch + c];
                }
            }
        } else {
            // Phase-continuous linear micro-resampler supporting arbitrary sample rates & up to 8ch.
            let mut frac = cur_frac;
            let prev = &mut state.prev_frame;
            let mut produced_frames = 0usize;
            for f in 0..out_frames {
                let rem_frames = tail.wrapping_sub(head) / ch;
                if rem_frames == 0 {
                    break;
                }
                let w1 = frac as i32;
                let w0 = (RESAMPLE_UNIT_Q16 - frac) as i32;
                for c in 0..ch {
                    let cur_s = self.buf[head.wrapping_add(c) & self.mask].load(Ordering::Relaxed) as i32;
                    let prev_s = prev[c] as i32;
                    out[f * ch + c] = ((prev_s * w0 + cur_s * w1) >> 16) as i16;
                }
                produced_frames = f + 1;
                let next_pos = frac.saturating_add(step_q16);
                let advance = (next_pos >> 16) as usize;
                frac = next_pos & 0xFFFF;
                for _ in 0..advance {
                    if tail.wrapping_sub(head) < ch {
                        break;
                    }
                    for c in 0..ch {
                        prev[c] = self.buf[head.wrapping_add(c) & self.mask].load(Ordering::Relaxed);
                    }
                    head = head.wrapping_add(ch);
                }
            }
            // Preserve fractional phase smoothly across callbacks (no hard reset to 0).
            state.frac_q16 = frac;
            to_read = produced_frames * ch;
        }

        // Crossfade old head samples into `out` strictly BEFORE publishing `self.head` (AND-3),
        // so the producer can never overwrite `crossfade_old_head` slots while we read them.
        if let Some(mut old_h) = crossfade_old_head {
            let xfade_frames = (to_read / ch).min(TRIM_XFADE_FRAMES);
            if xfade_frames > 0 {
                let denom = xfade_frames as i32;
                for f in 0..xfade_frames {
                    let new_w = (f + 1) as i32;
                    let old_w = (xfade_frames - 1 - f) as i32;
                    for c in 0..ch {
                        let idx = f * ch + c;
                        let old_s = self.buf[old_h & self.mask].load(Ordering::Relaxed) as i32;
                        old_h = old_h.wrapping_add(1);
                        let new_s = out[idx] as i32;
                        out[idx] = ((old_s * old_w + new_s * new_w) / denom) as i16;
                    }
                }
            }
        } else if self.needs_fade_in.swap(false, Ordering::Relaxed) {
            let ramp_frames = (to_read / ch).min(FADE_IN_FRAMES);
            if ramp_frames > 0 {
                let denom = ramp_frames as i32;
                for f in 0..ramp_frames {
                    let gain = (f + 1) as i32;
                    for c in 0..ch {
                        let idx = f * ch + c;
                        out[idx] = ((out[idx] as i32 * gain) / denom) as i16;
                    }
                }
            }
        }

        // Publish updated head monotonically strictly AFTER all ring reads (including crossfade_old_head),
        // so a concurrent clear() or producer overflow drop can never be rolled back.
        self.advance_head_monotonic(head);

        if to_read < out.len() {
            // Smooth per-channel fade-out on the silence tail to prevent click, clear `prev_frame`
            // residual samples (AND-11), and signal underrun via `underrun_seq` only (AND-4).
            let mut last_frame = [0i32; MAX_CHANNELS];
            if to_read >= ch {
                for c in 0..ch {
                    last_frame[c] = out[to_read - ch + c] as i32;
                }
            }
            let tail_slice = &mut out[to_read..];
            let tail_frames = tail_slice.len() / ch;
            let fade_frames = tail_frames.min(FADE_OUT_FRAMES);
            if fade_frames > 0 {
                let denom = fade_frames as i32;
                for f in 0..fade_frames {
                    let scale = (fade_frames - 1 - f) as i32;
                    for c in 0..ch {
                        tail_slice[f * ch + c] = ((last_frame[c] * scale) / denom) as i16;
                    }
                }
            }
            if fade_frames * ch < tail_slice.len() {
                tail_slice[fade_frames * ch..].fill(0);
            }
            Self::reset_consumer_state(state);
            self.primed.store(false, Ordering::Release);
            self.underrun_seq.fetch_add(1, Ordering::Release);
        }
    }

    /// Convenience pull converting `i16` samples to normalized `f32` (`[-1.0, 1.0]`) without
    /// heap allocations.
    pub fn pop_into_f32(&self, out: &mut [f32]) {
        const SCRATCH_CAP: usize = 1024;
        let ch = self.channels;
        let chunk_cap = (SCRATCH_CAP / ch) * ch;
        let mut scratch = [0i16; SCRATCH_CAP];
        let mut offset = 0usize;
        while offset < out.len() {
            let chunk = (out.len() - offset).min(chunk_cap);
            self.pop_into(&mut scratch[..chunk]);
            for (dst, &src) in out[offset..offset + chunk].iter_mut().zip(&scratch[..chunk]) {
                *dst = src as f32 / 32768.0;
            }
            offset += chunk;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_ramp(frames: usize, ch: usize, start: i16) -> Vec<i16> {
        let mut v = Vec::with_capacity(frames * ch);
        for f in 0..frames {
            let s = start.wrapping_add(f as i16);
            for _ in 0..ch {
                v.push(s);
            }
        }
        v
    }

    #[test]
    fn push_and_pop_bit_exact_when_1_to_1() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::LowLatencyWired);
        let frames = 1600; // ~33.3ms: inside 32ms ± 3ms deadzone -> exact 1:1 fast path
        let pcm = make_ramp(frames, 2, 1000);
        ring.push(&pcm);
        assert!(ring.is_primed());

        let mut out = vec![0i16; 256 * 2];
        ring.pop_into(&mut out);
        // After the 16-frame fade-in, output matches input bit-for-bit.
        assert_eq!(&out[16 * 2..], &pcm[16 * 2..256 * 2]);
    }

    #[test]
    fn overflow_drops_oldest_samples_not_newest() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 1, PlayoutProfile::LowLatencyWired);
        let chunk = 4_096usize;
        let cap = ring.hard_cap_samples;
        // Push more than hard_cap_samples with distinct values per chunk.
        let total_chunks = (cap / chunk) + 3;
        for c in 0..total_chunks {
            let val = (c + 1) as i16 * 100;
            ring.push(&vec![val; chunk]);
        }
        assert!(ring.available_samples() <= cap);
        // Consume everything via raw check on the newest retained data:
        let tail = ring.tail.load(Ordering::Acquire);
        let newest = ring.buf[tail.wrapping_sub(1) & ring.mask].load(Ordering::Acquire);
        assert_eq!(newest, (total_chunks as i16) * 100);
        let head = ring.head.load(Ordering::Acquire);
        let oldest = ring.buf[head & ring.mask].load(Ordering::Acquire);
        assert!(oldest > 100, "expected oldest chunks to be dropped, got {oldest}");
    }

    #[test]
    fn underrun_uses_single_writer_seq_and_clears_prev_frame() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::LowLatencyWired);
        let initial_target = ring.target_cushion_samples();
        // Prime with 1600 frames (~33.3ms).
        ring.push(&vec![12_000i16; 1600 * 2]);
        assert!(ring.is_primed());
        assert_eq!(ring.underrun_count(), 0);

        // Drain completely and trigger underrun.
        let mut out = vec![0i16; 2000 * 2];
        ring.pop_into(&mut out);
        assert!(!ring.is_primed());
        assert_eq!(ring.underrun_count(), 1);
        // Consumer MUST NOT have mutated target_cushion_samples directly (AND-4).
        assert_eq!(ring.target_cushion_samples(), initial_target);
        // Consumer MUST have cleared prev_frame residual samples (AND-11).
        let (prev, frac) = unsafe {
            let s = &*ring.consumer_state.get();
            (s.prev_frame, s.frac_q16)
        };
        assert_eq!(prev, [0i16; MAX_CHANNELS]);
        // Consumer MUST have reset fractional phase.
        assert_eq!(frac, 0);

        // Next producer push consumes underrun_seq and raises target cushion.
        ring.push(&vec![0i16; 240 * 2]);
        assert!(
            ring.target_cushion_samples() > initial_target,
            "producer should expand target after underrun"
        );
    }

    #[test]
    fn crossfade_trim_reads_old_head_before_publishing_head() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::LowLatencyWired);
        // Push 220ms (> 32ms target + 140ms trim trigger = 172ms).
        let total_frames = (48_000 * 220) / 1000;
        let mut pcm = Vec::with_capacity(total_frames * 2);
        for f in 0..total_frames {
            // Early frames = +10000, late frames = -10000.
            let val = if f < 2000 { 10_000i16 } else { -10_000i16 };
            pcm.push(val);
            pcm.push(val);
        }
        ring.push(&pcm);
        assert!(ring.is_primed());

        let mut out = vec![0i16; 64 * 2];
        ring.pop_into(&mut out);
        // First sample should be blended strongly toward old_head (+10000), not raw new_head (-10000).
        assert!(out[0] > 0, "expected crossfade from old head, got {}", out[0]);
        // By frame 31, blend should have transitioned to new_head (-10000).
        assert!(out[31 * 2] < -5_000, "expected crossfade end near new head, got {}", out[31 * 2]);
        // Head must now be trimmed close to target cushion.
        let avail_ms = (ring.available_samples() as f64) / (48.0 * 2.0);
        assert!(avail_ms < 45.0, "expected trimmed backlog near 32ms, got {avail_ms:.1}ms");
    }

    #[test]
    fn src_44100_to_48000_and_48000_to_44100_consume_proportional_frames() {
        // 48 kHz -> 44.1 kHz: outputting 441 frames consumes ~480 source frames.
        let down = AudioPlayoutRing::with_profile(48_000, 44_100, 2, PlayoutProfile::LowLatencyWired);
        down.push(&vec![5000i16; 2400 * 2]); // 50ms
        let before = down.available_samples() / 2;
        let mut out = vec![0i16; 441 * 2];
        down.pop_into(&mut out);
        let consumed = before - (down.available_samples() / 2);
        assert!(
            (470..=490).contains(&consumed),
            "48k->44.1k expected ~480 consumed frames, got {consumed}"
        );

        // 44.1 kHz -> 48 kHz: outputting 480 frames consumes ~441 source frames.
        let up = AudioPlayoutRing::with_profile(44_100, 48_000, 2, PlayoutProfile::LowLatencyWired);
        up.push(&vec![5000i16; 2205 * 2]); // 50ms
        let before = up.available_samples() / 2;
        let mut out = vec![0i16; 480 * 2];
        up.pop_into(&mut out);
        let consumed = before - (up.available_samples() / 2);
        assert!(
            (431..=451).contains(&consumed),
            "44.1k->48k expected ~441 consumed frames, got {consumed}"
        );
    }

    #[test]
    fn smooth_drift_clamps_and_ramps_gradually() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::LowLatencyWired);
        // Push 120ms (way above 32ms target + 3ms deadzone, below 172ms trim trigger).
        ring.push(&vec![1000i16; 5760 * 2]);
        let mut out = vec![0i16; 240 * 2];

        // First callback should move only 6% toward +0.8% (i.e. ~+0.048%).
        ring.pop_into(&mut out);
        let d1 = unsafe { (*ring.consumer_state.get()).smoothed_drift };
        assert!(d1 > 0.0 && d1 < 0.001, "first drift step should be smooth, got {d1}");

        // After many callbacks with large excess, smoothed drift approaches +0.008 clamp.
        for _ in 0..80 {
            ring.push(&vec![1000i16; 240 * 2]);
            ring.pop_into(&mut out);
        }
        let d_hi = unsafe { (*ring.consumer_state.get()).smoothed_drift };
        assert!(
            d_hi > 0.007 && d_hi <= MAX_REGULAR_DRIFT + 1e-9,
            "drift should converge and clamp at +0.8%, got {d_hi}"
        );
    }

    #[test]
    fn clear_flushes_and_resets_state() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::BluetoothOrWireless);
        ring.push(&vec![9000i16; 5000 * 2]);
        assert!(ring.is_primed());
        assert!(ring.available_samples() > 0);

        ring.clear();
        assert!(!ring.is_primed());
        assert_eq!(ring.available_samples(), 0);

        let mut out = vec![123i16; 128 * 2];
        ring.pop_into(&mut out);
        assert!(out.iter().all(|&s| s == 0));
        let (prev, frac) = unsafe {
            let s = &*ring.consumer_state.get();
            (s.prev_frame, s.frac_q16)
        };
        assert_eq!(prev, [0i16; MAX_CHANNELS]);
        assert_eq!(frac, 0);
    }

    #[test]
    fn pop_into_f32_normalizes_samples() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::LowLatencyWired);
        ring.push(&vec![16_384i16; 2000 * 2]);
        let mut out = vec![0.0f32; 64 * 2];
        ring.pop_into_f32(&mut out);
        // After 16-frame fade-in, 16384 / 32768 == 0.5.
        assert!((out[32 * 2] - 0.5).abs() < 1e-4, "got {}", out[32 * 2]);
    }

    #[test]
    fn overlapping_consumer_emits_silence_without_data_race() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::LowLatencyWired);
        ring.push(&vec![8_000i16; 2000 * 2]);
        let guard = ConsumerGuard::try_acquire(&ring).expect("first consumer should acquire");
        let mut out = vec![999i16; 64 * 2];
        ring.pop_into(&mut out);
        assert!(out.iter().all(|&s| s == 0));
        drop(guard);
        ring.pop_into(&mut out);
        assert!(out[32 * 2] > 0);
    }

    #[test]
    fn clear_advances_head_monotonically_and_never_regresses() {
        let ring = AudioPlayoutRing::with_profile(48_000, 48_000, 2, PlayoutProfile::LowLatencyWired);
        ring.push(&vec![4_000i16; 2000 * 2]);
        let observed_tail = ring.tail.load(Ordering::Acquire);

        // Simulate another thread advancing head past `observed_tail` (e.g., producer pushed more
        // and consumer/overflow moved head forward) before a stale clear tries to publish.
        ring.push(&vec![5_000i16; 1000 * 2]);
        let advanced_head = observed_tail.wrapping_add(500 * 2);
        ring.head.store(advanced_head, Ordering::Release);

        // Attempting to advance monotonically to the stale `observed_tail` must NOT roll head back.
        ring.advance_head_monotonic(observed_tail);
        assert_eq!(ring.head.load(Ordering::Acquire), advanced_head);

        // Also verify wraparound safety near usize::MAX.
        let near_max = usize::MAX - 32;
        ring.head.store(near_max.wrapping_add(64), Ordering::Release);
        ring.advance_head_monotonic(near_max);
        assert_eq!(ring.head.load(Ordering::Acquire), near_max.wrapping_add(64));

        // Normal clear() advances head monotonically to current tail without regressing.
        ring.head.store(0, Ordering::Release);
        ring.tail.store(0, Ordering::Release);
        ring.push(&vec![7_000i16; 2000 * 2]);
        let before = ring.head.load(Ordering::Acquire);
        ring.clear();
        let after = ring.head.load(Ordering::Acquire);
        assert!(after.wrapping_sub(before) <= ring.cap);
        assert_eq!(ring.available_samples(), 0);
    }
}
