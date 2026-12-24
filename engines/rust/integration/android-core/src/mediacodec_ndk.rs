//! Dynamic-loaded Android NDK `AMediaCodec` (`libmediandk.so`) + `ANativeWindow` (`libandroid.so`)
//! video decoder module for zero-JNI-per-frame video decode.

use serde::Serialize;
use std::time::{Duration, Instant};

/// Tracks keyframe (IDR) request backoff for NDK `AMediaCodec` input enqueue stalls/errors.
///
/// Crucially, `queue_nalu() == Ok(true)` only means an input buffer accepted a packet (which can
/// even be a codec-config SPS/PPS/VPS packet or a frame that produces no output). Therefore,
/// transient input-enqueue success MUST NOT clear the keyframe request backoff — only actual
/// decoded output frame progress (`current_output_frames > last_output_frames`) resets it.
#[derive(Debug, Clone)]
pub struct NdkKeyframeBackoff {
    last_output_frames: u64,
    consecutive_requests: u32,
    last_request_at: Option<Instant>,
    base_interval: Duration,
    max_interval: Duration,
}

impl NdkKeyframeBackoff {
    pub const DEFAULT_BASE_INTERVAL: Duration = Duration::from_millis(250);
    pub const DEFAULT_MAX_INTERVAL: Duration = Duration::from_millis(2_000);

    pub fn new(initial_output_frames: u64) -> Self {
        Self::with_intervals(
            initial_output_frames,
            Self::DEFAULT_BASE_INTERVAL,
            Self::DEFAULT_MAX_INTERVAL,
        )
    }

    pub fn with_intervals(
        initial_output_frames: u64,
        base_interval: Duration,
        max_interval: Duration,
    ) -> Self {
        Self {
            last_output_frames: initial_output_frames,
            consecutive_requests: 0,
            last_request_at: None,
            base_interval,
            max_interval: max_interval.max(base_interval),
        }
    }

    /// Current minimum interval before the next keyframe request is allowed.
    pub fn current_interval(&self) -> Duration {
        if self.consecutive_requests == 0 {
            return Duration::ZERO;
        }
        let shift = self.consecutive_requests.saturating_sub(1).min(4);
        let factor = 1u32 << shift;
        self.base_interval
            .saturating_mul(factor)
            .min(self.max_interval)
    }

