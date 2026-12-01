use crate::{
    app_lifecycle::ApplicationSession,
    display::{self, HdrLease, ModeLease, ModeRetry},
    display_release::{DisplayRelease, RETRY_INTERVAL},
    engine_config::display_remap::ModeChange,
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
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    closed: bool,
    worker_running: bool,
    pending: Option<Pending>,
    retry: Option<(Instant, ModeRetry)>,
}

#[derive(PartialEq, Eq)]
struct Target {
    output: Option<String>,
    adapter: Option<String>,
    change: Option<ModeChange>,
    hdr: Option<bool>,
}

struct Applied {
    target: Target,
    mode: Option<ModeLease>,
    hdr: Option<HdrLease>,
}

impl Applied {
    fn still_applied(&self) -> bool {
        self.mode.as_ref().is_none_or(ModeLease::still_applied)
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
    applied: Option<Applied>,
    application: Option<Weak<ApplicationSession>>,
    release: DisplayRelease,
    first_frame: AtomicBool,
}

impl StreamDisplayMode {
    pub(crate) fn first_frame_sent(&self) {
        self.first_frame.store(true, Ordering::Release);
    }
}

impl DisplayModes {
    pub fn recover_on_start(&self) {
        let mut state = self.0.state.lock().unwrap();
        self.0.restore(&mut state, None);
    }

    pub fn begin(
        &self,
        output: Option<String>,
        adapter: Option<String>,
        change: Option<ModeChange>,
        hdr: Option<bool>,
        release: DisplayRelease,
        application: Option<&Arc<ApplicationSession>>,
    ) -> Result<Option<StreamDisplayMode>> {
        let mut state = self.0.state.lock().unwrap();
        ensure!(!state.closed, "display mode coordinator is closed");
        let application = application.map(Arc::downgrade);
        let mut pending = state.pending.take();
        self.0.changed.notify_one();
        if change.is_none() && hdr.is_none() {
            if let Some(pending) = pending {
                self.0.restore(&mut state, Some(pending.applied));
            }
            return Ok(None);
        }
        let target = Target {
            output,
            adapter,
            change,
            hdr,
        };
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
            pending.unwrap().applied
        } else {
            // Complete the previous restoration before taking a new baseline.
            if let Some(pending) = pending {
                self.0.restore(&mut state, Some(pending.applied));
            }
            ensure!(state.retry.is_none(), "a previous display restoration is pending");
            let mode = match target.change {
                Some(change) => ModeLease::apply(target.output.as_deref(), target.adapter.as_deref(), change),
                None => Ok(None),
            };
            let mode = match mode {
                Ok(mode) => mode,
                Err(error) => {
                    self.0.restore(&mut state, None);
                    return Err(error);
                }
            };
            let mut applied = Applied { target, mode, hdr: None };
            let hdr = match applied.target.hdr {
                Some(desired) => display::hdr_targets(applied.target.output.as_deref())
                    .and_then(|targets| HdrLease::apply(targets, desired)),
                None => Ok(None),
            };
            match hdr {
                Ok(hdr) => applied.hdr = hdr,
                Err(error) => {
                    self.0.restore(&mut state, Some(applied));
                    return Err(error);
                }
            }
            if applied.mode.is_none() && applied.hdr.is_none() {
                return Ok(None);
            }
            applied
        };
        Ok(Some(StreamDisplayMode {
            reversion: self.0.clone(),
            applied: Some(applied),
            application,
            release,
            first_frame: AtomicBool::new(reused),
        }))
    }

    pub fn close(&self) {
        let mut state = self.0.state.lock().unwrap();
        state.closed = true;
        if let Some(pending) = state.pending.take() {
            restore_once(pending.applied);
        }
        state.retry = None;
        self.0.changed.notify_one();
    }
}

impl Drop for DisplayModes {
    fn drop(&mut self) {
        self.close();
    }
}

impl Drop for StreamDisplayMode {
    fn drop(&mut self) {
        let applied = self.applied.take().unwrap();
        let mut state = self.reversion.state.lock().unwrap();
        let hold = self
            .release
            .wait_for_application(application_running(self.application.as_ref()));
        if state.closed {
            restore_once(applied);
            return;
        }
        let unplayed_hdr = applied.hdr.is_some() && !self.first_frame.load(Ordering::Acquire);
        if unplayed_hdr || (!hold && self.release.delay.is_zero()) {
            self.reversion.restore(&mut state, Some(applied));
            return;
        }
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
    }
}

fn restore_applied(applied: Option<Applied>) -> Result<Option<ModeLease>> {
    let (hdr, mode) = applied.map_or((None, None), |applied| (applied.hdr, applied.mode));
    match hdr {
        Some(hdr) => hdr.restore()?,
        None => HdrLease::recover_pending()?,
    }
    Ok(mode)
}

pub(crate) fn recover_pending() -> Result<()> {
    restore_applied(None)?;
    ModeLease::recover_pending()
}

fn restore_once(applied: Applied) {
    if let Err(error) = restore_applied(Some(applied)).and_then(|mode| {
        mode.map_or_else(ModeLease::recover_pending, ModeLease::restore)
    }) {
        eprintln!("Display restoration failed: {error:#}");
    }
}

impl Reversion {
    fn start_worker(self: &Arc<Self>, state: &mut State) {
        if !state.worker_running {
            let reversion = self.clone();
            match thread::Builder::new()
                .name("piulink-display-reversion".into())
                .spawn(move || reversion.run())
            {
                Ok(_) => state.worker_running = true,
                Err(error) => {
                    eprintln!("Display restoration timer was unavailable: {error}");
                    if let Some(pending) = state.pending.take() {
                        restore_once(pending.applied);
                    }
                    state.retry = None;
                }
            }
        }
        self.changed.notify_one();
    }

    fn attempt(mut retry: ModeRetry, applied: Option<Applied>) -> Option<(Instant, ModeRetry)> {
        match restore_applied(applied).and_then(|mode| retry.attempt(mode)) {
            Ok(true) => return None,
            Ok(false) => {}
            Err(error) => eprintln!("Display restoration pending: {error:#}"),
        }
        Some((Instant::now() + RETRY_INTERVAL, retry))
    }

    fn restore(self: &Arc<Self>, state: &mut State, applied: Option<Applied>) {
        state.retry = Self::attempt(ModeRetry::default(), applied);
        if state.retry.is_some() {
            self.start_worker(state);
        }
    }

    fn run(self: Arc<Self>) {
        let mut state = self.state.lock().unwrap();
        loop {
            let now = Instant::now();
            let remaining = if let Some(pending) = state.pending.as_mut() {
                pending.remaining(now)
            } else if let Some((deadline, _)) = state.retry.as_ref() {
                deadline.saturating_duration_since(now)
            } else {
                break;
            };
            if remaining.is_zero() {
                if let Some(pending) = state.pending.take() {
                    self.restore(&mut state, Some(pending.applied));
                } else if let Some((_, retry)) = state.retry.take() {
                    state.retry = Self::attempt(retry, None);
                }
            } else {
                state = self.changed.wait_timeout(state, remaining).unwrap().0;
            }
        }
        state.worker_running = false;
    }
}
