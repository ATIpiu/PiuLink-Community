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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NdkHdrConfig {
    pub enabled: bool,
    /// 25-byte CTA-861.3 Dynamic Range and Mastering InfoFrame (`type=0` + 12 little-endian u16s).
    pub static_info: Option<[u8; 25]>,
}

impl NdkHdrConfig {
    pub fn from_control_event(enabled: bool, metadata_le_bytes: Option<&[u8]>) -> Self {
        if !enabled {
            return Self {
                enabled: false,
                static_info: None,
            };
        }
        let static_info = metadata_le_bytes.and_then(|bytes| {
            if bytes.len() < 24 || bytes[..24].iter().all(|&b| b == 0) {
                return None;
            }
            let mut buf = [0u8; 25];
            buf[0] = 0; // CTA-861.3 Static Metadata Type 1
            buf[1..25].copy_from_slice(&bytes[..24]);
            Some(buf)
        });
        Self {
            enabled: true,
            static_info,
        }
    }
}

/// Computes effective video output dimensions from `AMediaFormat` width/height and optional crop rect.
pub fn compute_output_dimensions(
    width: i32,
    height: i32,
    crop: Option<(i32, i32, i32, i32)>,
) -> Option<(i32, i32)> {
    let (mut w, mut h) = (width, height);
    if let Some((left, top, right, bottom)) = crop {
        let cw = right.saturating_sub(left).saturating_add(1);
        let ch = bottom.saturating_sub(top).saturating_add(1);
        if cw > 0 && ch > 0 {
            w = cw;
            h = ch;
        }
    }
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        None
    }
}

/// Bounded recovery state machine (`flush` -> `reconfigure` -> `recreate`) for NDK `AMediaCodec`.
#[derive(Debug, Clone)]
pub struct NdkRecoveryLadder {
    last_output_frames: u64,
    last_progress_at: Instant,
    stage: u8,
    episode_recoveries: u8,
    consecutive_timeouts: u32,
    frames_since_progress: u32,
    last_recovery_at: Option<Instant>,
}

impl NdkRecoveryLadder {
    pub const MAX_EPISODE_RECOVERIES: u8 = 6;
    pub const RECOVERY_COOLDOWN: Duration = Duration::from_millis(350);
    pub const SILENT_STALL_THRESHOLD: Duration = Duration::from_millis(2_500);

    pub fn new(initial_output_frames: u64, now: Instant) -> Self {
        Self {
            last_output_frames: initial_output_frames,
            last_progress_at: now,
            stage: 0,
            episode_recoveries: 0,
            consecutive_timeouts: 0,
            frames_since_progress: 0,
            last_recovery_at: None,
        }
    }

    pub fn observe_progress(&mut self, current_output_frames: u64, now: Instant) {
        if current_output_frames > self.last_output_frames {
            self.last_output_frames = current_output_frames;
            self.last_progress_at = now;
            self.stage = 0;
            self.episode_recoveries = 0;
            self.consecutive_timeouts = 0;
            self.frames_since_progress = 0;
            self.last_recovery_at = None;
        }
    }

    pub fn next_stage_for_codec_error(&mut self, now: Instant) -> Option<u8> {
        if self.episode_recoveries >= Self::MAX_EPISODE_RECOVERIES {
            return None;
        }
        if let Some(prev) = self.last_recovery_at {
            if now.saturating_duration_since(prev) < Duration::from_millis(80) {
                return None;
            }
        }
        self.stage = (self.stage + 1).min(3);
        self.episode_recoveries += 1;
        self.consecutive_timeouts = 0;
        self.frames_since_progress = 0;
        self.last_recovery_at = Some(now);
        Some(self.stage)
    }

    pub fn on_enqueue_timeout(&mut self, awaiting_sync: bool, now: Instant) -> Option<u8> {
        if awaiting_sync || self.episode_recoveries >= Self::MAX_EPISODE_RECOVERIES {
            return None;
        }
        self.consecutive_timeouts = self.consecutive_timeouts.saturating_add(1);
        if self.consecutive_timeouts < 8 {
            return None;
        }
        if now.saturating_duration_since(self.last_progress_at) < Duration::from_millis(600) {
            return None;
        }
        if let Some(prev) = self.last_recovery_at {
            if now.saturating_duration_since(prev) < Self::RECOVERY_COOLDOWN {
                return None;
            }
        }
        self.stage = (self.stage + 1).min(3);
        self.episode_recoveries += 1;
        self.consecutive_timeouts = 0;
        self.frames_since_progress = 0;
        self.last_recovery_at = Some(now);
        Some(self.stage)
    }

