use super::discovery::random_hex_token;
use super::RemoteTerminalManager;
use crate::terminal::conpty::ConPtyProcess;
use crate::terminal::pipe::{ElevatedProcess, NamedPipeHandle, PipeIo};
use crate::terminal::protocol::{
    decode_exit_payload, decode_pid_payload, decode_resize_payload, encode_exit_payload,
    encode_resize_payload, extract_preview, read_frame, utc_now_rfc3339, write_frame,
    IncrementalFrameReader, PollFrame, TerminalFrame, TerminalRingBuffer, TerminalSessionInfo,
    Utf8ChunkStitcher, FRAME_EXIT, FRAME_INPUT, FRAME_META, FRAME_OUTPUT, FRAME_PING, FRAME_PONG,
    FRAME_RESIZE, MAX_FRAME_PAYLOAD_BYTES, PERSISTED_TRANSCRIPT_MAX_BYTES, PIPE_FRAME_AUTH,
    PIPE_FRAME_PID,
};
use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const SUBSCRIBER_QUEUE_CAPACITY: usize = 256;
const PING_INTERVAL: Duration = Duration::from_secs(15);

pub(super) enum TerminalBackend {
    LocalConPty {
        conpty: Arc<ConPtyProcess>,
        input_writer: Mutex<Option<File>>,
        output_reader: Mutex<Option<File>>,
    },
    ElevatedPipe {
        pipe: Arc<NamedPipeHandle>,
        helper: Arc<ElevatedProcess>,
    },
}

impl TerminalBackend {
    fn write_input(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        match self {
            Self::LocalConPty { input_writer, .. } => {
                let mut guard = input_writer.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(file) = guard.as_mut() {
                    let _ = file.write_all(data);
                    let _ = file.flush();
                }
            }
            Self::ElevatedPipe { pipe, .. } => {
                let mut io = PipeIo {
                    pipe,
                    read_timeout: None,
                };
                let _ = write_frame(&mut io, FRAME_INPUT, data);
            }
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        match self {
            Self::LocalConPty { conpty, .. } => conpty.resize(cols, rows),
            Self::ElevatedPipe { pipe, .. } => {
                let mut io = PipeIo {
                    pipe,
                    read_timeout: None,
                };
                let _ = write_frame(&mut io, FRAME_RESIZE, &encode_resize_payload(cols, rows));
            }
        }
    }

    fn terminate(&self) {
        match self {
            Self::LocalConPty {
                conpty,
                input_writer,
                ..
            } => {
                conpty.terminate();
                input_writer.lock().unwrap_or_else(|e| e.into_inner()).take();
            }
            Self::ElevatedPipe { pipe, helper } => {
                pipe.close();
                helper.terminate();
            }
        }
    }
}

pub(super) struct SubscriberEntry {
    id: u64,
    tx: SyncSender<TerminalFrame>,
    is_local_window: bool,
    peer_fingerprint: Option<String>,
    revoked: Arc<AtomicBool>,
}

pub(super) struct SessionMutableState {
    pub(super) ring: TerminalRingBuffer,
    pub(super) last_active_at_utc: String,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) pid: Option<u32>,
    pub(super) exit_code: Option<i32>,
    pub(super) exited: bool,
    pub(super) remote_clients: usize,
    pub(super) local_windows: usize,
    pub(super) preview: String,
    pub(super) subscribers: Vec<SubscriberEntry>,
    pub(super) local_pipe: Option<(String, String)>,
}

pub struct LiveTerminalSession {
    pub(super) manager: Weak<RemoteTerminalManager>,
    pub(super) backend: Arc<TerminalBackend>,
    pub(super) id: String,
    pub(super) short_id: String,
    pub(super) title: String,
    pub(super) shell: String,
    pub(super) mode: String,
    pub(super) owner_fingerprint: Option<String>,
    pub(super) created_at_utc: String,
    pub(super) state: Mutex<SessionMutableState>,
    pub(super) next_sub_id: AtomicU64,
    pub(super) local_pipe_stop: Arc<AtomicBool>,
}

