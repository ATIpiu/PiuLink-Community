use crate::audio::{CountingAudioSink, PulseAudioSink};
use crate::ffmpeg::{DecodedFrame, FfmpegDecoder};
use piulink_client_engine::{
    net_utils::stage_name,
    platform::{AudioSink, ClientPlatformBridge, VideoSink},
    receive::{BUFFER_TYPE_PICDATA, BUFFER_TYPE_PPS, BUFFER_TYPE_SPS, BUFFER_TYPE_VPS},
};
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const FRAME_TYPE_IDR: i32 = 1;
const MAX_QUEUED_FRAMES: usize = 2;

pub type FrameQueue = Arc<Mutex<VecDeque<DecodedFrame>>>;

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

pub struct LinuxPlatformBridge {
    headless: bool,
    frame_queue: Option<FrameQueue>,
    video_format: AtomicI32,
    width: AtomicU32,
    height: AtomicU32,
    fps: AtomicU32,
    audio_sample_rate: AtomicU32,
    audio_channels: AtomicU32,
    video_units_submitted: Arc<AtomicU64>,
    frames_decoded: Arc<AtomicU64>,
    audio_packets_played: Arc<AtomicU64>,
    audio_muted: Arc<AtomicBool>,
    hdr_active: Arc<AtomicBool>,
    connection_started: AtomicBool,
    terminated: AtomicBool,
    terminated_code: AtomicI32,
    last_stage: AtomicI32,
    last_stage_error: AtomicI32,
    has_stage_error: AtomicBool,
    codec_name: Mutex<String>,
    decoder_backend: Mutex<String>,
}

