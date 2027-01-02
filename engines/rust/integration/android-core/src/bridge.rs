use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use jni::{
    objects::{GlobalRef, JByteArray, JClass, JFieldID, JMethodID, JShortArray, JStaticMethodID, JValue},
    signature::{Primitive, ReturnType},
    sys::{jboolean, jchar, jint, jlong, jshort, jvalue, JNI_TRUE},
    JNIEnv, JavaVM,
};
use piulink_client_engine::platform::{
    register_platform_bridge, AudioSink, ClientPlatformBridge, VideoSink,
};

use crate::aaudio::{self, AAudioSink};
use crate::mediacodec_ndk::NdkHdrConfig;
#[cfg(unix)]
use crate::mediacodec_ndk::{
    NativeWindowHandle, NdkKeyframeBackoff, NdkQueueError, NdkRecoveryLadder, NdkVideoDecoder,
};

#[derive(Clone, Copy)]
struct ActiveAudioParams {
    audio_config: i32,
    sample_rate: i32,
    samples_per_frame: i32,
    channel_count: i32,
}

struct SharedAAudioSink(Arc<Mutex<Option<AAudioSink>>>);

impl AudioSink for SharedAAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        if let Ok(mut guard) = self.0.lock() {
            if let Some(sink) = guard.as_mut() {
                sink.play_sample(pcm);
            }
        }
    }
}

const NDK_IDR_BACKOFF_BASE_MS: u64 = 500;
const NDK_IDR_BACKOFF_MAX_MS: u64 = 2_000;

#[allow(dead_code)]
struct IdrBackoff {
    last_request: Option<std::time::Instant>,
    consecutive_errors: u32,
}

#[allow(dead_code)]
impl IdrBackoff {
    fn new() -> Self {
        Self {
            last_request: None,
            consecutive_errors: 0,
        }
    }

    fn reset(&mut self) {
        self.consecutive_errors = 0;
        self.last_request = None;
    }

    fn should_request(&mut self, now: std::time::Instant) -> bool {
        let shift = self.consecutive_errors.min(2);
        let cooldown = std::time::Duration::from_millis(
            (NDK_IDR_BACKOFF_BASE_MS << shift).min(NDK_IDR_BACKOFF_MAX_MS),
        );
        let allowed = match self.last_request {
            None => true,
            Some(prev) => now.saturating_duration_since(prev) >= cooldown,
        };
        if allowed {
            self.last_request = Some(now);
            self.consecutive_errors = self.consecutive_errors.saturating_add(1);
        }
        allowed
    }
}

#[cfg(unix)]
#[derive(Clone, Copy)]
struct NdkDecoderConfig {
    video_format: i32,
    width: i32,
    height: i32,
}

#[cfg(unix)]
fn is_10bit_video_format(video_format: i32) -> bool {
    (video_format & 0x2200) != 0
}

#[cfg(unix)]
struct SharedNdkVideoSink {
    start_instant: std::time::Instant,
    keyframe_backoff: NdkKeyframeBackoff,
    recovery_ladder: NdkRecoveryLadder,
}

#[cfg(unix)]
impl VideoSink for SharedNdkVideoSink {
    fn submit_decode_unit(
        &mut self,
        data: &[u8],
        unit_type: i32,
        _frame_number: i32,
        frame_type: i32,
        host_latency_100us: u16,
        receive_time_ms: i64,
        enqueue_time_ms: i64,
    ) -> i32 {
        if NDK_SURFACE_DETACHED.load(Ordering::Acquire) {
            return 0;
        }
        let mut forced_idr = NDK_REATTACH_NEEDS_IDR.swap(false, Ordering::AcqRel);
        let Some(decoder) = ACTIVE_NDK_VIDEO_DECODER
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|s| Arc::clone(&s.decoder)))
        else {
            return if forced_idr { -1 } else { 0 };
        };
        // Moonlight unit_type: 1=SPS, 2=PPS, 3=VPS -> AMEDIACODEC_BUFFER_FLAG_CODEC_CONFIG (2)
        // client-engine FRAME_TYPE_IDR = 1 -> AMEDIACODEC_BUFFER_FLAG_KEY_FRAME (1)
        let flags: u32 = if (1..=3).contains(&unit_type) {
            2
        } else if frame_type == 1 {
            1
        } else {
            0
        };
        let pts_us = self.start_instant.elapsed().as_micros() as u64;
        let t0 = std::time::Instant::now();
        let is_video_frame = unit_type == 0;
        let queue_ms = if enqueue_time_ms >= receive_time_ms && receive_time_ms > 0 {
            (enqueue_time_ms - receive_time_ms).min(500) as u64
        } else {
            0
        };
        if is_video_frame {
            note_ndk_host_and_queue(host_latency_100us, queue_ms);
        }
        // Dedicated `piulink-ndk-out` thread drains decoded frames asynchronously with zero
        // lock contention against this input thread.
        let now = std::time::Instant::now();
        let output_frames = get_ndk_decoded_frames();
        self.recovery_ladder.observe_progress(output_frames, now);
        let awaiting_sync_before = decoder.is_awaiting_sync();
        match decoder.queue_nalu(data, pts_us, flags, 12_000) {
            Ok(true) => {
                self.keyframe_backoff
                    .on_queue_result(true, is_video_frame, output_frames, now);
                if is_video_frame {
                    if let Some(stage) = self.recovery_ladder.on_video_frame_queued(now) {
                        eprintln!(
                            "piulink-android-core: ndk decoder silent output stall; running recovery stage={stage}"
                        );
                        let _ = decoder.recover(stage, 0);
                        forced_idr = true;
                    }
                }
                note_ndk_unit_stats(
                    data.len(),
                    is_video_frame,
                    0,
                    false,
                    t0.elapsed().as_micros() as u64,
                );
                if forced_idr { -1 } else { 0 }
            }
            Ok(false) => {
                if let Some(stage) = self
                    .recovery_ladder
                    .on_enqueue_timeout(awaiting_sync_before, now)
                {
                    eprintln!(
                        "piulink-android-core: ndk decoder input queue stalled; running recovery stage={stage}"
                    );
                    let _ = decoder.recover(stage, 0);
                    forced_idr = true;
                }
                let req_idr = self.keyframe_backoff.on_queue_result(
                    false,
                    is_video_frame,
                    output_frames,
                    now,
                );
                note_ndk_unit_stats(
                    data.len(),
                    is_video_frame,
                    0,
                    true,
                    t0.elapsed().as_micros() as u64,
                );
                if forced_idr || req_idr { -1 } else { 0 }
            }
            Err(NdkQueueError::BufferTooSmall { needed, cap }) => {
                eprintln!(
                    "piulink-android-core: ndk input buffer too small (need={needed}, cap={cap}); reconfiguring with expanded input size"
                );
                let recovered = decoder.recover(2, needed).is_ok()
                    || decoder.recover(3, needed).is_ok();
                if recovered && (flags & 3) != 0 {
                    if let Ok(true) = decoder.queue_nalu(data, pts_us, flags, 12_000) {
                        note_ndk_unit_stats(
                            data.len(),
                            is_video_frame,
                            0,
                            false,
                            t0.elapsed().as_micros() as u64,
                        );
                        return if forced_idr { -1 } else { 0 };
                    }
                }
                let _ = self
                    .keyframe_backoff
                    .on_queue_result(false, is_video_frame, output_frames, now);
                note_ndk_unit_stats(
                    data.len(),
                    is_video_frame,
                    0,
                    true,
                    t0.elapsed().as_micros() as u64,
                );
                -1
            }
            Err(NdkQueueError::CodecError(err)) => {
                if let Some(stage) = self.recovery_ladder.next_stage_for_codec_error(now) {
                    eprintln!(
                        "piulink-android-core: ndk codec error ({err}); running recovery stage={stage}"
                    );
                    if decoder.recover(stage, 0).is_err() && stage < 3 {
                        let _ = decoder.recover(3, 0);
                    }
                    forced_idr = true;
                }
                let req_idr = self.keyframe_backoff.on_queue_result(
                    false,
                    is_video_frame,
                    output_frames,
                    now,
                );
                note_ndk_unit_stats(
                    data.len(),
                    is_video_frame,
                    0,
                    true,
                    t0.elapsed().as_micros() as u64,
                );
                if forced_idr || req_idr { -1 } else { 0 }
            }
        }
    }

    fn decoded_frame_count(&self) -> Option<u64> {
        if NDK_SURFACE_DETACHED.load(Ordering::Acquire) {
            return None;
        }
        Some(get_ndk_decoded_frames())
    }
}

