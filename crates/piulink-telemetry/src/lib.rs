//! Shared lock-free telemetry base crate for PiuLink.
//!
//! Components:
//! - [`redact`]: unified secret redactor (`Bearer`, URLs, JSON quoted pairs, KV) + `net_scope`.
//! - [`flight`]: cache-line-aligned atomic [`PipelineMetrics`] + 64-byte [`FrameSpanRing`].
//! - [`bus`]: dual-lane lock-free bounded event bus (`high` protected lane + `normal` lane).
//! - [`writer`]: single background flush thread writing 4 MiB x 8 rolling `.jsonl` files.
//! - [`crash`]: pre-allocated 16 KiB `last-crash.slot` + zero-alloc `install_panic_hook()`.
//! - [`ffi`]: C ABI exports (`pl_diag_init`, `pl_diag_drain_jsonl`, `pl_diag_redact_str`).

pub mod bus;
pub mod crash;
pub mod ffi;
pub mod flight;
pub mod redact;
pub mod writer;

pub use bus::{EventBus, Level, TelemetryEvent};
pub use crash::{init_crash_slot, install_panic_hook, recover_last_crash, CrashRecord};
pub use flight::{FrameSpan, FrameSpanRing, PipelineMetrics, PipelineMetricsSnapshot};
pub use redact::{classify_net_scope, redact_str};
pub use writer::{
    FlushSignal, FlushWorker, RollingWriter, TelemetryStats, TelemetryStatsSnapshot,
};

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    pub log_dir: PathBuf,
    pub role: String,
    pub prefix: String,
    pub session_id: String,
}

struct Runtime {
    bus: Arc<EventBus>,
    signal: Arc<FlushSignal>,
    stats: Arc<TelemetryStats>,
    worker: Mutex<Option<FlushWorker>>,
    role: Mutex<String>,
    session_id: Mutex<String>,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static METRICS: PipelineMetrics = PipelineMetrics::new();
static FRAME_SPANS: FrameSpanRing<256> = FrameSpanRing::new();
static START_INSTANT: OnceLock<Instant> = OnceLock::new();
static BOOT_ID: OnceLock<u64> = OnceLock::new();
static THREAD_ID_COUNTER: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static LOCAL_TID: u64 = THREAD_ID_COUNTER.fetch_add(1, Ordering::Relaxed);
}

/// Monotonic microseconds since telemetry clock initialization.
#[inline]
pub fn mono_us() -> u64 {
    let start = START_INSTANT.get_or_init(Instant::now);
    start.elapsed().as_micros() as u64
}

/// Wall-clock UTC microseconds since Unix epoch.
#[inline]
pub fn utc_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// Process-unique boot/run identifier.
#[inline]
pub fn boot_id() -> u64 {
    *BOOT_ID.get_or_init(|| {
        let mut h = utc_us();
        h ^= (std::process::id() as u64).rotate_left(17);
        h = h.wrapping_mul(0x9e3779b97f4a7c15);
        h
    })
}

/// Lightweight process-local thread identifier (allocation-free).
#[inline]
pub fn current_tid() -> u64 {
    LOCAL_TID.with(|id| *id)
}

pub fn metrics() -> &'static PipelineMetrics {
    &METRICS
}

pub fn frame_spans() -> &'static FrameSpanRing<256> {
    &FRAME_SPANS
}

/// Initialize the global telemetry runtime, or cleanly restart the background
/// flush worker if [`shutdown()`] was previously called.
pub fn init(cfg: TelemetryConfig) -> io::Result<()> {
    if let Some(rt) = RUNTIME.get() {
        let mut guard = rt
            .worker
            .lock()
            .map_err(|_| io::Error::other("telemetry worker lock poisoned"))?;
        if guard.is_none() {
            rt.signal.reset();
            let worker = match FlushWorker::spawn_with_stats(
                Arc::clone(&rt.bus),
                Arc::clone(&rt.signal),
                cfg.log_dir,
                cfg.prefix,
                Arc::clone(&rt.stats),
            ) {
                Ok(worker) => worker,
                Err(err) => {
                    rt.signal.request_stop();
                    return Err(err);
                }
            };
            *guard = Some(worker);
            if let Ok(mut role) = rt.role.lock() {
                *role = cfg.role;
            }
        }
        drop(guard);
        if !cfg.session_id.is_empty() {
            set_session_id(&cfg.session_id);
        }
        return Ok(());
    }

    let _ = init_crash_slot(&cfg.log_dir);
    let recovered = recover_last_crash(&cfg.log_dir);
    install_panic_hook();

    let bus = Arc::new(EventBus::new());
    let signal = Arc::new(FlushSignal::new());
    let stats = Arc::new(TelemetryStats::new());
    let worker = FlushWorker::spawn_with_stats(
        Arc::clone(&bus),
        Arc::clone(&signal),
        cfg.log_dir,
        cfg.prefix,
        Arc::clone(&stats),
    )?;

    let rt = Runtime {
        bus,
        signal,
        stats,
        worker: Mutex::new(Some(worker)),
        role: Mutex::new(cfg.role),
        session_id: Mutex::new(cfg.session_id),
    };
    let _ = RUNTIME.set(rt);

    if let Some(crash) = recovered {
        log_event(
            Level::Error,
            "telemetry",
            "crash.recovered",
            &format!(
                "Recovered {}: {}:{}:{} {}",
                crash.kind, crash.file, crash.line, crash.col, crash.payload
            ),
            serde_json::to_value(crash).ok(),
            None,
        );
    }
    Ok(())
}

