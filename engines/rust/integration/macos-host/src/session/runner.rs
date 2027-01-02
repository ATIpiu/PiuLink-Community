use crate::{
    applications::Application,
    audio::{Audio, AudioInput, Layout as AudioLayout},
    codec_support::CodecSupport,
    control::Control,
    display_modes::{self, DesktopChange},
    listener::HostAddress,
    media_udp::Endpoint,
    rtsp_setup_target::SetupChannel,
    video::{Codec, Packetizer},
    virtual_displays::VirtualDisplays,
};
use anyhow::{bail, ensure, Result};
use std::{
    io,
    net::{SocketAddr, TcpListener},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

use super::{
    capture::{decoder_start, CaptureSwitch, CaptureWorker},
    display_available, display_power,
    mode::{Mode, Offer},
    rtsp::{read_request, send_record, Request},
    types::{
        CaptureState, DisplaySwitchError, SwitchRequest, CAPTURE_TIMEOUT, DESKTOP_MODE_TIMEOUT,
        NEGOTIATION_TIMEOUT, REQUEST_TIMEOUT, VIDEO_FEC_PERCENTAGE,
    },
};

pub(super) struct Session {
    pub(super) rtsp: TcpListener,
    pub(super) audio: Option<Endpoint>,
    pub(super) video: Endpoint,
    pub(super) control: Control,
    pub(super) application: Option<Application>,
    pub(super) resumable: Arc<AtomicBool>,
    pub(super) codecs: CodecSupport,
    pub(super) hdr: Option<bool>,
    pub(super) audio_channels: usize,
    pub(super) mute_local_audio: bool,
    pub(super) capture_state: Arc<Mutex<CaptureState>>,
    pub(super) switch_requests: mpsc::Receiver<SwitchRequest>,
    pub(super) key: Zeroizing<[u8; 16]>,
    pub(super) key_id: u32,
    pub(super) remote: HostAddress,
    pub(super) token: u32,
    pub(super) ping: String,
    pub(super) id: String,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) capture: PathBuf,
    pub(super) headless: bool,
}

impl Session {
    pub(super) fn run(self, virtual_displays: Option<&Mutex<VirtualDisplays>>) -> Result<()> {
        let headless = self.headless;
        if !headless {
            let _ = display_power::wake_display();
        }
        self.run_with_display_probe(
            |id| display_available(id, headless, virtual_displays),
            |id| {
                !headless
                    && !virtual_displays.is_some_and(|manager| {
                        manager
                            .try_lock()
                            .map(|mut guard| guard.contains(id))
                            .unwrap_or(false)
                    })
                    && display_power::display_can_stay_awake(id)
            },
            display_power::PowerAssertion::acquire,
        )
    }

    pub(super) fn run_with_display_probe<T>(
        mut self,
        display_active: impl Fn(u32) -> bool,
        display_power_eligible: impl Fn(u32) -> bool,
        acquire_display_power: impl Fn() -> Option<T>,
    ) -> Result<()> {
        let Some(offer) = self.negotiate()? else {
            return Ok(());
        };
        if let Some(application) = &self.application {
            application.open(&self.stop)?;
            self.resumable.store(true, Ordering::Release);
        }
        let input = if self.headless {
            AudioInput::HeadlessTone
        } else {
            AudioInput::SystemCapture(self.capture.with_file_name("PiuLinkAudioCapture"))
        };
        let _audio = match self.audio.take() {
            Some(endpoint) => match Audio::start(
                input,
                endpoint,
                *self.key,
                self.key_id,
                offer.audio_ms,
                offer.audio,
                self.mute_local_audio,
                self.stop.clone(),
            ) {
                Ok(audio) => Some(audio),
                Err(error) => {
                    eprintln!("System audio unavailable (continuing without host audio): {error:#}");
                    None
                }
            },
            None => {
                eprintln!("Audio endpoint unavailable (continuing without host audio)");
                None
            }
        };
        self.stream(
            offer,
            &display_active,
            &display_power_eligible,
            &acquire_display_power,
        )
    }

