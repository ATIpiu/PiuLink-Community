use crate::{
    audio::Audio,
    control::{wildcard, Control, NegotiatedControl},
    input::TextTransfer,
    BitrateSample, Channel, Decoder, Decoder444, Input, Nv12Frame, P010Decoder,
    P010Frame, Packed444Format, Packed444Frame, ReceiveEvent, SetupRequest, VideoProfile,
    VideoReceiver,
};
use std::{
    collections::VecDeque,
    io,
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicI8, AtomicU32, AtomicU64, AtomicU8, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const VIDEO_TIMEOUT: Duration = Duration::from_secs(20);
const MEDIA_POLL: Duration = Duration::from_millis(1);
const MEDIA_PING: Duration = Duration::from_millis(500);
const RETRY_IDR: Duration = Duration::from_millis(250);
const IDR_DEBOUNCE: Duration = Duration::from_millis(120);
const PENDING_FRAME_TIMEOUT: Duration = Duration::from_millis(120);
const PENDING_HDR_TIMEOUT: Duration = Duration::from_millis(1500);
const PENDING_HDR_MAX_FRAMES: usize = 90;
const RATE_SAMPLE: Duration = Duration::from_secs(1);
const HDR_STATUS: u16 = 0x010e;
// Hold short P2P network bursts without dropping an interframe and triggering
// a full GOP stall waiting for the next IDR.
const DECODE_QUEUE_CAPACITY: usize = 16;
const NO_DECODED_FRAME_MS: u64 = u64::MAX;
const OVERLOAD_DROP_WINDOW: Duration = Duration::from_secs(5);
const OVERLOAD_DROP_THRESHOLD: usize = 2;
const OVERLOAD_CONSECUTIVE_SAMPLES: u32 = 2;
const DECODE_BOTTLENECK_LOG_INTERVAL: Duration = Duration::from_secs(5);
const OVERLOAD_LOW_LOSS_PERCENT: f32 = 1.0;
const OVERLOAD_FPS_HEADROOM_FACTOR: f32 = 1.15;
const OVERLOAD_MIN_FPS_CAP: u16 = 30;
const OVERLOAD_MAX_PFRAME_GRACE_MS: u32 = 25;
const OVERLOAD_IDR_COOLDOWN_STEPS: [Duration; 4] = [
    Duration::from_millis(250),
    Duration::from_millis(400),
    Duration::from_millis(600),
    Duration::from_millis(800),
];

#[derive(Debug)]
struct DecodeOverloadState {
    target_fps: u16,
    frame_budget_ms: f32,
    recent_drops: VecDeque<Instant>,
    over_budget_samples: u32,
    last_decode_ms: Option<f32>,
    last_network_loss_percent: Option<f32>,
    last_bottleneck_log: Option<Instant>,
    backoff_level: usize,
    consecutive_gap_idrs: u32,
    applied_fps_cap: Option<u16>,
}

impl DecodeOverloadState {
    fn new(fps: u16) -> Self {
        let target_fps = fps.max(1);
        Self {
            target_fps,
            frame_budget_ms: 1000.0 / f32::from(target_fps),
            recent_drops: VecDeque::new(),
            over_budget_samples: 0,
            last_decode_ms: None,
            last_network_loss_percent: None,
            last_bottleneck_log: None,
            backoff_level: 0,
            consecutive_gap_idrs: 0,
            applied_fps_cap: None,
        }
    }

    /// Computes a sustainable FPS cap below `target_fps` when the decoder is consistently
    /// over budget under low network loss (GH#37 >60 FPS decode overload avalanche).
    fn recommended_fps_cap(&self) -> Option<u16> {
        if self.target_fps <= OVERLOAD_MIN_FPS_CAP || !self.low_network_loss() {
            return None;
        }
        let decode_ms = self.last_decode_ms?;
        if !decode_ms.is_finite() || decode_ms <= self.frame_budget_ms {
            return None;
        }
        if self.over_budget_samples < OVERLOAD_CONSECUTIVE_SAMPLES
            && self.recent_drops.len() < OVERLOAD_DROP_THRESHOLD
        {
            return None;
        }
        let raw_cap = (1000.0 / (decode_ms * OVERLOAD_FPS_HEADROOM_FACTOR)).floor() as u16;
        let stepped = match raw_cap {
            0..=37 => 30,
            38..=52 => 45,
            53..=75 => 60,
            76..=105 => 90,
            _ => 120,
        };
        let cap = stepped.max(OVERLOAD_MIN_FPS_CAP);
        (cap < self.target_fps).then_some(cap)
    }

    /// Applies a lower sustainable FPS cap once per step-down and returns the newly applied cap.
    fn maybe_apply_fps_cap(&mut self) -> Option<u16> {
        let cap = self.recommended_fps_cap()?;
        if self.applied_fps_cap.is_none_or(|prev| cap < prev) {
            self.applied_fps_cap = Some(cap);
            self.frame_budget_ms = 1000.0 / f32::from(cap);
            return Some(cap);
        }
        None
    }

    /// Returns how long `enqueue_decode_unit` should wait for a free decode queue slot
    /// before dropping a frame and forcing a full-GOP IDR stall.
    /// Under low-loss decode overload, waiting ~1 decode frame time lets the hardware
    /// decoder drain a slot cleanly instead of triggering a queue-full -> drop-P -> wait-IDR avalanche.
    fn enqueue_grace_ms(&mut self, is_keyframe: bool, now: Instant) -> u32 {
        if is_keyframe {
            return 20;
        }
        if self.is_overloaded(now) {
            let decode_wait = self
                .last_decode_ms
                .filter(|ms| ms.is_finite() && *ms > 0.0)
                .map(|ms| ms.ceil() as u32)
                .unwrap_or(16);
            decode_wait.clamp(8, OVERLOAD_MAX_PFRAME_GRACE_MS)
        } else {
            5
        }
    }

    fn receiver_gap_cooldown(&self) -> Duration {
        match self.consecutive_gap_idrs {
            0 => IDR_DEBOUNCE,
            1 => Duration::from_millis(260),
            2 => Duration::from_millis(520),
            _ => Duration::from_millis(1_000),
        }
    }

    fn record_receiver_gap_idr(&mut self) {
        self.consecutive_gap_idrs = self.consecutive_gap_idrs.saturating_add(1);
    }

    fn reset_receiver_gap_idr(&mut self) {
        self.consecutive_gap_idrs = 0;
    }

    fn prune_drops(&mut self, now: Instant) {
        while let Some(&front) = self.recent_drops.front() {
            if now.saturating_duration_since(front) > OVERLOAD_DROP_WINDOW {
                self.recent_drops.pop_front();
            } else {
                break;
            }
        }
    }

    fn low_network_loss(&self) -> bool {
        self.last_network_loss_percent
            .is_none_or(|loss| loss < OVERLOAD_LOW_LOSS_PERCENT)
    }

    fn record_queue_drop(&mut self, now: Instant) {
        self.prune_drops(now);
        self.recent_drops.push_back(now);
        if self.recent_drops.len() > OVERLOAD_DROP_THRESHOLD && self.low_network_loss() {
            self.backoff_level = (self.backoff_level + 1).min(OVERLOAD_IDR_COOLDOWN_STEPS.len() - 1);
        }
    }

    fn record_sample(
        &mut self,
        decode_ms: Option<f32>,
        network_loss_percent: Option<f32>,
        now: Instant,
    ) -> bool {
        self.prune_drops(now);
        self.last_decode_ms = decode_ms;
        self.last_network_loss_percent = network_loss_percent;

        let measured_low_loss =
            network_loss_percent.is_some_and(|loss| loss < OVERLOAD_LOW_LOSS_PERCENT);
        let over_budget = decode_ms.is_some_and(|ms| ms > self.frame_budget_ms);

        if measured_low_loss && over_budget {
            self.over_budget_samples = self.over_budget_samples.saturating_add(1);
        } else {
            self.over_budget_samples = 0;
            if self.recent_drops.is_empty()
                || (measured_low_loss && decode_ms.is_some_and(|ms| ms <= self.frame_budget_ms))
            {
                self.backoff_level = 0;
            }
        }

        if self.over_budget_samples >= OVERLOAD_CONSECUTIVE_SAMPLES
            && self.last_bottleneck_log.is_none_or(|last| {
                now.saturating_duration_since(last) >= DECODE_BOTTLENECK_LOG_INTERVAL
            })
        {
            self.last_bottleneck_log = Some(now);
            return true;
        }
        false
    }

    fn is_overloaded(&mut self, now: Instant) -> bool {
        self.prune_drops(now);
        let drop_overload = self.recent_drops.len() >= OVERLOAD_DROP_THRESHOLD;
        let latency_overload = self.over_budget_samples >= OVERLOAD_CONSECUTIVE_SAMPLES;
        (drop_overload || latency_overload) && self.low_network_loss()
    }

    fn idr_cooldown(&mut self, now: Instant) -> Duration {
        if self.is_overloaded(now) {
            OVERLOAD_IDR_COOLDOWN_STEPS[self.backoff_level.min(OVERLOAD_IDR_COOLDOWN_STEPS.len() - 1)]
        } else {
            IDR_DEBOUNCE
        }
    }

    fn retry_idr_interval(&mut self, now: Instant) -> Duration {
        if self.is_overloaded(now) {
            self.idr_cooldown(now).max(RETRY_IDR)
        } else {
            RETRY_IDR
        }
    }
}

fn codec_name(codec: crate::Codec) -> &'static str {
    match codec {
        crate::Codec::H264 => "h264",
        crate::Codec::Hevc => "hevc",
        crate::Codec::Av1 => "av1",
    }
}

pub(crate) fn trace_playback_event(event: &str, detail: &str) {
    trace_playback_record(event, detail, None);
}

fn trace_stream_open(
    profile: VideoProfile,
    request: &SetupRequest<'_>,
    backend: &'static str,
    reason: &str,
) {
    let codec = codec_name(profile.codec());
    let detail = format!(
        "codec={codec} {}x{}@{} backend={backend} reason={reason}",
        request.width, request.height, request.fps
    );
    let mut extra = serde_json::Map::new();
    extra.insert("codec".into(), serde_json::json!(codec));
    extra.insert("width".into(), serde_json::json!(request.width));
    extra.insert("height".into(), serde_json::json!(request.height));
    extra.insert("fps".into(), serde_json::json!(request.fps));
    extra.insert("decoderBackend".into(), serde_json::json!(backend));
    extra.insert("reason".into(), serde_json::json!(reason));
    trace_playback_record("stream.open", &detail, Some(extra));
}

fn trace_decode_bottleneck(
    decode_ms: f32,
    frame_budget_ms: f32,
    network_loss_percent: f32,
    recent_drops: usize,
    backoff_ms: u64,
) {
    let detail = format!(
        "decodeMs={decode_ms:.1} budgetMs={frame_budget_ms:.1} networkLoss={network_loss_percent:.2}% recentDrops={recent_drops} backoffMs={backoff_ms}"
    );
    let mut extra = serde_json::Map::new();
    extra.insert("decodeMs".into(), serde_json::json!(decode_ms));
    extra.insert("frameBudgetMs".into(), serde_json::json!(frame_budget_ms));
    extra.insert("networkLoss".into(), serde_json::json!(network_loss_percent));
    extra.insert("recentDrops".into(), serde_json::json!(recent_drops));
    extra.insert("idrBackoffMs".into(), serde_json::json!(backoff_ms));
    trace_playback_record("decode.bottleneck", &detail, Some(extra));
}