static AAUDIO_ENABLED: AtomicBool = AtomicBool::new(true);
static AAUDIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static AAUDIO_PARAMS: Mutex<Option<ActiveAudioParams>> = Mutex::new(None);
static ACTIVE_AAUDIO_SINK: Mutex<Option<Arc<Mutex<Option<AAudioSink>>>>> = Mutex::new(None);

static NDK_VIDEO_ENABLED: AtomicBool = AtomicBool::new(true);
static NDK_VIDEO_ACTIVE: AtomicBool = AtomicBool::new(false);
static NDK_SURFACE_DETACHED: AtomicBool = AtomicBool::new(false);
static NDK_REATTACH_NEEDS_IDR: AtomicBool = AtomicBool::new(false);
static NDK_DECODED_FRAMES: AtomicU64 = AtomicU64::new(0);
static RUST_BRIDGE_CLASS: OnceLock<GlobalRef> = OnceLock::new();
static GAME_CLASS: OnceLock<GlobalRef> = OnceLock::new();
static CURRENT_NDK_HDR: Mutex<NdkHdrConfig> = Mutex::new(NdkHdrConfig {
    enabled: false,
    static_info: None,
});
#[cfg(unix)]
struct ActiveNdkSession {
    decoder: Arc<NdkVideoDecoder>,
    drain_stop: Arc<AtomicBool>,
    drain_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

#[cfg(unix)]
impl ActiveNdkSession {
    fn stop_drain(&self) {
        self.drain_stop.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.drain_thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(unix)]
static PENDING_NATIVE_WINDOW: Mutex<Option<NativeWindowHandle>> = Mutex::new(None);
#[cfg(unix)]
static ACTIVE_NDK_VIDEO_DECODER: Mutex<Option<Arc<ActiveNdkSession>>> = Mutex::new(None);
#[cfg(unix)]
static LAST_NDK_CONFIG: Mutex<Option<NdkDecoderConfig>> = Mutex::new(None);

#[cfg(unix)]
fn current_ndk_hdr() -> NdkHdrConfig {
    CURRENT_NDK_HDR
        .lock()
        .map(|g| *g)
        .unwrap_or_default()
}

#[cfg(unix)]
fn start_ndk_drain_thread(session: &Arc<ActiveNdkSession>) {
    let mut th_guard = session.drain_thread.lock().unwrap_or_else(|e| e.into_inner());
    if th_guard.is_none() {
        let dec = Arc::clone(&session.decoder);
        let stop = Arc::clone(&session.drain_stop);
        let handle = std::thread::Builder::new()
            .name("piulink-ndk-out".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let t0 = std::time::Instant::now();
                    let outcome = dec.drain_output(true, 4_000);
                    if let Some((w, h)) = outcome.format_changed {
                        note_ndk_output_size_changed(w, h);
                    }
                    if outcome.rendered > 0 {
                        note_ndk_unit_stats(
                            0,
                            false,
                            outcome.rendered as u64,
                            false,
                            t0.elapsed().as_micros() as u64,
                        );
                        note_ndk_frames_rendered(outcome.rendered as u64);
                    }
                    if let Some(err) = outcome.codec_error {
                        eprintln!("piulink-android-core: ndk drain output reported codec error={err}");
                        std::thread::sleep(std::time::Duration::from_millis(4));
                    }
                }
            })
            .ok();
        *th_guard = handle;
    }
}

fn ensure_game_class_cached(env: &mut JNIEnv<'_>) {
    if GAME_CLASS.get().is_none() {
        if let Ok(cls) = env.find_class("com/limelight/Game") {
            if let Ok(gref) = env.new_global_ref(cls) {
                let _ = GAME_CLASS.set(gref);
            }
        }
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }
}

pub fn register_rust_bridge_class(env: &mut JNIEnv<'_>, clazz: &JClass<'_>) {
    if RUST_BRIDGE_CLASS.get().is_none() {
        if let Ok(gref) = env.new_global_ref(clazz) {
            let _ = RUST_BRIDGE_CLASS.set(gref);
        }
    }
    ensure_game_class_cached(env);
}

pub fn get_ndk_decoded_frames() -> u64 {
    NDK_DECODED_FRAMES.load(Ordering::Relaxed)
}

struct NdkTelemetryState {
    width: u32,
    height: u32,
    codec: &'static str,
    window_start: std::time::Instant,
    last_input: Option<std::time::Instant>,
    last_output: Option<std::time::Instant>,
    win_recv_frames: u64,
    win_rendered_frames: u64,
    win_bytes: u64,
    win_decode_us: u64,
    win_decode_samples: u64,
    win_host_encode_100us: u64,
    win_host_encode_samples: u64,
    win_queue_ms: u64,
    win_queue_samples: u64,
    total_frames: u64,
    dropped_frames: u64,
    last_recv_fps: f32,
    last_rendered_fps: f32,
    last_bitrate_mbps: f32,
    last_avg_decode_ms: f32,
    last_host_encode_ms: f32,
    last_queue_ms: f32,
}

impl NdkTelemetryState {
    fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            codec: "Auto",
            window_start: std::time::Instant::now(),
            last_input: None,
            last_output: None,
            win_recv_frames: 0,
            win_rendered_frames: 0,
            win_bytes: 0,
            win_decode_us: 0,
            win_decode_samples: 0,
            win_host_encode_100us: 0,
            win_host_encode_samples: 0,
            win_queue_ms: 0,
            win_queue_samples: 0,
            total_frames: 0,
            dropped_frames: 0,
            last_recv_fps: 0.0,
            last_rendered_fps: 0.0,
            last_bitrate_mbps: 0.0,
            last_avg_decode_ms: 0.0,
            last_host_encode_ms: 0.0,
            last_queue_ms: 0.0,
        }
    }

    fn reset(&mut self, width: u32, height: u32, codec: &'static str) {
        *self = Self::new();
        self.width = width;
        self.height = height;
        self.codec = codec;
    }

    fn maybe_roll(&mut self) {
        let elapsed = self.window_start.elapsed().as_secs_f32();
        if elapsed >= 0.5 {
            self.last_recv_fps = self.win_recv_frames as f32 / elapsed;
            self.last_rendered_fps = self.win_rendered_frames as f32 / elapsed;
            self.last_bitrate_mbps = (self.win_bytes as f32 * 8.0) / (elapsed * 1_000_000.0);
            self.last_avg_decode_ms = if self.win_decode_samples > 0 {
                (self.win_decode_us as f32 / self.win_decode_samples as f32) / 1000.0
            } else {
                0.0
            };
            if self.win_host_encode_samples > 0 {
                self.last_host_encode_ms =
                    (self.win_host_encode_100us as f32 / self.win_host_encode_samples as f32) / 10.0;
            }
            if self.win_queue_samples > 0 {
                self.last_queue_ms = self.win_queue_ms as f32 / self.win_queue_samples as f32;
            }
            self.window_start = std::time::Instant::now();
            self.win_recv_frames = 0;
            self.win_rendered_frames = 0;
            self.win_bytes = 0;
            self.win_decode_us = 0;
            self.win_decode_samples = 0;
            self.win_host_encode_100us = 0;
            self.win_host_encode_samples = 0;
            self.win_queue_ms = 0;
            self.win_queue_samples = 0;
        }
    }
}

