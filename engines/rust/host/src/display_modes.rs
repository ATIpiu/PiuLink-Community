use crate::{
    app_lifecycle::ApplicationSession,
    display::{self, HdrLease, ModeLease, ModeRetry, TopologyLease},
    display_release::{DisplayRelease, RETRY_INTERVAL},
    engine_config::{display_preparation::Preparation, display_remap::ModeChange},
    shared_capture::CaptureFeeds,
    teardown_watchdog::SessionStop,
};
use anyhow::{ensure, Result};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct DisplayModes(Arc<Reversion>);

#[derive(Default)]
struct Reversion {
    // Lock ordering rule: never acquire `ops` while holding `state`.
    // `state` guards in-memory transitions only; `ops` serializes Win32 CCD /
    // journal I/O / `feeds.reconfigure` so callers never block on slow OS calls.
    ops: Mutex<()>,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    closed: bool,
    worker_running: bool,
    pending: Option<Pending>,
    retry: Option<PendingRetry>,
    apply: Option<PendingApply>,
}

struct PendingRetry {
    deadline: Instant,
    retry: ModeRetry,
    hdr: Option<HdrLease>,
    mode: Option<ModeLease>,
    topology: Option<TopologyLease>,
}

impl PendingRetry {
    fn from_applied(applied: Option<Applied>) -> Self {
        let (hdr, mode, topology) = applied.map_or((None, None, None), |applied| {
            (applied.hdr, applied.mode, applied.topology)
        });
        Self {
            deadline: Instant::now(),
            retry: ModeRetry::default(),
            hdr,
            mode,
            topology,
        }
    }
}

const MAX_APPLY_ATTEMPTS: u32 = 3;

#[derive(Clone, PartialEq, Eq)]
struct Target {
    output: Option<String>,
    adapter: Option<String>,
    change: Option<ModeChange>,
    hdr: Option<bool>,
    preparation: Option<Preparation>,
}

impl Target {
    fn clone_for_retry(&self) -> Self {
        self.clone()
    }
}

struct Applied {
    target: Target,
    topology: Option<TopologyLease>,
    mode: Option<ModeLease>,
    hdr: Option<HdrLease>,
}

type AppliedLease = Mutex<Option<Applied>>;

struct PendingApply {
    target: Target,
    deadline: Instant,
    attempts: u32,
    owner: ApplyOwner,
}

enum ApplyOwner {
    Viewers {
        lease: Weak<AppliedLease>,
        stops: Vec<Weak<SessionStop>>,
        capture: Option<Weak<CaptureFeeds>>,
    },
    Application {
        application: Weak<ApplicationSession>,
        release_delay: Duration,
    },
}

impl PendingApply {
    fn belongs_to(&self, lease: &Arc<AppliedLease>) -> bool {
        matches!(&self.owner, ApplyOwner::Viewers { lease: current, .. }
            if current.ptr_eq(&Arc::downgrade(lease)))
    }
}

impl ApplyOwner {
    fn permits_write(&self) -> bool {
        match self {
            Self::Viewers { lease, stops, .. } => {
                lease.strong_count() > 0 && has_live_receiver(stops)
            }
            Self::Application { application, .. } => application_accepts_apply(application),
        }
    }
}

fn has_live_receiver(stops: &[Weak<SessionStop>]) -> bool {
    stops.iter().any(|stop| {
        stop.upgrade().is_some_and(|stop| !stop.flag().load(Ordering::Acquire))
    })
}

impl State {
    fn finish_application(&mut self, application: &Weak<ApplicationSession>, now: Instant) -> bool {
        let mut changed = false;
        if let Some(pending) = &mut self.pending {
            if pending.application.as_ref().is_some_and(|owner| owner.ptr_eq(application)) {
                pending.deadline = Some(now + pending.delay);
                changed = true;
            }
        }
        if self.apply.as_ref().is_some_and(|pending| matches!(
            &pending.owner, ApplyOwner::Application { application: owner, .. } if owner.ptr_eq(application)
        )) {
            self.apply = None;
            changed = true;
        }
        changed
    }