fn trace_playback_record(
    event: &str,
    detail: &str,
    extra: Option<serde_json::Map<String, serde_json::Value>>,
) {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    static ENABLED: AtomicBool = AtomicBool::new(false);
    static LAST_CHECK_MS: AtomicU64 = AtomicU64::new(0);
    const RECHECK_MS: u64 = 2000;

    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let last = LAST_CHECK_MS.load(Ordering::Relaxed);
    let enabled = if last == 0 || ts_ms.saturating_sub(last) >= RECHECK_MS {
        LAST_CHECK_MS.store(ts_ms, Ordering::Relaxed);
        let now_enabled = std::env::var("PIULINK_STREAM_TRACE")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "on" | "ON"))
            || std::env::var_os("LOCALAPPDATA")
                .map(|base| {
                    std::path::PathBuf::from(base)
                        .join("ATIPiu Labs")
                        .join("PiuLink Client")
                        .join("debug-trace.flag")
                        .exists()
                })
                .unwrap_or(false);
        ENABLED.store(now_enabled, Ordering::Relaxed);
        now_enabled
    } else {
        ENABLED.load(Ordering::Relaxed)
    };
    if !enabled {
        return;
    }
    let mut obj = serde_json::Map::new();
    obj.insert("tsMs".into(), serde_json::json!(ts_ms));
    obj.insert("event".into(), serde_json::json!(event));
    obj.insert("detail".into(), serde_json::json!(detail));
    if let Some(extra) = extra {
        obj.extend(extra);
    }
    let line = serde_json::Value::Object(obj).to_string();
    append_stream_trace_line(&line);
}

const MAX_TRACE_BYTES: u64 = 10 * 1024 * 1024;

/// Process-wide serializer for `stream-trace-<pid>.jsonl` writes and `.jsonl.1`
/// rotation so concurrent writers (playback loop + UI/telemetry hooks) never
/// clobber or interleave partial records.
static TRACE_WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn append_stream_trace_line_to(path: &std::path::Path, line: &str, max_bytes: u64) {
    let _guard = TRACE_WRITE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    static TRACE_ERROR_REPORTED: AtomicBool = AtomicBool::new(false);
    let report_trace_err = |op: &str, err: &dyn std::fmt::Display| {
        if !TRACE_ERROR_REPORTED.swap(true, Ordering::AcqRel) {
            eprintln!(
                "[piulink-windows-player] WARN: stream trace {op} failed ({}): {err}",
                path.display()
            );
        }
    };
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            report_trace_err("create_dir_all", &err);
            return;
        }
    }
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() >= max_bytes {
            let rotated = path.with_extension("jsonl.1");
            if let Err(err) = std::fs::remove_file(&rotated) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    report_trace_err("remove rotated", &err);
                }
            }
            if let Err(err) = std::fs::rename(path, &rotated) {
                report_trace_err("rotate", &err);
            }
        }
    }
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(mut file) => {
            use std::io::Write;
            if let Err(err) = writeln!(file, "{line}") {
                report_trace_err("write", &err);
            }
        }
        Err(err) => report_trace_err("open", &err),
    }
}

/// Appends one serialized JSONL line to this process's `stream-trace-<pid>.jsonl`
/// under the shared process-wide trace lock.
pub fn append_stream_trace_line(line: &str) {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let path = std::path::PathBuf::from(base)
        .join("ATIPiu Labs")
        .join("PiuLink Client")
        .join("logs")
        .join(format!("stream-trace-{}.jsonl", std::process::id()));
    append_stream_trace_line_to(&path, line, MAX_TRACE_BYTES);
}

#[derive(Clone, Copy)]
pub enum StartupPhase {
    Negotiating,
    WaitingForVideo,
}

pub trait PlaybackHooks {
    fn frame(&mut self, frame: Nv12Frame) -> io::Result<()>;

    fn yuv444_supported(&self) -> bool {
        false
    }

    fn yuv444_frame(&mut self, _frame: Packed444Frame) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "YUV 4:4:4 presentation is unavailable",
        ))
    }

    fn hdr_supported(&self) -> bool {
        false
    }

    fn hdr_fallback_to_sdr(&self) -> bool {
        false
    }

    fn notice(&mut self, _message: &str) {}

    fn gpu_frames_ready(&self) -> bool {
        false
    }

    fn hdr_frame(&mut self, _frame: P010Frame) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "HDR presentation is unavailable",
        ))
    }

    fn startup(&mut self, _phase: StartupPhase) {}
    fn negotiated_video(&mut self, _profile: VideoProfile) {}
    fn decoder_backend(&mut self, _backend: &'static str) {}
    fn wants_foundation_microphone(&self) -> bool { false }
    fn negotiated_microphone(&mut self, _port: Option<u16>) {}
    fn service_presentation(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn bitrate_sample(&mut self, _sample: BitrateSample) {}

    fn muted(&self) -> bool {
        false
    }

    fn control(&mut self, _kind: u16, _payload: &[u8]) {}

    fn input(&mut self) -> Option<Input> {
        None
    }
}

fn resolve_effective_hdr(
    request: &SetupRequest<'_>,
    hooks: &mut impl PlaybackHooks,
) -> io::Result<bool> {
    if request.hdr && !hooks.hdr_supported() {
        if hooks.hdr_fallback_to_sdr() {
            hooks.notice("当前显示器未开启 HDR，已自动平滑切换为 SDR 串流");
            return Ok(false);
        }
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The local display cannot present the requested HDR stream",
        ));
    }
    Ok(request.hdr)
}

