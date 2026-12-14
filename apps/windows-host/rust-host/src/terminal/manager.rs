//! Persistent Remote Terminal session manager & HTTP/1.1 + Upgrade route dispatcher.

use crate::terminal::conpty::ConPtyProcess;
use crate::terminal::pipe::{
    is_current_process_elevated, launch_shell_open, ElevatedProcess, ElevationError,
    NamedPipeHandle, PipeIo,
};
use crate::terminal::protocol::{
    decode_exit_payload, decode_pid_payload, decode_resize_payload, encode_exit_payload,
    encode_resize_payload, extract_preview, is_valid_session_id, read_frame, utc_now_rfc3339,
    write_frame, CreateTerminalSessionRequest, IncrementalFrameReader, PollFrame, TerminalFrame,
    TerminalRingBuffer, TerminalSessionInfo, TerminalSessionsResponse, TerminalTranscriptResponse,
    FRAME_EXIT, FRAME_INPUT, FRAME_META, FRAME_OUTPUT, FRAME_PING, FRAME_PONG, FRAME_RESIZE,
    MAX_FRAME_PAYLOAD_BYTES, PERSISTED_TRANSCRIPT_MAX_BYTES, PIPE_FRAME_AUTH, PIPE_FRAME_PID,
    PROTOCOL_VERSION, RING_BUFFER_CAPACITY_BYTES, UPGRADE_PROTOCOL,
};
use base64::Engine as _;
use piulink_host_core::companion::{TerminalHttpRequest, TerminalHttpStream};
use rand::RngCore;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const MAX_STORED_SESSIONS: usize = 100;
const SUBSCRIBER_QUEUE_CAPACITY: usize = 256;
const ELEVATION_TIMEOUT: Duration = Duration::from_secs(30);
const PING_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug)]
pub enum CreateSessionError {
    InvalidRequest(String),
    AdminElevationDenied(String),
    StartFailed(String),
}

pub fn default_history_directory() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local)
                .join("PiuLink")
                .join("TerminalHistory");
        }
    }
    PathBuf::from(".").join("PiuLink").join("TerminalHistory")
}

pub fn find_executable_on_path(file_name: &str) -> Option<PathBuf> {
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        let candidate = dir.join(file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_pwsh_executable() -> Option<PathBuf> {
    if let Some(found) = find_executable_on_path("pwsh.exe") {
        return Some(found);
    }
    let default_install = PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
    if default_install.is_file() {
        return Some(default_install);
    }
    None
}

pub fn detect_default_shell() -> &'static str {
    if resolve_pwsh_executable().is_some() {
        "pwsh"
    } else {
        "powershell"
    }
}

pub fn resolve_shell(requested: Option<&str>) -> Result<(String, String), String> {
    let normalized = match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_ascii_lowercase(),
        None => detect_default_shell().to_string(),
    };
    match normalized.as_str() {
        "pwsh" | "pwsh.exe" => {
            if let Some(pwsh) = resolve_pwsh_executable() {
                Ok(("pwsh".to_string(), format!("\"{}\" -NoLogo", pwsh.display())))
            } else {
                Ok(("powershell".to_string(), "powershell.exe -NoLogo".to_string()))
            }
        }
        "powershell" | "powershell.exe" => {
            Ok(("powershell".to_string(), "powershell.exe -NoLogo".to_string()))
        }
        "cmd" | "cmd.exe" => Ok(("cmd".to_string(), "cmd.exe".to_string())),
        _ => Err(format!(
            "Unsupported shell '{}'. Supported values: pwsh, powershell, cmd.",
            requested.unwrap_or("")
        )),
    }
}

pub fn resolve_windows_terminal_executable() -> Option<PathBuf> {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let candidate = PathBuf::from(local)
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    find_executable_on_path("wt.exe")
}