    fn negotiate(&self) -> Result<Option<Offer>> {
        let deadline = Instant::now() + NEGOTIATION_TIMEOUT;
        let mode = Mode::from(self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).output);
        let mut described = false;
        let mut setup = 0;
        let mut offer = None;
        let mut incoming = 0;
        let mut outgoing = 0;
        while Instant::now() < deadline && !self.stop.load(Ordering::Acquire) {
            let (mut socket, peer) = match self.rtsp.accept() {
                Ok(result) => result,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::ConnectionReset
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::InvalidInput
                    ) || matches!(
                        error.raw_os_error(),
                        Some(libc::EMFILE)
                            | Some(libc::ENFILE)
                            | Some(libc::EINVAL)
                            | Some(libc::EPROTO)
                            | Some(libc::ENOBUFS)
                            | Some(libc::ENOMEM)
                    ) =>
                {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if HostAddress::from(peer) != self.remote {
                continue;
            }
            if socket.set_nonblocking(false).is_err()
                || socket.set_write_timeout(Some(REQUEST_TIMEOUT)).is_err()
            {
                continue;
            }
            let until = (Instant::now() + REQUEST_TIMEOUT).min(deadline);
            let (sequence, message) = match read_request(&mut socket, &self.key, until, &self.stop)
            {
                Ok(record) => record,
                Err(_) => continue,
            };
            if sequence <= incoming {
                continue;
            }
            incoming = sequence;
            let request = match Request::parse(&message, &self.id) {
                Ok(request) => request,
                Err(_) => {
                    let _ = send_record(
                        &mut socket,
                        &self.key,
                        &mut outgoing,
                        "RTSP/1.0 400 BAD REQUEST\r\n\r\n",
                    );
                    continue;
                }
            };
            let mut extra = String::new();
            let mut payload = String::new();
            let mut play = false;
            let code = match request.method {
                "OPTIONS" => 200,
                "DESCRIBE" => {
                    described = true;
                    payload.push_str("a=x-ss-general.featureFlags:0\na=x-ss-general.encryptionSupported:7\na=x-ss-general.encryptionRequested:7\n");
                    let mut described_codecs = self.codecs;
                    if self.hdr == Some(true) || !mode.av1_supported() {
                        described_codecs.av1 = described_codecs.av1.min(1);
                    }
                    described_codecs.describe(&mut payload);
                    AudioLayout::describe(self.audio_channels, &mut payload);
                    200
                }
                "SETUP" if described => {
                    let channel = match SetupChannel::from_target(request.target.as_bytes()) {
                        Some(SetupChannel::Audio) => {
                            if let Some(audio) = self.audio.as_ref() {
                                Some((
                                    1,
                                    audio.socket().local_addr()?.port(),
                                    format!("X-SS-Ping-Payload: {}", self.ping),
                                ))
                            } else {
                                None
                            }
                        }
                        Some(SetupChannel::Video) => Some((
                            2,
                            self.video.socket().local_addr()?.port(),
                            format!("X-SS-Ping-Payload: {}", self.ping),
                        )),
                        Some(SetupChannel::Control) => Some((
                            4,
                            self.control.local_addr().port(),
                            format!("X-SS-Connect-Data: {}", self.token),
                        )),
                        None => None,
                    };
                    if let Some((bit, port, header)) = channel {
                        setup |= bit;
                        extra = format!("Session: {};timeout = 90\r\nTransport: server_port={port}\r\n{header}\r\n", self.id);
                        200
                    } else {
                        404
                    }
                }
                "ANNOUNCE" if setup == 7 => {
                    match mode
                        .negotiate_with_audio_channels(
                            request.body,
                            self.codecs,
                            self.audio_channels,
                        )
                        .and_then(|mode| {
                        if mode.audio.channels() > self.audio_channels
                            || self
                                .hdr
                                .is_some_and(|requested| requested != mode.codec.is_hdr())
                        {
                            Err(461)
                        } else {
                            Ok(mode)
                        }
                    }) {
                        Ok(mode) => {
                            offer = Some(mode);
                            200
                        }
                        Err(status) => {
                            offer = None;
                            status
                        }
                    }
                }
                "PLAY" if offer.is_some() => {
                    play = true;
                    200
                }
                "SETUP" | "ANNOUNCE" | "PLAY" => 455,
                _ => 404,
            };
            let reason = match code {
                200 => "OK",
                400 => "BAD REQUEST",
                403 => "Forbidden",
                404 => "NOT FOUND",
                _ => "Unsupported stream configuration",
            };
            let response = format!("RTSP/1.0 {code} {reason}\r\nCSeq: {}\r\n{extra}Content-Length: {}\r\n\r\n{payload}", request.cseq, payload.len());
            if send_record(&mut socket, &self.key, &mut outgoing, &response).is_err() {
                continue;
            }
            if play {
                self.capture_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .negotiated_codec = offer.map(|mode| mode.codec);
                self.control
                    .activate(offer.is_some_and(|mode| mode.codec.is_hdr()));
                return Ok(offer);
            }
        }
        Ok(None)
    }