static NDK_TELEMETRY: OnceLock<Mutex<NdkTelemetryState>> = OnceLock::new();

fn ndk_telemetry() -> &'static Mutex<NdkTelemetryState> {
    NDK_TELEMETRY.get_or_init(|| Mutex::new(NdkTelemetryState::new()))
}

fn codec_label_from_video_format(video_format: i32) -> &'static str {
    if (video_format & 0xF000) != 0 {
        "AV1"
    } else if (video_format & 0x0F00) != 0 {
        "HEVC"
    } else {
        "H.264"
    }
}

#[allow(dead_code)]
fn note_ndk_host_and_queue(host_latency_100us: u16, queue_ms: u64) {
    let mut st = ndk_telemetry().lock().unwrap_or_else(|e| e.into_inner());
    if host_latency_100us > 0 {
        st.win_host_encode_100us = st
            .win_host_encode_100us
            .saturating_add(host_latency_100us as u64);
        st.win_host_encode_samples += 1;
    }
    st.win_queue_ms = st.win_queue_ms.saturating_add(queue_ms);
    st.win_queue_samples += 1;
}

#[allow(dead_code)]
fn note_ndk_unit_stats(
    bytes: usize,
    is_frame: bool,
    rendered: u64,
    dropped: bool,
    decode_us: u64,
) {
    let mut st = ndk_telemetry().lock().unwrap_or_else(|e| e.into_inner());
    st.win_bytes = st.win_bytes.saturating_add(bytes as u64);
    if is_frame {
        st.last_input = Some(std::time::Instant::now());
        st.win_recv_frames += 1;
        st.total_frames += 1;
    }
    if dropped {
        st.dropped_frames += 1;
    }
    if rendered > 0 {
        st.last_output = Some(std::time::Instant::now());
        st.win_rendered_frames += rendered;
        st.win_decode_us = st.win_decode_us.saturating_add(decode_us);
        st.win_decode_samples += 1;
    }
    st.maybe_roll();
}

// Pack signed millisecond ages of the input and output streams for one JNI sample.
// -1 means there has been no frame since this decoder was configured.
pub fn ndk_frame_ages() -> i64 {
    let st = ndk_telemetry().lock().unwrap_or_else(|e| e.into_inner());
    let age = |last: Option<std::time::Instant>| -> i32 {
        last.map_or(-1, |t| t.elapsed().as_millis().min(i32::MAX as u128) as i32)
    };
    ((age(st.last_input) as i64) << 32) | (age(st.last_output) as u32 as i64)
}

pub fn build_hud_snapshot(
    rtt_ms: u32,
    rtt_variance_ms: u32,
    target_bitrate_kbps: u32,
    route: String,
    extra: String,
) -> piulink_client_app::HudSnapshot {
    let mut st = ndk_telemetry().lock().unwrap_or_else(|e| e.into_inner());
    st.maybe_roll();
    piulink_client_app::HudSnapshot {
        width: st.width,
        height: st.height,
        codec: st.codec.to_string(),
        decoder_backend: if is_ndk_video_active() {
            "Rust NDK AMediaCodec".to_string()
        } else {
            "MediaCodec".to_string()
        },
        audio_backend: if is_aaudio_active() {
            "Rust AAudio".to_string()
        } else {
            "AudioTrack".to_string()
        },
        received_fps: st.last_recv_fps,
        decoded_fps: st.last_rendered_fps,
        rendered_fps: st.last_rendered_fps,
        bitrate_mbps: st.last_bitrate_mbps,
        target_bitrate_mbps: target_bitrate_kbps as f32 / 1000.0,
        rtt_ms,
        rtt_variance_ms,
        host_encode_ms: st.last_host_encode_ms,
        avg_decode_ms: st.last_avg_decode_ms,
        queue_render_ms: st.last_queue_ms,
        dropped_frames: st.dropped_frames,
        total_frames: st.total_frames,
        route,
        extra,
        ..Default::default()
    }
}

fn note_ndk_frames_rendered(count: u64) {
    let prev = NDK_DECODED_FRAMES.fetch_add(count, Ordering::SeqCst);
    if prev == 0 {
        with_env((), |env, _c| {
            if let Some(gref) = RUST_BRIDGE_CLASS.get() {
                let cls: &JClass<'_> = gref.as_obj().into();
                let _ = env.call_static_method(cls, "onNdkFirstFrameRendered", "()V", &[]);
            }
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        });
    }
}

#[cfg(unix)]
fn note_ndk_output_size_changed(width: i32, height: i32) {
    if width <= 0 || height <= 0 {
        return;
    }
    {
        let mut st = ndk_telemetry().lock().unwrap_or_else(|e| e.into_inner());
        st.width = width as u32;
        st.height = height as u32;
    }
    if let Ok(mut cfg_guard) = LAST_NDK_CONFIG.lock() {
        if let Some(cfg) = cfg_guard.as_mut() {
            cfg.width = width;
            cfg.height = height;
        }
    }
    eprintln!(
        "piulink-android-core: ndk output format changed -> {}x{}",
        width, height
    );
    with_env((), |env, _c| {
        if let Some(gref) = GAME_CLASS.get() {
            let cls: &JClass<'_> = gref.as_obj().into();
            let _ = env.call_static_method(
                cls,
                "onNdkVideoSizeChanged",
                "(II)V",
                &[JValue::Int(width), JValue::Int(height)],
            );
        }
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    });
}

#[cfg(unix)]
fn notify_ndk_stream_configured(video_format: i32, width: i32, height: i32, redraw_rate: i32) {
    with_env((), |env, _c| {
        if let Some(gref) = GAME_CLASS.get() {
            let cls: &JClass<'_> = gref.as_obj().into();
            let _ = env.call_static_method(
                cls,
                "onNdkStreamConfigured",
                "(IIII)V",
                &[
                    JValue::Int(video_format),
                    JValue::Int(width),
                    JValue::Int(height),
                    JValue::Int(redraw_rate),
                ],
            );
        }
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    });
}

pub fn set_ndk_video_enabled(enabled: bool) -> bool {
    NDK_VIDEO_ENABLED.swap(enabled, Ordering::SeqCst)
}

pub fn is_ndk_video_enabled() -> bool {
    NDK_VIDEO_ENABLED.load(Ordering::SeqCst)
}

pub fn is_ndk_video_active() -> bool {
    NDK_VIDEO_ACTIVE.load(Ordering::SeqCst)
}

