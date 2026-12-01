use crate::{
    app_lifecycle::ApplicationSession, display::ModeLease, display_release::DisplayRelease,
    engine_config::display_remap::ModeChange,
};
use anyhow::{ensure, Result};
use std::{
    sync::{atomic::Ordering, Arc, Condvar, Mutex, Weak},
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
}

#[derive(PartialEq, Eq)]
struct Target {
    output: Option<String>,
    adapter: Option<String>,
    change: ModeChange,
}

struct Applied {
    target: Target,
    lease: ModeLease,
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
}

impl DisplayModes {
    pub fn begin(
        &self,
        output: Option<String>,
        adapter: Option<String>,
        change: Option<ModeChange>,
        release: DisplayRelease,
        application: Option<&Arc<ApplicationSession>>,
    ) -> Result<Option<StreamDisplayMode>> {
        let mut state = self.0.state.lock().unwrap();
        ensure!(!state.closed, "display mode coordinator is closed");
        let application = application.map(Arc::downgrade);
        let mut pending = state.pending.take();
        self.0.changed.notify_one();
        let Some(change) = change else {
            drop(pending);
            return Ok(None);
        };
        let target = Target {
            output,
            adapter,
            change,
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
                && pending.applied.lease.still_applied()
        };
        let applied = if pending.as_mut().is_some_and(matching) {
            pending.unwrap().applied
        } else {
            // Complete the previous restoration before taking a new baseline.
            drop(pending);
            let Some(lease) =
                ModeLease::apply(target.output.as_deref(), target.adapter.as_deref(), change)?
            else {
                return Ok(None);
            };
            Applied { target, lease }
        };
        Ok(Some(StreamDisplayMode {
            reversion: self.0.clone(),
            applied: Some(applied),
            application,
            release,
        }))
    }

    pub fn close(&self) {
        let mut state = self.0.state.lock().unwrap();
        state.closed = true;
        drop(state.pending.take());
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
        if state.closed || (!hold && self.release.delay.is_zero()) {
            drop(applied);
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
        if !state.worker_running {
            let reversion = self.reversion.clone();
            match thread::Builder::new()
                .name("piulink-display-reversion".into())
                .spawn(move || reversion.run())
            {
                Ok(_) => state.worker_running = true,
                Err(error) => {
                    eprintln!("Display restoration timer was unavailable: {error}");
                    drop(state.pending.take());
                }
            }
        }
        self.reversion.changed.notify_one();
    }
}

impl Reversion {
    fn run(&self) {
        let mut state = self.state.lock().unwrap();
        while let Some(pending) = state.pending.as_mut() {
            let remaining = pending.remaining(Instant::now());
            if remaining.is_zero() {
                drop(state.pending.take());
            } else {
                state = self.changed.wait_timeout(state, remaining).unwrap().0;
            }
        }
        state.worker_running = false;
    }
}
