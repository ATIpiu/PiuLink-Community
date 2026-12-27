use super::{
    show_picture,
    state::{Controls, FrameSlot, GpuSlot, Picture, PictureFormat},
    STARTUP_PHASE,
};
use crate::{
    frame_pacing::FramePacer,
    ipc::{Bridge, MicrophoneState},
    pads::Pads,
    stream_bar,
    virtual_pad::VirtualPadInput,
};
use piulink_windows_player::{
    BitrateController, BitrateSample, GpuFrame, Input, Nv12Frame, P010Frame, Packed444Frame,
    PlaybackHooks, StartupPhase, VideoProfile,
};
use std::{
    io,
    ptr::null,
    sync::{atomic::Ordering, mpsc, Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::InvalidateRect,
    UI::WindowsAndMessaging::{PostMessageW, HTCLIENT, WM_SETCURSOR},
};

const TELEMETRY_RECONNECT_INITIAL: Duration = Duration::from_millis(500);
const TELEMETRY_RECONNECT_MAX: Duration = Duration::from_secs(10);
const TELEMETRY_DISCONNECTED_DETAIL: &str = "串流控制通道已断开。";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TelemetryReconnectState {
    consecutive_failures: u32,
    next_attempt_at: Option<Instant>,
}

impl TelemetryReconnectState {
    fn can_attempt(&self, now: Instant) -> bool {
        self.next_attempt_at.is_none_or(|until| now >= until)
    }

    fn record_failure(&mut self, now: Instant) {
        let shift = self.consecutive_failures.min(5);
        let delay = TELEMETRY_RECONNECT_INITIAL
            .saturating_mul(1u32 << shift)
            .min(TELEMETRY_RECONNECT_MAX);
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.next_attempt_at = Some(now + delay);
    }

    fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.next_attempt_at = None;
    }
}

fn attempt_telemetry_reconnect<B, E>(
    telemetry: &mut Option<B>,
    telemetry_name: Option<&str>,
    reconnect: &mut TelemetryReconnectState,
    now: Instant,
    open: impl FnOnce(&str) -> Result<B, E>,
) -> Option<bool> {
    if telemetry.is_some() {
        return None;
    }
    let name = telemetry_name?;
    if !reconnect.can_attempt(now) {
        return None;
    }
    match open(name) {
        Ok(bridge) => {
            *telemetry = Some(bridge);
            reconnect.record_success();
            Some(true)
        }
        Err(_) => {
            reconnect.record_failure(now);
            Some(false)
        }
    }
}

pub(super) struct Hooks {
    pub(super) window: usize,
    pub(super) frames: FrameSlot,
    pub(super) gpu_surface: GpuSlot,
    pub(super) pacer: Option<FramePacer<Arc<Picture>>>,
    pub(super) input: mpsc::Receiver<Input>,
    pub(super) telemetry: Option<Bridge>,
    pub(super) telemetry_name: Option<String>,
    pub(super) telemetry_reconnect: TelemetryReconnectState,
    pub(super) first_reported: bool,
    pub(super) last_startup_notice: Instant,
    pub(super) measured: Instant,
    pub(super) frame_count: u32,
    pub(super) controls: Arc<Controls>,
    pub(super) pads: Pads,
    pub(super) virtual_pad: Option<VirtualPadInput>,
    pub(super) background_gamepad: bool,
    pub(super) mute_on_focus_loss: bool,
    pub(super) hdr_ready: bool,
    pub(super) sequence: u64,
    pub(super) rate: BitrateController,
    pub(super) rate_started: Instant,
    pub(super) rate_sampled: Instant,
    pub(super) pending_cursor_hide_resend: bool,
}

impl PlaybackHooks for Hooks {
    fn startup(&mut self, phase: StartupPhase) {
        unsafe {
            PostMessageW(self.window as HWND, STARTUP_PHASE, phase as usize, 0);
        }
    }

    fn wants_foundation_microphone(&self) -> bool {
        self.controls.foundation_microphone
    }

