use anyhow::{ensure, Context, Result};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Condvar, Mutex, RwLock, RwLockReadGuard, TryLockError, Weak},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct Output {
    pub method: &'static str,
    pub index: u32,
    pub monitor: usize,
}

#[derive(Default)]
pub(crate) struct CaptureFeeds {
    registry: Mutex<Registry>,
    display_generation: RwLock<u64>,
}

#[derive(Default)]
struct Registry {
    generation: u64,
    entries: HashMap<Output, FeedEntry>,
}

enum FeedEntry {
    Starting {
        pending: Arc<PendingStart>,
    },
    Ready(Weak<Publisher>),
}

struct PendingStart {
    state: Mutex<PendingState>,
    ready: Condvar,
}

enum PendingState {
    Running,
    Ready(Arc<Publisher>),
    Failed(String),
    Invalidated,
}

enum WaitOutcome {
    Ready(Arc<Publisher>),
    Failed(String),
    Invalidated,
    TimedOut,
}

impl PendingStart {
    fn new() -> Self {
        Self {
            state: Mutex::new(PendingState::Running),
            ready: Condvar::new(),
        }
    }

    fn finish(&self, next: PendingState) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*state, PendingState::Running) {
            *state = next;
            self.ready.notify_all();
        }
    }

    fn wait(&self, deadline: Instant) -> WaitOutcome {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &*state {
                PendingState::Ready(publisher) => return WaitOutcome::Ready(Arc::clone(publisher)),
                PendingState::Failed(message) => return WaitOutcome::Failed(message.clone()),
                PendingState::Invalidated => return WaitOutcome::Invalidated,
                PendingState::Running => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return WaitOutcome::TimedOut;
                    }
                    let (guard, timeout) = self
                        .ready
                        .wait_timeout(state, remaining)
                        .unwrap_or_else(|e| e.into_inner());
                    state = guard;
                    if timeout.timed_out() && matches!(*state, PendingState::Running) {
                        return WaitOutcome::TimedOut;
                    }
                }
            }
        }
    }
}

struct StartGuard<'a> {
    feeds: &'a CaptureFeeds,
    output: Output,
    pending: Arc<PendingStart>,
    armed: bool,
}

impl<'a> StartGuard<'a> {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StartGuard<'_> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if let Ok(mut registry) = self.feeds.registry.lock() {
            if matches!(
                registry.entries.get(&self.output),
                Some(FeedEntry::Starting { pending }) if Arc::ptr_eq(pending, &self.pending)
            ) {
                registry.entries.remove(&self.output);
            }
        }
        self.pending.finish(PendingState::Failed(
            "shared capture startup aborted".into(),
        ));
    }
}

