//! Active Companion session registry for live revocation & disconnection.
//!
//! Tracks long-lived Companion connections (microphone PCM upgrade streams and
//! streaming file downloads) by peer certificate fingerprint so trust revocation,
//! device removal, or access-password changes immediately abort active sessions.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SessionKind {
    Microphone,
    FileTransfer,
    Terminal,
}

struct RegisteredSession {
    kind: SessionKind,
    owner: Option<String>,
    cancelled: Arc<AtomicBool>,
}

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

fn registry() -> &'static Mutex<HashMap<u64, RegisteredSession>> {
    static INSTANCE: OnceLock<Mutex<HashMap<u64, RegisteredSession>>> = OnceLock::new();
    INSTANCE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(super) struct ActiveSessionGuard {
    id: u64,
    cancelled: Arc<AtomicBool>,
}

impl ActiveSessionGuard {
    pub(super) fn register(kind: SessionKind, owner: Option<&str>) -> Self {
        let id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let cancelled = Arc::new(AtomicBool::new(false));
        let normalized_owner = owner
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase());
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        map.insert(
            id,
            RegisteredSession {
                kind,
                owner: normalized_owner,
                cancelled: Arc::clone(&cancelled),
            },
        );
        Self { id, cancelled }
    }

    pub(super) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl Drop for ActiveSessionGuard {
    fn drop(&mut self) {
        let mut map = registry().lock().unwrap_or_else(|e| e.into_inner());
        map.remove(&self.id);
    }
}

fn matches_owner(entry_owner: Option<&str>, filter: Option<&str>) -> bool {
    match filter {
        None => true,
        Some(target) => entry_owner.is_some_and(|o| o.eq_ignore_ascii_case(target)),
    }
}

/// Signals cancellation on all active sessions of `kind` matching `owner_filter`
/// (`None` disconnects all peers). Returns the number of sessions signalled.
pub(super) fn disconnect_sessions(kind: SessionKind, owner_filter: Option<&str>) -> usize {
    let filter = owner_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase());
    let map = registry().lock().unwrap_or_else(|e| e.into_inner());
    let mut count = 0usize;
    for entry in map.values() {
        if entry.kind == kind && matches_owner(entry.owner.as_deref(), filter.as_deref()) {
            entry.cancelled.store(true, Ordering::Release);
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnect_sessions_filters_by_kind_and_owner() {
        let mic_a = ActiveSessionGuard::register(SessionKind::Microphone, Some("aaaa"));
        let mic_b = ActiveSessionGuard::register(SessionKind::Microphone, Some("bbbb"));
        let file_a = ActiveSessionGuard::register(SessionKind::FileTransfer, Some("AAAA"));

        assert!(!mic_a.is_cancelled());
        assert!(!mic_b.is_cancelled());
        assert!(!file_a.is_cancelled());

        let n = disconnect_sessions(SessionKind::Microphone, Some("AAAA"));
        assert_eq!(n, 1);
        assert!(mic_a.is_cancelled());
        assert!(!mic_b.is_cancelled());
        assert!(!file_a.is_cancelled());

        let n_files = disconnect_sessions(SessionKind::FileTransfer, None);
        assert_eq!(n_files, 1);
        assert!(file_a.is_cancelled());

        let n_all_mic = disconnect_sessions(SessionKind::Microphone, None);
        assert_eq!(n_all_mic, 2);
        assert!(mic_b.is_cancelled());
    }
}
