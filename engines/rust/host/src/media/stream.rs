use super::{
    capture::{Capture, Refresh},
    cursor, rate_control,
    sender::{Sender, VideoTx},
    source::{capture_start_timeout, secure_desktop_active, DesktopSource},
    Change, LiveCapture, Mode,
};
use crate::{
    control_transport::{Endpoint, Incoming},
    encoder_policy::Backend,
    video_cipher::VideoCipher,
};
use anyhow::{ensure, Context, Result};
use std::{
    sync::{atomic::Ordering, mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

const SECURE_SWITCH_MAX_ATTEMPTS: u32 = 4;
const SECURE_SWITCH_DEADLINE: Duration = Duration::from_secs(12);
const EMPTY_CAPTURE_TIMEOUT: Duration = Duration::from_secs(10);
const AUDIO_RESTART_MAX_ATTEMPTS: u32 = 5;
const AUDIO_HEALTHY_RESET_AFTER: Duration = Duration::from_secs(30);

fn empty_capture_timed_out(secure_desktop: bool, elapsed: Duration) -> bool {
    !secure_desktop && elapsed >= EMPTY_CAPTURE_TIMEOUT
}

#[derive(Default)]
struct AudioRecovery {
    attempts: u32,
    next_retry_at: Option<Instant>,
    exhausted: bool,
}

impl AudioRecovery {
    fn backoff(attempts: u32) -> Duration {
        match attempts {
            0 => Duration::from_millis(250),
            1 => Duration::from_millis(500),
            2 => Duration::from_secs(1),
            3 => Duration::from_secs(2),
            _ => Duration::from_secs(4),
        }
    }

    fn should_start(&self, now: Instant) -> bool {
        if self.exhausted {
            return false;
        }
        self.next_retry_at
            .is_none_or(|retry_at| now >= retry_at)
    }

    fn mark_attempt_started(&mut self) {
        self.next_retry_at = None;
    }

    fn record_failure(&mut self, now: Instant, uptime: Duration, error: &anyhow::Error) {
        if uptime >= AUDIO_HEALTHY_RESET_AFTER {
            self.attempts = 0;
        }
        if self.attempts >= AUDIO_RESTART_MAX_ATTEMPTS {
            self.exhausted = true;
            self.next_retry_at = None;
            eprintln!(
                "Audio: worker stopped: {error}; restart limit ({AUDIO_RESTART_MAX_ATTEMPTS}) reached, disabling audio for this session"
            );
            return;
        }
        let delay = Self::backoff(self.attempts);
        self.attempts = self.attempts.saturating_add(1);
        self.next_retry_at = Some(now + delay);
        eprintln!(
            "Audio: worker stopped: {error}; scheduling restart {}/{AUDIO_RESTART_MAX_ATTEMPTS} in {}ms",
            self.attempts,
            delay.as_millis()
        );
    }
}

fn can_capture_secure_desktop() -> bool {
    crate::secure_capture_client::configured()
        || std::env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_some()
}

#[derive(Default)]
struct SecureDesktopSwitch {
    target_secure: Option<bool>,
    deadline: Option<Instant>,
    attempts: u32,
    last_attempt: Option<Instant>,
    exhausted: bool,
}

impl SecureDesktopSwitch {
    fn backoff(attempts: u32) -> Duration {
        match attempts {
            0 => Duration::ZERO,
            1 => Duration::from_secs(1),
            2 => Duration::from_secs(2),
            _ => Duration::from_secs(4),
        }
    }

    fn reset(&mut self) {
        self.target_secure = None;
        self.deadline = None;
        self.attempts = 0;
        self.last_attempt = None;
        self.exhausted = false;
    }

    fn mark_exhausted(&mut self) {
        self.exhausted = true;
    }

    fn next_attempt(
        &mut self,
        now: Instant,
        now_secure: bool,
        broker_available: bool,
    ) -> Option<Instant> {
        if self.target_secure != Some(now_secure) {
            self.target_secure = Some(now_secure);
            self.deadline = Some(now + SECURE_SWITCH_DEADLINE);
            self.attempts = 0;
            self.last_attempt = None;
            self.exhausted = false;
        }
        if now_secure && !broker_available {
            self.exhausted = true;
            return None;
        }
        if self.exhausted {
            return None;
        }
        let deadline = self.deadline.unwrap_or(now);
        if now >= deadline || self.attempts >= SECURE_SWITCH_MAX_ATTEMPTS {
            self.exhausted = true;
            return None;
        }
        let delay = Self::backoff(self.attempts);
        if self
            .last_attempt
            .is_some_and(|prev| now.saturating_duration_since(prev) < delay)
        {
            return None;
        }
        self.attempts = self.attempts.saturating_add(1);
        self.last_attempt = Some(now);
        Some(deadline)
    }
}

#[derive(Default)]
struct CaptureRecovery {
    worker: Option<thread::JoinHandle<()>>,
    last_attempt: Option<Instant>,
    attempts: u32,
}

struct PrewarmCapture<T> {
    generation: u64,
    rx: mpsc::Receiver<T>,
    worker: Option<thread::JoinHandle<()>>,
}

impl<T: Send + 'static> PrewarmCapture<T> {
    fn spawn(generation: u64, job: impl FnOnce() -> T + Send + 'static) -> Option<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("piulink-capture-prewarm".into())
            .spawn(move || {
                let _ = tx.send(job());
            })
            .ok()?;
        Some(Self {
            generation,
            rx,
            worker: Some(worker),
        })
    }

    fn try_take_finished(&mut self) -> std::result::Result<T, mpsc::TryRecvError> {
        let outcome = self.rx.try_recv()?;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        Ok(outcome)
    }
}

impl<T> Drop for PrewarmCapture<T> {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        while let Ok(outcome) = self.rx.try_recv() {
            drop(outcome);
        }
    }
}