    fn finish_apply_lease(
        &mut self,
        lease: &Arc<AppliedLease>,
        application: Option<&Weak<ApplicationSession>>,
        release: DisplayRelease,
    ) -> bool {
        let Some(pending) = self.apply.as_mut().filter(|pending| pending.belongs_to(lease))
        else {
            return false;
        };
        // Only a session that reached PLAY can leave an application-owned request.
        if !self.closed && matches!(pending.owner, ApplyOwner::Viewers { capture: Some(_), .. }) {
            if let Some(application) =
                application.filter(|app| release.wait_for_application(application_accepts_apply(app)))
            {
                pending.owner = ApplyOwner::Application {
                    application: application.clone(),
                    release_delay: release.delay,
                };
                eprintln!("Display apply retry retained for the running application");
                return true;
            }
        }
        self.apply = None;
        true
    }
}

impl Applied {
    fn still_applied(&self) -> bool {
        self.topology.as_ref().is_none_or(TopologyLease::still_applied)
            && self.mode.as_ref().is_none_or(ModeLease::still_applied)
            && self
                .target
                .hdr
                .is_none_or(|_| self.hdr.as_ref().is_some_and(HdrLease::still_applied))
    }
}

struct Pending {
    applied: Applied,
    application: Option<Weak<ApplicationSession>>,
    delay: Duration,
    deadline: Option<Instant>,
}

fn application_running(application: Option<&Weak<ApplicationSession>>) -> bool {
    application
        .and_then(Weak::upgrade)
        .is_some_and(|app| !app.done.load(Ordering::Acquire))
}

fn application_accepts_apply(application: &Weak<ApplicationSession>) -> bool {
    application.upgrade().is_some_and(|app| {
        !app.stop.load(Ordering::Acquire) && !app.done.load(Ordering::Acquire)
    })
}

impl Pending {
    fn remaining(&mut self, now: Instant) -> Duration {
        if let Some(deadline) = self.deadline {
            return deadline.saturating_duration_since(now);
        }
        if application_running(self.application.as_ref()) {
            return Duration::from_millis(50);
        }
        eprintln!(
            "Display mode restoration scheduled in {} ms",
            self.delay.as_millis()
        );
        self.deadline = Some(now + self.delay);
        self.delay
    }
}

pub struct StreamDisplayMode {
    reversion: Arc<Reversion>,
    applied: Arc<AppliedLease>,
    application: Option<Weak<ApplicationSession>>,
    release: DisplayRelease,
    first_frame: AtomicBool,
}

impl StreamDisplayMode {
    pub(crate) fn add_viewer(&self, stop: &Arc<SessionStop>) {
        let mut state = self.reversion.state.lock().unwrap();
        if let Some(PendingApply { owner: ApplyOwner::Viewers { stops, .. }, .. }) =
            state.apply.as_mut().filter(|pending| pending.belongs_to(&self.applied))
        {
            stops.push(Arc::downgrade(stop));
        }
    }

    pub(crate) fn bind_capture(&self, feeds: &Arc<CaptureFeeds>) {
        let mut state = self.reversion.state.lock().unwrap();
        if let Some(PendingApply { owner: ApplyOwner::Viewers { capture, .. }, .. }) =
            state.apply.as_mut().filter(|pending| pending.belongs_to(&self.applied))
        {
            *capture = Some(Arc::downgrade(feeds));
        }
    }

    pub(crate) fn first_frame_sent(&self) {
        self.first_frame.store(true, Ordering::Release);
    }
}

