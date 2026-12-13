use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
};

use super::{RangeReader, VirtualFileDescriptor, VirtualFileError, VirtualSeekOrigin};

/// Default sliding-window prefetch capacity (8 MiB).
pub const DEFAULT_PREFETCH_WINDOW_BYTES: usize = 8 * 1024 * 1024;

/// Default single range-fetch chunk size (64 KiB).
pub const DEFAULT_CHUNK_BYTES: usize = 64 * 1024;

/// Lock-free idempotent cancellation signal decoupled from stream read locks.
///
/// External threads (Explorer `EndOperation(E_ABORT)`, `IStream::Drop`, session teardown) can
/// invoke `trigger()` in 0ms without contending on any read mutex, immediately waking both the
/// consumer and any background prefetch worker and notifying `RangeReader::cancel`.
pub struct VirtualFileCancelSignal {
    file_index: usize,
    reader: Arc<dyn RangeReader>,
    cancelled: AtomicBool,
    notified: AtomicBool,
    reached_eof: AtomicBool,
    wake_target: Mutex<Option<Arc<(Mutex<WindowState>, Condvar)>>>,
}

impl VirtualFileCancelSignal {
    pub fn new(
        file_index: usize,
        initially_eof: bool,
        reader: Arc<dyn RangeReader>,
    ) -> Arc<Self> {
        Arc::new(Self {
            file_index,
            reader,
            cancelled: AtomicBool::new(false),
            notified: AtomicBool::new(false),
            reached_eof: AtomicBool::new(initially_eof),
            wake_target: Mutex::new(None),
        })
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    pub fn is_eof(&self) -> bool {
        self.reached_eof.load(Ordering::Acquire)
    }

    pub fn mark_eof(&self) {
        self.reached_eof.store(true, Ordering::Release);
    }

    fn bind_wake_target(&self, shared: Arc<(Mutex<WindowState>, Condvar)>) {
        if let Ok(mut slot) = self.wake_target.lock() {
            *slot = Some(shared);
        }
    }

    /// Lock-free idempotent cancel trigger: notifies `RangeReader::cancel` at most once
    /// (unless EOF was already reached) and wakes any waiters on the sliding-window condvar.
    pub fn trigger(&self) {
        if self.reached_eof.load(Ordering::Acquire) {
            return;
        }
        self.cancelled.store(true, Ordering::Release);
        if !self.notified.swap(true, Ordering::AcqRel) {
            self.reader.cancel(self.file_index);
        }
        if let Ok(slot) = self.wake_target.lock() {
            if let Some(shared) = slot.as_ref() {
                let mut st = shared.0.lock().unwrap_or_else(|p| p.into_inner());
                st.closed = true;
                shared.1.notify_all();
            }
        }
    }
}

struct WindowState {
    /// Sliding-window byte queue starting at `window_start_offset`.
    buffer: VecDeque<u8>,
    /// File byte offset of `buffer[0]`.
    window_start_offset: u64,
    /// Next file byte offset to pull from `RangeReader`.
    upstream_offset: u64,
    /// Current consumer read cursor (file byte offset).
    delivered_offset: u64,
    /// True when consumer called `Seek(0, End)` before any read to probe size.
    at_end_size_probe: bool,
    /// True once background prefetcher has been started (lazy on first read).
    prefetch_started: bool,
    /// True when prefetcher reached `descriptor.size`.
    upstream_eof: bool,
    /// Sticky terminal error from upstream fetch.
    terminal_error: Option<VirtualFileError>,
    /// True when stream is being torn down.
    closed: bool,
}

/// Streaming virtual file reader with an 8 MiB sliding-window prefetch buffer and lock-free cancel.
pub struct VirtualFileStream {
    file_index: usize,
    descriptor: VirtualFileDescriptor,
    reader: Arc<dyn RangeReader>,
    cancel_signal: Arc<VirtualFileCancelSignal>,
    window_bytes: usize,
    chunk_bytes: usize,
    shared: Arc<(Mutex<WindowState>, Condvar)>,
    read_gate: Mutex<()>,
    prefetch_thread: Mutex<Option<JoinHandle<()>>>,
}

impl VirtualFileStream {
    /// Creates a new stream with the default 8 MiB sliding window and 64 KiB fetch chunks.
    pub fn new(
        file_index: usize,
        descriptor: VirtualFileDescriptor,
        reader: Arc<dyn RangeReader>,
    ) -> Self {
        Self::with_window(
            file_index,
            descriptor,
            reader,
            DEFAULT_PREFETCH_WINDOW_BYTES,
            DEFAULT_CHUNK_BYTES,
        )
    }

