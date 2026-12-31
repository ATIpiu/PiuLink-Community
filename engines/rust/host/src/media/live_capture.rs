use super::{Capture, Mode, RateRequest};
use crate::input::PointerTarget;
use anyhow::{ensure, Context, Result};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Opened {
    output: Option<String>,
    mode: Mode,
    method: Option<String>,
    adapter: Option<String>,
    feeds: Option<Arc<crate::shared_capture::CaptureFeeds>>,
}

pub(crate) struct LiveCapture {
    opened: Mutex<Option<Opened>>,
    changes: mpsc::SyncSender<Change>,
    changing: Mutex<()>,
    topology_hold_until: Mutex<Option<Instant>>,
}

pub(crate) enum Change {
    Replace(Replacement),
    Rate {
        request: RateRequest,
        reply: mpsc::Sender<Result<bool>>,
    },
}
pub(crate) struct Replacement {
    next: Capture,
    mode: Mode,
    target: PointerTarget,
    deadline: Instant,
    cancelled: Arc<Mutex<bool>>,
    reply: mpsc::Sender<()>,
    display_generation: u64,
}

impl LiveCapture {
    pub fn channel() -> (Arc<Self>, mpsc::Receiver<Change>) {
        let (changes, receive) = mpsc::sync_channel(1);
        (
            Arc::new(Self {
                opened: Mutex::new(None),
                changes,
                changing: Mutex::new(()),
                topology_hold_until: Mutex::new(None),
            }),
            receive,
        )
    }

    pub fn set_topology_hold(&self, duration: Option<Duration>) {
        let until = duration
            .filter(|d| !d.is_zero())
            .map(|d| Instant::now() + d.min(Duration::from_secs(8)));
        *self.topology_hold_until.lock().unwrap_or_else(|e| e.into_inner()) = until;
    }

    pub fn clear_topology_hold(&self) -> bool {
        self.topology_hold_until
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .is_some_and(|until| Instant::now() < until)
    }

    pub fn topology_hold_active(&self) -> bool {
        let mut guard = self.topology_hold_until.lock().unwrap_or_else(|e| e.into_inner());
        match *guard {
            Some(until) if Instant::now() < until => true,
            Some(_) => {
                *guard = None;
                false
            }
            None => false,
        }
    }

    pub(super) fn initialized(
        &self,
        output: Option<&str>,
        mode: Mode,
        method: Option<&str>,
        adapter: Option<&str>,
        feeds: Option<&Arc<crate::shared_capture::CaptureFeeds>>,
    ) {
        *self.opened.lock().unwrap_or_else(|e| e.into_inner()) = Some(Opened {
            output: output.map(str::to_owned),
            mode,
            method: method.map(str::to_owned),
            adapter: adapter.map(str::to_owned),
            feeds: feeds.cloned(),
        });
    }

    fn current(&self) -> Result<Opened> {
        self.opened
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .context("capture has not produced a frame")
    }

    pub fn video_size(&self) -> Result<(u32, u32, u32)> {
        let mode = self.current()?.mode;
        Ok((mode.width, mode.height, mode.fps))
    }