    fn stream<T>(
        &self,
        offer: Offer,
        display_active: &impl Fn(u32) -> bool,
        display_power_eligible: &impl Fn(u32) -> bool,
        acquire_display_power: &impl Fn() -> Option<T>,
    ) -> Result<()> {
        struct StreamingScope<'a>(&'a Mutex<CaptureState>);
        impl Drop for StreamingScope<'_> {
            fn drop(&mut self) {
                self.0.lock().unwrap_or_else(|e| e.into_inner()).streaming = false;
                display_power::release_wake_assertion();
            }
        }
        let deadline = Instant::now() + NEGOTIATION_TIMEOUT;
        let target = loop {
            if self.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "client did not open the video channel"
            );
            if let Some(target) = self.video.wait(Duration::from_millis(30))? {
                break target;
            }
        };
        if offer.codec.is_hdr() {
            while !self.control.connected() {
                if self.stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                ensure!(
                    Instant::now() < deadline,
                    "HDR control peer did not authenticate"
                );
                thread::sleep(Duration::from_millis(5));
            }
        }
        let initial = self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).output;
        let mut current_display = initial.display;
        let mut last_keyframe_request: Option<Instant> = None;
        let mut display_power = display_power::IdleDisplay::new();
        let mut capture = CaptureWorker::start_with_cursor(
            &self.capture,
            Mode::from(initial),
            offer.codec,
            offer.bitrate_kbps,
            initial.display,
            !self.headless,
            !self.control.cursor_hidden(),
        )?;
        let mut packetizer = Packetizer::with_codec(
            &self.key,
            offer.packet_size,
            VIDEO_FEC_PERCENTAGE,
            offer.min_fec,
            offer.codec,
        )?;
        crate::promote_realtime_thread();
        let video_sock_ref = socket2::SockRef::from(self.video.socket());
        for size in [4 * 1024 * 1024, 2 * 1024 * 1024, 1024 * 1024] {
            if video_sock_ref.set_send_buffer_size(size).is_ok() {
                break;
            }
        }
        let _streaming_scope = StreamingScope(&self.capture_state);
        let epoch = Instant::now();
        let mut first_frame = true;
        let mut candidate = None;
        let mut desktop_modes = display_modes::Leases::default();
        let mut incumbent_lost = false;
        let mut desktop_recovery_until: Option<Instant> = None;
        let mut capture_restarts: Vec<Instant> = Vec::new();
        while !self.stop.load(Ordering::Acquire) {
            if candidate.is_none() {
                if let Ok(request) = self.switch_requests.try_recv() {
                    if request.in_place
                        && request.desktop.is_none()
                        && request.target.display == current_display
                        && !(offer.codec == Codec::Av1 && !Mode::from(request.target).av1_supported())
                        && display_active(request.target.display)
                        && capture.reconfigure(
                            request.target.width,
                            request.target.height,
                            request.target.fps,
                        )
                    {
                        let target_display = request.target;
                        let published = self.control.publish_capture(
                            target_display.display,
                            [target_display.width, target_display.height],
                            || Ok::<bool, ()>(true),
                        );
                        if published.is_ok() {
                            self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).output = target_display;
                            request.finish(Ok(target_display));
                            continue;
                        }
                    }
                    let had_desktop = request.desktop.is_some();
                    candidate = self.stage_capture(
                        request,
                        offer,
                        display_active,
                        &mut desktop_modes,
                    );
                    if candidate.is_none() && had_desktop {
                        desktop_recovery_until = Some(Instant::now() + Duration::from_secs(2));
                    }
                }
            }
            if let Some(result) = candidate
                .as_ref()
                .and_then(|candidate| candidate.poll(offer.codec))
            {
                if let Some(staged) = candidate.take() {
                    let mut result = result.and_then(|frame| {
                        self.publish_capture(
                            &staged.request,
                            &frame,
                            &mut packetizer,
                            epoch,
                            target,
                            display_active,
                        )
                    });
                    if result.is_ok() {
                        current_display = staged.request.target.display;
                        desktop_recovery_until = None;
                    } else {
                        if let Some(change) = staged.request.desktop {
                            desktop_recovery_until = Some(Instant::now() + Duration::from_secs(2));
                            if let Err(failure) = Self::restore_desktop_mode(&mut desktop_modes, change)
                            {
                                result = Err(failure);
                            }
                        }
                        let incumbent_exited =
                            incumbent_lost || matches!(capture.child.try_wait(), Ok(Some(_)));
                        // The incumbent stays live. Request a new keyframe if the
                        // candidate used packet counters before losing its socket write.
                        if incumbent_exited && !self.stop.load(Ordering::Acquire) {
                            let current = self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).output;
                            capture = CaptureWorker::start_with_cursor(
                                &self.capture,
                                Mode::from(current),
                                offer.codec,
                                offer.bitrate_kbps,
                                current.display,
                                false,
                                !self.control.cursor_hidden(),
                            )?;
                            desktop_recovery_until = None;
                        } else if !incumbent_exited {
                            capture.request_keyframe();
                        }
                    }
                    staged.finish(&mut capture, result);
                    incumbent_lost = false;
                }
            }
            let active_display = (!self.headless && !first_frame && self.control.connected())
                .then_some(current_display);
            display_power.update(
                active_display,
                display_power_eligible,
                acquire_display_power,
            );
            if self.control.take_keyframe_request() && !first_frame {
                if maybe_request_keyframe(&mut last_keyframe_request, Instant::now()) {
                    capture.request_keyframe();
                }
            }
            if let Some(hidden) = self.control.take_cursor_change() {
                capture.set_cursor_visible(!hidden);
                if let Some(staged) = candidate.as_mut() {
                    staged.capture.set_cursor_visible(!hidden);
                }
            }
            match capture.frames.recv_timeout(Duration::from_millis(1)) {
                Ok(Ok(frame)) => {
                    if first_frame
                        && offer.codec == Codec::Av1
                        && !decoder_start(offer.codec, &frame)
                    {
                        ensure!(
                            epoch.elapsed() < CAPTURE_TIMEOUT,
                            "AV1 capture did not return an independently decodable frame"
                        );
                        continue;
                    }
                    let timestamp = (epoch.elapsed().as_nanos() * 90_000 / 1_000_000_000) as u32;
                    let packets = packetizer.packetize(&frame, timestamp)?;
                    let outcome = send_video_frame(&packets, &self.stop, false, |packet| {
                        self.video.socket().send_to(packet, target)
                    })?;
                    if first_frame && outcome.sent_any && !outcome.dropped {
                        self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).streaming = true;
                        println!("Streaming to {target}");
                        if !self.control.connected() {
                            eprintln!("Waiting for authenticated control.");
                        }
                        first_frame = false;
                    }
                    if outcome.dropped
                        && !self.stop.load(Ordering::Acquire)
                        && maybe_request_keyframe(&mut last_keyframe_request, Instant::now())
                    {
                        capture.request_keyframe();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ensure!(
                        !first_frame || epoch.elapsed() < CAPTURE_TIMEOUT,
                        "screen capture did not return a frame"
                    );
                }
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected)
                    if candidate
                        .as_ref()
                        .is_some_and(|next| next.request.desktop.is_some()) =>
                {
                    // Reconfiguring a display can end its old ScreenCaptureKit source.
                    incumbent_lost = true;
                    thread::sleep(Duration::from_millis(20));
                }
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected)
                    if desktop_recovery_until.is_some_and(|until| Instant::now() < until)
                        && !self.stop.load(Ordering::Acquire) =>
                {
                    // Single-shot recovery if incumbent SCStream exited shortly after desktop mode rollback.
                    desktop_recovery_until = None;
                    let current = self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).output;
                    capture = CaptureWorker::start_with_cursor(
                        &self.capture,
                        Mode::from(current),
                        offer.codec,
                        offer.bitrate_kbps,
                        current.display,
                        false,
                        !self.control.cursor_hidden(),
                    )?;
                }
                Ok(Err(error)) => {
                    if !first_frame && !self.stop.load(Ordering::Acquire) {
                        let now = Instant::now();
                        capture_restarts.retain(|t| now.duration_since(*t) < Duration::from_secs(10));
                        if capture_restarts.len() < 3 {
                            capture_restarts.push(now);
                            eprintln!("Capture worker error ({error}); restarting capture helper");
                            thread::sleep(Duration::from_millis(150));
                            let current = self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).output;
                            if display_active(current.display) {
                                if let Ok(restarted) = CaptureWorker::start_with_cursor(
                                    &self.capture,
                                    Mode::from(current),
                                    offer.codec,
                                    offer.bitrate_kbps,
                                    current.display,
                                    !self.headless,
                                    !self.control.cursor_hidden(),
                                ) {
                                    capture = restarted;
                                    continue;
                                }
                            }
                        }
                    }
                    return Err(error.into());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    if !first_frame && !self.stop.load(Ordering::Acquire) {
                        let now = Instant::now();
                        capture_restarts.retain(|t| now.duration_since(*t) < Duration::from_secs(10));
                        if capture_restarts.len() < 3 {
                            capture_restarts.push(now);
                            eprintln!("Capture worker stopped unexpectedly; restarting capture helper");
                            thread::sleep(Duration::from_millis(150));
                            let current = self.capture_state.lock().unwrap_or_else(|e| e.into_inner()).output;
                            if display_active(current.display) {
                                if let Ok(restarted) = CaptureWorker::start_with_cursor(
                                    &self.capture,
                                    Mode::from(current),
                                    offer.codec,
                                    offer.bitrate_kbps,
                                    current.display,
                                    !self.headless,
                                    !self.control.cursor_hidden(),
                                ) {
                                    capture = restarted;
                                    continue;
                                }
                            }
                        }
                    }
                    bail!("screen capture stopped");
                }
            }
        }
        Ok(())
    }

    fn stage_capture(
        &self,
        request: SwitchRequest,
        offer: Offer,
        display_active: &impl Fn(u32) -> bool,
        desktop_modes: &mut display_modes::Leases,
    ) -> Option<CaptureSwitch> {
        if offer.codec == Codec::Av1 && !Mode::from(request.target).av1_supported() {
            request.finish(Err(DisplaySwitchError::InvalidMode));
            return None;
        }
        if self.stop.load(Ordering::Acquire) || Instant::now() >= request.deadline {
            request.finish(Err(DisplaySwitchError::OutputUnavailable));
            return None;
        }
        if !display_active(request.target.display) {
            request.finish(Err(DisplaySwitchError::OutputsChanged));
            return None;
        }
        if let Some(change) = request.desktop {
            let deadline = request.deadline.min(Instant::now() + DESKTOP_MODE_TIMEOUT);
            let changed = desktop_modes
                .apply(&self.capture, change, deadline, &self.stop)
                .map_err(DisplaySwitchError::DesktopMode);
            if let Err(error) = changed {
                request.finish(Err(error));
                return None;
            }
        }
        match CaptureSwitch::start(
            &self.capture,
            offer.codec,
            offer.bitrate_kbps,
            !self.control.cursor_hidden(),
            request,
        ) {
            Ok(staged) => Some(staged),
            Err((request, error)) => {
                eprintln!("Display switch capture failed: {error:#}");
                let failure = request
                    .desktop
                    .and_then(|change| Self::restore_desktop_mode(desktop_modes, change).err())
                    .unwrap_or(DisplaySwitchError::OutputUnavailable);
                request.finish(Err(failure));
                None
            }
        }
    }

    fn restore_desktop_mode(
        desktop_modes: &mut display_modes::Leases,
        change: DesktopChange,
    ) -> Result<(), DisplaySwitchError> {
        desktop_modes
            .restore(change, Instant::now() + DESKTOP_MODE_TIMEOUT)
            .map_err(DisplaySwitchError::DesktopMode)
    }

    fn publish_capture(
        &self,
        request: &SwitchRequest,
        frame: &[u8],
        packetizer: &mut Packetizer,
        epoch: Instant,
        target: SocketAddr,
        display_active: &impl Fn(u32) -> bool,
    ) -> Result<(), DisplaySwitchError> {
        let display = request.target.display;
        let can_commit = || {
            if self.stop.load(Ordering::Acquire) || Instant::now() >= request.deadline {
                return Err(DisplaySwitchError::OutputUnavailable);
            }
            if !display_active(display) {
                return Err(DisplaySwitchError::OutputsChanged);
            }
            Ok(())
        };
        can_commit()?;
        let timestamp = (epoch.elapsed().as_nanos() * 90_000 / 1_000_000_000) as u32;
        let packets = packetizer
            .packetize(frame, timestamp)
            .map_err(|_| DisplaySwitchError::OutputUnavailable)?;
        let mut state = self.capture_state.lock().unwrap_or_else(|e| e.into_inner());
        let video = [request.target.width, request.target.height];
        let published = self.control.publish_capture(display, video, || {
            can_commit()?;
            let sent = send_video(&packets, &self.stop, true, |packet| {
                if Instant::now() >= request.deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                self.video.socket().send_to(packet, target)
            })
            .map_err(|_| DisplaySwitchError::OutputUnavailable)?;
            if sent {
                can_commit()?;
                state.output = request.target;
            }
            Ok(sent)
        })?;
        published
            .then_some(())
            .ok_or(DisplaySwitchError::OutputUnavailable)
    }
}