    /// Creates a new stream with explicit sliding-window capacity and chunk size.
    pub fn with_window(
        file_index: usize,
        descriptor: VirtualFileDescriptor,
        reader: Arc<dyn RangeReader>,
        window_bytes: usize,
        chunk_bytes: usize,
    ) -> Self {
        let is_empty = descriptor.size == 0;
        let cancel_signal = VirtualFileCancelSignal::new(file_index, is_empty, Arc::clone(&reader));
        Self::with_cancel_signal(
            file_index,
            descriptor,
            reader,
            cancel_signal,
            window_bytes,
            chunk_bytes,
        )
    }

    /// Creates a stream bound to an externally shared `VirtualFileCancelSignal`.
    pub fn with_cancel_signal(
        file_index: usize,
        descriptor: VirtualFileDescriptor,
        reader: Arc<dyn RangeReader>,
        cancel_signal: Arc<VirtualFileCancelSignal>,
        window_bytes: usize,
        chunk_bytes: usize,
    ) -> Self {
        let chunk_bytes = chunk_bytes.max(1);
        let window_bytes = window_bytes.max(chunk_bytes);
        let is_empty = descriptor.size == 0;
        let shared = Arc::new((
            Mutex::new(WindowState {
                buffer: VecDeque::new(),
                window_start_offset: 0,
                upstream_offset: 0,
                delivered_offset: 0,
                at_end_size_probe: false,
                prefetch_started: false,
                upstream_eof: is_empty,
                terminal_error: None,
                closed: false,
            }),
            Condvar::new(),
        ));
        cancel_signal.bind_wake_target(Arc::clone(&shared));
        Self {
            file_index,
            descriptor,
            reader,
            cancel_signal,
            window_bytes,
            chunk_bytes,
            shared,
            read_gate: Mutex::new(()),
            prefetch_thread: Mutex::new(None),
        }
    }

    pub fn file_index(&self) -> usize {
        self.file_index
    }

    pub fn descriptor(&self) -> &VirtualFileDescriptor {
        &self.descriptor
    }

    pub fn cancel_signal(&self) -> Arc<VirtualFileCancelSignal> {
        Arc::clone(&self.cancel_signal)
    }

    pub fn window_bytes(&self) -> usize {
        self.window_bytes
    }

    pub fn chunk_bytes(&self) -> usize {
        self.chunk_bytes
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_signal.is_cancelled()
    }

    pub fn is_eof(&self) -> bool {
        self.cancel_signal.is_eof()
    }

    pub fn delivered_offset(&self) -> u64 {
        let st = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        st.delivered_offset
    }

    pub fn upstream_offset(&self) -> u64 {
        let st = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        st.upstream_offset
    }

    pub fn buffered_bytes(&self) -> usize {
        let st = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        st.buffer.len()
    }

    /// Triggers lock-free cancellation immediately.
    pub fn cancel(&self) {
        self.cancel_signal.trigger();
    }

    /// Lazily starts the background sliding-window prefetcher on first read.
    fn ensure_prefetch_started(&self) {
        let mut st = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        if st.prefetch_started || st.upstream_eof || st.closed || self.descriptor.size == 0 {
            return;
        }
        st.prefetch_started = true;
        drop(st);

        let shared = Arc::clone(&self.shared);
        let reader = Arc::clone(&self.reader);
        let cancel_signal = Arc::clone(&self.cancel_signal);
        let file_index = self.file_index;
        let total_size = self.descriptor.size;
        let window_bytes = self.window_bytes;
        let chunk_bytes = self.chunk_bytes;

        let spawned = thread::Builder::new()
            .name(format!("piulink-vfile-prefetch-{file_index}"))
            .spawn(move || {
                prefetch_loop(
                    file_index,
                    total_size,
                    window_bytes,
                    chunk_bytes,
                    reader,
                    cancel_signal,
                    shared,
                );
            });

        match spawned {
            Ok(handle) => {
                if let Ok(mut slot) = self.prefetch_thread.lock() {
                    *slot = Some(handle);
                }
            }
            Err(_) => {
                // Fall back to synchronous pull if thread spawning fails.
                let mut st = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
                st.prefetch_started = false;
            }
        }
    }

