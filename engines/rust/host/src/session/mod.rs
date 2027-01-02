mod desktop;
mod launch;
mod lifecycle;
mod platform;
pub(crate) mod rtsp;
mod transport;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
#[path = "../../tests/live-capture/switch_fixture.rs"]
mod live_capture_fixture;

#[allow(unused_imports)]
pub(crate) use desktop::{DesktopCaptureChange, DesktopLease};
pub(crate) use platform::NvidiaProfiles;

use self::{
    desktop::SharedDesktop,
    lifecycle::finish_active_session,
    platform::WindowsSessionSettings,
};
#[cfg(all(test, windows))]
use self::transport::Transport;

#[allow(unused_imports)]
use crate::{
    app_catalog::Application, app_lifecycle::ApplicationSession, encoder_policy::Selection, media,
    rtsp_record, rtsp_request, Query,
};
#[allow(unused_imports)]
use crate::{
    audio_route::{AudioRouteCoordinator, Route},
    diagnostics::{Diagnostics, Event},
    display_modes::{DisplayModes, StreamDisplayMode},
    engine_config::{display_preparation::Preparation, display_remap::ModeChange, AudioSinks, VideoSettings},
    listener::{Bind, HostAddress},
    teardown_watchdog::{SessionStop, Watchdog},
};
#[allow(unused_imports)]
use anyhow::{anyhow, ensure, Context, Result};
#[allow(unused_imports)]
use rand::{rngs::OsRng, RngCore};
#[allow(unused_imports)]
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};
#[allow(unused_imports)]
use zeroize::Zeroizing;

pub const MAX_SHARED_SESSIONS: usize = 4;

struct Active {
    session_id: String,
    is_primary: bool,
    lease: Option<String>,
    output: Option<String>,
    encoder: Selection,
    live: Arc<media::LiveCapture>,
    app_id: i32,
    playing: Arc<AtomicBool>,
    owner: Vec<u8>,
    stop: Arc<SessionStop>,
    done: Arc<AtomicBool>,
    desktop: Option<Weak<SharedDesktop>>,
}

pub struct Sessions {
    registry: Arc<Mutex<Registry>>,
    diagnostics: Arc<Diagnostics>,
    media_udp: crate::media_udp::MediaUdp,
    control_host: crate::control_transport::ControlHost,
    base: u16,
    audio_sinks: Option<AudioSinks>,
    audio_route: Arc<AudioRouteCoordinator>,
    display_modes: DisplayModes,
    fec_percentage: u32,
    ping_timeout: Duration,
    input: crate::input::Settings,
    windows: Arc<WindowsSessionSettings>,
    teardown_watchdog: Option<Watchdog>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CancelOutcome {
    Finished,
    StillStopping,
    NotOwner,
}
pub struct Launch(std::sync::mpsc::Receiver<Result<u16>>);
impl Launch {
    pub fn wait(self) -> Result<u16> {
        self.0.recv().context("session startup interrupted")?
    }
}

#[derive(Default)]
struct Registry {
    stopping: bool,
    launching: bool,
    launching_owner: Option<Vec<u8>>,
    launching_revoked: bool,
    launching_cancel: Arc<AtomicBool>,
    rtsp: Option<TcpListener>,
    active: Vec<Active>,
    application: Option<Arc<ApplicationSession>>,
    local_playback: bool,
    used_keys: std::collections::HashSet<[u8; 32]>,
    on_session_ended: Option<Arc<dyn Fn() + Send + Sync>>,
    post_session_gen: Arc<AtomicU64>,
}

impl Registry {
    fn prune_finished_active(&mut self) -> Vec<Active> {
        let mut removed = Vec::new();
        let mut removed_primary = false;
        let mut index = 0;
        while index < self.active.len() {
            if self.active[index].done.load(Ordering::Acquire) {
                let item = self.active.remove(index);
                if item.is_primary {
                    removed_primary = true;
                }
                removed.push(item);
            } else {
                index += 1;
            }
        }
        if removed_primary && !self.active.iter().any(|s| s.is_primary) {
            if let Some(first) = self.active.first_mut() {
                first.is_primary = true;
            }
        }
        removed
    }

    fn active(&self) -> impl Iterator<Item = &Active> {
        self.active.iter().filter(|session| !session.done.load(Ordering::Acquire))
    }
}

impl Sessions {
    pub fn new(
        bind: Bind,
        base: u16,
        audio_sinks: Option<AudioSinks>,
        fec_percentage: u32,
        ping_timeout: Duration,
        input: crate::input::Settings,
        diagnostics: Diagnostics,
    ) -> Result<Self> {
        let rtsp = bind.tcp(base.checked_add(21).context("invalid RTSP port")?)?;
        Ok(Self {
            registry: Arc::new(Mutex::new(Registry {
                rtsp: Some(rtsp),
                ..Registry::default()
            })),
            diagnostics: Arc::new(diagnostics),
            media_udp: crate::media_udp::MediaUdp::default(),
            control_host: crate::control_transport::ControlHost::default(),
            base,
            audio_sinks,
            audio_route: Arc::default(),
            display_modes: DisplayModes::default(),
            fec_percentage,
            ping_timeout,
            input,
            windows: Arc::default(),
            teardown_watchdog: None,
        })
    }

    pub(crate) fn set_on_session_ended(&mut self, hook: Arc<dyn Fn() + Send + Sync>) {
        self.registry
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_session_ended = Some(hook);
    }

    pub(crate) fn enable_teardown_watchdog(&mut self) -> io::Result<()> {
        self.teardown_watchdog = Some(Watchdog::start()?);
        Ok(())
    }

    pub(crate) fn configure_nvidia(&mut self, high_power: bool, global_dxgi: bool) {
        self.windows = Arc::new(WindowsSessionSettings {
            nvidia: Some(NvidiaProfiles::start(high_power, global_dxgi)),
            ..WindowsSessionSettings::default()
        });
    }

    pub(crate) fn recover_display_on_start(&self) {
        self.display_modes.recover_on_start();
    }

    pub(crate) fn restore_nvidia(&self) -> Result<()> {
        self.windows.nvidia.as_ref().map_or(Ok(()), NvidiaProfiles::restore)
    }

    pub fn diagnostics(&self) -> &Diagnostics {
        &self.diagnostics
    }

    pub fn status(&self) -> (Option<i32>, usize) {
        let (app_id, playing, _) = self.status_snapshot(false);
        (app_id, playing)
    }

    pub(crate) fn status_snapshot(&self, include_peers: bool) -> (Option<i32>, usize, Vec<String>) {
        use sha2::{Digest, Sha256};
        let mut registry = self.registry.lock().unwrap();
        let retired = registry.prune_finished_active();
        let app_id = registry.active().next().map(|s| s.app_id).or_else(|| {
            registry
                .application
                .as_ref()
                .filter(|a| !a.done.load(Ordering::Acquire))
                .map(|a| a.id)
        });
        let mut peers = Vec::new();
        let mut playing = 0;
        for session in registry.active().filter(|s| s.playing.load(Ordering::Acquire)) {
            playing += 1;
            if include_peers {
                peers.push(format!("{:X}", Sha256::digest(&session.owner)));
            }
        }
        drop(registry);
        drop(retired);
        (app_id, playing, peers)
    }
    pub fn active_encoder(&self) -> Option<Selection> {
        self.registry.lock().unwrap().active().next().map(|s| s.encoder)
    }
}
