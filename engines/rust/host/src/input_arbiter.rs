use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex, OnceLock,
};
use std::time::{Duration, Instant};

/// Default sliding lease window for Neko-style implicit KBM hosting (1500 ms).
pub const DEFAULT_IMPLICIT_LEASE_TIMEOUT: Duration = Duration::from_millis(1500);

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

/// Allocate a process-wide unique, monotonically increasing non-zero session identifier.
pub fn next_session_id() -> u64 {
    NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed)
}

/// Keyboard / mouse / touch arbitration policy across concurrent sessions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KbmMode {
    /// Neko Implicit Hosting: the active session holds a sliding lease for `timeout`.
    /// Any other permitted session may take over atomically once the lease expires.
    ImplicitLease { timeout: Duration },
    /// Only the designated primary session may inject KBM input.
    ExplicitPrimaryOnly,
}

impl Default for KbmMode {
    fn default() -> Self {
        Self::ImplicitLease {
            timeout: DEFAULT_IMPLICIT_LEASE_TIMEOUT,
        }
    }
}

/// Decision returned by [`InputArbiter::check_kbm`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseDecision {
    /// Caller owns the lease and may inject input immediately.
    Allow,
    /// Ownership transitioned away from `previous_session`.
    /// Caller MUST release all held keys and mouse buttons of `previous_session`
    /// before injecting the new holder's input (and must not inject if its own
    /// permission was revoked).
    SwitchFrom { previous_session: u64 },
    /// Input must be dropped; another session currently holds the lease or caller is not permitted.
    Deny,
}

/// Process-wide keyboard/mouse/touch input arbiter implementing Neko Implicit Hosting
/// and explicit primary-only control modes.
#[derive(Debug)]
pub struct InputArbiter {
    mode: KbmMode,
    holder: Option<u64>,
    last_activity: Option<Instant>,
}

impl Default for InputArbiter {
    fn default() -> Self {
        Self::new(KbmMode::default())
    }
}

impl InputArbiter {
    pub fn new(mode: KbmMode) -> Self {
        Self {
            mode,
            holder: None,
            last_activity: None,
        }
    }

    #[allow(dead_code)]
    pub fn mode(&self) -> KbmMode {
        self.mode
    }

    #[allow(dead_code)]
    pub fn set_mode(&mut self, mode: KbmMode) {
        self.mode = mode;
    }

    #[allow(dead_code)]
    pub fn holder(&self) -> Option<u64> {
        self.holder
    }

    /// Release KBM ownership if `session_id` is the current holder.
    /// Returns `true` if `session_id` was the holder and has been cleared.
    pub fn release_session(&mut self, session_id: u64) -> bool {
        if self.holder == Some(session_id) {
            self.holder = None;
            self.last_activity = None;
            true
        } else {
            false
        }
    }

    /// Evaluate whether `session_id` may inject KBM input at `now`.
    pub fn check_kbm(
        &mut self,
        session_id: u64,
        is_primary: bool,
        allowed_by_perm: bool,
        now: Instant,
    ) -> LeaseDecision {
        if !allowed_by_perm {
            if self.holder == Some(session_id) {
                self.holder = None;
                self.last_activity = None;
                return LeaseDecision::SwitchFrom {
                    previous_session: session_id,
                };
            }
            return LeaseDecision::Deny;
        }

        match self.mode {
            KbmMode::ExplicitPrimaryOnly => {
                if !is_primary {
                    return LeaseDecision::Deny;
                }
                match self.holder {
                    None => {
                        self.holder = Some(session_id);
                        self.last_activity = Some(now);
                        LeaseDecision::Allow
                    }
                    Some(current) if current == session_id => {
                        self.last_activity = Some(now);
                        LeaseDecision::Allow
                    }
                    Some(previous_session) => {
                        self.holder = Some(session_id);
                        self.last_activity = Some(now);
                        LeaseDecision::SwitchFrom { previous_session }
                    }
                }
            }
            KbmMode::ImplicitLease { timeout } => match self.holder {
                None => {
                    self.holder = Some(session_id);
                    self.last_activity = Some(now);
                    LeaseDecision::Allow
                }
                Some(current) if current == session_id => {
                    self.last_activity = Some(now);
                    LeaseDecision::Allow
                }
                Some(previous_session) => {
                    let expired = self
                        .last_activity
                        .is_none_or(|last| now.saturating_duration_since(last) >= timeout);
                    if expired {
                        self.holder = Some(session_id);
                        self.last_activity = Some(now);
                        LeaseDecision::SwitchFrom { previous_session }
                    } else {
                        LeaseDecision::Deny
                    }
                }
            },
        }
    }
}