    /// Reads up to `dst.len()` bytes sequentially, served from the 8 MiB sliding-window buffer.
    /// Returns `Ok(0)` at EOF.
    pub fn read_into(&self, dst: &mut [u8]) -> Result<usize, VirtualFileError> {
        if self.cancel_signal.is_cancelled() {
            return Err(VirtualFileError::Cancelled {
                file_index: self.file_index,
            });
        }
        if dst.is_empty() || self.descriptor.size == 0 {
            return Ok(0);
        }

        let _read_guard = self.read_gate.lock().map_err(|_| VirtualFileError::RemoteIo {
            file_index: self.file_index,
            reason: "virtual file stream read lock poisoned".to_string(),
        })?;

        self.ensure_prefetch_started();

        let mut written = 0usize;
        let (lock, cvar) = &*self.shared;

        while written < dst.len() {
            if self.cancel_signal.is_cancelled() {
                return Err(VirtualFileError::Cancelled {
                    file_index: self.file_index,
                });
            }

            let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
            if st.at_end_size_probe {
                return Ok(written);
            }

            // Drain any available bytes in the sliding window.
            if !st.buffer.is_empty() {
                let to_copy = st.buffer.len().min(dst.len() - written);
                let (head, tail) = st.buffer.as_slices();
                if to_copy <= head.len() {
                    dst[written..written + to_copy].copy_from_slice(&head[..to_copy]);
                } else {
                    let first = head.len();
                    let second = to_copy - first;
                    dst[written..written + first].copy_from_slice(head);
                    dst[written + first..written + to_copy].copy_from_slice(&tail[..second]);
                }
                st.buffer.drain(..to_copy);
                st.window_start_offset = st.window_start_offset.saturating_add(to_copy as u64);
                st.delivered_offset = st.delivered_offset.saturating_add(to_copy as u64);
                written += to_copy;

                // Wake prefetcher now that window space opened up.
                cvar.notify_all();

                if st.delivered_offset >= self.descriptor.size {
                    self.cancel_signal.mark_eof();
                    break;
                }
                continue;
            }

            if let Some(ref err) = st.terminal_error {
                return Err(err.clone());
            }

            if st.upstream_eof || st.delivered_offset >= self.descriptor.size {
                self.cancel_signal.mark_eof();
                break;
            }

            if !st.prefetch_started {
                // Synchronous fallback if background thread could not be spawned.
                let pull_offset = st.upstream_offset;
                let req_len = (self.descriptor.size - pull_offset).min(self.chunk_bytes as u64) as usize;
                drop(st);
                let chunk = self
                    .reader
                    .read_range(self.file_index, pull_offset, req_len)?;
                let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
                ingest_chunk(self.file_index, self.descriptor.size, &mut st, chunk)?;
                continue;
            }

            // Recheck cancellation/closed under the mutex immediately before waiting so
            // `VirtualFileCancelSignal::trigger()` can never lose a wakeup.
            if st.closed || self.cancel_signal.is_cancelled() {
                return Err(VirtualFileError::Cancelled {
                    file_index: self.file_index,
                });
            }

            // Wait for background prefetcher to deliver data, EOF, error, or cancellation.
            let _guard = cvar.wait(st).unwrap_or_else(|p| p.into_inner());
        }

        Ok(written)
    }

