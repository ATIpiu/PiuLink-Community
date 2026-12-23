//! Dual-lane lock-free bounded event bus.
//!
//! - `high` lane (1024 slots): ERROR, WARN, and lifecycle events (`connect.*`,
//!   `rtsp.*`, `ice.*`, `codec.reset`, `idr.trigger`, `crash.*`) — never evicted
//!   by normal/debug traffic.
//! - `normal` lane (8192 slots): INFO, DEBUG, TRACE, and 1Hz metric snapshots.
//!   When full, drops immediately and increments `dropped_normal_count`.

use serde::{Deserialize, Serialize};
use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub const HIGH_LANE_CAPACITY: usize = 1024;
pub const NORMAL_LANE_CAPACITY: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
}

impl Level {
    pub const fn as_str(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
            Level::Trace => "TRACE",
        }
    }

    pub const fn is_high_priority(self) -> bool {
        matches!(self, Level::Error | Level::Warn)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryEvent {
    pub ts_utc_us: u64,
    pub mono_us: u64,
    pub boot_id: u64,
    pub session_id: String,
    pub pid: u32,
    pub tid: u64,
    pub thread_name: String,
    pub role: String,
    pub level: Level,
    pub target: String,
    pub code: String,
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kv: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_scope: Option<String>,
}

/// Returns true if an event code represents a lifecycle event that should be
/// routed into the protected high-priority lane.
pub fn is_lifecycle_code(code: &str) -> bool {
    code.starts_with("connect.")
        || code.starts_with("rtsp.")
        || code.starts_with("ice.")
        || code.starts_with("crash.")
        || code.starts_with("session.")
        || code == "codec.reset"
        || code == "idr.trigger"
}

/// Lock-free bounded MPMC queue (Vyukov algorithm) in pure `std`.
struct QueueSlot<T> {
    sequence: AtomicUsize,
    value: UnsafeCell<MaybeUninit<T>>,
}

struct BoundedQueue<T, const CAP: usize> {
    buffer: Box<[QueueSlot<T>]>,
    enqueue_pos: AtomicUsize,
    dequeue_pos: AtomicUsize,
}

// SAFETY: Slots are synchronized by Vyukov per-slot `sequence` atomics.
unsafe impl<T: Send, const CAP: usize> Send for BoundedQueue<T, CAP> {}
unsafe impl<T: Send, const CAP: usize> Sync for BoundedQueue<T, CAP> {}

impl<T, const CAP: usize> BoundedQueue<T, CAP> {
    fn new() -> Self {
        assert!(CAP > 0 && CAP.is_power_of_two(), "CAP must be power of two");
        let mut vec = Vec::with_capacity(CAP);
        for i in 0..CAP {
            vec.push(QueueSlot {
                sequence: AtomicUsize::new(i),
                value: UnsafeCell::new(MaybeUninit::uninit()),
            });
        }
        Self {
            buffer: vec.into_boxed_slice(),
            enqueue_pos: AtomicUsize::new(0),
            dequeue_pos: AtomicUsize::new(0),
        }
    }

    fn try_push(&self, value: T) -> Result<(), T> {
        let mask = CAP - 1;
        let mut pos = self.enqueue_pos.load(Ordering::Relaxed);
        loop {
            let slot = &self.buffer[pos & mask];
            let seq = slot.sequence.load(Ordering::Acquire);
            let diff = seq as isize - pos as isize;
            if diff == 0 {
                match self.enqueue_pos.compare_exchange_weak(
                    pos,
                    pos.wrapping_add(1),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        // SAFETY: Exclusive claim on slot at `pos`.
                        unsafe {
                            slot.value.get().write(MaybeUninit::new(value));
                        }
                        slot.sequence.store(pos.wrapping_add(1), Ordering::Release);
                        return Ok(());
                    }
                    Err(actual) => pos = actual,
                }
            } else if diff < 0 {
                return Err(value);
            } else {
                pos = self.enqueue_pos.load(Ordering::Relaxed);
            }
        }
    }

    fn try_pop(&self) -> Option<T> {
        let mask = CAP - 1;
        let mut pos = self.dequeue_pos.load(Ordering::Relaxed);
        loop {
            let slot = &self.buffer[pos & mask];
            let seq = slot.sequence.load(Ordering::Acquire);
            let diff = seq as isize - pos.wrapping_add(1) as isize;
            if diff == 0 {
                match self.dequeue_pos.compare_exchange_weak(
                    pos,
                    pos.wrapping_add(1),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        // SAFETY: Exclusive claim on initialized slot at `pos`.
                        let val = unsafe { slot.value.get().read().assume_init() };
                        slot.sequence
                            .store(pos.wrapping_add(CAP), Ordering::Release);
                        return Some(val);
                    }
                    Err(actual) => pos = actual,
                }
            } else if diff < 0 {
                return None;
            } else {
                pos = self.dequeue_pos.load(Ordering::Relaxed);
            }
        }
    }
}

impl<T, const CAP: usize> Drop for BoundedQueue<T, CAP> {
    fn drop(&mut self) {
        while self.try_pop().is_some() {}
    }
}

