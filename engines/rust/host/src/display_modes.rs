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
    io,
    path::Path,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RestoreStage {
    Hdr,
    Mode,
    Topology,
}

#[derive(Default)]
struct StageAttempts {
    hdr: u32,
    mode: u32,
    topology: u32,
}

impl StageAttempts {
    fn get(&self, stage: RestoreStage) -> u32 {
        match stage {
            RestoreStage::Hdr => self.hdr,
            RestoreStage::Mode => self.mode,
            RestoreStage::Topology => self.topology,
        }
    }

    fn increment(&mut self, stage: RestoreStage) -> u32 {
        let slot = match stage {
            RestoreStage::Hdr => &mut self.hdr,
            RestoreStage::Mode => &mut self.mode,
            RestoreStage::Topology => &mut self.topology,
        };
        *slot = slot.saturating_add(1);
        *slot
    }

    fn reset(&mut self, stage: RestoreStage) {
        match stage {
            RestoreStage::Hdr => self.hdr = 0,
            RestoreStage::Mode => self.mode = 0,
            RestoreStage::Topology => self.topology = 0,
        }
    }

    fn max_active(&self) -> u32 {
        self.hdr.max(self.mode).max(self.topology)
    }
}

struct PendingRetry {
    deadline: Instant,
    attempts: u32,
    stage_attempts: StageAttempts,
    waiting_for_display: bool,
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
            attempts: 0,
            stage_attempts: StageAttempts::default(),
            waiting_for_display: false,
            retry: ModeRetry::default(),
            hdr,
            mode,
            topology,
        }
    }
}

const MAX_APPLY_ATTEMPTS: u32 = 3;
const MAX_RESTORE_ATTEMPTS: u32 = 5;

fn restore_backoff(attempts: u32) -> Duration {
    match attempts {
        0 | 1 => RETRY_INTERVAL,
        2 => Duration::from_secs(10),
        3 => Duration::from_secs(20),
        4 => Duration::from_secs(40),
        _ => Duration::from_secs(60),
    }
}

fn is_corrupt_journal_error(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.is::<serde_json::Error>() || cause.is::<uuid::Error>())
        || {
            let text = format!("{error:#}");
            text.contains("unsupported HDR recovery schema")
                || text.contains("invalid HDR recovery generation")
                || text.contains("invalid HDR recovery target")
                || text.contains("invalid display recovery entry")
        }
}

fn is_waiting_for_display_error(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    text.contains("waiting for a recorded display to become available")
        || text.contains("waiting for a recorded display path to return")
}