fn random_hex_token(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut s = String::with_capacity(byte_len * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

enum TerminalBackend {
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

struct SubscriberEntry {
    id: u64,
    tx: SyncSender<TerminalFrame>,
}

struct SessionMutableState {
    ring: TerminalRingBuffer,
    last_active_at_utc: String,
    cols: u16,
    rows: u16,
    pid: Option<u32>,
    exit_code: Option<i32>,
    exited: bool,
    remote_clients: usize,
    local_windows: usize,
    preview: String,
    subscribers: Vec<SubscriberEntry>,
    local_pipe: Option<(String, String)>,
}

pub struct LiveTerminalSession {
    manager: Weak<RemoteTerminalManager>,
    backend: Arc<TerminalBackend>,
    id: String,
    short_id: String,
    title: String,
    shell: String,
    mode: String,
    created_at_utc: String,
    state: Mutex<SessionMutableState>,
    next_sub_id: AtomicU64,
    local_pipe_stop: Arc<AtomicBool>,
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

    fn start_reading(self: &Arc<Self>) {
        let session = self.clone();
        let backend = self.backend.clone();
        let name = format!("term-read-{}", self.short_id);
        let _ = std::thread::Builder::new().name(name).spawn(move || {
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
                        loop {
                            match reader.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => session.on_output_received(&buf[..n]),
                            }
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
            st.preview = extract_preview(&st.preview, chunk);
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
        Self::send_meta_to(&targets, &info);
        let exit_frame = TerminalFrame::new(FRAME_EXIT, encode_exit_payload(exit_code).to_vec());
        for tx in targets {
            let _ = tx.try_send(exit_frame.clone());
        }
        if let Some(mgr) = self.manager.upgrade() {
            mgr.on_session_updated(self, true);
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
    ) -> (
        u64,
        mpsc::Receiver<TerminalFrame>,
        Vec<u8>,
        TerminalSessionInfo,
        bool,
        Option<i32>,
    ) {
        let sub_id = self.next_sub_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE_CAPACITY);
        let (scrollback, info, exited, exit_code, targets) = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let scrollback = st.ring.snapshot(None);
            let exited = st.exited;
            let exit_code = st.exit_code;
            if !exited {
                st.subscribers.push(SubscriberEntry {
                    id: sub_id,
                    tx,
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
        (sub_id, rx, scrollback, info, exited, exit_code)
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

    fn ensure_local_attach_pipe(self: &Arc<Self>) -> (String, String) {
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
        stop: Option<&AtomicBool>,
    ) -> std::io::Result<()> {
        let (sub_id, rx, scrollback, meta, exited, exit_code) = self.subscribe(is_local_window);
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
                if stop.is_some_and(|s| s.load(Ordering::Acquire)) {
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

struct ManagerState {
    live_sessions: HashMap<String, Arc<LiveTerminalSession>>,
    history: HashMap<String, TerminalSessionInfo>,
}

pub struct RemoteTerminalManager {
    history_dir: PathBuf,
    sessions_index_path: PathBuf,
    state: Mutex<ManagerState>,
    shutdown: AtomicBool,
    allow_local_window_launch: bool,
}

impl RemoteTerminalManager {
    pub fn new(history_dir: PathBuf, allow_local_window_launch: bool) -> Arc<Self> {
        let sessions_index_path = history_dir.join("sessions.json");
        let mgr = Arc::new(Self {
            history_dir,
            sessions_index_path,
            state: Mutex::new(ManagerState {
                live_sessions: HashMap::new(),
                history: HashMap::new(),
            }),
            shutdown: AtomicBool::new(false),
            allow_local_window_launch,
        });
        mgr.load_history_on_startup();
        mgr
    }

    pub fn resolve_cli_executable() -> Option<PathBuf> {
        let mut candidates = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("piulink-host.exe"));
                candidates.push(dir.join("PiuLink.Host.Cli.exe"));
            }
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            let base = PathBuf::from(pf).join("ATIPiu Labs").join("PiuLink Host");
            candidates.push(base.join("piulink-host.exe"));
            candidates.push(base.join("PiuLink.Host.Cli.exe"));
        }
        candidates.into_iter().find(|p| p.is_file())
    }

    pub fn get_sessions_response(&self) -> TerminalSessionsResponse {
        TerminalSessionsResponse {
            protocol_version: PROTOCOL_VERSION,
            platform: "windows".to_string(),
            default_shell: detect_default_shell().to_string(),
            supports_admin: true,
            sessions: self.list_sessions(),
        }
    }

    pub fn list_sessions(&self) -> Vec<TerminalSessionInfo> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut list = Vec::with_capacity(st.live_sessions.len() + st.history.len());
        for live in st.live_sessions.values() {
            list.push(live.get_info());
        }
        for archived in st.history.values() {
            if !st.live_sessions.contains_key(&archived.id) {
                list.push(archived.clone());
            }
        }
        list.sort_by(|a, b| {
            let a_live = a.status == "live";
            let b_live = b.status == "live";
            b_live
                .cmp(&a_live)
                .then_with(|| b.last_active_at_utc.cmp(&a.last_active_at_utc))
        });
        list
    }

    pub fn get_session_info(&self, id: &str) -> Option<TerminalSessionInfo> {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(live) = st.live_sessions.get(id) {
            return Some(live.get_info());
        }
        st.history.get(id).cloned()
    }

    pub fn create_session(
        self: &Arc<Self>,
        req: CreateTerminalSessionRequest,
    ) -> Result<TerminalSessionInfo, CreateSessionError> {
        let mode = match req.mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(m) => m.to_ascii_lowercase(),
            None => "standard".to_string(),
        };
        if mode != "standard" && mode != "admin" {
            return Err(CreateSessionError::InvalidRequest(
                "Mode must be 'standard' or 'admin'.".to_string(),
            ));
        }

        let (shell_name, command_line) =
            resolve_shell(req.shell.as_deref()).map_err(CreateSessionError::InvalidRequest)?;
        let cols = req.cols.unwrap_or(120).clamp(20, 500);
        let rows = req.rows.unwrap_or(32).clamp(6, 500);
        let open_local_window = req.open_local_window.unwrap_or(true);

        let id = Uuid::new_v4().simple().to_string();
        let short_id = id[..6].to_ascii_uppercase();
        let mut title = match req.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(t) => t.to_string(),
            None => format!("PiuLink Terminal #{short_id}"),
        };
        if title.chars().count() > 100 {
            title = title.chars().take(100).collect();
        }

        let (backend, initial_pid) = if mode == "admin" && !is_current_process_elevated() {
            let cli_path = Self::resolve_cli_executable().ok_or_else(|| {
                CreateSessionError::AdminElevationDenied(
                    "Could not locate piulink-host.exe to elevate administrator terminal."
                        .to_string(),
                )
            })?;
            let (pipe, helper) =
                Self::start_elevated_helper(&cli_path, &shell_name, cols, rows, &self.shutdown)?;
            (
                Arc::new(TerminalBackend::ElevatedPipe { pipe, helper }),
                None,
            )
        } else {
            let mut conpty = ConPtyProcess::start(&command_line, cols, rows, None)
                .map_err(|e| CreateSessionError::StartFailed(e.to_string()))?;
            let pid = conpty.pid();
            let (input_writer, output_reader) = conpty.take_io();
            (
                Arc::new(TerminalBackend::LocalConPty {
                    conpty: Arc::new(conpty),
                    input_writer: Mutex::new(input_writer),
                    output_reader: Mutex::new(output_reader),
                }),
                Some(pid),
            )
        };

        let now = utc_now_rfc3339();
        let session = Arc::new(LiveTerminalSession {
            manager: Arc::downgrade(self),
            backend,
            id: id.clone(),
            short_id,
            title,
            shell: shell_name,
            mode,
            created_at_utc: now.clone(),
            state: Mutex::new(SessionMutableState {
                ring: TerminalRingBuffer::new(RING_BUFFER_CAPACITY_BYTES),
                last_active_at_utc: now,
                cols,
                rows,
                pid: initial_pid,
                exit_code: None,
                exited: false,
                remote_clients: 0,
                local_windows: 0,
                preview: String::new(),
                subscribers: Vec::new(),
                local_pipe: None,
            }),
            next_sub_id: AtomicU64::new(1),
            local_pipe_stop: Arc::new(AtomicBool::new(false)),
        });

        let info = session.get_info();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.live_sessions.insert(id.clone(), session.clone());
            st.history.insert(id.clone(), info);
        }
        session.start_reading();
        self.persist_history_index();

        if open_local_window && self.allow_local_window_launch {
            let _ = self.open_local_window(&id);
        }

        Ok(session.get_info())
    }

    fn start_elevated_helper(
        cli_path: &Path,
        shell_name: &str,
        cols: u16,
        rows: u16,
        stop: &AtomicBool,
    ) -> Result<(Arc<NamedPipeHandle>, Arc<ElevatedProcess>), CreateSessionError> {
        let pipe_name = format!("piulink-term-helper-{}", Uuid::new_v4().simple());
        let token = random_hex_token(32);
        let pipe = Arc::new(NamedPipeHandle::create_server(&pipe_name, 1).map_err(|e| {
            CreateSessionError::StartFailed(format!("Failed to create helper pipe: {e}"))
        })?);

        let args = format!(
            "terminal-helper --pipe {pipe_name} --token {token} --shell {shell_name} --cols {cols} --rows {rows}"
        );
        let helper = Arc::new(ElevatedProcess::spawn(cli_path, &args).map_err(|e| match e {
            ElevationError::Denied(msg) => CreateSessionError::AdminElevationDenied(msg),
        })?);

        let deadline = Instant::now() + ELEVATION_TIMEOUT;
        let connected = loop {
            if let Some(code) = helper.exit_code_if_exited() {
                return Err(CreateSessionError::AdminElevationDenied(format!(
                    "Elevated terminal helper exited before connecting (code {code})."
                )));
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                helper.terminate();
                return Err(CreateSessionError::AdminElevationDenied(
                    "Timed out waiting for administrator elevation.".to_string(),
                ));
            }
            let slice = rem.min(Duration::from_millis(250));
            match pipe.wait_for_connection(slice, Some(stop)) {
                Ok(true) => break true,
                Ok(false) => {
                    if stop.load(Ordering::Acquire) {
                        helper.terminate();
                        return Err(CreateSessionError::AdminElevationDenied(
                            "Host is shutting down.".to_string(),
                        ));
                    }
                }
                Err(err) => {
                    helper.terminate();
                    return Err(CreateSessionError::AdminElevationDenied(format!(
                        "Failed waiting for elevated helper pipe: {err}"
                    )));
                }
            }
        };
        if !connected {
            helper.terminate();
            return Err(CreateSessionError::AdminElevationDenied(
                "Timed out waiting for administrator elevation.".to_string(),
            ));
        }

        let auth_timeout = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_secs(2));
        let mut auth_io = PipeIo {
            pipe: &pipe,
            read_timeout: Some(auth_timeout),
        };
        let auth = read_frame(&mut auth_io, 1024)
            .ok()
            .flatten()
            .filter(|f| {
                f.frame_type == PIPE_FRAME_AUTH
                    && bool::from(f.payload.as_slice().ct_eq(token.as_bytes()))
            });
        if auth.is_none() {
            helper.terminate();
            return Err(CreateSessionError::AdminElevationDenied(
                "Elevated terminal helper failed pipe authentication.".to_string(),
            ));
        }

        Ok((pipe, helper))
    }

    pub fn get_transcript(&self, id: &str) -> Option<TerminalTranscriptResponse> {
        let (info, bytes) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(live) = st.live_sessions.get(id) {
                (live.get_info(), live.snapshot_scrollback())
            } else if let Some(archived) = st.history.get(id) {
                let log_path = self.transcript_path(id);
                let bytes = std::fs::read(log_path).unwrap_or_default();
                (archived.clone(), bytes)
            } else {
                return None;
            }
        };
        Some(TerminalTranscriptResponse {
            id: info.id,
            short_id: info.short_id,
            status: info.status,
            mode: info.mode,
            exit_code: info.exit_code,
            transcript_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    /// Returns `(found, is_live, local_window_open)`.
    pub fn open_local_window(&self, id: &str) -> (bool, bool, bool) {
        let live = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(live) = st.live_sessions.get(id) {
                live.clone()
            } else {
                return (st.history.contains_key(id), false, false);
            }
        };
        if live.is_exited() {
            return (true, false, false);
        }
        let info = live.get_info();
        if info.local_window_open {
            return (true, true, true);
        }
        let (pipe_name, token) = live.ensure_local_attach_pipe();
        if !self.allow_local_window_launch {
            return (true, true, false);
        }
        let Some(cli_path) = Self::resolve_cli_executable() else {
            return (true, true, false);
        };
        let mode_label = if info.mode == "admin" { "管理员" } else { "标准" };
        let window_title = format!("PiuLink Terminal #{} [{mode_label}]", info.short_id);
        let attach_args = format!("terminal-attach {} --pipe {pipe_name} --token {token}", info.id);

        if let Some(wt_path) = resolve_windows_terminal_executable() {
            let wt_args = format!(
                "--title \"{window_title}\" -- \"{}\" {attach_args}",
                cli_path.display()
            );
            if launch_shell_open(&wt_path, &wt_args).is_ok() {
                return (true, true, true);
            }
        }
        if launch_shell_open(&cli_path, &attach_args).is_ok() {
            return (true, true, true);
        }
        (true, true, false)
    }

    pub fn delete_session(&self, id: &str, remove_history: bool) -> bool {
        let live = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.live_sessions.contains_key(id) && !st.history.contains_key(id) {
                return false;
            }
            st.live_sessions.get(id).cloned()
        };

        if let Some(live) = live {
            live.terminate();
            if remove_history {
                {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.live_sessions.remove(id);
                    st.history.remove(id);
                }
                self.delete_transcript_file(id);
                self.persist_history_index();
            }
            return true;
        }

        if remove_history {
            {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                st.history.remove(id);
            }
            self.delete_transcript_file(id);
            self.persist_history_index();
        }
        true
    }

    pub fn attach_remote_stream(
        &self,
        id: &str,
        stream: &mut dyn TerminalHttpStream,
        initial_bytes: Vec<u8>,
        initial_cols: Option<u16>,
        initial_rows: Option<u16>,
    ) -> std::io::Result<bool> {
        let (live, archived) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let live = st.live_sessions.get(id).cloned();
            let archived = if live.is_none() {
                st.history.get(id).cloned()
            } else {
                None
            };
            (live, archived)
        };

        if live.is_none() && archived.is_none() {
            return Ok(false);
        }

        if let Some(archived) = archived {
            let replay = std::fs::read(self.transcript_path(id)).unwrap_or_default();
            if let Ok(meta_bytes) = serde_json::to_vec(&archived) {
                write_frame(stream, FRAME_META, &meta_bytes)?;
            }
            if !replay.is_empty() {
                write_frame(stream, FRAME_OUTPUT, &replay)?;
            }
            write_frame(
                stream,
                FRAME_EXIT,
                &encode_exit_payload(archived.exit_code.unwrap_or(0)),
            )?;
            return Ok(true);
        }

        let live = live.unwrap();
        if let (Some(c), Some(r)) = (initial_cols, initial_rows) {
            if (10..=500).contains(&c) && (4..=500).contains(&r) {
                live.resize(c, r);
            }
        }
        stream.set_terminal_streaming_mode()?;
        live.run_attached_loop(stream, initial_bytes, false, Some(&self.shutdown))?;
        Ok(true)
    }

    pub fn shutdown(&self) {
        if self.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        let sessions: Vec<Arc<LiveTerminalSession>> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.live_sessions.values().cloned().collect()
        };
        for session in sessions {
            self.write_transcript_tail(&session.id, &session.snapshot_transcript_tail());
            session.terminate();
        }
        self.persist_history_index();
    }

    fn on_session_updated(&self, session: &LiveTerminalSession, persist_transcript: bool) {
        let info = session.get_info();
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.history.insert(info.id.clone(), info.clone());
            if info.status == "exited" {
                st.live_sessions.remove(&info.id);
            }
        }
        if persist_transcript {
            self.write_transcript_tail(&info.id, &session.snapshot_transcript_tail());
        }
        self.persist_history_index();
    }

    fn transcript_path(&self, id: &str) -> PathBuf {
        self.history_dir.join(format!("{id}.log"))
    }

    fn write_transcript_tail(&self, id: &str, bytes: &[u8]) {
        let _ = std::fs::create_dir_all(&self.history_dir);
        let target = self.transcript_path(id);
        let tmp = self.history_dir.join(format!("{id}.log.tmp"));
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &target);
        }
    }

    fn delete_transcript_file(&self, id: &str) {
        let _ = std::fs::remove_file(self.transcript_path(id));
    }

    fn load_history_on_startup(&self) {
        let Ok(raw) = std::fs::read_to_string(&self.sessions_index_path) else {
            return;
        };
        let Ok(items) = serde_json::from_str::<Vec<TerminalSessionInfo>>(&raw) else {
            return;
        };
        let mut changed = false;
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for mut item in items {
                if item.id.trim().is_empty() {
                    continue;
                }
                if item.status.eq_ignore_ascii_case("live") {
                    item.status = "exited".to_string();
                    item.pid = None;
                    item.attached_clients = 0;
                    item.local_window_open = false;
                    changed = true;
                } else if item.attached_clients != 0 || item.local_window_open {
                    item.attached_clients = 0;
                    item.local_window_open = false;
                    changed = true;
                }
                st.history.insert(item.id.clone(), item);
            }
        }
        if changed {
            self.persist_history_index();
        }
    }

    fn persist_history_index(&self) {
        let _ = std::fs::create_dir_all(&self.history_dir);
        let snapshot: Vec<TerminalSessionInfo> = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut items: Vec<TerminalSessionInfo> = st.history.values().cloned().collect();
            items.sort_by(|a, b| {
                let a_live = a.status == "live";
                let b_live = b.status == "live";
                b_live
                    .cmp(&a_live)
                    .then_with(|| b.last_active_at_utc.cmp(&a.last_active_at_utc))
            });
            items.truncate(MAX_STORED_SESSIONS);

            if st.history.len() > MAX_STORED_SESSIONS {
                let keep: HashSet<String> = items.iter().map(|s| s.id.clone()).collect();
                let stale: Vec<String> = st
                    .history
                    .keys()
                    .filter(|k| !keep.contains(*k) && !st.live_sessions.contains_key(*k))
                    .cloned()
                    .collect();
                for id in stale {
                    st.history.remove(&id);
                    self.delete_transcript_file(&id);
                }
            }
            items
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&snapshot) {
            let tmp = self.history_dir.join("sessions.json.tmp");
            if std::fs::write(&tmp, bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &self.sessions_index_path);
            }
        }
    }
}