impl LiveTerminalSession {
    fn info_from_state(&self, st: &SessionMutableState) -> TerminalSessionInfo {
        TerminalSessionInfo {
            id: self.id.clone(),
            short_id: self.short_id.clone(),
            title: self.title.clone(),
            shell: self.shell.clone(),
            mode: self.mode.clone(),
            status: if st.exited { "exited" } else { "live" }.to_string(),
            pid: st.pid,
            cols: st.cols,
            rows: st.rows,
            created_at_utc: self.created_at_utc.clone(),
            last_active_at_utc: st.last_active_at_utc.clone(),
            exit_code: st.exit_code,
            attached_clients: st.remote_clients,
            local_window_open: st.local_windows > 0,
            preview: st.preview.clone(),
        }
    }

    pub fn get_info(&self) -> TerminalSessionInfo {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.info_from_state(&st)
    }

    pub fn is_exited(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).exited
    }

    pub fn snapshot_scrollback(&self) -> Vec<u8> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ring
            .snapshot(None)
    }

    pub fn snapshot_transcript_tail(&self) -> Vec<u8> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ring
            .snapshot(Some(PERSISTED_TRANSCRIPT_MAX_BYTES))
    }

    pub(super) fn start_reading(self: &Arc<Self>) {
        let session = self.clone();
        let backend = self.backend.clone();
        let name = format!("term-read-{}", self.short_id);
        let spawned = std::thread::Builder::new().name(name).spawn(move || {
            match backend.as_ref() {
                TerminalBackend::LocalConPty {
                    conpty,
                    output_reader,
                    ..
                } => {
                    let reader_opt = output_reader
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .take();
                    if let Some(mut reader) = reader_opt {
                        let mut buf = [0u8; 8192];
                        let mut stitcher = Utf8ChunkStitcher::new();
                        loop {
                            match reader.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    let ready = stitcher.push(&buf[..n]);
                                    if !ready.is_empty() {
                                        session.on_output_received(&ready);
                                    }
                                }
                            }
                        }
                        let tail = stitcher.finish();
                        if !tail.is_empty() {
                            session.on_output_received(&tail);
                        }
                    }
                    let exit_code = conpty
                        .wait_exit_timeout(Duration::from_secs(3))
                        .unwrap_or(-1);
                    session.on_backend_exited(exit_code);
                }
                TerminalBackend::ElevatedPipe { pipe, .. } => {
                    let mut io = PipeIo {
                        pipe,
                        read_timeout: None,
                    };
                    let mut exit_code = 0i32;
                    let mut exit_reported = false;
                    loop {
                        match read_frame(&mut io, MAX_FRAME_PAYLOAD_BYTES) {
                            Ok(Some(frame)) => match frame.frame_type {
                                PIPE_FRAME_PID => {
                                    if let Some(pid) = decode_pid_payload(&frame.payload) {
                                        session.on_pid_updated(pid);
                                    }
                                }
                                FRAME_OUTPUT => {
                                    if !frame.payload.is_empty() {
                                        session.on_output_received(&frame.payload);
                                    }
                                }
                                FRAME_EXIT => {
                                    if let Some(code) = decode_exit_payload(&frame.payload) {
                                        exit_code = code;
                                        exit_reported = true;
                                    }
                                    break;
                                }
                                _ => {}
                            },
                            Ok(None) | Err(_) => break,
                        }
                    }
                    session.on_backend_exited(if exit_reported { exit_code } else { 0 });
                }
            }
        });
        if spawned.is_err() {
            // Without a reader thread the session would never produce output
            // nor transition to exited; surface the spawn failure as an exit.
            self.on_backend_exited(-1);
        }
    }

    fn on_pid_updated(&self, pid: u32) {
        let (info, targets) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.pid = Some(pid);
            let info = self.info_from_state(&st);
            let targets: Vec<_> = st.subscribers.iter().map(|s| s.tx.clone()).collect();
            (info, targets)
        };
        Self::send_meta_to(&targets, &info);
        if let Some(mgr) = self.manager.upgrade() {
            mgr.on_session_updated(self, false);
        }
    }

    fn on_output_received(&self, chunk: &[u8]) {
        let targets = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.ring.append(chunk);
            st.last_active_at_utc = utc_now_rfc3339();
            let recent_tail = st.ring.snapshot(Some(1024));
            st.preview = extract_preview(&st.preview, &recent_tail);
            st.subscribers
                .iter()
                .map(|s| s.tx.clone())
                .collect::<Vec<_>>()
        };
        let frame = TerminalFrame::new(FRAME_OUTPUT, chunk.to_vec());
        for tx in targets {
            let _ = tx.try_send(frame.clone());
        }
    }

    fn on_backend_exited(&self, exit_code: i32) {
        let (info, targets) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.exited {
                return;
            }
            st.exited = true;
            st.exit_code = Some(exit_code);
            st.last_active_at_utc = utc_now_rfc3339();
            st.remote_clients = 0;
            st.local_windows = 0;
            let info = self.info_from_state(&st);
            let targets: Vec<_> = st.subscribers.drain(..).map(|s| s.tx).collect();
            (info, targets)
        };
        self.local_pipe_stop.store(true, Ordering::Release);
        // A client can request the transcript as soon as it observes exit.
        if let Some(mgr) = self.manager.upgrade() {
            mgr.on_session_updated(self, true);
        }
        Self::send_meta_to(&targets, &info);
        let exit_frame = TerminalFrame::new(FRAME_EXIT, encode_exit_payload(exit_code).to_vec());
        for tx in targets {
            let _ = tx.try_send(exit_frame.clone());
        }
    }

    fn send_meta_to(targets: &[SyncSender<TerminalFrame>], info: &TerminalSessionInfo) {
        if targets.is_empty() {
            return;
        }
        if let Ok(bytes) = serde_json::to_vec(info) {
            let frame = TerminalFrame::new(FRAME_META, bytes);
            for tx in targets {
                let _ = tx.try_send(frame.clone());
            }
        }
    }

    fn subscribe(
        &self,
        is_local_window: bool,
        peer_fingerprint: Option<&str>,
    ) -> (
        u64,
        mpsc::Receiver<TerminalFrame>,
        Arc<AtomicBool>,
        Vec<u8>,
        TerminalSessionInfo,
        bool,
        Option<i32>,
    ) {
        let sub_id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE_CAPACITY);
        let revoked = Arc::new(AtomicBool::new(false));
        let (scrollback, info, exited, exit_code, targets) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let scrollback = st.ring.snapshot(None);
            let exited = st.exited;
            let exit_code = st.exit_code;
            if !exited {
                st.subscribers.push(SubscriberEntry {
                    id: sub_id,
                    tx,
                    is_local_window,
                    peer_fingerprint: peer_fingerprint.map(ToOwned::to_owned),
                    revoked: revoked.clone(),
                });
                if is_local_window {
                    st.local_windows += 1;
                } else {
                    st.remote_clients += 1;
                }
            }
            st.last_active_at_utc = utc_now_rfc3339();
            let info = self.info_from_state(&st);
            let targets: Vec<_> = st.subscribers.iter().map(|s| s.tx.clone()).collect();
            (scrollback, info, exited, exit_code, targets)
        };
        Self::send_meta_to(&targets, &info);
        if let Some(mgr) = self.manager.upgrade() {
            mgr.on_session_updated(self, false);
        }
        (sub_id, rx, revoked, scrollback, info, exited, exit_code)
    }

    /// Immediately disconnects remote subscribers matching `peer_fingerprint` (or all remote
    /// subscribers when `peer_fingerprint` is `None`). Returns `(disconnected_count, should_terminate)`.
    pub(super) fn revoke_remote_subscribers(&self, peer_fingerprint: Option<&str>) -> (usize, bool) {
        let (disconnected, info, targets) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut disconnected = 0usize;
            st.subscribers.retain(|sub| {
                if sub.is_local_window {
                    return true;
                }
                let matches = match peer_fingerprint {
                    None => true,
                    Some(fp) => sub
                        .peer_fingerprint
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(fp)),
                };
                if matches {
                    sub.revoked.store(true, Ordering::Release);
                    disconnected += 1;
                    false
                } else {
                    true
                }
            });
            st.remote_clients = st.remote_clients.saturating_sub(disconnected);
            let info = self.info_from_state(&st);
            let targets: Vec<_> = st.subscribers.iter().map(|s| s.tx.clone()).collect();
            (disconnected, info, targets)
        };
        if disconnected > 0 {
            Self::send_meta_to(&targets, &info);
            if let Some(mgr) = self.manager.upgrade() {
                mgr.on_session_updated(self, false);
            }
        }
        let owner_matches = match peer_fingerprint {
            None => true,
            Some(fp) => self
                .owner_fingerprint
                .as_deref()
                .is_some_and(|owner| owner.eq_ignore_ascii_case(fp)),
        };
        (disconnected, owner_matches)
    }

    fn unsubscribe(&self, sub_id: u64, is_local_window: bool) {
        let (removed, info, targets) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let before = st.subscribers.len();
            st.subscribers.retain(|s| s.id != sub_id);
            let removed = st.subscribers.len() < before;
            if removed {
                if is_local_window {
                    st.local_windows = st.local_windows.saturating_sub(1);
                } else {
                    st.remote_clients = st.remote_clients.saturating_sub(1);
                }
            }
            let info = self.info_from_state(&st);
            let targets: Vec<_> = st.subscribers.iter().map(|s| s.tx.clone()).collect();
            (removed, info, targets)
        };
        if removed {
            Self::send_meta_to(&targets, &info);
            if let Some(mgr) = self.manager.upgrade() {
                mgr.on_session_updated(self, false);
            }
        }
    }

    pub fn write_input(&self, data: &[u8]) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.exited {
                return;
            }
            st.last_active_at_utc = utc_now_rfc3339();
        }
        self.backend.write_input(data);
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.exited {
                return;
            }
            st.cols = cols;
            st.rows = rows;
            st.last_active_at_utc = utc_now_rfc3339();
        }
        self.backend.resize(cols, rows);
    }

    pub fn terminate(&self) {
        self.local_pipe_stop.store(true, Ordering::Release);
        self.backend.terminate();
    }

    pub(super) fn ensure_local_attach_pipe(self: &Arc<Self>) -> (String, String) {
        let (pipe_name, token, start_loop) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((p, t)) = &st.local_pipe {
                (p.clone(), t.clone(), false)
            } else {
                let raw = format!("piulink-term-attach-{}-{}", self.short_id, Uuid::new_v4().simple());
                let p = raw[..raw.len().min(48)].to_string();
                let t = random_hex_token(24);
                st.local_pipe = Some((p.clone(), t.clone()));
                (p, t, true)
            }
        };
        if start_loop {
            let session = self.clone();
            let p_clone = pipe_name.clone();
            let t_clone = token.clone();
            let stop = self.local_pipe_stop.clone();
            let _ = std::thread::Builder::new()
                .name(format!("term-local-pipe-{}", self.short_id))
                .spawn(move || {
                    session.accept_local_attach_loop(&p_clone, &t_clone, &stop);
                });
        }
        (pipe_name, token)
    }

    fn accept_local_attach_loop(self: &Arc<Self>, pipe_name: &str, token: &str, stop: &AtomicBool) {
        let expected = token.as_bytes().to_vec();
        while !stop.load(Ordering::Acquire) && !self.is_exited() {
            let pipe = match NamedPipeHandle::create_server(pipe_name, 4) {
                Ok(p) => Arc::new(p),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(200));
                    continue;
                }
            };
            match pipe.wait_for_connection(Duration::from_secs(60), Some(stop)) {
                Ok(true) => {
                    let session = self.clone();
                    let expected_clone = expected.clone();
                    let stop_clone = self.local_pipe_stop.clone();
                    let _ = std::thread::Builder::new()
                        .name(format!("term-local-client-{}", self.short_id))
                        .spawn(move || {
                            let mut auth_io = PipeIo {
                                pipe: &pipe,
                                read_timeout: Some(Duration::from_secs(5)),
                            };
                            let Ok(Some(auth)) = read_frame(&mut auth_io, 512) else {
                                return;
                            };
                            if auth.frame_type != PIPE_FRAME_AUTH
                                || !bool::from(auth.payload.as_slice().ct_eq(&expected_clone))
                            {
                                return;
                            }
                            let mut stream_io = PipeIo {
                                pipe: &pipe,
                                read_timeout: Some(Duration::from_millis(15)),
                            };
                            let _ = session.run_attached_loop(
                                &mut stream_io,
                                Vec::new(),
                                true,
                                None,
                                Some(&stop_clone),
                            );
                        });
                }
                Ok(false) => continue,
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }

    /// Run full-duplex attach loop over a short-timeout `Read + Write` stream (TLS or Named Pipe).
    pub fn run_attached_loop<S: Read + Write + ?Sized>(
        &self,
        stream: &mut S,
        initial_bytes: Vec<u8>,
        is_local_window: bool,
        peer_fingerprint: Option<&str>,
        stop: Option<&AtomicBool>,
    ) -> std::io::Result<()> {
        let (sub_id, rx, revoked, scrollback, meta, exited, exit_code) =
            self.subscribe(is_local_window, peer_fingerprint);
        let result = (|| -> std::io::Result<()> {
            if !is_local_window {
                if let Ok(meta_bytes) = serde_json::to_vec(&meta) {
                    write_frame(stream, FRAME_META, &meta_bytes)?;
                }
            }
            if !scrollback.is_empty() {
                write_frame(stream, FRAME_OUTPUT, &scrollback)?;
            }
            if exited {
                write_frame(stream, FRAME_EXIT, &encode_exit_payload(exit_code.unwrap_or(0)))?;
                return Ok(());
            }

            let mut reader = IncrementalFrameReader::new(initial_bytes, MAX_FRAME_PAYLOAD_BYTES);
            let mut last_ping = Instant::now();

            loop {
                if revoked.load(Ordering::Acquire)
                    || stop.is_some_and(|s| s.load(Ordering::Acquire))
                {
                    break;
                }

                // 1. Drain all queued outgoing frames immediately.
                let mut sent_exit = false;
                let mut disconnected = false;
                loop {
                    match rx.try_recv() {
                        Ok(frame) => {
                            if is_local_window && frame.frame_type == FRAME_META {
                                continue;
                            }
                            write_frame(stream, frame.frame_type, &frame.payload)?;
                            if frame.frame_type == FRAME_EXIT {
                                sent_exit = true;
                                break;
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            disconnected = true;
                            break;
                        }
                    }
                }
                if sent_exit || disconnected {
                    break;
                }

                // 2. Periodic 15s keepalive ping for remote mTLS clients.
                if !is_local_window && last_ping.elapsed() >= PING_INTERVAL {
                    write_frame(stream, FRAME_PING, &[])?;
                    last_ping = Instant::now();
                }

                // 3. Poll incoming frame (returns after <=15ms if idle).
                match reader.poll_read(stream)? {
                    PollFrame::Frame(frame) => match frame.frame_type {
                        FRAME_INPUT => {
                            self.write_input(&frame.payload);
                        }
                        FRAME_RESIZE => {
                            if let Some((cols, rows)) = decode_resize_payload(&frame.payload) {
                                self.resize(cols, rows);
                            }
                        }
                        FRAME_PING => {
                            write_frame(stream, FRAME_PONG, &[])?;
                        }
                        FRAME_PONG => {}
                        _ => {}
                    },
                    PollFrame::WouldBlock => {}
                    PollFrame::Eof => break,
                }
            }
            Ok(())
        })();

        self.unsubscribe(sub_id, is_local_window);
        result
    }
}
