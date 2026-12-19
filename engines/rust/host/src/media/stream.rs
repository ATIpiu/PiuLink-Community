use super::{
    capture::{Capture, Refresh},
    cursor, rate_control,
    sender::{Sender, VideoTx},
    source::{secure_desktop_active, DesktopSource},
    Change, LiveCapture, Mode,
};
use crate::{
    control_transport::{Endpoint, Incoming},
    video_cipher::VideoCipher,
};
use anyhow::{ensure, Context, Result};
use std::{
    sync::{atomic::Ordering, mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
struct CaptureRecovery {
    worker: Option<thread::JoinHandle<()>>,
    last_attempt: Option<Instant>,
}

impl CaptureRecovery {
    fn schedule(&mut self, live: &Arc<LiveCapture>, deadline: Instant, display_changed: bool) -> Result<()> {
        let now = Instant::now();
        ensure!(now < deadline, "desktop capture did not recover");
        if self.worker.as_ref().is_none_or(|job| job.is_finished())
            && self.last_attempt.is_none_or(|last| now.duration_since(last) >= Duration::from_millis(300))
        {
            self.last_attempt = Some(now);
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
    let video_socket = video.socket();
    let mut capture = None;
    let mut capture_generation = 0;
    let mut topology_recovery_deadline: Option<(u64, Instant)> = None;
    let mut first_sent = false;
    let mut stall_idr_requested = false;
    let mut audio_socket = Some(audio);
    let mut sound = None;
    let mut connected = false;
    let mut input = crate::input::SessionInput::new(input_settings);
    let mut display_switch: Option<thread::JoinHandle<()>> = None;
    let mut capture_recovery = CaptureRecovery::default();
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
    let mut last_desktop_check = Instant::now();
    let mut gdi_fallback_since: Option<Instant> = None;
    let mut last_gdi_upgrade_attempt: Option<Instant> = None;
    let mut gdi_upgrade_attempts: u8 = 0;
    let mut last_cursor_shape_check = Instant::now();
    let mut last_sent_cursor_shape: Option<u32> = None;
    let epoch = Instant::now();
    let loop_timer = crate::network_send::Timer::open()?;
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
    let mut prewarm_deadline = Instant::now() + Duration::from_secs(9);
    let spawn_prewarm = |gen: u64, prewarm_mode: Mode, deadline: Instant| {
        let (tx, rx) = mpsc::sync_channel(1);
        let prewarm_output = output.map(str::to_owned);
        let prewarm_method = capture_method.map(str::to_owned);
        let prewarm_adapter = capture_adapter.map(str::to_owned);
        let prewarm_feeds = feeds.cloned();
        thread::Builder::new()
            .name("piulink-capture-prewarm".into())
            .spawn(move || {
                let result = Capture::start_with_notice(
                    prewarm_mode,
                    prewarm_output.as_deref(),
                    prewarm_method.as_deref(),
                    prewarm_adapter.as_deref(),
                    Some(deadline),
                    true,
                    prewarm_feeds.as_ref(),
                    |_| Ok(()),
                );
                let _ = tx.send(result);
            })
            .ok()
            .map(|_| (gen, rx))
    };
    let mut prewarm: Option<(u64, mpsc::Receiver<Result<(Capture, crate::input::PointerTarget)>>)> =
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
            while let Some(feedback) = input.gamepads.feedback() {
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
                if let Some((gen, rx)) = prewarm.take() {
                    if gen == display_generation {
                        match rx.try_recv() {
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
                                prewarm = Some((gen, rx));
                                drop(generation_guard);
                                loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                                continue;
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {}
                        }
                    } else {
                        prewarm_deadline = Instant::now() + Duration::from_secs(9);
                        if let Some(respawned) = spawn_prewarm(display_generation, mode, prewarm_deadline) {
                            prewarm = Some(respawned);
                            drop(generation_guard);
                            loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                            continue;
                        }
                    }
                } else {
                    prewarm_deadline = Instant::now() + Duration::from_secs(9);
                    if let Some(respawned) = spawn_prewarm(display_generation, mode, prewarm_deadline) {
                        prewarm = Some(respawned);
                        drop(generation_guard);
                        loop_timer.wait_until(Instant::now() + Duration::from_millis(1))?;
                        continue;
                    }
                }
                let live_deadline = prewarm_deadline.max(Instant::now() + Duration::from_secs(2));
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
                capture = Some(started);
                capture_generation = display_generation;
                if let Some(route) = audio_route.take() {
                    sound = crate::audio::Worker::start(
                        audio_socket.take().context("missing audio socket")?,
                        key,
                        key_id,
                        mode.audio_ms,
                        mode.audio_bps,
                        mode.audio_layout,
                        route,
                        mode.audio_qos,
                        crate::session_timeout::Deadline::new(ping_timeout),
                    )
                    .map_err(|e| eprintln!("Audio: worker could not start: {e}"))
                    .ok();
                } else {
                    eprintln!("Audio: disabled by stream_audio");
                }
                received_frame = Instant::now();
            }
            if let Some(Err(error)) = sound.as_mut().map(crate::audio::Worker::check) {
                eprintln!("Audio: worker stopped: {error}");
                sound = None;
            }
            let capture = capture.as_mut().unwrap();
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
                last_desktop_check = Instant::now();
                let now_secure = secure_desktop_active();
                if capture.secure_desktop != now_secure {
                    crate::display_power::wake();
                    let _ = crate::secure_input_client::wake_display();
                    capture_recovery.schedule(&live, Instant::now() + Duration::from_secs(8), true)?;
                } else if !now_secure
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
            if connected
                && first_sent
                && mode.control_v13
                && !cursor::visible()
                && last_cursor_shape_check.elapsed() >= Duration::from_millis(33)
            {
                last_cursor_shape_check = Instant::now();
                let shape = cursor::current_shape();
                if last_sent_cursor_shape != Some(shape) {
                    if rates.reply(5, shape, &control, key).is_ok() {
                        control.flush();
                        last_sent_cursor_shape = Some(shape);
                    }
                }
            } else if cursor::visible() {
                last_sent_cursor_shape = None;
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
                capture.rate_request.take();
                capture.first = None;
                refresh.request(mode, capture);
            }
            refresh.poll(capture);
            capture.sync_cursor();
            refresh.apply_range(mode, capture);
            if capture.native_rate() {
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
                    let target_update = frame.target_update;
                    let is_key = frame.key;
                    let native_index = frame.native_index;
                    let enqueued = if !first_sent {
                        video_tx.enqueue(addr, frame, captured, mode, true)?;
                        true
                    } else if let Some(deferred) =
                        video_tx.try_enqueue(addr, frame, captured, mode)?
                    {
                        // VideoTx queue is momentarily full (e.g. mid-IDR); defer
                        // this frame so control/input polling never stalls.
                        capture.first = Some(deferred);
                        false
                    } else {
                        true
                    };
                    if enqueued {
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
                        if refresh.pending.is_some() && is_key {
                            refresh.pending.take();
                        }
                        stall_idr_requested = false;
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
                            refresh.request(mode, capture);
                        } else {
                            capture_recovery.schedule(&live, deadline, false)?;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if live.topology_hold_active() {
                        received_frame = Instant::now();
                    } else {
                        // WGC may emit nothing on a completely stationary desktop.
                        // Obtain a fresh keyframe before the client's video timeout.
                        if capture.rate_request.is_none()
                            && received_frame.elapsed() >= Duration::from_secs(3)
                        {
                            if capture.native_rate() && !stall_idr_requested {
                                if let Some(pipe) = capture.child.stdin_mut() {
                                    refresh.request_native_idr(pipe);
                                    stall_idr_requested = true;
                                } else {
                                    refresh.request(mode, capture);
                                }
                            } else if (!stall_idr_requested
                                || received_frame.elapsed() >= Duration::from_secs(5))
                                && refresh.can_request_process_restart()
                            {
                                refresh.request(mode, capture);
                                stall_idr_requested = true;
                            }
                        }
                        let timeout = Duration::from_secs(if secure_desktop_active() { 15 } else { 10 });
                        ensure!(
                            received_frame.elapsed() < timeout,
                            "desktop capture timed out"
                        );
                    }
                }
            }
        }
        loop_timer
            .wait_until(Instant::now() + Duration::from_micros(500))?;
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
