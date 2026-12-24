use super::{CancelOutcome, Registry, Sessions};
use anyhow::{ensure, Context, Result};
use subtle::ConstantTimeEq;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};

pub(super) fn finish_active_session(registry: &std::sync::Weak<Mutex<Registry>>, done: &Arc<AtomicBool>) {
    done.store(true, Ordering::Release);
    if let Some(registry) = registry.upgrade() {
        let retired = {
            let mut registry = registry.lock().unwrap_or_else(|e| e.into_inner());
            registry
                .active
                .iter()
                .position(|active| Arc::ptr_eq(&active.done, done))
                .map(|index| registry.active.swap_remove(index))
        };
        drop(retired);
    }
}

impl Sessions {
    pub fn shutdown(&self) {
        let (listener, media, application) = {
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            registry.stopping = true;
            registry.launching_revoked = true;
            registry.launching_cancel.store(true, Ordering::Release);
            let media: Vec<_> = registry.active().map(|s| {
                s.stop.request();
                s.done.clone()
            }).collect();
            let app = registry.application.as_ref().map(|a| {
                a.stop.store(true, Ordering::Release);
                a.clone()
            });
            (registry.rtsp.take(), media, app)
        };
        drop(listener);
        let deadline = Instant::now() + Duration::from_secs(12);
        while media.iter().any(|s| !s.load(Ordering::Acquire))
            || application.as_ref().is_some_and(|a| !a.done.load(Ordering::Acquire))
        {
            if Instant::now() >= deadline {
                eprintln!("Session shutdown timed out after 12s; proceeding with cleanup");
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let retired = {
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            (std::mem::take(&mut registry.active), registry.application.take())
        };
        drop(retired);
        self.display_modes.close();
    }

    pub fn begin_restart(&self) -> bool {
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        let first = !std::mem::replace(&mut registry.stopping, true);
        registry.launching_revoked = true;
        registry.launching_cancel.store(true, Ordering::Release);
        first
    }

    pub fn can_save_configuration(&self) -> bool {
        let registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        !registry.stopping
            && !registry.launching
            && registry.active().next().is_none()
            && registry.application.as_ref().is_none_or(|a| a.done.load(Ordering::Acquire))
    }

    pub(crate) fn cancel(&self, owner: &[u8], timeout: Duration) -> CancelOutcome {
        let (streams, application, cancelled_launch) = {
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            let application = registry.application.as_ref()
                .filter(|app| !app.done.load(Ordering::Acquire))
                .cloned();
            if application.as_ref().is_some_and(|app| app.owner != owner) ||
                (registry.active().next().is_some() && !registry.active().any(|s| s.owner == owner)) ||
                (registry.launching && registry.launching_owner.as_deref().is_some_and(|o| o != owner))
            {
                return CancelOutcome::NotOwner;
            }
            let cancelled_launch = registry.launching && registry.launching_owner.as_deref() == Some(owner);
            if cancelled_launch {
                registry.launching_revoked = true;
                registry.launching_cancel.store(true, Ordering::Release);
            }
            let streams = registry.active().filter(|s| s.owner == owner).map(|s| {
                s.stop.request();
                s.done.clone()
            }).collect::<Vec<_>>();
            if let Some(app) = application.as_ref() {
                app.stop.store(true, Ordering::Release);
            }
            (streams, application, cancelled_launch)
        };
        // Moonlight reads currentgame immediately after a successful cancel.
        // Wait for the original workers, leaving the registry free for cleanup.
        let deadline = Instant::now() + timeout;
        while streams.iter().any(|done| !done.load(Ordering::Acquire)) ||
            application.as_ref().is_some_and(|app| !app.done.load(Ordering::Acquire)) ||
            (cancelled_launch && self.registry.lock().unwrap_or_else(|e| e.into_inner()).launching)
        {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return CancelOutcome::StillStopping;
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
        CancelOutcome::Finished
    }
    /// Stops all active sessions and any running application on behalf of any
    /// mTLS-authenticated paired client (required for cross-device "结束旧会话并连接" takeover).
    pub(crate) fn cancel_any(&self, timeout: Duration) -> CancelOutcome {
        let (streams, application, cancelled_launch) = {
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            let cancelled_launch = registry.launching;
            if cancelled_launch {
                registry.launching_revoked = true;
            }
            let application = registry
                .application
                .as_ref()
                .filter(|app| !app.done.load(Ordering::Acquire));
            let streams = registry
                .active()
                .map(|s| {
                    s.stop.request();
                    s.done.clone()
                })
                .collect::<Vec<_>>();
            if let Some(app) = application {
                app.stop.store(true, Ordering::Release);
            }
            (streams, application.cloned(), cancelled_launch)
        };
        let deadline = Instant::now() + timeout;
        while streams.iter().any(|done| !done.load(Ordering::Acquire))
            || application
                .as_ref()
                .is_some_and(|app| !app.done.load(Ordering::Acquire))
            || (cancelled_launch && self.registry.lock().unwrap_or_else(|e| e.into_inner()).launching)
        {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return CancelOutcome::StillStopping;
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
        CancelOutcome::Finished
    }

    pub fn stop_clients(&self, revoked: impl Fn(&[u8]) -> bool) {
        let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        if registry.launching_owner.as_deref().is_some_and(&revoked) {
            registry.launching_revoked = true;
        }
        if let Some(app) = registry.application.as_ref().filter(|app| revoked(&app.owner)) {
            app.stop.store(true, Ordering::Release);
        }
        for active in registry.active().filter(|active| revoked(&active.owner)) {
            active.stop.request();
        }
    }

    pub fn close_retained(&self) -> bool {
        let (streams, app) = {
            let state = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            let streams = state.active().map(|s| {
                s.stop.request();
                s.done.clone()
            }).collect::<Vec<_>>();
            let app = state.application.as_ref().map(|a| {
                a.stop.store(true, Ordering::Release);
                a.clone()
            });
            (streams, app)
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while (streams.iter().any(|done| !done.load(Ordering::Acquire)) ||
            app.as_ref().is_some_and(|a| !a.done.load(Ordering::Acquire))) &&
            Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(20));
        }
        streams.iter().all(|done| done.load(Ordering::Acquire)) &&
            app.as_ref().is_none_or(|app| app.done.load(Ordering::Acquire))
    }
    pub fn with_live_capture<T>(
        &self,
        id: &str,
        owner: &[u8; 32],
        action: impl FnOnce(&crate::media::LiveCapture) -> Result<T>,
    ) -> Result<T> {
        use sha2::{Digest, Sha256};
        let active_capture = || {
            let registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            let mut sessions = registry.active();
            let active = sessions.next()?;
            (sessions.next().is_none()
                && active
                    .lease
                    .as_deref()
                    .is_some_and(|lease| lease.eq_ignore_ascii_case(id))
                && active.playing.load(Ordering::Acquire)
                && !active.stop.flag().load(Ordering::Acquire)
                && bool::from(<[u8; 32]>::from(Sha256::digest(&active.owner)).ct_eq(owner)))
                .then(|| active.live.clone())
        };
        let live = active_capture().context("no matching active display session")?;
        let result = action(&live)?;
        ensure!(
            active_capture().is_some_and(|current| Arc::ptr_eq(&current, &live)),
            "display session ended"
        );
        Ok(result)
    }

    pub fn is_stopping(&self) -> bool {
        self.registry.lock().unwrap_or_else(|e| e.into_inner()).stopping
    }

    pub fn can_share_desktop(&self) -> bool {
        let state = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping || state.launching {
            return false;
        }
        let Some(current) = state.active().next() else {
            return false;
        };
        if state
            .application
            .as_ref()
            .is_some_and(|a| !a.done.load(Ordering::Acquire))
        {
            return false;
        }
        if state.active().any(|s| {
            !s.playing.load(Ordering::Acquire) || s.stop.flag().load(Ordering::Acquire)
        }) {
            return false;
        }
        current.desktop.as_ref().and_then(Weak::upgrade).is_some()
    }

    pub fn display_busy(&self, owner: &[u8; 32]) -> bool {
        use sha2::{Digest, Sha256};
        let state = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        state.stopping
            || state.active().any(|active| {
                active.playing.load(Ordering::Acquire)
                    || !bool::from(<[u8; 32]>::from(Sha256::digest(&active.owner)).ct_eq(owner))
            })
            || state.application.as_ref().is_some_and(|a| {
                !a.done.load(Ordering::Acquire)
                    && (a.stop.load(Ordering::Acquire)
                        || !bool::from(<[u8; 32]>::from(Sha256::digest(&a.owner)).ct_eq(owner)))
            })
    }
}
