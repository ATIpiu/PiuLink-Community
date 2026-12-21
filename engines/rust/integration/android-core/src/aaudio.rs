//! Dynamic-loaded Android NDK AAudio (`libaaudio.so`, API 26+) playback sink.
//!
//! Uses `dlopen`/`dlsym` so `libmoonlight-core.so` links cleanly even when `minSdk < 26`
//! (e.g. root flavor) and gracefully falls back if `libaaudio.so` is unavailable.

use piulink_client_engine::platform::AudioSink;
use serde::Serialize;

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
    #[allow(dead_code)]
    const AAUDIO_SHARING_MODE_EXCLUSIVE: i32 = 0;
    const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
    const AAUDIO_PERFORMANCE_MODE_NONE: i32 = 10;
    #[allow(dead_code)]
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
    const AAUDIO_FORMAT_PCM_I16: i32 = 1;

    type AAudioStreamBuilder = c_void;
    type AAudioStream = c_void;

    type AAudioDataCallback = unsafe extern "C" fn(
        *mut AAudioStream,
        *mut c_void,
        *mut c_void,
        i32,
    ) -> i32;
    type FnSetDataCallback =
        unsafe extern "C" fn(*mut AAudioStreamBuilder, AAudioDataCallback, *mut c_void);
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
        set_input_preset: Option<FnSetInt>,
        set_buffer_capacity_in_frames: Option<FnSetInt>,
        set_data_callback: Option<FnSetDataCallback>,
        open_stream: FnOpenStream,
        delete_builder: FnDeleteBuilder,
        request_start: FnStreamControl,
        request_stop: FnStreamControl,
        write: FnStreamWrite,
        read: Option<FnStreamRead>,
        close: FnStreamControl,
        get_sample_rate: FnStreamGetInt,
        get_channel_count: FnStreamGetInt,
        get_frames_per_burst: FnStreamGetInt,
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
                    set_input_preset: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setInputPreset\0",
                    ),
                    set_buffer_capacity_in_frames: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setBufferCapacityInFrames\0",
                    ),
                    set_data_callback: load_optional_sym(
                        handle,
                        b"AAudioStreamBuilder_setDataCallback\0",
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
                    get_frames_per_burst: load_sym(handle, b"AAudioStream_getFramesPerBurst\0", &mut loaded)?,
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

    struct AudioJitterRing {
        buf: std::collections::VecDeque<i16>,
        channels: usize,
        primed: bool,
        prime_samples: usize,
        max_samples: usize,
        trim_target_samples: usize,
    }

    impl AudioJitterRing {
        fn new(sample_rate: i32, channels: usize) -> Self {
            let sr = sample_rate.max(8000) as usize;
            let ch = channels.max(1);
            // Pre-buffer 25 ms before draining, trim to 35 ms if backlog exceeds 95 ms.
            let prime_samples = (sr * 25 / 1000) * ch;
            let trim_target_samples = (sr * 35 / 1000) * ch;
            let max_samples = (sr * 95 / 1000) * ch;
            Self {
                buf: std::collections::VecDeque::with_capacity(max_samples + 2048),
                channels: ch,
                primed: false,
                prime_samples,
                max_samples,
                trim_target_samples,
            }
        }

        fn push(&mut self, pcm: &[i16]) {
            self.buf.extend(pcm.iter().copied());
            if self.buf.len() > self.max_samples {
                let drop_count = (self.buf.len() - self.trim_target_samples) / self.channels * self.channels;
                self.buf.drain(..drop_count);
            }
            if !self.primed && self.buf.len() >= self.prime_samples {
                self.primed = true;
            }
        }

        fn pop_into(&mut self, out: &mut [i16]) {
            if !self.primed {
                out.fill(0);
                return;
            }
            if self.buf.len() < out.len() {
                // Underrun: drain remaining samples cleanly, zero-fill remainder, and re-prime
                // to avoid choppy stutter bursts.
                let avail = self.buf.len();
                for slot in out.iter_mut().take(avail) {
                    *slot = self.buf.pop_front().unwrap_or(0);
                }
                for slot in out.iter_mut().skip(avail) {
                    *slot = 0;
                }
                self.primed = false;
                return;
            }
            for slot in out.iter_mut() {
                *slot = self.buf.pop_front().unwrap_or(0);
            }
        }
    }

    struct CallbackContext {
        ring: std::sync::Mutex<AudioJitterRing>,
        channels: usize,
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
        let out = std::slice::from_raw_parts_mut(audio_data as *mut i16, sample_count);
        if let Ok(mut ring) = ctx.ring.try_lock() {
            ring.pop_into(out);
        } else {
            out.fill(0);
        }
        AAUDIO_CALLBACK_RESULT_CONTINUE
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
        callback_ctx: Option<Box<CallbackContext>>,
    }

    unsafe impl Send for AAudioSink {}

    impl AAudioSink {
        fn open_raw_stream(
            api: &'static AAudioApi,
            sample_rate: i32,
            channel_count: i32,
        ) -> Result<(*mut AAudioStream, i32, usize, i32, Option<Box<CallbackContext>>), String> {
            if sample_rate <= 0 || channel_count <= 0 || channel_count > 2 {
                return Err(format!(
                    "AAudio unsupported format: rate={sample_rate}, channels={channel_count}"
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
                (api.set_sample_rate)(builder, sample_rate);
                (api.set_channel_count)(builder, channel_count);

                let mut callback_ctx: Option<Box<CallbackContext>> = None;
                if let Some(set_cb) = api.set_data_callback {
                    (api.set_performance_mode)(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
                    let mut boxed = Box::new(CallbackContext {
                        ring: std::sync::Mutex::new(AudioJitterRing::new(
                            sample_rate,
                            channel_count as usize,
                        )),
                        channels: channel_count as usize,
                    });
                    let ptr = &mut *boxed as *mut CallbackContext as *mut c_void;
                    set_cb(builder, aaudio_output_callback, ptr);
                    callback_ctx = Some(boxed);
                } else {
                    (api.set_performance_mode)(builder, AAUDIO_PERFORMANCE_MODE_NONE);
                    if let Some(set_capacity) = api.set_buffer_capacity_in_frames {
                        let requested_capacity = (sample_rate / 5).max(9600);
                        (set_capacity)(builder, requested_capacity);
                    }
                }

                let mut stream: *mut AAudioStream = ptr::null_mut();
                let open_rc = (api.open_stream)(builder, &mut stream);
                let _ = (api.delete_builder)(builder);
                if open_rc != AAUDIO_OK || stream.is_null() {
                    return Err(format!("AAudioStreamBuilder_openStream failed: {open_rc}"));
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
                        "AAudio format mismatch: requested {}Hz/{}ch, got {}Hz/{}ch",
                        sample_rate, channel_count, actual_rate, actual_channels_raw
                    ));
                }

                let burst = (api.get_frames_per_burst)(stream);
                if callback_ctx.is_none() {
                    let target_buffer_frames = if burst > 0 {
                        burst.saturating_mul(8).max(sample_rate / 20)
                    } else {
                        (sample_rate / 20).max(2400)
                    };
                    let _ = (api.set_buffer_size_in_frames)(stream, target_buffer_frames);
                } else if burst > 0 {
                    // Low-latency callback mode: 2x burst is optimal for zero-xrun smooth playback.
                    let _ = (api.set_buffer_size_in_frames)(stream, burst.saturating_mul(2));
                }

                Ok((stream, actual_rate, actual_channels, burst, callback_ctx))
            }
        }

        pub fn open(sample_rate: i32, channel_count: i32) -> Result<Self, String> {
            let Some(api) = init_api().0.as_ref() else {
                return Err(init_api()
                    .1
                    .error
                    .clone()
                    .unwrap_or_else(|| "AAudio unavailable".into()));
            };
            let (stream, actual_rate, actual_channels, burst, callback_ctx) =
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
                callback_ctx,
            })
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
            match Self::open_raw_stream(self.api, self.sample_rate, self.channel_count as i32) {
                Ok((stream, actual_rate, actual_channels, burst, callback_ctx)) => {
                    self.stream = stream;
                    self.sample_rate = actual_rate;
                    self.channel_count = actual_channels;
                    self.frames_per_burst = burst;
                    self.callback_ctx = callback_ctx;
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
            // Fast non-blocking jitter ring push when AAudio callback mode is active.
            if let Some(ref ctx) = self.callback_ctx {
                if let Ok(mut ring) = ctx.ring.lock() {
                    ring.push(pcm);
                }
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
        started: bool,
    }

    unsafe impl Send for AAudioInput {}

    impl AAudioInput {
        pub fn open(sample_rate: i32, channel_count: i32) -> Result<Self, String> {
            let (api_opt, caps) = init_api();
            let api = api_opt.as_ref().ok_or_else(|| {
                caps.error
                    .clone()
                    .unwrap_or_else(|| "AAudio unavailable".to_string())
            })?;
            if api.read.is_none() {
                return Err("AAudioStream_read symbol unavailable".into());
            }
            for preset in [
                AAUDIO_INPUT_PRESET_VOICE_COMMUNICATION,
                AAUDIO_INPUT_PRESET_GENERIC,
            ] {
                if let Ok(stream) = Self::open_with_preset(api, sample_rate, channel_count, preset)
                {
                    return Ok(Self {
                        api,
                        stream,
                        started: false,
                    });
                }
            }
            Err("AAudio input stream failed to open".into())
        }

        fn open_with_preset(
            api: &'static AAudioApi,
            sample_rate: i32,
            channel_count: i32,
            preset: i32,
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
            let read_fn = self.api.read.ok_or(-1)?;
            let rc = unsafe {
                read_fn(
                    self.stream,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as i32,
                    timeout_ns,
                )
            };
            if rc < 0 {
                Err(rc)
            } else {
                Ok(rc as usize)
            }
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

        pub fn start(&mut self) -> Result<(), String> {
            Err("AAudio is only available on Android".into())
        }

        pub fn stop(&mut self) {}
    }

    impl AudioSink for AAudioSink {
        fn play_sample(&mut self, _pcm: &[i16]) {}
    }

    pub struct AAudioInput;

    impl AAudioInput {
        pub fn open(_sample_rate: i32, _channel_count: i32) -> Result<Self, String> {
            Err("AAudio is only available on Android".into())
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
