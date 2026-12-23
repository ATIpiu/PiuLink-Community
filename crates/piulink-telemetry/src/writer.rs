//! Single background flush thread and 4 MiB x 8 rolling `.jsonl` writer.
//!
//! Never truncates history to empty on rotation: older segments are shifted
//! `.jsonl` -> `.1.jsonl` -> ... -> `.7.jsonl`.

use crate::bus::{EventBus, Level, TelemetryEvent};
use crate::redact::{redact_json_value, redact_str};
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub const DEFAULT_MAX_SEGMENT_BYTES: u64 = 4 * 1024 * 1024; // 4 MiB
pub const DEFAULT_MAX_SEGMENTS: usize = 8; // 32 MiB total
const RECENT_RING_CAP: usize = 256;

/// Append-only rolling `.jsonl` segment writer.
pub struct RollingWriter {
    dir: PathBuf,
    prefix: String,
    max_segment_bytes: u64,
    max_segments: usize,
    file: Option<File>,
    current_size: u64,
}

impl RollingWriter {
    pub fn open(
        dir: impl Into<PathBuf>,
        prefix: impl Into<String>,
        max_segment_bytes: u64,
        max_segments: usize,
    ) -> io::Result<Self> {
        let dir = dir.into();
        let prefix = prefix.into();
        let max_segments = max_segments.max(2);
        let max_segment_bytes = max_segment_bytes.max(1024);
        fs::create_dir_all(&dir)?;

        let mut writer = Self {
            dir,
            prefix,
            max_segment_bytes,
            max_segments,
            file: None,
            current_size: 0,
        };
        writer.open_active()?;
        Ok(writer)
    }

    pub fn active_path(&self) -> PathBuf {
        self.dir.join(format!("{}.jsonl", self.prefix))
    }

    fn segment_path(&self, index: usize) -> PathBuf {
        if index == 0 {
            self.active_path()
        } else {
            self.dir.join(format!("{}.{}.jsonl", self.prefix, index))
        }
    }

    fn open_active(&mut self) -> io::Result<()> {
        let path = self.active_path();
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        self.current_size = file.metadata().map(|m| m.len()).unwrap_or(0);
        self.file = Some(file);
        Ok(())
    }

    pub fn write_line(&mut self, line: &str) -> io::Result<()> {
        let needed = (line.len() as u64).saturating_add(1);
        if self.current_size > 0 && self.current_size.saturating_add(needed) > self.max_segment_bytes
        {
            self.rotate()?;
        }
        if self.file.is_none() {
            self.open_active()?;
        }
        if let Some(ref mut f) = self.file {
            f.write_all(line.as_bytes())?;
            f.write_all(b"\n")?;
            self.current_size = self.current_size.saturating_add(needed);
        }
        Ok(())
    }

    pub fn flush(&mut self) -> io::Result<()> {
        if let Some(ref mut f) = self.file {
            f.flush()?;
        }
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        // Remove oldest segment if it exists.
        let oldest = self.segment_path(self.max_segments - 1);
        if oldest.exists() {
            let _ = fs::remove_file(&oldest);
        }
        // Shift segments up: (max-2) -> (max-1), ..., 0 -> 1.
        for idx in (0..(self.max_segments - 1)).rev() {
            let src = self.segment_path(idx);
            let dst = self.segment_path(idx + 1);
            if src.exists() {
                let _ = fs::rename(&src, &dst);
            }
        }
        self.open_active()
    }
}

/// Shared notification state between producers and the single flush worker.
pub struct FlushSignal {
    lock: Mutex<bool>,
    cvar: Condvar,
    stop: AtomicBool,
}

impl Default for FlushSignal {
    fn default() -> Self {
        Self::new()
    }
}

impl FlushSignal {
    pub const fn new() -> Self {
        Self {
            lock: Mutex::new(false),
            cvar: Condvar::new(),
            stop: AtomicBool::new(false),
        }
    }

    pub fn wake_now(&self) {
        if let Ok(mut pending) = self.lock.lock() {
            *pending = true;
            self.cvar.notify_one();
        }
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
        self.wake_now();
    }