    /// Supports position query and pre-read `Seek(0, End)` -> `Seek(0, Start)` size probing.
    pub fn seek(&self, offset: i64, origin: VirtualSeekOrigin) -> Result<u64, VirtualFileError> {
        let mut st = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
        let current = if st.at_end_size_probe {
            self.descriptor.size
        } else {
            st.delivered_offset
        };

        let new_pos = if st.delivered_offset == 0 && st.upstream_offset == 0 && !st.prefetch_started
        {
            match (origin, offset) {
                (VirtualSeekOrigin::End, 0) => {
                    st.at_end_size_probe = true;
                    self.descriptor.size
                }
                (VirtualSeekOrigin::Start, 0) => {
                    st.at_end_size_probe = false;
                    0
                }
                (VirtualSeekOrigin::Current, 0) => current,
                _ => {
                    return Err(VirtualFileError::UnsupportedSeek {
                        file_index: self.file_index,
                        current_offset: current,
                        requested_offset: offset,
                    });
                }
            }
        } else {
            let allowed = match origin {
                VirtualSeekOrigin::Current => offset == 0,
                VirtualSeekOrigin::Start => offset >= 0 && (offset as u64) == current,
                VirtualSeekOrigin::End => offset == 0 && current == self.descriptor.size,
            };
            if !allowed {
                return Err(VirtualFileError::UnsupportedSeek {
                    file_index: self.file_index,
                    current_offset: current,
                    requested_offset: offset,
                });
            }
            current
        };

        Ok(new_pos)
    }
}

impl Drop for VirtualFileStream {
    fn drop(&mut self) {
        self.cancel_signal.trigger();
        {
            let mut st = self.shared.0.lock().unwrap_or_else(|p| p.into_inner());
            st.closed = true;
            self.shared.1.notify_all();
        }
        // Only detach/join if finished or let background thread exit cleanly on cancel.
        if let Ok(mut slot) = self.prefetch_thread.lock() {
            if let Some(handle) = slot.take() {
                if handle.is_finished() {
                    let _ = handle.join();
                }
            }
        }
    }
}

fn prefetch_loop(
    file_index: usize,
    total_size: u64,
    window_bytes: usize,
    chunk_bytes: usize,
    reader: Arc<dyn RangeReader>,
    cancel_signal: Arc<VirtualFileCancelSignal>,
    shared: Arc<(Mutex<WindowState>, Condvar)>,
) {
    let (lock, cvar) = &*shared;
    loop {
        if cancel_signal.is_cancelled() {
            let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
            st.closed = true;
            cvar.notify_all();
            return;
        }

        let next_req = {
            let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
            while !st.closed
                && !cancel_signal.is_cancelled()
                && st.upstream_offset < total_size
                && st.buffer.len() >= window_bytes
            {
                st = cvar.wait(st).unwrap_or_else(|p| p.into_inner());
            }

            if st.closed || cancel_signal.is_cancelled() {
                cvar.notify_all();
                return;
            }
            if st.upstream_offset >= total_size {
                st.upstream_eof = true;
                cvar.notify_all();
                return;
            }

            let remaining_file = total_size - st.upstream_offset;
            let free_window = window_bytes.saturating_sub(st.buffer.len()).max(1);
            let req_len = remaining_file
                .min(chunk_bytes as u64)
                .min(free_window as u64) as usize;
            (st.upstream_offset, req_len)
        };

        let (pull_offset, req_len) = next_req;
        // Fetch outside the window lock so consumers and cancellation never contend on I/O.
        let result = reader.read_range(file_index, pull_offset, req_len);

        if cancel_signal.is_cancelled() {
            let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
            st.closed = true;
            cvar.notify_all();
            return;
        }

        let mut st = lock.lock().unwrap_or_else(|p| p.into_inner());
        if st.closed {
            cvar.notify_all();
            return;
        }
        match result {
            Ok(chunk) => {
                if let Err(err) = ingest_chunk(file_index, total_size, &mut st, chunk) {
                    st.terminal_error = Some(err);
                    cvar.notify_all();
                    return;
                }
                cvar.notify_all();
                if st.upstream_eof {
                    return;
                }
            }
            Err(err) => {
                let is_cancelled = matches!(err, VirtualFileError::Cancelled { .. });
                if is_cancelled {
                    st.closed = true;
                }
                st.terminal_error = Some(err);
                cvar.notify_all();
                drop(st);
                if is_cancelled {
                    cancel_signal.trigger();
                }
                return;
            }
        }
    }
}

fn ingest_chunk(
    file_index: usize,
    total_size: u64,
    st: &mut WindowState,
    chunk: Vec<u8>,
) -> Result<(), VirtualFileError> {
    if chunk.is_empty() {
        return Err(VirtualFileError::UnexpectedEof {
            file_index,
            declared: total_size,
            actual: st.upstream_offset,
        });
    }
    let next_up = st.upstream_offset.saturating_add(chunk.len() as u64);
    if next_up > total_size {
        return Err(VirtualFileError::SizeOverflow {
            file_index,
            declared: total_size,
            actual: next_up,
        });
    }
    st.buffer.extend(chunk);
    st.upstream_offset = next_up;
    if st.upstream_offset >= total_size {
        st.upstream_eof = true;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Barrier,
    };
    use std::time::{Duration, Instant};

    struct BlockingReader {
        entered: Arc<Barrier>,
        cancelled: Arc<AtomicBool>,
    }

    impl RangeReader for BlockingReader {
        fn read_range(
            &self,
            file_index: usize,
            _offset: u64,
            _length: usize,
        ) -> Result<Vec<u8>, VirtualFileError> {
            self.entered.wait();
            while !self.cancelled.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(VirtualFileError::Cancelled { file_index })
        }

        fn cancel(&self, _file_index: usize) {
            self.cancelled.store(true, Ordering::Release);
        }
    }

    #[test]
    fn concurrent_cancel_trigger_never_loses_condvar_wakeup_or_deadlocks() {
        for _ in 0..64 {
            let entered = Arc::new(Barrier::new(2));
            let cancelled = Arc::new(AtomicBool::new(false));
            let reader: Arc<dyn RangeReader> = Arc::new(BlockingReader {
                entered: Arc::clone(&entered),
                cancelled: Arc::clone(&cancelled),
            });
            let descriptor = VirtualFileDescriptor {
                name: "sample.bin".to_string(),
                size: 1024 * 1024,
                mime_type: None,
                modified_unix_secs: None,
            };
            let stream = VirtualFileStream::new(0, descriptor, reader);
            let cancel_signal = stream.cancel_signal();

            let cancel_thread = std::thread::spawn(move || {
                // Synchronize with prefetcher entering read_range, then race trigger() against read_into() waiting.
                entered.wait();
                cancel_signal.trigger();
            });

            let started = Instant::now();
            let mut buf = [0u8; 4096];
            let err = stream.read_into(&mut buf).unwrap_err();
            assert!(
                matches!(err, VirtualFileError::Cancelled { file_index: 0 }),
                "expected Cancelled, got {err:?}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "read_into took too long after cancel (possible lost wakeup)"
            );
            cancel_thread.join().unwrap();
        }
    }
}