    /// Updates state from a `queue_nalu` outcome and the latest cumulative decoded output frame count.
    ///
    /// Returns `true` when the caller should return `-1` from `submit_decode_unit` to request a
    /// keyframe (IDR) from the host.
    pub fn on_queue_result(
        &mut self,
        queue_ok: bool,
        _is_video_frame: bool,
        current_output_frames: u64,
        now: Instant,
    ) -> bool {
        if current_output_frames > self.last_output_frames {
            self.last_output_frames = current_output_frames;
            self.consecutive_requests = 0;
            self.last_request_at = None;
        }
        if queue_ok {
            return false;
        }
        let allow = match self.last_request_at {
            None => true,
            Some(prev) => now.saturating_duration_since(prev) >= self.current_interval(),
        };
        if allow {
            self.consecutive_requests = self.consecutive_requests.saturating_add(1);
            self.last_request_at = Some(now);
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCodecNdkCapabilities {
    pub mediandk_available: bool,
    pub android_window_available: bool,
    pub mediandk_symbols_loaded: usize,
    pub mediandk_symbols_total: usize,
    pub window_symbols_loaded: usize,
    pub window_symbols_total: usize,
    pub probed_decoders: Vec<String>,
    pub error: Option<String>,
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::ptr;
    use std::sync::{Condvar, Mutex, OnceLock};

    const MEDIA_OK: i32 = 0;
    const AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
    const AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;

    type AMediaCodec = c_void;
    type AMediaFormat = c_void;
    type AMediaCrypto = c_void;
    type ANativeWindow = c_void;

    #[repr(C)]
    #[derive(Default, Debug, Clone, Copy)]
    pub struct AMediaCodecBufferInfo {
        pub offset: i32,
        pub size: i32,
        pub presentation_time_us: i64,
        pub flags: u32,
    }

    type FnCreateDecoderByType = unsafe extern "C" fn(*const c_char) -> *mut AMediaCodec;
    type FnCodecStatus = unsafe extern "C" fn(*mut AMediaCodec) -> i32;
    type FnCodecConfigure = unsafe extern "C" fn(
        *mut AMediaCodec,
        *const AMediaFormat,
        *mut ANativeWindow,
        *mut AMediaCrypto,
        u32,
    ) -> i32;
    type FnDequeueInput = unsafe extern "C" fn(*mut AMediaCodec, i64) -> isize;
    type FnGetInputBuffer = unsafe extern "C" fn(*mut AMediaCodec, usize, *mut usize) -> *mut u8;
    type FnQueueInput =
        unsafe extern "C" fn(*mut AMediaCodec, usize, isize, usize, u64, u32) -> i32;
    type FnDequeueOutput =
        unsafe extern "C" fn(*mut AMediaCodec, *mut AMediaCodecBufferInfo, i64) -> isize;
    type FnReleaseOutput = unsafe extern "C" fn(*mut AMediaCodec, usize, bool) -> i32;
    type FnSetOutputSurface = unsafe extern "C" fn(*mut AMediaCodec, *mut ANativeWindow) -> i32;
    type FnFormatNew = unsafe extern "C" fn() -> *mut AMediaFormat;
    type FnFormatDelete = unsafe extern "C" fn(*mut AMediaFormat) -> i32;
    type FnFormatSetString = unsafe extern "C" fn(*mut AMediaFormat, *const c_char, *const c_char);
    type FnFormatSetInt32 = unsafe extern "C" fn(*mut AMediaFormat, *const c_char, i32);

    type FnWindowFromSurface = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut ANativeWindow;
    type FnWindowRelease = unsafe extern "C" fn(*mut ANativeWindow);
    type FnWindowGetDim = unsafe extern "C" fn(*mut ANativeWindow) -> i32;

    struct MediaNdkApi {
        create_decoder_by_type: FnCreateDecoderByType,
        delete: FnCodecStatus,
        configure: FnCodecConfigure,
        start: FnCodecStatus,
        stop: FnCodecStatus,
        flush: FnCodecStatus,
        dequeue_input_buffer: FnDequeueInput,
        get_input_buffer: FnGetInputBuffer,
        queue_input_buffer: FnQueueInput,
        dequeue_output_buffer: FnDequeueOutput,
        release_output_buffer: FnReleaseOutput,
        set_output_surface: Option<FnSetOutputSurface>,
        format_new: FnFormatNew,
        format_delete: FnFormatDelete,
        format_set_string: FnFormatSetString,
        format_set_int32: FnFormatSetInt32,
    }

    struct AndroidWindowApi {
        from_surface: FnWindowFromSurface,
        release: FnWindowRelease,
        get_width: FnWindowGetDim,
        get_height: FnWindowGetDim,
    }

    unsafe impl Send for MediaNdkApi {}
    unsafe impl Sync for MediaNdkApi {}
    unsafe impl Send for AndroidWindowApi {}
    unsafe impl Sync for AndroidWindowApi {}

    const MEDIANDK_TOTAL: usize = 15;
    const WINDOW_TOTAL: usize = 4;

    static NDK_APIS: OnceLock<(
        Option<MediaNdkApi>,
        Option<AndroidWindowApi>,
        MediaCodecNdkCapabilities,
    )> = OnceLock::new();
    static PROBED_DECODERS: OnceLock<Vec<String>> = OnceLock::new();

    unsafe fn load_sym<T>(handle: *mut c_void, name: &[u8], loaded: &mut usize) -> Option<T> {
        let ptr = libc::dlsym(handle, name.as_ptr() as *const c_char);
        if ptr.is_null() {
            None
        } else {
            *loaded += 1;
            Some(std::mem::transmute_copy(&ptr))
        }
    }

    fn init_apis() -> &'static (
        Option<MediaNdkApi>,
        Option<AndroidWindowApi>,
        MediaCodecNdkCapabilities,
    ) {
        NDK_APIS.get_or_init(|| unsafe {
            let mut errors = Vec::new();

            let mut media_loaded = 0usize;
            let media_handle = libc::dlopen(
                b"libmediandk.so\0".as_ptr() as *const c_char,
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            let media_api = if media_handle.is_null() {
                let err = libc::dlerror();
                errors.push(if err.is_null() {
                    "dlopen(libmediandk.so) failed".to_string()
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                });
                None
            } else {
                (|| -> Option<MediaNdkApi> {
                    Some(MediaNdkApi {
                        create_decoder_by_type: load_sym(
                            media_handle,
                            b"AMediaCodec_createDecoderByType\0",
                            &mut media_loaded,
                        )?,
                        delete: load_sym(media_handle, b"AMediaCodec_delete\0", &mut media_loaded)?,
                        configure: load_sym(
                            media_handle,
                            b"AMediaCodec_configure\0",
                            &mut media_loaded,
                        )?,
                        start: load_sym(media_handle, b"AMediaCodec_start\0", &mut media_loaded)?,
                        stop: load_sym(media_handle, b"AMediaCodec_stop\0", &mut media_loaded)?,
                        flush: load_sym(media_handle, b"AMediaCodec_flush\0", &mut media_loaded)?,
                        dequeue_input_buffer: load_sym(
                            media_handle,
                            b"AMediaCodec_dequeueInputBuffer\0",
                            &mut media_loaded,
                        )?,
                        get_input_buffer: load_sym(
                            media_handle,
                            b"AMediaCodec_getInputBuffer\0",
                            &mut media_loaded,
                        )?,
                        queue_input_buffer: load_sym(
                            media_handle,
                            b"AMediaCodec_queueInputBuffer\0",
                            &mut media_loaded,
                        )?,
                        dequeue_output_buffer: load_sym(
                            media_handle,
                            b"AMediaCodec_dequeueOutputBuffer\0",
                            &mut media_loaded,
                        )?,
                        release_output_buffer: load_sym(
                            media_handle,
                            b"AMediaCodec_releaseOutputBuffer\0",
                            &mut media_loaded,
                        )?,
                        set_output_surface: {
                            let mut opt_loaded = 0usize;
                            load_sym(
                                media_handle,
                                b"AMediaCodec_setOutputSurface\0",
                                &mut opt_loaded,
                            )
                        },
                        format_new: load_sym(
                            media_handle,
                            b"AMediaFormat_new\0",
                            &mut media_loaded,
                        )?,
                        format_delete: load_sym(
                            media_handle,
                            b"AMediaFormat_delete\0",
                            &mut media_loaded,
                        )?,
                        format_set_string: load_sym(
                            media_handle,
                            b"AMediaFormat_setString\0",
                            &mut media_loaded,
                        )?,
                        format_set_int32: load_sym(
                            media_handle,
                            b"AMediaFormat_setInt32\0",
                            &mut media_loaded,
                        )?,
                    })
                })()
            };

            if media_api.is_none() && !media_handle.is_null() {
                libc::dlclose(media_handle);
            }

            let mut win_loaded = 0usize;
            let win_handle = libc::dlopen(
                b"libandroid.so\0".as_ptr() as *const c_char,
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            let win_api = if win_handle.is_null() {
                let err = libc::dlerror();
                errors.push(if err.is_null() {
                    "dlopen(libandroid.so) failed".to_string()
                } else {
                    CStr::from_ptr(err).to_string_lossy().into_owned()
                });
                None
            } else {
                (|| -> Option<AndroidWindowApi> {
                    Some(AndroidWindowApi {
                        from_surface: load_sym(
                            win_handle,
                            b"ANativeWindow_fromSurface\0",
                            &mut win_loaded,
                        )?,
                        release: load_sym(win_handle, b"ANativeWindow_release\0", &mut win_loaded)?,
                        get_width: load_sym(
                            win_handle,
                            b"ANativeWindow_getWidth\0",
                            &mut win_loaded,
                        )?,
                        get_height: load_sym(
                            win_handle,
                            b"ANativeWindow_getHeight\0",
                            &mut win_loaded,
                        )?,
                    })
                })()
            };

            if win_api.is_none() && !win_handle.is_null() {
                libc::dlclose(win_handle);
            }

            let caps = MediaCodecNdkCapabilities {
                mediandk_available: media_api.is_some(),
                android_window_available: win_api.is_some(),
                mediandk_symbols_loaded: media_loaded,
                mediandk_symbols_total: MEDIANDK_TOTAL,
                window_symbols_loaded: win_loaded,
                window_symbols_total: WINDOW_TOTAL,
                probed_decoders: Vec::new(),
                error: if errors.is_empty() {
                    None
                } else {
                    Some(errors.join("; "))
                },
            };

            (media_api, win_api, caps)
        })
    }

    pub fn probe_mediacodec_ndk() -> MediaCodecNdkCapabilities {
        init_apis().2.clone()
    }

    pub fn probe_mediacodec_ndk_with_decoders() -> MediaCodecNdkCapabilities {
        let (media_api, _, base_caps) = init_apis();
        let mut caps = base_caps.clone();
        caps.probed_decoders = PROBED_DECODERS
            .get_or_init(|| {
                let mut found = Vec::new();
                if let Some(api) = media_api.as_ref() {
                    unsafe {
                        for mime in ["video/avc", "video/hevc", "video/av01"] {
                            if let Ok(c_mime) = CString::new(mime) {
                                let codec = (api.create_decoder_by_type)(c_mime.as_ptr());
                                if !codec.is_null() {
                                    found.push(mime.to_string());
                                    let _ = (api.delete)(codec);
                                }
                            }
                        }
                    }
                }
                found
            })
            .clone();
        caps
    }

    pub struct NativeWindowHandle {
        api: &'static AndroidWindowApi,
        window: *mut ANativeWindow,
    }

    unsafe impl Send for NativeWindowHandle {}

    impl NativeWindowHandle {
        /// Acquires an `ANativeWindow*` from a JNI `JNIEnv*` and `jobject` Surface.
        pub unsafe fn from_surface(
            jni_env: *mut c_void,
            surface: *mut c_void,
        ) -> Result<Self, String> {
            if jni_env.is_null() || surface.is_null() {
                return Err("ANativeWindow_fromSurface requires non-null JNIEnv and Surface".into());
            }
            let Some(api) = init_apis().1.as_ref() else {
                return Err("libandroid.so ANativeWindow symbols unavailable".into());
            };
            let window = (api.from_surface)(jni_env, surface);
            if window.is_null() {
                return Err("ANativeWindow_fromSurface returned null".into());
            }
            Ok(Self { api, window })
        }

        pub fn width(&self) -> i32 {
            unsafe { (self.api.get_width)(self.window) }
        }

        pub fn height(&self) -> i32 {
            unsafe { (self.api.get_height)(self.window) }
        }

        pub fn as_ptr(&self) -> *mut ANativeWindow {
            self.window
        }
    }

    impl Drop for NativeWindowHandle {
        fn drop(&mut self) {
            if !self.window.is_null() {
                unsafe { (self.api.release)(self.window) };
                self.window = ptr::null_mut();
            }
        }
    }

    struct NdkCodecInner {
        codec: *mut AMediaCodec,
        window: Option<NativeWindowHandle>,
        started: bool,
    }

    // Ownership of `AMediaCodec*` and `ANativeWindow*` moves exclusively inside `Mutex<NdkCodecInner>`,
    // so all NDK codec calls are strictly serialized on one thread at a time (no concurrent access).
    unsafe impl Send for NdkCodecInner {}

    pub struct NdkVideoDecoder {
        api: &'static MediaNdkApi,
        inner: Mutex<NdkCodecInner>,
        wake: Condvar,
    }

    impl NdkVideoDecoder {
        pub fn new(
            mime: &str,
            width: i32,
            height: i32,
            window: Option<NativeWindowHandle>,
        ) -> Result<Self, String> {
            if width <= 0 || height <= 0 {
                return Err(format!("invalid video dimensions: {width}x{height}"));
            }
            let Some(api) = init_apis().0.as_ref() else {
                return Err("libmediandk.so AMediaCodec symbols unavailable".into());
            };
            let c_mime = CString::new(mime).map_err(|_| "invalid mime string".to_string())?;
            unsafe {
                let codec = (api.create_decoder_by_type)(c_mime.as_ptr());
                if codec.is_null() {
                    return Err(format!("AMediaCodec_createDecoderByType({mime}) failed"));
                }

                let fmt = (api.format_new)();
                if fmt.is_null() {
                    let _ = (api.delete)(codec);
                    return Err("AMediaFormat_new failed".into());
                }

                (api.format_set_string)(fmt, b"mime\0".as_ptr() as *const c_char, c_mime.as_ptr());
                let max_w = width.max(3840);
                let max_h = height.max(2160);
                (api.format_set_int32)(fmt, b"width\0".as_ptr() as *const c_char, width as c_int);
                (api.format_set_int32)(fmt, b"height\0".as_ptr() as *const c_char, height as c_int);
                (api.format_set_int32)(fmt, b"max-width\0".as_ptr() as *const c_char, max_w as c_int);
                (api.format_set_int32)(fmt, b"max-height\0".as_ptr() as *const c_char, max_h as c_int);
                // Real-time low-latency hardware decode tuning (Android 11+ & Qualcomm/MTK/Exynos VPU)
                (api.format_set_int32)(fmt, b"low-latency\0".as_ptr() as *const c_char, 1);
                (api.format_set_int32)(fmt, b"priority\0".as_ptr() as *const c_char, 0);
                (api.format_set_int32)(fmt, b"operating-rate\0".as_ptr() as *const c_char, 120);
                let max_input = (max_w.saturating_mul(max_h)).max(4 * 1024 * 1024);
                (api.format_set_int32)(fmt, b"max-input-size\0".as_ptr() as *const c_char, max_input);

                let win_ptr = window
                    .as_ref()
                    .map(|w| w.as_ptr())
                    .unwrap_or(ptr::null_mut());
                let mut cfg_rc = (api.configure)(codec, fmt, win_ptr, ptr::null_mut(), 0);
                let _ = (api.format_delete)(fmt);
                if cfg_rc != MEDIA_OK {
                    // Fallback without low-latency / operating-rate for older vendor codecs
                    let fmt_fb = (api.format_new)();
                    if !fmt_fb.is_null() {
                        (api.format_set_string)(fmt_fb, b"mime\0".as_ptr() as *const c_char, c_mime.as_ptr());
                        (api.format_set_int32)(fmt_fb, b"width\0".as_ptr() as *const c_char, width as c_int);
                        (api.format_set_int32)(fmt_fb, b"height\0".as_ptr() as *const c_char, height as c_int);
                        cfg_rc = (api.configure)(codec, fmt_fb, win_ptr, ptr::null_mut(), 0);
                        let _ = (api.format_delete)(fmt_fb);
                    }
                }
                if cfg_rc != MEDIA_OK {
                    let _ = (api.delete)(codec);
                    return Err(format!("AMediaCodec_configure failed: {cfg_rc}"));
                }

                Ok(Self {
                    api,
                    inner: Mutex::new(NdkCodecInner {
                        codec,
                        window,
                        started: false,
                    }),
                    wake: Condvar::new(),
                })
            }
        }

        pub fn start(&mut self) -> Result<(), String> {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let rc = unsafe { (self.api.start)(guard.codec) };
            if rc != MEDIA_OK {
                return Err(format!("AMediaCodec_start failed: {rc}"));
            }
            guard.started = true;
            Ok(())
        }

        pub fn flush(&mut self) -> Result<(), String> {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let rc = unsafe { (self.api.flush)(guard.codec) };
            if rc != MEDIA_OK {
                return Err(format!("AMediaCodec_flush failed: {rc}"));
            }
            Ok(())
        }

        pub fn set_output_surface(&self, window: NativeWindowHandle) -> Result<(), String> {
            let Some(set_fn) = self.api.set_output_surface else {
                return Err("AMediaCodec_setOutputSurface symbol unavailable".into());
            };
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let rc = unsafe { set_fn(guard.codec, window.as_ptr()) };
            if rc != MEDIA_OK {
                return Err(format!("AMediaCodec_setOutputSurface failed: {rc}"));
            }
            guard.window = Some(window);
            self.wake.notify_all();
            Ok(())
        }

        pub fn queue_nalu(
            &self,
            data: &[u8],
            pts_us: u64,
            flags: u32,
            timeout_us: i64,
        ) -> Result<bool, String> {
            let deadline = Instant::now() + Duration::from_micros(timeout_us.max(0) as u64);
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                unsafe {
                    // Always poll non-blocking under the mutex so output drain is never starved.
                    let idx = (self.api.dequeue_input_buffer)(guard.codec, 0);
                    if idx >= 0 {
                        let mut cap = 0usize;
                        let buf =
                            (self.api.get_input_buffer)(guard.codec, idx as usize, &mut cap);
                        if buf.is_null() || data.len() > cap {
                            let _ = (self.api.queue_input_buffer)(
                                guard.codec,
                                idx as usize,
                                0,
                                0,
                                pts_us,
                                0,
                            );
                            return Err(format!(
                                "input buffer too small: need {}, cap {}",
                                data.len(),
                                cap
                            ));
                        }
                        ptr::copy_nonoverlapping(data.as_ptr(), buf, data.len());
                        let rc = (self.api.queue_input_buffer)(
                            guard.codec,
                            idx as usize,
                            0,
                            data.len(),
                            pts_us,
                            flags,
                        );
                        if rc != MEDIA_OK {
                            return Err(format!("AMediaCodec_queueInputBuffer failed: {rc}"));
                        }
                        self.wake.notify_all();
                        return Ok(true);
                    }
                }
                let now = Instant::now();
                if now >= deadline {
                    return Ok(false);
                }
                let wait = deadline.saturating_duration_since(now).min(Duration::from_millis(1));
                let (next_guard, _) = self
                    .wake
                    .wait_timeout(guard, wait)
                    .unwrap_or_else(|e| e.into_inner());
                guard = next_guard;
            }
        }

        pub fn drain_output(&self, render: bool, timeout_us: i64) -> usize {
            let mut count = 0usize;
            let mut info = AMediaCodecBufferInfo::default();
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut waited = false;
            loop {
                let idx =
                    unsafe { (self.api.dequeue_output_buffer)(guard.codec, &mut info, 0) };
                if idx == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED
                    || idx == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED
                {
                    continue;
                }
                if idx >= 0 {
                    unsafe {
                        let _ = (self.api.release_output_buffer)(guard.codec, idx as usize, render);
                    }
                    count += 1;
                    continue;
                }
                if count == 0 && !waited && timeout_us > 0 {
                    waited = true;
                    let wait = Duration::from_micros((timeout_us as u64).min(4_000));
                    let (next_guard, _) = self
                        .wake
                        .wait_timeout(guard, wait)
                        .unwrap_or_else(|e| e.into_inner());
                    guard = next_guard;
                    continue;
                }
                break;
            }
            if count > 0 {
                self.wake.notify_all();
            }
            count
        }
    }

    impl Drop for NdkVideoDecoder {
        fn drop(&mut self) {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if !guard.codec.is_null() {
                unsafe {
                    if guard.started {
                        let _ = (self.api.stop)(guard.codec);
                    }
                    let _ = (self.api.delete)(guard.codec);
                }
                guard.codec = ptr::null_mut();
            }
            guard.window = None;
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use super::*;

    pub fn probe_mediacodec_ndk() -> MediaCodecNdkCapabilities {
        MediaCodecNdkCapabilities {
            mediandk_available: false,
            android_window_available: false,
            mediandk_symbols_loaded: 0,
            mediandk_symbols_total: 15,
            window_symbols_loaded: 0,
            window_symbols_total: 4,
            probed_decoders: Vec::new(),
            error: Some("AMediaCodec NDK is only available on Android".into()),
        }
    }
    pub fn probe_mediacodec_ndk_with_decoders() -> MediaCodecNdkCapabilities {
        probe_mediacodec_ndk()
    }
}

pub use imp::{probe_mediacodec_ndk, probe_mediacodec_ndk_with_decoders};
#[cfg(unix)]
pub use imp::{AMediaCodecBufferInfo, NativeWindowHandle, NdkVideoDecoder};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alternating_enqueue_success_and_failure_keeps_backoff() {
        let t0 = Instant::now();
        let mut backoff = NdkKeyframeBackoff::with_intervals(
            0,
            Duration::from_millis(200),
            Duration::from_millis(1_600),
        );

        // First failure triggers an immediate IDR request.
        assert!(backoff.on_queue_result(false, true, 0, t0));
        assert_eq!(backoff.current_interval(), Duration::from_millis(200));

        // A transient Ok(true) enqueue with no decoded output must NOT clear backoff.
        assert!(!backoff.on_queue_result(true, true, 0, t0 + Duration::from_millis(20)));
        assert_eq!(backoff.current_interval(), Duration::from_millis(200));

        // Subsequent failure within the backoff window is suppressed.
        assert!(!backoff.on_queue_result(false, true, 0, t0 + Duration::from_millis(100)));

        // Once the backoff interval elapses, the next failure requests IDR and doubles backoff.
        assert!(backoff.on_queue_result(false, true, 0, t0 + Duration::from_millis(250)));
        assert_eq!(backoff.current_interval(), Duration::from_millis(400));

        // Another alternating Ok(true) still does not reset the 400ms backoff.
        assert!(!backoff.on_queue_result(true, true, 0, t0 + Duration::from_millis(300)));
        assert!(!backoff.on_queue_result(false, true, 0, t0 + Duration::from_millis(550)));
        assert!(backoff.on_queue_result(false, true, 0, t0 + Duration::from_millis(660)));
    }

    #[test]
    fn config_packet_enqueue_without_output_does_not_reset_backoff() {
        let t0 = Instant::now();
        let mut backoff = NdkKeyframeBackoff::with_intervals(
            10,
            Duration::from_millis(250),
            Duration::from_millis(2_000),
        );

        // Initial enqueue failure triggers IDR request.
        assert!(backoff.on_queue_result(false, true, 10, t0));
        assert_eq!(backoff.current_interval(), Duration::from_millis(250));

        // SPS/PPS/VPS config packets (is_video_frame=false) succeed on input queue,
        // but decoded output frame count stays at 10.
        assert!(!backoff.on_queue_result(true, false, 10, t0 + Duration::from_millis(10)));
        assert!(!backoff.on_queue_result(true, false, 10, t0 + Duration::from_millis(20)));
        assert_eq!(backoff.current_interval(), Duration::from_millis(250));

        // Failure right after config packets is still throttled by backoff.
        assert!(!backoff.on_queue_result(false, true, 10, t0 + Duration::from_millis(120)));
    }

    #[test]
    fn output_frame_advance_resets_backoff() {
        let t0 = Instant::now();
        let mut backoff = NdkKeyframeBackoff::with_intervals(
            5,
            Duration::from_millis(250),
            Duration::from_millis(2_000),
        );

        assert!(backoff.on_queue_result(false, true, 5, t0));
        assert!(backoff.on_queue_result(false, true, 5, t0 + Duration::from_millis(300)));
        assert_eq!(backoff.current_interval(), Duration::from_millis(500));

        // Decoder produces a new output frame (5 -> 6): backoff resets cleanly.
        assert!(!backoff.on_queue_result(true, true, 6, t0 + Duration::from_millis(350)));
        assert_eq!(backoff.current_interval(), Duration::ZERO);

        // Next failure after real decoded output can immediately request an IDR again.
        assert!(backoff.on_queue_result(false, true, 6, t0 + Duration::from_millis(360)));
        assert_eq!(backoff.current_interval(), Duration::from_millis(250));
    }
}