    fn wait_timeout(&self, dur: Duration) {
        if let Ok(guard) = self.lock.lock() {
            if *guard || self.stop.load(Ordering::Acquire) {
                drop(guard);
                if let Ok(mut g) = self.lock.lock() {
                    *g = false;
                }
                return;
            }
            if let Ok((mut g, _)) = self.cvar.wait_timeout(guard, dur) {
                *g = false;
            }
        }
    }

    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// Background flush thread consuming [`EventBus`] into [`RollingWriter`] and an
/// in-memory recent JSONL ring for FFI / joint diagnostics draining.
pub struct FlushWorker {
    signal: Arc<FlushSignal>,
    recent: Arc<Mutex<VecDeque<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl FlushWorker {
    pub fn spawn(
        bus: Arc<EventBus>,
        signal: Arc<FlushSignal>,
        log_dir: PathBuf,
        prefix: String,
    ) -> io::Result<Self> {
        let mut writer = RollingWriter::open(
            log_dir,
            prefix,
            DEFAULT_MAX_SEGMENT_BYTES,
            DEFAULT_MAX_SEGMENTS,
        )?;
        let recent = Arc::new(Mutex::new(VecDeque::with_capacity(RECENT_RING_CAP)));
        let recent_bg = Arc::clone(&recent);
        let signal_bg = Arc::clone(&signal);

        let handle = thread::Builder::new()
            .name("pl-telemetry-flush".to_string())
            .spawn(move || loop {
                let mut had_error = false;
                let mut wrote = false;
                while let Some(mut ev) = bus.pop() {
                    if ev.level == Level::Error {
                        had_error = true;
                    }
                    redact_event(&mut ev);
                    if let Ok(line) = serde_json::to_string(&ev) {
                        let _ = writer.write_line(&line);
                        if let Ok(mut ring) = recent_bg.lock() {
                            if ring.len() >= RECENT_RING_CAP {
                                ring.pop_front();
                            }
                            ring.push_back(line);
                        }
                        wrote = true;
                    }
                }
                if wrote || had_error {
                    let _ = writer.flush();
                }
                if signal_bg.is_stopped() {
                    // Final drain before exit.
                    while let Some(mut ev) = bus.pop() {
                        redact_event(&mut ev);
                        if let Ok(line) = serde_json::to_string(&ev) {
                            let _ = writer.write_line(&line);
                            if let Ok(mut ring) = recent_bg.lock() {
                                if ring.len() >= RECENT_RING_CAP {
                                    ring.pop_front();
                                }
                                ring.push_back(line);
                            }
                        }
                    }
                    let _ = writer.flush();
                    break;
                }
                signal_bg.wait_timeout(Duration::from_millis(50));
            })?;

        Ok(Self {
            signal,
            recent,
            handle: Some(handle),
        })
    }

    pub fn drain_recent_jsonl(&self) -> Vec<String> {
        if let Ok(mut ring) = self.recent.lock() {
            ring.drain(..).collect()
        } else {
            Vec::new()
        }
    }

    pub fn peek_recent_jsonl(&self, limit: usize) -> Vec<String> {
        if let Ok(ring) = self.recent.lock() {
            let skip = ring.len().saturating_sub(limit);
            ring.iter().skip(skip).cloned().collect()
        } else {
            Vec::new()
        }
    }

    pub fn shutdown(&mut self) {
        self.signal.request_stop();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for FlushWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn redact_event(ev: &mut TelemetryEvent) {
    ev.msg = redact_str(&ev.msg);
    if let Some(ref mut kv) = ev.kv {
        redact_json_value(kv);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_writer_rotates_without_truncating_history() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-telemetry-roll-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let mut w = RollingWriter::open(&dir, "client", 1024, 4).unwrap();
        let line = "x".repeat(300);
        for i in 0..10 {
            w.write_line(&format!("{i:02}:{line}")).unwrap();
        }
        w.flush().unwrap();

        let active = fs::read_to_string(dir.join("client.jsonl")).unwrap();
        let seg1 = fs::read_to_string(dir.join("client.1.jsonl")).unwrap();
        assert!(!active.is_empty());
        assert!(!seg1.is_empty());
        assert!(dir.join("client.2.jsonl").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
