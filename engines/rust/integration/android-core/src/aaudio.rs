//! Dynamic-loaded Android NDK AAudio (`libaaudio.so`, API 26+) playback sink.
//!
//! Uses `dlopen`/`dlsym` so `libmoonlight-core.so` links cleanly even when `minSdk < 26`
//! (e.g. root flavor) and gracefully falls back if `libaaudio.so` is unavailable.

use piulink_client_engine::platform::AudioSink;

#[derive(Debug, Clone)]
pub struct AAudioCapabilities {
    pub available: bool,
    pub symbols_loaded: usize,
    pub symbols_total: usize,
    pub error: Option<String>,
}

#[allow(dead_code)]
pub(crate) const AAUDIO_OK: i32 = 0;
#[allow(dead_code)]
pub(crate) const AAUDIO_ERROR_DISCONNECTED: i32 = -899;
#[allow(dead_code)]
pub(crate) const AAUDIO_ERROR_INVALID_STATE: i32 = -895;
#[allow(dead_code)]
pub(crate) const AAUDIO_ERROR_NO_SERVICE: i32 = -893;
#[allow(dead_code)]
pub(crate) const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
#[allow(dead_code)]
pub(crate) const AAUDIO_SHARING_MODE_EXCLUSIVE: i32 = 0;
#[allow(dead_code)]
pub(crate) const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
#[allow(dead_code)]
pub(crate) const AAUDIO_PERFORMANCE_MODE_NONE: i32 = 10;
#[allow(dead_code)]
pub(crate) const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
#[allow(dead_code)]
pub(crate) const AAUDIO_FORMAT_PCM_I16: i32 = 1;

#[allow(dead_code)]
pub(crate) const OPEN_ATTEMPTS: [(i32, i32); 2] = [
    (
        AAUDIO_SHARING_MODE_EXCLUSIVE,
        AAUDIO_PERFORMANCE_MODE_LOW_LATENCY,
    ),
    (AAUDIO_SHARING_MODE_SHARED, AAUDIO_PERFORMANCE_MODE_NONE),
];

#[allow(dead_code)]
pub(crate) const PARTIAL_WRITE_TIMEOUT_NS: i64 = 2_000_000;
#[allow(dead_code)]
pub(crate) const MAX_WRITE_ATTEMPTS: usize = 3;
#[allow(dead_code)]
pub(crate) const MAX_REOPEN_FAILURES: u32 = 2;

/// Any negative AAudio write return code (`DISCONNECTED`, `INVALID_STATE`,
/// `NO_SERVICE`, etc.) indicates the stream can no longer accept frames and
/// must be closed and reopened.
#[allow(dead_code)]
pub(crate) fn is_fatal_write_error(rc: i32) -> bool {
    rc < 0
}

/// Choose a jitter-tolerant buffer size (`4 * burst`) clamped to the stream's
/// reported buffer capacity when available.
#[allow(dead_code)]
pub(crate) fn compute_target_buffer_size(
    frames_per_burst: i32,
    buffer_capacity: Option<i32>,
) -> Option<i32> {
    if frames_per_burst <= 0 {
        return None;
    }
    let target = frames_per_burst.saturating_mul(4);
    Some(match buffer_capacity {
        Some(cap) if cap > 0 => target.min(cap),
        _ => target,
    })
}