impl DisplayModes {
    pub(crate) fn on_application_exit(
        &self,
        session: &Arc<ApplicationSession>,
        launched_name: &str,
    ) -> impl FnOnce() + Send + 'static {
        // The original retains the launched entry even if apps.json is edited before exit.
        let revert = crate::display_release::reverts_at_app_exit(session.id, launched_name);
        let owner = Arc::downgrade(session);
        let coordinator = Arc::downgrade(&self.0);
        move || {
            if revert {
                if let Some(coordinator) = coordinator.upgrade() {
                    let mut state = coordinator.state.lock().unwrap();
                    if state.finish_application(&owner, Instant::now()) {
                        coordinator.changed.notify_one();
                    }
                }
            }
        }
    }

    pub fn recover_on_start(&self) {
        let _ops = self.0.ops.lock().unwrap();
        if let Err(error) = recover_pending() {
            eprintln!("Display restoration pending on start: {error:#}");
            let mut state = self.0.state.lock().unwrap();
            let mut retry = PendingRetry::from_applied(None);
            retry.deadline = Instant::now() + RETRY_INTERVAL;
            state.retry = Some(retry);
            self.0.start_worker(&mut state);
        }
    }

    pub fn begin(
        &self,
        output: Option<String>,
        adapter: Option<String>,
        change: Option<ModeChange>,
        hdr: Option<bool>,
        preparation: Option<Preparation>,
        release: DisplayRelease,
        application: Option<&Arc<ApplicationSession>>,
        stop: &Arc<SessionStop>,
    ) -> Result<Option<StreamDisplayMode>> {
        let _ops = self.0.ops.lock().unwrap();
        let application = application.map(Arc::downgrade);
        let (pending, is_empty_target) = {
            let mut state = self.0.state.lock().unwrap();
            ensure!(!state.closed, "display mode coordinator is closed");
            state.apply = None;
            let pending = state.pending.take();
            self.0.changed.notify_one();
            (pending, change.is_none() && hdr.is_none() && preparation.is_none())
        };
        if is_empty_target {
            if let Some(pending) = pending {
                self.0.restore_locked(Some(pending.applied));
            }
            return Ok(None);
        }
        let target = Target {
            output,
            adapter,
            change,
            hdr,
            preparation,
        };
        let mut pending = pending;
        let matching = |pending: &mut Pending| {
            let same_app = match (pending.application.as_ref(), application.as_ref()) {
                (None, None) => true,
                (Some(previous), Some(current)) => previous.ptr_eq(current),
                _ => false,
            };
            same_app
                && pending.applied.target == target
                && !pending.remaining(Instant::now()).is_zero()
                && pending.applied.still_applied()
        };
        let reused = pending.as_mut().is_some_and(matching);
        let applied = if reused {
            Arc::new(Mutex::new(Some(pending.unwrap().applied)))
        } else {
            // Complete the previous restoration before taking a new baseline.
            if let Some(pending) = pending {
                self.0.restore_locked(Some(pending.applied));
            }
            {
                let state = self.0.state.lock().unwrap();
                if state.retry.is_some() {
                    eprintln!("Display preparation deferred: a previous display restoration is still pending");
                    anyhow::bail!("a previous display restoration is pending");
                }
            }
            if let Err(error) = display::validate_current_database() {
                eprintln!(
                    "Display apply retry scheduled in {} ms: {error:#}",
                    RETRY_INTERVAL.as_millis()
                );
                let lease = Arc::new(Mutex::new(None));
                let mut state = self.0.state.lock().unwrap();
                state.apply = Some(PendingApply {
                    target,
                    deadline: Instant::now() + RETRY_INTERVAL,
                    attempts: 0,
                    owner: ApplyOwner::Viewers {
                        lease: Arc::downgrade(&lease),
                        stops: vec![Arc::downgrade(stop)],
                        capture: None,
                    },
                });
                self.0.start_worker(&mut state);
                lease
            } else {
                let Some(applied) = self.0.apply_locked(target)? else {
                    return Ok(None);
                };
                Arc::new(Mutex::new(Some(applied)))
            }
        };
        Ok(Some(StreamDisplayMode {
            reversion: self.0.clone(),
            applied,
            application,
            release,
            first_frame: AtomicBool::new(reused),
        }))
    }

    pub fn close(&self) {
        let _ops = self.0.ops.lock().unwrap();
        let (pending, retry) = {
            let mut state = self.0.state.lock().unwrap();
            state.closed = true;
            state.apply = None;
            let pending = state.pending.take();
            let retry = state.retry.take();
            self.0.changed.notify_one();
            (pending, retry)
        };
        if let Some(pending) = pending {
            restore_once(pending.applied);
        }
        if let Some(mut retry) = retry {
            let _ = Reversion::attempt(&mut retry);
        }
    }
}

