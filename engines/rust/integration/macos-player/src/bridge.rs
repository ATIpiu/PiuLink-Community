use crate::native::{CoreAudioOutput, VtDecoder};
use piulink_client_engine::{
    net_utils::stage_name,
    platform::{AudioSink, ClientPlatformBridge, VideoSink},
    playout_ring::AudioPlayoutRing,
    receive::{BUFFER_TYPE_PICDATA, BUFFER_TYPE_PPS, BUFFER_TYPE_SPS, BUFFER_TYPE_VPS},
};
use serde::Serialize;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const HEADLESS_FRAME_DECODED_MARKER: &str = "PIULINK_TEST_HEADLESS_FRAME_DECODED";

pub fn should_emit_headless_first_frame_marker(
    prev_frames: u64,
    total_frames: u64,
    headless: bool,
) -> bool {
    headless && prev_frames == 0 && total_frames > 0
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    pub codec: String,
    pub decoder_backend: String,
    pub width: u32,
    pub height: u32,
    pub video_units_submitted: u64,
    pub frames_decoded: u64,
    pub audio_packets_played: u64,
    pub connection_started: bool,
    pub terminated_code: Option<i32>,
    pub last_stage: String,
    pub last_stage_error: Option<i32>,
    pub rtt_ms: i32,
}

pub struct MacPlatformBridge {
    headless: bool,
    window_handle: AtomicUsize,
    video_format: AtomicI32,
    width: AtomicU32,
    height: AtomicU32,
    fps: AtomicU32,
    audio_sample_rate: AtomicU32,
    audio_channels: AtomicU32,
    video_units_submitted: Arc<AtomicU64>,
    video_bytes: Arc<AtomicU64>,
    frames_decoded: Arc<AtomicU64>,
    decode_errors: Arc<AtomicU64>,
    host_latency_100us: Arc<AtomicU32>,
    decode_time_us: Arc<AtomicU32>,
    audio_packets_played: Arc<AtomicU64>,
    audio_muted: Arc<AtomicBool>,
    vsync: AtomicBool,
    frame_pacing: AtomicBool,
    connection_started: AtomicBool,
    terminated: AtomicBool,
    terminated_code: AtomicI32,
    last_stage: AtomicI32,
    last_stage_error: AtomicI32,
    has_stage_error: AtomicBool,
    codec_name: Mutex<String>,
    decoder_backend: Mutex<String>,
}

impl MacPlatformBridge {
    pub fn new(headless: bool, window_handle: usize) -> Self {
        Self {
            headless,
            window_handle: AtomicUsize::new(window_handle),
            video_format: AtomicI32::new(0x0001),
            width: AtomicU32::new(0),
            height: AtomicU32::new(0),
            fps: AtomicU32::new(0),
            audio_sample_rate: AtomicU32::new(48_000),
            audio_channels: AtomicU32::new(2),
            video_units_submitted: Arc::new(AtomicU64::new(0)),
            video_bytes: Arc::new(AtomicU64::new(0)),
            frames_decoded: Arc::new(AtomicU64::new(0)),
            decode_errors: Arc::new(AtomicU64::new(0)),
            host_latency_100us: Arc::new(AtomicU32::new(0)),
            decode_time_us: Arc::new(AtomicU32::new(0)),
            audio_packets_played: Arc::new(AtomicU64::new(0)),
            audio_muted: Arc::new(AtomicBool::new(false)),
            vsync: AtomicBool::new(true),
            frame_pacing: AtomicBool::new(false),
            connection_started: AtomicBool::new(false),
            terminated: AtomicBool::new(false),
            terminated_code: AtomicI32::new(0),
            last_stage: AtomicI32::new(0),
            last_stage_error: AtomicI32::new(0),
            has_stage_error: AtomicBool::new(false),
            codec_name: Mutex::new("unknown".to_string()),
            decoder_backend: Mutex::new("unknown".to_string()),
        }
    }

    pub fn clear_window_handle(&self) {
        self.window_handle.store(0, Ordering::Release);
    }

    pub fn set_audio_muted(&self, muted: bool) {
        self.audio_muted.store(muted, Ordering::Release);
    }

    pub fn set_presentation_options(&self, vsync: bool, frame_pacing: bool) {
        self.vsync.store(vsync, Ordering::Release);
        self.frame_pacing.store(frame_pacing, Ordering::Release);
    }

