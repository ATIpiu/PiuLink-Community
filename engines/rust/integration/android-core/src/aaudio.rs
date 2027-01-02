//! Dynamic-loaded Android NDK AAudio (`libaaudio.so`, API 26+) playback sink.
//!
//! Uses `dlopen`/`dlsym` so `libmoonlight-core.so` links cleanly even when `minSdk < 26`
//! (e.g. root flavor) and gracefully falls back if `libaaudio.so` is unavailable.

use piulink_client_engine::platform::AudioSink;
use serde::Serialize;

// Persistent across a device disconnect and AAudio stream recreation. The callback
// must keep consuming the ring while muted so unmute never replays old speech.
static MUTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_output_muted(muted: bool) {
    MUTED.store(muted, std::sync::atomic::Ordering::Release);
}

fn output_muted() -> bool {
    MUTED.load(std::sync::atomic::Ordering::Acquire)
}

fn silence_if_muted<T: Default + Copy>(output: &mut [T], muted: bool) {
    if muted {
        output.fill(T::default());
    }
}

#[cfg(test)]
#[test]
fn noisy_mute_clears_pending_float_and_i16_samples() {
    let mut floating = [0.25_f32, -0.12];
    let mut integer = [12_i16, -7];
    silence_if_muted(&mut integer, false);
    assert_eq!(integer, [12, -7]);
    silence_if_muted(&mut integer, true);
    silence_if_muted(&mut floating, true);
    assert_eq!(integer, [0, 0]);
    assert_eq!(floating, [0.0, 0.0]);
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AAudioCapabilities {
    pub available: bool,
    pub symbols_loaded: usize,
    pub symbols_total: usize,
    pub error: Option<String>,
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CStr};
    use std::ptr;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    const AAUDIO_OK: i32 = 0;
    const AAUDIO_ERROR_DISCONNECTED: i32 = -899;
    const AAUDIO_CALLBACK_RESULT_CONTINUE: i32 = 0;
    const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
    const AAUDIO_DIRECTION_INPUT: i32 = 1;
    const AAUDIO_INPUT_PRESET_GENERIC: i32 = 1;
    const AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION: i32 = 7;
    const AAUDIO_INPUT_PRESET_UNPROCESSED: i32 = 9;
    #[allow(dead_code)]
    const AAUDIO_SHARING_MODE_EXCLUSIVE: i32 = 0;
    const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
    const AAUDIO_PERFORMANCE_MODE_NONE: i32 = 10;
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    const AAUDIO_FORMAT_PCM_I16: i32 = 1;
    const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
    const AAUDIO_USAGE_GAME: i32 = 14;
    const AAUDIO_CONTENT_TYPE_MOVIE: i32 = 3;

    type AAudioStreamBuilder = c_void;
    type AAudioStream = c_void;

    type AAudioDataCallback = unsafe extern "C" fn(
        *mut AAudioStream,
        *mut c_void,
        *mut c_void,
        i32,
    ) -> i32;
    type AAudioErrorCallback = unsafe extern "C" fn(*mut AAudioStream, *mut c_void, i32);
    type FnSetDataCallback =
        unsafe extern "C" fn(*mut AAudioStreamBuilder, AAudioDataCallback, *mut c_void);
    type FnSetErrorCallback =
        unsafe extern "C" fn(*mut AAudioStreamBuilder, AAudioErrorCallback, *mut c_void);
    type FnCreateStreamBuilder = unsafe extern "C" fn(*mut *mut AAudioStreamBuilder) -> i32;
    type FnSetInt = unsafe extern "C" fn(*mut AAudioStreamBuilder, i32);
    type FnOpenStream =
        unsafe extern "C" fn(*mut AAudioStreamBuilder, *mut *mut AAudioStream) -> i32;
    type FnDeleteBuilder = unsafe extern "C" fn(*mut AAudioStreamBuilder) -> i32;
    type FnStreamControl = unsafe extern "C" fn(*mut AAudioStream) -> i32;
    type FnStreamWrite = unsafe extern "C" fn(*mut AAudioStream, *const c_void, i32, i64) -> i32;
    type FnStreamRead = unsafe extern "C" fn(*mut AAudioStream, *mut c_void, i32, i64) -> i32;
    type FnStreamGetInt = unsafe extern "C" fn(*mut AAudioStream) -> i32;
    type FnStreamSetInt = unsafe extern "C" fn(*mut AAudioStream, i32) -> i32;

    struct AAudioApi {
        create_stream_builder: FnCreateStreamBuilder,
        set_direction: FnSetInt,
        set_sharing_mode: FnSetInt,
        set_performance_mode: FnSetInt,
        set_format: FnSetInt,
        set_sample_rate: FnSetInt,
        set_channel_count: FnSetInt,
        set_device_id: Option<FnSetInt>,
        set_input_preset: Option<FnSetInt>,
        set_usage: Option<FnSetInt>,
        set_content_type: Option<FnSetInt>,
        set_buffer_capacity_in_frames: Option<FnSetInt>,
        set_data_callback: Option<FnSetDataCallback>,
        set_error_callback: Option<FnSetErrorCallback>,
        open_stream: FnOpenStream,
        delete_builder: FnDeleteBuilder,
        request_start: FnStreamControl,
        request_stop: FnStreamControl,
        write: FnStreamWrite,
        read: Option<FnStreamRead>,
        close: FnStreamControl,
        get_sample_rate: FnStreamGetInt,
        get_channel_count: FnStreamGetInt,
        get_format: Option<FnStreamGetInt>,
        get_frames_per_burst: FnStreamGetInt,
        get_xrun_count: Option<FnStreamGetInt>,
        get_buffer_capacity_in_frames: Option<FnStreamGetInt>,
        set_buffer_size_in_frames: FnStreamSetInt,
    }

    unsafe impl Send for AAudioApi {}
    unsafe impl Sync for AAudioApi {}

    const TOTAL_SYMBOLS: usize = 17;

    static AAUDIO_API: OnceLock<(Option<AAudioApi>, AAudioCapabilities)> = OnceLock::new();

    unsafe fn load_sym<T>(handle: *mut c_void, name: &[u8], loaded: &mut usize) -> Option<T> {
        let ptr = libc::dlsym(handle, name.as_ptr() as *const c_char);
        if ptr.is_null() {
            None
        } else {
            *loaded += 1;
            Some(std::mem::transmute_copy(&ptr))
        }
    }

    unsafe fn load_optional_sym<T>(handle: *mut c_void, name: &[u8]) -> Option<T> {
        let ptr = libc::dlsym(handle, name.as_ptr() as *const c_char);
        if ptr.is_null() {
            None
        } else {
            Some(std::mem::transmute_copy(&ptr))
        }
    }

    fn init_api() -> &'static (Option<AAudioApi>, AAudioCapabilities) {
        AAUDIO_API.get_or_init(|| unsafe {
            let lib_name = b"libaaudio.so\0";
            let handle = libc::dlopen(
                lib_name.as_ptr() as *const c_char,
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            if handle.is_null() {
                let err = libc::dlerror();
                let msg = if err.is_null() {
                    "dlopen(libaaudio.so) failed".to_string()
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                };
                return (
                    None,
                    AAudioCapabilities {
                        available: false,
                        symbols_loaded: 0,
                        symbols_total: TOTAL_SYMBOLS,
                        error: Some(msg),
                    },
                );
            }

            let mut loaded = 0usize;
            let api = (|| -> Option<AAudioApi> {
                Some(AAudioApi {
                    create_stream_builder: load_sym(handle, b"AAudio_createStreamBuilder\0", &mut loaded)?,
                    set_direction: load_sym(handle, b"AAudioStreamBuilder_setDirection\0", &mut loaded)?,
                    set_sharing_mode: load_sym(handle, b"AAudioStreamBuilder_setSharingMode\0", &mut loaded)?,
                    set_performance_mode: load_sym(handle, b"AAudioStreamBuilder_setPerformanceMode\0", &mut loaded)?,
                    set_format: load_sym(handle, b"AAudioStreamBuilder_setFormat\0", &mut loaded)?,
                    set_sample_rate: load_sym(handle, b"AAudioStreamBuilder_setSampleRate\0", &mut loaded)?,
                    set_channel_count: load_sym(handle, b"AAudioStreamBuilder_setChannelCount\0", &mut loaded)?,
                    set_device_id: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setDeviceId\0",
                    ),
                    set_input_preset: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setInputPreset\0",
                    ),
                    set_usage: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setUsage\0",
                    ),
                    set_content_type: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setContentType\0",
                    ),
                    set_buffer_capacity_in_frames: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setBufferCapacityInFrames\0",
                    ),
                    set_data_callback: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setDataCallback\0",
                    ),
                    set_error_callback: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setErrorCallback\0",
                    ),
                    open_stream: load_sym(handle, b"AAudioStreamBuilder_openStream\0", &mut loaded)?,
                    delete_builder: load_sym(handle, b"AAudioStreamBuilder_delete\0", &mut loaded)?,
                    request_start: load_sym(handle, b"AAudioStream_requestStart\0", &mut loaded)?,
                    request_stop: load_sym(handle, b"AAudioStream_requestStop\0", &mut loaded)?,
                    write: load_sym(handle, b"AAudioStream_write\0", &mut loaded)?,
                    read: load_optional_sym(handle, b"AAudioStream_read\0"),
                    close: load_sym(handle, b"AAudioStream_close\0", &mut loaded)?,
                    get_sample_rate: load_sym(handle, b"AAudioStream_getSampleRate\0", &mut loaded)?,
                    get_channel_count: load_sym(handle, b"AAudioStream_getChannelCount\0", &mut loaded)?,
                    get_format: load_optional_sym(handle, b"AAudioStream_getFormat\0"),
                    get_frames_per_burst: load_sym(handle, b"AAudioStream_getFramesPerBurst\0", &mut loaded)?,
                    get_xrun_count: load_optional_sym(handle, b"AAudioStream_getXRunCount\0"),
                    get_buffer_capacity_in_frames: load_optional_sym(
                        handle,
                        b"AAudioStream_getBufferCapacityInFrames\0",
                    ),
                    set_buffer_size_in_frames: load_sym(handle, b"AAudioStream_setBufferSizeInFrames\0", &mut loaded)?,
                })
            })();

            if api.is_none() {
                libc::dlclose(handle);
            }

            let available = api.is_some();
            let caps = AAudioCapabilities {
                available,
                symbols_loaded: loaded,
                symbols_total: TOTAL_SYMBOLS,
                error: if available {
                    None
                } else {
                    Some(format!("loaded {loaded}/{TOTAL_SYMBOLS} AAudio symbols"))
                },
            };
            (api, caps)
        })
    }

    pub fn probe_aaudio() -> AAudioCapabilities {
        init_api().1.clone()
    }

    /// True lock-free Single-Producer Single-Consumer (SPSC) PCM ring buffer with
    /// adaptive jitter buffer (AJB), arbitrary sample-rate conversion, and smooth
    /// first-order proportional micro-resampling.
    /// Zero Mutex, zero allocations, zero syscalls (`clock_gettime`) on Android's RT callback thread.
    const RING_CAP: usize = 65_536; // power-of-2: ~682 ms stereo @ 48 kHz
    const RING_MASK: usize = RING_CAP - 1;
    const RESAMPLE_UNIT_Q16: f64 = 65_536.0;
    const DRIFT_MAX_REGULAR: f64 = 0.008; // ±0.8% smooth proportional drift clamp
    const DRIFT_URGENT_SLOW: f64 = -0.015; // -1.5% stretch near underrun
    const DRIFT_SMOOTH_ALPHA: f64 = 0.06; // first-order smoothing per callback

    struct LockFreeAudioRing {
        buf: Box<[std::sync::atomic::AtomicI16; RING_CAP]>,
        head: std::sync::atomic::AtomicUsize, // consumer reads/writes; producer may CAS-advance on hard overflow
        tail: std::sync::atomic::AtomicUsize, // producer reads/writes
        primed: std::sync::atomic::AtomicBool,
        needs_fade_in: std::sync::atomic::AtomicBool,
        muted: std::sync::atomic::AtomicBool,
        clear_requested: std::sync::atomic::AtomicBool,
        // AND-4: Single-writer underrun signaling (RT callback only increments underrun_seq).
        underrun_seq: std::sync::atomic::AtomicU64,
        seen_underrun_seq: std::sync::atomic::AtomicU64,
        channels: usize,
        src_rate: usize,
        dst_rate: std::sync::atomic::AtomicUsize,
        base_prime_samples: std::sync::atomic::AtomicUsize,
        target_cushion_samples: std::sync::atomic::AtomicUsize,
        burst_samples: std::sync::atomic::AtomicUsize,
        underrun_boost_ms: std::sync::atomic::AtomicUsize,
        last_underrun_ms: std::sync::atomic::AtomicU64,
        last_decay_ms: std::sync::atomic::AtomicU64,
        last_push_us: std::sync::atomic::AtomicU64,
        ewma_jitter_us: std::sync::atomic::AtomicU64,
        hard_cap_samples: usize,
        started_at: Instant,
        // Consumer-only resampling state (accessed exclusively by AAudio callback thread).
        frac_q16: std::cell::UnsafeCell<u32>,
        smoothed_drift: std::cell::UnsafeCell<f64>,
        prev_frame: std::cell::UnsafeCell<[i16; 2]>,
    }

    unsafe impl Send for LockFreeAudioRing {}
    unsafe impl Sync for LockFreeAudioRing {}

    impl LockFreeAudioRing {
        fn new(src_rate: i32, dst_rate: i32, channels: usize, base_ms: usize) -> Self {
            let sr = src_rate.max(8000) as usize;
            let dr = dst_rate.max(8000) as usize;
            let ch = channels.max(1);
            let mut vec = Vec::with_capacity(RING_CAP);
            for _ in 0..RING_CAP {
                vec.push(std::sync::atomic::AtomicI16::new(0i16));
            }
            let boxed: Box<[std::sync::atomic::AtomicI16; RING_CAP]> = vec
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| unreachable!());
            let align = |samples: usize| (samples / ch) * ch;
            let base = align(((sr * base_ms / 1000) * ch).min(RING_CAP / 3));
            Self {
                buf: boxed,
                head: std::sync::atomic::AtomicUsize::new(0),
                tail: std::sync::atomic::AtomicUsize::new(0),
                primed: std::sync::atomic::AtomicBool::new(false),
                needs_fade_in: std::sync::atomic::AtomicBool::new(true),
                muted: std::sync::atomic::AtomicBool::new(false),
                clear_requested: std::sync::atomic::AtomicBool::new(false),
                underrun_seq: std::sync::atomic::AtomicU64::new(0),
                seen_underrun_seq: std::sync::atomic::AtomicU64::new(0),
                channels: ch,
                src_rate: sr,
                dst_rate: std::sync::atomic::AtomicUsize::new(dr),
                base_prime_samples: std::sync::atomic::AtomicUsize::new(base),
                target_cushion_samples: std::sync::atomic::AtomicUsize::new(base),
                burst_samples: std::sync::atomic::AtomicUsize::new(align((sr * 20 / 1000) * ch)),
                underrun_boost_ms: std::sync::atomic::AtomicUsize::new(0),
                last_underrun_ms: std::sync::atomic::AtomicU64::new(0),
                last_decay_ms: std::sync::atomic::AtomicU64::new(0),
                last_push_us: std::sync::atomic::AtomicU64::new(0),
                ewma_jitter_us: std::sync::atomic::AtomicU64::new(0),
                hard_cap_samples: align(RING_CAP.saturating_sub(4096)),
                started_at: Instant::now(),
                frac_q16: std::cell::UnsafeCell::new(0),
                smoothed_drift: std::cell::UnsafeCell::new(0.0),
                prev_frame: std::cell::UnsafeCell::new([0i16; 2]),
            }
        }

        #[inline]
        fn ms_to_samples(&self, ms: usize) -> usize {
            let ch = self.channels.max(1);
            (self.src_rate * ms / 1000) * ch
        }

        fn set_dst_rate(&self, dst_rate: i32) {
            if dst_rate >= 8000 {
                self.dst_rate
                    .store(dst_rate as usize, std::sync::atomic::Ordering::Release);
            }
        }

        fn request_clear(&self) {
            use std::sync::atomic::Ordering;
            self.clear_requested.store(true, Ordering::Release);
            self.primed.store(false, Ordering::Release);
            self.needs_fade_in.store(true, Ordering::Release);
        }

        fn set_muted(&self, muted: bool) {
            use std::sync::atomic::Ordering;
            self.muted.store(muted, Ordering::Release);
            if muted {
                self.request_clear();
            }
        }

        fn recompute_target(&self) {
            use std::sync::atomic::Ordering;
            let base = self.base_prime_samples.load(Ordering::Acquire);
            let jitter_ms = (self.ewma_jitter_us.load(Ordering::Relaxed) / 1000) as usize;
            // 3x EWMA inter-arrival jitter margin, capped at 90 ms.
            let jitter_margin_ms = (jitter_ms.saturating_mul(3)).min(90);
            let boost_ms = self.underrun_boost_ms.load(Ordering::Relaxed);
            let extra = self.ms_to_samples(jitter_margin_ms.max(boost_ms));
            let max_target = self.ms_to_samples(220).min(RING_CAP / 2);
            let target = base.saturating_add(extra).min(max_target);
            self.target_cushion_samples.store(target, Ordering::Release);
        }

        fn configure_for_burst(&self, burst_frames: i32) {
            if burst_frames <= 0 {
                return;
            }
            use std::sync::atomic::Ordering;
            let ch = self.channels.max(1);
            let burst = (burst_frames as usize).saturating_mul(ch);
            self.burst_samples.store(burst, Ordering::Release);
            let extra_20ms = self.ms_to_samples(20);
            let max_base = self.ms_to_samples(140).min(RING_CAP / 3);
            let base_target = burst.saturating_add(extra_20ms).min(max_base);
            let _ = self.base_prime_samples.fetch_max(base_target, Ordering::Release);
            self.recompute_target();
        }

        #[inline]
        fn push(&self, pcm: &[i16]) {
            use std::sync::atomic::Ordering;
            let now_us = self.started_at.elapsed().as_micros() as u64;
            let now_ms = now_us / 1000;

            // AND-4: Single-writer consumption of underrun_seq reported by RT callback.
            let u_seq = self.underrun_seq.load(Ordering::Acquire);
            let seen = self.seen_underrun_seq.load(Ordering::Relaxed);
            if u_seq != seen {
                self.seen_underrun_seq.store(u_seq, Ordering::Relaxed);
                self.last_underrun_ms.store(now_ms, Ordering::Relaxed);
                let delta = u_seq.saturating_sub(seen).min(3) as usize;
                let _ = self.underrun_boost_ms.fetch_update(
                    Ordering::AcqRel,
                    Ordering::Acquire,
                    |cur| Some(cur.saturating_add(25 * delta).min(90)),
                );
            }

            let prev_us = self.last_push_us.swap(now_us, Ordering::Relaxed);
            if prev_us > 0 && now_us > prev_us {
                let delta_us = now_us - prev_us;
                let expected_us =
                    ((pcm.len() / self.channels.max(1)) as u64 * 1_000_000) / self.src_rate as u64;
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

            // Gently decay underrun boost after 25s of clean playback (5 ms every 10s).
            let boost = self.underrun_boost_ms.load(Ordering::Relaxed);
            if boost > 0 {
                let last_u = self.last_underrun_ms.load(Ordering::Relaxed);
                let last_d = self.last_decay_ms.load(Ordering::Relaxed);
                if now_ms.saturating_sub(last_u) >= 25_000
                    && now_ms.saturating_sub(last_d) >= 10_000
                {
                    self.last_decay_ms.store(now_ms, Ordering::Relaxed);
                    let _ = self.underrun_boost_ms.fetch_update(
                        Ordering::AcqRel,
                        Ordering::Acquire,
                        |cur| Some(cur.saturating_sub(5)),
                    );
                }
            }
            self.recompute_target();

            let mut head = self.head.load(Ordering::Acquire);
            let mut tail = self.tail.load(Ordering::Relaxed);
            if self.clear_requested.load(Ordering::Acquire) {
                self.head.store(tail, Ordering::Release);
                head = tail;
                self.clear_requested.store(false, Ordering::Release);
            }
            if self.muted.load(Ordering::Acquire) {
                return;
            }

            let aligned_len = (pcm.len() / self.channels) * self.channels;
            if aligned_len == 0 {
                return;
            }
            let mut avail = tail.wrapping_sub(head);

            // AND-10: On hard-cap overflow, drop OLDEST samples (advance head via CAS)
            // instead of discarding the freshest incoming audio.
            if avail.saturating_add(aligned_len) > self.hard_cap_samples {
                let overflow = avail.saturating_add(aligned_len) - self.hard_cap_samples;
                let drop_count = ((overflow + self.channels - 1) / self.channels) * self.channels;
                loop {
                    let cur_head = self.head.load(Ordering::Acquire);
                    let cur_avail = tail.wrapping_sub(cur_head);
                    if cur_avail.saturating_add(aligned_len) <= self.hard_cap_samples {
                        head = cur_head;
                        break;
                    }
                    let advance = drop_count.min(cur_avail);
                    let new_head = cur_head.wrapping_add(advance);
                    match self.head.compare_exchange_weak(
                        cur_head,
                        new_head,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => {
                            head = new_head;
                            break;
                        }
                        Err(_) => continue,
                    }
                }
                avail = tail.wrapping_sub(head);
            }

            let free = RING_CAP.saturating_sub(avail).saturating_sub(self.channels);
            // Always write whole frames (multiple of channels) so L/R can never swap.
            let to_write = ((aligned_len.min(free)) / self.channels) * self.channels;
            for &sample in &pcm[..to_write] {
                self.buf[tail & RING_MASK].store(sample, Ordering::Relaxed);
                tail = tail.wrapping_add(1);
            }
            self.tail.store(tail, Ordering::Release);

            if !self.primed.load(Ordering::Relaxed) {
                head = self.head.load(Ordering::Acquire);
                let new_avail = tail.wrapping_sub(head);
                let threshold = self.target_cushion_samples.load(Ordering::Acquire);
                if new_avail >= threshold {
                    self.needs_fade_in.store(true, Ordering::Relaxed);
                    self.primed.store(true, Ordering::Release);
                }
            }
        }

        #[inline]
        fn pop_into(&self, out: &mut [i16]) {
            use std::sync::atomic::Ordering;
            let ch = self.channels.max(1);
            if self.muted.load(Ordering::Acquire) || !self.primed.load(Ordering::Acquire) {
                out.fill(0);
                return;
            }
            let mut head = self.head.load(Ordering::Relaxed);
            let tail = self.tail.load(Ordering::Acquire);
            let avail = tail.wrapping_sub(head);
            let target = self.target_cushion_samples.load(Ordering::Acquire);
            let trim_trigger = target
                .saturating_add(self.ms_to_samples(140))
                .min(RING_CAP - 4096);

            // Smooth crossfaded backlog trim only on extreme backlog (> target + 140 ms).
            let mut crossfade_old_head: Option<usize> = None;
            if avail > trim_trigger {
                let skip = ((avail - target) / ch) * ch;
                if skip > 0 {
                    crossfade_old_head = Some(head);
                    head = head.wrapping_add(skip);
                }
            }

            let remaining = tail.wrapping_sub(head);
            if remaining == 0 {
                out.fill(0);
                // AND-11: Clear prev_frame on underrun re-prime.
                unsafe {
                    *self.prev_frame.get() = [0i16; 2];
                    *self.frac_q16.get() = 0;
                    *self.smoothed_drift.get() = 0.0;
                }
                self.primed.store(false, Ordering::Release);
                // AND-4: RT callback ONLY increments underrun_seq (zero clock_gettime, zero target write).
                self.underrun_seq.fetch_add(1, Ordering::Release);
                return;
            }

            // AND-3: Snapshot crossfade_old_head samples BEFORE advancing self.head.
            let mut xfade_buf = [0i16; 32 * 8];
            let mut xfade_frames = 0usize;
            if let Some(mut old_h) = crossfade_old_head {
                let max_xfade = (out.len() / ch).min(32);
                if ch <= 8 && max_xfade > 0 {
                    for f in 0..max_xfade {
                        for c in 0..ch {
                            xfade_buf[f * ch + c] = self.buf[old_h & RING_MASK].load(Ordering::Relaxed);
                            old_h = old_h.wrapping_add(1);
                        }
                    }
                    xfade_frames = max_xfade;
                }
            }

            // AND-5: Smooth proportional deadzone (±3ms) + first-order exponential smoothing
            // (alpha = 0.06 per callback), regular drift clamp ±0.8%, urgent underrun -1.5%.
            let deadzone_samples = self.ms_to_samples(3) as f64;
            let crit_thresh = self
                .burst_samples
                .load(Ordering::Relaxed)
                .saturating_add(self.ms_to_samples(10));
            let err = remaining as f64 - target as f64;
            let desired_drift = if crossfade_old_head.is_some() || ch > 2 {
                0.0
            } else if remaining < crit_thresh {
                DRIFT_URGENT_SLOW
            } else if err.abs() <= deadzone_samples {
                0.0
            } else {
                let span = self.ms_to_samples(60).max(1) as f64;
                ((err - err.signum() * deadzone_samples) / span) * DRIFT_MAX_REGULAR
            }
            .clamp(DRIFT_URGENT_SLOW, DRIFT_MAX_REGULAR);

            let prev_drift = unsafe { *self.smoothed_drift.get() };
            let next_drift = prev_drift + DRIFT_SMOOTH_ALPHA * (desired_drift - prev_drift);
            unsafe {
                *self.smoothed_drift.get() = next_drift;
            }

            // AND-8: Arbitrary sample-rate ratio (src_rate / dst_rate) * (1.0 + drift).
            let dst_rate = self.dst_rate.load(Ordering::Relaxed).max(8000);
            let nominal_ratio = (self.src_rate as f64) / (dst_rate as f64);
            let step_q16 = ((nominal_ratio * (1.0 + next_drift) * RESAMPLE_UNIT_Q16)
                .round()
                .clamp(1.0, (4.0 * RESAMPLE_UNIT_Q16) - 1.0)) as u32;

            let out_frames = out.len() / ch;
            let to_read: usize;

            let frac_cur = unsafe { *self.frac_q16.get() };
            if step_q16 == 65_536 && frac_cur == 0 && src_dst_exact(self.src_rate, dst_rate) {
                // Fast bit-exact 1:1 path when rates match and phase is aligned.
                to_read = (out.len().min(remaining) / ch) * ch;
                for slot in &mut out[..to_read] {
                    *slot = self.buf[head & RING_MASK].load(Ordering::Relaxed);
                    head = head.wrapping_add(1);
                }
                if to_read >= ch && ch <= 2 {
                    let prev = unsafe { &mut *self.prev_frame.get() };
                    for c in 0..ch {
                        prev[c] = out[to_read - ch + c];
                    }
                }
            } else {
                // Phase-continuous linear micro-resampling (supports mono & stereo and arbitrary rates).
                // Preserves frac_q16 smoothly instead of hard-resetting to 0 when returning to 1:1.
                let mut frac = frac_cur;
                let prev = unsafe { &mut *self.prev_frame.get() };
                let mut produced_frames = 0usize;
                for f in 0..out_frames {
                    let rem_frames = tail.wrapping_sub(head) / ch;
                    if rem_frames == 0 {
                        break;
                    }
                    let w1 = frac as i32;
                    let w0 = 65_536 - w1;
                    for c in 0..ch.min(2) {
                        let cur_s = self.buf[(head + c) & RING_MASK].load(Ordering::Relaxed) as i32;
                        let prev_s = prev[c] as i32;
                        out[f * ch + c] = ((prev_s * w0 + cur_s * w1) >> 16) as i16;
                    }
                    for c in 2..ch {
                        out[f * ch + c] = self.buf[(head + c) & RING_MASK].load(Ordering::Relaxed);
                    }
                    produced_frames = f + 1;
                    let next_pos = frac + step_q16;
                    let advance = (next_pos >> 16) as usize;
                    frac = next_pos & 0xFFFF;
                    for _ in 0..advance {
                        if tail.wrapping_sub(head) < ch {
                            break;
                        }
                        for c in 0..ch.min(2) {
                            prev[c] = self.buf[(head + c) & RING_MASK].load(Ordering::Relaxed);
                        }
                        head = head.wrapping_add(ch);
                    }
                }
                unsafe {
                    *self.frac_q16.get() = frac;
                }
                to_read = produced_frames * ch;
            }
            // AND-3 + B419-01: Monotonically advance self.head strictly AFTER reading samples so
            // a concurrent clear() or producer overflow drop can never be rolled back.
            loop {
                let cur = self.head.load(Ordering::Acquire);
                let delta = head.wrapping_sub(cur);
                if delta == 0 || delta > RING_CAP {
                    break;
                }
                if self
                    .head
                    .compare_exchange_weak(cur, head, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    break;
                }
            }

            // Crossfade first 32 frames (~0.67 ms) when trimming extreme backlog to prevent click.
            if xfade_frames > 0 {
                let actual_xfade = (to_read / ch).min(xfade_frames);
                let denom = actual_xfade as i32;
                for f in 0..actual_xfade {
                    let new_w = (f + 1) as i32;
                    let old_w = (actual_xfade - 1 - f) as i32;
                    for c in 0..ch {
                        let idx = f * ch + c;
                        let old_s = xfade_buf[idx] as i32;
                        let new_s = out[idx] as i32;
                        out[idx] = ((old_s * old_w + new_s * new_w) / denom) as i16;
                    }
                }
            } else if self.needs_fade_in.swap(false, Ordering::Relaxed) {
                // Smooth 16-frame (~0.33 ms) fade-in after initial prime or re-prime.
                let ramp_frames = (to_read / ch).min(16);
                for f in 0..ramp_frames {
                    let gain = (f + 1) as i32;
                    let denom = ramp_frames as i32;
                    for c in 0..ch {
                        let idx = f * ch + c;
                        out[idx] = ((out[idx] as i32 * gain) / denom) as i16;
                    }
                }
            }

            if to_read < out.len() {
                // Per-channel smooth fade-out on the remaining silence tail to prevent click,
                // clear `primed` and `prev_frame` (AND-11), and signal underrun_seq (AND-4).
                let mut last_frame = [0i32; 8];
                if to_read >= ch {
                    for c in 0..ch.min(8) {
                        last_frame[c] = out[to_read - ch + c] as i32;
                    }
                }
                let tail_slice = &mut out[to_read..];
                let tail_frames = tail_slice.len() / ch;
                let fade_frames = tail_frames.min(16);
                for f in 0..fade_frames {
                    let scale = (fade_frames - 1 - f) as i32;
                    let denom = fade_frames as i32;
                    for c in 0..ch {
                        tail_slice[f * ch + c] =
                            ((last_frame[c.min(7)] * scale) / denom) as i16;
                    }
                }
                if fade_frames * ch < tail_slice.len() {
                    tail_slice[fade_frames * ch..].fill(0);
                }
                unsafe {
                    *self.prev_frame.get() = [0i16; 2];
                    *self.frac_q16.get() = 0;
                    *self.smoothed_drift.get() = 0.0;
                }
                self.primed.store(false, Ordering::Release);
                self.underrun_seq.fetch_add(1, Ordering::Release);
            }
        }
    }

    #[inline]
    fn src_dst_exact(src_rate: usize, dst_rate: usize) -> bool {
        src_rate == dst_rate
    }

    struct CallbackContext {
        ring: LockFreeAudioRing,
        channels: usize,
        format: std::sync::atomic::AtomicI32,
        // AND-1: Error callback ONLY sets this flag — never calls stop/close inside NDK callback.
        disconnected: std::sync::atomic::AtomicBool,
    }

    unsafe extern "C" fn aaudio_error_callback(
        _stream: *mut AAudioStream,
        user_data: *mut c_void,
        _error: i32,
    ) {
        if !user_data.is_null() {
            let ctx = &*(user_data as *const CallbackContext);
            ctx.disconnected
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    unsafe extern "C" fn aaudio_output_callback(
        _stream: *mut AAudioStream,
        user_data: *mut c_void,
        audio_data: *mut c_void,
        num_frames: i32,
    ) -> i32 {
        if user_data.is_null() || audio_data.is_null() || num_frames <= 0 {
            return AAUDIO_CALLBACK_RESULT_CONTINUE;
        }
        let ctx = &*(user_data as *const CallbackContext);
        let sample_count = (num_frames as usize) * ctx.channels;
        let fmt = ctx.format.load(std::sync::atomic::Ordering::Acquire);
        if fmt == AAUDIO_FORMAT_PCM_FLOAT {
            let out_f32 = std::slice::from_raw_parts_mut(audio_data as *mut f32, sample_count);
            let mut scratch = [0i16; 1024];
            let mut offset = 0usize;
            while offset < sample_count {
                let chunk = (sample_count - offset).min(scratch.len());
                let chunk = (chunk / ctx.channels.max(1)) * ctx.channels.max(1);
                if chunk == 0 {
                    break;
                }
                ctx.ring.pop_into(&mut scratch[..chunk]);
                for i in 0..chunk {
                    out_f32[offset + i] = f32::from(scratch[i]) * (1.0 / 32768.0);
                }
                offset += chunk;
            }
            super::silence_if_muted(out_f32, super::output_muted());
        } else {
            let out = std::slice::from_raw_parts_mut(audio_data as *mut i16, sample_count);
            ctx.ring.pop_into(out);
            super::silence_if_muted(out, super::output_muted());
        }
        AAUDIO_CALLBACK_RESULT_CONTINUE
    }

    pub struct AAudioSink {
        api: &'static AAudioApi,
        stream: *mut AAudioStream,
        channel_count: usize,
        src_sample_rate: i32,
        sample_rate: i32,
        frames_per_burst: i32,
        started: bool,
        muted: bool,
        is_bluetooth: bool,
        last_xrun_count: i32,
        xrun_check_counter: u32,
        next_reopen_at: Option<Instant>,
        reopen_backoff_ms: u64,
        callback_ctx: Option<Box<CallbackContext>>,
    }

    unsafe impl Send for AAudioSink {}

    impl AAudioSink {
        fn open_raw_stream(
            api: &'static AAudioApi,
            src_sample_rate: i32,
            channel_count: i32,
            is_bluetooth: bool,
        ) -> Result<(*mut AAudioStream, i32, usize, i32, Option<Box<CallbackContext>>), String> {
            if src_sample_rate <= 0 || channel_count <= 0 || channel_count > 2 {
                return Err(format!(
                    "AAudio unsupported format: rate={src_sample_rate}, channels={channel_count}"
                ));
            }
            unsafe {
                let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
                let rc = (api.create_stream_builder)(&mut builder);
                if rc != AAUDIO_OK || builder.is_null() {
                    return Err(format!("AAudio_createStreamBuilder failed: {rc}"));
                }

                (api.set_direction)(builder, AAUDIO_DIRECTION_OUTPUT);
                (api.set_sharing_mode)(builder, AAUDIO_SHARING_MODE_SHARED);
                (api.set_format)(builder, AAUDIO_FORMAT_PCM_I16);
                (api.set_sample_rate)(builder, src_sample_rate);
                (api.set_channel_count)(builder, channel_count);
                if let Some(set_usage) = api.set_usage {
                    set_usage(builder, AAUDIO_USAGE_GAME);
                }
                if let Some(set_ct) = api.set_content_type {
                    set_ct(builder, AAUDIO_CONTENT_TYPE_MOVIE);
                }

                // Default to NONE (shared mixer) on all output routes to avoid crackling/popping
                // caused by tiny MMAP/FastMixer bursts on Android phones and tablets.
                // (Restores the fix from bafd3a05 / e841987f that ce5842ed regressed.)
                let perf_mode = AAUDIO_PERFORMANCE_MODE_NONE;
                let base_cushion_ms = if is_bluetooth { 85 } else { 60 };
                (api.set_performance_mode)(builder, perf_mode);

                let mut callback_ctx: Option<Box<CallbackContext>> = None;
                if let Some(set_cb) = api.set_data_callback {
                    let mut boxed = Box::new(CallbackContext {
                        ring: LockFreeAudioRing::new(
                            src_sample_rate,
                            src_sample_rate,
                            channel_count as usize,
                            base_cushion_ms,
                        ),
                        channels: channel_count as usize,
                        format: std::sync::atomic::AtomicI32::new(AAUDIO_FORMAT_PCM_I16),
                        disconnected: std::sync::atomic::AtomicBool::new(false),
                    });
                    let ptr = &mut *boxed as *mut CallbackContext as *mut c_void;
                    set_cb(builder, aaudio_output_callback, ptr);
                    // AND-1: Register error callback pointing at CallbackContext.
                    if let Some(set_err_cb) = api.set_error_callback {
                        set_err_cb(builder, aaudio_error_callback, ptr);
                    }
                    callback_ctx = Some(boxed);
                } else if let Some(set_capacity) = api.set_buffer_capacity_in_frames {
                    let requested_capacity = (src_sample_rate / 5).max(9600);
                    (set_capacity)(builder, requested_capacity);
                }

                let mut stream: *mut AAudioStream = ptr::null_mut();
                let open_rc = (api.open_stream)(builder, &mut stream);
                let _ = (api.delete_builder)(builder);
                if open_rc != AAUDIO_OK || stream.is_null() {
                    return Err(format!("AAudioStreamBuilder_openStream failed: {open_rc}"));
                }

                let actual_rate = (api.get_sample_rate)(stream);
                let actual_channels_raw = (api.get_channel_count)(stream);
                let actual_format = api
                    .get_format
                    .map(|f| f(stream))
                    .unwrap_or(AAUDIO_FORMAT_PCM_I16);
                let actual_channels = if actual_channels_raw > 0 {
                    actual_channels_raw as usize
                } else {
                    0
                };
                // AND-8: Do NOT reject non-48kHz output streams (e.g., 44100 Hz on some ROMs/BT HALs).
                // Pass actual_rate into the ring resampler ratio (src_rate / actual_rate).
                if actual_rate <= 0 || actual_channels != channel_count as usize {
                    let _ = (api.close)(stream);
                    return Err(format!(
                        "AAudio format mismatch: requested {}Hz/{}ch, got {}Hz/{}ch",
                        src_sample_rate, channel_count, actual_rate, actual_channels_raw
                    ));
                }
                let format_ok = if callback_ctx.is_some() {
                    actual_format == AAUDIO_FORMAT_PCM_I16 || actual_format == AAUDIO_FORMAT_PCM_FLOAT
                } else {
                    actual_format == AAUDIO_FORMAT_PCM_I16
                };
                if !format_ok {
                    let _ = (api.close)(stream);
                    return Err(format!(
                        "AAudio unsupported actual format: {actual_format}"
                    ));
                }
                let burst = (api.get_frames_per_burst)(stream);
                if let Some(ref ctx) = callback_ctx {
                    ctx.format
                        .store(actual_format, std::sync::atomic::Ordering::Release);
                    ctx.ring.set_dst_rate(actual_rate);
                    ctx.ring.configure_for_burst(burst);
                }
                if callback_ctx.is_none() {
                    let target_buffer_frames = if burst > 0 {
                        burst.saturating_mul(8).max(actual_rate / 20)
                    } else {
                        (actual_rate / 20).max(2400)
                    };
                    let _ = (api.set_buffer_size_in_frames)(stream, target_buffer_frames);
                } else if burst > 0 {
                    let mult = if perf_mode == AAUDIO_PERFORMANCE_MODE_LOW_LATENCY { 2 } else { 4 };
                    let _ = (api.set_buffer_size_in_frames)(stream, burst.saturating_mul(mult));
                }

                Ok((stream, actual_rate, actual_channels, burst, callback_ctx))
            }
        }

        pub fn open(sample_rate: i32, channel_count: i32) -> Result<Self, String> {
            Self::open_with_profile(sample_rate, channel_count, false)
        }

        pub fn open_with_profile(
            sample_rate: i32,
            channel_count: i32,
            is_bluetooth: bool,
        ) -> Result<Self, String> {
            let Some(api) = init_api().0.as_ref() else {
                return Err(init_api()
                    .1
                    .error
                    .clone()
                    .unwrap_or_else(|| "AAudio unavailable".into()));
            };
            let (stream, actual_rate, actual_channels, burst, callback_ctx) =
                Self::open_raw_stream(api, sample_rate, channel_count, is_bluetooth)?;
            let last_xrun_count = api
                .get_xrun_count
                .map(|f| unsafe { f(stream) }.max(0))
                .unwrap_or(0);
            Ok(Self {
                api,
                stream,
                channel_count: actual_channels,
                src_sample_rate: sample_rate,
                sample_rate: actual_rate,
                frames_per_burst: burst,
                started: false,
                muted: false,
                is_bluetooth,
                last_xrun_count,
                xrun_check_counter: 0,
                next_reopen_at: None,
                reopen_backoff_ms: 200,
                callback_ctx,
            })
        }

        /// AND-12: Instant mute/clear flush without closing the AAudio stream.
        pub fn clear(&self) {
            if let Some(ref ctx) = self.callback_ctx {
                ctx.ring.request_clear();
            }
        }

        pub fn set_muted(&mut self, muted: bool) {
            self.muted = muted;
            if let Some(ref ctx) = self.callback_ctx {
                ctx.ring.set_muted(muted);
            }
        }

        pub fn start(&mut self) -> Result<(), String> {
            if self.stream.is_null() {
                return Err("AAudio stream is closed".into());
            }
            if self.started {
                return Ok(());
            }
            let start_rc = unsafe { (self.api.request_start)(self.stream) };
            if start_rc != AAUDIO_OK {
                return Err(format!("AAudioStream_requestStart failed: {start_rc}"));
            }
            self.started = true;
            Ok(())
        }

        pub fn stop(&mut self) {
            if !self.stream.is_null() && self.started {
                unsafe {
                    let _ = (self.api.request_stop)(self.stream);
                }
                self.started = false;
            }
        }

        fn close_stream(&mut self) {
            if !self.stream.is_null() {
                unsafe {
                    if self.started {
                        let _ = (self.api.request_stop)(self.stream);
                    }
                    let _ = (self.api.close)(self.stream);
                }
                self.stream = ptr::null_mut();
                self.started = false;
            }
            // Drop callback_ctx ONLY AFTER AAudioStream_close() guarantees no callback is running.
            self.callback_ctx = None;
        }

        fn try_reopen_if_due(&mut self) -> bool {
            let now = Instant::now();
            if let Some(due) = self.next_reopen_at {
                if now < due {
                    return false;
                }
            }
            match Self::open_raw_stream(
                self.api,
                self.src_sample_rate,
                self.channel_count as i32,
                self.is_bluetooth,
            ) {
                Ok((stream, actual_rate, actual_channels, burst, callback_ctx)) => {
                    self.stream = stream;
                    self.sample_rate = actual_rate;
                    self.channel_count = actual_channels;
                    self.frames_per_burst = burst;
                    if let Some(ref ctx) = callback_ctx {
                        ctx.ring.set_muted(self.muted);
                    }
                    self.callback_ctx = callback_ctx;
                    self.last_xrun_count = self
                        .api
                        .get_xrun_count
                        .map(|f| unsafe { f(stream) }.max(0))
                        .unwrap_or(0);
                    self.xrun_check_counter = 0;
                    self.started = false;
                    if self.start().is_ok() {
                        self.next_reopen_at = None;
                        self.reopen_backoff_ms = 200;
                        return true;
                    }
                    self.close_stream();
                }
                Err(_) => {}
            }
            self.next_reopen_at = Some(now + Duration::from_millis(self.reopen_backoff_ms));
            self.reopen_backoff_ms = (self.reopen_backoff_ms * 2).min(2_000);
            false
        }

        pub fn sample_rate(&self) -> i32 {
            self.sample_rate
        }

        pub fn channel_count(&self) -> usize {
            self.channel_count
        }

        pub fn frames_per_burst(&self) -> i32 {
            self.frames_per_burst
        }

        pub fn write_pcm_i16(&mut self, pcm: &[i16], timeout_ns: i64) -> Result<i32, i32> {
            if self.stream.is_null() {
                return Err(AAUDIO_ERROR_DISCONNECTED);
            }
            let frames = (pcm.len() / self.channel_count.max(1)) as c_int;
            if frames <= 0 {
                return Ok(0);
            }
            if super::output_muted() {
                return Ok(frames);
            }
            let rc = unsafe {
                (self.api.write)(
                    self.stream,
                    pcm.as_ptr() as *const c_void,
                    frames,
                    timeout_ns,
                )
            };
            if rc < 0 {
                Err(rc)
            } else {
                Ok(rc)
            }
        }
    }

    impl AudioSink for AAudioSink {
        fn play_sample(&mut self, pcm: &[i16]) {
            // AND-1: Check disconnected flag set by AAudio error callback; close stream
            // (flushing old CallbackContext) and schedule/run exponential-backoff reopen.
            if self
                .callback_ctx
                .as_ref()
                .is_some_and(|c| c.disconnected.load(std::sync::atomic::Ordering::Acquire))
            {
                self.close_stream();
                self.next_reopen_at = Some(Instant::now());
            }
            if self.stream.is_null() && !self.try_reopen_if_due() {
                return;
            }
            // AND-6: Periodically monitor XRuns and expand buffer up to capacity.
            // Performance mode is already unified on PERFORMANCE_MODE_NONE, so do not
            // tear down and reopen the stream on underruns (avoids pops/silence).
            if !self.stream.is_null() && self.callback_ctx.is_some() {
                self.xrun_check_counter = self.xrun_check_counter.wrapping_add(1);
                if self.xrun_check_counter % 64 == 0 {
                    if let Some(get_xruns) = self.api.get_xrun_count {
                        let xruns = unsafe { get_xruns(self.stream) };
                        if xruns > self.last_xrun_count {
                            self.last_xrun_count = xruns;
                            if self.frames_per_burst > 0 {
                                let cap = self
                                    .api
                                    .get_buffer_capacity_in_frames
                                    .map(|f| unsafe { f(self.stream) })
                                    .unwrap_or(self.frames_per_burst.saturating_mul(8));
                                let expanded = self.frames_per_burst.saturating_mul(6).min(cap);
                                if expanded > 0 {
                                    unsafe {
                                        let _ = (self.api.set_buffer_size_in_frames)(
                                            self.stream,
                                            expanded,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // Lock-free SPSC jitter ring push when AAudio callback mode is active.
            if let Some(ref ctx) = self.callback_ctx {
                ctx.ring.push(pcm);
                return;
            }
            let channels = self.channel_count.max(1);
            let total_frames = pcm.len() / channels;
            if total_frames == 0 {
                return;
            }
            const RETRY_TIMEOUT_NS: i64 = 10_000_000; // 10 ms per write on dedicated pl-audio thread
            const MAX_RETRIES: usize = 8;

            let mut total_written = 0usize;
            let mut retries = 0usize;
            loop {
                let slice = &pcm[total_written * channels..total_frames * channels];
                match self.write_pcm_i16(slice, RETRY_TIMEOUT_NS) {
                    Ok(written) => {
                        let w = written.max(0) as usize;
                        total_written = (total_written + w).min(total_frames);
                        if total_written >= total_frames {
                            break;
                        }
                        if retries < MAX_RETRIES {
                            retries += 1;
                            continue;
                        }
                        break;
                    }
                    Err(AAUDIO_ERROR_DISCONNECTED) => {
                        self.close_stream();
                        self.next_reopen_at =
                            Some(Instant::now() + Duration::from_millis(self.reopen_backoff_ms));
                        self.reopen_backoff_ms = (self.reopen_backoff_ms * 2).min(2_000);
                        break;
                    }
                    Err(_) => break,
                }
            }
        }
    }

    impl Drop for AAudioSink {
        fn drop(&mut self) {
            self.close_stream();
        }
    }

    pub struct AAudioInput {
        api: &'static AAudioApi,
        stream: *mut AAudioStream,
        actual_sample_rate: i32,
        actual_channels: usize,
        actual_format: i32,
        raw_buf: Vec<u8>,
        started: bool,
    }

    unsafe impl Send for AAudioInput {}

    impl AAudioInput {
        pub fn open(sample_rate: i32, channel_count: i32) -> Result<Self, String> {
            Self::open_with_options(sample_rate, channel_count, None, false)
        }

        /// AND-2: Prefer GENERIC (or UNPROCESSED) over VOICE_COMMUNICATION so Bluetooth
        /// headphones remain in A2DP stereo instead of collapsing to HFP/SCO mono.
        /// Only use VOICE_COMMUNICATION when speakerphone AEC is explicitly requested.
        pub fn open_with_options(
            sample_rate: i32,
            channel_count: i32,
            device_id: Option<i32>,
            use_voice_comm: bool,
        ) -> Result<Self, String> {
            Self::open_internal(sample_rate, channel_count, device_id, use_voice_comm, false)
        }

        pub fn open_and_start_with_options(
            sample_rate: i32,
            channel_count: i32,
            device_id: Option<i32>,
            use_voice_comm: bool,
        ) -> Result<Self, String> {
            Self::open_internal(sample_rate, channel_count, device_id, use_voice_comm, true)
        }

        fn open_internal(
            sample_rate: i32,
            channel_count: i32,
            device_id: Option<i32>,
            use_voice_comm: bool,
            start_immediately: bool,
        ) -> Result<Self, String> {
            let (api_opt, caps) = init_api();
            let api = api_opt.as_ref().ok_or_else(|| {
                caps.error
                    .clone()
                    .unwrap_or_else(|| "AAudio unavailable".to_string())
            })?;
            if api.read.is_none() {
                return Err("AAudioStream_read symbol unavailable".into());
            }
            let presets: &[i32] = if use_voice_comm {
                &[
                    AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION,
                    AAUDIO_INPUT_PRESET_GENERIC,
                ]
            } else {
                &[
                    AAUDIO_INPUT_PRESET_GENERIC,
                    AAUDIO_INPUT_PRESET_UNPROCESSED,
                    AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION,
                ]
            };
            let candidate_storage = [device_id, None];
            let device_candidates: &[Option<i32>] = if matches!(device_id, Some(id) if id > 0) {
                &candidate_storage[..]
            } else {
                &candidate_storage[1..]
            };
            for &candidate_device_id in device_candidates {
                for &preset in presets {
                    if let Ok(stream) = Self::open_with_preset(
                        api,
                        sample_rate,
                        channel_count,
                        preset,
                        candidate_device_id,
                    ) {
                        let actual_sample_rate = unsafe { (api.get_sample_rate)(stream) };
                        let actual_channels_raw = unsafe { (api.get_channel_count)(stream) };
                        let actual_format = api
                            .get_format
                            .map(|f| unsafe { f(stream) })
                            .unwrap_or(AAUDIO_FORMAT_PCM_I16);
                        // MMIC-1: Validate actual HAL sample rate, channel count, and format so
                        // AAudioStream_read can never overflow the caller's mono i16 buffer.
                        let channels_ok = (1..=8).contains(&actual_channels_raw);
                        let format_ok = actual_format == AAUDIO_FORMAT_PCM_I16
                            || actual_format == AAUDIO_FORMAT_PCM_FLOAT;
                        if actual_sample_rate <= 0 || !channels_ok || !format_ok {
                            unsafe {
                                let _ = (api.close)(stream);
                            }
                            continue;
                        }
                        if start_immediately {
                            let rc = unsafe { (api.request_start)(stream) };
                            if rc != AAUDIO_OK {
                                unsafe {
                                    let _ = (api.close)(stream);
                                }
                                continue;
                            }
                        }
                        return Ok(Self {
                            api,
                            stream,
                            actual_sample_rate,
                            actual_channels: actual_channels_raw as usize,
                            actual_format,
                            raw_buf: Vec::new(),
                            started: start_immediately,
                        });
                    }
                }
            }
            Err(if start_immediately {
                "AAudio input stream failed to open or start".into()
            } else {
                "AAudio input stream failed to open".into()
            })
        }

        pub fn sample_rate(&self) -> i32 {
            self.actual_sample_rate
        }

        fn open_with_preset(
            api: &'static AAudioApi,
            sample_rate: i32,
            channel_count: i32,
            preset: i32,
            device_id: Option<i32>,
        ) -> Result<*mut AAudioStream, String> {
            unsafe {
                let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
                let rc = (api.create_stream_builder)(&mut builder);
                if rc != AAUDIO_OK || builder.is_null() {
                    return Err(format!("AAudio_createStreamBuilder failed: {rc}"));
                }
                (api.set_direction)(builder, AAUDIO_DIRECTION_INPUT);
                (api.set_sharing_mode)(builder, AAUDIO_SHARING_MODE_SHARED);
                (api.set_performance_mode)(builder, AAUDIO_PERFORMANCE_MODE_NONE);
                (api.set_format)(builder, AAUDIO_FORMAT_PCM_I16);
                (api.set_sample_rate)(builder, sample_rate);
                (api.set_channel_count)(builder, channel_count);
                if let (Some(id), Some(set_dev)) = (device_id, api.set_device_id) {
                    if id > 0 {
                        set_dev(builder, id);
                    }
                }
                if let Some(set_preset) = api.set_input_preset {
                    set_preset(builder, preset);
                }
                let mut stream: *mut AAudioStream = ptr::null_mut();
                let open_rc = (api.open_stream)(builder, &mut stream);
                let _ = (api.delete_builder)(builder);
                if open_rc != AAUDIO_OK || stream.is_null() {
                    return Err(format!("AAudio input openStream failed: {open_rc}"));
                }
                Ok(stream)
            }
        }

        pub fn start(&mut self) -> Result<(), String> {
            if self.stream.is_null() {
                return Err("AAudio input stream closed".into());
            }
            let rc = unsafe { (self.api.request_start)(self.stream) };
            if rc != AAUDIO_OK {
                return Err(format!("AAudio input start failed: {rc}"));
            }
            self.started = true;
            Ok(())
        }

        pub fn read(&mut self, buf: &mut [i16], timeout_ns: i64) -> Result<usize, i32> {
            if self.stream.is_null() {
                return Err(-1);
            }
            if buf.is_empty() {
                return Ok(0);
            }
            let read_fn = self.api.read.ok_or(-1)?;
            let ch = self.actual_channels.max(1);
            let req_frames = buf.len().min(i32::MAX as usize);
            if req_frames == 0 {
                return Ok(0);
            }
            // MMIC-1: Fast path only when the HAL actually granted 1ch PCM_I16.
            if self.actual_format == AAUDIO_FORMAT_PCM_I16 && ch == 1 {
                let rc = unsafe {
                    read_fn(
                        self.stream,
                        buf.as_mut_ptr() as *mut c_void,
                        req_frames as i32,
                        timeout_ns,
                    )
                };
                return if rc < 0 {
                    Err(rc)
                } else {
                    Ok((rc as usize).min(req_frames))
                };
            }
            let bytes_per_sample = if self.actual_format == AAUDIO_FORMAT_PCM_FLOAT {
                4usize
            } else {
                2usize
            };
            let needed_bytes = req_frames
                .checked_mul(ch)
                .and_then(|n| n.checked_mul(bytes_per_sample))
                .ok_or(-1)?;
            if self.raw_buf.len() < needed_bytes {
                self.raw_buf.resize(needed_bytes, 0);
            }
            let rc = unsafe {
                read_fn(
                    self.stream,
                    self.raw_buf.as_mut_ptr() as *mut c_void,
                    req_frames as i32,
                    timeout_ns,
                )
            };
            if rc < 0 {
                return Err(rc);
            }
            let frames = (rc as usize).min(req_frames);
            if self.actual_format == AAUDIO_FORMAT_PCM_FLOAT {
                let raw_ptr = self.raw_buf.as_ptr();
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        let off = (f * ch + c) * 4;
                        let sample = f32::from_ne_bytes([
                            unsafe { *raw_ptr.add(off) },
                            unsafe { *raw_ptr.add(off + 1) },
                            unsafe { *raw_ptr.add(off + 2) },
                            unsafe { *raw_ptr.add(off + 3) },
                        ]);
                        if sample.is_finite() {
                            sum += sample;
                        }
                    }
                    let avg = (sum / ch as f32).clamp(-1.0, 1.0);
                    buf[f] = (avg * 32767.0).round() as i16;
                }
            } else {
                let raw_ptr = self.raw_buf.as_ptr();
                for f in 0..frames {
                    let mut sum = 0i32;
                    for c in 0..ch {
                        let off = (f * ch + c) * 2;
                        let sample = i16::from_ne_bytes([
                            unsafe { *raw_ptr.add(off) },
                            unsafe { *raw_ptr.add(off + 1) },
                        ]);
                        sum += i32::from(sample);
                    }
                    buf[f] = (sum / ch as i32).clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
                }
            }
            Ok(frames)
        }

        pub fn stop(&mut self) {
            if !self.stream.is_null() {
                unsafe {
                    if self.started {
                        let _ = (self.api.request_stop)(self.stream);
                        self.started = false;
                    }
                    let _ = (self.api.close)(self.stream);
                }
                self.stream = ptr::null_mut();
            }
        }
    }

    impl Drop for AAudioInput {
        fn drop(&mut self) {
            self.stop();
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use super::*;

    pub fn probe_aaudio() -> AAudioCapabilities {
        AAudioCapabilities {
            available: false,
            symbols_loaded: 0,
            symbols_total: 17,
            error: Some("AAudio is only available on Android".into()),
        }
    }

    pub struct AAudioSink;

    impl AAudioSink {
        pub fn open(_sample_rate: i32, _channel_count: i32) -> Result<Self, String> {
            Err("AAudio is only available on Android".into())
        }

        pub fn open_with_profile(
            _sample_rate: i32,
            _channel_count: i32,
            _is_bluetooth: bool,
        ) -> Result<Self, String> {
            Err("AAudio is only available on Android".into())
        }

        pub fn start(&mut self) -> Result<(), String> {
            Err("AAudio is only available on Android".into())
        }

        pub fn stop(&mut self) {}

        pub fn clear(&self) {}

        pub fn set_muted(&mut self, _muted: bool) {}
    }

    impl AudioSink for AAudioSink {
        fn play_sample(&mut self, _pcm: &[i16]) {}
    }

    pub struct AAudioInput;

    impl AAudioInput {
        pub fn open(_sample_rate: i32, _channel_count: i32) -> Result<Self, String> {
            Err("AAudio is only available on Android".into())
        }
        pub fn open_with_options(
            _sample_rate: i32,
            _channel_count: i32,
            _device_id: Option<i32>,
            _use_voice_comm: bool,
        ) -> Result<Self, String> {
            Err("AAudio is only available on Android".into())
        }
        pub fn open_and_start_with_options(
            _sample_rate: i32,
            _channel_count: i32,
            _device_id: Option<i32>,
            _use_voice_comm: bool,
        ) -> Result<Self, String> {
            Err("AAudio is only available on Android".into())
        }
        pub fn sample_rate(&self) -> i32 {
            0
        }
        pub fn start(&mut self) -> Result<(), String> {
            Err("AAudio is only available on Android".into())
        }
        pub fn read(&mut self, _buf: &mut [i16], _timeout_ns: i64) -> Result<usize, i32> {
            Err(-1)
        }
        pub fn stop(&mut self) {}
    }
}

pub use imp::{probe_aaudio, AAudioInput, AAudioSink};