impl Drop for DisplayModes {
    fn drop(&mut self) {
        self.close();
    }
}

impl Drop for StreamDisplayMode {
    fn drop(&mut self) {
        let (closed, applied, hold) = {
            let mut state = self.reversion.state.lock().unwrap();
            if state.finish_apply_lease(&self.applied, self.application.as_ref(), self.release) {
                self.reversion.changed.notify_one();
            }
            let Some(applied) = self.applied.lock().unwrap().take() else {
                return;
            };
            let hold = self
                .release
                .wait_for_application(application_running(self.application.as_ref()));
            if state.closed {
                (true, Some(applied), hold)
            } else {
                let unplayed_display = !self.first_frame.load(Ordering::Acquire);
                if unplayed_display || (!hold && self.release.delay.is_zero()) {
                    (false, Some(applied), hold)
                } else {
                    if hold {
                        eprintln!("Display mode retained for the running application");
                    } else {
                        eprintln!(
                            "Display mode restoration scheduled in {} ms",
                            self.release.delay.as_millis(),
                        );
                    }
                    state.pending = Some(Pending {
                        applied,
                        application: self.application.take(),
                        delay: self.release.delay,
                        deadline: (!hold).then(|| Instant::now() + self.release.delay),
                    });
                    self.reversion.start_worker(&mut state);
                    return;
                }
            }
        };
        let _ = hold;
        if let Some(applied) = applied {
            let _ops = self.reversion.ops.lock().unwrap();
            if closed {
                restore_once(applied);
            } else {
                self.reversion.restore_locked(Some(applied));
            }
        }
    }
}

pub(crate) fn recover_pending() -> Result<()> {
    HdrLease::recover_pending()?;
    ModeLease::recover_pending()?;
    TopologyLease::recover_pending()
}

fn restore_once(applied: Applied) {
    let mut retry = PendingRetry::from_applied(Some(applied));
    if let Err(error) = Reversion::attempt(&mut retry) {
        eprintln!("Display restoration failed: {error:#}");
    }
}

impl Reversion {
    fn apply_locked(self: &Arc<Self>, target: Target) -> Result<Option<Applied>> {
        let topology = match target.preparation {
            Some(choice) => TopologyLease::apply(choice, target.output.as_deref()),
            None => Ok(None),
        };
        let topology = topology?;
        let mut applied = Applied { target, topology, mode: None, hdr: None };
        let target = &applied.target;
        let primary = target.preparation == Some(Preparation::Primary);
        let mode = if target.change.is_some() || primary {
            ModeLease::apply(
                target.output.as_deref(), target.adapter.as_deref(), target.change, primary,
            )
        } else {
            Ok(None)
        };
        applied.mode = match mode {
            Ok(mode) => mode,
            Err(error) => {
                self.restore_locked(Some(applied));
                return Err(error);
            }
        };
        let hdr = match applied.target.hdr {
            Some(desired) => display::hdr_targets(applied.target.output.as_deref())
                .and_then(|targets| HdrLease::apply(targets, desired)),
            None => Ok(None),
        };
        match hdr {
            Ok(hdr) => applied.hdr = hdr,
            Err(error) => {
                self.restore_locked(Some(applied));
                return Err(error);
            }
        }
        Ok((applied.topology.is_some() || applied.mode.is_some() || applied.hdr.is_some()).then_some(applied))
    }