impl CaptureRecovery {
    fn backoff(&self) -> Duration {
        match self.attempts {
            0 | 1 => Duration::from_millis(300),
            2 => Duration::from_millis(600),
            3 => Duration::from_millis(1200),
            4 => Duration::from_millis(2400),
            _ => Duration::from_secs(5),
        }
    }

    fn ready_at(&self, now: Instant) -> bool {
        self.worker.as_ref().is_none_or(|job| job.is_finished())
            && self
                .last_attempt
                .is_none_or(|last| now.saturating_duration_since(last) >= self.backoff())
    }

    fn reset(&mut self) {
        self.attempts = 0;
    }

    fn schedule(&mut self, live: &Arc<LiveCapture>, deadline: Instant, display_changed: bool) -> Result<()> {
        let now = Instant::now();
        ensure!(now < deadline, "desktop capture did not recover");
        if self.ready_at(now) {
            self.last_attempt = Some(now);
            self.attempts = self.attempts.saturating_add(1);
            let live = live.clone();
            let attempt_deadline = deadline.min(
                now + Duration::from_secs(if display_changed || secure_desktop_active() {
                    6
                } else {
                    5
                }),
            );
            match thread::Builder::new()
                .name("capture-recovery".into())
                .spawn(move || match live.recover(attempt_deadline, display_changed) {
                    Ok(()) => eprintln!("Desktop capture recovered on the same display"),
                    Err(error) => eprintln!("Reopening desktop capture: {error:#}"),
                })
            {
                Ok(job) => self.worker = Some(job),
                Err(error) => eprintln!("Capture recovery worker could not start: {error}"),
            }
        }
        Ok(())
    }
}

