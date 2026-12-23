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
pub use writer::{FlushSignal, FlushWorker, RollingWriter};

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
    worker: Mutex<Option<FlushWorker>>,
    role: String,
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

/// Initialize the global telemetry runtime once.
/// Subsequent calls are no-ops returning `Ok(())`.
pub fn init(cfg: TelemetryConfig) -> io::Result<()> {
    if RUNTIME.get().is_some() {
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
    let worker = FlushWorker::spawn(
        Arc::clone(&bus),
        Arc::clone(&signal),
        cfg.log_dir,
        cfg.prefix,
    )?;

    let rt = Runtime {
        bus,
        signal,
        worker: Mutex::new(Some(worker)),
        role: cfg.role,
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
    let sid = rt
        .session_id
        .lock()
        .map(|s| s.clone())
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
        role: rt.role.clone(),
        level,
        target: target.to_string(),
        code: code.to_string(),
        msg: msg.to_string(),
        kv,
        net_scope: net_scope.map(|s| s.to_string()),
    };
    rt.bus.push(ev);
    if level == Level::Error {
        rt.signal.wake_now();
    }
}

pub fn log_simple(level: Level, code: &str, msg: &str) {
    log_event(level, "piulink", code, msg, None, None);
}

pub fn drain_recent_jsonl() -> Vec<String> {
    RUNTIME
        .get()
        .and_then(|rt| rt.worker.lock().ok())
        .and_then(|g| g.as_ref().map(|w| w.drain_recent_jsonl()))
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