/// Process-wide pool allocating distinct host gamepad slots across concurrent sessions
/// (Sunshine-style global gamepad pool), preventing multiple clients from colliding on slot 0.
#[derive(Debug)]
pub struct GlobalGamepadPool {
    slots: Mutex<[Option<(u64, usize)>; Self::MAX_PADS]>,
}

impl Default for GlobalGamepadPool {
    fn default() -> Self {
        Self::new()
    }
}

impl GlobalGamepadPool {
    pub const MAX_PADS: usize = 4;

    pub const fn new() -> Self {
        Self {
            slots: Mutex::new([None; Self::MAX_PADS]),
        }
    }

    /// Acquire a host gamepad slot (`0..MAX_PADS`) for `(session_id, client_pad_index)`.
    ///
    /// Idempotent: repeated calls for the same `(session_id, client_pad_index)` return the
    /// already-assigned host slot. Different sessions requesting `client_pad_index = 0` are
    /// assigned distinct free host slots instead of colliding on slot 0.
    pub fn acquire(&self, session_id: u64, client_pad_index: usize) -> Option<usize> {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let key = (session_id, client_pad_index);
        if let Some(existing) = slots.iter().position(|slot| *slot == Some(key)) {
            return Some(existing);
        }
        let free = slots.iter().position(|slot| slot.is_none())?;
        slots[free] = Some(key);
        Some(free)
    }

    /// Release the host gamepad slot assigned to `(session_id, client_pad_index)`, if any.
    pub fn release(&self, session_id: u64, client_pad_index: usize) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let key = (session_id, client_pad_index);
        for slot in slots.iter_mut() {
            if *slot == Some(key) {
                *slot = None;
            }
        }
    }

    /// Release all host gamepad slots held by `session_id` (e.g. on disconnect).
    pub fn release_session(&self, session_id: u64) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        for slot in slots.iter_mut() {
            if matches!(*slot, Some((sid, _)) if sid == session_id) {
                *slot = None;
            }
        }
    }

    /// Inspect the current host slot assigned to `(session_id, client_pad_index)`.
    #[allow(dead_code)]
    pub fn slot_of(&self, session_id: u64, client_pad_index: usize) -> Option<usize> {
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let key = (session_id, client_pad_index);
        slots.iter().position(|slot| *slot == Some(key))
    }
}

/// Process-wide shared KBM [`InputArbiter`].
pub fn global_input_arbiter() -> &'static Mutex<InputArbiter> {
    static ARBITER: OnceLock<Mutex<InputArbiter>> = OnceLock::new();
    ARBITER.get_or_init(|| Mutex::new(InputArbiter::default()))
}