    pub fn frames_decoded(&self) -> u64 {
        self.frames_decoded.load(Ordering::Acquire)
    }

    pub fn video_bytes(&self) -> u64 {
        self.video_bytes.load(Ordering::Relaxed)
    }

    pub fn decode_errors(&self) -> u64 {
        self.decode_errors.load(Ordering::Relaxed)
    }

    pub fn host_latency_ms(&self) -> f64 {
        self.host_latency_100us.load(Ordering::Relaxed) as f64 / 10.0
    }

    pub fn decode_time_ms(&self) -> f64 {
        self.decode_time_us.load(Ordering::Relaxed) as f64 / 1000.0
    }

    pub fn codec_short(&self) -> String {
        let raw = self
            .codec_name
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "unknown".to_string());
        match raw.as_str() {
            "hevc-videotoolbox" => "HEVC (VT)".to_string(),
            "h264-videotoolbox" => "H.264 (VT)".to_string(),
            "av1-videotoolbox" => "AV1 (VT)".to_string(),
            other => other.to_string(),
        }
    }

    pub fn audio_packets_played(&self) -> u64 {
        self.audio_packets_played.load(Ordering::Relaxed)
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (
            self.width.load(Ordering::Relaxed),
            self.height.load(Ordering::Relaxed),
        )
    }

    pub fn terminated_code(&self) -> Option<i32> {
        if self.terminated.load(Ordering::Acquire) {
            Some(self.terminated_code.load(Ordering::Acquire))
        } else {
            None
        }
    }

    pub fn snapshot(&self, rtt_ms: i32) -> SessionStats {
        let codec = self
            .codec_name
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "unknown".to_string());
        let decoder_backend = self
            .decoder_backend
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "unknown".to_string());
        SessionStats {
            codec,
            decoder_backend,
            width: self.width.load(Ordering::Relaxed),
            height: self.height.load(Ordering::Relaxed),
            video_units_submitted: self.video_units_submitted.load(Ordering::Relaxed),
            frames_decoded: self.frames_decoded.load(Ordering::Relaxed),
            audio_packets_played: self.audio_packets_played.load(Ordering::Relaxed),
            connection_started: self.connection_started.load(Ordering::Relaxed),
            terminated_code: self.terminated_code(),
            last_stage: stage_name(self.last_stage.load(Ordering::Relaxed)).to_string(),
            last_stage_error: self
                .has_stage_error
                .load(Ordering::Relaxed)
                .then(|| self.last_stage_error.load(Ordering::Relaxed)),
            rtt_ms,
        }
    }
}

const IDR_BACKOFF_BASE_MS: u64 = 500;
const IDR_BACKOFF_MAX_MS: u64 = 2_000;

struct IdrBackoff {
    last_request: Option<std::time::Instant>,
    consecutive_errors: u32,
}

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
            (IDR_BACKOFF_BASE_MS << shift).min(IDR_BACKOFF_MAX_MS),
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

struct MacVideoSink {
    decoder: VtDecoder,
    headless: bool,
    frame_pacing: bool,
    target_fps: u32,
    last_present: Option<std::time::Instant>,
    units_submitted: Arc<AtomicU64>,
    video_bytes: Arc<AtomicU64>,
    frames_decoded: Arc<AtomicU64>,
    decode_errors: Arc<AtomicU64>,
    host_latency_100us: Arc<AtomicU32>,
    decode_time_us: Arc<AtomicU32>,
    idr_backoff: IdrBackoff,
}