    fn retry_apply_locked(self: &Arc<Self>, mut pending: PendingApply) {
        if !pending.owner.permits_write() {
            return;
        }
        if let Err(error) = display::validate_current_database() {
            pending.attempts += 1;
            if pending.attempts < MAX_APPLY_ATTEMPTS {
                eprintln!(
                    "Display apply still unavailable (attempt {}/{MAX_APPLY_ATTEMPTS}): {error:#}",
                    pending.attempts
                );
                pending.deadline = Instant::now() + RETRY_INTERVAL;
                let mut state = self.state.lock().unwrap();
                if state.apply.is_none() && !state.closed {
                    state.apply = Some(pending);
                }
            } else {
                eprintln!("Display apply retry exhausted after {MAX_APPLY_ATTEMPTS} attempts: {error:#}");
            }
            return;
        }
        let PendingApply { target, owner, attempts, .. } = pending;
        let apply = || {
            if !owner.permits_write() {
                return (Ok(None), false);
            }
            let result = self.apply_locked(target.clone_for_retry());
            // A failed transaction may briefly have changed Windows before rollback.
            let changed = !matches!(&result, Ok(None));
            (result, changed)
        };
        let result = match &owner {
            ApplyOwner::Viewers { capture: Some(capture), .. } => {
                let Some(feeds) = capture.upgrade() else { return };
                feeds.reconfigure(apply)
            }
            _ => apply().0,
        };
        match result {
            Ok(Some(applied)) => match owner {
                ApplyOwner::Viewers { lease, capture, .. } => {
                    if let Some(lease) = lease.upgrade() {
                        *lease.lock().unwrap() = Some(applied);
                        if capture.is_some() {
                            eprintln!("Display apply retry completed during capture");
                        } else {
                            eprintln!("Display apply retry completed before capture binding");
                        }
                    } else {
                        self.restore_locked(Some(applied));
                    }
                }
                ApplyOwner::Application { application, release_delay } => {
                    let mut state = self.state.lock().unwrap();
                    if !state.closed {
                        state.pending = Some(Pending {
                            applied,
                            application: Some(application),
                            delay: release_delay,
                            deadline: None,
                        });
                    } else {
                        drop(state);
                        restore_once(applied);
                    }
                    eprintln!("Display apply retry completed for the retained application");
                }
            },
            Ok(None) => {}
            Err(error) => {
                let next_attempts = attempts + 1;
                if next_attempts < MAX_APPLY_ATTEMPTS && owner.permits_write() {
                    eprintln!(
                        "Display apply retry failed (attempt {next_attempts}/{MAX_APPLY_ATTEMPTS}), rescheduling: {error:#}"
                    );
                    let mut state = self.state.lock().unwrap();
                    if state.apply.is_none() && !state.closed {
                        state.apply = Some(PendingApply {
                            target,
                            deadline: Instant::now() + RETRY_INTERVAL,
                            attempts: next_attempts,
                            owner,
                        });
                    }
                } else {
                    eprintln!("Display apply retry failed after {next_attempts} attempts: {error:#}");
                }
            }
        }
    }

    fn start_worker(self: &Arc<Self>, state: &mut State) {
        if !state.worker_running {
            let reversion = self.clone();
            match thread::Builder::new()
                .name("piulink-display-reversion".into())
                .spawn(move || reversion.run())
            {
                Ok(_) => state.worker_running = true,
                Err(error) => {
                    eprintln!("Display timer was unavailable: {error}");
                    if let Some(pending) = state.pending.take() {
                        restore_once(pending.applied);
                    }
                    state.retry = None;
                    state.apply = None;
                }
            }
        }
        self.changed.notify_one();
    }

    fn attempt(pending: &mut PendingRetry) -> Result<bool> {
        if let Some(hdr) = pending.hdr.as_ref() {
            hdr.restore()?;
            pending.hdr = None;
        }
        if pending.mode.is_some() {
            if !pending.retry.attempt(&mut pending.mode)? {
                return Ok(false);
            }
        }
        if let Some(topology) = pending.topology.as_mut() {
            topology.restore()?;
            pending.topology = None;
        }
        Ok(true)
    }