#[cfg(unix)]
pub fn attach_stream_surface(env: &mut JNIEnv<'_>, surface: &jni::objects::JObject<'_>, initial: bool) -> bool {
    if surface.is_null() {
        detach_stream_surface();
        return false;
    }
    let raw_env = env.get_native_interface() as *mut std::ffi::c_void;
    let raw_surface = surface.as_raw() as *mut std::ffi::c_void;
    match unsafe { NativeWindowHandle::from_surface(raw_env, raw_surface) } {
        Ok(win) => {
            // dr_setup consumes a new session's window. Never attach it to an older
            // decoder that may still be finishing its asynchronous shutdown.
            if initial {
                *PENDING_NATIVE_WINDOW.lock().unwrap_or_else(|e| e.into_inner()) = Some(win);
                return true;
            }
            let reattach_cfg = if NDK_SURFACE_DETACHED.load(Ordering::Acquire) {
                LAST_NDK_CONFIG.lock().ok().and_then(|g| *g)
            } else {
                None
            };
            if let Some(cfg) = reattach_cfg {
                let mime = mime_from_video_format(cfg.video_format);
                let hdr = current_ndk_hdr();
                if let Ok(mut dec) = NdkVideoDecoder::new_with_options(
                    mime,
                    cfg.width,
                    cfg.height,
                    is_10bit_video_format(cfg.video_format),
                    hdr,
                    Some(win),
                ) {
                    if dec.start().is_ok() {
                        let session = Arc::new(ActiveNdkSession {
                            decoder: Arc::new(dec),
                            drain_stop: Arc::new(AtomicBool::new(false)),
                            drain_thread: Mutex::new(None),
                        });
                        start_ndk_drain_thread(&session);
                        let prev = ACTIVE_NDK_VIDEO_DECODER
                            .lock()
                            .ok()
                            .and_then(|mut g| g.replace(session));
                        if let Some(old) = prev {
                            old.stop_drain();
                        }
                        NDK_VIDEO_ACTIVE.store(true, Ordering::SeqCst);
                        NDK_SURFACE_DETACHED.store(false, Ordering::Release);
                        NDK_REATTACH_NEEDS_IDR.store(true, Ordering::Release);
                        return true;
                    }
                }
                // Keep backend ownership until dr_stop clears the detached decoder state.
                return false;
            }
            let active = ACTIVE_NDK_VIDEO_DECODER.lock().ok().and_then(|g| g.clone());
            if let Some(active) = active {
                if active.decoder.set_output_surface(win).is_err() {
                    return false;
                }
                NDK_REATTACH_NEEDS_IDR.store(true, Ordering::Release);
                return true;
            }
            if let Ok(mut guard) = PENDING_NATIVE_WINDOW.lock() {
                *guard = Some(win);
            }
            true
        }
        Err(_) => false,
    }
}

#[cfg(not(unix))]
pub fn attach_stream_surface(_env: &mut JNIEnv<'_>, _surface: &jni::objects::JObject<'_>, _initial: bool) -> bool {
    false
}

pub fn detach_stream_surface() {
    #[cfg(unix)]
    if let Ok(mut guard) = PENDING_NATIVE_WINDOW.lock() {
        *guard = None;
    }
    detach_active_decoder();
}

fn detach_active_decoder() {
    #[cfg(unix)]
    {
        let has_active_stream = LAST_NDK_CONFIG
            .lock()
            .ok()
            .is_some_and(|g| g.is_some());
        if has_active_stream {
            NDK_SURFACE_DETACHED.store(true, Ordering::Release);
        }
        let prev = ACTIVE_NDK_VIDEO_DECODER
            .lock()
            .ok()
            .and_then(|mut g| g.take());
        if let Some(session) = prev {
            session.stop_drain();
        }
        if !has_active_stream {
            NDK_VIDEO_ACTIVE.store(false, Ordering::SeqCst);
            NDK_DECODED_FRAMES.store(0, Ordering::SeqCst);
        }
    }
    #[cfg(not(unix))]
    {
        NDK_VIDEO_ACTIVE.store(false, Ordering::SeqCst);
        NDK_DECODED_FRAMES.store(0, Ordering::SeqCst);
    }
}

fn mime_from_video_format(video_format: i32) -> &'static str {
    if (video_format & 0xF000) != 0 {
        "video/av01"
    } else if (video_format & 0x0F00) != 0 {
        "video/hevc"
    } else {
        "video/avc"
    }
}

pub fn set_aaudio_enabled(enabled: bool) -> bool {
    AAUDIO_ENABLED.swap(enabled, Ordering::SeqCst)
}

pub fn is_aaudio_enabled() -> bool {
    AAUDIO_ENABLED.load(Ordering::SeqCst)
}

pub fn is_aaudio_active() -> bool {
    AAUDIO_ACTIVE.load(Ordering::SeqCst)
}

fn channel_count_from_audio_config(audio_config: i32) -> i32 {
    let channels = (audio_config >> 8) & 0xFF;
    if (1..=8).contains(&channels) {
        channels
    } else {
        2
    }
}

pub struct BridgeCache {
    pub jvm: JavaVM,
    pub bridge_class: GlobalRef,
    pub dr_setup: JStaticMethodID,
    pub dr_start: JStaticMethodID,
    pub dr_stop: JStaticMethodID,
    pub dr_cleanup: JStaticMethodID,
    pub dr_submit: JStaticMethodID,
    pub ar_init: JStaticMethodID,
    pub ar_start: JStaticMethodID,
    pub ar_stop: JStaticMethodID,
    pub ar_cleanup: JStaticMethodID,
    pub ar_play: JStaticMethodID,
    pub cl_stage_starting: JStaticMethodID,
    pub cl_stage_complete: JStaticMethodID,
    pub cl_stage_failed: JStaticMethodID,
    pub cl_conn_started: JStaticMethodID,
    pub cl_conn_terminated: JStaticMethodID,
    pub cl_rumble: JStaticMethodID,
    pub cl_conn_status: JStaticMethodID,
    pub cl_set_hdr: JStaticMethodID,
    pub cl_rumble_triggers: JStaticMethodID,
    pub cl_motion_state: JStaticMethodID,
    pub cl_controller_led: JStaticMethodID,
    pub codec_step: Option<JMethodID>,
    pub dequeue_output: Option<JMethodID>,
    pub discard_output: Option<JMethodID>,
    pub present_output: Option<JMethodID>,
    pub output_pts: Option<JFieldID>,
}

unsafe impl Send for BridgeCache {}
unsafe impl Sync for BridgeCache {}

static BRIDGE: OnceLock<BridgeCache> = OnceLock::new();

pub struct AndroidPlatformBridge;

struct AndroidVideoSink {
    cache: &'static BridgeCache,
    jbuf: GlobalRef,
    cap: usize,
}

impl VideoSink for AndroidVideoSink {
    fn submit_decode_unit(
        &mut self,
        data: &[u8],
        unit_type: i32,
        frame_number: i32,
        frame_type: i32,
        host_latency_100us: u16,
        receive_time_ms: i64,
        enqueue_time_ms: i64,
    ) -> i32 {
        let Ok(mut env) = self.cache.jvm.attach_current_thread_as_daemon() else {
            return -1;
        };
        if data.len() > self.cap {
            let next_cap = data.len().next_power_of_two().max(512 * 1024);
            let Ok(next_cap_i32) = i32::try_from(next_cap) else {
                return -1;
            };
            let Ok(gref) = env.with_local_frame(4, |env| {
                let nb = env.new_byte_array(next_cap_i32)?;
                env.new_global_ref(nb)
            }) else {
                let _ = env.exception_clear();
                return -1;
            };
            self.jbuf = gref;
            self.cap = next_cap;
        }
        let arr: &JByteArray<'_> = self.jbuf.as_obj().into();
        dr_submit_decode_unit(
            &mut env,
            self.cache,
            arr,
            data,
            unit_type,
            frame_number,
            frame_type,
            host_latency_100us,
            receive_time_ms,
            enqueue_time_ms,
        )
    }
}