    fn negotiated_microphone(&mut self, port: Option<u16>) {
        self.controls
            .microphone_port
            .store(port.unwrap_or(0), Ordering::Release);
    }

    fn negotiated_video(&mut self, profile: VideoProfile) {
        if let Ok(mut performance) = self.controls.performance.lock() {
            performance.profile = Some(profile);
        }
        if self.controls.hud_visible() {
            unsafe { InvalidateRect(self.window as HWND, null(), 0) };
        }
    }

    fn decoder_backend(&mut self, backend: &'static str) {
        if let Ok(mut performance) = self.controls.performance.lock() {
            performance.decoder_backend = Some(backend);
        }
    }

    fn service_presentation(&mut self) -> io::Result<()> {
        if self.telemetry.is_none() && self.sequence > 0 {
            self.maybe_connect_telemetry(Instant::now());
        }
        if self.first_reported || self.telemetry.is_none() {
            return Ok(());
        }
        if self.controls.first_presented.load(Ordering::Acquire) {
            if self.report(0.0, true).is_ok() {
                self.first_reported = true;
            } else {
                self.degrade_telemetry();
            }
        } else if self.last_startup_notice.elapsed() >= Duration::from_secs(1) {
            if self.report_pending_presentation().is_err() {
                self.degrade_telemetry();
            }
        }
        Ok(())
    }