impl VideoSink for MacVideoSink {
    fn submit_decode_unit(
        &mut self,
        data: &[u8],
        unit_type: i32,
        _frame_number: i32,
        frame_type: i32,
        host_latency_100us: u16,
        _receive_time_ms: i64,
        _enqueue_time_ms: i64,
    ) -> i32 {
        self.units_submitted.fetch_add(1, Ordering::Relaxed);
        self.video_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
        if host_latency_100us > 0 {
            self.host_latency_100us
                .store(host_latency_100us as u32, Ordering::Relaxed);
        }
        match unit_type {
            BUFFER_TYPE_VPS => {
                self.decoder.push_param_set(1, data);
                0
            }
            BUFFER_TYPE_SPS => {
                self.decoder.push_param_set(2, data);
                0
            }
            BUFFER_TYPE_PPS => {
                self.decoder.push_param_set(3, data);
                0
            }
            BUFFER_TYPE_PICDATA => {
                if self.frame_pacing && !self.headless && self.target_fps > 0 {
                    let frame_interval =
                        std::time::Duration::from_nanos(1_000_000_000u64 / u64::from(self.target_fps));
                    if let Some(prev) = self.last_present {
                        let elapsed = prev.elapsed();
                        if elapsed < frame_interval {
                            let wait = (frame_interval - elapsed)
                                .min(std::time::Duration::from_millis(20));
                            if wait >= std::time::Duration::from_millis(1) {
                                std::thread::sleep(wait);
                            }
                        }
                    }
                    self.last_present = Some(std::time::Instant::now());
                }
                let t0 = std::time::Instant::now();
                match self.decoder.decode_picture(data) {
                    Ok(total) => {
                        let elapsed_us = t0.elapsed().as_micros().min(u32::MAX as u128) as u32;
                        self.decode_time_us.store(elapsed_us, Ordering::Relaxed);
                        let prev = self.frames_decoded.swap(total, Ordering::AcqRel);
                        if total > prev {
                            self.idr_backoff.reset();
                        }
                        let emit_marker = self.headless
                            || std::env::var_os("PIULINK_TEST_HEADLESS_LOOPBACK").is_some();
                        if should_emit_headless_first_frame_marker(prev, total, emit_marker) {
                            println!("{HEADLESS_FRAME_DECODED_MARKER}");
                            let _ = std::io::stdout().flush();
                        }
                        0
                    }
                    Err(code) => {
                        self.decode_errors.fetch_add(1, Ordering::Relaxed);
                        self.decoder.flush();
                        // Never report a failed IDR (frame_type == 1) as success, otherwise
                        // client-engine clears wait_idr and feeds P-frames with no reference.
                        if frame_type == 1 || self.idr_backoff.should_request(std::time::Instant::now()) {
                            eprintln!("PiuLinkStream: VideoToolbox decode error {code}, requesting IDR");
                            -1
                        } else {
                            0
                        }
                    }
                }
            }
            _ => 0,
        }
    }

    fn decoded_frame_count(&self) -> Option<u64> {
        let live = self.decoder.decoded_frames();
        let prev = self.frames_decoded.fetch_max(live, Ordering::AcqRel);
        Some(prev.max(live))
    }
}

struct MacAudioSink {
    headless: bool,
    sample_rate: u32,
    channels: u32,
    ring: Arc<AudioPlayoutRing>,
    output: Option<CoreAudioOutput>,
    next_reopen_at: Option<std::time::Instant>,
    reopen_backoff: std::time::Duration,
    fade_in_samples_remaining: usize,
    fade_in_samples_total: usize,
    packets_played: Arc<AtomicU64>,
    audio_muted: Arc<AtomicBool>,
}

impl MacAudioSink {
    fn try_open_output(&mut self) {
        if self.headless {
            return;
        }
        match CoreAudioOutput::open_pull(
            self.sample_rate,
            self.channels,
            Arc::clone(&self.ring),
        ) {
            Ok(out) => {
                let actual = out.actual_sample_rate();
                if actual > 0 {
                    self.ring.set_sample_rates(self.sample_rate, actual);
                }
                self.output = Some(out);
                self.next_reopen_at = None;
                self.reopen_backoff = std::time::Duration::from_millis(250);
                let ramp_frames = ((self.sample_rate / 100).max(240)) as usize;
                let total = ramp_frames.saturating_mul(self.channels.max(1) as usize);
                self.fade_in_samples_total = total;
                self.fade_in_samples_remaining = total;
            }
            Err(err) => {
                eprintln!("PiuLinkStream: CoreAudio open failed ({err}), will retry");
                self.output = None;
                self.next_reopen_at = Some(std::time::Instant::now() + self.reopen_backoff);
                self.reopen_backoff = (self.reopen_backoff * 2)
                    .min(std::time::Duration::from_secs(2));
            }
        }
    }
}