/// Write `total_frames` in bounded attempts: first non-blocking (`0 ns`), then
/// retrying any partial-write tail with `PARTIAL_WRITE_TIMEOUT_NS` (`2 ms`) so
/// transient jitter does not clip tail samples while keeping the audio thread
/// bounded.
#[allow(dead_code)]
pub(crate) fn write_frames_bounded<F>(total_frames: i32, mut write_fn: F) -> Result<i32, i32>
where
    F: FnMut(usize, i32, i64) -> Result<i32, i32>,
{
    if total_frames <= 0 {
        return Ok(0);
    }
    let mut offset: usize = 0;
    let mut remaining = total_frames;
    for attempt in 0..MAX_WRITE_ATTEMPTS {
        let timeout_ns = if attempt == 0 {
            0
        } else {
            PARTIAL_WRITE_TIMEOUT_NS
        };
        let written = write_fn(offset, remaining, timeout_ns)?;
        if is_fatal_write_error(written) {
            return Err(written);
        }
        let clamped = written.min(remaining);
        offset += clamped as usize;
        remaining -= clamped;
        if remaining <= 0 {
            break;
        }
    }
    Ok(offset as i32)
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CStr};
    use std::ptr;
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    type AAudioStreamBuilder = c_void;
    type AAudioStream = c_void;

    type FnCreateStreamBuilder = unsafe extern "C" fn(*mut *mut AAudioStreamBuilder) -> i32;
    type FnSetInt = unsafe extern "C" fn(*mut AAudioStreamBuilder, i32);
    type FnOpenStream =
        unsafe extern "C" fn(*mut AAudioStreamBuilder, *mut *mut AAudioStream) -> i32;
    type FnDeleteBuilder = unsafe extern "C" fn(*mut AAudioStreamBuilder) -> i32;
    type FnStreamControl = unsafe extern "C" fn(*mut AAudioStream) -> i32;
    type FnStreamWrite = unsafe extern "C" fn(*mut AAudioStream, *const c_void, i32, i64) -> i32;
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
        open_stream: FnOpenStream,
        delete_builder: FnDeleteBuilder,
        request_start: FnStreamControl,
        request_stop: FnStreamControl,
        write: FnStreamWrite,
        close: FnStreamControl,
        get_sample_rate: FnStreamGetInt,
        get_channel_count: FnStreamGetInt,
        get_frames_per_burst: FnStreamGetInt,
        set_buffer_size_in_frames: FnStreamSetInt,
        get_buffer_capacity_in_frames: Option<FnStreamGetInt>,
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
                    create_stream_builder: load_sym(
                        handle,
                        b"AAudio_createStreamBuilder\0",
                        &mut loaded,
                    )?,
                    set_direction: load_sym(
                        handle,
                        b"AAudioStreamBuilder_setDirection\0",
                        &mut loaded,
                    )?,
                    set_sharing_mode: load_sym(
                        handle,
                        b"AAudioStreamBuilder_setSharingMode\0",
                        &mut loaded,
                    )?,
                    set_performance_mode: load_sym(
                        handle,
                        b"AAudioStreamBuilder_setPerformanceMode\0",
                        &mut loaded,
                    )?,
                    set_format: load_sym(handle, b"AAudioStreamBuilder_setFormat\0", &mut loaded)?,
                    set_sample_rate: load_sym(
                        handle,
                        b"AAudioStreamBuilder_setSampleRate\0",
                        &mut loaded,
                    )?,
                    set_channel_count: load_sym(
                        handle,
                        b"AAudioStreamBuilder_setChannelCount\0",
                        &mut loaded,
                    )?,
                    open_stream: load_sym(
                        handle,
                        b"AAudioStreamBuilder_openStream\0",
                        &mut loaded,
                    )?,
                    delete_builder: load_sym(
                        handle,
                        b"AAudioStreamBuilder_delete\0",
                        &mut loaded,
                    )?,
                    request_start: load_sym(handle, b"AAudioStream_requestStart\0", &mut loaded)?,
                    request_stop: load_sym(handle, b"AAudioStream_requestStop\0", &mut loaded)?,
                    write: load_sym(handle, b"AAudioStream_write\0", &mut loaded)?,
                    close: load_sym(handle, b"AAudioStream_close\0", &mut loaded)?,
                    get_sample_rate: load_sym(
                        handle,
                        b"AAudioStream_getSampleRate\0",
                        &mut loaded,
                    )?,
                    get_channel_count: load_sym(
                        handle,
                        b"AAudioStream_getChannelCount\0",
                        &mut loaded,
                    )?,
                    get_frames_per_burst: load_sym(
                        handle,
                        b"AAudioStream_getFramesPerBurst\0",
                        &mut loaded,
                    )?,
                    set_buffer_size_in_frames: load_sym(
                        handle,
                        b"AAudioStream_setBufferSizeInFrames\0",
                        &mut loaded,
                    )?,
                    get_buffer_capacity_in_frames: {
                        let mut ignored = 0usize;
                        load_sym(
                            handle,
                            b"AAudioStream_getBufferCapacityInFrames\0",
                            &mut ignored,
                        )
                    },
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

    pub struct AAudioSink {
        api: &'static AAudioApi,
        stream: *mut AAudioStream,
        channel_count: usize,
        sample_rate: i32,
        frames_per_burst: i32,
        started: bool,
        next_reopen_at: Option<Instant>,
        reopen_backoff_ms: u64,
        reopen_failures: u32,
    }

    unsafe impl Send for AAudioSink {}

    impl AAudioSink {
        fn open_raw_stream_with_profile(
            api: &'static AAudioApi,
            sample_rate: i32,
            channel_count: i32,
            sharing_mode: i32,
            performance_mode: i32,
        ) -> Result<(*mut AAudioStream, i32, usize, i32), String> {
            unsafe {
                let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
                let rc = (api.create_stream_builder)(&mut builder);
                if rc != AAUDIO_OK || builder.is_null() {
                    return Err(format!("AAudio_createStreamBuilder failed: {rc}"));
                }

                (api.set_direction)(builder, AAUDIO_DIRECTION_OUTPUT);
                (api.set_sharing_mode)(builder, sharing_mode);
                (api.set_performance_mode)(builder, performance_mode);
                (api.set_format)(builder, AAUDIO_FORMAT_PCM_I16);
                (api.set_sample_rate)(builder, sample_rate);
                (api.set_channel_count)(builder, channel_count);

                let mut stream: *mut AAudioStream = ptr::null_mut();
                let open_rc = (api.open_stream)(builder, &mut stream);
                let _ = (api.delete_builder)(builder);
                if open_rc != AAUDIO_OK || stream.is_null() {
                    return Err(format!(
                        "AAudioStreamBuilder_openStream failed (sharing={sharing_mode}, perf={performance_mode}): {open_rc}"
                    ));
                }

                let actual_rate = (api.get_sample_rate)(stream);
                let actual_channels_raw = (api.get_channel_count)(stream);
                let actual_channels = if actual_channels_raw > 0 {
                    actual_channels_raw as usize
                } else {
                    0
                };
                if actual_rate != sample_rate || actual_channels != channel_count as usize {
                    let _ = (api.close)(stream);
                    return Err(format!(
                        "AAudio format mismatch (sharing={sharing_mode}, perf={performance_mode}): requested {}Hz/{}ch, got {}Hz/{}ch",
                        sample_rate, channel_count, actual_rate, actual_channels_raw
                    ));
                }

                let burst = (api.get_frames_per_burst)(stream);
                let capacity = api
                    .get_buffer_capacity_in_frames
                    .map(|f| f(stream))
                    .filter(|&cap| cap > 0);
                if let Some(target_buf) = compute_target_buffer_size(burst, capacity) {
                    let _ = (api.set_buffer_size_in_frames)(stream, target_buf);
                }

                Ok((stream, actual_rate, actual_channels, burst))
            }
        }

        fn open_raw_stream(
            api: &'static AAudioApi,
            sample_rate: i32,
            channel_count: i32,
        ) -> Result<(*mut AAudioStream, i32, usize, i32), String> {
            if sample_rate <= 0 || channel_count <= 0 || channel_count > 2 {
                return Err(format!(
                    "AAudio unsupported format: rate={sample_rate}, channels={channel_count}"
                ));
            }
            let mut last_err = String::new();
            for (sharing_mode, performance_mode) in OPEN_ATTEMPTS {
                match Self::open_raw_stream_with_profile(
                    api,
                    sample_rate,
                    channel_count,
                    sharing_mode,
                    performance_mode,
                ) {
                    Ok(opened) => return Ok(opened),
                    Err(err) => last_err = err,
                }
            }
            Err(last_err)
        }

        pub fn open(sample_rate: i32, channel_count: i32) -> Result<Self, String> {
            let Some(api) = init_api().0.as_ref() else {
                return Err(init_api()
                    .1
                    .error
                    .clone()
                    .unwrap_or_else(|| "AAudio unavailable".into()));
            };
            let (stream, actual_rate, actual_channels, burst) =
                Self::open_raw_stream(api, sample_rate, channel_count)?;
            Ok(Self {
                api,
                stream,
                channel_count: actual_channels,
                sample_rate: actual_rate,
                frames_per_burst: burst,
                started: false,
                next_reopen_at: None,
                reopen_backoff_ms: 200,
                reopen_failures: 0,
            })
        }

        pub fn needs_fallback(&self) -> bool {
            self.stream.is_null() && self.reopen_failures >= MAX_REOPEN_FAILURES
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
        }

        fn try_reopen_if_due(&mut self) -> bool {
            let now = Instant::now();
            if let Some(due) = self.next_reopen_at {
                if now < due {
                    return false;
                }
            }
            match Self::open_raw_stream(self.api, self.sample_rate, self.channel_count as i32) {
                Ok((stream, actual_rate, actual_channels, burst)) => {
                    self.stream = stream;
                    self.sample_rate = actual_rate;
                    self.channel_count = actual_channels;
                    self.frames_per_burst = burst;
                    self.started = false;
                    if self.start().is_ok() {
                        self.next_reopen_at = None;
                        self.reopen_backoff_ms = 200;
                        self.reopen_failures = 0;
                        return true;
                    }
                    self.close_stream();
                }
                Err(_) => {}
            }
            self.reopen_failures = self.reopen_failures.saturating_add(1);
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
            if self.stream.is_null() && !self.try_reopen_if_due() {
                return;
            }
            let channels = self.channel_count.max(1);
            let total_frames = (pcm.len() / channels) as i32;
            let result = write_frames_bounded(total_frames, |frame_offset, remaining, timeout_ns| {
                let sample_offset = frame_offset.saturating_mul(channels);
                let slice = &pcm[sample_offset..sample_offset + (remaining as usize) * channels];
                self.write_pcm_i16(slice, timeout_ns)
            });
            if let Err(rc) = result {
                if is_fatal_write_error(rc) {
                    self.close_stream();
                    self.next_reopen_at =
                        Some(Instant::now() + Duration::from_millis(self.reopen_backoff_ms));
                    self.reopen_backoff_ms = (self.reopen_backoff_ms * 2).min(2_000);
                }
            }
        }
    }

    impl Drop for AAudioSink {
        fn drop(&mut self) {
            self.close_stream();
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

        pub fn start(&mut self) -> Result<(), String> {
            Err("AAudio is only available on Android".into())
        }

        pub fn stop(&mut self) {}

        pub fn needs_fallback(&self) -> bool {
            true
        }
    }

    impl AudioSink for AAudioSink {
        fn play_sample(&mut self, _pcm: &[i16]) {}
    }
}