    pub fn on_video_frame_queued(&mut self, now: Instant) -> Option<u8> {
        self.consecutive_timeouts = 0;
        self.frames_since_progress = self.frames_since_progress.saturating_add(1);
        if self.episode_recoveries >= Self::MAX_EPISODE_RECOVERIES
            || self.frames_since_progress < 20
            || now.saturating_duration_since(self.last_progress_at) < Self::SILENT_STALL_THRESHOLD
        {
            return None;
        }
        if let Some(prev) = self.last_recovery_at {
            if now.saturating_duration_since(prev) < Self::SILENT_STALL_THRESHOLD {
                return None;
            }
        }
        self.stage = (self.stage + 1).min(3);
        self.episode_recoveries += 1;
        self.frames_since_progress = 0;
        self.last_recovery_at = Some(now);
        Some(self.stage)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NdkDrainOutcome {
    pub rendered: usize,
    pub format_changed: Option<(i32, i32)>,
    pub codec_error: Option<i32>,
}

#[derive(Debug, Clone)]
pub enum NdkQueueError {
    BufferTooSmall { needed: usize, cap: usize },
    CodecError(String),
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
    type FnGetOutputFormat = unsafe extern "C" fn(*mut AMediaCodec) -> *mut AMediaFormat;
    type FnFormatNew = unsafe extern "C" fn() -> *mut AMediaFormat;
    type FnFormatDelete = unsafe extern "C" fn(*mut AMediaFormat) -> i32;
    type FnFormatSetString = unsafe extern "C" fn(*mut AMediaFormat, *const c_char, *const c_char);
    type FnFormatSetInt32 = unsafe extern "C" fn(*mut AMediaFormat, *const c_char, i32);
    type FnFormatGetInt32 =
        unsafe extern "C" fn(*mut AMediaFormat, *const c_char, *mut i32) -> bool;
    type FnFormatSetBuffer =
        unsafe extern "C" fn(*mut AMediaFormat, *const c_char, *const c_void, usize);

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
        get_output_format: Option<FnGetOutputFormat>,
        format_new: FnFormatNew,
        format_delete: FnFormatDelete,
        format_set_string: FnFormatSetString,
        format_set_int32: FnFormatSetInt32,
        format_get_int32: Option<FnFormatGetInt32>,
        format_set_buffer: Option<FnFormatSetBuffer>,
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
                        get_output_format: {
                            let mut opt_loaded = 0usize;
                            load_sym(
                                media_handle,
                                b"AMediaCodec_getOutputFormat\0",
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
                        format_get_int32: {
                            let mut opt_loaded = 0usize;
                            load_sym(
                                media_handle,
                                b"AMediaFormat_getInt32\0",
                                &mut opt_loaded,
                            )
                        },
                        format_set_buffer: {
                            let mut opt_loaded = 0usize;
                            load_sym(
                                media_handle,
                                b"AMediaFormat_setBuffer\0",
                                &mut opt_loaded,
                            )
                        },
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
        mime: String,
        width: i32,
        height: i32,
        is_10bit: bool,
        hdr: NdkHdrConfig,
        min_input_size: i32,
        allow_aggressive_low_latency: bool,
        awaiting_sync: bool,
        pending_output_error: Option<i32>,
    }

    // Ownership of `AMediaCodec*` and `ANativeWindow*` moves exclusively inside `Mutex<NdkCodecInner>`,
    // so all NDK codec calls are strictly serialized on one thread at a time (no concurrent access).
    unsafe impl Send for NdkCodecInner {}

    const COLOR_STANDARD_BT709: c_int = 1;
    const COLOR_STANDARD_BT2020: c_int = 6;
    const COLOR_TRANSFER_SDR_VIDEO: c_int = 3;
    const COLOR_TRANSFER_ST2084: c_int = 6;

    unsafe fn apply_color_and_hdr_to_format(
        api: &MediaNdkApi,
        fmt: *mut AMediaFormat,
        is_10bit: bool,
        hdr: &NdkHdrConfig,
    ) {
        if hdr.enabled {
            (api.format_set_int32)(
                fmt,
                b"color-standard\0".as_ptr() as *const c_char,
                COLOR_STANDARD_BT2020,
            );
            (api.format_set_int32)(
                fmt,
                b"color-transfer\0".as_ptr() as *const c_char,
                COLOR_TRANSFER_ST2084,
            );
            if let (Some(set_buf), Some(info)) = (api.format_set_buffer, hdr.static_info.as_ref()) {
                set_buf(
                    fmt,
                    b"hdr-static-info\0".as_ptr() as *const c_char,
                    info.as_ptr() as *const c_void,
                    info.len(),
                );
            }
        } else if !is_10bit {
            (api.format_set_int32)(
                fmt,
                b"color-standard\0".as_ptr() as *const c_char,
                COLOR_STANDARD_BT709,
            );
            (api.format_set_int32)(
                fmt,
                b"color-transfer\0".as_ptr() as *const c_char,
                COLOR_TRANSFER_SDR_VIDEO,
            );
        } else {
            // 10-bit stream running in SDR mode (e.g. after toggling HDR -> SDR on host):
            // explicitly declare SDR transfer so SurfaceFlinger exits HDR PQ tone-mapping.
            (api.format_set_int32)(
                fmt,
                b"color-standard\0".as_ptr() as *const c_char,
                COLOR_STANDARD_BT709,
            );
            (api.format_set_int32)(
                fmt,
                b"color-transfer\0".as_ptr() as *const c_char,
                COLOR_TRANSFER_SDR_VIDEO,
            );
        }
    }

    unsafe fn configure_codec_with_tiers(
        api: &MediaNdkApi,
        codec: *mut AMediaCodec,
        c_mime: &CStr,
        width: i32,
        height: i32,
        is_10bit: bool,
        hdr: &NdkHdrConfig,
        min_input_size: i32,
        allow_aggressive_low_latency: bool,
        win_ptr: *mut ANativeWindow,
    ) -> i32 {
        // Tier list: (max_w, max_h, include_low_latency, include_max_dims, include_color_hdr)
        // Tier 1 reserves 3840x3840 so portrait Super Screens (e.g. 1440x2560, 1600x2560, 2160x3840)
        // hot-switch seamlessly from a 1080p landscape launch without exceeding max-height.
        let tiers: [(i32, i32, bool, bool, bool); 5] = [
            (
                width.max(3840),
                height.max(3840),
                allow_aggressive_low_latency,
                true,
                true,
            ),
            (width.max(3840), height.max(2560), false, true, true),
            (width.max(3840), height.max(2160), false, true, true),
            (width, height, false, false, true),
            (width, height, false, false, false),
        ];

        let mut last_rc = -1;
        for (idx, &(max_w, max_h, low_lat, max_dims, with_color)) in tiers.iter().enumerate() {
            if idx == 0 && !allow_aggressive_low_latency {
                // Still try 3840x3840 adaptive dimensions without aggressive operating-rate.
            }
            let fmt = (api.format_new)();
            if fmt.is_null() {
                continue;
            }
            (api.format_set_string)(fmt, b"mime\0".as_ptr() as *const c_char, c_mime.as_ptr());
            (api.format_set_int32)(fmt, b"width\0".as_ptr() as *const c_char, width as c_int);
            (api.format_set_int32)(fmt, b"height\0".as_ptr() as *const c_char, height as c_int);
            if max_dims {
                (api.format_set_int32)(
                    fmt,
                    b"max-width\0".as_ptr() as *const c_char,
                    max_w as c_int,
                );
                (api.format_set_int32)(
                    fmt,
                    b"max-height\0".as_ptr() as *const c_char,
                    max_h as c_int,
                );
            }
            if low_lat {
                (api.format_set_int32)(fmt, b"low-latency\0".as_ptr() as *const c_char, 1);
                (api.format_set_int32)(fmt, b"priority\0".as_ptr() as *const c_char, 0);
                (api.format_set_int32)(fmt, b"operating-rate\0".as_ptr() as *const c_char, 120);
            }
            if max_dims || min_input_size > 0 {
                let max_input = max_w
                    .saturating_mul(max_h)
                    .max(min_input_size)
                    .max(4 * 1024 * 1024);
                (api.format_set_int32)(
                    fmt,
                    b"max-input-size\0".as_ptr() as *const c_char,
                    max_input,
                );
            }
            if with_color {
                apply_color_and_hdr_to_format(api, fmt, is_10bit, hdr);
            }
            last_rc = (api.configure)(codec, fmt, win_ptr, ptr::null_mut(), 0);
            let _ = (api.format_delete)(fmt);
            if last_rc == MEDIA_OK {
                return MEDIA_OK;
            }
        }
        last_rc
    }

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
            Self::new_with_options(mime, width, height, false, NdkHdrConfig::default(), window)
        }

        pub fn new_with_options(
            mime: &str,
            width: i32,
            height: i32,
            is_10bit: bool,
            hdr: NdkHdrConfig,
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

                let win_ptr = window
                    .as_ref()
                    .map(|w| w.as_ptr())
                    .unwrap_or(ptr::null_mut());
                let cfg_rc = configure_codec_with_tiers(
                    api, codec, &c_mime, width, height, is_10bit, &hdr, 0, true, win_ptr,
                );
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
                        mime: mime.to_string(),
                        width,
                        height,
                        is_10bit,
                        hdr,
                        min_input_size: 0,
                        allow_aggressive_low_latency: true,
                        awaiting_sync: false,
                        pending_output_error: None,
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

        pub fn flush(&self) -> Result<(), String> {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.codec.is_null() || !guard.started {
                return Err("AMediaCodec_flush called on inactive codec".into());
            }
            let rc = unsafe { (self.api.flush)(guard.codec) };
            if rc != MEDIA_OK {
                return Err(format!("AMediaCodec_flush failed: {rc}"));
            }
            guard.pending_output_error = None;
            guard.awaiting_sync = true;
            self.wake.notify_all();
            Ok(())
        }

        pub fn is_awaiting_sync(&self) -> bool {
            self.inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .awaiting_sync
        }

        unsafe fn reconfigure_or_recreate_locked(
            &self,
            guard: &mut NdkCodecInner,
            force_recreate: bool,
        ) -> Result<(), String> {
            let c_mime =
                CString::new(guard.mime.as_str()).map_err(|_| "invalid mime string".to_string())?;
            let win_ptr = guard
                .window
                .as_ref()
                .map(|w| w.as_ptr())
                .unwrap_or(ptr::null_mut());

            if !guard.codec.is_null() && guard.started {
                let _ = (self.api.stop)(guard.codec);
                guard.started = false;
            }

            if !force_recreate && !guard.codec.is_null() {
                let rc = configure_codec_with_tiers(
                    self.api,
                    guard.codec,
                    &c_mime,
                    guard.width,
                    guard.height,
                    guard.is_10bit,
                    &guard.hdr,
                    guard.min_input_size,
                    guard.allow_aggressive_low_latency,
                    win_ptr,
                );
                if rc == MEDIA_OK && (self.api.start)(guard.codec) == MEDIA_OK {
                    guard.started = true;
                    guard.pending_output_error = None;
                    guard.awaiting_sync = true;
                    return Ok(());
                }
            }

            if !guard.codec.is_null() {
                let _ = (self.api.delete)(guard.codec);
                guard.codec = ptr::null_mut();
            }

            let new_codec = (self.api.create_decoder_by_type)(c_mime.as_ptr());
            if new_codec.is_null() {
                return Err(format!(
                    "AMediaCodec_createDecoderByType({}) failed during recreate",
                    guard.mime
                ));
            }
            let cfg_rc = configure_codec_with_tiers(
                self.api,
                new_codec,
                &c_mime,
                guard.width,
                guard.height,
                guard.is_10bit,
                &guard.hdr,
                guard.min_input_size,
                guard.allow_aggressive_low_latency,
                win_ptr,
            );
            if cfg_rc != MEDIA_OK {
                let _ = (self.api.delete)(new_codec);
                return Err(format!("AMediaCodec_configure failed during recreate: {cfg_rc}"));
            }
            let start_rc = (self.api.start)(new_codec);
            if start_rc != MEDIA_OK {
                let _ = (self.api.delete)(new_codec);
                return Err(format!("AMediaCodec_start failed during recreate: {start_rc}"));
            }
            guard.codec = new_codec;
            guard.started = true;
            guard.pending_output_error = None;
            guard.awaiting_sync = true;
            Ok(())
        }

        /// Updates HDR/SDR transfer characteristics & CTA-861.3 static metadata at runtime.
        /// Returns `Ok(true)` if the decoder was reconfigured/restarted and needs a new IDR/CSD.
        pub fn set_hdr_mode(&self, hdr: NdkHdrConfig) -> Result<bool, String> {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if guard.hdr == hdr {
                return Ok(false);
            }
            guard.hdr = hdr;
            unsafe {
                self.reconfigure_or_recreate_locked(&mut guard, false)?;
            }
            self.wake.notify_all();
            Ok(true)
        }

        /// Escalating runtime error/stall/oversized-buffer recovery (`1=flush`, `2=reconfigure`, `3=recreate`).
        pub fn recover(&self, stage: u8, min_required_input: usize) -> Result<(), String> {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.pending_output_error = None;
            if min_required_input > 0 {
                let expanded = min_required_input
                    .saturating_mul(2)
                    .max(8 * 1024 * 1024)
                    .min(64 * 1024 * 1024) as i32;
                guard.min_input_size = guard.min_input_size.max(expanded);
            }
            if stage == 1 && min_required_input == 0 && !guard.codec.is_null() && guard.started {
                let rc = unsafe { (self.api.flush)(guard.codec) };
                if rc == MEDIA_OK {
                    guard.awaiting_sync = true;
                    self.wake.notify_all();
                    return Ok(());
                }
            }
            if stage >= 3 {
                guard.allow_aggressive_low_latency = false;
            }
            unsafe {
                self.reconfigure_or_recreate_locked(&mut guard, stage >= 3)?;
            }
            self.wake.notify_all();
            Ok(())
        }

        pub fn set_output_surface(&self, window: NativeWindowHandle) -> Result<(), String> {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let switched = !guard.codec.is_null() && self.api.set_output_surface.is_some_and(|set| {
                unsafe { set(guard.codec, window.as_ptr()) == MEDIA_OK }
            });
            // Keep both native window references alive through the codec shutdown.
            // Recreate under the existing decoder lock so no queue or drain can
            // race a second codec for the same Surface producer.
            let _old_window = guard.window.replace(window);
            if !switched {
                unsafe { self.reconfigure_or_recreate_locked(&mut guard, true)?; }
            }
            self.wake.notify_all();
            Ok(())
        }

        pub fn queue_nalu(
            &self,
            data: &[u8],
            pts_us: u64,
            flags: u32,
            timeout_us: i64,
        ) -> Result<bool, NdkQueueError> {
            let deadline = Instant::now() + Duration::from_micros(timeout_us.max(0) as u64);
            let is_sync_or_config = (flags & 3) != 0;
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(out_err) = guard.pending_output_error.take() {
                    return Err(NdkQueueError::CodecError(format!(
                        "AMediaCodec output error: {out_err}"
                    )));
                }
                if guard.codec.is_null() || !guard.started {
                    return Err(NdkQueueError::CodecError(
                        "AMediaCodec not in started state".into(),
                    ));
                }
                if guard.awaiting_sync {
                    if is_sync_or_config {
                        guard.awaiting_sync = false;
                    } else {
                        return Ok(false);
                    }
                }
                unsafe {
                    // Always poll non-blocking under the mutex so output drain is never starved.
                    let idx = (self.api.dequeue_input_buffer)(guard.codec, 0);
                    if idx >= 0 {
                        let mut cap = 0usize;
                        let buf =
                            (self.api.get_input_buffer)(guard.codec, idx as usize, &mut cap);
                        if buf.is_null() {
                            let _ = (self.api.queue_input_buffer)(
                                guard.codec,
                                idx as usize,
                                0,
                                0,
                                pts_us,
                                0,
                            );
                            return Err(NdkQueueError::CodecError(
                                "AMediaCodec_getInputBuffer returned null".into(),
                            ));
                        }
                        if data.len() > cap {
                            let _ = (self.api.queue_input_buffer)(
                                guard.codec,
                                idx as usize,
                                0,
                                0,
                                pts_us,
                                0,
                            );
                            return Err(NdkQueueError::BufferTooSmall {
                                needed: data.len(),
                                cap,
                            });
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
                            return Err(NdkQueueError::CodecError(format!(
                                "AMediaCodec_queueInputBuffer failed: {rc}"
                            )));
                        }
                        self.wake.notify_all();
                        return Ok(true);
                    } else if idx < -1 {
                        return Err(NdkQueueError::CodecError(format!(
                            "AMediaCodec_dequeueInputBuffer error: {idx}"
                        )));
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

        unsafe fn read_output_format_dimensions(&self, codec: *mut AMediaCodec) -> Option<(i32, i32)> {
            let get_fmt = self.api.get_output_format?;
            let get_i32 = self.api.format_get_int32?;
            let fmt = get_fmt(codec);
            if fmt.is_null() {
                return None;
            }
            let mut w = 0i32;
            let mut h = 0i32;
            let has_w = get_i32(fmt, b"width\0".as_ptr() as *const c_char, &mut w);
            let has_h = get_i32(fmt, b"height\0".as_ptr() as *const c_char, &mut h);
            let (mut cl, mut ct, mut cr, mut cb) = (0i32, 0i32, 0i32, 0i32);
            let crop = if get_i32(fmt, b"crop-left\0".as_ptr() as *const c_char, &mut cl)
                && get_i32(fmt, b"crop-top\0".as_ptr() as *const c_char, &mut ct)
                && get_i32(fmt, b"crop-right\0".as_ptr() as *const c_char, &mut cr)
                && get_i32(fmt, b"crop-bottom\0".as_ptr() as *const c_char, &mut cb)
            {
                Some((cl, ct, cr, cb))
            } else {
                None
            };
            let _ = (self.api.format_delete)(fmt);
            if has_w && has_h {
                compute_output_dimensions(w, h, crop)
            } else {
                None
            }
        }

        pub fn drain_output(&self, render: bool, timeout_us: i64) -> NdkDrainOutcome {
            let mut outcome = NdkDrainOutcome::default();
            let mut info = AMediaCodecBufferInfo::default();
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let mut waited = false;
            loop {
                if guard.codec.is_null() || !guard.started {
                    break;
                }
                let idx =
                    unsafe { (self.api.dequeue_output_buffer)(guard.codec, &mut info, 0) };
                if idx == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED {
                    if let Some((w, h)) = unsafe { self.read_output_format_dimensions(guard.codec) }
                    {
                        guard.width = w;
                        guard.height = h;
                        outcome.format_changed = Some((w, h));
                    }
                    continue;
                }
                if idx == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED {
                    continue;
                }
                if idx >= 0 {
                    let rc = unsafe {
                        (self.api.release_output_buffer)(guard.codec, idx as usize, render)
                    };
                    if rc != MEDIA_OK {
                        guard.pending_output_error = Some(rc);
                        outcome.codec_error = Some(rc);
                        break;
                    }
                    outcome.rendered += 1;
                    continue;
                }
                if idx < -3 {
                    let err = idx as i32;
                    guard.pending_output_error = Some(err);
                    outcome.codec_error = Some(err);
                    self.wake.notify_all();
                    break;
                }
                if outcome.rendered == 0 && !waited && timeout_us > 0 {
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
            if outcome.rendered > 0 {
                self.wake.notify_all();
            }
            outcome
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

    #[test]
    fn hdr_config_builds_cta861_static_info_and_handles_sdr_transition() {
        let mut raw = [0u8; 26];
        for (i, b) in raw[..24].iter_mut().enumerate() {
            *b = (i as u8) + 1;
        }
        let hdr = NdkHdrConfig::from_control_event(true, Some(&raw));
        assert!(hdr.enabled);
        let info = hdr.static_info.expect("expected 25-byte CTA-861.3 buffer");
        assert_eq!(info[0], 0);
        assert_eq!(&info[1..25], &raw[..24]);

        let sdr = NdkHdrConfig::from_control_event(false, Some(&raw));
        assert!(!sdr.enabled);
        assert!(sdr.static_info.is_none());
    }

    #[test]
    fn output_dimensions_prefer_valid_crop_rectangle() {
        assert_eq!(
            compute_output_dimensions(1920, 1088, Some((0, 0, 1919, 1079))),
            Some((1920, 1080))
        );
        assert_eq!(
            compute_output_dimensions(1440, 2560, None),
            Some((1440, 2560))
        );
        assert_eq!(compute_output_dimensions(0, 1080, None), None);
    }

    #[test]
    fn recovery_ladder_escalates_flush_reconfigure_recreate_and_resets_on_progress() {
        let t0 = Instant::now();
        let mut ladder = NdkRecoveryLadder::new(10, t0);
        assert_eq!(
            ladder.next_stage_for_codec_error(t0 + Duration::from_millis(100)),
            Some(1)
        );
        assert_eq!(
            ladder.next_stage_for_codec_error(t0 + Duration::from_millis(200)),
            Some(2)
        );
        assert_eq!(
            ladder.next_stage_for_codec_error(t0 + Duration::from_millis(300)),
            Some(3)
        );
        ladder.observe_progress(11, t0 + Duration::from_millis(350));
        assert_eq!(
            ladder.next_stage_for_codec_error(t0 + Duration::from_millis(500)),
            Some(1)
        );
    }
}