/// Run negotiated media on a worker thread. The supplied callbacks own presentation.
pub fn play(
    request: &SetupRequest<'_>,
    stopped: &AtomicBool,
    hooks: &mut impl PlaybackHooks,
) -> io::Result<()> {
    let effective_hdr = resolve_effective_hdr(request, hooks)?;
    let effective_request = SetupRequest {
        peer: request.peer,
        session_url: request.session_url,
        key: request.key,
        key_id: request.key_id,
        version: request.version,
        width: request.width,
        height: request.height,
        fps: request.fps,
        bitrate_kbps: request.bitrate_kbps,
        channels: request.channels,
        codec: request.codec,
        hdr: effective_hdr,
        yuv444: request.yuv444,
        server_codec_modes: request.server_codec_modes,
        local: request.local,
        full_color_range: request.full_color_range,
    };
    let request = &effective_request;
    let profile = request.video_profile()?;
    if profile.packed_444().is_some() && !hooks.yuv444_supported() {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The local player cannot present YUV 4:4:4",
        ));
    }
    let _timer_guard = TimerResolutionGuard::new(1);
    hooks.startup(StartupPhase::Negotiating);
    let setup = crate::rtsp::negotiate_with_microphone(request, stopped, hooks.wants_foundation_microphone())?;
    hooks.negotiated_microphone(setup.microphone_port);
    hooks.negotiated_video(setup.video_profile);
    let hdr = setup.video_profile.bit_depth() == 10;
    let control_protocol = NegotiatedControl::select(request.version, setup.encryption)?;
    let mut audio = MediaSocket::open(setup.audio)?;
    let audio_key = (setup.encryption & 4 != 0).then_some((request.key, request.key_id));
    audio.ping()?;
    let modern = request.version[3] < 0;
    let mut control = Control::connect(
        setup.control,
        setup.control_data,
        request.key,
        request.key_id,
        control_protocol,
        stopped,
    )?;
    let key = (setup.encryption & 2 != 0).then_some(request.key);
    let receiver =
        VideoReceiver::for_codec(key, setup.packet_size, request.version, profile.codec())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Invalid negotiated media size")
            })?;
    control.enable_haptics()?;
    hooks.startup(StartupPhase::WaitingForVideo);

    let host_hdr_state = Arc::new(AtomicI8::new(-1));
    let mut host_hdr = None;
    let mut pending_hdr = PendingHdrGate::default();
    let mut text = None::<TextTransfer>;
    struct HdrMetadataGuard;
    impl Drop for HdrMetadataGuard {
        fn drop(&mut self) {
            crate::presentation::set_active_hdr10_metadata(None);
        }
    }
    let _hdr_metadata_guard = HdrMetadataGuard;

    let video_channel = setup.video;
    let worker_hdr = Arc::clone(&host_hdr_state);
    let (video_tx, video_rx) = mpsc::channel::<VideoEvent>();
    let worker_stop = Arc::new(AtomicBool::new(false));
    let audio_muted = Arc::new(AtomicBool::new(hooks.muted()));
    struct StopGuard<'a>(&'a AtomicBool);
    impl Drop for StopGuard<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    thread::scope(|scope| {
        let _stop_guard = StopGuard(&worker_stop);
        let hdr_flag = hdr;
        let version0 = request.version;
        let worker_stopped = stopped;
        let local_stop = &worker_stop;

        // Dedicated audio receive + Opus decode + WASAPI output thread so the main
        // loop wakes immediately on video events without stalling in `audio.receive()`.
        let audio_tx = video_tx.clone();
        let audio_muted_worker = Arc::clone(&audio_muted);
        let audio_channels = request.channels;
        let audio_payload = setup.audio_payload.as_str();
        scope.spawn(move || {
            let mut audio = audio;
            let mut backoff_ms = 500u64;
            let mut notified = false;
            while !worker_stopped.load(Ordering::Acquire) && !local_stop.load(Ordering::Acquire) {
                let run = (|| -> io::Result<()> {
                    let mut audio_output = Audio::open(audio_channels, audio_payload, audio_key)?;
                    let mut last_audio_ping = Instant::now();
                    let mut audio_data = [0u8; 4096];
                    if notified {
                        notified = false;
                        backoff_ms = 500;
                        let _ = audio_tx.send(VideoEvent::Notice(
                            "本地音频通道已恢复正常".to_string(),
                        ));
                    }
                    while !worker_stopped.load(Ordering::Acquire)
                        && !local_stop.load(Ordering::Acquire)
                    {
                        if last_audio_ping.elapsed() >= MEDIA_PING {
                            audio.ping()?;
                            last_audio_ping = Instant::now();
                        }
                        if let Some(first_size) = audio.receive(&mut audio_data)? {
                            audio_output.push(
                                &audio_data[..first_size],
                                audio_muted_worker.load(Ordering::Relaxed),
                            );
                            for _ in 0..7 {
                                if worker_stopped.load(Ordering::Acquire)
                                    || local_stop.load(Ordering::Acquire)
                                {
                                    break;
                                }
                                match audio.receive(&mut audio_data)? {
                                    Some(size) => {
                                        audio_output.push(
                                            &audio_data[..size],
                                            audio_muted_worker.load(Ordering::Relaxed),
                                        );
                                    }
                                    None => break,
                                }
                            }
                        } else {
                            audio.wait_readable(MEDIA_POLL);
                        }
                    }
                    Ok(())
                })();
                match run {
                    Ok(()) => break,
                    Err(err) => {
                        eprintln!(
                            "[piulink-windows-player] audio stream worker error (continuing video): {err}"
                        );
                        if !notified {
                            notified = true;
                            let _ = audio_tx.send(VideoEvent::Notice(
                                "本地音频通道异常，正在后台静默重连（视频与控制不受影响）"
                                    .to_string(),
                            ));
                        }
                        let wait = Duration::from_millis(backoff_ms);
                        backoff_ms = (backoff_ms * 2).min(5000);
                        let until = Instant::now() + wait;
                        while Instant::now() < until
                            && !worker_stopped.load(Ordering::Acquire)
                            && !local_stop.load(Ordering::Acquire)
                        {
                            thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
            }
        });

        let session_started = Instant::now();
        let decode_needs_idr = Arc::new(AtomicU8::new(0));
        let decode_us_total = Arc::new(AtomicU64::new(0));
        let decode_frame_count = Arc::new(AtomicU32::new(0));
        let last_decoded_ms = Arc::new(AtomicU64::new(NO_DECODED_FRAME_MS));
        let gpu_zero_copy = Arc::new(AtomicBool::new(hooks.gpu_frames_ready()));
        let (decode_tx, decode_rx) = mpsc::sync_channel::<DecodeUnit>(DECODE_QUEUE_CAPACITY);

        // Dedicated video decoder thread so synchronous D3D11 Map(READ) never stalls
        // UDP socket burst draining.
        let dec_video_tx = video_tx.clone();
        let dec_video_tx_err = video_tx.clone();
        let dec_hdr = Arc::clone(&worker_hdr);
        let dec_needs_idr = Arc::clone(&decode_needs_idr);
        let dec_us_total = Arc::clone(&decode_us_total);
        let dec_frame_count = Arc::clone(&decode_frame_count);
        let dec_last_ms = Arc::clone(&last_decoded_ms);
        let dec_gpu_zero_copy = Arc::clone(&gpu_zero_copy);
        scope.spawn(move || {
            let run = || -> io::Result<()> {
                let mut decoder = SessionDecoder::open(profile, request, true).map_err(|error| {
                    if profile.packed_444().is_some() {
                        io::Error::new(
                            io::ErrorKind::Unsupported,
                            format!("No compatible Windows 4:4:4 decoder: {error}"),
                        )
                    } else {
                        io::Error::other(error)
                    }
                })?;
                trace_stream_open(profile, request, decoder.backend_name(), "initial");
                let _ = dec_video_tx.send(VideoEvent::DecoderBackend(decoder.backend_name()));
                let mut consecutive_decode_errors = 0u32;
                let mut dxgi_recovery = DxgiRecoveryState::default();
                let mut last_dec_idr: Option<Instant> = None;
                let mut wait_idr = false;
                while let Ok(unit) = decode_rx.recv() {
                    if worker_stopped.load(Ordering::Acquire)
                        || local_stop.load(Ordering::Acquire)
                    {
                        break;
                    }
                    if decoder.shared_device_epoch_mismatch() {
                        let now = Instant::now();
                        let replacement = recover_mf_d3d11_decoder(
                            true,
                            &mut dxgi_recovery,
                            now,
                            || SessionDecoder::open(profile, request, true),
                            || SessionDecoder::open(profile, request, false),
                        )?;
                        trace_stream_open(
                            profile,
                            request,
                            replacement.backend_name(),
                            "shared_device_epoch_rebuild",
                        );
                        let _ = dec_video_tx
                            .send(VideoEvent::DecoderBackend(replacement.backend_name()));
                        decoder = replacement;
                        consecutive_decode_errors = 0;
                        wait_idr = !unit.keyframe;
                        request_decoder_keyframe(
                            &dec_needs_idr,
                            &dec_video_tx,
                            &mut last_dec_idr,
                            now,
                        );
                        if wait_idr {
                            continue;
                        }
                    }
                    if unit.keyframe {
                        wait_idr = false;
                    } else if wait_idr {
                        continue;
                    }
                    decoder.set_zero_copy(dec_gpu_zero_copy.load(Ordering::Acquire));
                    let decode_started = Instant::now();
                    let decoded = match decoder.push(&unit.bytes, unit.timestamp) {
                        Ok(decoded) => {
                            consecutive_decode_errors = 0;
                            record_decode_timing(
                                decode_started.elapsed(),
                                decoded.frame_count(),
                                &dec_us_total,
                                &dec_frame_count,
                            );
                            decoded
                        }
                        Err(error)
                            if profile.packed_444().is_some()
                                && error.code()
                                    == windows::Win32::Media::MediaFoundation::MF_E_UNSUPPORTED_FORMAT =>
                        {
                            return Err(io::Error::new(io::ErrorKind::Unsupported, error));
                        }
                        Err(error)
                            if decoder.is_native_d3d11va()
                                && is_dxgi_device_lost_hresult(error.code()) =>
                        {
                            consecutive_decode_errors += 1;
                            let now = Instant::now();
                            if dxgi_recovery.record_native_device_lost(now)
                                && consecutive_decode_errors < MAX_CONSECUTIVE_DECODE_ERRORS
                            {
                                wait_idr = true;
                                request_decoder_keyframe(
                                    &dec_needs_idr,
                                    &dec_video_tx,
                                    &mut last_dec_idr,
                                    now,
                                );
                                DecodedFrames::None
                            } else {
                                let replacement = recover_mf_d3d11_decoder(
                                    false,
                                    &mut dxgi_recovery,
                                    now,
                                    || SessionDecoder::open(profile, request, true),
                                    || SessionDecoder::open(profile, request, false),
                                )?;
                                trace_stream_open(
                                    profile,
                                    request,
                                    replacement.backend_name(),
                                    "dxgi_device_lost_native",
                                );
                                let _ = dec_video_tx
                                    .send(VideoEvent::DecoderBackend(replacement.backend_name()));
                                decoder = replacement;
                                consecutive_decode_errors = 0;
                                wait_idr = true;
                                request_decoder_keyframe(
                                    &dec_needs_idr,
                                    &dec_video_tx,
                                    &mut last_dec_idr,
                                    now,
                                );
                                DecodedFrames::None
                            }
                        }
                        Err(error)
                            if decoder.uses_d3d11()
                                && is_dxgi_device_lost_hresult(error.code()) =>
                        {
                            let now = Instant::now();
                            let replacement = recover_mf_d3d11_decoder(
                                true,
                                &mut dxgi_recovery,
                                now,
                                || SessionDecoder::open(profile, request, true),
                                || SessionDecoder::open(profile, request, false),
                            )?;
                            trace_stream_open(
                                profile,
                                request,
                                replacement.backend_name(),
                                "dxgi_device_lost",
                            );
                            let _ = dec_video_tx
                                .send(VideoEvent::DecoderBackend(replacement.backend_name()));
                            decoder = replacement;
                            consecutive_decode_errors = 0;
                            wait_idr = true;
                            request_decoder_keyframe(
                                &dec_needs_idr,
                                &dec_video_tx,
                                &mut last_dec_idr,
                                now,
                            );
                            DecodedFrames::None
                        }
                        Err(error) => {
                            consecutive_decode_errors += 1;
                            trace_playback_event(
                                "decode.error",
                                &format!("consecutive={consecutive_decode_errors} hresult={:#010x} err={error}", error.code().0 as u32),
                            );
                            let now = Instant::now();
                            if consecutive_decode_errors < MAX_CONSECUTIVE_DECODE_ERRORS {
                                wait_idr = true;
                                request_decoder_keyframe(
                                    &dec_needs_idr,
                                    &dec_video_tx,
                                    &mut last_dec_idr,
                                    now,
                                );
                                DecodedFrames::None
                            } else if decoder.uses_d3d11() {
                                let replacement = recover_mf_d3d11_decoder(
                                    false,
                                    &mut dxgi_recovery,
                                    now,
                                    || SessionDecoder::open(profile, request, true),
                                    || SessionDecoder::open(profile, request, false),
                                )?;
                                trace_stream_open(
                                    profile,
                                    request,
                                    replacement.backend_name(),
                                    "decode_errors",
                                );
                                let _ = dec_video_tx
                                    .send(VideoEvent::DecoderBackend(replacement.backend_name()));
                                decoder = replacement;
                                consecutive_decode_errors = 0;
                                wait_idr = true;
                                request_decoder_keyframe(
                                    &dec_needs_idr,
                                    &dec_video_tx,
                                    &mut last_dec_idr,
                                    now,
                                );
                                DecodedFrames::None
                            } else {
                                return Err(io::Error::new(
                                    io::ErrorKind::ConnectionReset,
                                    error,
                                ));
                            }
                        }
                    };
                    record_decoded_frame(&decoded, &dec_last_ms, session_started);
                    let hdr_pending = hdr_flag
                        && dec_hdr.load(Ordering::Acquire) < 0
                        && decoded.is_hdr_pending();
                    if dec_video_tx
                        .send(VideoEvent::Decoded {
                            frames: decoded,
                            hdr_pending,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(())
            };
            if let Err(err) = run() {
                let _ = dec_video_tx_err.send(VideoEvent::Fatal(err));
            }
        });

        let video_tx_err = video_tx.clone();
        let rx_needs_idr = Arc::clone(&decode_needs_idr);
        let rx_us_total = Arc::clone(&decode_us_total);
        let rx_frame_count = Arc::clone(&decode_frame_count);
        let rx_last_ms = Arc::clone(&last_decoded_ms);
        scope.spawn(move || {
            let run = || -> io::Result<()> {
                let mut video = MediaSocket::open(video_channel)?;
                video.ping()?;
                let mut receiver = receiver;
                let started = session_started;
                let mut last_ping = started;
                let mut last_idr = started;
                let mut rate_sample = started;
                let mut needs_idr = true;
                let mut pending_frame: Option<(u32, Instant)> = None;
                let mut clock = Timeline::default();
                let mut overload = DecodeOverloadState::new(request.fps);
                let mut video_data = [0; 4096];
                while !worker_stopped.load(Ordering::Acquire) && !local_stop.load(Ordering::Acquire)
                {
                    consume_decoder_idr_signal(
                        &rx_needs_idr,
                        &mut needs_idr,
                        &mut last_idr,
                        Instant::now(),
                    );
                    let now = Instant::now();
                    let elapsed = now.duration_since(rate_sample);
                    if elapsed >= RATE_SAMPLE {
                        let mut sample = receiver.take_bitrate_metrics().sample(elapsed);
                        let decode_count = rx_frame_count.swap(0, Ordering::AcqRel);
                        let decode_us = rx_us_total.swap(0, Ordering::AcqRel);
                        sample.decode_ms = (decode_count > 0)
                            .then(|| decode_us as f32 / (decode_count as f32 * 1000.0));
                        if overload.record_sample(sample.decode_ms, sample.network_loss_percent, now) {
                            let backoff_ms = overload.idr_cooldown(now).as_millis() as u64;
                            trace_decode_bottleneck(
                                sample.decode_ms.unwrap_or(0.0),
                                overload.frame_budget_ms,
                                sample.network_loss_percent.unwrap_or(0.0),
                                overload.recent_drops.len(),
                                backoff_ms,
                            );
                        }
                        if let Some(capped_fps) = overload.maybe_apply_fps_cap() {
                            trace_playback_event(
                                "decode.overload_fps_cap",
                                &format!(
                                    "targetFps={} cappedFps={} decodeMs={:.2} recentDrops={}",
                                    overload.target_fps,
                                    capped_fps,
                                    sample.decode_ms.unwrap_or(0.0),
                                    overload.recent_drops.len()
                                ),
                            );
                            let _ = video_tx.send(VideoEvent::Notice(format!(
                                "本机解码已达上限，已启用平滑背压保护（建议将目标帧率调整至 {capped_fps} FPS）"
                            )));
                        }
                        rate_sample = now;
                        let _ = video_tx.send(VideoEvent::Sample { sample });
                    }
                    if last_ping.elapsed() >= MEDIA_PING {
                        video.ping()?;
                        last_ping = Instant::now();
                    }
                    let retry_interval = overload.retry_idr_interval(now);
                    if needs_idr && last_idr.elapsed() >= retry_interval {
                        trace_playback_event("decode.need_keyframe", "retry_idr");
                        let _ = video_tx.send(VideoEvent::NeedKeyframe);
                        last_idr = now;
                    }
                    match (pending_frame, receiver.pending_frame_number()) {
                        (Some((num, since)), Some(cur)) if num == cur => {
                            if since.elapsed() >= PENDING_FRAME_TIMEOUT && receiver.expire_pending()
                            {
                                if drain_receive_events(
                                    ReceiveEvent::NeedKeyframe,
                                    &mut receiver,
                                    &rx_needs_idr,
                                    &mut needs_idr,
                                    &mut last_idr,
                                    &video_tx,
                                    &mut clock,
                                    &decode_tx,
                                    &mut overload,
                                    worker_stopped,
                                    local_stop,
                                ) {
                                    return Ok(());
                                }
                                pending_frame =
                                    receiver.pending_frame_number().map(|n| (n, Instant::now()));
                            }
                        }
                        (_, Some(cur)) => pending_frame = Some((cur, Instant::now())),
                        (_, None) => pending_frame = None,
                    }
                    if let Some(first_size) = video.receive(&mut video_data)? {
                        let mut first = Some(first_size);
                        let mut decoder_disconnected = false;
                        for _ in 0..2048 {
                            if worker_stopped.load(Ordering::Acquire)
                                || local_stop.load(Ordering::Acquire)
                            {
                                break;
                            }
                            let size = match first.take() {
                                Some(size) => size,
                                None => match video.receive(&mut video_data)? {
                                    Some(size) => size,
                                    None => break,
                                },
                            };
                            if drain_receive_events(
                                receiver.push(&mut video_data[..size]),
                                &mut receiver,
                                &rx_needs_idr,
                                &mut needs_idr,
                                &mut last_idr,
                                &video_tx,
                                &mut clock,
                                &decode_tx,
                                &mut overload,
                                worker_stopped,
                                local_stop,
                            ) {
                                decoder_disconnected = true;
                                break;
                            }
                            if decoder_disconnected {
                                break;
                            }
                        }
                        if decoder_disconnected {
                            return Ok(());
                        }
                        match (pending_frame, receiver.pending_frame_number()) {
                            (Some((num, _)), Some(cur)) if num == cur => {}
                            (_, Some(cur)) => pending_frame = Some((cur, Instant::now())),
                            (_, None) => pending_frame = None,
                        }
                    } else {
                        video.wait_readable(MEDIA_POLL);
                    }
                    let timed_out =
                        is_video_timed_out(rx_last_ms.load(Ordering::Acquire), started.elapsed());
                    if timed_out {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            if hdr_flag && worker_hdr.load(Ordering::Acquire) < 0 {
                                "The host did not confirm that HDR capture is active"
                            } else {
                                "The host did not deliver a decodable video frame"
                            },
                        ));
                    }
                    let _ = version0;
                }
                Ok(())
            };
            if let Err(err) = run() {
                let _ = video_tx_err.send(VideoEvent::Fatal(err));
            }
        });

        let mut pending_video_event: Option<VideoEvent> = None;
        while !stopped.load(Ordering::Acquire) {
            for notice in crate::audio::take_pending_notices() {
                hooks.notice(&notice);
            }
            hooks.service_presentation()?;
            gpu_zero_copy.store(hooks.gpu_frames_ready(), Ordering::Release);
            audio_muted.store(hooks.muted(), Ordering::Relaxed);
            if !control.service(|kind, payload| {
                if hdr && kind == HDR_STATUS {
                    if let Some(enabled) = payload.first() {
                        let active = *enabled != 0;
                        host_hdr = Some(active);
                        host_hdr_state.store(i8::from(active), Ordering::Release);
                        crate::presentation::set_active_hdr10_metadata(
                            active
                                .then(|| {
                                    crate::presentation::Hdr10Metadata::from_hdr_status_payload(
                                        payload,
                                    )
                                })
                                .flatten(),
                        );
                    }
                }
                hooks.control(kind, payload);
            })? {
                return Ok(());
            }
            if hdr && host_hdr == Some(false) {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "The host capture display is not in HDR mode",
                ));
            }
            let (released_hdr, hdr_timed_out) =
                pending_hdr.poll_release(host_hdr, Instant::now());
            if hdr_timed_out {
                log_pending_hdr_timeout(&pending_hdr);
            }
            if let Some(pending) = released_hdr {
                if pending.present(hooks, true)? {
                    control.mark_video_decoded();
                }
            }

            let mut sent_control = false;
            let mut handled_video_event = false;
            let mut latest_decoded: Option<DecodedFrames> = None;
            loop {
                let next_event = match pending_video_event.take() {
                    Some(event) => Ok(event),
                    None => video_rx.try_recv(),
                };
                match next_event {
                    Ok(VideoEvent::Observe {
                        latest_seen,
                        complete,
                    }) => {
                        handled_video_event = true;
                        control.observe_video(latest_seen, complete);
                    }
                    Ok(VideoEvent::NeedKeyframe) => {
                        handled_video_event = true;
                        control.request_keyframe()?;
                        sent_control = true;
                    }
                    Ok(VideoEvent::Decoded {
                        frames,
                        hdr_pending,
                    }) => {
                        handled_video_event = true;
                        if hdr
                            && host_hdr.is_none()
                            && hdr_pending
                            && !pending_hdr.is_fallback_released()
                        {
                            let (released, timed_out) =
                                pending_hdr.push(frames, Instant::now());
                            if timed_out {
                                log_pending_hdr_timeout(&pending_hdr);
                            }
                            if let Some(pending) = released {
                                latest_decoded = Some(pending);
                            }
                        } else {
                            // Drop stale queued frames immediately so GpuFrame pool tokens
                            // are returned before the decoder falls back to CPU readback.
                            latest_decoded = Some(frames);
                        }
                    }
                    Ok(VideoEvent::Sample { mut sample }) => {
                        handled_video_event = true;
                        sample.rtt_ms = control.round_trip_time_ms();
                        hooks.bitrate_sample(sample);
                    }
                    Ok(VideoEvent::DecoderBackend(backend)) => {
                        handled_video_event = true;
                        hooks.decoder_backend(backend);
                    }
                    Ok(VideoEvent::Notice(msg)) => {
                        handled_video_event = true;
                        hooks.notice(&msg);
                    }
                    Ok(VideoEvent::Fatal(err)) => return Err(err),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                }
            }
            if let Some(frames) = latest_decoded {
                if frames.present(hooks, pending_hdr.is_released(host_hdr))? {
                    control.mark_video_decoded();
                }
            }

            let now = Instant::now();
            let mut pending_mouse: Option<Input> = None;
            for _ in 0..128 {
                if let Some(transfer) = text.as_mut() {
                    if !transfer.pump(&mut control, now)? {
                        sent_control = true;
                        break;
                    }
                    sent_control = true;
                    text = None;
                }
                let Some(input) = hooks.input() else { break };
                match (&mut pending_mouse, input) {
                    (Some(Input::Relative { x: acc_x, y: acc_y }), Input::Relative { x, y }) => {
                        *acc_x = acc_x.saturating_add(x);
                        *acc_y = acc_y.saturating_add(y);
                    }
                    (Some(prev @ Input::Position { .. }), next @ Input::Position { .. }) => {
                        *prev = next;
                    }
                    (slot @ None, mov @ (Input::Relative { .. } | Input::Position { .. })) => {
                        *slot = Some(mov);
                    }
                    (slot, other) => {
                        if let Some(mouse) = slot.take() {
                            mouse.send(&mut control, modern, request.version[0])?;
                            sent_control = true;
                        }
                        match other {
                            Input::Text(data) if !data.is_empty() => {
                                text = Some(TextTransfer::new(data))
                            }
                            Input::Text(_) => {}
                            other => {
                                other.send(&mut control, modern, request.version[0])?;
                                sent_control = true;
                            }
                        }
                    }
                }
            }
            if let Some(mouse) = pending_mouse {
                mouse.send(&mut control, modern, request.version[0])?;
                sent_control = true;
            }
            if sent_control {
                control.flush();
            }
            if !handled_video_event
                && !sent_control
                && text.is_none()
                && !stopped.load(Ordering::Acquire)
            {
                match video_rx.recv_timeout(MEDIA_POLL) {
                    Ok(event) => pending_video_event = Some(event),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                }
            }
        }
        Ok(())
    })
}

enum VideoEvent {
    Observe {
        latest_seen: Option<u32>,
        complete: Option<u32>,
    },
    NeedKeyframe,
    Decoded {
        frames: DecodedFrames,
        hdr_pending: bool,
    },
    Sample {
        sample: BitrateSample,
    },
    DecoderBackend(&'static str),
    Notice(String),
    Fatal(io::Error),
}

#[allow(clippy::too_many_arguments)]
fn drain_receive_events(
    initial: ReceiveEvent,
    receiver: &mut VideoReceiver,
    rx_needs_idr: &AtomicU8,
    needs_idr: &mut bool,
    last_idr: &mut Instant,
    video_tx: &mpsc::Sender<VideoEvent>,
    clock: &mut Timeline,
    decode_tx: &mpsc::SyncSender<DecodeUnit>,
    overload: &mut DecodeOverloadState,
    worker_stopped: &AtomicBool,
    local_stop: &AtomicBool,
) -> bool {
    let mut next_event = Some(initial);
    while let Some(event) = next_event.take() {
        consume_decoder_idr_signal(rx_needs_idr, needs_idr, last_idr, Instant::now());
        let complete = match &event {
            ReceiveEvent::Frame(unit) => Some(unit.number),
            _ => None,
        };
        let _ = video_tx.send(VideoEvent::Observe {
            latest_seen: receiver.latest_seen_frame(),
            complete,
        });
        match event {
            ReceiveEvent::Frame(unit) if unit.keyframe || !*needs_idr => {
                if unit.keyframe {
                    *needs_idr = false;
                    overload.reset_receiver_gap_idr();
                }
                let timestamp = clock.sample(unit.timestamp_90khz);
                let grace_ms = overload.enqueue_grace_ms(unit.keyframe, Instant::now());
                match enqueue_decode_unit_with_grace(
                    decode_tx,
                    DecodeUnit {
                        bytes: unit.bytes,
                        timestamp,
                        keyframe: unit.keyframe,
                    },
                    grace_ms,
                    worker_stopped,
                    local_stop,
                ) {
                    EnqueueDecode::Queued => {
                        next_event = receiver.pop_ready();
                    }
                    EnqueueDecode::DroppedNeedKeyframe => {
                        let was_needing_idr = *needs_idr;
                        *needs_idr = true;
                        let now = Instant::now();
                        overload.record_queue_drop(now);
                        let cooldown = overload.idr_cooldown(now);
                        trace_playback_event(
                            "decode.queue_dropped",
                            &format!(
                                "decode_queue_full recentDrops={} cooldownMs={}",
                                overload.recent_drops.len(),
                                cooldown.as_millis()
                            ),
                        );
                        let promoted = receiver.pop_ready();
                        let promoted_is_idr = matches!(
                            &promoted,
                            Some(ReceiveEvent::Frame(u)) if u.keyframe
                        );
                        // On a fresh false -> true transition, request a keyframe after
                        // IDR_DEBOUNCE so we never silently stall for the full overload
                        // backoff window without asking the host for an IDR.
                        let min_interval = if was_needing_idr {
                            cooldown
                        } else {
                            IDR_DEBOUNCE
                        };
                        if !promoted_is_idr && last_idr.elapsed() >= min_interval {
                            trace_playback_event("decode.need_keyframe", "decode_queue_full");
                            let _ = video_tx.send(VideoEvent::NeedKeyframe);
                            *last_idr = now;
                        }
                        next_event = promoted;
                    }
                    EnqueueDecode::Disconnected => return true,
                }
            }
            ReceiveEvent::NeedKeyframe => {
                *needs_idr = true;
                let promoted = receiver.pop_ready();
                let promoted_is_idr = matches!(
                    &promoted,
                    Some(ReceiveEvent::Frame(u)) if u.keyframe
                );
                if !promoted_is_idr && last_idr.elapsed() >= overload.receiver_gap_cooldown() {
                    trace_playback_event("decode.need_keyframe", "receiver_gap");
                    let _ = video_tx.send(VideoEvent::NeedKeyframe);
                    overload.record_receiver_gap_idr();
                    *last_idr = Instant::now();
                }
                next_event = promoted;
            }
            ReceiveEvent::Frame(_) => {
                next_event = receiver.pop_ready();
            }
            ReceiveEvent::Pending | ReceiveEvent::Discarded => {}
        }
    }
    false
}

struct DecodeUnit {
    bytes: Vec<u8>,
    timestamp: i64,
    keyframe: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum EnqueueDecode {
    Queued,
    DroppedNeedKeyframe,
    Disconnected,
}

#[cfg(test)]
fn enqueue_decode_unit(
    decode_tx: &mpsc::SyncSender<DecodeUnit>,
    unit: DecodeUnit,
    stopped: &AtomicBool,
    local_stop: &AtomicBool,
) -> EnqueueDecode {
    let retry_limit = if unit.keyframe { 20 } else { 5 };
    enqueue_decode_unit_with_grace(decode_tx, unit, retry_limit, stopped, local_stop)
}

fn enqueue_decode_unit_with_grace(
    decode_tx: &mpsc::SyncSender<DecodeUnit>,
    mut unit: DecodeUnit,
    retry_limit: u32,
    stopped: &AtomicBool,
    local_stop: &AtomicBool,
) -> EnqueueDecode {
    for attempt in 0..=retry_limit {
        match decode_tx.try_send(unit) {
            Ok(()) => return EnqueueDecode::Queued,
            Err(mpsc::TrySendError::Full(returned)) => {
                unit = returned;
                if attempt == retry_limit
                    || stopped.load(Ordering::Acquire)
                    || local_stop.load(Ordering::Acquire)
                {
                    return EnqueueDecode::DroppedNeedKeyframe;
                }
                thread::sleep(Duration::from_millis(1));
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return EnqueueDecode::Disconnected,
        }
    }
    EnqueueDecode::DroppedNeedKeyframe
}

#[cfg(windows)]
struct TimerResolutionGuard(u32);

#[cfg(windows)]
impl TimerResolutionGuard {
    fn new(period_ms: u32) -> Self {
        #[link(name = "winmm")]
        extern "system" {
            fn timeBeginPeriod(uperiod: u32) -> u32;
        }
        const TIMERR_NOERROR: u32 = 0;
        let active = unsafe { timeBeginPeriod(period_ms) == TIMERR_NOERROR };
        Self(if active { period_ms } else { 0 })
    }
}

#[cfg(windows)]
impl Drop for TimerResolutionGuard {
    fn drop(&mut self) {
        if self.0 != 0 {
            #[link(name = "winmm")]
            extern "system" {
                fn timeEndPeriod(uperiod: u32) -> u32;
            }
            unsafe {
                timeEndPeriod(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
struct TimerResolutionGuard;

#[cfg(not(windows))]
impl TimerResolutionGuard {
    fn new(_period_ms: u32) -> Self {
        Self
    }
}

enum SessionDecoder {
    Sdr(Decoder),
    Hdr(P010Decoder),
    Yuv444(Decoder444),
}

impl SessionDecoder {
    fn open(
        profile: VideoProfile,
        request: &SetupRequest<'_>,
        prefer_gpu: bool,
    ) -> windows::core::Result<Self> {
        let codec = profile.codec();
        let (width, height, fps) = (request.width, request.height, request.fps);
        if let Some(format) = profile.packed_444() {
            let mut decoder = if prefer_gpu {
                Decoder444::open(codec, format, width, height, fps)
            } else {
                Decoder444::open_software(codec, format, width, height, fps)
            }?;
            decoder.set_full_color_range(request.full_color_range);
            Ok(Self::Yuv444(decoder))
        } else if profile.bit_depth() == 10 {
            let open = if prefer_gpu {
                P010Decoder::open
            } else {
                P010Decoder::open_software
            };
            open(codec, width, height, fps).map(Self::Hdr)
        } else {
            let open = if prefer_gpu {
                Decoder::open
            } else {
                Decoder::open_software
            };
            open(codec, width, height, fps).map(Self::Sdr)
        }
    }

    fn uses_d3d11(&self) -> bool {
        match self {
            Self::Sdr(decoder) => decoder.uses_d3d11(),
            Self::Hdr(decoder) => decoder.uses_d3d11(),
            Self::Yuv444(decoder) => decoder.uses_d3d11(),
        }
    }

    fn backend_name(&self) -> &'static str {
        if self.uses_d3d11() {
            "d3d11va"
        } else {
            "software"
        }
    }

    fn set_zero_copy(&mut self, enabled: bool) {
        match self {
            Self::Sdr(decoder) => decoder.set_zero_copy(enabled),
            Self::Hdr(decoder) => decoder.set_zero_copy(enabled),
            Self::Yuv444(decoder) => decoder.set_zero_copy(enabled),
        }
    }

    fn shared_device_epoch_mismatch(&self) -> bool {
        match self {
            Self::Sdr(decoder) => decoder.shared_device_epoch_mismatch(),
            Self::Hdr(decoder) => decoder.shared_device_epoch_mismatch(),
            Self::Yuv444(decoder) => decoder.shared_device_epoch_mismatch(),
        }
    }

    fn is_native_d3d11va(&self) -> bool {
        matches!(self, Self::Yuv444(decoder) if decoder.is_native_d3d11va())
    }

    fn push(&mut self, sample: &[u8], timestamp: i64) -> windows::core::Result<DecodedFrames> {
        match self {
            Self::Sdr(decoder) => decoder.push(sample, timestamp).map(DecodedFrames::Sdr),
            Self::Hdr(decoder) => decoder.push(sample, timestamp).map(DecodedFrames::Hdr),
            Self::Yuv444(decoder) => decoder.push(sample, timestamp).map(DecodedFrames::Yuv444),
        }
    }
}

enum DecodedFrames {
    None,
    Sdr(Vec<Nv12Frame>),
    Hdr(Vec<P010Frame>),
    Yuv444(Vec<Packed444Frame>),
}

impl DecodedFrames {
    fn frame_count(&self) -> usize {
        match self {
            Self::None => 0,
            Self::Sdr(frames) => frames.len(),
            Self::Hdr(frames) => frames.len(),
            Self::Yuv444(frames) => frames.len(),
        }
    }

    fn has_frames(&self) -> bool {
        self.frame_count() > 0
    }

    fn is_hdr_pending(&self) -> bool {
        match self {
            Self::Hdr(frames) => !frames.is_empty(),
            Self::Yuv444(frames) => frames
                .first()
                .is_some_and(|frame| frame.format == Packed444Format::Y410),
            Self::Sdr(_) | Self::None => false,
        }
    }

    fn present(self, hooks: &mut impl PlaybackHooks, host_hdr: bool) -> io::Result<bool> {
        match self {
            Self::Sdr(frames) => deliver(frames, |frame| hooks.frame(frame)),
            Self::Hdr(frames) if host_hdr => deliver(frames, |frame| hooks.hdr_frame(frame)),
            Self::Yuv444(frames)
                if host_hdr
                    || frames
                        .first()
                        .is_some_and(|frame| frame.format == Packed444Format::Ayuv) =>
            {
                deliver(frames, |frame| hooks.yuv444_frame(frame))
            }
            Self::Yuv444(_) | Self::Hdr(_) | Self::None => Ok(false),
        }
    }
}

#[derive(Default)]
struct PendingHdrGate {
    buffered: Option<DecodedFrames>,
    first_buffered_at: Option<Instant>,
    buffered_frames: usize,
    fallback_released: bool,
}

impl PendingHdrGate {
    fn is_fallback_released(&self) -> bool {
        self.fallback_released
    }

    fn is_released(&self, host_hdr: Option<bool>) -> bool {
        host_hdr == Some(true) || self.fallback_released
    }

    fn should_fallback(&self, now: Instant) -> bool {
        self.buffered.is_some()
            && (self.buffered_frames >= PENDING_HDR_MAX_FRAMES
                || self
                    .first_buffered_at
                    .is_some_and(|since| now.saturating_duration_since(since) >= PENDING_HDR_TIMEOUT))
    }

    fn push(&mut self, frames: DecodedFrames, now: Instant) -> (Option<DecodedFrames>, bool) {
        if self.fallback_released {
            return (Some(frames), false);
        }
        self.first_buffered_at.get_or_insert(now);
        self.buffered_frames = self
            .buffered_frames
            .saturating_add(frames.frame_count().max(1));
        self.buffered = Some(frames);
        if self.should_fallback(now) {
            self.fallback_released = true;
            return (self.buffered.take(), true);
        }
        (None, false)
    }

    fn poll_release(
        &mut self,
        host_hdr: Option<bool>,
        now: Instant,
    ) -> (Option<DecodedFrames>, bool) {
        if host_hdr == Some(true) {
            return (self.buffered.take(), false);
        }
        if host_hdr.is_none() && !self.fallback_released && self.should_fallback(now) {
            self.fallback_released = true;
            return (self.buffered.take(), true);
        }
        (None, false)
    }
}

fn log_pending_hdr_timeout(gate: &PendingHdrGate) {
    let elapsed_ms = gate
        .first_buffered_at
        .map(|since| since.elapsed().as_millis())
        .unwrap_or(0);
    let detail = format!(
        "elapsed_ms={elapsed_ms} buffered_frames={} fallback=present_default_without_hdr_status",
        gate.buffered_frames
    );
    eprintln!("[piulink-player] WARNING: host did not send HDR_STATUS before timeout; releasing pending HDR frames ({detail})");
    trace_playback_event("hdr.status_timeout", &detail);
}

fn record_decode_timing(
    elapsed: Duration,
    decoded_frames: usize,
    us_total: &AtomicU64,
    frame_count: &AtomicU32,
) {
    let elapsed_us = elapsed.as_micros().min(u64::MAX as u128) as u64;
    us_total.fetch_add(elapsed_us, Ordering::Relaxed);
    if decoded_frames > 0 {
        let count = decoded_frames.min(u32::MAX as usize) as u32;
        frame_count.fetch_add(count, Ordering::Relaxed);
    }
}

fn record_decoded_frame(
    decoded: &DecodedFrames,
    last_ms: &AtomicU64,
    session_started: Instant,
) {
    if decoded.has_frames() {
        last_ms.store(
            session_started
                .elapsed()
                .as_millis()
                .min((NO_DECODED_FRAME_MS - 1) as u128) as u64,
            Ordering::Release,
        );
    }
}

fn is_video_timed_out(last_ms: u64, elapsed: Duration) -> bool {
    if last_ms == NO_DECODED_FRAME_MS {
        elapsed >= STARTUP_TIMEOUT
    } else {
        let now_ms = elapsed.as_millis() as u64;
        Duration::from_millis(now_ms.saturating_sub(last_ms)) >= VIDEO_TIMEOUT
    }
}

const MAX_CONSECUTIVE_DECODE_ERRORS: u32 = 8;
const MAX_DXGI_HW_REBUILDS: u32 = 3;
const DXGI_HW_REBUILD_COOLDOWN: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
struct DxgiRecoveryState {
    hw_rebuilds: u32,
    last_hw_rebuild: Option<Instant>,
    software_latched: bool,
}

impl DxgiRecoveryState {
    fn can_attempt_hw_rebuild(&self, now: Instant) -> bool {
        if self.software_latched || self.hw_rebuilds >= MAX_DXGI_HW_REBUILDS {
            return false;
        }
        if let Some(last) = self.last_hw_rebuild {
            if now.saturating_duration_since(last) < DXGI_HW_REBUILD_COOLDOWN {
                return false;
            }
        }
        true
    }

    fn record_native_device_lost(&mut self, now: Instant) -> bool {
        if !self.can_attempt_hw_rebuild(now) {
            self.software_latched = true;
            return false;
        }
        self.hw_rebuilds += 1;
        self.last_hw_rebuild = Some(now);
        true
    }
}

const DEC_IDR_NEEDED: u8 = 0b01;
const DEC_IDR_SENT: u8 = 0b10;

fn request_decoder_keyframe(
    dec_needs_idr: &AtomicU8,
    dec_video_tx: &mpsc::Sender<VideoEvent>,
    last_idr: &mut Option<Instant>,
    now: Instant,
) -> bool {
    let allowed = match *last_idr {
        None => true,
        Some(prev) => now.saturating_duration_since(prev) >= IDR_DEBOUNCE,
    };
    let mut flags = DEC_IDR_NEEDED;
    if allowed {
        *last_idr = Some(now);
        let _ = dec_video_tx.send(VideoEvent::NeedKeyframe);
        flags |= DEC_IDR_SENT;
    }
    dec_needs_idr.fetch_or(flags, Ordering::Release);
    allowed
}

fn consume_decoder_idr_signal(
    rx_needs_idr: &AtomicU8,
    needs_idr: &mut bool,
    last_idr: &mut Instant,
    now: Instant,
) {
    let flags = rx_needs_idr.swap(0, Ordering::AcqRel);
    if (flags & DEC_IDR_NEEDED) != 0 {
        *needs_idr = true;
        if (flags & DEC_IDR_SENT) != 0 {
            *last_idr = now;
        }
    }
}

fn recover_mf_d3d11_decoder<D, E: std::fmt::Display>(
    device_lost: bool,
    state: &mut DxgiRecoveryState,
    now: Instant,
    open_hw: impl FnOnce() -> Result<D, E>,
    open_sw: impl FnOnce() -> Result<D, E>,
) -> io::Result<D> {
    if device_lost && state.can_attempt_hw_rebuild(now) {
        state.hw_rebuilds += 1;
        state.last_hw_rebuild = Some(now);
        if let Ok(hw) = open_hw() {
            return Ok(hw);
        }
    }
    state.software_latched = true;
    open_sw().map_err(|err| io::Error::new(io::ErrorKind::ConnectionReset, err.to_string()))
}

fn is_dxgi_device_lost_hresult(hr: windows::core::HRESULT) -> bool {
    use windows::Win32::Graphics::Dxgi::{
        DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    };
    matches!(
        hr,
        DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}

fn deliver<T>(frames: Vec<T>, mut present: impl FnMut(T) -> io::Result<()>) -> io::Result<bool> {
    let ready = !frames.is_empty();
    for frame in frames {
        present(frame)?;
    }
    Ok(ready)
}

#[cfg(windows)]
fn set_udp_recv_buffer(socket: &UdpSocket, bytes: i32) {
    use std::os::windows::io::AsRawSocket;
    #[link(name = "ws2_32")]
    extern "system" {
        fn setsockopt(
            s: usize,
            level: i32,
            optname: i32,
            optval: *const u8,
            optlen: i32,
        ) -> i32;
    }
    const SOL_SOCKET: i32 = 0xffff;
    const SO_RCVBUF: i32 = 0x1002;
    unsafe {
        let _ = setsockopt(
            socket.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_RCVBUF,
            (&bytes as *const i32).cast::<u8>(),
            std::mem::size_of::<i32>() as i32,
        );
    }
}

#[cfg(not(windows))]
fn set_udp_recv_buffer(_socket: &UdpSocket, _bytes: i32) {}

#[cfg(windows)]
fn wait_udp_readable(socket: &UdpSocket, timeout: Duration) {
    use std::os::windows::io::AsRawSocket;
    #[repr(C)]
    struct FdSet {
        fd_count: u32,
        fd_array: [usize; 1],
    }
    #[repr(C)]
    struct TimeVal {
        tv_sec: i32,
        tv_usec: i32,
    }
    #[link(name = "ws2_32")]
    extern "system" {
        fn select(
            nfds: i32,
            readfds: *mut FdSet,
            writefds: *mut FdSet,
            exceptfds: *mut FdSet,
            timeout: *const TimeVal,
        ) -> i32;
    }
    let mut readfds = FdSet {
        fd_count: 1,
        fd_array: [socket.as_raw_socket() as usize],
    };
    let tv = TimeVal {
        tv_sec: timeout.as_secs().min(i32::MAX as u64) as i32,
        tv_usec: timeout.subsec_micros() as i32,
    };
    unsafe {
        let _ = select(
            0,
            &mut readfds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &tv,
        );
    }
}

#[cfg(not(windows))]
fn wait_udp_readable(_socket: &UdpSocket, timeout: Duration) {
    thread::sleep(timeout);
}

struct MediaSocket {
    socket: UdpSocket,
    peer: SocketAddr,
    payload: Option<[u8; 16]>,
    sequence: u32,
}

impl MediaSocket {
    fn bind_connected(peer: SocketAddr) -> io::Result<UdpSocket> {
        let peer = crate::control::canonical_socket_addr(peer);
        let socket = UdpSocket::bind(wildcard(peer))?;
        // Windows defaults UDP SO_RCVBUF to 64 KiB, which overflows on LAN IDR bursts
        // while the playback loop is decoding/presenting a frame.
        set_udp_recv_buffer(&socket, 4 * 1024 * 1024);
        socket.connect(peer)?;
        // Keep the socket permanently nonblocking and use select() when idle.
        // Avoids per-burst FIONBIO/SO_RCVTIMEO toggling, which can trigger
        // Winsock ERROR_IO_PENDING (os error 997) under Windows LSP/WFP drivers.
        socket.set_nonblocking(true)?;
        Ok(socket)
    }

    fn open(channel: Channel) -> io::Result<Self> {
        let peer = crate::control::canonical_socket_addr(channel.peer);
        let socket = Self::bind_connected(peer)?;
        Ok(Self {
            socket,
            peer,
            payload: channel.ping,
            sequence: 0,
        })
    }

    fn rebind_after_invalidation(&mut self) -> io::Result<()> {
        let fresh = Self::bind_connected(self.peer).map_err(|err| {
            if err.raw_os_error() == Some(10022) {
                io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    format!("Media UDP socket invalidated during network transition ({err})"),
                )
            } else {
                err
            }
        })?;
        self.socket = fresh;
        Ok(())
    }

    fn send_ping_datagram(&self, seq: u32) -> io::Result<usize> {
        if let Some(payload) = self.payload {
            let mut ping = [0; 20];
            ping[..16].copy_from_slice(&payload);
            ping[16..].copy_from_slice(&seq.to_be_bytes());
            self.socket.send(&ping)
        } else {
            self.socket.send(b"PING")
        }
    }

    fn ping(&mut self) -> io::Result<()> {
        let seq = if self.payload.is_some() {
            self.sequence = self.sequence.wrapping_add(1);
            self.sequence
        } else {
            0
        };
        match self.send_ping_datagram(seq) {
            Ok(_) => Ok(()),
            Err(error) if is_transient_media_udp_error(&error) => Ok(()),
            Err(error) if error.raw_os_error() == Some(10022) => {
                self.rebind_after_invalidation()?;
                match self.send_ping_datagram(seq) {
                    Ok(_) => Ok(()),
                    Err(err) if is_transient_media_udp_error(&err) => Ok(()),
                    Err(err) if err.raw_os_error() == Some(10022) => Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        format!("Media UDP send failed after rebind ({err})"),
                    )),
                    Err(err) => Err(err),
                }
            }
            Err(error) => Err(error),
        }
    }

    fn wait_readable(&self, timeout: Duration) {
        wait_udp_readable(&self.socket, timeout);
    }

    fn receive(&mut self, buffer: &mut [u8]) -> io::Result<Option<usize>> {
        match self.socket.recv(buffer) {
            Ok(0) => Ok(None),
            Ok(size) => Ok(Some(size)),
            Err(error) if is_transient_media_udp_error(&error) => Ok(None),
            Err(error) if error.raw_os_error() == Some(10022) => {
                self.rebind_after_invalidation()?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

fn is_transient_media_udp_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
    ) || matches!(
        error.raw_os_error(),
        Some(
            996 | 997
                | 10035
                | 10036
                | 10037
                | 10040
                | 10050
                | 10051
                | 10052
                | 10053
                | 10054
                | 10055
                | 10061
                | 10065
        )
    )
}

#[derive(Default)]
struct Timeline {
    last: Option<u32>,
    ticks: u64,
}

impl Timeline {
    fn sample(&mut self, timestamp: u32) -> i64 {
        if let Some(previous) = self.last {
            let distance = timestamp.wrapping_sub(previous);
            if distance < (1 << 31) {
                self.ticks += u64::from(distance);
            }
        }
        self.last = Some(timestamp);
        (u128::from(self.ticks) * 10_000_000 / 90_000).min(i64::MAX as u128) as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Codec;

    #[test]
    fn default_hooks_reject_hdr_before_opening_media() {
        struct SdrOnly;

        impl PlaybackHooks for SdrOnly {
            fn frame(&mut self, _: Nv12Frame) -> io::Result<()> {
                panic!("No frames should arrive without a supported presentation target");
            }
        }

        let request = SetupRequest {
            peer: "127.0.0.1:9".parse().unwrap(),
            session_url: "rtspenc://127.0.0.1:9",
            key: &[0; 16],
            key_id: 0,
            version: [7, 1, 450, -1],
            width: 640,
            height: 360,
            fps: 30,
            bitrate_kbps: 6500,
            channels: 2,
            codec: Codec::Hevc,
            hdr: true,
            yuv444: false,
            server_codec_modes: Some(0x0200),
            local: true,
            full_color_range: false,
        };
        let error = play(&request, &AtomicBool::new(false), &mut SdrOnly).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        assert_eq!(
            error.to_string(),
            "The local display cannot present the requested HDR stream"
        );
    }

    #[test]
    fn hdr_fallback_to_sdr_downgrades_request_and_notifies_when_opted_in() {
        struct SdrFallbackHooks {
            notices: Vec<String>,
        }

        impl PlaybackHooks for SdrFallbackHooks {
            fn frame(&mut self, _: Nv12Frame) -> io::Result<()> {
                Ok(())
            }
            fn hdr_fallback_to_sdr(&self) -> bool {
                true
            }
            fn notice(&mut self, message: &str) {
                self.notices.push(message.to_string());
            }
        }

        let request = SetupRequest {
            peer: "127.0.0.1:9".parse().unwrap(),
            session_url: "rtspenc://127.0.0.1:9",
            key: &[0; 16],
            key_id: 0,
            version: [7, 1, 450, -1],
            width: 640,
            height: 360,
            fps: 30,
            bitrate_kbps: 6500,
            channels: 2,
            codec: Codec::Hevc,
            hdr: true,
            yuv444: false,
            server_codec_modes: Some(0x0200),
            local: true,
            full_color_range: false,
        };
        let mut hooks = SdrFallbackHooks {
            notices: Vec::new(),
        };
        assert!(!resolve_effective_hdr(&request, &mut hooks).unwrap());
        assert_eq!(hooks.notices.len(), 1);
    }

    #[test]
    #[ignore = "requires the Windows HEVC decoder"]
    fn decoded_p010_is_withheld_until_host_hdr_is_active_and_never_calls_sdr_hook() {
        #[derive(Default)]
        struct HdrOnly {
            frames: usize,
        }

        impl PlaybackHooks for HdrOnly {
            fn frame(&mut self, _: Nv12Frame) -> io::Result<()> {
                panic!("An HDR frame must reach the P010 callback");
            }
            fn hdr_frame(&mut self, frame: P010Frame) -> io::Result<()> {
                assert_eq!(
                    (frame.width, frame.height, frame.timestamp),
                    (640, 360, Some(12345))
                );
                self.frames += 1;
                Ok(())
            }
        }

        let mut hooks = HdrOnly::default();
        for host_hdr in [false, true] {
            let mut decoder = P010Decoder::open(Codec::Hevc, 640, 360, 30).unwrap();
            let fixture = include_bytes!("../test-data/white-pq-640x360.hevc");
            let mut frames = decoder.push(fixture, 12345).unwrap();
            frames.extend(decoder.finish().unwrap());
            assert_eq!(frames.len(), 1);
            assert_eq!(
                DecodedFrames::Hdr(frames)
                    .present(&mut hooks, host_hdr)
                    .unwrap(),
                host_hdr
            );
            assert_eq!(hooks.frames, usize::from(host_hdr));
        }
    }

    #[test]
    fn mf_d3d11_device_lost_retries_hardware_before_software_and_marks_unrecoverable_retryable() {
        let t0 = Instant::now();
        let mut state = DxgiRecoveryState::default();
        let mut sw_called = false;
        let recovered = recover_mf_d3d11_decoder(
            true,
            &mut state,
            t0,
            || Ok::<_, &str>("hw-rebuilt"),
            || {
                sw_called = true;
                Ok("sw")
            },
        )
        .unwrap();
        assert_eq!(recovered, "hw-rebuilt");
        assert!(!sw_called);
        assert_eq!(state.hw_rebuilds, 1);
        assert!(!state.software_latched);

        let mut fallback_state = DxgiRecoveryState::default();
        let fallback = recover_mf_d3d11_decoder(
            true,
            &mut fallback_state,
            t0,
            || Err::<&str, _>("adapter still resetting"),
            || Ok("sw-fallback"),
        )
        .unwrap();
        assert_eq!(fallback, "sw-fallback");
        assert!(fallback_state.software_latched);

        let mut unrecoverable_state = DxgiRecoveryState::default();
        let unrecoverable = recover_mf_d3d11_decoder(
            true,
            &mut unrecoverable_state,
            t0,
            || Err::<&str, _>("hw unavailable"),
            || Err("no software HEVC MFT"),
        )
        .unwrap_err();
        assert_eq!(unrecoverable.kind(), io::ErrorKind::ConnectionReset);
        assert!(unrecoverable_state.software_latched);

        let mut non_device_lost_state = DxgiRecoveryState::default();
        let non_device_lost_unrecoverable = recover_mf_d3d11_decoder(
            false,
            &mut non_device_lost_state,
            t0,
            || Ok::<&str, _>("unused"),
            || Err("no software HEVC MFT"),
        )
        .unwrap_err();
        assert_eq!(
            non_device_lost_unrecoverable.kind(),
            io::ErrorKind::ConnectionReset
        );
        assert!(non_device_lost_state.software_latched);
    }

    #[test]
    fn dxgi_device_lost_enforces_rebuild_limit_cooldown_and_latches_software_fallback() {
        let t0 = Instant::now();
        let mut state = DxgiRecoveryState::default();

        // Allow up to MAX_DXGI_HW_REBUILDS (3) hardware rebuilds separated by cooldown.
        for i in 0..MAX_DXGI_HW_REBUILDS {
            let now = t0 + DXGI_HW_REBUILD_COOLDOWN * i;
            let mut sw_called = false;
            let res = recover_mf_d3d11_decoder(
                true,
                &mut state,
                now,
                || Ok::<_, &str>("hw"),
                || {
                    sw_called = true;
                    Ok("sw")
                },
            )
            .unwrap();
            assert_eq!(res, "hw");
            assert!(!sw_called);
        }
        assert_eq!(state.hw_rebuilds, MAX_DXGI_HW_REBUILDS);
        assert!(!state.software_latched);

        // 4th device-lost exceeds cap -> skips open_hw and latches software fallback.
        let mut hw_called = false;
        let downgraded = recover_mf_d3d11_decoder(
            true,
            &mut state,
            t0 + DXGI_HW_REBUILD_COOLDOWN * 10,
            || {
                hw_called = true;
                Ok::<_, &str>("hw")
            },
            || Ok("sw-latched"),
        )
        .unwrap();
        assert!(!hw_called);
        assert_eq!(downgraded, "sw-latched");
        assert!(state.software_latched);

        // Second failure within cooldown latches software immediately without calling open_hw.
        let mut cooldown_state = DxgiRecoveryState::default();
        assert_eq!(
            recover_mf_d3d11_decoder(
                true,
                &mut cooldown_state,
                t0,
                || Ok::<_, &str>("hw-1"),
                || Ok("sw"),
            )
            .unwrap(),
            "hw-1"
        );
        let mut hw_called_during_cooldown = false;
        let res = recover_mf_d3d11_decoder(
            true,
            &mut cooldown_state,
            t0 + Duration::from_millis(500),
            || {
                hw_called_during_cooldown = true;
                Ok::<_, &str>("hw-2")
            },
            || Err("no software decoder"),
        )
        .unwrap_err();
        assert!(!hw_called_during_cooldown);
        assert_eq!(res.kind(), io::ErrorKind::ConnectionReset);
        assert!(cooldown_state.software_latched);

        // Native D3D11VA path also honors cooldown and rebuild cap.
        let mut native_state = DxgiRecoveryState::default();
        assert!(native_state.record_native_device_lost(t0));
        assert!(!native_state.record_native_device_lost(t0 + Duration::from_millis(100)));
        assert!(native_state.software_latched);
        assert!(!native_state.record_native_device_lost(t0 + DXGI_HW_REBUILD_COOLDOWN * 5));
    }

    #[test]
    fn decoder_keyframe_requests_are_throttled_by_idr_debounce() {
        let dec_needs_idr = AtomicU8::new(0);
        let (tx, rx) = mpsc::channel();
        let mut last_idr = None;
        let t0 = Instant::now();
        let mut rx_needs_flag = false;
        let mut rx_last_idr = t0 - Duration::from_secs(1);

        assert!(request_decoder_keyframe(&dec_needs_idr, &tx, &mut last_idr, t0));
        assert_eq!(
            dec_needs_idr.load(Ordering::Acquire),
            DEC_IDR_NEEDED | DEC_IDR_SENT
        );
        consume_decoder_idr_signal(&dec_needs_idr, &mut rx_needs_flag, &mut rx_last_idr, t0);
        assert!(rx_needs_flag);
        assert_eq!(rx_last_idr, t0);

        // Burst within IDR_DEBOUNCE must not emit additional NeedKeyframe events AND must not
        // advance rx_last_idr (which would otherwise delay RETRY_IDR by another 250ms).
        rx_needs_flag = false;
        let t_debounced = t0 + Duration::from_millis(80);
        assert!(!request_decoder_keyframe(
            &dec_needs_idr,
            &tx,
            &mut last_idr,
            t_debounced,
        ));
        assert_eq!(dec_needs_idr.load(Ordering::Acquire), DEC_IDR_NEEDED);
        consume_decoder_idr_signal(
            &dec_needs_idr,
            &mut rx_needs_flag,
            &mut rx_last_idr,
            t_debounced,
        );
        assert!(rx_needs_flag);
        assert_eq!(rx_last_idr, t0);

        assert!(!request_decoder_keyframe(
            &dec_needs_idr,
            &tx,
            &mut last_idr,
            t0 + IDR_DEBOUNCE - Duration::from_millis(1),
        ));

        // Once IDR_DEBOUNCE elapses, the next request is allowed and preserves DEC_IDR_SENT.
        let t1 = t0 + IDR_DEBOUNCE;
        assert!(request_decoder_keyframe(
            &dec_needs_idr,
            &tx,
            &mut last_idr,
            t1,
        ));
        assert!(!request_decoder_keyframe(
            &dec_needs_idr,
            &tx,
            &mut last_idr,
            t1 + Duration::from_millis(5),
        ));
        consume_decoder_idr_signal(&dec_needs_idr, &mut rx_needs_flag, &mut rx_last_idr, t1);
        assert_eq!(rx_last_idr, t1);

        let mut count = 0usize;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, VideoEvent::NeedKeyframe) {
                count += 1;
            }
        }
        assert_eq!(count, 2);
    }

    #[test]
    fn media_socket_treats_wsa_connreset_and_connrefused_as_transient() {
        for code in [
            996, 997, 10035, 10036, 10037, 10040, 10050, 10051, 10052, 10053, 10054, 10055,
            10061, 10065,
        ] {
            assert!(is_transient_media_udp_error(&io::Error::from_raw_os_error(
                code
            )));
        }
        for kind in [
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::NetworkDown,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
        ] {
            assert!(is_transient_media_udp_error(&io::Error::new(
                kind,
                "transient"
            )));
        }
        assert!(!is_transient_media_udp_error(&io::Error::new(
            io::ErrorKind::BrokenPipe,
            "fatal"
        )));
    }

    #[test]
    fn wait_udp_readable_returns_on_packet_and_on_timeout() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_nonblocking(true).unwrap();
        let addr = rx.local_addr().unwrap();

        let started = Instant::now();
        wait_udp_readable(&rx, Duration::from_millis(5));
        assert!(started.elapsed() < Duration::from_millis(200));

        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(b"hello", addr).unwrap();
        wait_udp_readable(&rx, Duration::from_millis(50));
        let mut buf = [0u8; 16];
        let (n, _) = rx.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"hello");
    }

    #[test]
    fn timer_resolution_guard_activates_1ms_and_drops_cleanly() {
        let guard = TimerResolutionGuard::new(1);
        #[cfg(windows)]
        assert_eq!(guard.0, 1);
        drop(guard);
    }

    #[test]
    fn decode_queue_drops_non_idr_immediately_and_retries_idr_until_slot_or_stop() {
        let (tx, rx) = mpsc::sync_channel::<DecodeUnit>(DECODE_QUEUE_CAPACITY);
        let stopped = AtomicBool::new(false);
        let local_stop = AtomicBool::new(false);

        for i in 0..DECODE_QUEUE_CAPACITY {
            assert_eq!(
                enqueue_decode_unit(
                    &tx,
                    DecodeUnit {
                        bytes: vec![i as u8],
                        timestamp: i as i64,
                        keyframe: false,
                    },
                    &stopped,
                    &local_stop,
                ),
                EnqueueDecode::Queued
            );
        }

        // Full queue: non-IDR waits at most the brief 5ms grace window before dropping.
        let started = Instant::now();
        assert_eq!(
            enqueue_decode_unit(
                &tx,
                DecodeUnit {
                    bytes: vec![99],
                    timestamp: 99,
                    keyframe: false,
                },
                &stopped,
                &local_stop,
            ),
            EnqueueDecode::DroppedNeedKeyframe
        );
        assert!(started.elapsed() < Duration::from_millis(200));

        // Slot freed during grace window: non-IDR frame is preserved instead of dropped.
        // Avoid sleep(2ms) here because default Windows timer granularity (15.6ms)
        // exceeds the 5ms non-IDR grace window on CI runners.
        let ready = Arc::new(std::sync::Barrier::new(2));
        let ready_consumer = Arc::clone(&ready);
        let consumer = std::thread::spawn(move || {
            ready_consumer.wait();
            std::thread::yield_now();
            let popped = rx.recv().unwrap();
            (rx, popped)
        });
        ready.wait();
        assert_eq!(
            enqueue_decode_unit(
                &tx,
                DecodeUnit {
                    bytes: vec![98],
                    timestamp: 98,
                    keyframe: false,
                },
                &stopped,
                &local_stop,
            ),
            EnqueueDecode::Queued
        );
        let (rx, popped) = consumer.join().unwrap();
        assert_eq!(popped.timestamp, 0);

        // Full queue + stop flag: IDR returns promptly instead of sleeping 20ms.
        local_stop.store(true, Ordering::Release);
        let started = Instant::now();
        assert_eq!(
            enqueue_decode_unit(
                &tx,
                DecodeUnit {
                    bytes: vec![100],
                    timestamp: 100,
                    keyframe: true,
                },
                &stopped,
                &local_stop,
            ),
            EnqueueDecode::DroppedNeedKeyframe
        );
        assert!(started.elapsed() < Duration::from_millis(5));

        // Disconnected receiver surfaces Disconnected immediately.
        local_stop.store(false, Ordering::Release);
        drop(rx);
        assert_eq!(
            enqueue_decode_unit(
                &tx,
                DecodeUnit {
                    bytes: vec![101],
                    timestamp: 101,
                    keyframe: true,
                },
                &stopped,
                &local_stop,
            ),
            EnqueueDecode::Disconnected
        );
    }

    #[test]
    fn expire_pending_drains_promoted_complete_keyframe_without_new_packets() {
        use crate::receive::tests::{packetize, KEY, PACKET_SIZE, VERSION};
        use crate::video_cipher::VideoCipher;

        let mut receiver = VideoReceiver::new(Some(&KEY), PACKET_SIZE, VERSION).unwrap();
        let mut cipher = VideoCipher::new(&KEY).unwrap();

        // Incomplete head frame 10 (push only shard 0 of a multi-shard frame).
        let mut frame10 = packetize(&vec![0x10; 120], 10, false, &mut cipher);
        assert!(frame10.len() > 1);
        assert_eq!(receiver.push(&mut frame10[0]), ReceiveEvent::Pending);
        assert_eq!(receiver.pending_frame_number(), Some(10));

        // Complete second frame 11 (keyframe) buffered behind incomplete frame 10.
        let keyframe11_bytes = vec![0x22; 40];
        let mut frame11 = packetize(&keyframe11_bytes, 11, true, &mut cipher);
        for shard in &mut frame11 {
            assert_eq!(receiver.push(shard), ReceiveEvent::Pending);
        }

        // Expire incomplete head frame 10 -> frame 11 is promoted and ready.
        assert!(receiver.expire_pending());

        let (video_tx, video_rx) = mpsc::channel();
        let (decode_tx, decode_rx) = mpsc::sync_channel(DECODE_QUEUE_CAPACITY);
        let rx_needs_idr = AtomicU8::new(0);
        let stopped = AtomicBool::new(false);
        let local_stop = AtomicBool::new(false);
        let mut needs_idr = false;
        let mut last_idr = Instant::now() - IDR_DEBOUNCE - Duration::from_millis(10);
        let mut clock = Timeline::default();
        let mut overload = DecodeOverloadState::new(60);

        let disconnected = drain_receive_events(
            ReceiveEvent::NeedKeyframe,
            &mut receiver,
            &rx_needs_idr,
            &mut needs_idr,
            &mut last_idr,
            &video_tx,
            &mut clock,
            &decode_tx,
            &mut overload,
            &stopped,
            &local_stop,
        );
        assert!(!disconnected);
        assert!(!needs_idr);
        assert_eq!(receiver.pending_frame_number(), None);

        // Frame 11 must be enqueued for decode without waiting for another UDP packet.
        let queued = decode_rx.try_recv().expect("promoted keyframe should be queued");
        assert!(queued.keyframe);
        assert_eq!(queued.bytes, keyframe11_bytes);

        // Promoted frame was already a keyframe, so no new NeedKeyframe should be requested.
        let mut saw_need_keyframe = false;
        while let Ok(ev) = video_rx.try_recv() {
            if matches!(ev, VideoEvent::NeedKeyframe) {
                saw_need_keyframe = true;
            }
        }
        assert!(!saw_need_keyframe);

        // Now verify the non-keyframe case: incomplete frame 12 + complete P-frame 13.
        let mut frame12 = packetize(&vec![0x12; 120], 12, false, &mut cipher);
        assert!(frame12.len() > 1);
        assert_eq!(receiver.push(&mut frame12[0]), ReceiveEvent::Pending);
        let mut frame13 = packetize(&vec![0x33; 40], 13, false, &mut cipher);
        for shard in &mut frame13 {
            assert_eq!(receiver.push(shard), ReceiveEvent::Pending);
        }
        assert!(receiver.expire_pending());

        let mut last_idr = Instant::now() - IDR_DEBOUNCE - Duration::from_millis(10);
        let disconnected = drain_receive_events(
            ReceiveEvent::NeedKeyframe,
            &mut receiver,
            &rx_needs_idr,
            &mut needs_idr,
            &mut last_idr,
            &video_tx,
            &mut clock,
            &decode_tx,
            &mut overload,
            &stopped,
            &local_stop,
        );
        assert!(!disconnected);
        assert!(needs_idr);
        assert!(decode_rx.try_recv().is_err());
        let mut saw_need_keyframe = false;
        while let Ok(ev) = video_rx.try_recv() {
            if matches!(ev, VideoEvent::NeedKeyframe) {
                saw_need_keyframe = true;
            }
        }
        assert!(saw_need_keyframe);
    }

    #[test]
    fn zero_output_and_none_decoded_frames_do_not_update_watchdog() {
        const PICTURE: &[u8] = include_bytes!("../test-data/white-640x360.h264");

        let last_ms = AtomicU64::new(NO_DECODED_FRAME_MS);
        let session_started = Instant::now() - Duration::from_millis(50);

        // Zero-output variants must leave dec_last_ms untouched at NO_DECODED_FRAME_MS.
        record_decoded_frame(&DecodedFrames::None, &last_ms, session_started);
        assert_eq!(last_ms.load(Ordering::Acquire), NO_DECODED_FRAME_MS);

        record_decoded_frame(&DecodedFrames::Sdr(Vec::new()), &last_ms, session_started);
        record_decoded_frame(&DecodedFrames::Hdr(Vec::new()), &last_ms, session_started);
        record_decoded_frame(&DecodedFrames::Yuv444(Vec::new()), &last_ms, session_started);
        assert_eq!(last_ms.load(Ordering::Acquire), NO_DECODED_FRAME_MS);
        assert!(is_video_timed_out(
            last_ms.load(Ordering::Acquire),
            STARTUP_TIMEOUT
        ));

        // A real non-empty decoded frame updates dec_last_ms and clears startup timeout.
        let mut decoder = crate::Decoder::open_software(crate::Codec::H264, 640, 360, 30).unwrap();
        let mut frames = decoder.push(PICTURE, 1_000_000).unwrap();
        frames.extend(decoder.finish().unwrap());
        assert!(!frames.is_empty());

        record_decoded_frame(&DecodedFrames::Sdr(frames), &last_ms, session_started);
        let recorded = last_ms.load(Ordering::Acquire);
        assert!(recorded < NO_DECODED_FRAME_MS);
        assert!(!is_video_timed_out(
            recorded,
            Duration::from_millis(recorded) + VIDEO_TIMEOUT - Duration::from_millis(1)
        ));

        // Subsequent DecodedFrames::None / empty output must not push dec_last_ms forward.
        let later_session_started = Instant::now() - VIDEO_TIMEOUT;
        record_decoded_frame(&DecodedFrames::None, &last_ms, later_session_started);
        assert_eq!(last_ms.load(Ordering::Acquire), recorded);
        assert!(is_video_timed_out(
            last_ms.load(Ordering::Acquire),
            Duration::from_millis(recorded) + VIDEO_TIMEOUT
        ));
    }

    #[test]
    fn pending_hdr_gate_releases_after_timeout_when_host_never_sends_hdr_status() {
        let mut gate = PendingHdrGate::default();
        let t0 = Instant::now();
        let make_hdr_batch = || {
            DecodedFrames::Yuv444(vec![Packed444Frame {
                width: 64,
                height: 32,
                timestamp: Some(1),
                bytes: vec![0; 64 * 32 * 4],
                gpu_frame: None,
                format: Packed444Format::Y410,
            }])
        };

        // First frame buffered while host_hdr is None.
        let (released, timed_out) = gate.push(make_hdr_batch(), t0);
        assert!(released.is_none());
        assert!(!timed_out);
        assert!(!gate.is_released(None));

        // Before PENDING_HDR_TIMEOUT elapses, poll_release still withholds.
        let (released, timed_out) =
            gate.poll_release(None, t0 + PENDING_HDR_TIMEOUT - Duration::from_millis(1));
        assert!(released.is_none());
        assert!(!timed_out);

        // Once PENDING_HDR_TIMEOUT elapses (even with only 1 static frame), it releases with fallback.
        let (released, timed_out) = gate.poll_release(None, t0 + PENDING_HDR_TIMEOUT);
        assert!(released.is_some());
        assert!(timed_out);
        assert!(gate.is_fallback_released());
        assert!(gate.is_released(None));

        // Subsequent frames pass through immediately without triggering another timeout warning.
        let (released, timed_out) =
            gate.push(make_hdr_batch(), t0 + PENDING_HDR_TIMEOUT + Duration::from_millis(16));
        assert!(released.is_some());
        assert!(!timed_out);
    }

    #[test]
    fn pending_hdr_gate_releases_at_frame_cap_and_honors_early_host_confirmation() {
        let make_hdr_batch = || {
            DecodedFrames::Yuv444(vec![Packed444Frame {
                width: 64,
                height: 32,
                timestamp: Some(2),
                bytes: vec![0; 64 * 32 * 4],
                gpu_frame: None,
                format: Packed444Format::Y410,
            }])
        };

        // Frame-cap path: high-fps burst without HDR_STATUS releases at PENDING_HDR_MAX_FRAMES.
        let mut cap_gate = PendingHdrGate::default();
        let t0 = Instant::now();
        for i in 1..PENDING_HDR_MAX_FRAMES {
            let (released, timed_out) =
                cap_gate.push(make_hdr_batch(), t0 + Duration::from_millis(i as u64));
            assert!(released.is_none());
            assert!(!timed_out);
        }
        let (released, timed_out) = cap_gate.push(
            make_hdr_batch(),
            t0 + Duration::from_millis(PENDING_HDR_MAX_FRAMES as u64),
        );
        assert!(released.is_some());
        assert!(timed_out);
        assert!(cap_gate.is_fallback_released());

        // Normal confirmation path: host_hdr == Some(true) releases immediately with timed_out == false.
        let mut confirmed_gate = PendingHdrGate::default();
        assert!(confirmed_gate.push(make_hdr_batch(), t0).0.is_none());
        let (released, timed_out) =
            confirmed_gate.poll_release(Some(true), t0 + Duration::from_millis(50));
        assert!(released.is_some());
        assert!(!timed_out);
        assert!(!confirmed_gate.is_fallback_released());
        assert!(confirmed_gate.is_released(Some(true)));
    }

    #[test]
    fn record_decode_timing_counts_decoded_frames_rather_than_raw_pushes() {
        let us_total = AtomicU64::new(0);
        let frame_count = AtomicU32::new(0);

        // Buffering push with 0 output frames accumulates time without incrementing decoded frame count.
        record_decode_timing(Duration::from_micros(300), 0, &us_total, &frame_count);
        assert_eq!(us_total.load(Ordering::Relaxed), 300);
        assert_eq!(frame_count.load(Ordering::Relaxed), 0);

        // Next push emits 2 decoded frames -> total 1000us across 2 frames = 0.5ms/frame.
        record_decode_timing(Duration::from_micros(700), 2, &us_total, &frame_count);
        assert_eq!(us_total.load(Ordering::Relaxed), 1000);
        assert_eq!(frame_count.load(Ordering::Relaxed), 2);
        let avg_ms = us_total.load(Ordering::Relaxed) as f32
            / (frame_count.load(Ordering::Relaxed) as f32 * 1000.0);
        assert!((avg_ms - 0.5).abs() < 1e-6);
    }

    #[test]
    fn decode_overload_recommends_sustainable_fps_cap_and_expands_pframe_grace() {
        let mut overload = DecodeOverloadState::new(120);
        let t0 = Instant::now();
        // Normal fast decode -> default 5ms P-frame grace, no FPS cap.
        assert!(!overload.record_sample(Some(4.0), Some(0.0), t0));
        assert_eq!(overload.enqueue_grace_ms(false, t0), 5);
        assert_eq!(overload.recommended_fps_cap(), None);

        // Sustained 15.9ms decode at 120 FPS with 0% network loss (GH#37 scenario).
        let t1 = t0 + Duration::from_secs(1);
        let t2 = t0 + Duration::from_secs(2);
        assert!(!overload.record_sample(Some(15.9), Some(0.0), t1));
        assert!(overload.record_sample(Some(15.9), Some(0.0), t2));
        // 1000 / (15.9 * 1.15) = 54.68 -> stepped cap 60 FPS (< 120).
        assert_eq!(overload.recommended_fps_cap(), Some(60));
        assert_eq!(overload.maybe_apply_fps_cap(), Some(60));
        // Repeated call at same level does not spam another notice.
        assert_eq!(overload.maybe_apply_fps_cap(), None);
        // P-frame grace expands to ~16ms so decoder can drain a slot instead of GOP avalanche.
        assert_eq!(overload.enqueue_grace_ms(false, t2), 16);
        assert_eq!(overload.enqueue_grace_ms(true, t2), 20);
    }

    #[test]
    fn decode_overload_does_not_cap_fps_under_high_network_loss() {
        let mut overload = DecodeOverloadState::new(120);
        let t0 = Instant::now();
        overload.record_sample(Some(18.0), Some(5.0), t0);
        overload.record_sample(Some(18.0), Some(5.0), t0 + Duration::from_secs(1));
        assert_eq!(overload.recommended_fps_cap(), None);
        assert_eq!(overload.enqueue_grace_ms(false, t0 + Duration::from_secs(1)), 5);
    }
}
