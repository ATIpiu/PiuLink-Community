//! Persistent Remote Terminal session manager & HTTP/1.1 + Upgrade route dispatcher.

mod discovery;
mod http;
mod session;

#[allow(unused_imports)]
pub use discovery::{
    default_history_directory, detect_default_shell, find_executable_on_path,
    resolve_pwsh_executable, resolve_shell, resolve_windows_terminal_executable,
};
pub use http::handle_terminal_http;
pub use session::LiveTerminalSession;

use discovery::random_hex_token;
use session::{SessionMutableState, TerminalBackend};

use crate::terminal::conpty::ConPtyProcess;
use crate::terminal::pipe::{
    is_current_process_elevated, launch_shell_open, ElevatedProcess, ElevationError,
    NamedPipeHandle, PipeIo,
};
use crate::terminal::protocol::{
    encode_exit_payload, read_frame, utc_now_rfc3339, write_frame, CreateTerminalSessionRequest,
    TerminalRingBuffer, TerminalSessionInfo, TerminalSessionsResponse, TerminalTranscriptResponse,
    FRAME_EXIT, FRAME_META, FRAME_OUTPUT, PIPE_FRAME_AUTH, PROTOCOL_VERSION,
    RING_BUFFER_CAPACITY_BYTES,
};
use base64::Engine as _;
use piulink_host_core::companion::TerminalHttpStream;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use uuid::Uuid;