impl CaptureFeeds {
    /// Holding the read guard pins the display generation during capture work.
    pub(crate) fn try_display_generation(&self) -> Result<Option<RwLockReadGuard<'_, u64>>> {
        match self.display_generation.try_read() {
            Ok(generation) => Ok(Some(generation)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Poisoned(_)) => {
                anyhow::bail!("shared capture display generation failed")
            }
        }
    }

    /// A changed display invalidates existing publishers before readers can resume.
    pub(crate) fn reconfigure<T>(&self, operation: impl FnOnce() -> (T, bool)) -> T {
        let mut generation = self
            .display_generation
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let (result, changed) = operation();
        if changed {
            let pending_starts: Vec<Arc<PendingStart>> = {
                let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
                registry.generation = registry.generation.wrapping_add(1);
                registry
                    .entries
                    .drain()
                    .filter_map(|(_, entry)| match entry {
                        FeedEntry::Starting { pending } => Some(pending),
                        FeedEntry::Ready(_) => None,
                    })
                    .collect()
            };
            *generation = generation.wrapping_add(1);
            drop(generation);
            for pending in pending_starts {
                pending.finish(PendingState::Invalidated);
            }
        }
        result
    }

    pub(crate) fn acquire(
        &self,
        helper: &Path,
        output: Output,
        cursor: bool,
        wake: bool,
        deadline: Instant,
    ) -> Result<Arc<Publisher>> {
        let publisher = self.acquire_with(output, deadline, |deadline| {
            Publisher::start(helper, output, cursor, wake, deadline)
        })?;
        // Ensure a reused publisher immediately syncs its cursor visibility to the
        // current session state so remote & local cursors never ghost together.
        let _ = publisher.set_cursor(cursor);
        Ok(publisher)
    }

    fn acquire_with<F>(
        &self,
        output: Output,
        deadline: Instant,
        mut start: F,
    ) -> Result<Arc<Publisher>>
    where
        F: FnMut(Instant) -> Result<Publisher>,
    {
        let mut stale_dead: Option<Arc<Publisher>> = None;
        loop {
            let (start_generation, pending) = {
                let mut registry = self
                    .registry
                    .lock()
                    .map_err(|_| anyhow::anyhow!("shared capture registry failed"))?;
                match registry.entries.get(&output) {
                    Some(FeedEntry::Ready(weak)) => {
                        let is_known_dead = stale_dead
                            .as_ref()
                            .is_some_and(|dead| Weak::ptr_eq(weak, &Arc::downgrade(dead)));
                        if !is_known_dead {
                            if let Some(publisher) = weak.upgrade() {
                                drop(registry);
                                if publisher.running()? {
                                    return Ok(publisher);
                                }
                                stale_dead = Some(publisher);
                                continue;
                            }
                        }
                    }
                    Some(FeedEntry::Starting { pending }) => {
                        let pending = Arc::clone(pending);
                        drop(registry);
                        match pending.wait(deadline) {
                            WaitOutcome::Ready(publisher) => {
                                if publisher.running()? {
                                    return Ok(publisher);
                                }
                                stale_dead = Some(publisher);
                                continue;
                            }
                            WaitOutcome::Failed(message) => anyhow::bail!("{message}"),
                            WaitOutcome::Invalidated => {
                                anyhow::bail!(
                                    "display settings changed during shared capture startup"
                                );
                            }
                            WaitOutcome::TimedOut => {
                                anyhow::bail!("shared capture startup expired");
                            }
                        }
                    }
                    None => {}
                }

                ensure!(Instant::now() < deadline, "shared capture startup expired");
                registry.entries.retain(|_, entry| {
                    !matches!(entry, FeedEntry::Ready(feed) if feed.strong_count() == 0)
                });
                let start_generation = registry.generation;
                let pending = Arc::new(PendingStart::new());
                registry.entries.insert(
                    output,
                    FeedEntry::Starting {
                        pending: Arc::clone(&pending),
                    },
                );
                (start_generation, pending)
            };

            let mut guard = StartGuard {
                feeds: self,
                output,
                pending: Arc::clone(&pending),
                armed: true,
            };
            let started = start(deadline);
            guard.disarm();

            let mut registry = self
                .registry
                .lock()
                .map_err(|_| anyhow::anyhow!("shared capture registry failed"))?;
            let is_same_slot = matches!(
                registry.entries.get(&output),
                Some(FeedEntry::Starting { pending: current }) if Arc::ptr_eq(current, &pending)
            );
            match started {
                Ok(publisher) => {
                    if registry.generation == start_generation && is_same_slot {
                        let publisher = Arc::new(publisher);
                        registry
                            .entries
                            .insert(output, FeedEntry::Ready(Arc::downgrade(&publisher)));
                        drop(registry);
                        pending.finish(PendingState::Ready(Arc::clone(&publisher)));
                        return Ok(publisher);
                    }
                    if is_same_slot {
                        registry.entries.remove(&output);
                    }
                    drop(registry);
                    pending.finish(PendingState::Invalidated);
                    drop(publisher);
                    anyhow::bail!("display settings changed during shared capture startup");
                }
                Err(err) => {
                    if is_same_slot {
                        registry.entries.remove(&output);
                    }
                    drop(registry);
                    pending.finish(PendingState::Failed(err.to_string()));
                    return Err(err);
                }
            }
        }
    }
}

enum Worker {
    Process(Child),
    #[cfg(test)]
    Stub {
        running: bool,
        dropped: Arc<std::sync::atomic::AtomicBool>,
    },
}

pub(crate) struct Publisher {
    worker: Mutex<Worker>,
    token: String,
}