struct AndroidAudioSink {
    cache: &'static BridgeCache,
    jbuf: GlobalRef,
    len: usize,
}

impl AudioSink for AndroidAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        let Ok(mut env) = self.cache.jvm.attach_current_thread_as_daemon() else {
            return;
        };
        if pcm.len() != self.len {
            let Ok(len_i32) = i32::try_from(pcm.len()) else {
                return;
            };
            let Ok(gref) = env.with_local_frame(4, |env| {
                let nb = env.new_short_array(len_i32)?;
                env.new_global_ref(nb)
            }) else {
                let _ = env.exception_clear();
                return;
            };
            self.jbuf = gref;
            self.len = pcm.len();
        }
        let arr: &JShortArray<'_> = self.jbuf.as_obj().into();
        ar_play_sample(&mut env, self.cache, arr, pcm);
    }
}

impl ClientPlatformBridge for AndroidPlatformBridge {
    fn cl_stage_starting(&self, stage: i32) {
        cl_stage_starting(stage);
    }
    fn cl_stage_complete(&self, stage: i32) {
        cl_stage_complete(stage);
    }
    fn cl_stage_failed(&self, stage: i32, error_code: i32) {
        cl_stage_failed(stage, error_code);
    }
    fn cl_connection_started(&self) {
        cl_connection_started();
    }
    fn cl_connection_terminated_async(&self, error_code: i32) {
        cl_connection_terminated_async(error_code);
    }
    fn cl_rumble(&self, controller: u16, low_freq: u16, high_freq: u16) {
        cl_rumble(controller, low_freq, high_freq);
    }
    fn cl_connection_status_update(&self, status: i32) {
        cl_connection_status_update(status);
    }
    fn cl_set_hdr_mode(&self, enabled: bool, metadata_le_bytes: Option<&[u8]>) {
        cl_set_hdr_mode(enabled, metadata_le_bytes);
    }
    fn cl_rumble_triggers(&self, controller: u16, left: u16, right: u16) {
        cl_rumble_triggers(controller, left, right);
    }
    fn cl_set_motion_event_state(&self, controller: u16, motion_type: u8, report_rate_hz: u16) {
        cl_set_motion_event_state(controller, motion_type, report_rate_hz);
    }
    fn cl_set_controller_led(&self, controller: u16, r: u8, g: u8, b: u8) {
        cl_set_controller_led(controller, r, g, b);
    }
    fn dr_setup(&self, video_format: i32, width: i32, height: i32, redraw_rate: i32) -> i32 {
        #[cfg(unix)]
        if is_ndk_video_enabled() {
            let win = PENDING_NATIVE_WINDOW
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            if let Some(window) = win {
                let mime = mime_from_video_format(video_format);
                let hdr = current_ndk_hdr();
                if let Ok(mut dec) = NdkVideoDecoder::new_with_options(
                    mime,
                    width,
                    height,
                    is_10bit_video_format(video_format),
                    hdr,
                    Some(window),
                ) {
                    if dec.start().is_ok() {
                        let session = Arc::new(ActiveNdkSession {
                            decoder: Arc::new(dec),
                            drain_stop: Arc::new(AtomicBool::new(false)),
                            drain_thread: Mutex::new(None),
                        });
                        let prev = ACTIVE_NDK_VIDEO_DECODER
                            .lock()
                            .ok()
                            .and_then(|mut g| g.replace(session));
                        if let Some(old) = prev {
                            old.stop_drain();
                        }
                        if let Ok(mut cfg) = LAST_NDK_CONFIG.lock() {
                            *cfg = Some(NdkDecoderConfig {
                                video_format,
                                width,
                                height,
                            });
                        }
                        NDK_SURFACE_DETACHED.store(false, Ordering::Release);
                        NDK_REATTACH_NEEDS_IDR.store(false, Ordering::Release);
                        NDK_DECODED_FRAMES.store(0, Ordering::SeqCst);
                        ndk_telemetry().lock().unwrap_or_else(|e| e.into_inner()).reset(
                            width.max(0) as u32,
                            height.max(0) as u32,
                            codec_label_from_video_format(video_format),
                        );
                        NDK_VIDEO_ACTIVE.store(true, Ordering::SeqCst);
                        notify_ndk_stream_configured(video_format, width, height, redraw_rate);
                        eprintln!(
                            "piulink-android-core: stream.open codec={} width={} height={} fps={} decoderBackend=ndk-mediacodec",
                            codec_label_from_video_format(video_format),
                            width,
                            height,
                            redraw_rate,
                        );
                        return 0;
                    }
                }
            }
        }
        NDK_VIDEO_ACTIVE.store(false, Ordering::SeqCst);
        eprintln!(
            "piulink-android-core: stream.open codec={} width={} height={} fps={} decoderBackend=java-mediacodec",
            codec_label_from_video_format(video_format),
            width,
            height,
            redraw_rate,
        );
        dr_setup(video_format, width, height, redraw_rate)
    }
    fn dr_start(&self) {
        #[cfg(unix)]
        if is_ndk_video_active() {
            if let Some(session) = ACTIVE_NDK_VIDEO_DECODER.lock().ok().and_then(|g| g.clone()) {
                start_ndk_drain_thread(&session);
                return;
            }
            NDK_VIDEO_ACTIVE.store(false, Ordering::SeqCst);
        }
        dr_start();
    }
    fn dr_stop(&self) {
        if let Ok(mut hdr) = CURRENT_NDK_HDR.lock() {
            *hdr = NdkHdrConfig::default();
        }
        #[cfg(unix)]
        if is_ndk_video_active() {
            if let Ok(mut cfg) = LAST_NDK_CONFIG.lock() {
                *cfg = None;
            }
            NDK_SURFACE_DETACHED.store(false, Ordering::Release);
            NDK_REATTACH_NEEDS_IDR.store(false, Ordering::Release);
            let prev = ACTIVE_NDK_VIDEO_DECODER
                .lock()
                .ok()
                .and_then(|mut g| g.take());
            if let Some(session) = prev {
                session.stop_drain();
            }
            NDK_VIDEO_ACTIVE.store(false, Ordering::SeqCst);
            NDK_DECODED_FRAMES.store(0, Ordering::SeqCst);
            return;
        }
        dr_stop();
    }
    fn dr_cleanup(&self) {
        if let Ok(mut hdr) = CURRENT_NDK_HDR.lock() {
            *hdr = NdkHdrConfig::default();
        }
        #[cfg(unix)]
        if is_ndk_video_active() {
            if let Ok(mut cfg) = LAST_NDK_CONFIG.lock() {
                *cfg = None;
            }
            NDK_SURFACE_DETACHED.store(false, Ordering::Release);
            NDK_REATTACH_NEEDS_IDR.store(false, Ordering::Release);
            // A replacement Activity may already have staged its own pending window.
            detach_active_decoder();
            return;
        }
        dr_cleanup();
    }
    fn open_video_sink(&self) -> Option<Box<dyn VideoSink>> {
        #[cfg(unix)]
        if is_ndk_video_active() {
            if ACTIVE_NDK_VIDEO_DECODER.lock().ok().is_some_and(|g| g.is_some()) {
                let now = std::time::Instant::now();
                let initial_frames = get_ndk_decoded_frames();
                return Some(Box::new(SharedNdkVideoSink {
                    start_instant: now,
                    keyframe_backoff: NdkKeyframeBackoff::new(initial_frames),
                    recovery_ladder: NdkRecoveryLadder::new(initial_frames, now),
                }));
            }
        }
        let c = cache()?;
        let mut env = c.jvm.attach_current_thread_as_daemon().ok()?;
        let cap = 512 * 1024usize;
        let cap_i32 = i32::try_from(cap).ok()?;
        let jbuf = match env.with_local_frame(4, |env| {
            let nb = env.new_byte_array(cap_i32)?;
            env.new_global_ref(nb)
        }) {
            Ok(gref) => gref,
            Err(_) => {
                let _ = env.exception_clear();
                return None;
            }
        };
        Some(Box::new(AndroidVideoSink { cache: c, jbuf, cap }))
    }
    fn ar_init(&self, audio_config: i32, sample_rate: i32, samples_per_frame: i32) -> i32 {
        let channels = channel_count_from_audio_config(audio_config);
        let rate = if sample_rate > 0 { sample_rate } else { 48_000 };
        if channels <= 2 && is_aaudio_enabled() && aaudio::probe_aaudio().available {
            if let Ok(sink) = AAudioSink::open(rate, channels) {
                let handle = Arc::new(Mutex::new(Some(sink)));
                if let Ok(mut guard) = ACTIVE_AAUDIO_SINK.lock() {
                    if let Some(prev) = guard.replace(handle) {
                        if let Ok(mut inner) = prev.lock() {
                            *inner = None;
                        }
                    }
                }
                if let Ok(mut params) = AAUDIO_PARAMS.lock() {
                    *params = Some(ActiveAudioParams {
                        audio_config,
                        sample_rate: rate,
                        samples_per_frame,
                        channel_count: channels,
                    });
                }
                AAUDIO_ACTIVE.store(true, Ordering::SeqCst);
                return 0;
            }
        }
        AAUDIO_ACTIVE.store(false, Ordering::SeqCst);
        if let Ok(mut guard) = ACTIVE_AAUDIO_SINK.lock() {
            if let Some(prev) = guard.take() {
                if let Ok(mut inner) = prev.lock() {
                    *inner = None;
                }
            }
        }
        if let Ok(mut params) = AAUDIO_PARAMS.lock() {
            *params = None;
        }
        ar_init(audio_config, sample_rate, samples_per_frame)
    }
    fn ar_start(&self) {
        if is_aaudio_active() {
            let started = ACTIVE_AAUDIO_SINK
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .map(|handle| {
                    handle
                        .lock()
                        .ok()
                        .and_then(|mut inner| inner.as_mut().map(|s| s.start().is_ok()))
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if started {
                return;
            }
            AAUDIO_ACTIVE.store(false, Ordering::SeqCst);
            if let Ok(mut guard) = ACTIVE_AAUDIO_SINK.lock() {
                if let Some(prev) = guard.take() {
                    if let Ok(mut inner) = prev.lock() {
                        *inner = None;
                    }
                }
            }
            static AAUDIO_START_RETRYING: AtomicBool = AtomicBool::new(false);
            if !AAUDIO_START_RETRYING.swap(true, Ordering::AcqRel) {
                let mut fell_back = false;
                if let Some(p) = AAUDIO_PARAMS.lock().ok().and_then(|g| *g) {
                    if ar_init(p.audio_config, p.sample_rate, p.samples_per_frame) == 0 {
                        ar_start();
                        fell_back = true;
                    }
                }
                AAUDIO_START_RETRYING.store(false, Ordering::Release);
                if fell_back {
                    return;
                }
            }
            ar_start();
        } else {
            ar_start();
        }
    }
    fn ar_stop(&self) {
        if is_aaudio_active() {
            if let Some(handle) = ACTIVE_AAUDIO_SINK.lock().ok().and_then(|g| g.clone()) {
                if let Ok(mut inner) = handle.lock() {
                    if let Some(sink) = inner.as_mut() {
                        sink.stop();
                    }
                }
            }
        } else {
            ar_stop();
        }
    }
    fn ar_cleanup(&self) {
        if AAUDIO_ACTIVE.swap(false, Ordering::SeqCst) {
            if let Ok(mut guard) = ACTIVE_AAUDIO_SINK.lock() {
                if let Some(handle) = guard.take() {
                    if let Ok(mut inner) = handle.lock() {
                        *inner = None;
                    }
                }
            }
            if let Ok(mut params) = AAUDIO_PARAMS.lock() {
                *params = None;
            }
        } else {
            ar_cleanup();
        }
    }
    fn open_audio_sink(&self, default_pcm_len: usize) -> Option<Box<dyn AudioSink>> {
        if is_aaudio_active() {
            if let Some(handle) = ACTIVE_AAUDIO_SINK.lock().ok().and_then(|g| g.clone()) {
                let ready = handle
                    .lock()
                    .ok()
                    .and_then(|mut inner| inner.as_mut().map(|s| s.start().is_ok()))
                    .unwrap_or(false);
                if ready {
                    return Some(Box::new(SharedAAudioSink(handle)));
                }
            }
            let params = AAUDIO_PARAMS.lock().ok().and_then(|g| *g);
            if let Some(p) = params {
                if let Ok(mut sink) = AAudioSink::open(p.sample_rate, p.channel_count) {
                    if sink.start().is_ok() {
                        let handle = Arc::new(Mutex::new(Some(sink)));
                        if let Ok(mut guard) = ACTIVE_AAUDIO_SINK.lock() {
                            *guard = Some(handle.clone());
                        }
                        return Some(Box::new(SharedAAudioSink(handle)));
                    }
                }
            }
            AAUDIO_ACTIVE.store(false, Ordering::SeqCst);
            if let Ok(mut guard) = ACTIVE_AAUDIO_SINK.lock() {
                if let Some(prev) = guard.take() {
                    if let Ok(mut inner) = prev.lock() {
                        *inner = None;
                    }
                }
            }
            // Fallback to Java AudioTrack: must initialize and start before returning AndroidAudioSink.
            if let Some(p) = params {
                if ar_init(p.audio_config, p.sample_rate, p.samples_per_frame) != 0 {
                    return None;
                }
                ar_start();
            }
        }
        let c = cache()?;
        let mut env = c.jvm.attach_current_thread_as_daemon().ok()?;
        let len = default_pcm_len.max(480);
        let len_i32 = i32::try_from(len).ok()?;
        let jbuf = match env.with_local_frame(4, |env| {
            let nb = env.new_short_array(len_i32)?;
            env.new_global_ref(nb)
        }) {
            Ok(gref) => gref,
            Err(_) => {
                let _ = env.exception_clear();
                return None;
            }
        };
        Some(Box::new(AndroidAudioSink { cache: c, jbuf, len }))
    }
}

fn build_bridge_cache(env: &mut JNIEnv<'_>, clazz: &JClass<'_>) -> Option<BridgeCache> {
    let jvm = env.get_java_vm().ok()?;
    let bridge_class = env.new_global_ref(clazz).ok()?;

    let dr_setup = env
        .get_static_method_id(clazz, "bridgeDrSetup", "(IIII)I")
        .ok()?;
    let dr_start = env
        .get_static_method_id(clazz, "bridgeDrStart", "()V")
        .ok()?;
    let dr_stop = env
        .get_static_method_id(clazz, "bridgeDrStop", "()V")
        .ok()?;
    let dr_cleanup = env
        .get_static_method_id(clazz, "bridgeDrCleanup", "()V")
        .ok()?;
    let dr_submit = env
        .get_static_method_id(clazz, "bridgeDrSubmitDecodeUnit", "([BIIIICJJ)I")
        .ok()?;

    let ar_init = env
        .get_static_method_id(clazz, "bridgeArInit", "(III)I")
        .ok()?;
    let ar_start = env
        .get_static_method_id(clazz, "bridgeArStart", "()V")
        .ok()?;
    let ar_stop = env
        .get_static_method_id(clazz, "bridgeArStop", "()V")
        .ok()?;
    let ar_cleanup = env
        .get_static_method_id(clazz, "bridgeArCleanup", "()V")
        .ok()?;
    let ar_play = env
        .get_static_method_id(clazz, "bridgeArPlaySample", "([S)V")
        .ok()?;

    let cl_stage_starting = env
        .get_static_method_id(clazz, "bridgeClStageStarting", "(I)V")
        .ok()?;
    let cl_stage_complete = env
        .get_static_method_id(clazz, "bridgeClStageComplete", "(I)V")
        .ok()?;
    let cl_stage_failed = env
        .get_static_method_id(clazz, "bridgeClStageFailed", "(II)V")
        .ok()?;
    let cl_conn_started = env
        .get_static_method_id(clazz, "bridgeClConnectionStarted", "()V")
        .ok()?;
    let cl_conn_terminated = env
        .get_static_method_id(clazz, "bridgeClConnectionTerminated", "(I)V")
        .ok()?;
    let cl_rumble = env
        .get_static_method_id(clazz, "bridgeClRumble", "(SSS)V")
        .ok()?;
    let cl_conn_status = env
        .get_static_method_id(clazz, "bridgeClConnectionStatusUpdate", "(I)V")
        .ok()?;
    let cl_set_hdr = env
        .get_static_method_id(clazz, "bridgeClSetHdrMode", "(Z[B)V")
        .ok()?;
    let cl_rumble_triggers = env
        .get_static_method_id(clazz, "bridgeClRumbleTriggers", "(SSS)V")
        .ok()?;
    let cl_motion_state = env
        .get_static_method_id(clazz, "bridgeClSetMotionEventState", "(SBS)V")
        .ok()?;
    let cl_controller_led = env
        .get_static_method_id(clazz, "bridgeClSetControllerLED", "(SBBB)V")
        .ok()?;

    let codec_step = env
        .find_class("com/limelight/nvstream/jni/MoonBridge$CodecBackend")
        .ok()
        .and_then(|c| env.get_method_id(&c, "step", "(II)I").ok());
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }

    let (dequeue_output, discard_output, present_output, output_pts) = (|| {
        let codec_cls = env.find_class("android/media/MediaCodec").ok()?;
        let info_cls = env.find_class("android/media/MediaCodec$BufferInfo").ok()?;
        let dq = env
            .get_method_id(
                &codec_cls,
                "dequeueOutputBuffer",
                "(Landroid/media/MediaCodec$BufferInfo;J)I",
            )
            .ok()?;
        let disc = env
            .get_method_id(&codec_cls, "releaseOutputBuffer", "(IZ)V")
            .ok()?;
        let pres = env
            .get_method_id(&codec_cls, "releaseOutputBuffer", "(IJ)V")
            .ok()?;
        let pts = env
            .get_field_id(&info_cls, "presentationTimeUs", "J")
            .ok()?;
        Some((Some(dq), Some(disc), Some(pres), Some(pts)))
    })()
    .unwrap_or((None, None, None, None));
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }

