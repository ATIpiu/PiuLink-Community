use super::{Capture, Mode};
use crate::input::PointerTarget;
use anyhow::{ensure, Context, Result};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

struct Opened {
    output: String,
    mode: Mode,
    method: Option<String>,
}

pub(crate) struct LiveCapture {
    opened: Mutex<Option<Opened>>,
    changes: mpsc::SyncSender<Change>,
}

pub(crate) struct Change {
    next: Capture,
    target: PointerTarget,
    deadline: Instant,
    cancelled: Arc<Mutex<bool>>,
    reply: mpsc::Sender<()>,
}

impl LiveCapture {
    pub fn channel() -> (Arc<Self>, mpsc::Receiver<Change>) {
        let (changes, receive) = mpsc::sync_channel(1);
        (
            Arc::new(Self {
                opened: Mutex::new(None),
                changes,
            }),
            receive,
        )
    }

    pub(super) fn initialized(&self, output: Option<&str>, mode: Mode, method: Option<&str>) {
        *self.opened.lock().unwrap() = Some(Opened {
            output: output.unwrap_or_default().to_owned(),
            mode,
            method: method.map(str::to_owned),
        });
    }

    pub fn select(&self, output: &str) -> Result<()> {
        let mut opened = self
            .opened
            .try_lock()
            .map_err(|_| anyhow::anyhow!("capture change in progress"))?;
        let opened = opened
            .as_mut()
            .context("capture has not produced a frame")?;
        if opened.output == output {
            return Ok(());
        }
        let deadline = Instant::now() + Duration::from_secs(4);
        // Prepare on the management thread while the media thread continues sending the old desktop.
        let (next, target) = Capture::start(
            opened.mode,
            Some(output),
            opened.method.as_deref(),
            Some(deadline),
        )?;
        ensure!(
            next.first.as_ref().is_some_and(|f| f.key),
            "new encoder did not start with a keyframe"
        );
        let (reply, rx) = mpsc::channel();
        let cancelled = Arc::new(Mutex::new(false));
        self.changes
            .try_send(Change {
                next,
                target,
                deadline,
                cancelled: cancelled.clone(),
                reply,
            })
            .map_err(|_| anyhow::anyhow!("media session unavailable"))?;
        if rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_err()
        {
            // Serialize cancellation with the media-thread commit. Once an error
            // is returned a delayed encoder must never change the displayed screen.
            *cancelled.lock().unwrap() = true;
            rx.try_recv().context("capture change was not confirmed")?;
        }
        opened.output = output.to_owned();
        Ok(())
    }
}

impl Change {
    pub(super) fn apply(
        self,
        commit: impl FnOnce(Capture, PointerTarget) -> Result<()>,
    ) -> Result<()> {
        let cancelled = self.cancelled.lock().unwrap();
        if !*cancelled && Instant::now() < self.deadline {
            commit(self.next, self.target)?;
            let _ = self.reply.send(());
        }
        Ok(())
    }
}
