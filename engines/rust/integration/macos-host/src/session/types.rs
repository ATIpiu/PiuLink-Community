use crate::{
    applications::Application,
    device_access::Channel,
    display_modes::{self, DesktopChange},
};
use serde::Serialize;
use std::{
    collections::HashSet,
    net::IpAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use uuid::Uuid;

use super::mode::Mode;

pub(super) const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
pub(super) const CAPTURE_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const DISPLAY_SWITCH_TIMEOUT: Duration = Duration::from_secs(4);
pub(super) const DESKTOP_MODE_TIMEOUT: Duration = Duration::from_millis(1800);
pub(super) const VIDEO_FEC_PERCENTAGE: u32 = 20;
pub(super) const MIN_VIDEO_KBPS: i64 = 100;
pub(super) const MAX_VIDEO_KBPS: i64 = 70_000;
pub(super) const RETAINED_SESSION_GRACE: Duration = Duration::from_secs(12);
pub(crate) const HEADLESS_DISPLAY: u32 = 314159265;

#[derive(Default)]
pub(super) struct Registry {
    pub(super) active: Option<Active>,
    pub(super) last_launch: Option<RetainedLaunch>,
    pub(super) guardian_enabled: bool,
    pub(super) guardian_observation: Option<(Uuid, Instant)>,
    pub(super) used_keys: HashSet<[u8; 32]>,
    pub(super) stopping: bool,
    pub(super) canceling: bool,
}

pub(super) struct RetainedLaunch {
    pub(super) id: Uuid,
    pub(super) owner: Vec<u8>,
    pub(super) application: i32,
    pub(super) resumable: Arc<AtomicBool>,
}

pub(crate) enum LaunchApplication {
    Open(Application),
    Resume(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Preparation {
    pub request: Uuid,
    pub channel: Channel,
    pub display: u32,
}

pub(super) struct Active {
    pub(super) id: Uuid,
    pub(super) owner: Vec<u8>,
    pub(super) address: IpAddr,
    pub(super) application: i32,
    pub(super) preparation: Option<Preparation>,
    pub(super) capture_state: Arc<Mutex<CaptureState>>,
    pub(super) switches: mpsc::SyncSender<SwitchRequest>,
    pub(super) switching: Arc<AtomicBool>,
    pub(super) stop: Arc<AtomicBool>,
    pub(super) worker: JoinHandle<()>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SessionInfo {
    pub(crate) id: String,
    pub(super) address: String,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: u32,
    pub(crate) display_id: Option<u32>,
    pub(super) phase: &'static str,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SessionDisplay {
    pub display: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

pub(super) struct CaptureState {
    pub(super) output: SessionDisplay,
    pub(super) streaming: bool,
    pub(super) negotiated_codec: Option<crate::video::Codec>,
}

impl CaptureState {
    pub(super) fn new(output: SessionDisplay) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            output,
            streaming: false,
            negotiated_codec: None,
        }))
    }
}

pub(super) enum CaptureChange {
    Display(u32),
    StreamMode(SessionDisplay),
    InPlaceResize(SessionDisplay),
    DesktopMode {
        change: DesktopChange,
        width: u32,
        height: u32,
        fps: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DisplaySwitchError {
    OutputsChanged,
    OutputUnavailable,
    Busy,
    InvalidMode,
    DesktopMode(display_modes::Error),
}

impl DisplaySwitchError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::OutputsChanged => "outputs_changed",
            Self::OutputUnavailable => "output_unavailable",
            Self::Busy => "display_switching",
            Self::InvalidMode => "unsupported_stream_mode",
            Self::DesktopMode(display_modes::Error::OutputsChanged) => "outputs_changed",
            Self::DesktopMode(display_modes::Error::OutputProtected) => "output_protected",
            Self::DesktopMode(display_modes::Error::Unavailable) => "display_mode_unavailable",
            Self::DesktopMode(display_modes::Error::RestorePending) => "output_restore_pending",
        }
    }
}

pub(super) type DisplayResult = Result<SessionDisplay, DisplaySwitchError>;

pub(crate) enum DisplayUpdate {
    Immediate(SessionDisplay),
    Pending(mpsc::Receiver<DisplayResult>, Duration),
}

impl DisplayUpdate {
    pub(crate) fn wait(self) -> DisplayResult {
        match self {
            Self::Immediate(display) => Ok(display),
            Self::Pending(reply, timeout) => reply
                .recv_timeout(timeout)
                .unwrap_or(Err(DisplaySwitchError::OutputUnavailable)),
        }
    }
}

