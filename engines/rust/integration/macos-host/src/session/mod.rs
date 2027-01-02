use crate::{
    applications::{Application, DESKTOP},
    audio,
    codec_support::CodecSupport,
    control::Control,
    device_access::Channel,
    display_modes::DesktopChange,
    input::Input,
    listener::HostAddress,
    media_udp::MediaUdp,
    network,
    virtual_displays::VirtualDisplays,
    Query,
};
#[cfg(test)]
use crate::{
    rtsp_record,
    video::{Codec, Packetizer},
};
#[cfg(test)]
use anyhow::bail;
use anyhow::{ensure, Context, Result};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::io;
#[cfg(test)]
use std::net::SocketAddr;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

mod capture;
pub(crate) mod display_power;
mod mode;
mod rtsp;
mod runner;
mod types;

#[cfg(test)]
use self::{
    capture::{decoder_start, CaptureSwitch, CaptureWorker},
    rtsp::Request,
    runner::send_video,
    types::{Active, CaptureState, Registry, RetainedLaunch, SwitchRequest, SwitchReservation, DISPLAY_SWITCH_TIMEOUT, RETAINED_SESSION_GRACE},
};
use self::{
    mode::Mode,
    runner::Session,
    types::{CaptureChange, CaptureState as ActiveCaptureState, Registry as SessionRegistry, RetainedLaunch as SessionRetainedLaunch},
};
pub(crate) use self::types::{
    DisplaySwitchError, DisplayUpdate, LaunchApplication, Preparation, SessionDisplay,
    SessionInfo, StoppingSession, HEADLESS_DISPLAY,
};

pub(crate) fn clamp_mode_for_av1(width: u32, height: u32, fps: u32) -> (u32, u32, u32) {
    Mode::clamp_for_av1(width, height, fps)
}

pub(crate) struct Sessions {
    capture: PathBuf,
    base_port: u16,
    codecs: CodecSupport,
    display: Option<u32>,
    headless: bool,
    media: MediaUdp,
    registry: Mutex<SessionRegistry>,
    virtual_displays: Option<Arc<Mutex<VirtualDisplays>>>,
    super_screen_isolate: AtomicBool,
}

impl Sessions {
    pub(crate) fn new(
        capture: PathBuf,
        base_port: u16,
        codecs: CodecSupport,
        display: Option<u32>,
    ) -> Self {
        Self {
            capture,
            base_port,
            codecs,
            display,
            headless: false,
            media: MediaUdp::default(),
            registry: Mutex::default(),
            virtual_displays: None,
            super_screen_isolate: AtomicBool::new(false),
        }
    }

    pub(crate) fn headless(capture: PathBuf, base_port: u16, codecs: CodecSupport) -> Self {
        Self {
            headless: true,
            ..Self::new(capture, base_port, codecs, Some(HEADLESS_DISPLAY))
        }
    }

    pub(crate) fn capture_path(&self) -> &Path {
        &self.capture
    }

    pub(crate) fn wake_display_if_interactive(&self) {
        if !self.headless {
            let target = self.display.unwrap_or_else(Input::main_display);
            let _ = display_power::wake_and_wait_active(target, Duration::from_millis(1500));
        }
    }

    pub(crate) fn with_virtual_displays(mut self, manager: Arc<Mutex<VirtualDisplays>>) -> Self {
        self.virtual_displays = Some(manager);
        self
    }

    pub(crate) fn set_guardian(&self, enabled: bool) {
        let mut registry = self.registry.lock().unwrap();
        if registry.guardian_enabled != enabled {
            registry.guardian_enabled = enabled;
            registry.guardian_observation = None;
        }
    }

    pub(crate) fn guardian_enabled(&self) -> bool {
        self.registry.lock().unwrap().guardian_enabled
    }

    pub(crate) fn set_super_screen_isolate(&self, enabled: bool) {
        self.super_screen_isolate.store(enabled, Ordering::Release);
    }

    pub(crate) fn super_screen_isolate_enabled(&self) -> bool {
        self.super_screen_isolate.load(Ordering::Acquire)
    }