pub use imp::{probe_aaudio, AAudioSink};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_reports_expected_symbol_total() {
        let caps = probe_aaudio();
        assert_eq!(caps.symbols_total, 17);
        #[cfg(not(target_os = "android"))]
        assert!(!caps.available);
    }

    #[test]
    fn open_fails_gracefully_off_android() {
        #[cfg(not(target_os = "android"))]
        assert!(AAudioSink::open(48_000, 2).is_err());
    }

    #[test]
    fn fatal_write_errors_include_disconnected_invalid_state_and_no_service() {
        assert!(is_fatal_write_error(AAUDIO_ERROR_DISCONNECTED));
        assert!(is_fatal_write_error(AAUDIO_ERROR_INVALID_STATE));
        assert!(is_fatal_write_error(AAUDIO_ERROR_NO_SERVICE));
        assert!(is_fatal_write_error(-1));
        assert!(!is_fatal_write_error(0));
        assert!(!is_fatal_write_error(240));
    }

    #[test]
    fn open_attempts_fall_back_from_exclusive_low_latency_to_shared_none() {
        assert_eq!(
            OPEN_ATTEMPTS,
            [
                (
                    AAUDIO_SHARING_MODE_EXCLUSIVE,
                    AAUDIO_PERFORMANCE_MODE_LOW_LATENCY,
                ),
                (AAUDIO_SHARING_MODE_SHARED, AAUDIO_PERFORMANCE_MODE_NONE),
            ]
        );
    }

    #[test]
    fn target_buffer_size_uses_four_bursts_clamped_to_capacity() {
        assert_eq!(compute_target_buffer_size(0, Some(1024)), None);
        assert_eq!(compute_target_buffer_size(-16, Some(1024)), None);
        assert_eq!(compute_target_buffer_size(192, None), Some(768));
        assert_eq!(compute_target_buffer_size(192, Some(1536)), Some(768));
        assert_eq!(compute_target_buffer_size(192, Some(512)), Some(512));
        assert_eq!(compute_target_buffer_size(192, Some(0)), Some(768));
    }

    #[test]
    fn write_frames_bounded_retries_partial_writes_and_propagates_fatal_errors() {
        // Partial write: 100 then 140 of 240 frames.
        let mut calls = Vec::new();
        let written = write_frames_bounded(240, |offset, remaining, timeout_ns| {
            calls.push((offset, remaining, timeout_ns));
            match calls.len() {
                1 => Ok(100),
                2 => Ok(remaining),
                _ => unreachable!(),
            }
        });
        assert_eq!(written, Ok(240));
        assert_eq!(
            calls,
            vec![(0, 240, 0), (100, 140, PARTIAL_WRITE_TIMEOUT_NS)]
        );

        // Fatal error on retry propagates immediately.
        let mut attempt = 0;
        let err = write_frames_bounded(240, |_offset, _remaining, _timeout| {
            attempt += 1;
            if attempt == 1 {
                Ok(60)
            } else {
                Err(AAUDIO_ERROR_INVALID_STATE)
            }
        });
        assert_eq!(err, Err(AAUDIO_ERROR_INVALID_STATE));
        assert_eq!(attempt, 2);
    }
}