    fn gpu_frames_ready(&self) -> bool {
        self.gpu_surface
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|h| !h.is_failed()))
            .unwrap_or(false)
    }

    fn frame(&mut self, frame: Nv12Frame) -> io::Result<()> {
        self.publish_frame(
            frame.width,
            frame.height,
            frame.bytes,
            frame.gpu_frame,
            frame.timestamp,
            PictureFormat::Nv12,
        )
    }

    fn hdr_supported(&self) -> bool {
        self.hdr_ready
    }

    fn hdr_fallback_to_sdr(&self) -> bool {
        true
    }

    fn notice(&mut self, message: &str) {
        stream_bar::push_hot_apply_toast(message);
    }

    fn yuv444_supported(&self) -> bool {
        true
    }

    fn yuv444_frame(&mut self, frame: Packed444Frame) -> io::Result<()> {
        self.publish_frame(
            frame.width,
            frame.height,
            frame.bytes,
            frame.gpu_frame,
            frame.timestamp,
            PictureFormat::Chroma444(frame.format),
        )
    }

    fn hdr_frame(&mut self, frame: P010Frame) -> io::Result<()> {
        self.publish_frame(
            frame.width,
            frame.height,
            frame.bytes,
            frame.gpu_frame,
            frame.timestamp,
            PictureFormat::P010,
        )
    }

    fn input(&mut self) -> Option<Input> {
        let fps = f64::from(self.controls.fps_milli.load(Ordering::Relaxed)) / 1000.0;
        let mut applied_fps = None;
        let bridge_input = if let Some(pipe) =
            self.telemetry.as_mut().filter(|_| self.first_reported)
        {
            let microphone = self.controls.microphone_intent.swap(0, Ordering::AcqRel);
            let open_file_transfer = self
                .controls
                .file_transfer_intent
                .swap(false, Ordering::AcqRel);
            let open_unlock_screen = self
                .controls
                .unlock_screen_intent
                .swap(false, Ordering::AcqRel);
            let switch_codec = self
                .controls
                .codec_switch_intent
                .swap(0, Ordering::AcqRel);
            let auto_fit = self
                .controls
                .auto_fit_intent
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            let remote_scale = self
                .controls
                .remote_scale_intent
                .swap(0, Ordering::AcqRel);
            let pending_drops: Vec<_> = self
                .controls
                .pending_drops
                .lock()
                .map(|mut queue| queue.drain(..).collect())
                .unwrap_or_default();
            let drag_out = self
                .controls
                .drag_out_intent
                .swap(false, Ordering::AcqRel);
            let allow_file_ops = !self.controls.view_only.load(Ordering::Relaxed);
            let mut pipe_failed = false;
            if microphone != 0 {
                if let Err(err) = pipe.request_microphone(
                    microphone > 0,
                    self.controls.microphone_port.load(Ordering::Acquire),
                ) {
                    eprintln!("WARN: microphone IPC request failed: {err}");
                    pipe_failed = true;
                }
            }
            if open_file_transfer && allow_file_ops {
                if let Err(err) = pipe.request_open_file_transfer() {
                    eprintln!("WARN: open file transfer IPC request failed: {err}");
                    stream_bar::push_hot_apply_toast("打开文件传输窗口失败");
                    pipe_failed = true;
                }
            }
            if open_unlock_screen {
                if let Err(err) = pipe.request_open_unlock_screen() {
                    eprintln!("WARN: open unlock screen IPC request failed: {err}");
                    stream_bar::push_hot_apply_toast("打开解锁屏幕窗口失败");
                    pipe_failed = true;
                }
            }
            if switch_codec != 0 {
                let codec = crate::stream_panel::codec_label(switch_codec.saturating_sub(1));
                if let Err(err) = pipe.request_switch_codec(codec) {
                    eprintln!("WARN: switch codec IPC request failed: {err}");
                    stream_bar::push_hot_apply_toast(format!("切换编解码器至 {codec} 失败"));
                    pipe_failed = true;
                }
            }
            if let Some(target) = auto_fit {
                if let Err(err) = pipe.request_auto_fit_stream(
                    target.width,
                    target.height,
                    target.dpi_percent,
                    target.fullscreen,
                ) {
                    eprintln!("WARN: auto-fit IPC request failed: {err}");
                    pipe_failed = true;
                }
            }
            if remote_scale >= 100 {
                if let Err(err) = pipe.request_remote_display_scale(remote_scale) {
                    eprintln!("WARN: remote display scale IPC request failed: {err}");
                    stream_bar::push_hot_apply_toast("远端显示缩放请求发送失败");
                    pipe_failed = true;
                }
            }
            if allow_file_ops {
                let mut drop_failed = false;
                for drop_event in pending_drops {
                    if let Err(err) = pipe.send_dropped_files(
                        &drop_event.paths,
                        drop_event.drop_nx,
                        drop_event.drop_ny,
                    ) {
                        eprintln!("WARN: dropped files IPC send failed: {err}");
                        drop_failed = true;
                        pipe_failed = true;
                    }
                }
                if drop_failed {
                    stream_bar::push_hot_apply_toast("拖拽文件传输发送失败，请重试");
                }
                if drag_out {
                    if let Err(err) = pipe.request_drag_out() {
                        eprintln!("WARN: drag-out IPC request failed: {err}");
                        pipe_failed = true;
                    }
                }
            } else if !pending_drops.is_empty() {
                stream_bar::push_hot_apply_toast("当前为仅观看模式，无法拖入发送文件");
            }
            let poll_result = pipe.poll(
                fps,
                self.controls.live_display,
                self.controls.bitrate_ceiling,
                |status| {
                    if let Some(Ok(mut mic)) =
                        self.controls.microphone.as_ref().map(Mutex::lock)
                    {
                        let changed = mic.state != status.state;
                        *mic = status;
                        if changed {
                            unsafe { InvalidateRect(self.window as HWND, null(), 0) };
                        }
                    }
                },
                |new_fps| applied_fps = Some(new_fps),
                || unsafe {
                    InvalidateRect(self.window as HWND, null(), 0);
                },
            );
            match poll_result {
                Ok(input) => {
                    if pipe_failed {
                        self.degrade_telemetry();
                    }
                    input
                }
                Err(_) => {
                    self.degrade_telemetry();
                    None
                }
            }
        } else {
            None
        };
        if let Some(new_fps) = applied_fps {
            self.rate.set_fps(u32::from(new_fps));
            if let Some(pacer) = &self.pacer {
                pacer.set_fps(new_fps);
            }
        }
        if let Some(input) = bridge_input.or_else(|| self.input.try_recv().ok()) {
            match input {
                Input::Extension {
                    operation: 1,
                    value,
                } => {
                    self.rate.select_manual(value);
                }
                Input::Extension {
                    operation: 2,
                    value: 2,
                } => {
                    self.rate.restore_auto();
                }
                _ => return Some(input),
            }
        }
        if self.pending_cursor_hide_resend {
            self.pending_cursor_hide_resend = false;
            let retries = self
                .controls
                .remote_cursor_hide_retries
                .load(Ordering::Acquire);
            if retries < super::state::REMOTE_CURSOR_ACK_MAX_RETRIES
                && !self.controls.remote_cursor_hidden_acked.load(Ordering::Acquire)
                && self.controls.remote_cursor_hide_sent_ms.load(Ordering::Acquire) != 0
                && !self.controls.cursor_hidden.load(Ordering::Relaxed)
            {
                self.controls
                    .remote_cursor_hide_retries
                    .store(retries.saturating_add(1), Ordering::Release);
                return Some(Input::Extension {
                    operation: 4,
                    value: 1,
                });
            }
        }
        self.publish_rate();
        self.rate.poll(self.rate_time()).or_else(|| {
            let allow_input = !self.controls.view_only.load(Ordering::Relaxed);
            self.pads.next_with_virtual(
                allow_input
                    && (self.background_gamepad || self.controls.focused.load(Ordering::Relaxed)),
                allow_input
                    .then(|| self.virtual_pad.as_ref().and_then(VirtualPadInput::snapshot))
                    .flatten(),
            )
        })
    }

    fn muted(&self) -> bool {
        self.controls.muted.load(Ordering::Relaxed)
            || (self.mute_on_focus_loss && !self.controls.focused.load(Ordering::Relaxed))
    }

    fn control(&mut self, kind: u16, payload: &[u8]) {
        self.pads.feedback(kind, payload);
        self.rate.acknowledge(kind, payload);
        self.publish_rate();
        if kind != 0x55a1 || payload.len() != 8 {
            return;
        }
        let (Ok(op_bytes), Ok(val_bytes)) = (payload[..4].try_into(), payload[4..].try_into())
        else {
            return;
        };
        let operation = u32::from_le_bytes(op_bytes);
        let value = i32::from_le_bytes(val_bytes);
        if operation == 0 {
            self.controls
                .rate_supported
                .store(value & 1 != 0, Ordering::Release);
            if value & 4 == 0 {
                // Legacy host does not support op=4 remote cursor hide ack; stop waiting
                // immediately so the local cursor is not hidden during the 1.5s grace window.
                self.pending_cursor_hide_resend = false;
                let was_waiting = self
                    .controls
                    .remote_cursor_hide_sent_ms
                    .swap(0, Ordering::AcqRel)
                    != 0;
                self.controls
                    .remote_cursor_hide_retries
                    .store(0, Ordering::Release);
                if was_waiting {
                    unsafe {
                        PostMessageW(
                            self.window as HWND,
                            WM_SETCURSOR,
                            self.window,
                            HTCLIENT as isize,
                        );
                    }
                }
            } else if !self.controls.remote_cursor_hidden_acked.load(Ordering::Acquire)
                && self.controls.remote_cursor_hide_sent_ms.load(Ordering::Acquire) != 0
                && !self.controls.cursor_hidden.load(Ordering::Relaxed)
            {
                self.pending_cursor_hide_resend = true;
            }
        } else if operation == 4 {
            let acked = value == 1;
            if acked {
                self.pending_cursor_hide_resend = false;
                self.controls
                    .remote_cursor_hide_sent_ms
                    .store(0, Ordering::Release);
                self.controls
                    .remote_cursor_hide_retries
                    .store(0, Ordering::Release);
            }
            let prev = self
                .controls
                .remote_cursor_hidden_acked
                .swap(acked, Ordering::AcqRel);
            if prev != acked {
                unsafe {
                    PostMessageW(
                        self.window as HWND,
                        WM_SETCURSOR,
                        self.window,
                        HTCLIENT as isize,
                    );
                }
            }
        } else if operation == 5 {
            let next_shape = value.max(0) as u32;
            let prev = self
                .controls
                .remote_cursor_shape
                .swap(next_shape, Ordering::AcqRel);
            if prev != next_shape {
                unsafe {
                    PostMessageW(
                        self.window as HWND,
                        WM_SETCURSOR,
                        self.window,
                        HTCLIENT as isize,
                    );
                }
            }
        } else if operation == 6 {
            if value == 2 {
                self.controls.host_screen_off.store(true, Ordering::Release);
                super::state::save_host_screen_off(true);
                stream_bar::push_hot_apply_toast("隐私屏 · 已开启");
            } else if value == 1 {
                self.controls.host_screen_off.store(false, Ordering::Release);
                super::state::save_host_screen_off(false);
                stream_bar::push_hot_apply_toast("隐私屏 · 已关闭");
            } else {
                self.controls.host_screen_off.store(false, Ordering::Release);
                stream_bar::push_hot_apply_toast("当前主机暂不支持隐私屏");
            }
        } else if operation == 7 {
            if value == 2 {
                self.controls
                    .lock_on_disconnect
                    .store(true, Ordering::Release);
                super::state::save_lock_on_disconnect(true);
                stream_bar::push_hot_apply_toast("断开后锁定主机 · 已开启");
            } else if value == 1 {
                self.controls
                    .lock_on_disconnect
                    .store(false, Ordering::Release);
                super::state::save_lock_on_disconnect(false);
                stream_bar::push_hot_apply_toast("断开后锁定主机 · 已关闭");
            } else {
                self.controls
                    .lock_on_disconnect
                    .store(false, Ordering::Release);
                stream_bar::push_hot_apply_toast("当前主机暂不支持断开后自动锁屏");
            }
        }
    }

    fn bitrate_sample(&mut self, mut sample: BitrateSample) {
        let elapsed = self.rate_sampled.elapsed().as_secs_f32();
        self.rate_sampled = Instant::now();
        if let Ok(mut render) = self.controls.render_measurement.lock() {
            let (frames, time) = std::mem::take(&mut *render);
            if elapsed > 0.0 && self.controls.painting.load(Ordering::Relaxed) {
                sample.rendered_fps = Some(frames as f32 / elapsed);
                sample.render_ms =
                    (frames != 0).then(|| time.as_secs_f32() * 1000.0 / frames as f32);
            }
        }
        self.rate.observe(self.rate_time(), sample);
        self.publish_rate();
        super::state::log_stream_trace(
            "stream.sample",
            serde_json::json!({
                "receivedFps": sample.received_fps,
                "renderedFps": sample.rendered_fps,
                "receivedKbps": sample.received_kbps,
                "networkLoss": sample.network_loss_percent,
                "jitterLoss": sample.jitter_loss_percent,
                "rttMs": sample.rtt_ms,
                "hostMs": sample.host_ms,
                "decodeMs": sample.decode_ms,
                "renderMs": sample.render_ms,
            }),
        );
        if let Ok(mut performance) = self.controls.performance.lock() {
            performance.sample = Some(sample);
        }
        if self.controls.hud_visible() {
            unsafe { InvalidateRect(self.window as HWND, null(), 0) };
        }
    }
}