impl AudioSink for MacAudioSink {
    fn play_sample(&mut self, pcm: &[i16]) {
        if !self.headless {
            let needs_reopen = self
                .output
                .as_ref()
                .is_some_and(|out| out.take_reopen_requested());
            if needs_reopen {
                eprintln!("PiuLinkStream: CoreAudio default output changed, smoothly reopening AudioUnit");
                self.output = None;
                self.next_reopen_at = None;
                self.reopen_backoff = std::time::Duration::from_millis(250);
                let ramp_frames = ((self.sample_rate / 100).max(240)) as usize;
                let total = ramp_frames.saturating_mul(self.channels.max(1) as usize);
                self.fade_in_samples_total = total;
                self.fade_in_samples_remaining = total;
            }
            if self.output.is_none() {
                let due = self
                    .next_reopen_at
                    .is_none_or(|at| std::time::Instant::now() >= at);
                if due {
                    self.try_open_output();
                }
            }
            if self.audio_muted.load(Ordering::Acquire) {
                let silence = vec![0i16; pcm.len()];
                self.ring.push(&silence);
            } else if self.fade_in_samples_remaining > 0 && self.fade_in_samples_total > 0 {
                let mut ramped = pcm.to_vec();
                let total = self.fade_in_samples_total;
                for s in &mut ramped {
                    if self.fade_in_samples_remaining == 0 {
                        break;
                    }
                    let done = total - self.fade_in_samples_remaining;
                    let gain = done as f32 / total as f32;
                    *s = (f32::from(*s) * gain).round() as i16;
                    self.fade_in_samples_remaining -= 1;
                }
                self.ring.push(&ramped);
            } else {
                self.ring.push(pcm);
            }
        }
        self.packets_played.fetch_add(1, Ordering::Relaxed);
    }
}

impl ClientPlatformBridge for MacPlatformBridge {
    fn cl_stage_starting(&self, stage: i32) {
        self.last_stage.store(stage, Ordering::Release);
    }

    fn cl_stage_complete(&self, stage: i32) {
        self.last_stage.store(stage, Ordering::Release);
    }

    fn cl_stage_failed(&self, stage: i32, error_code: i32) {
        self.last_stage.store(stage, Ordering::Release);
        self.last_stage_error.store(error_code, Ordering::Release);
        self.has_stage_error.store(true, Ordering::Release);
        eprintln!(
            "PiuLinkStream: stage '{}' failed with code {error_code}",
            stage_name(stage)
        );
    }

    fn cl_connection_started(&self) {
        self.connection_started.store(true, Ordering::Release);
    }

    fn cl_connection_terminated_async(&self, error_code: i32) {
        self.terminated_code.store(error_code, Ordering::Release);
        self.terminated.store(true, Ordering::Release);
    }

    fn cl_rumble(&self, controller: u16, low_freq: u16, high_freq: u16) {
        crate::native::gamepad_rumble(controller, low_freq, high_freq);
    }
    fn cl_connection_status_update(&self, _status: i32) {}
    fn cl_set_hdr_mode(&self, _enabled: bool, _metadata_le_bytes: Option<&[u8]>) {}
    fn cl_rumble_triggers(&self, controller: u16, left: u16, right: u16) {
        crate::native::gamepad_rumble_triggers(controller, left, right);
    }
    fn cl_set_motion_event_state(&self, _controller: u16, _motion_type: u8, _report_rate_hz: u16) {}
    fn cl_set_controller_led(&self, _controller: u16, _r: u8, _g: u8, _b: u8) {}

    fn dr_setup(&self, video_format: i32, width: i32, height: i32, redraw_rate: i32) -> i32 {
        self.video_format.store(video_format, Ordering::Release);
        self.width.store(width.max(0) as u32, Ordering::Release);
        self.height.store(height.max(0) as u32, Ordering::Release);
        self.fps.store(redraw_rate.max(0) as u32, Ordering::Release);
        0
    }

    fn dr_start(&self) {}
    fn dr_stop(&self) {}
    fn dr_cleanup(&self) {}