const MAX_STORED_SESSIONS: usize = 100;
const ELEVATION_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum CreateSessionError {
    InvalidRequest(String),
    AdminElevationDenied(String),
    StartFailed(String),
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

    #[allow(dead_code)]
    pub fn create_session(
        self: &Arc<Self>,
        req: CreateTerminalSessionRequest,
    ) -> Result<TerminalSessionInfo, CreateSessionError> {
        self.create_session_for_peer(req, None)
    }

    pub fn create_session_for_peer(
        self: &Arc<Self>,
        req: CreateTerminalSessionRequest,
        owner_fingerprint: Option<&str>,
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
            owner_fingerprint: owner_fingerprint.map(ToOwned::to_owned),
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
        let live_bytes;
        let (info, archived_path) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(live) = st.live_sessions.get(id) {
                live_bytes = Some(live.snapshot_scrollback());
                (Some(live.get_info()), None)
            } else if let Some(archived) = st.history.get(id) {
                live_bytes = None;
                (Some(archived.clone()), Some(self.transcript_path(id)))
            } else {
                live_bytes = None;
                (None, None)
            }
        };
        let Some(info) = info else { return None };
        // Read archived transcripts outside the lock: a slow disk must not stall the manager.
        let bytes = match live_bytes {
            Some(b) => b,
            None => archived_path
                .map(|p| std::fs::read(p).unwrap_or_default())
                .unwrap_or_default(),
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
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.live_sessions.contains_key(id) && !st.history.contains_key(id) {
                return false;
            }
            if remove_history {
                st.history.remove(id);
                st.live_sessions.remove(id)
            } else {
                st.live_sessions.get(id).cloned()
            }
        };

        if let Some(live) = live {
            live.terminate();
        }

        if remove_history {
            self.delete_transcript_file(id);
            self.persist_history_index();
        }
        true
    }

    #[allow(dead_code)]
    pub fn attach_remote_stream(
        &self,
        id: &str,
        stream: &mut dyn TerminalHttpStream,
        initial_bytes: Vec<u8>,
        initial_cols: Option<u16>,
        initial_rows: Option<u16>,
    ) -> std::io::Result<bool> {
        self.attach_remote_stream_for_peer(id, stream, initial_bytes, initial_cols, initial_rows, None)
    }

    pub fn attach_remote_stream_for_peer(
        &self,
        id: &str,
        stream: &mut dyn TerminalHttpStream,
        initial_bytes: Vec<u8>,
        initial_cols: Option<u16>,
        initial_rows: Option<u16>,
        peer_fingerprint: Option<&str>,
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

        let switching = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Connection: Upgrade\r\n\
             Upgrade: {}\r\n\r\n",
            crate::terminal::protocol::UPGRADE_PROTOCOL
        );
        stream.write_all(switching.as_bytes())?;
        stream.flush()?;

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

        let Some(live) = live else {
            return Err(std::io::Error::other("terminal session missing live PTY process"));
        };
        if let (Some(c), Some(r)) = (initial_cols, initial_rows) {
            if (10..=500).contains(&c) && (4..=500).contains(&r) {
                live.resize(c, r);
            }
        }
        stream.set_terminal_streaming_mode()?;
        live.run_attached_loop(
            stream,
            initial_bytes,
            false,
            peer_fingerprint,
            Some(&self.shutdown),
        )?;
        Ok(true)
    }

    /// Immediately disconnects remote terminal streams and terminates live PTY sessions
    /// for `peer_fingerprint` (or for ALL peers when `peer_fingerprint` is `None`, e.g.
    /// after a host password change). Returns the number of live sessions terminated.
    pub fn revoke_peer_sessions(&self, peer_fingerprint: Option<&str>) -> usize {
        let sessions: Vec<Arc<LiveTerminalSession>> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.live_sessions.values().cloned().collect()
        };
        let mut terminated = 0usize;
        for session in sessions {
            let (_disconnected, should_terminate) =
                session.revoke_remote_subscribers(peer_fingerprint);
            if should_terminate {
                self.write_transcript_tail(&session.id, &session.snapshot_transcript_tail());
                session.terminate();
                terminated += 1;
            }
        }
        terminated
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
        // Only the exit handler archives the session. Keep the live buffer
        // readable until the atomic file replacement finishes outside the lock.
        if !persist_transcript && info.status == "exited" {
            return;
        }
        if persist_transcript {
            if !self.state.lock().unwrap_or_else(|e| e.into_inner()).live_sessions.contains_key(&info.id) {
                return;
            }
            self.write_transcript_tail(&info.id, &session.snapshot_transcript_tail());
        }
        let still_tracked = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !st.live_sessions.contains_key(&info.id) {
                false
            } else {
                st.history.insert(info.id.clone(), info.clone());
                if info.status == "exited" {
                    st.live_sessions.remove(&info.id);
                }
                true
            }
        };
        if !still_tracked {
            // DELETE with removeHistory may have raced the disk write.
            if persist_transcript {
                self.delete_transcript_file(&info.id);
            }
            return;
        }
        self.persist_history_index();
    }

    fn transcript_path(&self, id: &str) -> PathBuf {
        self.history_dir.join(format!("{id}.log"))
    }

    fn write_transcript_tail(&self, id: &str, bytes: &[u8]) {
        static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let _ = std::fs::create_dir_all(&self.history_dir);
        let target = self.transcript_path(id);
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = self
            .history_dir
            .join(format!("{id}.log.tmp.{}.{}", std::process::id(), seq));
        if std::fs::write(&tmp, bytes).is_ok() {
            if std::fs::rename(&tmp, &target).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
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
        let (snapshot, stale): (Vec<TerminalSessionInfo>, Vec<String>) = {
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

            let mut stale: Vec<String> = Vec::new();
            if st.history.len() > MAX_STORED_SESSIONS {
                let keep: HashSet<String> = items.iter().map(|s| s.id.clone()).collect();
                stale = st
                    .history
                    .keys()
                    .filter(|k| !keep.contains(*k) && !st.live_sessions.contains_key(*k))
                    .cloned()
                    .collect();
                for id in &stale {
                    st.history.remove(id);
                }
            }
            (items, stale)
        };
        // Delete transcripts outside the lock: N file removals must not stall the manager.
        for id in stale {
            self.delete_transcript_file(&id);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&snapshot) {
            static IDX_TMP_SEQ: std::sync::atomic::AtomicU64 =
                std::sync::atomic::AtomicU64::new(0);
            let seq = IDX_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = self
                .history_dir
                .join(format!("sessions.json.tmp.{}.{}", std::process::id(), seq));
            if std::fs::write(&tmp, bytes).is_ok() {
                if std::fs::rename(&tmp, &self.sessions_index_path).is_err() {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        }
    }
}

impl Drop for RemoteTerminalManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