#[derive(Debug)]
pub(super) struct SwitchReservation(pub(super) Arc<AtomicBool>);

impl Drop for SwitchReservation {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Debug)]
pub(super) struct SwitchRequest {
    pub(super) target: SessionDisplay,
    pub(super) desktop: Option<DesktopChange>,
    pub(super) in_place: bool,
    pub(super) deadline: Instant,
    pub(super) reply: mpsc::SyncSender<DisplayResult>,
    pub(super) reservation: SwitchReservation,
}

impl SwitchRequest {
    pub(super) fn finish(self, result: DisplayResult) {
        let Self {
            reply, reservation, ..
        } = self;
        drop(reservation);
        let _ = reply.send(result);
    }
}

pub(crate) struct StoppingSession(pub(super) Option<Active>);

impl StoppingSession {
    pub(crate) fn join(mut self) {
        if let Some(active) = self.0.take() {
            active.stop();
        }
    }
}

impl Drop for StoppingSession {
    fn drop(&mut self) {
        if let Some(active) = self.0.take() {
            active.stop();
        }
    }
}

impl Active {
    pub(super) fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.worker.join();
    }

    pub(super) fn capture_update(
        &self,
        change: Option<CaptureChange>,
        display_active: impl Fn(u32) -> bool,
    ) -> Option<Result<DisplayUpdate, DisplaySwitchError>> {
        let capture = self.capture_state.lock().unwrap();
        if !capture.streaming || self.stop.load(Ordering::Acquire) {
            return None;
        }
        let current = capture.output;
        let (target, desktop, in_place) = match change {
            None => return Some(Ok(DisplayUpdate::Immediate(current))),
            Some(CaptureChange::Display(display)) => {
                (SessionDisplay { display, ..current }, None, false)
            }
            Some(CaptureChange::StreamMode(target)) => {
                if target.display != current.display {
                    return Some(Err(DisplaySwitchError::OutputsChanged));
                }
                (target, None, false)
            }
            Some(CaptureChange::InPlaceResize(target)) => {
                if target.display != current.display {
                    return Some(Err(DisplaySwitchError::OutputsChanged));
                }
                (target, None, true)
            }
            Some(CaptureChange::DesktopMode {
                change,
                width,
                height,
                fps,
            }) => {
                if change.display != current.display {
                    return Some(Err(DisplaySwitchError::OutputsChanged));
                }
                let target = SessionDisplay {
                    width,
                    height,
                    fps: fps.unwrap_or(current.fps),
                    ..current
                };
                (target, change.changes_display().then_some(change), false)
            }
        };
        if !Mode::from(target).supported() {
            return Some(Err(DisplaySwitchError::InvalidMode));
        }
        if self.switching.load(Ordering::Acquire) {
            return Some(Err(DisplaySwitchError::Busy));
        }
        if !display_active(target.display) {
            return Some(Err(DisplaySwitchError::OutputsChanged));
        }
        if target == current && desktop.is_none() {
            return Some(Ok(DisplayUpdate::Immediate(current)));
        }
        if self
            .switching
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Some(Err(DisplaySwitchError::Busy));
        }
        let (send, reply) = mpsc::sync_channel(1);
        let timeout = DISPLAY_SWITCH_TIMEOUT
            + Duration::from_millis(500)
            + if desktop.is_some() {
                DESKTOP_MODE_TIMEOUT + Duration::from_millis(600)
            } else {
                Duration::ZERO
            };
        let request = SwitchRequest {
            target,
            desktop,
            in_place,
            deadline: Instant::now() + DISPLAY_SWITCH_TIMEOUT,
            reply: send,
            reservation: SwitchReservation(self.switching.clone()),
        };
        Some(
            self.switches
                .try_send(request)
                .map(|()| DisplayUpdate::Pending(reply, timeout))
                .map_err(|_| DisplaySwitchError::OutputUnavailable),
        )
    }
}

impl Registry {
    pub(super) fn retained_session_id(&self) -> Option<Uuid> {
        self.last_launch
            .as_ref()
            .filter(|launch| {
                !self.stopping && self.active.is_none() && launch.resumable.load(Ordering::Acquire)
            })
            .map(|launch| launch.id)
    }

    pub(super) fn reap(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.worker.is_finished())
        {
            if let Some(active) = self.active.take() {
                let _ = active.worker.join();
            }
        }
    }
}