pub fn set_session_id(session_id: &str) {
    if let Some(rt) = RUNTIME.get() {
        if let Ok(mut s) = rt.session_id.lock() {
            *s = session_id.to_string();
        }
    }
}

pub fn session_id() -> String {
    RUNTIME
        .get()
        .and_then(|rt| rt.session_id.lock().ok().map(|s| s.clone()))
        .unwrap_or_default()
}

/// Enqueue a structured telemetry event without blocking the caller.
pub fn log_event(
    level: Level,
    target: &str,
    code: &str,
    msg: &str,
    kv: Option<serde_json::Value>,
    net_scope: Option<&str>,
) {
    let Some(rt) = RUNTIME.get() else {
        return;
    };
    if rt.signal.is_stopped() {
        rt.stats.dropped.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let sid = rt
        .session_id
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let role = rt
        .role
        .lock()
        .map(|r| r.clone())
        .unwrap_or_default();
    let thread_name = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    let ev = TelemetryEvent {
        ts_utc_us: utc_us(),
        mono_us: mono_us(),
        boot_id: boot_id(),
        session_id: sid,
        pid: std::process::id(),
        tid: current_tid(),
        thread_name,
        role,
        level,
        target: target.to_string(),
        code: code.to_string(),
        msg: msg.to_string(),
        kv,
        net_scope: net_scope.map(|s| s.to_string()),
    };
    if rt.bus.push(ev) {
        rt.stats.enqueued.fetch_add(1, Ordering::Relaxed);
        if level == Level::Error {
            rt.signal.wake_now();
        }
    } else {
        rt.stats.dropped.fetch_add(1, Ordering::Relaxed);
    }
}

pub fn log_simple(level: Level, code: &str, msg: &str) {
    log_event(level, "piulink", code, msg, None, None);
}

/// Snapshot diagnostic counters distinguishing enqueued, flushed, dropped, and write errors.
pub fn stats() -> TelemetryStatsSnapshot {
    RUNTIME
        .get()
        .map(|rt| rt.stats.snapshot())
        .unwrap_or_default()
}

pub fn drain_recent_jsonl() -> Vec<String> {
    RUNTIME
        .get()
        .and_then(|rt| rt.worker.lock().ok())
        .and_then(|g| g.as_ref().map(|w| w.drain_recent_jsonl()))
        .unwrap_or_default()
}

pub fn drain_recent_jsonl_bounded(max_bytes: usize) -> String {
    RUNTIME
        .get()
        .and_then(|rt| rt.worker.lock().ok())
        .and_then(|g| g.as_ref().map(|w| w.drain_recent_jsonl_bounded(max_bytes)))
        .unwrap_or_default()
}

pub fn peek_recent_jsonl(limit: usize) -> Vec<String> {
    RUNTIME
        .get()
        .and_then(|rt| rt.worker.lock().ok())
        .and_then(|g| g.as_ref().map(|w| w.peek_recent_jsonl(limit)))
        .unwrap_or_default()
}

/// Flush and stop the background writer thread (safe to call on shutdown).
pub fn shutdown() {
    if let Some(rt) = RUNTIME.get() {
        if let Ok(mut g) = rt.worker.lock() {
            if let Some(mut w) = g.take() {
                w.shutdown();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn shutdown_then_reinit_restarts_writer_and_tracks_stats() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-telemetry-reinit-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let cfg = TelemetryConfig {
            log_dir: dir.clone(),
            role: "test-host".to_string(),
            prefix: "reinit".to_string(),
            session_id: "s1".to_string(),
        };
        init(cfg.clone()).unwrap();
        let before = stats();
        log_simple(Level::Error, "session.start", "first event");
        shutdown();

        let after_first = stats();
        assert!(after_first.enqueued >= before.enqueued + 1);
        assert!(after_first.flushed >= before.flushed + 1);

        // Logging while shut down must not silently enqueue into a consumerless bus.
        log_simple(Level::Info, "stopped.drop", "dropped while stopped");
        let while_stopped = stats();
        assert!(while_stopped.dropped >= after_first.dropped + 1);

        // Re-init after shutdown must restart the writer thread cleanly.
        init(TelemetryConfig {
            log_dir: dir.clone(),
            role: "test-host-2".to_string(),
            prefix: "reinit2".to_string(),
            session_id: "s2".to_string(),
        })
        .unwrap();
        log_simple(Level::Error, "session.end", "second event after reinit");
        shutdown();

        let after_second = stats();
        assert!(after_second.enqueued >= while_stopped.enqueued + 1);
        assert!(after_second.flushed >= while_stopped.flushed + 1);

        let content = fs::read_to_string(dir.join("reinit2.jsonl")).unwrap();
        assert!(content.contains("second event after reinit"));
        assert!(content.contains("test-host-2"));

        let _ = fs::remove_dir_all(&dir);
    }
}