impl Publisher {
    fn start(helper: &Path, output: Output, cursor: bool, wake: bool, deadline: Instant) -> Result<Self> {
        ensure!(Instant::now() < deadline, "shared capture startup expired");
        let child = Command::new(helper)
            .args([
                "--publish-capture",
                output.method,
                &output.index.to_string(),
                &output.monitor.to_string(),
            ])
            .creation_flags(0x08000000)
            .env("PIULINK_CAPTURE_CURSOR", if cursor { "1" } else { "0" })
            .env("PIULINK_CAPTURE_WAKE", if wake { "1" } else { "0" })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("starting shared desktop capture")?;
        let mut publisher = Self {
            worker: Mutex::new(Worker::Process(child)),
            token: String::new(),
        };
        let Worker::Process(child) = publisher.worker.get_mut().unwrap_or_else(|e| e.into_inner())
        else {
            unreachable!()
        };
        let pid = child.id();
        let stdout = child.stdout.take().context("missing capture publisher reply")?;
        let (send, ready) = mpsc::sync_channel(1);
        let reader_thread = thread::spawn(move || {
            let mut line = String::new();
            let result = (|| {
                BufReader::new(stdout.take(1024)).read_line(&mut line)?;
                ensure!(line.ends_with('\n'), "capture publisher did not produce handles");
                let mut handles = line.split_ascii_whitespace();
                for _ in 0..21 {
                    let handle = handles.next().context("missing capture publisher handle")?.parse::<usize>()?;
                    ensure!(handle != 0 && handle != usize::MAX, "invalid capture publisher handle");
                }
                ensure!(handles.next().is_none(), "unexpected capture publisher handle");
                Ok::<_, anyhow::Error>(line.trim().to_owned())
            })();
            let _ = send.send(result);
        });
        let handles = match ready.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Ok(handles)) => handles,
            Ok(Err(err)) => {
                stop_worker(child);
                let _ = reader_thread.join();
                return Err(err).context("shared capture startup");
            }
            Err(err) => {
                stop_worker(child);
                let _ = reader_thread.join();
                return Err(err).context("shared capture startup timeout");
            }
        };
        let _ = reader_thread.join();
        publisher.token = format!("{pid} {handles}");
        Ok(publisher)
    }

    #[cfg(test)]
    fn stub(token: impl Into<String>, dropped: Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            worker: Mutex::new(Worker::Stub {
                running: true,
                dropped,
            }),
            token: token.into(),
        }
    }

    fn running(&self) -> Result<bool> {
        match &mut *self.worker.lock().unwrap_or_else(|e| e.into_inner()) {
            Worker::Process(child) => Ok(child.try_wait()?.is_none()),
            #[cfg(test)]
            Worker::Stub { running, .. } => Ok(*running),
        }
    }

    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(crate) fn set_cursor(&self, visible: bool) {
        if let Worker::Process(child) = &mut *self.worker.lock().unwrap_or_else(|e| e.into_inner()) {
            if let Some(pipe) = child.stdin.as_mut() {
                let _ = writeln!(pipe, "cursor {}", u8::from(visible));
            }
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        match self.worker.get_mut().unwrap_or_else(|e| e.into_inner()) {
            Worker::Process(child) => stop_worker(child),
            #[cfg(test)]
            Worker::Stub { dropped, .. } => {
                dropped.store(true, std::sync::atomic::Ordering::Release);
            }
        }
    }
}