impl Drop for RemoteTerminalManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn write_http_json(
    stream: &mut dyn TerminalHttpStream,
    status: u16,
    body: &serde_json::Value,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.trim_start_matches('?').split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k).to_ascii_lowercase(), percent_decode(v));
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Dispatch `/v1/terminal/*` HTTP requests from `DisplayCompanionServer`.
pub fn handle_terminal_http(
    manager: &Arc<RemoteTerminalManager>,
    req: TerminalHttpRequest<'_>,
    stream: &mut dyn TerminalHttpStream,
) -> std::io::Result<()> {
    let (path, query) = match req.raw_target.split_once('?') {
        Some((p, q)) => (p, parse_query_params(q)),
        None => (req.raw_target, HashMap::new()),
    };

    if req.method == "GET" && path == "/v1/terminal/sessions" {
        let resp = manager.get_sessions_response();
        return write_http_json(stream, 200, &serde_json::to_value(resp).unwrap_or_default());
    }

    if req.method == "POST" && path == "/v1/terminal/sessions" {
        let create_req = if req.body.is_empty() {
            CreateTerminalSessionRequest::default()
        } else {
            match serde_json::from_slice::<CreateTerminalSessionRequest>(&req.body) {
                Ok(parsed) => parsed,
                Err(_) => {
                    return write_http_json(
                        stream,
                        400,
                        &serde_json::json!({
                            "error": "invalid_json",
                            "message": "Invalid JSON request body."
                        }),
                    );
                }
            }
        };

        return match manager.create_session(create_req) {
            Ok(info) => {
                write_http_json(stream, 201, &serde_json::to_value(info).unwrap_or_default())
            }
            Err(CreateSessionError::AdminElevationDenied(msg)) => write_http_json(
                stream,
                403,
                &serde_json::json!({
                    "error": "admin_elevation_denied",
                    "message": msg
                }),
            ),
            Err(CreateSessionError::InvalidRequest(msg)) => write_http_json(
                stream,
                400,
                &serde_json::json!({
                    "error": "invalid_request",
                    "message": msg
                }),
            ),
            Err(CreateSessionError::StartFailed(msg)) => write_http_json(
                stream,
                503,
                &serde_json::json!({
                    "error": "terminal_start_failed",
                    "message": msg
                }),
            ),
        };
    }

    const SESSION_PREFIX: &str = "/v1/terminal/sessions/";
    if let Some(rest) = path.strip_prefix(SESSION_PREFIX) {
        let segments: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        if !segments.is_empty() {
            let session_id = percent_decode(segments[0]);
            if !is_valid_session_id(&session_id) {
                return write_http_json(
                    stream,
                    400,
                    &serde_json::json!({ "error": "invalid_session_id" }),
                );
            }

            if segments.len() == 1 && req.method == "DELETE" {
                let remove_history = query
                    .get("removehistory")
                    .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
                if !manager.delete_session(&session_id, remove_history) {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                }
                return write_http_json(stream, 200, &serde_json::json!({ "ok": true }));
            }

            if segments.len() == 2 && segments[1] == "transcript" && req.method == "GET" {
                let Some(transcript) = manager.get_transcript(&session_id) else {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                };
                return write_http_json(
                    stream,
                    200,
                    &serde_json::to_value(transcript).unwrap_or_default(),
                );
            }

            if segments.len() == 2 && segments[1] == "window" && req.method == "POST" {
                let (found, is_live, local_window_open) = manager.open_local_window(&session_id);
                if !found {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                }
                if !is_live {
                    return write_http_json(
                        stream,
                        409,
                        &serde_json::json!({ "error": "session_exited" }),
                    );
                }
                return write_http_json(
                    stream,
                    200,
                    &serde_json::json!({ "ok": true, "localWindowOpen": local_window_open }),
                );
            }

            if segments.len() == 2 && segments[1] == "attach" && req.method == "GET" {
                let upgrade_ok = req
                    .headers
                    .get("upgrade")
                    .is_some_and(|v| v.eq_ignore_ascii_case(UPGRADE_PROTOCOL))
                    && req
                        .headers
                        .get("connection")
                        .is_some_and(|v| v.to_ascii_lowercase().contains("upgrade"));
                if !upgrade_ok {
                    return write_http_json(
                        stream,
                        400,
                        &serde_json::json!({ "error": "invalid_terminal_upgrade" }),
                    );
                }

                if manager.get_session_info(&session_id).is_none() {
                    return write_http_json(
                        stream,
                        404,
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                }

                let cols = query.get("cols").and_then(|v| v.parse::<u16>().ok());
                let rows = query.get("rows").and_then(|v| v.parse::<u16>().ok());

                let switching = format!(
                    "HTTP/1.1 101 Switching Protocols\r\n\
                     Connection: Upgrade\r\n\
                     Upgrade: {UPGRADE_PROTOCOL}\r\n\r\n"
                );
                stream.write_all(switching.as_bytes())?;
                stream.flush()?;

                let _ = manager.attach_remote_stream(
                    &session_id,
                    stream,
                    req.initial_stream_bytes,
                    cols,
                    rows,
                )?;
                return Ok(());
            }
        }
    }

    write_http_json(stream, 404, &serde_json::json!({ "error": "not_found" }))
}