    pub(crate) fn poll_guardian(&self, now: Instant) -> Option<Uuid> {
        let mut registry = self.registry.try_lock().ok()?;
        if !registry.guardian_enabled {
            return None;
        }
        registry.reap();
        let Some(id) = registry.retained_session_id() else {
            registry.guardian_observation = None;
            return None;
        };
        if !registry
            .guardian_observation
            .is_some_and(|(observed, _)| observed == id)
        {
            registry.guardian_observation = Some((id, now));
            return None;
        }
        let (_, observed_at) = registry.guardian_observation?;
        if now.saturating_duration_since(observed_at) < types::RETAINED_SESSION_GRACE {
            return None;
        }
        registry.last_launch = None;
        registry.guardian_observation = None;
        Some(id)
    }

    fn display_available(&self, id: u32) -> bool {
        display_available(id, self.headless, self.virtual_displays.as_deref())
    }

    pub(crate) fn configured_display(&self) -> Option<u32> {
        self.display
    }

    pub(crate) fn active_display(&self) -> Option<u32> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        registry
            .active
            .as_ref()
            .map(|active| active.capture_state.lock().unwrap().output.display)
    }

    /// The caller serializes display mutations with session admission.
    pub(crate) fn display_in_use(&self, id: u32) -> bool {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        registry.active.as_ref().is_some_and(|active| {
            active.switching.load(Ordering::Acquire)
                || active.capture_state.lock().unwrap().output.display == id
        })
    }

    /// Atomically checks display usage and detaches a virtual display under
    /// `Sessions.registry -> CaptureState -> VirtualDisplays` lock ordering.
    pub(crate) fn remove_virtual_if_unused(
        &self,
        virtuals: &Mutex<VirtualDisplays>,
        id: u32,
        session_owner: Option<&Arc<AtomicBool>>,
    ) -> std::result::Result<crate::virtual_displays::DetachedDisplay, &'static str> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let in_use = registry.active.as_ref().is_some_and(|active| {
            active.switching.load(Ordering::Acquire)
                || active.capture_state.lock().unwrap().output.display == id
        });
        if in_use {
            return Err(if session_owner.is_some() {
                "output_protected"
            } else {
                "display_in_use"
            });
        }
        let mut virtuals = virtuals.lock().unwrap();
        match session_owner {
            Some(owner) => virtuals.take_session(id, owner),
            None => virtuals.take(id),
        }
    }

    pub(crate) fn display_change_in_progress(&self) -> bool {
        let registry = self.registry.lock().unwrap();
        registry
            .active
            .as_ref()
            .is_some_and(|active| active.switching.load(Ordering::Acquire))
    }

    pub(crate) fn codecs(&self) -> CodecSupport {
        self.codecs
    }

    pub(crate) fn drain_stopping(&self) {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if registry
            .active
            .as_ref()
            .is_some_and(|active| active.stop.load(Ordering::Acquire))
        {
            let stopping_active = registry.active.take();
            drop(registry);
            if let Some(active) = stopping_active {
                active.stop();
            }
            let mut registry = self.registry.lock().unwrap();
            registry.reap();
        }
    }

    #[cfg(test)]
    pub(crate) fn busy(&self) -> bool {
        self.current_application().is_some()
    }

    pub(crate) fn can_prepare_for(&self, owner: &[u8]) -> bool {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if registry.stopping || registry.canceling {
            return false;
        }
        let Some(active) = registry.active.as_ref() else {
            return true;
        };
        active.owner == owner
            && registry.last_launch.as_ref().is_some_and(|launch| {
                launch.owner == owner && launch.resumable.load(Ordering::Acquire)
            })
    }

    pub(crate) fn current_application(&self) -> Option<i32> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        registry.active.as_ref().map(|active| active.application)
    }

    pub(crate) fn resume_application(&self, owner: &[u8]) -> Option<i32> {
        self.registry
            .lock()
            .unwrap()
            .last_launch
            .as_ref()
            .filter(|launch| launch.owner == owner && launch.resumable.load(Ordering::Acquire))
            .map(|launch| launch.application)
    }

    pub(crate) fn overview(&self) -> (Option<SessionInfo>, Option<Uuid>) {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let session = registry.active.as_ref().map(|active| {
            let capture = active.capture_state.lock().unwrap();
            let output = capture.output;
            SessionInfo {
                id: active.id.to_string(),
                address: active.address.to_string(),
                width: output.width,
                height: output.height,
                fps: output.fps,
                display_id: Some(output.display).filter(|display| *display != 0),
                phase: if capture.streaming {
                    "streaming"
                } else {
                    "starting"
                },
            }
        });
        (session, registry.retained_session_id())
    }

    pub(crate) fn release_retained(&self, id: Uuid) -> bool {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if registry.retained_session_id() != Some(id) {
            return false;
        }
        registry.last_launch = None;
        true
    }

    pub(crate) fn with_prepared_session<T>(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
        operation: impl FnOnce(u32, &Arc<AtomicBool>) -> T,
    ) -> Option<T> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let active = registry
            .active
            .as_ref()
            .filter(|active| active.owner == owner)?;
        active
            .preparation
            .filter(|prepared| prepared.request == request && prepared.channel == channel)?;
        // Serialize against session teardown and discard a result if the
        // control channel signals a disconnect while the operation runs.
        let capture = active.capture_state.lock().unwrap();
        if !capture.streaming || active.stop.load(Ordering::Acquire) {
            return None;
        }
        let result = operation(capture.output.display, &active.stop);
        (!active.stop.load(Ordering::Acquire)).then_some(result)
    }

    pub(crate) fn prepared_session_display(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
    ) -> Option<(u32, Arc<AtomicBool>)> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let active = registry
            .active
            .as_ref()
            .filter(|active| active.owner == owner)?;
        active
            .preparation
            .filter(|prepared| prepared.request == request && prepared.channel == channel)?;
        let capture = active.capture_state.lock().unwrap();
        if !capture.streaming || active.stop.load(Ordering::Acquire) {
            return None;
        }
        Some((capture.output.display, Arc::clone(&active.stop)))
    }

    pub(crate) fn prepared_session_token(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
    ) -> Option<Arc<AtomicBool>> {
        self.with_prepared_session(owner, channel, request, |_, stop| stop.clone())
    }

    pub(crate) fn active_session_token(&self, owner: &[u8]) -> Option<Arc<AtomicBool>> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let active = registry
            .active
            .as_ref()
            .filter(|active| active.owner == owner && active.preparation.is_none())?;
        let capture = active.capture_state.lock().unwrap();
        if !capture.streaming || active.stop.load(Ordering::Acquire) {
            return None;
        }
        Some(Arc::clone(&active.stop))
    }

    pub(crate) fn active_session_codec(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
    ) -> Option<crate::video::Codec> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let active = registry
            .active
            .as_ref()
            .filter(|active| active.owner == owner)?;
        active
            .preparation
            .filter(|prepared| prepared.request == request && prepared.channel == channel)?;
        let capture = active.capture_state.lock().unwrap();
        if active.stop.load(Ordering::Acquire) {
            return None;
        }
        capture.negotiated_codec
    }

    pub(crate) fn display_session(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
        target: Option<u32>,
    ) -> Option<Result<DisplayUpdate, DisplaySwitchError>> {
        self.prepared_capture_update(owner, channel, request, target.map(CaptureChange::Display))
    }

    pub(crate) fn stream_mode(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
        target: SessionDisplay,
    ) -> Option<Result<DisplayUpdate, DisplaySwitchError>> {
        self.prepared_capture_update(
            owner,
            channel,
            request,
            Some(CaptureChange::StreamMode(target)),
        )
    }

    pub(crate) fn reconfigure_in_place(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
        target: SessionDisplay,
    ) -> Option<Result<DisplayUpdate, DisplaySwitchError>> {
        self.prepared_capture_update(
            owner,
            channel,
            request,
            Some(CaptureChange::InPlaceResize(target)),
        )
    }

    pub(crate) fn desktop_mode(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
        change: DesktopChange,
        width: u32,
        height: u32,
        fps: Option<u32>,
    ) -> Option<Result<DisplayUpdate, DisplaySwitchError>> {
        self.prepared_capture_update(
            owner,
            channel,
            request,
            Some(CaptureChange::DesktopMode {
                change,
                width,
                height,
                fps,
            }),
        )
    }

    fn prepared_capture_update(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
        change: Option<CaptureChange>,
    ) -> Option<Result<DisplayUpdate, DisplaySwitchError>> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let active = registry
            .active
            .as_ref()
            .filter(|active| active.owner == owner)?;
        active
            .preparation
            .filter(|prepared| prepared.request == request && prepared.channel == channel)?;
        active.capture_update(change, |id| self.display_available(id))
    }

    pub(crate) fn switch_local_display(
        &self,
        id: Uuid,
        target: u32,
    ) -> Option<Result<DisplayUpdate, DisplaySwitchError>> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        registry
            .active
            .as_ref()
            .filter(|active| active.id == id)?
            .capture_update(Some(CaptureChange::Display(target)), |id| {
                self.display_available(id)
            })
    }

    pub(crate) fn detach_disconnect(&self, id: Uuid) -> Option<StoppingSession> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if !registry
            .active
            .as_ref()
            .is_some_and(|active| active.id == id)
        {
            return None;
        }
        registry.last_launch = None;
        registry
            .active
            .take()
            .map(|active| StoppingSession(Some(active)))
    }

    pub(crate) fn disconnect(&self, id: Uuid) -> bool {
        let Some(stopping) = self.detach_disconnect(id) else {
            return false;
        };
        stopping.join();
        true
    }

    pub(crate) fn launch(
        &self,
        owner: &[u8],
        local: HostAddress,
        remote: HostAddress,
        query: Query,
        application: LaunchApplication,
        preparation: Option<Preparation>,
    ) -> Result<u16> {
        let pinned_display = preparation.map(|lease| lease.display).or(self.display);
        let mut display = pinned_display.unwrap_or_else(Input::main_display);
        let mode = Mode::parse(query.get("mode").context("missing video mode")?)?;
        let stop = Arc::new(AtomicBool::new(false));
        let mut launch_virtual_guard: Option<VirtualDisplayScope<'_>> = None;
        let mut vd_churned = false;
        let is_resume = matches!(application, LaunchApplication::Resume(_));
        if !self.headless
            && !is_resume
            // A prepared connection always carries a display lease. The local
            // Host's explicit display pin still wins over automatic isolation.
            && self.display.is_none()
            && self.super_screen_isolate.load(Ordering::Acquire)
        {
            if let Some(manager) = self.virtual_displays.as_deref() {
                let already_virtual = manager.lock().unwrap().contains(display);
                if !already_virtual {
                    let target_virtual = {
                        let mut virtuals = manager.lock().unwrap();
                        if let Some(existing) = virtuals.displays().first() {
                            Some((existing.id, false))
                        } else if virtuals.unavailable_reason().is_none() {
                            match virtuals.create_session(
                                mode.width,
                                mode.height,
                                mode.fps,
                                stop.clone(),
                            ) {
                                Ok(vid) => Some((vid, true)),
                                Err(err) => {
                                    vd_churned = true;
                                    eprintln!("Auto super-screen virtual display creation failed ({err}); falling back to display {display}");
                                    None
                                }
                            }
                        } else {
                            None
                        }
                    };
                    if let Some((vid, created)) = target_virtual {
                        if created {
                            launch_virtual_guard = Some(VirtualDisplayScope {
                                manager: Some(manager),
                                session: stop.clone(),
                                disarmed: false,
                            });
                        }
                        let until = Instant::now() + Duration::from_millis(1500);
                        let mut ready = self.display_available(vid);
                        while !ready && Instant::now() < until {
                            thread::sleep(Duration::from_millis(50));
                            ready = self.display_available(vid);
                        }
                        if ready {
                            display = vid;
                        } else if created {
                            vd_churned = true;
                            eprintln!("Auto super-screen virtual display {vid} did not become ready in time; falling back to display {display}");
                            if let Some(mut guard) = launch_virtual_guard.take() {
                                guard.disarmed = true;
                            }
                            let _ = manager.lock().unwrap().remove(vid);
                        }
                    }
                }
            }
        }
        if !self.headless
            && (pinned_display.is_none() || (vd_churned && self.display.is_none()))
            && (vd_churned || !self.display_available(display))
        {
            let resolved = resolve_fallback_display(
                display,
                false,
                FALLBACK_DISPLAY_WAIT,
                FALLBACK_DISPLAY_POLL,
                Input::main_display,
                |id| self.display_available(id),
                thread::sleep,
            );
            if resolved != display {
                eprintln!(
                    "Re-queried main display after fallback/churn: {display} -> {resolved}"
                );
                display = resolved;
            }
        }
        if !self.headless {
            let _ = display_power::wake_and_wait_active(display, Duration::from_millis(1500));
            if (pinned_display.is_none() || (vd_churned && self.display.is_none()))
                && !self.display_available(display)
            {
                let resolved = resolve_fallback_display(
                    display,
                    false,
                    FALLBACK_DISPLAY_WAIT,
                    FALLBACK_DISPLAY_POLL,
                    Input::main_display,
                    |id| self.display_available(id),
                    thread::sleep,
                );
                if resolved != display {
                    eprintln!("Re-queried main display after wake: {display} -> {resolved}");
                    display = resolved;
                }
            }
        }
        ensure!(
            self.display_available(display),
            "Selected display is unavailable"
        );
        let hdr = match query.get("hdrmode").map(String::as_str) {
            None => None,
            Some("0") => Some(false),
            Some("1") if self.codecs.hevc >= 3 => Some(true),
            Some("1") => Some(false),
            Some(_) => anyhow::bail!("unsupported requested dynamic range"),
        };
        let key = Zeroizing::new(parse_key(&query)?);
        let key_id: i64 = query
            .get("rikeyid")
            .context("missing session key ID")?
            .parse()?;
        ensure!(
            (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&key_id),
            "invalid key ID"
        );
        let key_id = key_id as u32;
        ensure!(
            query
                .get("corever")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0)
                >= 1,
            "encrypted RTSP required"
        );
        let fingerprint: [u8; 32] = Sha256::digest(&key[..]).into();
        let audio_channels = audio::supported_channels(&self.capture, self.headless);
        let play_audio_on_host = query
            .get("localAudioPlayMode")
            .is_some_and(|value| value == "1" || value.eq_ignore_ascii_case("true"));
        let mute_local_audio = !play_audio_on_host;
        self.drain_stopping();
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if let LaunchApplication::Resume(id) = &application {
            ensure!(
                registry.last_launch.as_ref().is_some_and(|launch| {
                    launch.owner == owner
                        && launch.application == *id
                        && launch.resumable.load(Ordering::Acquire)
                }),
                "no session to resume"
            );
            if !registry.stopping
                && registry
                    .active
                    .as_ref()
                    .is_some_and(|active| active.owner == owner)
            {
                let stale = registry.active.take().unwrap();
                drop(registry);
                stale.stop();
                registry = self.registry.lock().unwrap();
                registry.reap();
            }
        }
        ensure!(
            !registry.stopping && !registry.canceling && registry.active.is_none(),
            "Host is already streaming"
        );
        let (application_id, application) = match application {
            LaunchApplication::Open(application) => (application.id, Some(application)),
            LaunchApplication::Resume(id) => {
                ensure!(
                    registry.last_launch.as_ref().is_some_and(|launch| {
                        launch.owner == owner
                            && launch.application == id
                            && launch.resumable.load(Ordering::Acquire)
                    }),
                    "no session to resume"
                );
                (id, None)
            }
        };
        ensure!(
            !self.headless || application_id == DESKTOP,
            "The headless fixture only streams Desktop"
        );
        ensure!(
            registry.used_keys.len() < 65_536 && registry.used_keys.insert(fingerprint),
            "session requires a fresh key"
        );
        let local_address = |offset| local.with_port(self.base_port + offset);
        let rtsp = network::listen(local_address(21), 16).context("RTSP listener")?;
        rtsp.set_nonblocking(true)?;
        let rtsp_port = rtsp.local_addr()?.port();
        let token = OsRng.next_u32();
        let ping = format!("{:016X}", OsRng.next_u64());
        let cookie: [u8; 16] = ping.as_bytes().try_into()?;
        let client = remote;
        let video = self
            .media
            .subscribe(local_address(9), client, cookie, true)?;
        let video_sock = socket2::SockRef::from(video.socket());
        for size in [4 * 1024 * 1024, 2 * 1024 * 1024, 1024 * 1024, 512 * 1024] {
            if video_sock.set_send_buffer_size(size).is_ok() {
                break;
            }
        }
        let audio = self
            .media
            .subscribe(local_address(11), client, cookie, false)?;
        let control = if self.headless {
            Control::start_with_input(
                local_address(10),
                remote,
                token,
                *key,
                stop.clone(),
                Default::default(),
                || {
                    let mut observed = false;
                    let mut primary_click = false;
                    Ok(move |_: u32, packet: &[u8]| {
                        use crate::input::{decode_packet, InputReport};
                        let report = decode_packet(packet);
                        if !primary_click && matches!(report, Some(InputReport::Button { index: 0, pressed: true })) {
                            println!("PIULINK_TEST_HEADLESS_PRIMARY_CLICK");
                            primary_click = true;
                        }
                        if !observed
                            && matches!(
                                report,
                                Some(InputReport::Relative { delta: [3, -2] })
                            )
                        {
                            println!("PIULINK_TEST_HEADLESS_INPUT_RECEIVED");
                            observed = true;
                        }
                        Ok(true)
                    })
                },
            )?
        } else {
            Control::start(
                local_address(10),
                remote,
                token,
                *key,
                Some(display),
                [mode.width, mode.height],
                stop.clone(),
            )?
        };
        let id = Uuid::new_v4();
        let resumable = Arc::new(AtomicBool::new(
            application.is_none() || application_id == DESKTOP,
        ));
        let capture_state = ActiveCaptureState::new(mode.session_display(display));
        let (switches, switch_requests) = mpsc::sync_channel(1);
        let session = Session {
            rtsp,
            audio: Some(audio),
            video,
            control,
            application,
            resumable: resumable.clone(),
            codecs: self.codecs,
            hdr,
            audio_channels,
            mute_local_audio,
            capture_state: capture_state.clone(),
            switch_requests,
            key,
            key_id,
            remote,
            token,
            ping,
            id: id.simple().to_string(),
            stop: stop.clone(),
            capture: self.capture.clone(),
            headless: self.headless,
        };
        let virtual_displays = self.virtual_displays.clone();
        let worker = thread::Builder::new()
            .name("piulink-session".into())
            .spawn(move || {
                let _virtual_scope = VirtualDisplayScope {
                    manager: virtual_displays.as_deref(),
                    session: session.stop.clone(),
                    disarmed: false,
                };
                if let Err(error) = session.run(virtual_displays.as_deref()) {
                    eprintln!("Streaming ended: {error:#}");
                }
                println!("Client session ended");
            })?;
        // Ownership of the session-scoped virtual display is now transferred to the worker thread.
        if let Some(mut guard) = launch_virtual_guard.take() {
            guard.disarmed = true;
        }
        registry.last_launch = Some(SessionRetainedLaunch {
            id,
            owner: owner.to_vec(),
            application: application_id,
            resumable,
        });
        registry.active = Some(types::Active {
            id,
            owner: owner.to_vec(),
            address: remote.ip(),
            application: application_id,
            preparation,
            capture_state,
            switches,
            switching: Arc::new(AtomicBool::new(false)),
            stop,
            worker,
        });
        Ok(rtsp_port)
    }

    pub(crate) fn detach_cancel(&self, owner: &[u8]) -> Option<Option<StoppingSession>> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if registry.stopping {
            return None;
        }
        if let Some(active) = &registry.active {
            if active.owner != owner {
                return None;
            }
            registry.last_launch = None;
            Some(
                registry
                    .active
                    .take()
                    .map(|active| StoppingSession(Some(active))),
            )
        } else {
            if registry.last_launch.as_ref().is_some_and(|previous| {
                previous.resumable.load(Ordering::Acquire) && previous.owner != owner
            }) {
                return None;
            }
            registry.last_launch = None;
            Some(None)
        }
    }

    /// Cancels any active/resumable session regardless of original owner certificate
    /// (caller must already verify the requesting client is paired/admitted via mTLS).
    pub(crate) fn detach_cancel_any(&self) -> Option<Option<StoppingSession>> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if registry.stopping {
            return None;
        }
        registry.last_launch = None;
        Some(
            registry
                .active
                .take()
                .map(|active| StoppingSession(Some(active))),
        )
    }

    pub(crate) fn cancel(&self, owner: &[u8]) -> bool {
        let Some(stopping) = self.detach_cancel(owner) else {
            return false;
        };
        if let Some(stopping) = stopping {
            stopping.join();
        }
        true
    }

    pub(crate) fn detach_stop_clients(
        &self,
        revoked: impl Fn(&[u8]) -> bool,
    ) -> Option<StoppingSession> {
        let mut registry = self.registry.lock().unwrap();
        if registry
            .last_launch
            .as_ref()
            .is_some_and(|launch| revoked(&launch.owner))
        {
            registry.last_launch = None;
        }
        if registry
            .active
            .as_ref()
            .is_some_and(|session| revoked(&session.owner))
        {
            registry
                .active
                .take()
                .map(|active| StoppingSession(Some(active)))
        } else {
            None
        }
    }

    pub(crate) fn stop_clients(&self, revoked: impl Fn(&[u8]) -> bool) {
        if let Some(stopping) = self.detach_stop_clients(revoked) {
            stopping.join();
        }
    }

    pub(crate) fn shutdown(&self) {
        let active = {
            let mut registry = self.registry.lock().unwrap();
            registry.stopping = true;
            registry.active.take()
        };
        if let Some(active) = active {
            active.stop();
        }
    }
}