    pub(super) fn bitrate(&self) -> Option<u32> {
        self.opened
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|capture| capture.mode.bitrate_kbps)
    }

    fn lock_change(&self, timeout: Duration) -> Result<std::sync::MutexGuard<'_, ()>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Ok(guard) = self.changing.try_lock() {
                return Ok(guard);
            }
            ensure!(Instant::now() < deadline, "capture change in progress");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn current_within(&self, timeout: Duration) -> Result<Opened> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(opened) = self.opened.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                return Ok(opened);
            }
            if Instant::now() >= deadline {
                return self.current();
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    pub fn resize(&self, width: u32, height: u32, fps: u32) -> Result<(u32, u32, u32)> {
        let width = width & !1;
        let height = height & !1;
        ensure!(
            (320..=8192).contains(&width)
                && (240..=8192).contains(&height)
                && (fps == 0 || (15..=480).contains(&fps)),
            "invalid encoder dimensions or frame rate"
        );
        let _was_held = self.clear_topology_hold();
        let _change = self.lock_change(Duration::from_secs(4))?;
        let mut opened = self.current_within(Duration::from_secs(3))?;
        let mode = &mut opened.mode;
        if mode.width != width || mode.height != height || (fps != 0 && mode.fps != fps) {
            let (prev_w, prev_h, prev_fps) = (mode.width, mode.height, mode.fps);
            mode.width = width;
            mode.height = height;
            if fps != 0 && fps != mode.fps {
                mode.fps = fps;
                mode.rate = crate::frame_rate::FrameRate::negotiated(fps, 0);
            }
            eprintln!(
                "Video capture mode updated: {prev_w}x{prev_h}@{prev_fps} -> {}x{}@{}",
                mode.width, mode.height, mode.fps
            );
            self.replace(opened, Duration::from_secs(10))?;
        }
        self.video_size()
    }

    pub fn select(&self, output: &str) -> Result<()> {
        self.select_with_mode(output, 0, 0, 0).map(|_| ())
    }

    pub fn select_with_mode(
        &self,
        output: &str,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<(u32, u32, u32)> {
        let width = width & !1;
        let height = height & !1;
        ensure!(
            (width == 0 && height == 0)
                || ((320..=8192).contains(&width) && (240..=8192).contains(&height)),
            "invalid encoder dimensions"
        );
        ensure!(fps == 0 || (15..=480).contains(&fps), "invalid encoder frame rate");
        let was_held = self.clear_topology_hold();
        let _change = self.lock_change(Duration::from_secs(4))?;
        let mut opened = self.current_within(Duration::from_secs(3))?;
        let output_changed = opened.output.as_deref() != Some(output);
        let size_changed = width > 0 && height > 0
            && (opened.mode.width != width || opened.mode.height != height);
        let fps_changed = fps > 0 && opened.mode.fps != fps;
        if was_held || output_changed || size_changed || fps_changed {
            opened.output = Some(output.to_owned());
            if width > 0 && height > 0 {
                opened.mode.width = width;
                opened.mode.height = height;
            }
            if fps > 0 && opened.mode.fps != fps {
                opened.mode.fps = fps;
                opened.mode.rate = crate::frame_rate::FrameRate::negotiated(fps, 0);
            }
            eprintln!(
                "Video capture switch: output={output} mode={}x{}@{}",
                opened.mode.width, opened.mode.height, opened.mode.fps
            );
            self.replace(opened, Duration::from_secs(10))?;
        }
        self.video_size()
    }

    pub(super) fn change_rate(&self, request: RateRequest) -> Result<()> {
        let _change = self
            .changing
            .try_lock()
            .map_err(|_| anyhow::anyhow!("capture change in progress"))?;
        let mut opened = self.current()?;
        if !opened.mode.adaptive && request == RateRequest::Manual(opened.mode.bitrate_kbps) {
            return Ok(());
        }
        let (reply, result) = mpsc::channel();
        self.changes
            .try_send(Change::Rate { request, reply })
            .map_err(|_| anyhow::anyhow!("media session unavailable"))?;
        let native = result
            .recv_timeout(Duration::from_secs(5))
            .context("encoder left the session or timed out")??;
        match request {
            RateRequest::Manual(kbps) => opened.mode.set_bitrate(kbps),
            RateRequest::Adaptive(on) => {
                ensure!(native, "encoder does not support content adaptation");
                opened.mode.adaptive = on;
            }
        }
        if native {
            *self.opened.lock().unwrap_or_else(|e| e.into_inner()) = Some(opened);
        } else {
            self.replace(opened, Duration::from_secs(10))?;
        }
        Ok(())
    }

    fn replace(&self, opened: Opened, timeout: Duration) -> Result<()> {
        self.replace_before(opened, Instant::now() + timeout)
    }

    pub(super) fn recover(&self, deadline: Instant, display_changed: bool) -> Result<()> {
        if self.topology_hold_active() {
            return Ok(());
        }
        let _change = self
            .changing
            .try_lock()
            .map_err(|_| anyhow::anyhow!("capture change in progress"))?;
        let opened = self.current()?;
        ensure!(display_changed || opened.output.is_some(), "capture has no stable display identity");
        let secure_desktop = crate::media::secure_desktop_active();
        let mut last_err = match self.replace_before(opened.clone(), deadline) {
            Ok(()) => return Ok(()),
            Err(err) => err,
        };
        if !secure_desktop
            && opened.output.is_some()
            && crate::display::capture_target(opened.output.as_deref(), opened.adapter.as_deref())
                .ok()
                .flatten()
                .is_none()
        {
            // The previously pinned output (e.g. a virtual display that reset or was
            // torn down mid-session) is no longer active. Fall back to the active
            // primary display instead of retrying a missing output until session death.
            let fallback = Opened {
                output: None,
                ..opened.clone()
            };
            match self.replace_before(fallback, deadline) {
                Ok(()) => return Ok(()),
                Err(err) => last_err = err,
            }
        }
        if secure_desktop {
            const MAX_SECURE_DESKTOP_RETRIES: u32 = 8;
            let fallback = Opened {
                output: None,
                ..opened.clone()
            };
            let mut retry_interval = Duration::from_millis(250);
            let mut retries = 0u32;
            while Instant::now() < deadline && retries < MAX_SECURE_DESKTOP_RETRIES {
                retries += 1;
                if opened.output.is_some() {
                    match self.replace_before_as(fallback.clone(), opened.clone(), deadline) {
                        Ok(()) => return Ok(()),
                        Err(err) => last_err = err,
                    }
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                std::thread::sleep(remaining.min(retry_interval));
                retry_interval = (retry_interval * 2).min(Duration::from_secs(2));
                if Instant::now() >= deadline {
                    break;
                }
                match self.replace_before(opened.clone(), deadline) {
                    Ok(()) => return Ok(()),
                    Err(err) => last_err = err,
                }
            }
        }
        Err(last_err)
    }

    fn replace_before(&self, opened: Opened, deadline: Instant) -> Result<()> {
        self.replace_before_as(opened.clone(), opened, deadline)
    }

    fn replace_before_as(&self, start_with: Opened, record_as: Opened, deadline: Instant) -> Result<()> {
        ensure!(Instant::now() < deadline, "capture change expired");
        let (next, target, display_generation) = {
            // Do not keep this guard while waiting for the media-thread acknowledgement.
            let generation = match &start_with.feeds {
                Some(feeds) => Some(feeds.try_display_generation()?.context("display settings are changing")?),
                None => None,
            };
            let (next, target) = Capture::start(
                start_with.mode,
                start_with.output.as_deref(),
                start_with.method.as_deref(),
                start_with.adapter.as_deref(),
                Some(deadline),
                start_with.feeds.as_ref(),
            )?;
            (next, target, generation.as_deref().copied().unwrap_or_default())
        };
        ensure!(
            next.first.as_ref().is_some_and(|f| f.key),
            "new encoder did not start with a keyframe"
        );
        let (reply, rx) = mpsc::channel();
        let cancelled = Arc::new(Mutex::new(false));
        self.changes
            .try_send(Change::Replace(Replacement {
                next,
                mode: start_with.mode,
                target,
                deadline,
                cancelled: cancelled.clone(),
                reply,
                display_generation,
            }))
            .map_err(|_| anyhow::anyhow!("media session unavailable"))?;
        if rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_err()
        {
            // Serialize cancellation with the media-thread commit. Once an error
            // is returned a delayed encoder must never change the displayed screen.
            *cancelled.lock().unwrap_or_else(|e| e.into_inner()) = true;
            rx.try_recv().context("capture change was not confirmed")?;
        }
        *self.opened.lock().unwrap_or_else(|e| e.into_inner()) = Some(record_as);
        Ok(())
    }
}

impl Replacement {
    pub(super) fn apply(
        self,
        display_generation: u64,
        commit: impl FnOnce(Capture, PointerTarget, Mode) -> Result<()>,
    ) -> Result<()> {
        let cancelled = self.cancelled.lock().unwrap_or_else(|e| e.into_inner());
        if !*cancelled && Instant::now() < self.deadline && self.display_generation == display_generation {
            if let Some(id) = self.next.output_id.as_deref() {
                let same_monitor = crate::display::capture_target(Some(id), None)
                    .is_ok_and(|output| {
                        output.is_some_and(|(_, target)| {
                            target.desc.Monitor.0 as usize == self.target.monitor
                        })
                    });
                if !same_monitor {
                    eprintln!("Display changed before the capture replacement was committed");
                    return Ok(());
                }
            }
            commit(self.next, self.target, self.mode)?;
            let _ = self.reply.send(());
        }
        Ok(())
    }
}