/// Dual-lane event bus with separate high-priority and normal lanes.
pub struct EventBus {
    high: BoundedQueue<TelemetryEvent, HIGH_LANE_CAPACITY>,
    normal: BoundedQueue<TelemetryEvent, NORMAL_LANE_CAPACITY>,
    dropped_high: AtomicU64,
    dropped_normal: AtomicU64,
    /// Small FNV-1a hashes of the last 16 event codes for zero-alloc crash dump.
    recent_codes: [AtomicU64; 16],
    recent_idx: AtomicUsize,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self {
            high: BoundedQueue::new(),
            normal: BoundedQueue::new(),
            dropped_high: AtomicU64::new(0),
            dropped_normal: AtomicU64::new(0),
            recent_codes: [const { AtomicU64::new(0) }; 16],
            recent_idx: AtomicUsize::new(0),
        }
    }

    /// Push an event into the appropriate lane without blocking.
    /// Returns `true` if enqueued, `false` if dropped due to lane saturation.
    pub fn push(&self, event: TelemetryEvent) -> bool {
        let idx = self.recent_idx.fetch_add(1, Ordering::Relaxed) & 15;
        self.recent_codes[idx].store(fnv1a64(event.code.as_bytes()), Ordering::Relaxed);

        let is_high = event.level.is_high_priority() || is_lifecycle_code(&event.code);
        if is_high {
            if self.high.try_push(event).is_ok() {
                true
            } else {
                self.dropped_high.fetch_add(1, Ordering::Relaxed);
                false
            }
        } else if self.normal.try_push(event).is_ok() {
            true
        } else {
            self.dropped_normal.fetch_add(1, Ordering::Relaxed);
            false
        }
    }

    /// Always drains high-priority events before normal events.
    pub fn pop(&self) -> Option<TelemetryEvent> {
        self.high.try_pop().or_else(|| self.normal.try_pop())
    }

    pub fn dropped_high_count(&self) -> u64 {
        self.dropped_high.load(Ordering::Relaxed)
    }

    pub fn dropped_normal_count(&self) -> u64 {
        self.dropped_normal.load(Ordering::Relaxed)
    }

    pub fn recent_code_hashes(&self) -> [u64; 16] {
        let mut out = [0u64; 16];
        let head = self.recent_idx.load(Ordering::Relaxed);
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.recent_codes[(head.wrapping_sub(16).wrapping_add(i)) & 15]
                .load(Ordering::Relaxed);
        }
        out
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_event(level: Level, code: &str, msg: &str) -> TelemetryEvent {
        TelemetryEvent {
            ts_utc_us: 1,
            mono_us: 2,
            boot_id: 3,
            session_id: "s".to_string(),
            pid: 4,
            tid: 5,
            thread_name: "t".to_string(),
            role: "test".to_string(),
            level,
            target: "test".to_string(),
            code: code.to_string(),
            msg: msg.to_string(),
            kv: None,
            net_scope: None,
        }
    }

    #[test]
    fn normal_flood_never_evicts_high_priority() {
        let bus = EventBus::new();
        assert!(bus.push(mk_event(Level::Error, "decode.fail", "root cause")));
        for i in 0..(NORMAL_LANE_CAPACITY + 500) {
            bus.push(mk_event(Level::Debug, "tick", &format!("spam {i}")));
        }
        assert_eq!(bus.dropped_normal_count(), 500);
        assert_eq!(bus.dropped_high_count(), 0);
        let first = bus.pop().unwrap();
        assert_eq!(first.level, Level::Error);
        assert_eq!(first.code, "decode.fail");
    }

    #[test]
    fn lifecycle_info_goes_to_high_lane() {
        let bus = EventBus::new();
        for _ in 0..NORMAL_LANE_CAPACITY {
            bus.push(mk_event(Level::Info, "metric.1hz", "ok"));
        }
        assert!(bus.push(mk_event(Level::Info, "connect.start", "connecting")));
        let first = bus.pop().unwrap();
        assert_eq!(first.code, "connect.start");
    }

    #[test]
    fn bounded_queue_drop_releases_all_unconsumed_elements() {
        use std::sync::Arc;

        struct DropCounter(Arc<AtomicUsize>);
        impl Drop for DropCounter {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let drops = Arc::new(AtomicUsize::new(0));
        {
            let q: BoundedQueue<DropCounter, 8> = BoundedQueue::new();
            // Push and pop across wrap-around first.
            for _ in 0..5 {
                assert!(q.try_push(DropCounter(Arc::clone(&drops))).is_ok());
            }
            for _ in 0..5 {
                assert!(q.try_pop().is_some());
            }
            assert_eq!(drops.load(Ordering::SeqCst), 5);

            // Leave 6 unconsumed items spanning the ring wrap boundary.
            for _ in 0..6 {
                assert!(q.try_push(DropCounter(Arc::clone(&drops))).is_ok());
            }
            assert_eq!(drops.load(Ordering::SeqCst), 5);
        }
        // Dropping `q` must drop all 6 remaining items exactly once.
        assert_eq!(drops.load(Ordering::SeqCst), 11);
    }
}