const FALLBACK_DISPLAY_WAIT: Duration = Duration::from_millis(1500);
const FALLBACK_DISPLAY_POLL: Duration = Duration::from_millis(50);

fn resolve_fallback_display<FMain, FAvailable, FSleep>(
    current: u32,
    pinned: bool,
    timeout: Duration,
    poll: Duration,
    mut main_display: FMain,
    mut is_available: FAvailable,
    mut sleep: FSleep,
) -> u32
where
    FMain: FnMut() -> u32,
    FAvailable: FnMut(u32) -> bool,
    FSleep: FnMut(Duration),
{
    if pinned || (current != 0 && is_available(current)) {
        return current;
    }
    let deadline = Instant::now() + timeout;
    let mut last_nonzero = 0;
    loop {
        let candidate = main_display();
        if candidate != 0 {
            last_nonzero = candidate;
            if is_available(candidate) {
                return candidate;
            }
        }
        if current != 0 && current != candidate && is_available(current) {
            return current;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        sleep(poll.min(deadline.saturating_duration_since(now)));
    }
    if last_nonzero != 0 {
        last_nonzero
    } else {
        current
    }
}

fn display_active(display: u32, headless: bool) -> bool {
    if headless {
        display == HEADLESS_DISPLAY
    } else {
        Input::display_active(display)
    }
}

fn display_available(
    display: u32,
    headless: bool,
    manager: Option<&Mutex<VirtualDisplays>>,
) -> bool {
    display_active(display, headless)
        || (headless && manager.is_some_and(|manager| manager.lock().unwrap().contains(display)))
}

struct VirtualDisplayScope<'a> {
    manager: Option<&'a Mutex<VirtualDisplays>>,
    session: Arc<AtomicBool>,
    disarmed: bool,
}

impl Drop for VirtualDisplayScope<'_> {
    fn drop(&mut self) {
        if self.disarmed {
            return;
        }
        self.session.store(true, Ordering::Release);
        if let Some(manager) = self.manager {
            manager.lock().unwrap().clear_session(&self.session);
        }
    }
}

fn parse_key(args: &Query) -> Result<[u8; 16]> {
    let mut key = [0; 16];
    hex::decode_to_slice(args.get("rikey").context("missing session key")?, &mut key)?;
    Ok(key)
}

#[cfg(test)]
mod headless_tests;

#[cfg(test)]
pub(crate) mod tests;