/// Process-wide shared [`GlobalGamepadPool`].
pub fn global_gamepad_pool() -> &'static GlobalGamepadPool {
    static POOL: OnceLock<GlobalGamepadPool> = OnceLock::new();
    POOL.get_or_init(GlobalGamepadPool::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implicit_lease_holds_for_1500ms_denies_second_then_switches_atomically() {
        let mut arbiter = InputArbiter::default();
        assert_eq!(
            arbiter.mode(),
            KbmMode::ImplicitLease {
                timeout: Duration::from_millis(1500)
            }
        );

        let t0 = Instant::now();
        // Session 1 acquires lease.
        assert_eq!(arbiter.check_kbm(1, true, true, t0), LeaseDecision::Allow);
        assert_eq!(arbiter.holder(), Some(1));

        // Session 2 is denied while within the 1500ms lease window.
        assert_eq!(
            arbiter.check_kbm(2, false, true, t0 + Duration::from_millis(500)),
            LeaseDecision::Deny
        );
        assert_eq!(arbiter.holder(), Some(1));

        // Session 1 activity slides the lease window forward.
        let t1 = t0 + Duration::from_millis(1000);
        assert_eq!(arbiter.check_kbm(1, true, true, t1), LeaseDecision::Allow);

        // 1499ms after t1: still held by Session 1.
        assert_eq!(
            arbiter.check_kbm(2, false, true, t1 + Duration::from_millis(1499)),
            LeaseDecision::Deny
        );
        assert_eq!(arbiter.holder(), Some(1));

        // At 1500ms after t1: Session 2 takes over atomically with SwitchFrom { previous_session: 1 }.
        let t2 = t1 + Duration::from_millis(1500);
        assert_eq!(
            arbiter.check_kbm(2, false, true, t2),
            LeaseDecision::SwitchFrom {
                previous_session: 1
            }
        );
        assert_eq!(arbiter.holder(), Some(2));

        // Subsequent input from Session 2 is allowed and holds off Session 1.
        assert_eq!(
            arbiter.check_kbm(2, false, true, t2 + Duration::from_millis(100)),
            LeaseDecision::Allow
        );
        assert_eq!(
            arbiter.check_kbm(1, true, true, t2 + Duration::from_millis(200)),
            LeaseDecision::Deny
        );
    }

    #[test]
    fn explicit_primary_only_allows_primary_and_switches_when_primary_takes_over() {
        let mut arbiter = InputArbiter::default();
        let t0 = Instant::now();

        // Non-primary Session 2 acquires lease under default ImplicitLease.
        assert_eq!(arbiter.check_kbm(2, false, true, t0), LeaseDecision::Allow);
        assert_eq!(arbiter.holder(), Some(2));

        // Switch mode to ExplicitPrimaryOnly.
        arbiter.set_mode(KbmMode::ExplicitPrimaryOnly);

        // Non-primary Session 2 is now denied.
        assert_eq!(
            arbiter.check_kbm(2, false, true, t0 + Duration::from_millis(50)),
            LeaseDecision::Deny
        );

        // Primary Session 1 immediately takes over even within 1500ms, returning SwitchFrom(2).
        assert_eq!(
            arbiter.check_kbm(1, true, true, t0 + Duration::from_millis(60)),
            LeaseDecision::SwitchFrom {
                previous_session: 2
            }
        );
        assert_eq!(arbiter.holder(), Some(1));

        // Primary continues to be allowed; non-primary stays denied even after 10 seconds.
        assert_eq!(
            arbiter.check_kbm(1, true, true, t0 + Duration::from_millis(70)),
            LeaseDecision::Allow
        );
        assert_eq!(
            arbiter.check_kbm(2, false, true, t0 + Duration::from_secs(10)),
            LeaseDecision::Deny
        );
    }

    #[test]
    fn revoking_permission_on_current_holder_returns_switch_from_and_clears_holder() {
        let mut arbiter = InputArbiter::default();
        let t0 = Instant::now();

        assert_eq!(arbiter.check_kbm(10, true, true, t0), LeaseDecision::Allow);
        assert_eq!(arbiter.holder(), Some(10));

        // Non-holder without permission is simply denied.
        assert_eq!(
            arbiter.check_kbm(20, false, false, t0 + Duration::from_millis(10)),
            LeaseDecision::Deny
        );
        assert_eq!(arbiter.holder(), Some(10));

        // Revoking permission on the current holder clears holder and signals SwitchFrom
        // so caller releases held keys/buttons.
        assert_eq!(
            arbiter.check_kbm(10, true, false, t0 + Duration::from_millis(20)),
            LeaseDecision::SwitchFrom {
                previous_session: 10
            }
        );
        assert_eq!(arbiter.holder(), None);

        // Another permitted session can now acquire immediately without waiting 1500ms.
        assert_eq!(
            arbiter.check_kbm(20, false, true, t0 + Duration::from_millis(25)),
            LeaseDecision::Allow
        );
        assert_eq!(arbiter.holder(), Some(20));
    }

    #[test]
    fn release_session_clears_only_matching_holder() {
        let mut arbiter = InputArbiter::default();
        let t0 = Instant::now();
        assert_eq!(arbiter.check_kbm(1, true, true, t0), LeaseDecision::Allow);
        assert!(!arbiter.release_session(2));
        assert_eq!(arbiter.holder(), Some(1));
        assert!(arbiter.release_session(1));
        assert_eq!(arbiter.holder(), None);
        assert!(!arbiter.release_session(1));
    }

    #[test]
    fn global_gamepad_pool_prevents_dualsense_slot_collision_and_releases_cleanly() {
        let pool = GlobalGamepadPool::new();

        // Two distinct sessions both request client pad 0 -> allocated distinct host slots 0 and 1.
        assert_eq!(pool.acquire(1, 0), Some(0));
        assert_eq!(pool.acquire(2, 0), Some(1));

        // Idempotent on repeat acquire for the same (session_id, client_pad_index).
        assert_eq!(pool.acquire(1, 0), Some(0));
        assert_eq!(pool.acquire(2, 0), Some(1));

        // Additional pads fill remaining slots up to MAX_PADS (4).
        assert_eq!(pool.acquire(1, 1), Some(2));
        assert_eq!(pool.acquire(3, 0), Some(3));
        assert_eq!(pool.acquire(4, 0), None);

        // Release a single pad frees only that slot.
        pool.release(2, 0);
        assert_eq!(pool.slot_of(2, 0), None);
        assert_eq!(pool.acquire(4, 0), Some(1));

        // release_session frees all slots owned by session 1 (slots 0 and 2).
        pool.release_session(1);
        assert_eq!(pool.slot_of(1, 0), None);
        assert_eq!(pool.slot_of(1, 1), None);
        assert_eq!(pool.slot_of(3, 0), Some(3));
        assert_eq!(pool.slot_of(4, 0), Some(1));

        // Freed slots are reusable immediately.
        assert_eq!(pool.acquire(5, 0), Some(0));
        assert_eq!(pool.acquire(6, 0), Some(2));
    }
}