const KEYFRAME_REQUEST_COOLDOWN: Duration = Duration::from_millis(250);

fn maybe_request_keyframe(last_request: &mut Option<Instant>, now: Instant) -> bool {
    let allowed = last_request
        .is_none_or(|prev| now.saturating_duration_since(prev) >= KEYFRAME_REQUEST_COOLDOWN);
    if allowed {
        *last_request = Some(now);
    }
    allowed
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VideoSendOutcome {
    pub(super) sent_any: bool,
    pub(super) dropped: bool,
}

pub(super) fn send_video(
    packets: &[Vec<u8>],
    stop: &AtomicBool,
    require_complete: bool,
    send: impl FnMut(&[u8]) -> io::Result<usize>,
) -> io::Result<bool> {
    let outcome = send_video_frame(packets, stop, require_complete, send)?;
    Ok(if require_complete {
        outcome.sent_any && !outcome.dropped
    } else {
        outcome.sent_any
    })
}

pub(super) fn send_video_frame(
    packets: &[Vec<u8>],
    stop: &AtomicBool,
    require_complete: bool,
    mut send: impl FnMut(&[u8]) -> io::Result<usize>,
) -> io::Result<VideoSendOutcome> {
    const BATCH_SIZE: usize = 16;
    const WOULD_BLOCK_RETRIES: usize = 32;
    const MAX_FRAME_RETRY_BUDGET: Duration = Duration::from_millis(12);
    const MAX_PACING_WINDOW_US: u64 = 4_000;
    let total_batches = packets.len().div_ceil(BATCH_SIZE);
    let pace_us = if total_batches > 1 {
        (MAX_PACING_WINDOW_US / (total_batches as u64 - 1)).clamp(80, 400)
    } else {
        0
    };
    let retry_deadline = Instant::now() + MAX_FRAME_RETRY_BUDGET;
    let mut sent_any = false;
    for (batch_idx, batch) in packets.chunks(BATCH_SIZE).enumerate() {
        if stop.load(Ordering::Acquire) {
            return Ok(VideoSendOutcome {
                sent_any: false,
                dropped: true,
            });
        }
        if batch_idx > 0 && pace_us > 0 {
            thread::sleep(Duration::from_micros(pace_us));
        }
        for packet in batch {
            let mut attempts = 0;
            loop {
                match send(packet) {
                    Ok(bytes) if bytes == packet.len() => {
                        sent_any = true;
                        break;
                    }
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::WriteZero,
                            "partial video datagram",
                        ))
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                        if stop.load(Ordering::Acquire) {
                            return Ok(VideoSendOutcome {
                                sent_any: false,
                                dropped: true,
                            });
                        }
                        continue;
                    }
                    Err(error) if crate::control::is_transient_udp_error(&error) => {
                        if require_complete {
                            return Ok(VideoSendOutcome {
                                sent_any: false,
                                dropped: true,
                            });
                        }
                        attempts += 1;
                        if stop.load(Ordering::Acquire) {
                            return Ok(VideoSendOutcome {
                                sent_any: false,
                                dropped: true,
                            });
                        }
                        if attempts >= WOULD_BLOCK_RETRIES || Instant::now() >= retry_deadline {
                            // Abort remaining shards of this corrupted frame immediately so
                            // the caller can trigger immediate keyframe recovery.
                            return Ok(VideoSendOutcome {
                                sent_any,
                                dropped: true,
                            });
                        }
                        thread::sleep(Duration::from_micros(150));
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
    Ok(VideoSendOutcome {
        sent_any,
        dropped: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_video_frame_aborts_remaining_shards_immediately_after_drop() {
        let stop = AtomicBool::new(false);
        let packets = vec![vec![1u8; 64], vec![2u8; 64], vec![3u8; 64], vec![4u8; 64]];
        let mut seen_first_bytes = Vec::new();

        let outcome = send_video_frame(&packets, &stop, false, |pkt| {
            seen_first_bytes.push(pkt[0]);
            if pkt[0] == 1 {
                Ok(pkt.len())
            } else {
                Err(io::Error::from(io::ErrorKind::WouldBlock))
            }
        })
        .unwrap();

        assert_eq!(
            outcome,
            VideoSendOutcome {
                sent_any: true,
                dropped: true,
            }
        );
        // Must never attempt shard 3 or shard 4 once shard 2 exhausts retry budget.
        assert!(seen_first_bytes.iter().all(|&b| b == 1 || b == 2));
    }

    #[test]
    fn keyframe_recovery_cooldown_throttles_bursts_to_250ms() {
        let t0 = Instant::now();
        let mut last = None;
        assert!(maybe_request_keyframe(&mut last, t0));
        assert!(!maybe_request_keyframe(&mut last, t0 + Duration::from_millis(249)));
        assert!(maybe_request_keyframe(&mut last, t0 + Duration::from_millis(250)));
    }
}