    Some(BridgeCache {
        jvm,
        bridge_class,
        dr_setup,
        dr_start,
        dr_stop,
        dr_cleanup,
        dr_submit,
        ar_init,
        ar_start,
        ar_stop,
        ar_cleanup,
        ar_play,
        cl_stage_starting,
        cl_stage_complete,
        cl_stage_failed,
        cl_conn_started,
        cl_conn_terminated,
        cl_rumble,
        cl_conn_status,
        cl_set_hdr,
        cl_rumble_triggers,
        cl_motion_state,
        cl_controller_led,
        codec_step,
        dequeue_output,
        discard_output,
        present_output,
        output_pts,
    })
}

pub fn init_bridge(env: &mut JNIEnv<'_>, clazz: &JClass<'_>) {
    ensure_game_class_cached(env);
    if BRIDGE.get().is_none() {
        if let Some(cache) = build_bridge_cache(env, clazz) {
            let _ = BRIDGE.set(cache);
        } else if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }
    if BRIDGE.get().is_some() {
        register_platform_bridge(Arc::new(AndroidPlatformBridge));
    }
}

pub fn cache() -> Option<&'static BridgeCache> {
    BRIDGE.get()
}

pub fn with_env<F, R>(default: R, f: F) -> R
where
    F: FnOnce(&mut JNIEnv<'_>, &'static BridgeCache) -> R,
{
    let Some(c) = BRIDGE.get() else {
        return default;
    };
    let Ok(mut guard) = c.jvm.attach_current_thread_as_daemon() else {
        return default;
    };
    let out = f(&mut guard, c);
    if guard.exception_check().unwrap_or(false) {
        let _ = guard.exception_clear();
    }
    out
}

