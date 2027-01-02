use super::{LeaseCell, DISPLAY_LEASE_TTL};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use uuid::Uuid;

static NEXT_DISPLAY_LEASE_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub(super) struct ActiveDisplayLease {
    pub(super) lease_id: String,
    pub(super) request_id: Option<String>,
    pub(super) generation: u64,
    pub(super) owner: String,
    pub(super) expires_at: Instant,
    pub(super) x11_capture: Option<std::sync::Arc<std::fs::File>>,
    pub(super) headless_mode: Option<(String, u32, u32, u32)>,
}

impl ActiveDisplayLease {
    fn new(owner: &str, request_id: Option<&str>, now: Instant) -> Self {
        let generation = NEXT_DISPLAY_LEASE_GENERATION.fetch_add(1, Ordering::Relaxed);
        Self {
            lease_id: Uuid::new_v4().to_string(),
            request_id: request_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            generation,
            owner: owner.to_string(),
            expires_at: now + DISPLAY_LEASE_TTL,
            x11_capture: None,
            headless_mode: None,
        }
    }

    // Mobile clients do not send lease heartbeats during PLAY. The matching
    // X11 media helper locks this lease's private inode for its lifetime.
    // Replacements use a fresh inode, and exit (including SIGKILL) unlocks it.
    pub(super) fn active(&self, now: Instant) -> bool {
        if self.expires_at > now {
            return true;
        }
        self.x11_capture.as_ref().is_some_and(|file| match file.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => true,
            Ok(()) => {
                let _ = file.unlock();
                false
            }
            Err(_) => false,
        })
    }

    fn matches_caller(
        &self,
        caller: &str,
        lease_id: Option<&str>,
        generation: Option<u64>,
        request_id: Option<&str>,
    ) -> bool {
        if self.owner != caller {
            return false;
        }
        if let Some(id) = lease_id {
            if self.lease_id != id {
                return false;
            }
        }
        if let Some(gen) = generation {
            if self.generation != gen {
                return false;
            }
        }
        if let Some(req_id) = request_id {
            let matches_request =
                self.request_id.as_deref() == Some(req_id) || self.lease_id == req_id;
            if !matches_request {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
pub(super) fn acquire_display_lease(
    leases: &LeaseCell,
    caller: &str,
    request_id: Option<&str>,
    now: Instant,
) -> Option<ActiveDisplayLease> {
    acquire_display_lease_with_policy(leases, caller, request_id, now, false, None)
}

pub(super) fn acquire_display_lease_with_policy(
    leases: &LeaseCell,
    caller: &str,
    request_id: Option<&str>,
    now: Instant,
    allow_takeover: bool,
    headless_mode: Option<(String, u32, u32, u32)>,
) -> Option<ActiveDisplayLease> {
    let mut lease_guard = leases.lock().unwrap_or_else(|e| e.into_inner());
    if lease_guard
        .as_ref()
        .is_some_and(|l| !l.active(now))
    {
        *lease_guard = None;
    }
    if !allow_takeover && lease_guard
        .as_ref()
        .is_some_and(|l| l.owner != caller)
    {
        return None;
    }
    // Same owner supersedes its own stale lease with a fresh lease_id & generation.
    let mut next = ActiveDisplayLease::new(caller, request_id, now);
    next.headless_mode = headless_mode;
    *lease_guard = Some(next.clone());
    Some(next)
}

pub(super) fn release_display_lease(
    leases: &LeaseCell,
    caller: &str,
    lease_id: Option<&str>,
    generation: Option<u64>,
    request_id: Option<&str>,
    now: Instant,
) -> bool {
    let mut lease_guard = leases.lock().unwrap_or_else(|e| e.into_inner());
    if lease_guard
        .as_ref()
        .is_some_and(|l| !l.active(now))
    {
        *lease_guard = None;
        return false;
    }
    if lease_guard
        .as_ref()
        .is_some_and(|l| l.matches_caller(caller, lease_id, generation, request_id))
    {
        *lease_guard = None;
        true
    } else {
        false
    }
}

pub(super) fn renew_display_lease(
    leases: &LeaseCell,
    caller: &str,
    lease_id: Option<&str>,
    generation: Option<u64>,
    request_id: Option<&str>,
    now: Instant,
) -> bool {
    let mut lease_guard = leases.lock().unwrap_or_else(|e| e.into_inner());
    if lease_guard
        .as_ref()
        .is_some_and(|l| !l.active(now))
    {
        *lease_guard = None;
        return false;
    }
    if let Some(lease) = lease_guard
        .as_mut()
        .filter(|l| l.matches_caller(caller, lease_id, generation, request_id))
    {
        lease.expires_at = now + DISPLAY_LEASE_TTL;
        true
    } else {
        false
    }
}

#[test]
fn x11_capture_lock_keeps_only_the_existing_lease_until_encoder_exit() {
    let now = Instant::now();
    let expired = now + DISPLAY_LEASE_TTL;
    let leases: LeaseCell = std::sync::Arc::new(std::sync::Mutex::new(None));
    let lease = acquire_display_lease(&leases, "owner", None, now).unwrap();
    let path = std::env::temp_dir().join(format!("piulink-{}.lock", lease.lease_id));
    let worker = std::fs::File::create_new(&path).unwrap();
    worker.try_lock().unwrap();
    let watch = std::fs::File::open(&path).unwrap();
    leases.lock().unwrap().as_mut().unwrap().x11_capture = Some(std::sync::Arc::new(watch));
    assert!(acquire_display_lease(&leases, "stranger", None, expired).is_none());
    assert!(!release_display_lease(&leases, "stranger", None, None, None, expired));
    drop(worker);
    assert!(acquire_display_lease(&leases, "stranger", None, expired).is_some());
    std::fs::remove_file(path).unwrap();
}

/// Force-releases the active display lease if `owner_filter` is `None` (all peers)
/// or matches the current lease owner's fingerprint (case-insensitive).
pub(super) fn revoke_display_lease(leases: &LeaseCell, owner_filter: Option<&str>) -> bool {
    let mut lease_guard = leases.lock().unwrap_or_else(|e| e.into_inner());
    let should_clear = match (lease_guard.as_ref(), owner_filter) {
        (Some(_), None) => true,
        (Some(lease), Some(fp)) => lease.owner.eq_ignore_ascii_case(fp.trim()),
        (None, _) => false,
    };
    if should_clear {
        *lease_guard = None;
        true
    } else {
        false
    }
}