impl LinuxPlatformBridge {
    pub fn new(headless: bool, frame_queue: Option<FrameQueue>) -> Self {
        Self {
            headless,
            frame_queue,
            video_format: AtomicI32::new(0x0001),
            width: AtomicU32::new(0),
            height: AtomicU32::new(0),
            fps: AtomicU32::new(0),
            audio_sample_rate: AtomicU32::new(48_000),
            audio_channels: AtomicU32::new(2),
            video_units_submitted: Arc::new(AtomicU64::new(0)),
            frames_decoded: Arc::new(AtomicU64::new(0)),
            audio_packets_played: Arc::new(AtomicU64::new(0)),
            audio_muted: Arc::new(AtomicBool::new(false)),
            hdr_active: Arc::new(AtomicBool::new(false)),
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

    pub fn frames_decoded(&self) -> u64 {
        self.frames_decoded.load(Ordering::Acquire)
    }

    pub fn audio_packets_played(&self) -> u64 {
        self.audio_packets_played.load(Ordering::Acquire)
    }

    pub fn toggle_mute(&self) -> bool {
        !self.audio_muted.fetch_xor(true, Ordering::AcqRel)
    }

    pub fn is_muted(&self) -> bool {
        self.audio_muted.load(Ordering::Acquire)
    }

    pub fn is_terminated(&self) -> bool {
        self.terminated.load(Ordering::Acquire)
    }

    pub fn terminated_code(&self) -> Option<i32> {
        if self.is_terminated() {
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

struct LinuxVideoSink {
    decoder: FfmpegDecoder,
    convert_to_bgrx: bool,
    hdr_active: Arc<AtomicBool>,
    frame_queue: Option<FrameQueue>,
    units_submitted: Arc<AtomicU64>,
    frames_decoded: Arc<AtomicU64>,
    idr_backoff: IdrBackoff,
}

impl VideoSink for LinuxVideoSink {
    fn submit_decode_unit(
        &mut self,
        data: &[u8],
        unit_type: i32,
        _frame_number: i32,
        frame_type: i32,
        _host_latency_100us: u16,
        _receive_time_ms: i64,
        _enqueue_time_ms: i64,
    ) -> i32 {
        self.units_submitted.fetch_add(1, Ordering::Relaxed);
        match unit_type {
            BUFFER_TYPE_VPS | BUFFER_TYPE_SPS | BUFFER_TYPE_PPS => {
                self.decoder.push_csd(data);
                0
            }
            BUFFER_TYPE_PICDATA => {
                let hdr = self.hdr_active.load(Ordering::Acquire);
                match self.decoder.decode_picture(data, self.convert_to_bgrx, hdr) {
                    Ok(frames) => {
                        if !frames.is_empty() {
                            self.idr_backoff.reset();
                        }
                        for frame in frames {
                            self.frames_decoded.fetch_add(1, Ordering::Release);
                            if let Some(queue) = &self.frame_queue {
                                if let Ok(mut q) = queue.lock() {
                                    // Drop oldest stale frame when full so low-latency presentation
                                    // always sees the newest decoded frame.
                                    while q.len() >= MAX_QUEUED_FRAMES {
                                        q.pop_front();
                                    }
                                    q.push_back(frame);
                                }
                            }
                        }
                        0
                    }
                    Err(err) => {
                        self.decoder.flush();
                        let is_idr = frame_type == FRAME_TYPE_IDR;
                        if is_idr || self.idr_backoff.should_request(std::time::Instant::now()) {
                            eprintln!(
                                "piulink-linux-player: decode error {err} (idr={is_idr}), requesting IDR"
                            );
                            -1
                        } else {
                            0
                        }
                    }
                }
            }
            _ => {
                self.decoder.push_csd(data);
                0
            }
        }
    }

    fn decoded_frame_count(&self) -> Option<u64> {
        Some(self.frames_decoded.load(Ordering::Acquire))
    }
}

impl ClientPlatformBridge for LinuxPlatformBridge {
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
            "piulink-linux-player: stage '{}' failed with code {error_code}",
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
        crate::rumble::set_rumble(controller, low_freq, high_freq);
    }

    fn cl_connection_status_update(&self, _status: i32) {}

    fn cl_set_hdr_mode(&self, enabled: bool, _metadata_le_bytes: Option<&[u8]>) {
        self.hdr_active.store(enabled, Ordering::Release);
    }

    fn cl_rumble_triggers(&self, controller: u16, left: u16, right: u16) {
        crate::rumble::set_rumble_triggers(controller, left, right);
    }

    fn cl_set_motion_event_state(&self, _controller: u16, _motion_type: u8, _report_rate_hz: u16) {
    }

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
        match FfmpegDecoder::open_for_video_format(fmt) {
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
                    "piulink-linux-player: stream.open codec={} width={} height={} fps={} decoderBackend={}",
                    codec,
                    self.width.load(Ordering::Acquire),
                    self.height.load(Ordering::Acquire),
                    self.fps.load(Ordering::Acquire),
                    backend,
                );
                Some(Box::new(LinuxVideoSink {
                    decoder,
                    convert_to_bgrx: !self.headless,
                    hdr_active: Arc::clone(&self.hdr_active),
                    frame_queue: self.frame_queue.clone(),
                    units_submitted: Arc::clone(&self.video_units_submitted),
                    frames_decoded: Arc::clone(&self.frames_decoded),
                    idr_backoff: IdrBackoff::new(),
                }))
            }
            Err(err) => {
                eprintln!("piulink-linux-player: failed to open FFmpeg decoder: {err}");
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
        if self.headless {
            return Some(Box::new(CountingAudioSink::new(Arc::clone(
                &self.audio_packets_played,
            ))));
        }
        let rate = self.audio_sample_rate.load(Ordering::Acquire);
        let channels = self.audio_channels.load(Ordering::Acquire) as u8;
        match PulseAudioSink::open(
            rate,
            channels,
            Arc::clone(&self.audio_packets_played),
            Arc::clone(&self.audio_muted),
        ) {
            Ok(sink) => Some(Box::new(sink)),
            Err(err) => {
                eprintln!(
                    "piulink-linux-player: PulseAudio unavailable ({err}), falling back to silent sink"
                );
                Some(Box::new(CountingAudioSink::new(Arc::clone(
                    &self.audio_packets_played,
                ))))
            }
        }
    }
}

/// Classifies whether a session startup error code is retryable (exit code 10).
pub fn is_retryable_error(code: i32) -> bool {
    matches!(
        code,
        -100 | -101 | -408 | -410 | -411 | -500 | -501 | -502 | -503 | -508
    )
}

/// Classifies whether a mid-stream termination code is retryable (exit code 10),
/// including `-1` (unexpected ENet control disconnect).
pub fn is_retryable_termination(code: i32) -> bool {
    code == -1 || is_retryable_error(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_retryable_session_errors() {
        for code in [-100, -101, -408, -410, -411, -500, -501, -502, -503, -508] {
            assert!(is_retryable_error(code));
            assert!(is_retryable_termination(code));
        }
        assert!(!is_retryable_error(-1));
        assert!(is_retryable_termination(-1));
        assert!(!is_retryable_error(0));
        assert!(!is_retryable_termination(0));
        assert!(!is_retryable_error(-401));
        assert!(!is_retryable_termination(-401));
        assert!(!is_retryable_termination(-104));
    }

    #[test]
    fn bridge_records_stages_and_stats() {
        let bridge = LinuxPlatformBridge::new(true, None);
        bridge.cl_stage_starting(4);
        bridge.cl_stage_complete(4);
        bridge.dr_setup(0x0001, 1920, 1080, 60);
        bridge.cl_connection_started();
        let snap = bridge.snapshot(12);
        assert_eq!(snap.width, 1920);
        assert_eq!(snap.height, 1080);
        assert!(snap.connection_started);
        assert_eq!(snap.rtt_ms, 12);
        assert_eq!(snap.decoder_backend, "unknown");
        assert!(snap.terminated_code.is_none());
    }

    #[test]
    fn idr_backoff_throttles_repeated_errors_and_resets() {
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