impl Hooks {
    fn publish_frame(
        &mut self,
        width: u32,
        height: u32,
        bytes: Vec<u8>,
        gpu_frame: Option<GpuFrame>,
        timestamp: Option<i64>,
        format: PictureFormat,
    ) -> io::Result<()> {
        self.sequence += 1;
        let picture = Arc::new(Picture {
            width,
            height,
            bytes,
            gpu_frame,
            serial: self.sequence,
            format,
            bitmap: OnceLock::new(),
        });
        if let Some(pacer) = &self.pacer {
            pacer.submit(timestamp, picture);
        } else {
            show_picture(
                self.window,
                &self.frames,
                &self.gpu_surface,
                &self.controls,
                picture,
            )?;
        }
        self.frame_count += 1;
        if self.telemetry.is_none() {
            self.maybe_connect_telemetry(Instant::now());
        }
        if self.measured.elapsed() >= Duration::from_secs(1) {
            let fps = f64::from(self.frame_count) / self.measured.elapsed().as_secs_f64();
            if self.report(fps, false).is_err() {
                self.degrade_telemetry();
            }
            self.measured = Instant::now();
            self.frame_count = 0;
        }
        Ok(())
    }

    fn maybe_connect_telemetry(&mut self, now: Instant) {
        let Some(connected) = attempt_telemetry_reconnect(
            &mut self.telemetry,
            self.telemetry_name.as_deref(),
            &mut self.telemetry_reconnect,
            now,
            Bridge::open,
        ) else {
            return;
        };
        if !connected {
            self.mark_telemetry_disconnected();
            return;
        }
        let mut cleared_mic = false;
        if let Some(Ok(mut mic)) = self.controls.microphone.as_ref().map(Mutex::lock) {
            if mic.state == MicrophoneState::Failed
                && mic.detail == TELEMETRY_DISCONNECTED_DETAIL
            {
                mic.state = MicrophoneState::Off;
                mic.detail.clear();
                cleared_mic = true;
            }
        }
        if cleared_mic {
            unsafe { InvalidateRect(self.window as HWND, null(), 0) };
        }
        if !self.first_reported {
            if self.controls.first_presented.load(Ordering::Acquire) {
                if self.report(0.0, true).is_ok() {
                    self.first_reported = true;
                } else {
                    self.degrade_telemetry();
                }
            } else if self.report_pending_presentation().is_err() {
                self.degrade_telemetry();
            }
        } else {
            let fps = f64::from(self.controls.fps_milli.load(Ordering::Relaxed)) / 1000.0;
            if self.report(fps, false).is_err() {
                self.degrade_telemetry();
            }
        }
    }