fn archive_faulted_journal_in(dir: &Path, file_name: &str, prefix: &str) {
    let path = dir.join(file_name);
    if !path.is_file() {
        return;
    }
    match crate::display_persistence::archive_superseded(
        &path,
        prefix,
        crate::display_persistence::MAX_SUPERSEDED_FILES,
    ) {
        Ok(()) => eprintln!(
            "Display recovery archived faulted journal {} with prefix {prefix}",
            path.display()
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => eprintln!(
            "Display recovery failed to archive faulted journal {}: {error}",
            path.display()
        ),
    }
}

fn archive_stage_journal_in_dirs(
    stage: RestoreStage,
    recovery_dir: Option<&Path>,
    legacy_dir: Option<&Path>,
) {
    match stage {
        RestoreStage::Hdr => {
            if let Some(dir) = recovery_dir {
                archive_faulted_journal_in(dir, "hdr.json", "hdr-fault-");
            }
        }
        RestoreStage::Mode => {
            if let Some(dir) = recovery_dir {
                archive_faulted_journal_in(dir, "mode.json", "mode-fault-");
            }
            if let Some(dir) = legacy_dir {
                archive_faulted_journal_in(dir, "mode.json", "mode-fault-");
            }
        }
        RestoreStage::Topology => {
            if let Some(dir) = recovery_dir {
                archive_faulted_journal_in(dir, "topology.json", "topology-fault-");
            }
            if let Some(dir) = legacy_dir {
                archive_faulted_journal_in(dir, "topology.json", "topology-fault-");
            }
        }
    }
}

fn archive_stage_journal(stage: RestoreStage) {
    let recovery = crate::display_persistence::recovery_dir().ok();
    let legacy = crate::display_persistence::legacy_recovery_dir().ok();
    archive_stage_journal_in_dirs(stage, recovery.as_deref(), legacy.as_deref());
}

fn archive_faulted_journals_in_dirs(recovery_dir: Option<&Path>, legacy_dir: Option<&Path>) {
    archive_stage_journal_in_dirs(RestoreStage::Hdr, recovery_dir, legacy_dir);
    archive_stage_journal_in_dirs(RestoreStage::Mode, recovery_dir, legacy_dir);
    archive_stage_journal_in_dirs(RestoreStage::Topology, recovery_dir, legacy_dir);
}

fn archive_superseded_waiting_journals() {
    // Archive stale mode/topology journals when a new session supersedes a waiting_for_display retry,
    // while leaving valid deferred `hdr.json` records intact so HdrLease::apply preserves and restores
    // unplugged HDR monitors once they reconnect.
    let recovery = crate::display_persistence::recovery_dir().ok();
    let legacy = crate::display_persistence::legacy_recovery_dir().ok();
    archive_stage_journal_in_dirs(RestoreStage::Mode, recovery.as_deref(), legacy.as_deref());
    archive_stage_journal_in_dirs(RestoreStage::Topology, recovery.as_deref(), legacy.as_deref());
}

#[allow(dead_code)]
fn archive_faulted_journals() {
    let recovery = crate::display_persistence::recovery_dir().ok();
    let legacy = crate::display_persistence::legacy_recovery_dir().ok();
    archive_faulted_journals_in_dirs(recovery.as_deref(), legacy.as_deref());
}

fn can_supersede_waiting_retry(retry: &PendingRetry, target: &Target) -> bool {
    retry.waiting_for_display
        && (target.output.is_some()
            || target.preparation.is_some()
            || target.change.is_some()
            || target.hdr.is_some())
}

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
        let mut state = self.reversion.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(PendingApply { owner: ApplyOwner::Viewers { stops, .. }, .. }) =
            state.apply.as_mut().filter(|pending| pending.belongs_to(&self.applied))
        {
            stops.push(Arc::downgrade(stop));
        }
    }

    pub(crate) fn bind_capture(&self, feeds: &Arc<CaptureFeeds>) {
        let mut state = self.reversion.state.lock().unwrap_or_else(|e| e.into_inner());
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
                    let mut state = coordinator.state.lock().unwrap_or_else(|e| e.into_inner());
                    if state.finish_application(&owner, Instant::now()) {
                        coordinator.changed.notify_one();
                    }
                }
            }
        }
    }

    pub fn recover_on_start(&self) {
        let _ops = self.0.ops.lock().unwrap_or_else(|e| e.into_inner());
        let retry = PendingRetry::from_applied(None);
        self.0.run_decoupled_recover(retry, true);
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
        let _ops = self.0.ops.lock().unwrap_or_else(|e| e.into_inner());
        let application = application.map(Arc::downgrade);
        let (pending, is_empty_target) = {
            let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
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
            if !self
                .0
                .supersede_waiting_retry_with(&target, archive_superseded_waiting_journals)
            {
                let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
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
                let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let _ops = self.0.ops.lock().unwrap_or_else(|e| e.into_inner());
        let (pending, retry) = {
            let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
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
            let mut state = self.reversion.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.finish_apply_lease(&self.applied, self.application.as_ref(), self.release) {
                self.reversion.changed.notify_one();
            }
            let Some(applied) = self.applied.lock().unwrap_or_else(|e| e.into_inner()).take() else {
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
            let _ops = self.reversion.ops.lock().unwrap_or_else(|e| e.into_inner());
            if closed {
                restore_once(applied);
            } else {
                self.reversion.restore_locked(Some(applied));
            }
        }
    }
}

pub(crate) fn recover_pending() -> Result<()> {
    let hdr = HdrLease::recover_pending();
    let mode = ModeLease::recover_pending();
    let topology = TopologyLease::recover_pending();
    hdr.and(mode).and(topology)
}

#[derive(Debug)]
enum StageOutcome {
    Done,
    Deferred(Option<anyhow::Error>),
    Failed(anyhow::Error),
}

fn evaluate_stage_outcome(
    stage: RestoreStage,
    outcome: StageOutcome,
    attempts: &mut StageAttempts,
    archive_stage: &mut impl FnMut(RestoreStage),
) -> (bool, bool, Option<anyhow::Error>) {
    // Returns (needs_retry, is_waiting_for_display, error_for_log)
    match outcome {
        StageOutcome::Done => {
            attempts.reset(stage);
            (false, false, None)
        }
        StageOutcome::Deferred(reason) => (true, true, reason),
        StageOutcome::Failed(error) if is_waiting_for_display_error(&error) => {
            (true, true, Some(error))
        }
        StageOutcome::Failed(error) => {
            let corrupt = is_corrupt_journal_error(&error);
            let count = attempts.increment(stage);
            if corrupt || count >= MAX_RESTORE_ATTEMPTS {
                eprintln!(
                    "Display restoration stage {stage:?} {} (attempt {count}/{MAX_RESTORE_ATTEMPTS}); archiving only {stage:?} journal: {error:#}",
                    if corrupt { "encountered corrupt journal" } else { "exhausted retries" }
                );
                attempts.reset(stage);
                archive_stage(stage);
                (false, false, None)
            } else {
                (true, false, Some(error))
            }
        }
    }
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
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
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
                        *lease.lock().unwrap_or_else(|e| e.into_inner()) = Some(applied);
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
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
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
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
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

    fn supersede_waiting_retry_with(
        &self,
        target: &Target,
        archive_journals: impl FnOnce(),
    ) -> bool {
        let stale = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state
                .retry
                .as_ref()
                .is_some_and(|retry| can_supersede_waiting_retry(retry, target))
            {
                state.retry.take()
            } else {
                None
            }
        };
        if let Some(stale) = stale {
            eprintln!(
                "Display preparation superseding stale waiting_for_display restoration so new session can proceed"
            );
            // Drop held leases before archiving so exclusive recovery locks are released first.
            drop(stale);
            archive_journals();
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    fn run_decoupled_with(
        self: &Arc<Self>,
        retry: PendingRetry,
        start_worker: bool,
        run_hdr: impl FnOnce(&mut Option<HdrLease>) -> StageOutcome,
        run_mode: impl FnOnce(&mut Option<ModeLease>, &mut ModeRetry) -> StageOutcome,
        run_topology: impl FnOnce(&mut Option<TopologyLease>) -> StageOutcome,
        archive_stage: impl FnMut(RestoreStage),
    ) {
        self.run_decoupled_with_hold(
            retry,
            start_worker,
            run_hdr,
            run_mode,
            |_, _| false,
            run_topology,
            archive_stage,
        );
    }

    fn run_decoupled_with_hold(
        self: &Arc<Self>,
        mut retry: PendingRetry,
        start_worker: bool,
        run_hdr: impl FnOnce(&mut Option<HdrLease>) -> StageOutcome,
        run_mode: impl FnOnce(&mut Option<ModeLease>, &mut ModeRetry) -> StageOutcome,
        hold_topology_for_hdr: impl FnOnce(&Option<HdrLease>, &Option<TopologyLease>) -> bool,
        run_topology: impl FnOnce(&mut Option<TopologyLease>) -> StageOutcome,
        mut archive_stage: impl FnMut(RestoreStage),
    ) {
        let hdr_outcome = run_hdr(&mut retry.hdr);
        let (hdr_retry, hdr_waiting, hdr_err) = evaluate_stage_outcome(
            RestoreStage::Hdr,
            hdr_outcome,
            &mut retry.stage_attempts,
            &mut |stage| {
                retry.hdr = None;
                archive_stage(stage);
            },
        );

        let mode_outcome = run_mode(&mut retry.mode, &mut retry.retry);
        let (mode_retry_needed, mode_waiting, mode_err) = evaluate_stage_outcome(
            RestoreStage::Mode,
            mode_outcome,
            &mut retry.stage_attempts,
            &mut |stage| {
                retry.mode = None;
                archive_stage(stage);
            },
        );

        // Hold topology teardown while an active (non-waiting) HDR restore retry is still pending
        // for a display that TopologyLease would detach; otherwise detaching a virtual or secondary
        // display first leaves its Windows per-monitor HDR state stuck ON.
        let (topo_retry, topo_waiting, topo_err) =
            if hdr_retry && !hdr_waiting && hold_topology_for_hdr(&retry.hdr, &retry.topology) {
                (true, false, None)
            } else {
                let topo_outcome = run_topology(&mut retry.topology);
                evaluate_stage_outcome(
                    RestoreStage::Topology,
                    topo_outcome,
                    &mut retry.stage_attempts,
                    &mut |stage| {
                        retry.topology = None;
                        archive_stage(stage);
                    },
                )
            };

        let any_active_error = (hdr_retry && !hdr_waiting)
            || (mode_retry_needed && !mode_waiting)
            || (topo_retry && !topo_waiting);
        let any_waiting = (hdr_retry && hdr_waiting)
            || (mode_retry_needed && mode_waiting)
            || (topo_retry && topo_waiting);

        if any_active_error {
            retry.waiting_for_display = false;
            retry.attempts = retry.stage_attempts.max_active();
            let delay = restore_backoff(retry.attempts);
            if let Some(error) = topo_err.or(mode_err).or(hdr_err) {
                eprintln!(
                    "Display restoration pending (attempt {}/{MAX_RESTORE_ATTEMPTS}, retrying in {} s): {error:#}",
                    retry.attempts,
                    delay.as_secs()
                );
            }
            retry.deadline = Instant::now() + delay;
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !state.closed {
                state.retry = Some(retry);
                if start_worker {
                    self.start_worker(&mut state);
                }
            }
        } else if any_waiting {
            let reason = topo_err.or(mode_err).or(hdr_err);
            self.schedule_deferred_retry(retry, reason.as_ref(), start_worker);
        } else {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.retry = None;
        }
    }

    fn run_decoupled_recover(self: &Arc<Self>, retry: PendingRetry, start_worker: bool) {
        self.run_decoupled_with_hold(
            retry,
            start_worker,
            |hdr| {
                let res = if let Some(lease) = hdr.as_ref() {
                    lease.restore_status()
                } else {
                    HdrLease::recover_pending_status()
                };
                match res {
                    Ok(true) => {
                        *hdr = None;
                        StageOutcome::Done
                    }
                    Ok(false) => {
                        // Release the exclusive hdr.lock while keeping unresolved entries in hdr.json
                        // and polling in waiting_for_display until the monitor wakes/returns.
                        *hdr = None;
                        StageOutcome::Deferred(Some(anyhow::anyhow!(
                            "waiting for a recorded HDR display to return"
                        )))
                    }
                    Err(error) => StageOutcome::Failed(error),
                }
            },
            |mode, mode_retry| match mode_retry.attempt(mode) {
                Ok(true) => StageOutcome::Done,
                Ok(false) => StageOutcome::Deferred(None),
                Err(error) => StageOutcome::Failed(error),
            },
            |hdr, topology| {
                let paths = match hdr.as_ref() {
                    Some(lease) => lease.unresolved_monitor_paths(),
                    None => HdrLease::pending_monitor_paths(),
                };
                if paths.is_empty() {
                    return false;
                }
                match topology.as_ref() {
                    Some(topo) => topo.detaches_any_monitor(&paths),
                    None => TopologyLease::pending_detaches_any_monitor(&paths),
                }
            },
            |topology| {
                let res = if let Some(lease) = topology.as_mut() {
                    lease.restore()
                } else {
                    TopologyLease::recover_pending()
                };
                match res {
                    Ok(()) => {
                        *topology = None;
                        StageOutcome::Done
                    }
                    Err(error) => StageOutcome::Failed(error),
                }
            },
            archive_stage_journal,
        );
    }

    fn attempt(pending: &mut PendingRetry) -> Result<bool> {
        let mut first_err: Option<anyhow::Error> = None;
        let mut deferred = false;
        let mut unresolved_hdr_paths = Vec::new();
        if let Some(hdr) = pending.hdr.as_ref() {
            match hdr.restore_status() {
                Ok(true) => pending.hdr = None,
                Ok(false) => {
                    pending.hdr = None;
                    deferred = true;
                }
                Err(error) => {
                    unresolved_hdr_paths = hdr.unresolved_monitor_paths();
                    first_err = Some(error);
                }
            }
        }
        if pending.mode.is_some() {
            match pending.retry.attempt(&mut pending.mode) {
                Ok(true) => {}
                Ok(false) => deferred = true,
                Err(error) => {
                    if first_err.is_none() {
                        first_err = Some(error);
                    }
                }
            }
        }
        if let Some(topology) = pending.topology.as_mut() {
            let hold_for_hdr = !unresolved_hdr_paths.is_empty()
                && topology.detaches_any_monitor(&unresolved_hdr_paths);
            if !hold_for_hdr {
                match topology.restore() {
                    Ok(()) => pending.topology = None,
                    Err(error) => {
                        if first_err.is_none() {
                            first_err = Some(error);
                        }
                    }
                }
            }
        }
        if let Some(error) = first_err {
            return Err(error);
        }
        Ok(!deferred)
    }

    fn schedule_deferred_retry(
        self: &Arc<Self>,
        mut retry: PendingRetry,
        reason: Option<&anyhow::Error>,
        start_worker: bool,
    ) {
        if let Some(error) = reason {
            eprintln!(
                "Display restoration deferred until recorded display returns (rechecking in {} s): {error:#}",
                RETRY_INTERVAL.as_secs()
            );
        }
        retry.waiting_for_display = true;
        retry.deadline = Instant::now() + RETRY_INTERVAL;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.closed {
            state.retry = Some(retry);
            if start_worker {
                self.start_worker(&mut state);
            }
        }
    }

    #[cfg(test)]
    fn schedule_retry_with(
        self: &Arc<Self>,
        mut retry: PendingRetry,
        error: Option<&anyhow::Error>,
        start_worker: bool,
        archive_journals: impl FnOnce(),
    ) {
        let corrupt = error.is_some_and(is_corrupt_journal_error);
        retry.waiting_for_display = false;
        retry.attempts = retry.attempts.saturating_add(1);
        if corrupt || retry.attempts >= MAX_RESTORE_ATTEMPTS {
            if corrupt {
                if let Some(error) = error {
                    eprintln!(
                        "Display restoration encountered a corrupt journal; archiving residual journals and clearing pending retry: {error:#}"
                    );
                }
            } else if let Some(error) = error {
                eprintln!(
                    "Display restoration exhausted after {} attempts; archiving residual journals and clearing pending retry so future sessions are not blocked: {error:#}",
                    retry.attempts
                );
            } else {
                eprintln!(
                    "Display restoration exhausted after {} attempts; archiving residual journals and clearing pending retry so future sessions are not blocked",
                    retry.attempts
                );
            }
            // Drop held leases before archiving so exclusive recovery locks are released first.
            drop(retry);
            archive_journals();
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.retry = None;
            return;
        }
        let delay = restore_backoff(retry.attempts);
        if let Some(error) = error {
            eprintln!(
                "Display restoration pending (attempt {}/{MAX_RESTORE_ATTEMPTS}, retrying in {} s): {error:#}",
                retry.attempts,
                delay.as_secs()
            );
        }
        retry.deadline = Instant::now() + delay;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.closed {
            state.retry = Some(retry);
            if start_worker {
                self.start_worker(&mut state);
            }
        }
    }

    fn restore_locked(self: &Arc<Self>, applied: Option<Applied>) {
        let retry = PendingRetry::from_applied(applied);
        self.run_decoupled_recover(retry, true);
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
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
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
                        state = self
                            .changed
                            .wait_timeout(state, remaining)
                            .unwrap_or_else(|e| e.into_inner())
                            .0;
                    }
                }
            };
            match work {
                Work::Exit => break,
                Work::Restore(applied) => {
                    let _ops = self.ops.lock().unwrap_or_else(|e| e.into_inner());
                    self.restore_locked(Some(applied));
                }
                Work::Retry(retry) => {
                    let _ops = self.ops.lock().unwrap_or_else(|e| e.into_inner());
                    self.run_decoupled_recover(retry, false);
                }
                Work::Apply(pending) => {
                    let _ops = self.ops.lock().unwrap_or_else(|e| e.into_inner());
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

    #[test]
    fn restore_retry_backs_off_archives_faulted_journals_and_clears_after_max_attempts() {
        assert_eq!(restore_backoff(1), Duration::from_secs(5));
        assert_eq!(restore_backoff(2), Duration::from_secs(10));
        assert_eq!(restore_backoff(3), Duration::from_secs(20));
        assert_eq!(restore_backoff(4), Duration::from_secs(40));
        assert_eq!(restore_backoff(5), Duration::from_secs(60));

        let recovery_dir = tempfile::tempdir().unwrap();
        let legacy_dir = tempfile::tempdir().unwrap();
        std::fs::write(recovery_dir.path().join("hdr.json"), b"{}").unwrap();
        std::fs::write(recovery_dir.path().join("mode.json"), b"{}").unwrap();
        std::fs::write(recovery_dir.path().join("topology.json"), b"{}").unwrap();
        std::fs::write(legacy_dir.path().join("mode.json"), b"{}").unwrap();

        let reversion = Arc::new(Reversion::default());
        let mut retry = PendingRetry::from_applied(None);
        for expected in 1..MAX_RESTORE_ATTEMPTS {
            reversion.schedule_retry_with(retry, None, false, || {
                archive_faulted_journals_in_dirs(Some(recovery_dir.path()), Some(legacy_dir.path()));
            });
            retry = reversion.state.lock().unwrap_or_else(|e| e.into_inner()).retry.take().expect("retry retained");
            assert_eq!(retry.attempts, expected);
            assert!(recovery_dir.path().join("hdr.json").exists());
        }
        reversion.schedule_retry_with(retry, None, false, || {
            archive_faulted_journals_in_dirs(Some(recovery_dir.path()), Some(legacy_dir.path()));
        });
        assert!(reversion.state.lock().unwrap_or_else(|e| e.into_inner()).retry.is_none());
        assert!(!recovery_dir.path().join("hdr.json").exists());
        assert!(!recovery_dir.path().join("mode.json").exists());
        assert!(!recovery_dir.path().join("topology.json").exists());
        assert!(!legacy_dir.path().join("mode.json").exists());

        let archived: Vec<String> = std::fs::read_dir(recovery_dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect();
        assert!(archived.iter().any(|name| name.starts_with("hdr-fault-") && name.ends_with(".json")));
        assert!(archived.iter().any(|name| name.starts_with("mode-fault-") && name.ends_with(".json")));
        assert!(archived.iter().any(|name| name.starts_with("topology-fault-") && name.ends_with(".json")));
    }

    #[test]
    fn corrupt_journal_error_archives_immediately_and_clears_retry() {
        let json_err: anyhow::Error =
            serde_json::from_str::<serde_json::Value>("{corrupt").unwrap_err().into();
        let schema_err = anyhow::anyhow!("unsupported HDR recovery schema");
        let transient_err = anyhow::anyhow!("CCD busy");
        assert!(is_corrupt_journal_error(&json_err));
        assert!(is_corrupt_journal_error(&schema_err));
        assert!(!is_corrupt_journal_error(&transient_err));

        let recovery_dir = tempfile::tempdir().unwrap();
        std::fs::write(recovery_dir.path().join("hdr.json"), b"{corrupt").unwrap();

        let reversion = Arc::new(Reversion::default());
        reversion.schedule_retry_with(
            PendingRetry::from_applied(None),
            Some(&json_err),
            false,
            || archive_faulted_journals_in_dirs(Some(recovery_dir.path()), None),
        );
        assert!(reversion.state.lock().unwrap_or_else(|e| e.into_inner()).retry.is_none());
        assert!(!recovery_dir.path().join("hdr.json").exists());
        let has_fault_archive = std::fs::read_dir(recovery_dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .any(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("hdr-fault-") && name.ends_with(".json"))
            });
        assert!(has_fault_archive);
    }

    #[test]
    fn deferred_waiting_for_monitor_never_increments_attempts_or_wipes_journals() {
        let missing_mode_err =
            anyhow::anyhow!("waiting for a recorded display to become available");
        let missing_topo_err = anyhow::anyhow!("waiting for a recorded display path to return");
        let driver_err = anyhow::anyhow!("SetDisplayConfig apply failed");
        assert!(is_waiting_for_display_error(&missing_mode_err));
        assert!(is_waiting_for_display_error(&missing_topo_err));
        assert!(!is_waiting_for_display_error(&driver_err));

        let recovery_dir = tempfile::tempdir().unwrap();
        std::fs::write(recovery_dir.path().join("hdr.json"), b"{}").unwrap();
        std::fs::write(recovery_dir.path().join("mode.json"), b"{}").unwrap();
        std::fs::write(recovery_dir.path().join("topology.json"), b"{}").unwrap();

        let reversion = Arc::new(Reversion::default());
        let mut retry = PendingRetry::from_applied(None);
        for tick in 0..25 {
            let reason = if tick == 0 {
                Some(&missing_mode_err)
            } else {
                None
            };
            reversion.schedule_deferred_retry(retry, reason, false);
            retry = reversion
                .state
                .lock()
                .unwrap()
                .retry
                .take()
                .expect("deferred retry must remain pending");
            assert_eq!(
                retry.attempts, 0,
                "deferred waiting-for-monitor ticks must never consume MAX_RESTORE_ATTEMPTS"
            );
        }
        assert!(recovery_dir.path().join("hdr.json").exists());
        assert!(recovery_dir.path().join("mode.json").exists());
        assert!(recovery_dir.path().join("topology.json").exists());
    }

    #[test]
    fn vd01_waiting_for_display_is_superseded_by_new_session_target() {
        let recovery_dir = tempfile::tempdir().unwrap();
        std::fs::write(recovery_dir.path().join("topology.json"), b"{}").unwrap();

        let reversion = Arc::new(Reversion::default());
        let missing_err = anyhow::anyhow!("waiting for a recorded display path to return");
        reversion.schedule_deferred_retry(PendingRetry::from_applied(None), Some(&missing_err), false);
        assert!(reversion.state.lock().unwrap().retry.as_ref().unwrap().waiting_for_display);

        let new_target = Target {
            output: Some("\\\\.\\DISPLAY_VDD".into()),
            adapter: None,
            change: None,
            hdr: None,
            preparation: Some(Preparation::Only),
        };
        assert!(reversion.supersede_waiting_retry_with(&new_target, || {
            archive_faulted_journals_in_dirs(Some(recovery_dir.path()), None);
        }));
        assert!(reversion.state.lock().unwrap().retry.is_none());
        assert!(!recovery_dir.path().join("topology.json").exists());

        // Non-waiting active retry must NOT be superseded.
        reversion.schedule_retry_with(PendingRetry::from_applied(None), None, false, || {});
        assert!(!reversion.state.lock().unwrap().retry.as_ref().unwrap().waiting_for_display);
        assert!(!reversion.supersede_waiting_retry_with(&new_target, || {}));
        assert!(reversion.state.lock().unwrap().retry.is_some());
    }

    #[test]
    fn vd02_hdr_and_mode_failures_never_archive_topology_and_topology_still_runs() {
        let recovery_dir = tempfile::tempdir().unwrap();
        let legacy_dir = tempfile::tempdir().unwrap();
        std::fs::write(recovery_dir.path().join("hdr.json"), b"{}").unwrap();
        std::fs::write(recovery_dir.path().join("mode.json"), b"{}").unwrap();
        std::fs::write(recovery_dir.path().join("topology.json"), b"{}").unwrap();

        let reversion = Arc::new(Reversion::default());
        let mut retry = PendingRetry::from_applied(None);
        let mut topology_runs = 0usize;

        for attempt in 1..=MAX_RESTORE_ATTEMPTS {
            reversion.run_decoupled_with(
                retry,
                false,
                |_| StageOutcome::Failed(anyhow::anyhow!("HDR set failed")),
                |_, _| StageOutcome::Failed(anyhow::anyhow!("mode set failed")),
                |_| {
                    topology_runs += 1;
                    StageOutcome::Done
                },
                |stage| {
                    archive_stage_journal_in_dirs(
                        stage,
                        Some(recovery_dir.path()),
                        Some(legacy_dir.path()),
                    );
                },
            );
            assert_eq!(topology_runs, attempt as usize, "topology must run even when hdr/mode fail");
            assert!(
                recovery_dir.path().join("topology.json").exists(),
                "healthy topology.json must never be archived by hdr/mode failures"
            );
            if attempt < MAX_RESTORE_ATTEMPTS {
                retry = reversion.state.lock().unwrap().retry.take().expect("retry retained");
                assert_eq!(retry.stage_attempts.get(RestoreStage::Hdr), attempt);
                assert_eq!(retry.stage_attempts.get(RestoreStage::Mode), attempt);
                assert_eq!(retry.stage_attempts.get(RestoreStage::Topology), 0);
            } else {
                assert!(reversion.state.lock().unwrap().retry.is_none());
                assert!(!recovery_dir.path().join("hdr.json").exists());
                assert!(!recovery_dir.path().join("mode.json").exists());
                assert!(recovery_dir.path().join("topology.json").exists());
                break;
            }
        }
    }

    #[test]
    fn active_hdr_failure_holds_detaching_topology_until_hdr_restores_and_deferred_hdr_keeps_polling() {
        let reversion = Arc::new(Reversion::default());
        let mut topology_runs = 0usize;

        // 1. Pass 1: HDR fails transiently while topology would detach the HDR display -> topology MUST be held!
        reversion.run_decoupled_with_hold(
            PendingRetry::from_applied(None),
            false,
            |_| StageOutcome::Failed(anyhow::anyhow!("transient SetHdrState failure")),
            |_, _| StageOutcome::Done,
            |_, _| true,
            |_| {
                topology_runs += 1;
                StageOutcome::Done
            },
            |_| {},
        );
        assert_eq!(topology_runs, 0, "topology must not detach target display while HDR retry is active");
        let retry = reversion
            .state
            .lock()
            .unwrap()
            .retry
            .take()
            .expect("active HDR retry must stay scheduled");
        assert!(!retry.waiting_for_display);
        assert_eq!(retry.stage_attempts.get(RestoreStage::Hdr), 1);
        assert_eq!(retry.stage_attempts.get(RestoreStage::Topology), 0);

        // 2. Pass 2: HDR succeeds -> topology runs immediately in the same pass and clears retry!
        reversion.run_decoupled_with_hold(
            retry,
            false,
            |_| StageOutcome::Done,
            |_, _| StageOutcome::Done,
            |_, _| true,
            |_| {
                topology_runs += 1;
                StageOutcome::Done
            },
            |_| {},
        );
        assert_eq!(topology_runs, 1);
        assert!(reversion.state.lock().unwrap().retry.is_none());

        // 3. Deferred missing HDR monitor (Ok(false) -> StageOutcome::Deferred) keeps DisplayModes
        //    polling in waiting_for_display without consuming MAX_RESTORE_ATTEMPTS.
        reversion.run_decoupled_with_hold(
            PendingRetry::from_applied(None),
            false,
            |_| StageOutcome::Deferred(Some(anyhow::anyhow!("waiting for a recorded HDR display to return"))),
            |_, _| StageOutcome::Done,
            |_, _| false,
            |_| StageOutcome::Done,
            |_| {},
        );
        let waiting_retry = reversion
            .state
            .lock()
            .unwrap()
            .retry
            .take()
            .expect("deferred missing HDR monitor must remain in waiting_for_display retry");
        assert!(waiting_retry.waiting_for_display);
        assert_eq!(waiting_retry.attempts, 0);
    }
}
