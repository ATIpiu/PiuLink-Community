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
            let removed = registry
                .active
                .iter()
                .position(|active| Arc::ptr_eq(&active.done, done))
                .map(|index| registry.active.remove(index));
            if removed.as_ref().is_some_and(|s| s.is_primary)
                && !registry
                    .active
                    .iter()
                    .any(|s| !s.done.load(Ordering::Acquire) && s.is_primary)
            {
                if let Some(next_primary) = registry
                    .active
                    .iter_mut()
                    .find(|s| !s.done.load(Ordering::Acquire))
                {
                    next_primary.is_primary = true;
                }
            }
            removed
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
    /// Stops only the calling client's session(s) (optionally narrowed by `session_id`),
    /// leaving other active sessions and any running application intact when peers remain.
    /// If the primary session disconnects while secondaries remain, promotes the earliest
    /// remaining secondary to primary.
    pub(crate) fn cancel_caller(
        &self,
        owner: &[u8],
        session_id: Option<&str>,
        timeout: Duration,
    ) -> CancelOutcome {
        let (streams, stopped_application, cancelled_launch) = {
            let mut registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
            let application = registry
                .application
                .as_ref()
                .filter(|app| !app.done.load(Ordering::Acquire))
                .cloned();
            let sid = session_id.map(str::trim).filter(|s| !s.is_empty());
            let matched_indices: Vec<usize> = registry
                .active
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    !s.done.load(Ordering::Acquire)
                        && s.owner == owner
                        && sid.is_none_or(|target| {
                            s.session_id.eq_ignore_ascii_case(target)
                                || s.lease
                                    .as_deref()
                                    .is_some_and(|l| l.eq_ignore_ascii_case(target))
                        })
                })
                .map(|(i, _)| i)
                .collect();

            let cancelled_launch =
                registry.launching && registry.launching_owner.as_deref() == Some(owner);
            if cancelled_launch {
                registry.launching_revoked = true;
                registry.launching_cancel.store(true, Ordering::Release);
            }

            if matched_indices.is_empty() && !cancelled_launch {
                let any_active = registry.active().next().is_some();
                if any_active {
                    return CancelOutcome::NotOwner;
                }
                if let Some(app) = application {
                    if app.owner != owner {
                        return CancelOutcome::NotOwner;
                    }
                    app.stop.store(true, Ordering::Release);
                    (Vec::new(), Some(app), false)
                } else {
                    return CancelOutcome::Finished;
                }
            } else {
                let remaining_others = registry
                    .active
                    .iter()
                    .enumerate()
                    .any(|(i, s)| !s.done.load(Ordering::Acquire) && !matched_indices.contains(&i));
                let mut matched_primary = false;
                let mut streams = Vec::with_capacity(matched_indices.len());
                for &idx in &matched_indices {
                    let s = &mut registry.active[idx];
                    if s.is_primary {
                        matched_primary = true;
                        s.is_primary = false;
                    }
                    s.stop.request();
                    streams.push(s.done.clone());
                }
                if remaining_others && matched_primary {
                    if let Some(next_primary) = registry
                        .active
                        .iter_mut()
                        .enumerate()
                        .find(|(i, s)| {
                            !s.done.load(Ordering::Acquire) && !matched_indices.contains(i)
                        })
                        .map(|(_, s)| s)
                    {
                        next_primary.is_primary = true;
                    }
                }
                let stopped_app = if !remaining_others {
                    application
                        .filter(|app| matched_primary || app.owner == owner)
                        .inspect(|app| {
                            app.stop.store(true, Ordering::Release);
                        })
                } else {
                    None
                };
                (streams, stopped_app, cancelled_launch)
            }
        };
        let deadline = Instant::now() + timeout;
        while streams.iter().any(|done| !done.load(Ordering::Acquire))
            || stopped_application
                .as_ref()
                .is_some_and(|app| !app.done.load(Ordering::Acquire))
            || (cancelled_launch
                && self
                    .registry
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .launching)
        {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return CancelOutcome::StillStopping;
            }
            thread::sleep(remaining.min(Duration::from_millis(10)));
        }
        CancelOutcome::Finished
    }

    pub(crate) fn is_sole_active_primary(&self, owner: &[u8]) -> bool {
        let registry = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        let mut active = registry.active();
        let Some(first) = active.next() else {
            return registry
                .application
                .as_ref()
                .filter(|a| !a.done.load(Ordering::Acquire))
                .is_none_or(|a| a.owner == owner);
        };
        active.next().is_none() && first.is_primary && first.owner == owner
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
            let found = registry
                .active()
                .find(|active| {
                    active.is_primary
                        && active
                            .lease
                            .as_deref()
                            .is_some_and(|lease| lease.eq_ignore_ascii_case(id))
                        && active.playing.load(Ordering::Acquire)
                        && !active.stop.flag().load(Ordering::Acquire)
                        && bool::from(<[u8; 32]>::from(Sha256::digest(&active.owner)).ct_eq(owner))
                })
                .map(|active| active.live.clone());
            found
        };
        let live = active_capture().context("no matching active display session")?;
        let result = action(&live)?;
        ensure!(
            active_capture().is_some_and(|current| Arc::ptr_eq(&current, &live)),
            "display session ended"
        );
        Ok(result)
    }

    pub fn active_output(&self) -> Option<String> {
        let state = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        let output = state
            .active()
            .find(|s| s.is_primary)
            .or_else(|| state.active().next())
            .and_then(|s| s.output.clone());
        output
    }

    pub fn update_active_output(&self, id: &str, output: &str) {
        let mut state = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        for active in state.active.iter_mut() {
            if !active.done.load(Ordering::Acquire)
                && (active.is_primary
                    || active
                        .lease
                        .as_deref()
                        .is_some_and(|lease| lease.eq_ignore_ascii_case(id)))
            {
                active.output = Some(output.to_owned());
            }
        }
    }

    pub fn is_stopping(&self) -> bool {
        self.registry.lock().unwrap_or_else(|e| e.into_inner()).stopping
    }

    pub fn share_desktop_block_reason(&self) -> Option<&'static str> {
        let state = self.registry.lock().unwrap_or_else(|e| e.into_inner());
        if state.stopping {
            return Some("stopping");
        }
        if state.launching {
            return Some("launching");
        }
        let active_count = state.active().count();
        if active_count == 0 {
            return Some("no_active_session");
        }
        if active_count >= super::MAX_SHARED_SESSIONS {
            return Some("max_shared_sessions_reached");
        }
        let Some(current) = state
            .active()
            .find(|s| s.is_primary)
            .or_else(|| state.active().next())
        else {
            return Some("no_active_session");
        };
        if state.active().any(|s| s.stop.flag().load(Ordering::Acquire)) {
            return Some("session_stopping");
        }
        if state.active().any(|s| !s.playing.load(Ordering::Acquire)) {
            return Some("session_not_playing");
        }
        if current.desktop.as_ref().and_then(Weak::upgrade).is_none() {
            return Some("no_shared_desktop_handle");
        }
        None
    }

    #[cfg(test)]
    pub fn can_share_desktop(&self) -> bool {
        self.share_desktop_block_reason().is_none()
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