unsafe fn call_void(env: &mut JNIEnv<'_>, c: &BridgeCache, method: JStaticMethodID, args: &[jvalue]) {
    let cls: &JClass<'_> = c.bridge_class.as_obj().into();
    let _ = env.call_static_method_unchecked(cls, method, ReturnType::Primitive(Primitive::Void), args);
}

unsafe fn call_int(
    env: &mut JNIEnv<'_>,
    c: &BridgeCache,
    method: JStaticMethodID,
    args: &[jvalue],
) -> Option<jint> {
    let cls: &JClass<'_> = c.bridge_class.as_obj().into();
    let res = env
        .call_static_method_unchecked(cls, method, ReturnType::Primitive(Primitive::Int), args)
        .ok()?;
    res.i().ok()
}

pub fn cl_stage_starting(stage: i32) {
    with_env((), |env, c| unsafe {
        call_void(env, c, c.cl_stage_starting, &[JValue::Int(stage).as_jni()]);
    });
}

pub fn cl_stage_complete(stage: i32) {
    with_env((), |env, c| unsafe {
        call_void(env, c, c.cl_stage_complete, &[JValue::Int(stage).as_jni()]);
    });
}

pub fn cl_stage_failed(stage: i32, error_code: i32) {
    with_env((), |env, c| unsafe {
        call_void(
            env,
            c,
            c.cl_stage_failed,
            &[JValue::Int(stage).as_jni(), JValue::Int(error_code).as_jni()],
        );
    });
}

pub fn cl_connection_started() {
    with_env((), |env, c| unsafe {
        call_void(env, c, c.cl_conn_started, &[]);
    });
}

pub fn cl_connection_terminated_async(error_code: i32) {
    std::thread::spawn(move || {
        with_env((), |env, c| unsafe {
            call_void(
                env,
                c,
                c.cl_conn_terminated,
                &[JValue::Int(error_code).as_jni()],
            );
        });
    });
}

pub fn cl_rumble(controller: u16, low_freq: u16, high_freq: u16) {
    with_env((), |env, c| unsafe {
        call_void(
            env,
            c,
            c.cl_rumble,
            &[
                JValue::Short(controller as jshort).as_jni(),
                JValue::Short(low_freq as jshort).as_jni(),
                JValue::Short(high_freq as jshort).as_jni(),
            ],
        );
    });
}