    fn rate_time(&self) -> u64 {
        self.rate_started.elapsed().as_millis() as u64
    }

    fn publish_rate(&self) {
        let rate = self.rate.telemetry();
        let req = rate
            .requested_kbps
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(-1);
        let ack = rate
            .confirmed_kbps
            .and_then(|v| i32::try_from(v).ok())
            .unwrap_or(-1);
        self.controls.requested_bitrate.store(req, Ordering::Relaxed);
        self.controls.applied_bitrate.store(ack, Ordering::Relaxed);
        self.controls
            .auto_active
            .store(rate.auto_selected, Ordering::Relaxed);
    }

    fn mark_telemetry_disconnected(&mut self) {
        let mut updated = false;
        if let Some(Ok(mut mic)) = self.controls.microphone.as_ref().map(Mutex::lock) {
            if mic.state != MicrophoneState::Failed
                || mic.detail != TELEMETRY_DISCONNECTED_DETAIL
            {
                mic.state = MicrophoneState::Failed;
                mic.detail = TELEMETRY_DISCONNECTED_DETAIL.into();
                updated = true;
            }
        }
        if updated {
            unsafe { InvalidateRect(self.window as HWND, null(), 0) };
        }
    }

    fn degrade_telemetry(&mut self) {
        self.telemetry_reconnect.record_failure(Instant::now());
        self.mark_telemetry_disconnected();
        self.telemetry = None;
    }

