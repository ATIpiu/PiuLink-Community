use super::{
    desktop::{DesktopLease, DesktopRoute, NativeDisplay},
    finish_active_session,
    transport::Transport,
    Active, Launch, Registry, Sessions, MAX_SHARED_SESSIONS,
};
use crate::{
    app_catalog::Application,
    app_lifecycle::ApplicationSession,
    audio_route::Route,
    diagnostics::Event,
    listener::HostAddress,
    media,
    teardown_watchdog::SessionStop,
    Query,
};
use anyhow::{ensure, Context, Result};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

fn lock_registry(registry: &Mutex<Registry>) -> std::sync::MutexGuard<'_, Registry> {
    registry.lock().unwrap_or_else(|e| e.into_inner())
}

struct LaunchReservation<'a> {
    registry: &'a Mutex<Registry>,
    active: bool,
}

impl Drop for LaunchReservation<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut registry = lock_registry(self.registry);
            registry.launching = false;
            registry.launching_owner = None;
            registry.launching_revoked = false;
            registry.launching_cancel.store(false, Ordering::Release);
        }
    }
}

pub(super) fn playback_mode(request: Option<&str>, retained: Option<bool>) -> Result<bool> {
    match request {
        Some(value) => Ok(value
            .parse::<i32>()
            .context("invalid local audio play mode")?
            != 0),
        None => Ok(retained.unwrap_or(false)),
    }
}

pub(super) fn continuous_audio(request: Option<&str>) -> Result<bool> {
    request
        .map(|value| value.parse::<i64>().context("invalid continuous audio mode"))
        .transpose()
        .map(|value| value.is_some_and(|value| value != 0))
}

pub(super) fn should_block_prepared_share(
    prepared_display: bool,
    allow_prepared_share: bool,
) -> bool {
    prepared_display && !allow_prepared_share
}