    fn open_video_sink(&self) -> Option<Box<dyn VideoSink>> {
        let fmt = self.video_format.load(Ordering::Acquire);
        let w = self.width.load(Ordering::Acquire) as i32;
        let h = self.height.load(Ordering::Acquire) as i32;
        let win = self.window_handle.load(Ordering::Acquire);
        match VtDecoder::open(fmt, w, h, win) {
            Ok(decoder) => {
                let codec = decoder.codec_name().to_string();
                let backend = decoder.backend_name();
                if let Ok(mut name) = self.codec_name.lock() {
                    *name = codec.clone();
                }
                if let Ok(mut b) = self.decoder_backend.lock() {
                    *b = backend.to_string();
                }
                eprintln!(
                    "PiuLinkStream: stream.open codec={} width={} height={} fps={} decoderBackend={}",
                    codec,
                    w,
                    h,
                    self.fps.load(Ordering::Acquire),
                    backend,
                );
                Some(Box::new(MacVideoSink {
                    decoder,
                    headless: self.headless,
                    frame_pacing: self.frame_pacing.load(Ordering::Acquire)
                        && self.vsync.load(Ordering::Acquire),
                    target_fps: self.fps.load(Ordering::Acquire),
                    last_present: None,
                    units_submitted: Arc::clone(&self.video_units_submitted),
                    video_bytes: Arc::clone(&self.video_bytes),
                    frames_decoded: Arc::clone(&self.frames_decoded),
                    decode_errors: Arc::clone(&self.decode_errors),
                    host_latency_100us: Arc::clone(&self.host_latency_100us),
                    decode_time_us: Arc::clone(&self.decode_time_us),
                    idr_backoff: IdrBackoff::new(),
                }))
            }
            Err(err) => {
                eprintln!("PiuLinkStream: failed to open VideoToolbox decoder: {err}");
                None
            }
        }
    }

    fn ar_init(&self, audio_config: i32, sample_rate: i32, _samples_per_frame: i32) -> i32 {
        let channels = ((audio_config >> 8) & 0xFF).clamp(1, 8) as u32;
        self.audio_sample_rate
            .store(sample_rate.max(8000) as u32, Ordering::Release);
        self.audio_channels.store(channels, Ordering::Release);
        0
    }

    fn ar_start(&self) {}
    fn ar_stop(&self) {}
    fn ar_cleanup(&self) {}

    fn open_audio_sink(&self, _default_pcm_len: usize) -> Option<Box<dyn AudioSink>> {
        let rate = self.audio_sample_rate.load(Ordering::Acquire);
        let channels = self.audio_channels.load(Ordering::Acquire);
        let ring = Arc::new(AudioPlayoutRing::new(rate, rate, channels as usize));
        let mut sink = MacAudioSink {
            headless: self.headless,
            sample_rate: rate,
            channels,
            ring,
            output: None,
            next_reopen_at: None,
            reopen_backoff: std::time::Duration::from_millis(250),
            packets_played: Arc::clone(&self.audio_packets_played),
            audio_muted: Arc::clone(&self.audio_muted),
            fade_in_samples_remaining: 0,
            fade_in_samples_total: 0,
        };
        sink.try_open_output();
        Some(Box::new(sink))
    }
}

pub fn is_retryable_error(code: i32) -> bool {
    matches!(
        code,
        -100 | -101 | -408 | -410 | -411 | -500 | -501 | -502 | -503 | -508
    )
}

/// Classifies mid-stream termination codes (`cl_connection_terminated_async`) that warrant
/// automatic reconnect, including `-1` (unexpected ENet control disconnect).
pub fn is_retryable_termination(code: i32) -> bool {
    code == -1 || is_retryable_error(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_retryable_start_and_termination_errors() {
        for code in [-100, -101, -408, -410, -411, -500, -501, -502, -503, -508] {
            assert!(is_retryable_error(code));
            assert!(is_retryable_termination(code));
        }
        // -1 at startup is STAGE_PLATFORM_INIT (fatal), but mid-stream it is ENet control disconnect.
        assert!(!is_retryable_error(-1));
        assert!(is_retryable_termination(-1));
        for fatal in [0, -102, -103, -104, -401] {
            assert!(!is_retryable_error(fatal));
            assert!(!is_retryable_termination(fatal));
        }
    }

    #[test]
    fn emits_headless_first_frame_marker_only_once_after_first_decoded_frame() {
        assert!(!should_emit_headless_first_frame_marker(0, 0, true));
        assert!(!should_emit_headless_first_frame_marker(0, 1, false));
        assert!(should_emit_headless_first_frame_marker(0, 1, true));
        assert!(!should_emit_headless_first_frame_marker(1, 2, true));
        assert!(!should_emit_headless_first_frame_marker(2, 2, true));
    }
}