    fn restore_locked(self: &Arc<Self>, applied: Option<Applied>) {
        let mut retry = PendingRetry::from_applied(applied);
        match Self::attempt(&mut retry) {
            Ok(true) => {}
            Ok(false) => {
                retry.deadline = Instant::now() + RETRY_INTERVAL;
                let mut state = self.state.lock().unwrap();
                state.retry = Some(retry);
                self.start_worker(&mut state);
            }
            Err(error) => {
                eprintln!("Display restoration pending: {error:#}");
                retry.deadline = Instant::now() + RETRY_INTERVAL;
                let mut state = self.state.lock().unwrap();
                state.retry = Some(retry);
                self.start_worker(&mut state);
            }
        }
    }

    fn run(self: Arc<Self>) {
        loop {
            enum Work {
                Restore(Applied),
                Retry(PendingRetry),
                Apply(PendingApply),
                Exit,
            }
            let work = {
                let mut state = self.state.lock().unwrap();
                loop {
                    let now = Instant::now();
                    let remaining = if let Some(pending) = state.pending.as_mut() {
                        pending.remaining(now)
                    } else if let Some(retry) = state.retry.as_ref() {
                        retry.deadline.saturating_duration_since(now)
                    } else if let Some(pending) = state.apply.as_ref() {
                        pending.deadline.saturating_duration_since(now)
                    } else {
                        state.worker_running = false;
                        break Work::Exit;
                    };
                    if remaining.is_zero() {
                        if let Some(pending) = state.pending.take() {
                            break Work::Restore(pending.applied);
                        } else if let Some(retry) = state.retry.take() {
                            break Work::Retry(retry);
                        } else if let Some(pending) = state.apply.take() {
                            break Work::Apply(pending);
                        }
                    } else {
                        state = self.changed.wait_timeout(state, remaining).unwrap().0;
                    }
                }
            };
            match work {
                Work::Exit => break,
                Work::Restore(applied) => {
                    let _ops = self.ops.lock().unwrap();
                    self.restore_locked(Some(applied));
                }
                Work::Retry(mut retry) => {
                    let _ops = self.ops.lock().unwrap();
                    let pending_result = if retry.hdr.is_none()
                        && retry.mode.is_none()
                        && retry.topology.is_none()
                    {
                        recover_pending().map(|()| true)
                    } else {
                        Self::attempt(&mut retry)
                    };
                    match pending_result {
                        Ok(true) => {}
                        Ok(false) => {
                            retry.deadline = Instant::now() + RETRY_INTERVAL;
                            let mut state = self.state.lock().unwrap();
                            if !state.closed {
                                state.retry = Some(retry);
                            }
                        }
                        Err(error) => {
                            eprintln!("Display restoration pending: {error:#}");
                            retry.deadline = Instant::now() + RETRY_INTERVAL;
                            let mut state = self.state.lock().unwrap();
                            if !state.closed {
                                state.retry = Some(retry);
                            }
                        }
                    }
                }
                Work::Apply(pending) => {
                    let _ops = self.ops.lock().unwrap();
                    self.retry_apply_locked(pending);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_exit_only_reschedules_the_departing_owners_pending_desktop() {
        let stop = Arc::new(SessionStop::default());
        let application = ApplicationSession::new(7, b"owner", &stop);
        let other = ApplicationSession::new(7, b"owner", &stop);
        let owner = Arc::downgrade(&application);
        let other = Arc::downgrade(&other);
        let target = || Target { output: None, adapter: None, change: None, hdr: None, preparation: None };
        let now = Instant::now();
        let delay = Duration::from_millis(3200);
        let mut state = State {
            pending: Some(Pending {
                applied: Applied { target: target(), topology: None, mode: None, hdr: None },
                application: Some(owner.clone()), delay, deadline: None,
            }),
            apply: Some(PendingApply {
                target: target(), deadline: now, attempts: 0,
                owner: ApplyOwner::Application { application: owner.clone(), release_delay: delay },
            }),
            ..Default::default()
        };
        assert!(!state.finish_application(&other, now));
        assert_eq!(state.pending.as_ref().unwrap().deadline, None);
        assert!(state.apply.is_some());
        assert!(state.finish_application(&owner, now));
        assert_eq!(state.pending.as_ref().unwrap().deadline, Some(now + delay));
        assert!(state.apply.is_none());
        // A running disconnect timer is scheduled again from actual application exit.
        let later = now + Duration::from_millis(150);
        assert!(state.finish_application(&owner, later));
        assert_eq!(state.pending.as_ref().unwrap().deadline, Some(later + delay));
        state.pending.take();
        assert!(!state.finish_application(&owner, later));
    }

    #[test]
    fn an_expired_viewer_cannot_cancel_the_replacement_display_retry() {
        let old = Arc::new(Mutex::new(None));
        let current = Arc::new(Mutex::new(None));
        let stop = Arc::new(SessionStop::new(None));
        let mut state = State {
            apply: Some(PendingApply {
                target: Target { output: None, adapter: None, change: None, hdr: Some(true), preparation: None },
                deadline: Instant::now(),
                attempts: 0,
                owner: ApplyOwner::Viewers {
                    lease: Arc::downgrade(&current),
                    stops: vec![Arc::downgrade(&stop)],
                    capture: None,
                },
            }),
            ..State::default()
        };
        assert!(!state.finish_apply_lease(&old, None, DisplayRelease::default()));
        assert!(state.apply.is_some());
        assert!(state.finish_apply_lease(&current, None, DisplayRelease::default()));
        assert!(state.apply.is_none());
    }

    #[test]
    fn late_apply_transfers_only_from_play_to_a_retained_application() {
        let lease = Arc::new(Mutex::new(None));
        let stop = Arc::new(SessionStop::new(None));
        let capture = Arc::new(CaptureFeeds::default());
        let application = ApplicationSession::new(1, &[0], &stop);
        let app = Arc::downgrade(&application);
        let deadline = Instant::now() + RETRY_INTERVAL;
        let new_state = |capture| State {
            apply: Some(PendingApply {
                target: Target { output: None, adapter: None, change: None, hdr: Some(true), preparation: None },
                deadline,
                attempts: 0,
                owner: ApplyOwner::Viewers {
                    lease: Arc::downgrade(&lease),
                    stops: vec![Arc::downgrade(&stop)],
                    capture,
                },
            }),
            ..State::default()
        };
        let mut retained = new_state(Some(Arc::downgrade(&capture)));
        let mut disconnected = new_state(Some(Arc::downgrade(&capture)));
        let mut unplayed = new_state(None);
        let default_release = DisplayRelease::default();
        stop.request();
        assert!(retained.finish_apply_lease(&lease, Some(&app), default_release));
        let replacement = retained.apply.unwrap();
        assert!(matches!(&replacement.owner, ApplyOwner::Application { .. }));
        assert_eq!(replacement.deadline, deadline);
        assert!(replacement.owner.permits_write());
        application.stop.store(true, Ordering::Release);
        assert!(!replacement.owner.permits_write());
        application.stop.store(false, Ordering::Release);
        assert!(disconnected.finish_apply_lease(&lease, Some(&app), DisplayRelease::read(None, Some("true"))));
        assert!(disconnected.apply.is_none());
        assert!(unplayed.finish_apply_lease(&lease, Some(&app), default_release));
        assert!(unplayed.apply.is_none());
    }

    #[test]
    fn a_second_viewer_keeps_the_desktop_request_alive() {
        let first = Arc::new(SessionStop::new(None));
        let second = Arc::new(SessionStop::new(None));
        let stops = [Arc::downgrade(&first), Arc::downgrade(&second)];
        first.request();
        assert!(has_live_receiver(&stops));
        second.request();
        assert!(!has_live_receiver(&stops));
    }
}