pub fn stream(
    local_ip: std::net::IpAddr,
    audio: crate::media_udp::Endpoint,
    mut audio_route: Option<crate::audio_route::Route>,
    key_id: u32,
    control: Endpoint,
    video: crate::media_udp::Endpoint,
    key: &[u8; 16],
    mut mode: Mode,
    output: Option<&str>,
    capture_method: Option<&str>,
    capture_adapter: Option<&str>,
    input_settings: crate::input::Settings,
    prepared_display: bool,
    desktop: Option<&crate::session::DesktopLease>,
    live: Arc<LiveCapture>,
    changes: mpsc::Receiver<Change>,
    termination: &crate::teardown_watchdog::SessionStop,
    diagnostics: &crate::diagnostics::Diagnostics,
    ping_timeout: Duration,
) -> Result<()> {
    // Keep the system and display awake on this streaming thread for the whole
    // session (including gamepad-only sessions); Drop releases ES_CONTINUOUS.
    let _display_awake = crate::display_power::DisplayAwake::acquire();
    let video_socket = video.socket();
    let mut capture = None;
    let mut capture_generation = 0;
    let mut topology_recovery_deadline: Option<(u64, Instant)> = None;
    let mut first_sent = false;
    let mut stall_idr_requested = false;
    let mut stall_restart_requested = false;
    let mut audio_socket = Some(audio);
    let mut audio_addr: Option<std::net::SocketAddr> = None;
    let mut audio_recovery = AudioRecovery::default();
    let mut sound: Option<crate::audio::RecoverableWorker> = None;
    let mut connected = false;
    let mut input = crate::input::SessionInput::new(input_settings);
    let mut display_switch: Option<thread::JoinHandle<()>> = None;
    let mut capture_recovery = CaptureRecovery::default();
    let mut secure_switch = SecureDesktopSwitch::default();
    let mut refresh = Refresh::default();
    let mut rates = rate_control::RateControl::default();
    let mut dest = None;
    let mut _video_qos = None;
    // Arm before input, capture and audio destructors can block on their workers.
    let _teardown = termination.on_teardown();
    let stop = termination.flag();
    let session_started = Instant::now();
    let mut last = crate::session_timeout::Deadline::at(session_started, ping_timeout);
    let mut received_frame = Instant::now();
    let mut was_secure_desktop = false;
    let mut last_desktop_check = Instant::now();
    let mut gdi_fallback_since: Option<Instant> = None;
    let mut last_gdi_upgrade_attempt: Option<Instant> = None;
    let mut gdi_upgrade_attempts: u8 = 0;
    let mut last_cursor_shape_check = Instant::now();
    let mut last_sent_cursor_shape: Option<u32> = None;
    let epoch = Instant::now();
    let loop_timer = crate::network_send::Timer::open()?;
    let loop_wake = crate::windows_timer::WakeEvent::open()?;
    control.set_wake(Some(loop_wake.clone()));
    let sender = Sender {
        source: local_ip,
        timer: crate::network_send::Timer::open()?,
        next_frame_start: epoch,
        epoch,
        last_presentation: epoch,
        seq: 0,
        frame: 1,
        cipher: VideoCipher::new(key).context("invalid video key")?,
        slab: Vec::with_capacity(255 * 1472),
        uso_supported: None,
    };
    let mut video_tx = VideoTx::spawn(
        sender,
        video_socket.try_clone().context("cloning video socket")?,
    )?;
    let feeds = desktop.map(crate::session::DesktopLease::feeds);
    let prewarm_budget = if matches!(mode.encoder, Backend::QuickSync | Backend::Nvenc | Backend::AmdVce) {
        Duration::from_secs(12)
    } else {
        Duration::from_secs(9)
    };
    let mut prewarm_deadline = Instant::now() + prewarm_budget;
    let spawn_prewarm = |gen: u64, prewarm_mode: Mode, deadline: Instant| {
        let prewarm_output = output.map(str::to_owned);
        let prewarm_method = capture_method.map(str::to_owned);
        let prewarm_adapter = capture_adapter.map(str::to_owned);
        let prewarm_feeds = feeds.cloned();
        PrewarmCapture::spawn(gen, move || {
            Capture::start_with_notice(
                prewarm_mode,
                prewarm_output.as_deref(),
                prewarm_method.as_deref(),
                prewarm_adapter.as_deref(),
                Some(deadline),
                true,
                prewarm_feeds.as_ref(),
                |_| Ok(()),
            )
        })
    };
    let mut prewarm: Option<PrewarmCapture<Result<(Capture, crate::input::PointerTarget)>>> =
        match feeds {
            Some(f) => f.try_display_generation()?.map(|g| *g),
            None => Some(0),
        }
        .and_then(|gen| spawn_prewarm(gen, mode, prewarm_deadline));
    let mut cursor = cursor::Session::begin();
    while !stop.load(Ordering::Acquire) && !last.expired() {
        while !stop.load(Ordering::Acquire) {
            let Some(event) = control.poll() else { break };
            match event {
                Incoming::Connected => {
                    connected = true;
                    eprintln!("Control connected");
                }
                Incoming::Disconnected => return Ok(()),
                Incoming::Aborted => anyhow::bail!("control route aborted"),
                Incoming::Packet(mut packet) => {
                    use crate::video_control::VideoRequest;
                    match input.receive_in_place(key, &mut packet)? {
                        Some(VideoRequest::Extension { operation, value }) => {
                            if mode.control_v13 {
                                rates.receive(operation, value, &mut cursor, &control, key)?;
                            }
                        }
                        Some(VideoRequest::Invalidate { first, last }) => {
                            refresh.invalidate(first, last)
                        }
                        Some(VideoRequest::Keyframe) => {
                            if let Some(active) = &mut capture {
                                refresh.client_request(mode, active);
                            }
                        }
                        None => {}
                    }
                }
            }
            last = crate::session_timeout::Deadline::new(ping_timeout);
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        // Skip separately batched input if the route was aborted as we finished
        // draining. SessionInput's destructor still releases held input.
        ensure!(!control.is_aborted(), "control route aborted");
        input.flush_input()?;
        if input.take_cursor_toggle() {
            let visible = cursor::toggle_manually();
            eprintln!("Stream cursor visible: {visible}");
        }
        if let Some(operation) = cursor.take_revoked() {
            rates.reply(operation, 2, &control, key)?;
        }
        if prepared_display {
            // A prepared route has its own authorized display control.
            input.take_display_shortcut();
        } else if first_sent && display_switch.as_ref().is_none_or(|job| job.is_finished()) {
            if let Some((index, change)) = input.take_display_shortcut().and_then(|index| {
                desktop?.begin_capture_change().map(|change| (index, change))
            }) {
                let live = live.clone();
                let worker = thread::Builder::new()
                    .name("display-shortcut".into())
                    .spawn(move || {
                        let result = crate::display::shortcut_output(index).and_then(|output| {
                            live.select(&output)?;
                            change.switched(output);
                            Ok(())
                        });
                        match result {
                            Ok(()) => eprintln!("Display shortcut applied: {index}"),
                            Err(error) => eprintln!("Display shortcut could not switch: {error:#}"),
                        }
                    });
                match worker {
                    Ok(job) => display_switch = Some(job),
                    Err(error) => eprintln!("Display shortcut worker could not start: {error}"),
                }
            }
        }
        input.poll_keyboard()?;
        input.poll_mouse()?;
        input.poll_pointers();
        if connected && first_sent {
            const MAX_GAMEPAD_FEEDBACK_PER_TICK: usize = 32;
            for _ in 0..MAX_GAMEPAD_FEEDBACK_PER_TICK {
                let Some(feedback) = input.gamepads.feedback() else {
                    break;
                };
                let (kind, bytes, size) = feedback.payload();
                rates.send(kind, &bytes[..size], &control, key)?;
            }
            rates.poll(
                &live,
                capture.as_ref().is_some_and(Capture::native_rate),
                &control,
                key,
            )?;
        }
        if let Some(addr) = video.poll()? {
            if dest.is_none() {
                _video_qos = crate::traffic_qos::Flow::enable(
                    video_socket, addr, crate::traffic_qos::Traffic::Video, mode.video_qos,
                );
            }
            dest = Some(addr);
            last = crate::session_timeout::Deadline::new(ping_timeout);
        }
        if let Some(addr) = dest.filter(|_| connected) {
            let generation_guard = match feeds {
                Some(feeds) => match feeds.try_display_generation()? {
                    Some(guard) => Some(guard),
                    None => {
                        loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                        continue;
                    }
                },
                None => None,
            };
            let display_generation = generation_guard.as_deref().copied().unwrap_or_default();
            if capture.is_none() {
                let mut ready_capture = None;
                if let Some(mut active_prewarm) = prewarm.take() {
                    if active_prewarm.generation == display_generation {
                        match active_prewarm.try_take_finished() {
                            Ok(Ok((started, target))) => {
                                if mode.control_v13 {
                                    rates.hdr(started.hdr, &control, key)?;
                                    control.flush();
                                }
                                ready_capture = Some((started, target));
                            }
                            Ok(Err(err)) => {
                                eprintln!(
                                    "Capture prewarm failed ({err:#}); retrying live capture once"
                                );
                            }
                            Err(mpsc::TryRecvError::Empty) => {
                                prewarm = Some(active_prewarm);
                                drop(generation_guard);
                                loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                                continue;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {}
                        }
                    } else {
                        match active_prewarm.try_take_finished() {
                            Ok(stale) => {
                                drop(stale);
                                drop(active_prewarm);
                            }
                            Err(mpsc::TryRecvError::Empty) => {
                                // Drain the in-flight stale prewarm before spawning a replacement
                                // so two prewarm threads never open DXGI/NVENC concurrently.
                                prewarm = Some(active_prewarm);
                                drop(generation_guard);
                                loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                                continue;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {
                                drop(active_prewarm);
                            }
                        }
                        prewarm_deadline = Instant::now() + prewarm_budget;
                        if let Some(respawned) = spawn_prewarm(display_generation, mode, prewarm_deadline) {
                            prewarm = Some(respawned);
                            drop(generation_guard);
                            loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                            continue;
                        }
                    }
                } else {
                    prewarm_deadline = Instant::now() + prewarm_budget;
                    if let Some(respawned) = spawn_prewarm(display_generation, mode, prewarm_deadline) {
                        prewarm = Some(respawned);
                        drop(generation_guard);
                        loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                        continue;
                    }
                }
                let live_deadline =
                    prewarm_deadline.max(Instant::now() + capture_start_timeout(mode.encoder));
                let (started, target) = match ready_capture {
                    Some(pair) => pair,
                    None => Capture::start_with_notice(
                        mode,
                        output,
                        capture_method,
                        capture_adapter,
                        Some(live_deadline),
                        true,
                        feeds,
                        |hdr| {
                            rates.hdr(hdr, &control, key)?;
                            control.flush();
                            Ok(())
                        },
                    )?,
                };
                input.select_target(target)?;
                started.frames.set_wake(Some(loop_wake.clone()));
                capture = Some(started);
                capture_generation = display_generation;
                if audio_route.is_none() {
                    eprintln!("Audio: disabled by stream_audio");
                    audio_socket = None;
                }
                received_frame = Instant::now();
            }
            if let Some(mut active) = sound.take() {
                match active.check() {
                    Ok(()) => {
                        sound = Some(active);
                    }
                    Err(error) => {
                        let uptime = active.started_at().elapsed();
                        let (ep, addr) = active.take_recovered();
                        if addr.is_some() {
                            audio_addr = addr;
                        }
                        audio_socket = ep;
                        audio_recovery.record_failure(Instant::now(), uptime, &error);
                        if audio_recovery.exhausted {
                            audio_socket = None;
                            audio_route = None;
                        }
                    }
                }
            }
            if sound.is_none() {
                if let (Some(route), Some(ep)) = (audio_route.as_ref(), audio_socket.take()) {
                    if audio_recovery.should_start(Instant::now()) {
                        audio_recovery.mark_attempt_started();
                        match crate::audio::RecoverableWorker::start(
                            ep,
                            key,
                            key_id,
                            mode.audio_ms,
                            mode.audio_bps,
                            mode.audio_layout,
                            crate::audio::clone_route(route),
                            mode.audio_qos,
                            crate::session_timeout::Deadline::new(ping_timeout),
                            audio_addr,
                        ) {
                            Ok(worker) => sound = Some(worker),
                            Err((ep, error)) => {
                                audio_socket = Some(ep);
                                audio_recovery.record_failure(
                                    Instant::now(),
                                    Duration::ZERO,
                                    &error,
                                );
                                if audio_recovery.exhausted {
                                    audio_socket = None;
                                    audio_route = None;
                                }
                            }
                        }
                    } else {
                        audio_socket = Some(ep);
                    }
                }
            }
            let Some(capture) = capture.as_mut() else {
                eprintln!("Desktop capture missing after rebuild; skipping tick");
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            match changes.try_recv() {
                Ok(Change::Rate { request, reply }) => {
                    if capture_generation == display_generation {
                        refresh = Refresh::default();
                        capture.request_rate(request, reply);
                    } else {
                        let _ = reply.send(Err(anyhow::anyhow!("desktop capture is being rebuilt")));
                    }
                }
                Ok(Change::Replace(change)) => change.apply(display_generation, |mut next, target, next_mode| {
                    ensure!(!stop.load(Ordering::Acquire), "session ended");
                    let keyframe = next.first.take().context("missing switch keyframe")?;
                    let captured = next.presentation_time(keyframe.pts);
                    if next_mode.control_v13 && next.hdr != capture.hdr {
                        rates.hdr(next.hdr, &control, key)?;
                        control.flush();
                    }
                    let next_wire = video_tx.next_wire_frame(&keyframe)?;
                    let target_update = keyframe.target_update;
                    next.sent(&keyframe, next_wire);
                    video_tx.enqueue(addr, keyframe, captured, next_mode, true)?;
                    if let Some(kbps) = target_update {
                        rates.reply(1, kbps, &control, key)?;
                    }
                    mode = next_mode;
                    refresh = Refresh::default();
                    capture_recovery.reset();
                    secure_switch.reset();
                    stall_idr_requested = false;
                    stall_restart_requested = false;
                    next.frames.set_wake(Some(loop_wake.clone()));
                    capture.abort_pending_rate_requests("desktop capture replaced");
                    *capture = next;
                    if !matches!(capture.source, DesktopSource::Gdi { .. }) {
                        gdi_fallback_since = None;
                        last_gdi_upgrade_attempt = None;
                        gdi_upgrade_attempts = 0;
                    }
                    input.select_target(target)?;
                    received_frame = Instant::now();
                    if capture_generation != display_generation {
                        eprintln!("Desktop capture replaced after display settings changed");
                        capture_generation = display_generation;
                    }
                    topology_recovery_deadline = None;
                    Ok(())
                })?,
                Err(_) => {}
            }
            if last_desktop_check.elapsed() >= Duration::from_millis(250) {
                let now = Instant::now();
                last_desktop_check = now;
                let now_secure = secure_desktop_active();
                if capture.secure_desktop != now_secure {
                    if let Some(deadline) =
                        secure_switch.next_attempt(now, now_secure, can_capture_secure_desktop())
                    {
                        crate::display_power::wake();
                        let _ = crate::secure_input_client::wake_display();
                        if capture_recovery.schedule(&live, deadline, true).is_err() {
                            secure_switch.mark_exhausted();
                        }
                    }
                } else {
                    secure_switch.reset();
                    if !now_secure
                        && first_sent
                        && capture.output_id.is_some()
                        && matches!(capture.source, DesktopSource::Gdi { .. })
                    {
                        let entered = *gdi_fallback_since.get_or_insert_with(Instant::now);
                        let backoff = match gdi_upgrade_attempts {
                            0 => Duration::from_millis(1500),
                            1 => Duration::from_secs(3),
                            _ => Duration::from_secs(6),
                        };
                        if gdi_upgrade_attempts < 3
                            && entered.elapsed() >= Duration::from_millis(1500)
                            && last_gdi_upgrade_attempt
                                .is_none_or(|prev| prev.elapsed() >= backoff)
                        {
                            gdi_upgrade_attempts += 1;
                            last_gdi_upgrade_attempt = Some(Instant::now());
                            eprintln!(
                                "Attempting GPU capture upgrade out of GDI fallback (attempt {}/3)",
                                gdi_upgrade_attempts
                            );
                            let _ = capture_recovery.schedule(
                                &live,
                                Instant::now() + Duration::from_secs(6),
                                false,
                            );
                        }
                    } else if !matches!(capture.source, DesktopSource::Gdi { .. }) {
                        gdi_fallback_since = None;
                        last_gdi_upgrade_attempt = None;
                        gdi_upgrade_attempts = 0;
                    }
                }
            }
            if connected
                && first_sent
                && mode.control_v13
                && last_cursor_shape_check.elapsed() >= Duration::from_millis(16)
            {
                last_cursor_shape_check = Instant::now();
                let shape = cursor::current_shape();
                if last_sent_cursor_shape != Some(shape) {
                    if rates.reply(5, shape, &control, key).is_ok() {
                        control.flush();
                        last_sent_cursor_shape = Some(shape);
                    }
                }
            }
            if capture_generation != display_generation {
                if live.topology_hold_active() {
                    topology_recovery_deadline = None;
                } else {
                    let deadline = match topology_recovery_deadline {
                        Some((gen, d)) if gen == display_generation => d,
                        _ => {
                            let d = Instant::now() + Duration::from_secs(12);
                            topology_recovery_deadline = Some((display_generation, d));
                            d
                        }
                    };
                    capture_recovery.schedule(&live, deadline, true)?;
                }
                drop(generation_guard);
                loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                continue;
            } else {
                topology_recovery_deadline = None;
            }
            if capture
                .rate_request
                .as_ref()
                .is_some_and(|(_, started, _)| started.elapsed() >= Duration::from_secs(4))
            {
                // A late driver reply cannot change the live session after failure.
                let _ = capture.child.kill();
                let _ = capture.child.wait();
                capture.abort_pending_rate_requests("NVENC rate change timed out");
                capture.first = None;
                if refresh.can_request_process_restart() {
                    refresh.request(mode, capture);
                }
            }
            refresh.poll(capture);
            capture.sync_cursor();
            refresh.apply_range(mode, capture);
            if capture.native_rate() {
                if !capture.has_pending_rate_request() {
                    let wan_link = is_wan_link(addr.ip(), mode.packet, mode.link_kbps);
                    if let Some(relief_kbps) =
                        refresh.take_idr_storm_relief(mode.bitrate_kbps, wan_link)
                    {
                        eprintln!(
                            "WAN IDR recovery relief: peer={} wan_link={} packet={} link_kbps={} stepping encoder bitrate {} -> {} kbps (storm_count={})",
                            addr.ip(),
                            wan_link,
                            mode.packet,
                            mode.link_kbps,
                            mode.bitrate_kbps,
                            relief_kbps,
                            refresh.idr_storm_count
                        );
                        let packed_storm = ((refresh.idr_storm_count.min(4095)) << 20)
                            | (relief_kbps & 0xF_FFFF);
                        if rates.reply(6, packed_storm, &control, key).is_ok() {
                            control.flush();
                        }
                        let (noop_tx, _noop_rx) = mpsc::channel();
                        capture.request_rate(
                            crate::video_control::RateRequest::Manual(relief_kbps),
                            noop_tx,
                        );
                    }
                }
                if let Some(pipe) = capture.child.stdin_mut() {
                    refresh.recover_native_queue(&capture.frames, pipe);
                }
            } else {
                // Non-native FFmpeg encoders use a 1-second GOP (-g <fps>), so a
                // transient capture queue overflow recovers on the next natural IDR
                // without spawning a duplicate capture + encoder process pair.
                let _ = capture.frames.take_keyframe_request();
            }
            match capture
                .first
                .take()
                .map_or_else(|| capture.frames.try_recv(), Ok)
            {
                Ok(mut frame) => {
                    if let Some(ack) = frame.rate_ack.take() {
                        if capture.rate_request.is_some() {
                            capture.rate_applied(ack, &mut mode)?;
                        }
                    }
                    let captured = capture.presentation_time(frame.pts);
                    let next_wire = video_tx.next_wire_frame(&frame)?;
                    let frame_bytes = frame.data.len();
                    let target_update = frame.target_update;
                    let is_key = frame.key;
                    let native_index = frame.native_index;
                    let mut send_mode = mode;
                    send_mode.idr_storm_pacing =
                        is_wan_link(addr.ip(), mode.packet, mode.link_kbps)
                            && refresh.is_wan_idr_storm_active();
                    let enqueued = if !first_sent {
                        video_tx.enqueue(addr, frame, captured, send_mode, true)?;
                        true
                    } else if let Some(deferred) =
                        video_tx.try_enqueue(addr, frame, captured, send_mode)?
                    {
                        // VideoTx queue is momentarily full (e.g. mid-IDR); defer
                        // this frame so control/input polling never stalls.
                        capture.first = Some(deferred);
                        false
                    } else {
                        true
                    };
                    if enqueued {
                        refresh.observe_sent_frame(frame_bytes);
                        capture.record_sent(native_index, next_wire);
                        if let Some(kbps) = target_update {
                            rates.reply(1, kbps, &control, key)?;
                        }
                        if !first_sent {
                            live.initialized(
                                capture.output_id.as_deref(),
                                mode,
                                capture_method,
                                capture_adapter,
                                feeds,
                            );
                            first_sent = true;
                            if let Some(desktop) = desktop {
                                desktop.first_frame_sent();
                            }
                            diagnostics.record(crate::diagnostics::Event::FirstVideoFrameSent);
                        }
                        if (refresh.pending.is_some() || refresh.spawning.is_some()) && is_key {
                            refresh.clear_pending();
                            refresh.reset_restart_backoff();
                        }
                        capture_recovery.reset();
                        stall_idr_requested = false;
                        stall_restart_requested = false;
                        received_frame = Instant::now();
                        continue;
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if live.topology_hold_active() {
                        received_frame = Instant::now();
                    } else {
                        let wait = Duration::from_secs(if secure_desktop_active() { 15 } else { 8 });
                        let deadline = received_frame + wait;
                        if !first_sent || capture.output_id.is_none() {
                            ensure!(Instant::now() < deadline, "desktop capture did not recover");
                            if refresh.can_request_process_restart() {
                                refresh.request_async(mode, capture);
                            }
                        } else {
                            capture_recovery.schedule(&live, deadline, false)?;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if live.topology_hold_active() {
                        received_frame = Instant::now();
                    } else {
                        let now_secure = secure_desktop_active();
                        if !now_secure && was_secure_desktop {
                            // Returning from a static secure desktop gives the normal desktop
                            // a full idle timeout window before tripping capture timeout.
                            received_frame = Instant::now();
                            stall_idr_requested = false;
                            stall_restart_requested = false;
                        }
                        was_secure_desktop = now_secure;
                        // WGC may emit nothing on a completely stationary desktop.
                        // Obtain a fresh keyframe before the client's video timeout.
                        if capture.rate_request.is_none()
                            && received_frame.elapsed() >= Duration::from_secs(3)
                        {
                            if capture.native_rate() && !stall_idr_requested {
                                if let Some(pipe) = capture.child.stdin_mut() {
                                    refresh.request_native_idr(pipe);
                                    stall_idr_requested = true;
                                } else if !now_secure && refresh.can_request_process_restart() {
                                    refresh.request(mode, capture);
                                    stall_idr_requested = true;
                                    stall_restart_requested = true;
                                }
                            } else if !now_secure
                                && !stall_restart_requested
                                && (!stall_idr_requested
                                    || received_frame.elapsed() >= Duration::from_secs(5))
                                && refresh.can_request_process_restart()
                            {
                                refresh.request(mode, capture);
                                stall_idr_requested = true;
                                stall_restart_requested = true;
                            }
                        }
                        ensure!(
                            !empty_capture_timed_out(now_secure, received_frame.elapsed()),
                            "desktop capture timed out"
                        );
                    }
                }
            }
        }
        // Event-driven wait: wakes immediately on any incoming video frame or
        // control/input packet via loop_wake (zero added latency), and caps
        // background polling to 8 ms when idle instead of spinning at 2000 Hz.
        let sleep_budget = if !connected
            || dest.is_none()
            || capture.as_ref().is_some_and(|c| c.first.is_some())
        {
            Duration::from_millis(1)
        } else {
            Duration::from_millis(8)
        };
        let _ = loop_timer.event_before(loop_wake.handle(), Instant::now() + sleep_budget)?;
    }
    if connected && stop.load(Ordering::Acquire) {
        // GameStream's graceful termination reason is big endian inside the control record.
        let reason = 0x80030023_u32.to_be_bytes();
        if let Err(error) = rates.send(0x0109, &reason, &control, key) {
            eprintln!("Control termination could not be sent: {error}");
        }
        control.flush();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        empty_capture_timed_out, AudioRecovery, CaptureRecovery, PrewarmCapture,
        SecureDesktopSwitch, AUDIO_HEALTHY_RESET_AFTER, AUDIO_RESTART_MAX_ATTEMPTS,
        EMPTY_CAPTURE_TIMEOUT, SECURE_SWITCH_DEADLINE, SECURE_SWITCH_MAX_ATTEMPTS,
    };
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn capture_recovery_applies_exponential_backoff_and_resets() {
        let mut recovery = CaptureRecovery::default();
        let t0 = Instant::now();
        assert_eq!(recovery.backoff(), Duration::from_millis(300));
        assert!(recovery.ready_at(t0));

        recovery.last_attempt = Some(t0);
        recovery.attempts = 1;
        assert_eq!(recovery.backoff(), Duration::from_millis(300));
        assert!(!recovery.ready_at(t0 + Duration::from_millis(299)));
        assert!(recovery.ready_at(t0 + Duration::from_millis(300)));

        recovery.attempts = 2;
        assert_eq!(recovery.backoff(), Duration::from_millis(600));
        assert!(!recovery.ready_at(t0 + Duration::from_millis(599)));
        assert!(recovery.ready_at(t0 + Duration::from_millis(600)));

        recovery.attempts = 3;
        assert_eq!(recovery.backoff(), Duration::from_millis(1200));
        recovery.attempts = 4;
        assert_eq!(recovery.backoff(), Duration::from_millis(2400));
        recovery.attempts = 8;
        assert_eq!(recovery.backoff(), Duration::from_secs(5));

        recovery.reset();
        assert_eq!(recovery.attempts, 0);
        assert_eq!(recovery.backoff(), Duration::from_millis(300));
    }

    #[test]
    fn secure_desktop_switch_persists_deadline_backs_off_and_stops_at_limit() {
        let mut sw = SecureDesktopSwitch::default();
        let t0 = Instant::now();

        // First transition to secure desktop with broker available returns persistent deadline.
        let d1 = sw.next_attempt(t0, true, true).expect("first attempt allowed");
        assert_eq!(d1, t0 + SECURE_SWITCH_DEADLINE);

        // 250ms later is within 1s backoff -> suppressed.
        assert!(sw.next_attempt(t0 + Duration::from_millis(250), true, true).is_none());

        // 1s later -> second attempt keeps the exact same persistent deadline.
        let d2 = sw
            .next_attempt(t0 + Duration::from_secs(1), true, true)
            .expect("second attempt allowed");
        assert_eq!(d2, d1);

        // 2s backoff before third attempt.
        assert!(sw.next_attempt(t0 + Duration::from_secs(2), true, true).is_none());
        let d3 = sw
            .next_attempt(t0 + Duration::from_secs(3), true, true)
            .expect("third attempt allowed");
        assert_eq!(d3, d1);

        // 4s backoff before fourth (final) attempt.
        assert!(sw.next_attempt(t0 + Duration::from_secs(6), true, true).is_none());
        let d4 = sw
            .next_attempt(t0 + Duration::from_secs(7), true, true)
            .expect("fourth attempt allowed");
        assert_eq!(d4, d1);
        assert_eq!(sw.attempts, SECURE_SWITCH_MAX_ATTEMPTS);

        // Further retries for the same `now_secure` state are suppressed.
        assert!(sw.next_attempt(t0 + Duration::from_secs(11), true, true).is_none());

        // Transitioning back to non-secure resets deadline and attempts.
        let d_back = sw
            .next_attempt(t0 + Duration::from_secs(12), false, true)
            .expect("state flip must reset retry budget");
        assert_eq!(d_back, t0 + Duration::from_secs(12) + SECURE_SWITCH_DEADLINE);
        assert_eq!(sw.attempts, 1);
    }

    #[test]
    fn secure_desktop_switch_stops_immediately_without_broker_until_state_changes() {
        let mut sw = SecureDesktopSwitch::default();
        let t0 = Instant::now();

        // No broker available when entering secure desktop -> do not retry.
        assert!(sw.next_attempt(t0, true, false).is_none());
        assert!(sw.next_attempt(t0 + Duration::from_secs(5), true, false).is_none());

        // Leaving secure desktop resets and allows switching back to normal desktop.
        assert!(sw.next_attempt(t0 + Duration::from_secs(6), false, false).is_some());
    }

    #[test]
    fn static_secure_desktop_does_not_trip_empty_capture_timeout() {
        assert!(!empty_capture_timed_out(true, Duration::from_secs(15)));
        assert!(!empty_capture_timed_out(true, Duration::from_secs(120)));
        assert!(!empty_capture_timed_out(false, EMPTY_CAPTURE_TIMEOUT - Duration::from_millis(1)));
        assert!(empty_capture_timed_out(false, EMPTY_CAPTURE_TIMEOUT));
    }

    #[test]
    fn prewarm_capture_joins_worker_and_drops_produced_resource_before_replacement() {
        struct Resource(Arc<AtomicBool>);
        impl Drop for Resource {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        let concurrent = Arc::new(AtomicUsize::new(0));
        let max_concurrent = Arc::new(AtomicUsize::new(0));
        let first_dropped = Arc::new(AtomicBool::new(false));

        let c1 = concurrent.clone();
        let m1 = max_concurrent.clone();
        let d1 = first_dropped.clone();
        let mut p1 = PrewarmCapture::spawn(1, move || {
            let active = c1.fetch_add(1, Ordering::AcqRel) + 1;
            m1.fetch_max(active, Ordering::AcqRel);
            std::thread::sleep(Duration::from_millis(40));
            c1.fetch_sub(1, Ordering::AcqRel);
            Resource(d1)
        })
        .unwrap();

        // While generation 1 is in flight, try_take_finished reports Empty without dropping.
        assert!(matches!(p1.try_take_finished(), Err(mpsc::TryRecvError::Empty)));

        // Dropping p1 (on early return or stale generation) must wait for completion and drop Resource
        // before generation 2 starts.
        drop(p1);
        assert_eq!(concurrent.load(Ordering::Acquire), 0);
        assert!(first_dropped.load(Ordering::Acquire));

        let c2 = concurrent.clone();
        let m2 = max_concurrent.clone();
        let p2_dropped = Arc::new(AtomicBool::new(false));
        let d2 = p2_dropped.clone();
        let mut p2 = PrewarmCapture::spawn(2, move || {
            let active = c2.fetch_add(1, Ordering::AcqRel) + 1;
            m2.fetch_max(active, Ordering::AcqRel);
            c2.fetch_sub(1, Ordering::AcqRel);
            Resource(d2)
        })
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(1);
        let res = loop {
            match p2.try_take_finished() {
                Ok(r) => break r,
                Err(mpsc::TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => panic!("unexpected disconnect: {e}"),
            }
        };
        assert_eq!(max_concurrent.load(Ordering::Acquire), 1);
        assert!(!p2_dropped.load(Ordering::Acquire));
        drop(res);
        assert!(p2_dropped.load(Ordering::Acquire));
    }

    #[test]
    fn audio_recovery_backs_off_caps_retries_and_resets_after_healthy_uptime() {
        let mut recovery = AudioRecovery::default();
        let t0 = Instant::now();
        let err = anyhow::anyhow!("transient COM glitch");

        // Initial start is immediate.
        assert!(recovery.should_start(t0));
        recovery.mark_attempt_started();

        // Five retries with exponential backoff: 250ms, 500ms, 1s, 2s, 4s.
        let expected_delays = [
            Duration::from_millis(250),
            Duration::from_millis(500),
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4),
        ];
        for (idx, delay) in expected_delays.iter().enumerate() {
            let fail_at = t0 + Duration::from_secs(idx as u64);
            recovery.record_failure(fail_at, Duration::from_millis(100), &err);
            assert!(!recovery.exhausted);
            assert!(!recovery.should_start(fail_at + *delay - Duration::from_millis(1)));
            assert!(recovery.should_start(fail_at + *delay));
            recovery.mark_attempt_started();
        }
        assert_eq!(recovery.attempts, AUDIO_RESTART_MAX_ATTEMPTS);

        // A failure after healthy uptime resets the budget before scheduling.
        let healthy_at = t0 + Duration::from_secs(60);
        recovery.record_failure(healthy_at, AUDIO_HEALTHY_RESET_AFTER, &err);
        assert!(!recovery.exhausted);
        assert_eq!(recovery.attempts, 1);
        assert!(recovery.should_start(healthy_at + Duration::from_millis(250)));
        recovery.mark_attempt_started();

        // Rapid failures exhaust the budget and stop further restarts.
        for _ in 1..AUDIO_RESTART_MAX_ATTEMPTS {
            recovery.record_failure(healthy_at, Duration::from_millis(10), &err);
        }
        assert!(!recovery.exhausted);
        recovery.record_failure(healthy_at, Duration::from_millis(10), &err);
        assert!(recovery.exhausted);
        assert!(!recovery.should_start(healthy_at + Duration::from_secs(60)));
    }

    #[test]
    fn private_lan_peer_is_not_misclassified_as_wan_at_20mbps() {
        let lan: std::net::IpAddr = "192.168.31.249".parse().unwrap();
        let loopback: std::net::IpAddr = "127.0.0.1".parse().unwrap();
        let public: std::net::IpAddr = "106.89.62.147".parse().unwrap();
        // High-speed LAN with normal packet size (1392) and 20 Mbps target is NOT a WAN link.
        assert!(!super::is_wan_link(lan, 1392, 20_000));
        // Explicit small-packet WAN negotiation still triggers WAN relief.
        assert!(super::is_wan_link(lan, 1024, 20_000));
        // P2P tunnel (loopback) and public IP follow the WAN rule.
        assert!(super::is_wan_link(loopback, 1392, 20_000));
        assert!(!super::is_wan_link(loopback, 1392, 50_000));
        assert!(super::is_wan_link(public, 1392, 20_000));
    }
}

/// Returns `true` when the peer connection should be treated as a WAN/P2P link for
/// IDR-storm bitrate relief.
///
/// Direct RFC1918 / link-local / ULA LAN peers (excluding loopback, which carries
/// local P2P tunnel traffic) are not misclassified as WAN merely because the user
/// chose a moderate bitrate (< 30 Mbps) unless small WAN packets (`<= 1024`) were
/// explicitly negotiated.
pub(super) fn is_wan_link(peer_ip: std::net::IpAddr, packet: usize, link_kbps: u32) -> bool {
    if packet <= 1024 {
        return true;
    }
    let is_direct_lan = match peer_ip {
        std::net::IpAddr::V4(v4) => {
            !v4.is_loopback() && (v4.is_private() || v4.is_link_local())
        }
        std::net::IpAddr::V6(v6) => {
            !v6.is_loopback()
                && ((v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80)
        }
    };
    if is_direct_lan {
        return false;
    }
    link_kbps < 30_000
}