pub fn cl_connection_status_update(status: i32) {
    with_env((), |env, c| unsafe {
        call_void(env, c, c.cl_conn_status, &[JValue::Int(status).as_jni()]);
    });
}

pub fn cl_set_hdr_mode(enabled: bool, metadata_le_bytes: Option<&[u8]>) {
    let next_hdr = NdkHdrConfig::from_control_event(enabled, metadata_le_bytes);
    if let Ok(mut guard) = CURRENT_NDK_HDR.lock() {
        *guard = next_hdr;
    }
    #[cfg(unix)]
    if is_ndk_video_active() {
        if let Some(active) = ACTIVE_NDK_VIDEO_DECODER.lock().ok().and_then(|g| g.clone()) {
            match active.decoder.set_hdr_mode(next_hdr) {
                Ok(true) => {
                    NDK_REATTACH_NEEDS_IDR.store(true, Ordering::Release);
                    eprintln!(
                        "piulink-android-core: ndk hdr mode updated (enabled={enabled}, static_info={}) -> requesting IDR",
                        next_hdr.static_info.is_some()
                    );
                }
                Ok(false) => {}
                Err(err) => {
                    eprintln!("piulink-android-core: ndk set_hdr_mode failed: {err}");
                }
            }
        }
    }
    with_env((), |env, c| {
        let _ = env.with_local_frame(4, |env| {
            let meta_arr = if enabled {
                if let Some(bytes) = metadata_le_bytes {
                    env.byte_array_from_slice(bytes).ok()
                } else {
                    None
                }
            } else {
                None
            };
            let meta_jval = match meta_arr {
                Some(ref arr) => JValue::Object(arr.as_ref()).as_jni(),
                None => JValue::Object(&jni::objects::JObject::null()).as_jni(),
            };
            unsafe {
                call_void(
                    env,
                    c,
                    c.cl_set_hdr,
                    &[
                        JValue::Bool(if enabled { JNI_TRUE } else { 0 } as jboolean).as_jni(),
                        meta_jval,
                    ],
                );
            }
            Ok::<_, jni::errors::Error>(())
        });
    });
}

pub fn cl_rumble_triggers(controller: u16, left: u16, right: u16) {
    with_env((), |env, c| unsafe {
        call_void(
            env,
            c,
            c.cl_rumble_triggers,
            &[
                JValue::Short(controller as jshort).as_jni(),
                JValue::Short(left as jshort).as_jni(),
                JValue::Short(right as jshort).as_jni(),
            ],
        );
    });
}

pub fn cl_set_motion_event_state(controller: u16, motion_type: u8, report_rate_hz: u16) {
    with_env((), |env, c| unsafe {
        call_void(
            env,
            c,
            c.cl_motion_state,
            &[
                JValue::Short(controller as jshort).as_jni(),
                JValue::Byte(motion_type as i8).as_jni(),
                JValue::Short(report_rate_hz as jshort).as_jni(),
            ],
        );
    });
}

pub fn cl_set_controller_led(controller: u16, r: u8, g: u8, b: u8) {
    with_env((), |env, c| unsafe {
        call_void(
            env,
            c,
            c.cl_controller_led,
            &[
                JValue::Short(controller as jshort).as_jni(),
                JValue::Byte(r as i8).as_jni(),
                JValue::Byte(g as i8).as_jni(),
                JValue::Byte(b as i8).as_jni(),
            ],
        );
    });
}

pub fn dr_setup(video_format: i32, width: i32, height: i32, redraw_rate: i32) -> i32 {
    with_env(-1, |env, c| unsafe {
        call_int(
            env,
            c,
            c.dr_setup,
            &[
                JValue::Int(video_format).as_jni(),
                JValue::Int(width).as_jni(),
                JValue::Int(height).as_jni(),
                JValue::Int(redraw_rate).as_jni(),
            ],
        )
        .unwrap_or(-1)
    })
}

pub fn dr_start() {
    with_env((), |env, c| unsafe { call_void(env, c, c.dr_start, &[]) });
}

pub fn dr_stop() {
    with_env((), |env, c| unsafe { call_void(env, c, c.dr_stop, &[]) });
}

pub fn dr_cleanup() {
    with_env((), |env, c| unsafe { call_void(env, c, c.dr_cleanup, &[]) });
}

#[allow(clippy::too_many_arguments)]
pub fn dr_submit_decode_unit(
    env: &mut JNIEnv<'_>,
    c: &BridgeCache,
    jbuf: &JByteArray<'_>,
    data: &[u8],
    unit_type: i32,
    frame_number: i32,
    frame_type: i32,
    host_latency_100us: u16,
    receive_time_ms: i64,
    enqueue_time_ms: i64,
) -> i32 {
    let i8_slice = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const i8, data.len()) };
    if env.set_byte_array_region(jbuf, 0, i8_slice).is_err() {
        let _ = env.exception_clear();
        return -1;
    }
    let res = unsafe {
        call_int(
            env,
            c,
            c.dr_submit,
            &[
                JValue::Object(jbuf.as_ref()).as_jni(),
                JValue::Int(data.len() as jint).as_jni(),
                JValue::Int(unit_type).as_jni(),
                JValue::Int(frame_number).as_jni(),
                JValue::Int(frame_type).as_jni(),
                JValue::Char(host_latency_100us as jchar).as_jni(),
                JValue::Long(receive_time_ms as jlong).as_jni(),
                JValue::Long(enqueue_time_ms as jlong).as_jni(),
            ],
        )
    };
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        return -1;
    }
    res.unwrap_or(-1)
}

pub fn ar_init(audio_config: i32, sample_rate: i32, samples_per_frame: i32) -> i32 {
    with_env(-1, |env, c| unsafe {
        call_int(
            env,
            c,
            c.ar_init,
            &[
                JValue::Int(audio_config).as_jni(),
                JValue::Int(sample_rate).as_jni(),
                JValue::Int(samples_per_frame).as_jni(),
            ],
        )
        .unwrap_or(-1)
    })
}

pub fn ar_start() {
    with_env((), |env, c| unsafe { call_void(env, c, c.ar_start, &[]) });
}

pub fn ar_stop() {
    with_env((), |env, c| unsafe { call_void(env, c, c.ar_stop, &[]) });
}

pub fn ar_cleanup() {
    with_env((), |env, c| unsafe { call_void(env, c, c.ar_cleanup, &[]) });
}

pub fn ar_play_sample(env: &mut JNIEnv<'_>, c: &BridgeCache, jbuf: &JShortArray<'_>, pcm: &[i16]) {
    if env.set_short_array_region(jbuf, 0, pcm).is_err() {
        let _ = env.exception_clear();
        return;
    }
    unsafe {
        call_void(env, c, c.ar_play, &[JValue::Object(jbuf.as_ref()).as_jni()]);
    }
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idr_backoff_throttles_queue_full_and_resets() {
        let mut backoff = IdrBackoff::new();
        let t0 = std::time::Instant::now();
        assert!(backoff.should_request(t0));
        assert!(!backoff.should_request(t0 + std::time::Duration::from_millis(200)));
        assert!(!backoff.should_request(t0 + std::time::Duration::from_millis(900)));
        assert!(backoff.should_request(t0 + std::time::Duration::from_millis(1000)));
        backoff.reset();
        assert!(backoff.should_request(t0 + std::time::Duration::from_millis(1050)));
    }
}