impl Sessions {
    #[allow(clippy::too_many_arguments)]
    pub fn launch(
        &self,
        owner: &[u8],
        launch: Option<&Application>,
        q: &Query,
        peer: HostAddress,
        local: HostAddress,
        output: Option<String>,
        video: &crate::engine_config::VideoSettings,
        prepared_display: bool,
        allow_prepared_share: bool,
    ) -> Result<Option<Launch>> {
        let capture = video.capture.as_deref();
        ensure!(
            q.get("corever")
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(0)
                >= 1,
            "encrypted RTSP required"
        );
        let key_id = q.get("rikeyid").context("missing key ID")?.parse::<i64>()?;
        ensure!(
            (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&key_id),
            "invalid key ID"
        );
        ensure!(matches!(capture, None | Some("wgc" | "ddx")), "unsupported Windows capture method");
        media::encoder_path()?;
        self.launch_after_encoder_check_with_share(
            owner,
            launch,
            q,
            peer,
            local,
            output,
            video,
            prepared_display,
            allow_prepared_share,
            key_id,
            capture,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn launch_after_encoder_check(
        &self,
        owner: &[u8],
        launch: Option<&Application>,
        q: &Query,
        peer: HostAddress,
        local: HostAddress,
        output: Option<String>,
        video: &crate::engine_config::VideoSettings,
        prepared_display: bool,
        key_id: i64,
        capture: Option<&str>,
    ) -> Result<Option<Launch>> {
        self.launch_after_encoder_check_with_share(
            owner,
            launch,
            q,
            peer,
            local,
            output,
            video,
            prepared_display,
            false,
            key_id,
            capture,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn launch_after_encoder_check_with_share(
        &self,
        owner: &[u8],
        launch: Option<&Application>,
        q: &Query,
        peer: HostAddress,
        local: HostAddress,
        output: Option<String>,
        video: &crate::engine_config::VideoSettings,
        prepared_display: bool,
        allow_prepared_share: bool,
        key_id: i64,
        capture: Option<&str>,
    ) -> Result<Option<Launch>> {
        let mut key = Zeroizing::new([0; 16]);
        hex::decode_to_slice(q.get("rikey").context("missing session key")?, &mut key[..])?;
        let mut reservation = LaunchReservation {
            registry: &self.registry,
            active: false,
        };
        let mut registry = lock_registry(&self.registry);
        let retired = registry.prune_finished_active();
        if !retired.is_empty() {
            drop(registry);
            drop(retired);
            registry = lock_registry(&self.registry);
        }
        if registry.stopping || registry.launching {
            eprintln!(
                "Session launch rejected (503): registry stopping={} launching={}",
                registry.stopping, registry.launching
            );
            return Ok(None);
        }
        let preempt_cancel = Arc::new(AtomicBool::new(false));
        registry.launching = true;
        registry.launching_owner = Some(owner.to_vec());
        registry.launching_revoked = false;
        registry.launching_cancel = preempt_cancel.clone();
        reservation.active = true;
        let mut retained = registry
            .application
            .as_ref()
            .filter(|a| !a.done.load(Ordering::Acquire))
            .cloned();
        let join_shared = q
            .get("joinshared")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let replace_session = q
            .get("replacesession")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let effective_allow_prepared_share = allow_prepared_share || join_shared;
        // When a client reconnects without explicit `joinshared=1` while another viewer is also
        // sharing, reap this owner's stale ghost session(s) first so old held inputs / arbiter
        // leases are dropped cleanly before re-joining.
        if !join_shared
            && !replace_session
            && registry.active().any(|s| s.owner == owner)
            && registry.active().any(|s| s.owner != owner)
        {
            let stale_streams: Vec<_> = registry
                .active()
                .filter(|s| s.owner == owner)
                .map(|s| {
                    s.stop.request();
                    s.done.clone()
                })
                .collect();
            drop(registry);
            let deadline = Instant::now() + Duration::from_secs(5);
            while stale_streams.iter().any(|done| !done.load(Ordering::Acquire)) {
                if preempt_cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            registry = lock_registry(&self.registry);
            let retired = registry.prune_finished_active();
            if !retired.is_empty() {
                drop(registry);
                drop(retired);
                registry = lock_registry(&self.registry);
            }
            if registry.stopping || registry.launching_revoked {
                return Ok(None);
            }
            retained = registry
                .application
                .as_ref()
                .filter(|a| !a.done.load(Ordering::Acquire))
                .cloned();
        }
        let can_share_current = || {
            if replace_session {
                return None;
            }
            let active_count = registry.active().count();
            if active_count == 0 || active_count >= MAX_SHARED_SESSIONS {
                return None;
            }
            // Same-owner quick reconnect without explicit `joinshared=1` must preempt the old
            // ghost session rather than entering shared mode as a secondary (`is_primary=false`)
            // viewer while the disconnected ghost session keeps repeating/holding keys.
            if !join_shared && registry.active().all(|s| s.owner == owner) {
                return None;
            }
            let current = registry
                .active()
                .find(|s| s.is_primary)
                .or_else(|| registry.active().next())?;
            if should_block_prepared_share(prepared_display, effective_allow_prepared_share)
                || (!join_shared && launch.is_some_and(|app| app.id != current.app_id))
                || registry.active().any(|s| {
                    !s.playing.load(Ordering::Acquire) || s.stop.flag().load(Ordering::Acquire)
                })
            {
                return None;
            }
            let group = current.desktop.as_ref().and_then(Weak::upgrade)?;
            let (lease, route) = DesktopLease::share(group)?;
            Some((current.app_id, Some((lease, route, current.encoder))))
        };
        let mut preempted_app_id = None;
        let (app_id, shared_desktop) = if let Some(shared) = can_share_current() {
            shared
        } else {
            let same_owner_active = registry.active().next().is_some()
                && registry.active().all(|s| s.owner == owner)
                && retained.as_ref().is_none_or(|app| app.owner == owner);
            let same_owner_retained = registry.active().next().is_none()
                && launch.is_some()
                && retained.as_ref().is_some_and(|app| app.owner == owner);
            if same_owner_active || same_owner_retained {
                let streams = registry
                    .active()
                    .map(|s| {
                        preempted_app_id.get_or_insert(s.app_id);
                        s.stop.request();
                        s.done.clone()
                    })
                    .collect::<Vec<_>>();
                let stop_retained = if launch.is_some() {
                    retained.as_ref().inspect(|app| {
                        app.stop.store(true, Ordering::Release);
                    })
                } else {
                    None
                };
                drop(registry);
                let deadline = Instant::now() + Duration::from_secs(11);
                while streams.iter().any(|done| !done.load(Ordering::Acquire))
                    || stop_retained.is_some_and(|app| !app.done.load(Ordering::Acquire))
                {
                    if preempt_cancel.load(Ordering::Acquire) {
                        eprintln!("Session launch rejected (503): preemption wait cancelled");
                        return Ok(None);
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        eprintln!("Session launch rejected (503): preemption wait timed out");
                        return Ok(None);
                    }
                    thread::sleep(remaining.min(Duration::from_millis(10)));
                }
                registry = lock_registry(&self.registry);
                let retired = registry.prune_finished_active();
                if !retired.is_empty() {
                    drop(registry);
                    drop(retired);
                    registry = lock_registry(&self.registry);
                }
                if registry.stopping || registry.launching_revoked || registry.active().next().is_some() {
                    eprintln!(
                        "Session launch rejected (503): after preemption wait stopping={} revoked={} active={}",
                        registry.stopping,
                        registry.launching_revoked,
                        registry.active().next().is_some()
                    );
                    return Ok(None);
                }
                retained = registry
                    .application
                    .as_ref()
                    .filter(|a| !a.done.load(Ordering::Acquire))
                    .cloned();
            } else if registry.active().next().is_some() {
                eprintln!("Session launch rejected (503): another owner session is already active");
                return Ok(None);
            }
            match (launch, &retained) {
                (Some(app), None) => (app.id, None),
                (None, Some(app)) if app.owner == owner => (app.id, None),
                (None, None) if preempted_app_id.is_some() => {
                    if let Some(id) = preempted_app_id {
                        (id, None)
                    } else {
                        unreachable!()
                    }
                }
                _ => {
                    eprintln!(
                        "Session launch rejected (503): state mismatch launch={} retained_present={} preempted={}",
                        launch.is_some(),
                        retained.is_some(),
                        preempted_app_id.is_some()
                    );
                    return Ok(None);
                }
            }
        };
        let continuous = continuous_audio(q.get("continuousaudio").map(String::as_str))?;
        let requested_mode = q.get("mode").cloned();
        let (joining, route) = if let Some((lease, route, encoder)) = shared_desktop {
            // An additional receiver negotiates its own encoder mode but does
            // not change the Windows display or audio already in use.
            (Some((lease, encoder)), route)
        } else {
            let local_playback = playback_mode(
                q.get("localaudioplaymode").map(String::as_str),
                launch.is_none().then_some(registry.local_playback),
            )?;
            let display = NativeDisplay::for_launch(video, output.as_deref(), prepared_display, q);
            (None, DesktopRoute { output, display, local_playback })
        };
        let local_playback = route.local_playback;
        use sha2::{Digest, Sha256};
        let fingerprint: [u8; 32] = Sha256::digest(&key[..]).into();
        ensure!(
            !registry.used_keys.contains(&fingerprint),
            "session requires a fresh key"
        );
        let listener = registry
            .rtsp
            .as_ref()
            .context("RTSP listener closed")?
            .try_clone()?;
        let port = listener.local_addr()?.port();
        drop(registry);
        if !local_playback {
            if let Some(sinks) = &self.audio_sinks {
                if let Err(error) = crate::audio_route::require_silent_output(sinks) {
                    eprintln!("Audio: silent virtual output unavailable ({error:#}); falling back to default physical output so desktop launch is not blocked.");
                }
            }
        }
        let stop = Arc::new(SessionStop::new(self.teardown_watchdog.as_ref()));
        let launch_app = if joining.is_some() {
            None
        } else {
            launch.filter(|app| !app.desktop_only)
        };
        let new_app = launch_app.map(|_| ApplicationSession::new(app_id, owner, &stop));
        let application = new_app.as_ref().or(retained.as_ref());
        let output = route.output.clone();
        let active_output = output.clone();
        let (desktop, encoder) = if let Some((lease, encoder)) = joining {
            if let Some(mode) = &lease.0._mode {
                mode.add_viewer(&stop);
            }
            (lease, encoder)
        } else {
            let mode_lease = route.display.and_then(|display| {
                self.display_modes
                    .begin(
                        route.output.clone(),
                        video.adapter.clone(),
                        display.mode,
                        display.hdr,
                        display.preparation,
                        video.display_release,
                        application,
                        &stop,
                    )
                    .unwrap_or_else(|error| {
                        eprintln!("Display preparation skipped: {error:#}");
                        None
                    })
            });
            let desktop = DesktopLease::new(route, mode_lease);
            // Display preparation may activate a monitor before the first session probes it.
            let encoder = match crate::codec::select(video) {
                Ok(Some(encoder)) => encoder,
                Ok(None) => {
                    eprintln!(
                        "Session launch rejected (503): codec::select returned None (preferred={:?}, hevc={}, av1={})",
                        video.encoder, video.hevc, video.av1
                    );
                    return Ok(None);
                }
                Err(error) => {
                    eprintln!("Session launch rejected (503): codec::select failed: {error:?}");
                    return Ok(None);
                }
            };
            (desktop, encoder)
        };
        let mut transport = Transport::new(
            &self.media_udp, &self.control_host, local, peer, Some(self.base), encoder,
            Arc::downgrade(&stop),
        )?;
        transport.fec_percentage = self.fec_percentage;
        transport.ping_timeout = self.ping_timeout;
        transport.windows = Some(self.windows.clone());
        transport.output = output;
        transport.desktop = Some(desktop);
        transport.prepared_display = prepared_display;
        transport.capture = capture.map(str::to_owned);
        transport.capture_adapter = video.adapter.clone();
        transport.encoder_options = video.encoder_options;
        transport.input = self.input.with_client_gamepad(q.get("gamepad").map(String::as_str));
        transport.audio_route = self.audio_sinks.clone().map(|sinks| Route {
            sinks,
            local_playback,
            continuous,
            ownership: self.audio_route.clone(),
        });
        transport.requested_mode = requested_mode;
        transport.surround = q
            .get("surroundparams")
            .and_then(|value| crate::stream_budget::AudioLayout::custom(value));
        let done = Arc::new(AtomicBool::new(false));
        let playing = Arc::new(AtomicBool::new(false));
        let worker_playing = playing.clone();
        let worker_stop = stop.clone();
        let worker_done = done.clone();
        let mut registry = lock_registry(&self.registry);
        let revoked_during_launch = registry.launching_revoked;
        registry.launching = false;
        registry.launching_owner = None;
        registry.launching_revoked = false;
        reservation.active = false;
        if registry.stopping || revoked_during_launch {
            eprintln!(
                "Session launch rejected (503): stopping={} revoked_during_launch={}",
                registry.stopping, revoked_during_launch
            );
            return Ok(None);
        }
        ensure!(
            !registry.used_keys.contains(&fingerprint),
            "session requires a fresh key"
        );
        let mut ready = None;
        if let Some((app, runtime)) = launch_app.zip(new_app.as_ref()) {
            ready = Some(runtime.start(app, q, self.display_modes.on_application_exit(runtime, &app.name))?);
            registry.application = Some(runtime.clone());
        } else if let Some(app) = &retained {
            app.attach(&stop)?;
        }
        registry.local_playback = local_playback;
        registry.used_keys.insert(fingerprint);
        let is_primary = !registry.active().any(|s| s.is_primary);
        transport.input.is_primary = is_primary;
        let lease = q.get("piulinkprepared").map(|id| id.to_ascii_lowercase());
        let session_id = lease
            .clone()
            .or_else(|| q.get("sessionid").map(|id| id.to_ascii_lowercase()))
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        registry.active.push(Active {
            session_id,
            is_primary,
            lease,
            output: active_output,
            encoder,
            live: transport.live.clone(),
            app_id,
            playing,
            owner: owner.to_vec(),
            stop: stop.clone(),
            done: done.clone(),
            desktop: transport.desktop.as_ref().map(|lease| Arc::downgrade(&lease.0)),
        });
        let worker_on_session_ended = registry.on_session_ended.clone();
        let worker_post_session_gen = registry.post_session_gen.clone();
        drop(registry);
        // Cancel any pending post-session fallback timer since a new session is starting.
        worker_post_session_gen.fetch_add(1, Ordering::AcqRel);
        let (confirm, pending) = std::sync::mpsc::channel();
        let diagnostics = self.diagnostics.clone();
        let worker_registry = Arc::downgrade(&self.registry);
        let worker = thread::Builder::new()
            .name("piulink-session".into())
            .spawn(move || {
                struct WorkerCleanup {
                    registry: std::sync::Weak<Mutex<Registry>>,
                    done: Arc<AtomicBool>,
                    stop: Arc<SessionStop>,
                    on_session_ended: Option<Arc<dyn Fn() + Send + Sync>>,
                    post_session_gen: Arc<std::sync::atomic::AtomicU64>,
                }
                impl Drop for WorkerCleanup {
                    fn drop(&mut self) {
                        finish_active_session(&self.registry, &self.done);
                        self.stop.finish();
                        if let Some(hook) = self.on_session_ended.clone() {
                            let expected_gen =
                                self.post_session_gen.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
                            let gen_counter = self.post_session_gen.clone();
                            let weak_registry = self.registry.clone();
                            let _ = thread::Builder::new()
                                .name("piulink-post-session-recovery".into())
                                .spawn(move || {
                                    // 7s grace delay so a live PiuLink.Host.exe watcher runs first.
                                    const GRACE_STEPS: usize = 14;
                                    for _ in 0..GRACE_STEPS {
                                        thread::sleep(Duration::from_millis(500));
                                        if gen_counter.load(Ordering::Acquire) != expected_gen {
                                            return;
                                        }
                                    }
                                    if gen_counter.load(Ordering::Acquire) != expected_gen {
                                        return;
                                    }
                                    let idle = weak_registry.upgrade().is_some_and(|reg| {
                                        let state = reg.lock().unwrap_or_else(|e| e.into_inner());
                                        !state.stopping
                                            && !state.launching
                                            && state.active().next().is_none()
                                    });
                                    if idle {
                                        hook();
                                    }
                                });
                        }
                    }
                }
                let _cleanup = WorkerCleanup {
                    registry: worker_registry,
                    done: worker_done,
                    stop: worker_stop.clone(),
                    on_session_ended: worker_on_session_ended,
                    post_session_gen: worker_post_session_gen,
                };
                let (listener, transport) = (listener, transport);
                let started = (|| -> Result<()> {
                    if let Some(ready) = ready {
                        ready.recv().context("application launch interrupted")??;
                    }
                    ensure!(!worker_stop.flag().load(Ordering::Acquire), "session cancelled");
                    Ok(())
                })();
                if let Err(e) = started {
                    worker_stop.begin_teardown();
                    diagnostics.record(Event::SessionFailed);
                    drop(listener);
                    drop(transport);
                    let _ = confirm.send(Err(e));
                    return;
                }
                diagnostics.record(Event::SessionNegotiating);
                let _ = confirm.send(Ok(port));
                let result = transport.run(
                    listener,
                    peer,
                    &key,
                    key_id as u32,
                    &worker_stop,
                    &worker_playing,
                    &diagnostics,
                );
                if let Err(e) = result {
                    eprintln!("Session ended: {e}");
                    diagnostics.record(Event::SessionFailed);
                } else if worker_playing.load(Ordering::Acquire) {
                    diagnostics.record(Event::SessionEnded);
                } else {
                    diagnostics.record(Event::NegotiationEnded);
                }
            });
        if let Err(e) = worker {
            self.diagnostics.record(Event::SessionFailed);
            if let Some(app) = new_app {
                app.stop.store(true, Ordering::Release);
            }
            finish_active_session(&Arc::downgrade(&self.registry), &done);
            stop.finish();
            return Err(e.into());
        }
        Ok(Some(Launch(pending)))
    }
}

#[cfg(test)]
mod share_gate_tests {
    use super::*;
    use crate::engine_config::VideoSettings;

    #[test]
    fn allow_prepared_share_unblocks_shared_desktop_without_enabling_native_display_modes() {
        // Standalone (`prepared_display = false`) never blocks desktop sharing.
        assert!(!should_block_prepared_share(false, false));
        assert!(!should_block_prepared_share(false, true));
        // Managed non-shared launch (`prepared_display = true, allow_prepared_share = false`) blocks sharing.
        assert!(should_block_prepared_share(true, false));
        // Managed shared join (`prepared_display = true, allow_prepared_share = true`) permits sharing...
        assert!(!should_block_prepared_share(true, true));

        // ...while keeping `prepared_display = true` so if the primary session ended milliseconds
        // before `/launch`, fallback `NativeDisplay::for_launch` returns `None` and NEVER activates
        // orphan `DisplayModes` inside a gated/managed stream host.
        let q = Query::from([
            ("mode".into(), "1920x1080x60".into()),
            ("sops".into(), "1".into()),
        ]);
        let video = VideoSettings::read("dd_configuration_option=ensure_primary");
        assert!(
            NativeDisplay::for_launch(&video, None, true, &q).is_none(),
            "managed host must never activate NativeDisplay even on a shared-join fallback"
        );
    }
}