    fn report(&mut self, fps: f64, first: bool) -> io::Result<()> {
        self.controls
            .fps_milli
            .store((fps * 1000.0) as i32, Ordering::Relaxed);
        if let Some(pipe) = self
            .telemetry
            .as_mut()
            .filter(|_| first || self.first_reported)
        {
            pipe.report(
                fps,
                first,
                self.controls.live_display,
                self.rate.telemetry(),
            )?;
        }
        Ok(())
    }

    fn report_pending_presentation(&mut self) -> io::Result<()> {
        if let Some(pipe) = &mut self.telemetry {
            pipe.waiting_for_presentation(!self.controls.painting.load(Ordering::Relaxed))?;
            self.last_startup_notice = Instant::now();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_reconnect_preserves_pipe_name_and_backs_off_until_recovery() {
        let mut telemetry: Option<String> = None;
        let telemetry_name = Some("piulink-engine-1234-test".to_string());
        let mut reconnect = TelemetryReconnectState::default();
        let t0 = Instant::now();
        let mut attempts = 0usize;

        // First attempt fails -> backoff 500ms, pipe name preserved.
        let res = attempt_telemetry_reconnect(
            &mut telemetry,
            telemetry_name.as_deref(),
            &mut reconnect,
            t0,
            |name| {
                attempts += 1;
                assert_eq!(name, "piulink-engine-1234-test");
                Err::<String, _>("pipe busy")
            },
        );
        assert_eq!(res, Some(false));
        assert!(telemetry.is_none());
        assert_eq!(attempts, 1);

        // Attempt before backoff elapses is skipped.
        let skipped = attempt_telemetry_reconnect(
            &mut telemetry,
            telemetry_name.as_deref(),
            &mut reconnect,
            t0 + Duration::from_millis(499),
            |_| {
                attempts += 1;
                Ok::<String, &str>("should-not-run".into())
            },
        );
        assert_eq!(skipped, None);
        assert_eq!(attempts, 1);

        // Second failure at +500ms doubles backoff to 1000ms.
        let t1 = t0 + TELEMETRY_RECONNECT_INITIAL;
        let res2 = attempt_telemetry_reconnect(
            &mut telemetry,
            telemetry_name.as_deref(),
            &mut reconnect,
            t1,
            |_| {
                attempts += 1;
                Err::<String, _>("still down")
            },
        );
        assert_eq!(res2, Some(false));
        assert_eq!(attempts, 2);
        assert!(!reconnect.can_attempt(t1 + Duration::from_millis(999)));
        assert!(reconnect.can_attempt(t1 + Duration::from_secs(1)));

        // Reconnect succeeds once backoff expires and resets failure counter.
        let t2 = t1 + Duration::from_secs(1);
        let res3 = attempt_telemetry_reconnect(
            &mut telemetry,
            telemetry_name.as_deref(),
            &mut reconnect,
            t2,
            |name| {
                attempts += 1;
                Ok::<String, &str>(format!("connected:{name}"))
            },
        );
        assert_eq!(res3, Some(true));
        assert_eq!(telemetry.as_deref(), Some("connected:piulink-engine-1234-test"));
        assert_eq!(reconnect.consecutive_failures, 0);
        assert!(reconnect.next_attempt_at.is_none());

        // Mid-session drop can reconnect again using the preserved pipe name.
        telemetry = None;
        reconnect.record_failure(t2);
        assert!(!reconnect.can_attempt(t2 + Duration::from_millis(400)));
        let res4 = attempt_telemetry_reconnect(
            &mut telemetry,
            telemetry_name.as_deref(),
            &mut reconnect,
            t2 + TELEMETRY_RECONNECT_INITIAL,
            |name| Ok::<String, &str>(format!("reconnected:{name}")),
        );
        assert_eq!(res4, Some(true));
        assert_eq!(
            telemetry.as_deref(),
            Some("reconnected:piulink-engine-1234-test")
        );

        // Repeated failures cap backoff at TELEMETRY_RECONNECT_MAX.
        let mut cap_state = TelemetryReconnectState::default();
        let mut now = t0;
        for _ in 0..10 {
            cap_state.record_failure(now);
            let next = cap_state.next_attempt_at.unwrap();
            assert!(next.duration_since(now) <= TELEMETRY_RECONNECT_MAX);
            now = next;
        }
        assert_eq!(
            cap_state.next_attempt_at.unwrap().duration_since(now - TELEMETRY_RECONNECT_MAX),
            TELEMETRY_RECONNECT_MAX
        );
    }
}