pub(crate) fn stop_worker(child: &mut Child) {
    drop(child.stdin.take());
    let deadline = Instant::now() + Duration::from_millis(150);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn waiting_for_another_publisher_counts_against_the_deadline() {
        let feeds = CaptureFeeds::default();
        let output = Output { method: "ddx", index: 0, monitor: 1 };
        let pending = Arc::new(PendingStart::new());
        feeds
            .registry
            .lock()
            .unwrap()
            .entries
            .insert(output, FeedEntry::Starting { pending: Arc::clone(&pending) });
        let result = feeds.acquire(
            Path::new("unused.exe"),
            output,
            true,
            false,
            Instant::now() + Duration::from_millis(15),
        );
        assert!(matches!(result, Err(error) if error.to_string() == "shared capture startup expired"));
        assert!(feeds.registry.lock().unwrap().entries.contains_key(&output));
    }

    #[test]
    fn concurrent_acquire_on_same_output_coalesces_into_single_publisher() {
        let feeds = CaptureFeeds::default();
        let output = Output { method: "ddx", index: 0, monitor: 1 };
        let starts = AtomicUsize::new(0);
        let dropped = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();

        thread::scope(|scope| {
            let feeds_ref = &feeds;
            let starts_ref = &starts;
            let dropped_clone = Arc::clone(&dropped);
            let first = scope.spawn(move || {
                feeds_ref.acquire_with(
                    output,
                    Instant::now() + Duration::from_secs(2),
                    move |_| {
                        starts_ref.fetch_add(1, Ordering::AcqRel);
                        let _ = started_tx.send(());
                        let _ = release_rx.recv_timeout(Duration::from_secs(2));
                        Ok(Publisher::stub("tok-shared", Arc::clone(&dropped_clone)))
                    },
                )
            });

            started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

            let second = scope.spawn(move || {
                feeds_ref.acquire_with(
                    output,
                    Instant::now() + Duration::from_secs(2),
                    |_| {
                        starts_ref.fetch_add(1, Ordering::AcqRel);
                        Ok(Publisher::stub("tok-unexpected", Arc::new(AtomicBool::new(false))))
                    },
                )
            });

            // Give the second thread a moment to enter PendingStart::wait.
            thread::sleep(Duration::from_millis(20));
            let _ = release_tx.send(());

            let p1 = first.join().unwrap().unwrap();
            let p2 = second.join().unwrap().unwrap();
            assert!(Arc::ptr_eq(&p1, &p2));
            assert_eq!(p1.token(), "tok-shared");
            assert_eq!(starts.load(Ordering::Acquire), 1);
            assert!(!dropped.load(Ordering::Acquire));
        });
        assert!(dropped.load(Ordering::Acquire));
    }

    #[test]
    fn different_outputs_start_concurrently_without_blocking_each_other() {
        let feeds = CaptureFeeds::default();
        let output_a = Output { method: "ddx", index: 0, monitor: 1 };
        let output_b = Output { method: "ddx", index: 1, monitor: 2 };
        let (a_started_tx, a_started_rx) = mpsc::channel();
        let (a_release_tx, a_release_rx) = mpsc::channel();

        thread::scope(|scope| {
            let feeds_ref = &feeds;
            let handle_a = scope.spawn(move || {
                feeds_ref.acquire_with(
                    output_a,
                    Instant::now() + Duration::from_secs(2),
                    move |_| {
                        let _ = a_started_tx.send(());
                        let _ = a_release_rx.recv_timeout(Duration::from_secs(2));
                        Ok(Publisher::stub("tok-a", Arc::new(AtomicBool::new(false))))
                    },
                )
            });

            // Wait until output A is in its slow startup phase.
            a_started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

            // Output B must complete immediately with a tight deadline while A is still blocked.
            let start_b = Instant::now();
            let pub_b = feeds
                .acquire_with(
                    output_b,
                    Instant::now() + Duration::from_millis(150),
                    |_| Ok(Publisher::stub("tok-b", Arc::new(AtomicBool::new(false)))),
                )
                .expect("output B should not be blocked by output A startup");
            assert!(start_b.elapsed() < Duration::from_millis(120));
            assert_eq!(pub_b.token(), "tok-b");

            let _ = a_release_tx.send(());
            let pub_a = handle_a.join().unwrap().unwrap();
            assert_eq!(pub_a.token(), "tok-a");
        });
    }

    #[test]
    fn display_generation_change_during_startup_does_not_register_stale_publisher() {
        let feeds = CaptureFeeds::default();
        let output = Output { method: "ddx", index: 0, monitor: 1 };
        let dropped = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();

        thread::scope(|scope| {
            let feeds_ref = &feeds;
            let dropped_clone = Arc::clone(&dropped);
            let starter = scope.spawn(move || {
                feeds_ref.acquire_with(
                    output,
                    Instant::now() + Duration::from_secs(2),
                    move |_| {
                        let _ = started_tx.send(());
                        let _ = release_rx.recv_timeout(Duration::from_secs(2));
                        Ok(Publisher::stub("tok-stale", Arc::clone(&dropped_clone)))
                    },
                )
            });

            started_rx.recv_timeout(Duration::from_secs(1)).unwrap();

            // Reconfigure display while starter is in flight.
            feeds.reconfigure(|| ((), true));
            assert_eq!(*feeds.try_display_generation().unwrap().unwrap(), 1);

            let _ = release_tx.send(());
            let result = starter.join().unwrap();
            assert!(
                matches!(result, Err(error) if error.to_string().contains("display settings changed"))
            );
        });

        assert!(dropped.load(Ordering::Acquire), "stale publisher must be dropped");
        assert!(
            feeds.registry.lock().unwrap().entries.is_empty(),
            "stale publisher must not be re-registered"
        );
    }

    #[test]
    fn display_reconfiguration_excludes_readers_and_only_invalidates_on_change() {
        let feeds = CaptureFeeds::default();
        let output = Output { method: "ddx", index: 0, monitor: 1 };
        feeds
            .registry
            .lock()
            .unwrap()
            .entries
            .insert(output, FeedEntry::Ready(Weak::new()));

        assert_eq!(feeds.reconfigure(|| ("unchanged", false)), "unchanged");
        assert_eq!(*feeds.try_display_generation().unwrap().unwrap(), 0);
        assert!(feeds.registry.lock().unwrap().entries.contains_key(&output));

        let feeds = &feeds;
        thread::scope(|scope| {
            let (send, received) = mpsc::channel();
            let blocked = feeds.reconfigure(|| {
                scope.spawn(move || {
                    let blocked = feeds
                        .try_display_generation()
                        .map(|generation| generation.is_none());
                    let _ = send.send(blocked);
                });
                (received.recv_timeout(Duration::from_secs(1)), true)
            });
            assert!(blocked.unwrap().unwrap());
        });

        assert_eq!(*feeds.try_display_generation().unwrap().unwrap(), 1);
        assert!(feeds.registry.lock().unwrap().entries.is_empty());
    }
}
