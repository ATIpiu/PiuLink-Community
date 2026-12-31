use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

use piulink_tunnel::assist_p2p::{self, AssistP2pHandle, PeerOffer};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_TRANSFER_BYTES: u64 = 512 * 1024 * 1024;
const MAX_SHELL_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_HEADER_LINES: usize = 64;
const MAX_CONCURRENT_CONNS: usize = 8;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const MOVEFILE_REPLACE_EXISTING: u32 = 0x00000001;
const MOVEFILE_WRITE_THROUGH: u32 = 0x00000008;

#[link(name = "kernel32")]
extern "system" {
    fn MoveFileExW(
        lpExistingFileName: *const u16,
        lpNewFileName: *const u16,
        dwFlags: u32,
    ) -> i32;
    fn GetFinalPathNameByHandleW(
        hFile: *mut std::ffi::c_void,
        lpszFilePath: *mut u16,
        cchFilePath: u32,
        dwFlags: u32,
    ) -> u32;
}

fn system_root_dir() -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

fn system_powershell_exe() -> PathBuf {
    system_root_dir()
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe")
}

fn system_taskkill_exe() -> PathBuf {
    system_root_dir().join("System32").join("taskkill.exe")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn read_bounded_line<R: BufRead>(reader: &mut R, limit: usize) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => {
                if buf.is_empty() {
                    return Ok(None);
                }
                break;
            }
            Ok(_) => {
                if byte[0] == b'\n' {
                    break;
                }
                if byte[0] != b'\r' {
                    if buf.len() >= limit {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "header line too long",
                        ));
                    }
                    buf.push(byte[0]);
                }
            }
            Err(e) => return Err(e),
        }
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[derive(Serialize)]
struct P2pDescriptor {
    port: u16,
    token: String,
    pid: u32,
}

#[derive(Deserialize)]
struct ExecReq {
    command: String,
    #[serde(default = "default_timeout_ms")]
    timeout_ms: u64,
}

fn default_timeout_ms() -> u64 {
    15_000
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PipeStream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
enum ShellEvent {
    Line(String),
    Eof(PipeStream),
    PipeError(PipeStream, String),
}

enum ExecFailure {
    StdinWrite(String),
    PipeBroken {
        partial_output: String,
        detail: String,
    },
    Interrupted,
}

fn spawn_pipe_reader<R: Read + Send + 'static>(
    pipe: R,
    kind: PipeStream,
    tx: mpsc::Sender<ShellEvent>,
    healthy: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut buf = Vec::with_capacity(256);
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => {
                    healthy.store(false, Ordering::Release);
                    let _ = tx.send(ShellEvent::Eof(kind));
                    break;
                }
                Ok(_) => {
                    while matches!(buf.last(), Some(b'\n' | b'\r')) {
                        buf.pop();
                    }
                    let line = String::from_utf8_lossy(&buf).into_owned();
                    if tx.send(ShellEvent::Line(line)).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    healthy.store(false, Ordering::Release);
                    let _ = tx.send(ShellEvent::PipeError(kind, e.to_string()));
                    break;
                }
            }
        }
    })
}

struct ShellWorker {
    child: Child,
    stdin: ChildStdin,
    event_rx: mpsc::Receiver<ShellEvent>,
    stdout_healthy: Arc<AtomicBool>,
    stderr_healthy: Arc<AtomicBool>,
}

impl ShellWorker {
    fn spawn() -> Result<Self, String> {
        let mut child = Command::new(system_powershell_exe())
            .args([
                "-NoLogo",
                "-NoProfile",
                "-Command",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("spawn powershell failed: {e}"))?;

        let stdin = child.stdin.take().ok_or("missing powershell stdin")?;
        let stdout = child.stdout.take().ok_or("missing powershell stdout")?;
        let stderr = child.stderr.take().ok_or("missing powershell stderr")?;

        let (tx, rx) = mpsc::channel::<ShellEvent>();
        let stdout_healthy = Arc::new(AtomicBool::new(true));
        let stderr_healthy = Arc::new(AtomicBool::new(true));
        let _ = spawn_pipe_reader(stdout, PipeStream::Stdout, tx.clone(), stdout_healthy.clone());
        let _ = spawn_pipe_reader(stderr, PipeStream::Stderr, tx, stderr_healthy.clone());

        Ok(Self {
            child,
            stdin,
            event_rx: rx,
            stdout_healthy,
            stderr_healthy,
        })
    }

    fn id(&self) -> u32 {
        self.child.id()
    }

    fn is_healthy(&mut self) -> bool {
        if !self.stdout_healthy.load(Ordering::Acquire) {
            return false;
        }
        matches!(self.child.try_wait(), Ok(None))
    }

    fn exec(
        &mut self,
        cmd: &str,
        timeout_ms: u64,
        interrupt_gen: &AtomicU64,
        expected_gen: u64,
    ) -> Result<(bool, String), ExecFailure> {
        // Drain leftover events from prior commands and detect a previously closed stdout pipe.
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                ShellEvent::Eof(PipeStream::Stdout) => {
                    return Err(ExecFailure::StdinWrite("shell stdout pipe already closed".into()));
                }
                ShellEvent::PipeError(PipeStream::Stdout, err) => {
                    return Err(ExecFailure::StdinWrite(format!(
                        "shell stdout pipe broken: {err}"
                    )));
                }
                ShellEvent::Line(_)
                | ShellEvent::Eof(PipeStream::Stderr)
                | ShellEvent::PipeError(PipeStream::Stderr, _) => {}
            }
        }
        if !self.is_healthy() {
            return Err(ExecFailure::StdinWrite("shell worker is not healthy".into()));
        }

        let mut token_bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut token_bytes);
        let marker = format!("__PL_P2P_DONE_{}__", hex_lower(&token_bytes));
        let payload = format!("{cmd}\r\nWrite-Output \"{marker}\"\r\n");
        self.stdin
            .write_all(payload.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| ExecFailure::StdinWrite(format!("write shell stdin: {e}")))?;

        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(500));
        let mut lines = Vec::new();
        let mut acc_bytes: usize = 0;
        let mut truncated = false;
        while Instant::now() < deadline {
            if interrupt_gen.load(Ordering::Acquire) != expected_gen {
                return Err(ExecFailure::Interrupted);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.event_rx.recv_timeout(left.min(Duration::from_millis(150))) {
                Ok(ShellEvent::Line(line)) => {
                    if line.trim_end_matches('\r') == marker {
                        let mut out = lines.join("\n");
                        if truncated {
                            out.push_str("\n...[output truncated at 2 MiB limit]");
                        }
                        return Ok((true, out));
                    }
                    if !truncated {
                        let add = line.len().saturating_add(1);
                        if acc_bytes.saturating_add(add) <= MAX_SHELL_OUTPUT_BYTES {
                            acc_bytes += add;
                            lines.push(line);
                        } else {
                            truncated = true;
                        }
                    }
                }
                Ok(ShellEvent::Eof(PipeStream::Stdout)) => {
                    let mut out = lines.join("\n");
                    if truncated {
                        out.push_str("\n...[output truncated at 2 MiB limit]");
                    }
                    return Err(ExecFailure::PipeBroken {
                        partial_output: out,
                        detail: "shell stdout pipe closed; session shell will be recreated".into(),
                    });
                }
                Ok(ShellEvent::PipeError(PipeStream::Stdout, err)) => {
                    let mut out = lines.join("\n");
                    if truncated {
                        out.push_str("\n...[output truncated at 2 MiB limit]");
                    }
                    return Err(ExecFailure::PipeBroken {
                        partial_output: out,
                        detail: format!(
                            "shell stdout pipe error ({err}); session shell will be recreated"
                        ),
                    });
                }
                Ok(ShellEvent::Eof(PipeStream::Stderr) | ShellEvent::PipeError(PipeStream::Stderr, _)) => {
                    // Stderr closing alone must not silence stdout if stdout is still healthy.
                    let _ = self.stderr_healthy.load(Ordering::Relaxed);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !self.is_healthy() {
                        let mut out = lines.join("\n");
                        if truncated {
                            out.push_str("\n...[output truncated at 2 MiB limit]");
                        }
                        return Err(ExecFailure::PipeBroken {
                            partial_output: out,
                            detail: "shell process exited unexpectedly; session shell will be recreated".into(),
                        });
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let mut out = lines.join("\n");
                    if truncated {
                        out.push_str("\n...[output truncated at 2 MiB limit]");
                    }
                    return Err(ExecFailure::PipeBroken {
                        partial_output: out,
                        detail: "shell process exited".into(),
                    });
                }
            }
        }
        let mut out = lines.join("\n");
        if truncated {
            out.push_str("\n...[output truncated at 2 MiB limit]");
        }
        Ok((false, out))
    }

    fn kill(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn terminate_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    let _ = Command::new(system_taskkill_exe())
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

struct ConnGuard(Arc<AtomicUsize>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

struct SharedState {
    token: String,
    port: u16,
    shell: Mutex<Option<ShellWorker>>,
    shell_needs_reset: AtomicBool,
    active_shell_pid: AtomicU32,
    interrupt_gen: AtomicU64,
    p2p: Mutex<Option<AssistP2pHandle>>,
    p2p_active: AtomicBool,
}

pub struct LocalAssistService {
    stop: Arc<AtomicBool>,
    port: u16,
    shared: Arc<SharedState>,
    worker: Option<thread::JoinHandle<()>>,
    descriptor_path: PathBuf,
}

impl LocalAssistService {
    pub fn start(temp_dir: &Path) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("bind local assist service failed: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("local_addr failed: {e}"))?
            .port();
        let token = hex_lower(&rand::random::<[u8; 32]>());

        let descriptor_path = temp_dir.join("p2p.json");
        let desc = P2pDescriptor {
            port,
            token: token.clone(),
            pid: std::process::id(),
        };
        let desc_bytes = serde_json::to_vec(&desc).map_err(|e| e.to_string())?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&descriptor_path)
            .and_then(|mut f| f.write_all(&desc_bytes))
            .map_err(|e| format!("write p2p.json failed: {e}"))?;

        let shared = Arc::new(SharedState {
            token,
            port,
            shell: Mutex::new(None),
            shell_needs_reset: AtomicBool::new(false),
            active_shell_pid: AtomicU32::new(0),
            interrupt_gen: AtomicU64::new(0),
            p2p: Mutex::new(None),
            p2p_active: AtomicBool::new(false),
        });
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let shared_bg = shared.clone();
        let active_conns = Arc::new(AtomicUsize::new(0));

        let worker = thread::Builder::new()
            .name("assist-local-http".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    if let Ok(mut stream) = incoming {
                        let prev = active_conns.fetch_add(1, Ordering::AcqRel);
                        let guard = ConnGuard(active_conns.clone());
                        if prev >= MAX_CONCURRENT_CONNS {
                            drop(guard);
                            write_json(&mut stream, 503, r#"{"ok":false,"error":"too many connections"}"#);
                            continue;
                        }
                        let st = shared_bg.clone();
                        if thread::Builder::new()
                            .spawn(move || {
                                let _conn_guard = guard;
                                handle_connection(stream, &st);
                            })
                            .is_err()
                        {
                            // Closure was not launched; `guard` may still be dropped by `spawn` or here if moved.
                        }
                    }
                }
            })
            .map_err(|e| format!("spawn assist-local-http failed: {e}"))?;

        Ok(Self {
            stop,
            port,
            shared,
            worker: Some(worker),
            descriptor_path,
        })
    }

    pub fn is_p2p_active(&self) -> bool {
        self.shared.p2p_active.load(Ordering::Acquire)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Ok(mut guard) = self.shared.p2p.lock() {
            if let Some(mut handle) = guard.take() {
                handle.stop();
            }
        }
        self.shared.p2p_active.store(false, Ordering::Release);
        self.shared.interrupt_gen.fetch_add(1, Ordering::AcqRel);
        let pid = self.shared.active_shell_pid.swap(0, Ordering::AcqRel);
        if pid != 0 {
            terminate_process_tree(pid);
        }
        if let Ok(mut guard) = self.shared.shell.lock() {
            if let Some(shell) = guard.take() {
                shell.kill();
            }
        }
        let _ = fs::remove_file(&self.descriptor_path);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for LocalAssistService {
    fn drop(&mut self) {
        self.stop();
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn handle_connection(mut stream: TcpStream, state: &Arc<SharedState>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let Ok(Some(req_line)) = read_bounded_line(&mut reader, 4096) else {
        return;
    };
    let parts: Vec<&str> = req_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        write_json(&mut stream, 400, r#"{"ok":false,"error":"bad request"}"#);
        return;
    }
    let method = parts[0];
    let target = parts[1];
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let mut headers: HashMap<String, String> = HashMap::new();
    let mut total_hdr_bytes = req_line.len();
    for _ in 0..MAX_HEADER_LINES {
        let Ok(Some(line)) = read_bounded_line(&mut reader, 4096) else {
            return;
        };
        total_hdr_bytes = total_hdr_bytes.saturating_add(line.len());
        if total_hdr_bytes > MAX_HEADER_BYTES {
            write_json(&mut stream, 431, r#"{"ok":false,"error":"headers too large"}"#);
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let expected_auth = format!("Bearer {}", state.token);
    let auth_valid = headers
        .get("authorization")
        .is_some_and(|got| constant_time_eq(got.as_bytes(), expected_auth.as_bytes()));
    if !auth_valid {
        write_json(&mut stream, 401, r#"{"ok":false,"error":"unauthorized"}"#);
        return;
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    match (method, path) {
        ("GET", "/health") => {
            let active = state.p2p_active.load(Ordering::Acquire);
            write_json(
                &mut stream,
                200,
                &format!(r#"{{"ok":true,"p2pActive":{active}}}"#),
            );
        }
        ("POST", "/p2p/start") => {
            if content_len > 64 * 1024 {
                write_json(&mut stream, 413, r#"{"ok":false,"error":"payload too large"}"#);
                return;
            }
            let mut body = vec![0u8; content_len];
            if reader.read_exact(&mut body).is_err() {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"incomplete body"}"#);
                return;
            }
            let Ok(offer) = serde_json::from_slice::<PeerOffer>(&body) else {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"invalid offer JSON"}"#);
                return;
            };
            let st_flag = state.clone();
            match assist_p2p::start_host_session(offer, state.port, move |res| {
                st_flag.p2p_active.store(res.is_ok(), Ordering::Release);
            }) {
                Ok((local_offer, handle)) => {
                    if let Ok(mut guard) = state.p2p.lock() {
                        if let Some(mut prev) = guard.take() {
                            prev.stop();
                        }
                        *guard = Some(handle);
                    }
                    let resp = serde_json::json!({
                        "ok": true,
                        "candidates": local_offer.candidates,
                        "fingerprint": local_offer.fingerprint,
                    });
                    write_json(&mut stream, 200, &resp.to_string());
                }
                Err(e) => {
                    let resp = serde_json::json!({ "ok": false, "error": e });
                    write_json(&mut stream, 500, &resp.to_string());
                }
            }
        }
        ("POST", "/exec") => {
            if content_len > 1024 * 1024 {
                write_json(&mut stream, 413, r#"{"ok":false,"error":"command too large"}"#);
                return;
            }
            let mut body = vec![0u8; content_len];
            if reader.read_exact(&mut body).is_err() {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"incomplete body"}"#);
                return;
            }
            let Ok(req) = serde_json::from_slice::<ExecReq>(&body) else {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"invalid exec JSON"}"#);
                return;
            };
            let mut guard = match state.shell.lock() {
                Ok(g) => g,
                Err(_) => {
                    write_json(&mut stream, 500, r#"{"ok":false,"error":"shell lock poisoned"}"#);
                    return;
                }
            };
            let reset_worker = |guard: &mut Option<ShellWorker>| {
                let prev_pid = state.active_shell_pid.swap(0, Ordering::AcqRel);
                if prev_pid != 0 {
                    terminate_process_tree(prev_pid);
                }
                if let Some(stale) = guard.take() {
                    stale.kill();
                }
            };
            if state.shell_needs_reset.swap(false, Ordering::AcqRel)
                || guard.as_mut().is_some_and(|w| !w.is_healthy())
            {
                reset_worker(&mut guard);
            }
            let expected_gen = state.interrupt_gen.load(Ordering::Acquire);
            let mut attempt = 0u8;
            loop {
                if guard.is_none() {
                    match ShellWorker::spawn() {
                        Ok(w) => {
                            state.active_shell_pid.store(w.id(), Ordering::Release);
                            *guard = Some(w);
                        }
                        Err(e) => {
                            let resp = serde_json::json!({ "ok": false, "error": e });
                            write_json(&mut stream, 500, &resp.to_string());
                            return;
                        }
                    }
                }
                let res = guard.as_mut().unwrap().exec(
                    &req.command,
                    req.timeout_ms,
                    &state.interrupt_gen,
                    expected_gen,
                );
                match res {
                    Ok((completed, output)) => {
                        if !completed && guard.as_mut().is_some_and(|w| !w.is_healthy()) {
                            reset_worker(&mut guard);
                        }
                        let resp = serde_json::json!({
                            "ok": true,
                            "timeout": !completed,
                            "output": output,
                        });
                        write_json(&mut stream, 200, &resp.to_string());
                        return;
                    }
                    Err(ExecFailure::StdinWrite(_)) if attempt == 0 => {
                        // Cached worker died before executing this command; transparently respawn once.
                        attempt += 1;
                        reset_worker(&mut guard);
                        continue;
                    }
                    Err(ExecFailure::StdinWrite(e)) => {
                        reset_worker(&mut guard);
                        let resp = serde_json::json!({
                            "ok": false,
                            "shellReset": true,
                            "error": e,
                        });
                        write_json(&mut stream, 500, &resp.to_string());
                        return;
                    }
                    Err(ExecFailure::PipeBroken {
                        partial_output,
                        detail,
                    }) => {
                        reset_worker(&mut guard);
                        let resp = serde_json::json!({
                            "ok": false,
                            "shellReset": true,
                            "output": partial_output,
                            "error": detail,
                        });
                        write_json(&mut stream, 500, &resp.to_string());
                        return;
                    }
                    Err(ExecFailure::Interrupted) => {
                        reset_worker(&mut guard);
                        let resp = serde_json::json!({
                            "ok": false,
                            "shellReset": true,
                            "error": "shell interrupted",
                        });
                        write_json(&mut stream, 500, &resp.to_string());
                        return;
                    }
                }
            }
        }
        ("POST", "/interrupt") => {
            state.interrupt_gen.fetch_add(1, Ordering::AcqRel);
            state.shell_needs_reset.store(true, Ordering::Release);
            let pid = state.active_shell_pid.swap(0, Ordering::AcqRel);
            if pid != 0 {
                terminate_process_tree(pid);
            }
            // Always drop the worker: after taskkill the powershell child is dead,
            // and a stale worker left in the mutex would swallow the next /exec
            // until its timeout.
            if let Ok(mut guard) = state.shell.try_lock() {
                if let Some(shell) = guard.take() {
                    state.shell_needs_reset.store(false, Ordering::Release);
                    shell.kill();
                }
            }
            write_json(&mut stream, 200, r#"{"ok":true}"#);
        }
        ("POST", "/upload") => {
            if (content_len as u64) > MAX_TRANSFER_BYTES {
                write_json(&mut stream, 413, r#"{"ok":false,"error":"payload too large"}"#);
                return;
            }
            let Some(dest_raw) = query_param(query, "path") else {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"missing path"}"#);
                return;
            };
            let dest = match validate_transfer_path(&dest_raw) {
                Ok(p) => p,
                Err(msg) => {
                    let resp = serde_json::json!({ "ok": false, "error": msg });
                    write_json(&mut stream, 400, &resp.to_string());
                    return;
                }
            };
            if dest.is_dir() || dest.file_name().is_none() {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"invalid destination file"}"#);
                return;
            }
            if let Some(parent) = dest.parent() {
                if !parent.as_os_str().is_empty() {
                    if let Err(e) = fs::create_dir_all(parent) {
                        let resp = serde_json::json!({ "ok": false, "error": format!("create directory failed: {e}") });
                        write_json(&mut stream, 500, &resp.to_string());
                        return;
                    }
                }
            }
            let tmp = dest.with_extension(format!("tmp.{:08x}", rand::random::<u32>()));
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&tmp)
            {
                Ok(f) => f,
                Err(e) => {
                    let resp = serde_json::json!({ "ok": false, "error": format!("create file failed: {e}") });
                    write_json(&mut stream, 500, &resp.to_string());
                    return;
                }
            };
            if let Err(msg) = verify_open_handle_within_allowed_roots(&file, false) {
                drop(file);
                let _ = fs::remove_file(&tmp);
                let resp = serde_json::json!({ "ok": false, "error": msg });
                write_json(&mut stream, 400, &resp.to_string());
                return;
            }
            let mut hasher = Sha256::new();
            let mut remaining = content_len;
            let mut buf = [0u8; 64 * 1024];
            let mut total: u64 = 0;
            while remaining > 0 {
                let to_read = remaining.min(buf.len());
                match reader.read(&mut buf[..to_read]) {
                    Ok(0) => {
                        let _ = fs::remove_file(&tmp);
                        write_json(&mut stream, 400, r#"{"ok":false,"error":"unexpected EOF"}"#);
                        return;
                    }
                    Ok(n) => {
                        if file.write_all(&buf[..n]).is_err() {
                            let _ = fs::remove_file(&tmp);
                            write_json(&mut stream, 500, r#"{"ok":false,"error":"write failed"}"#);
                            return;
                        }
                        hasher.update(&buf[..n]);
                        remaining -= n;
                        total += n as u64;
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        let resp = serde_json::json!({ "ok": false, "error": format!("read body failed: {e}") });
                        write_json(&mut stream, 500, &resp.to_string());
                        return;
                    }
                }
            }
            if let Err(e) = file.flush() {
                let _ = fs::remove_file(&tmp);
                let resp = serde_json::json!({ "ok": false, "error": format!("flush failed: {e}") });
                write_json(&mut stream, 500, &resp.to_string());
                return;
            }
            drop(file);
            if let Err(msg) = verify_replace_destination_safe(&dest) {
                let _ = fs::remove_file(&tmp);
                let resp = serde_json::json!({ "ok": false, "error": msg });
                write_json(&mut stream, 400, &resp.to_string());
                return;
            }
            if let Err(e) = atomic_replace_file(&tmp, &dest) {
                let _ = fs::remove_file(&tmp);
                let resp = serde_json::json!({ "ok": false, "error": format!("rename failed: {e}") });
                write_json(&mut stream, 500, &resp.to_string());
                return;
            }
            let sha = hex_lower(&hasher.finalize());
            let resp = serde_json::json!({ "ok": true, "bytes": total, "sha256": sha });
            write_json(&mut stream, 200, &resp.to_string());
        }
        ("GET", "/download") => {
            let Some(src_raw) = query_param(query, "path") else {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"missing path"}"#);
                return;
            };
            let src = match validate_transfer_path(&src_raw) {
                Ok(p) => p,
                Err(msg) => {
                    let resp = serde_json::json!({ "ok": false, "error": msg });
                    write_json(&mut stream, 400, &resp.to_string());
                    return;
                }
            };
            let mut file = match OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(&src)
            {
                Ok(f) => f,
                Err(e) => {
                    let resp = serde_json::json!({ "ok": false, "error": format!("open failed: {e}") });
                    write_json(&mut stream, 404, &resp.to_string());
                    return;
                }
            };
            let meta = match file.metadata() {
                Ok(m) => m,
                Err(e) => {
                    let resp = serde_json::json!({ "ok": false, "error": format!("stat failed: {e}") });
                    write_json(&mut stream, 500, &resp.to_string());
                    return;
                }
            };
            if !meta.is_file() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"not a regular file"}"#);
                return;
            }
            if let Err(msg) = verify_open_handle_within_allowed_roots(&file, false) {
                let resp = serde_json::json!({ "ok": false, "error": msg });
                write_json(&mut stream, 400, &resp.to_string());
                return;
            }
            let len = meta.len();
            if len > MAX_TRANSFER_BYTES {
                write_json(&mut stream, 413, r#"{"ok":false,"error":"file too large"}"#);
                return;
            }
            let mut hasher = Sha256::new();
            let mut total_hashed: u64 = 0;
            let mut buf = [0u8; 64 * 1024];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        hasher.update(&buf[..n]);
                        total_hashed = total_hashed.saturating_add(n as u64);
                        if total_hashed > MAX_TRANSFER_BYTES {
                            write_json(&mut stream, 413, r#"{"ok":false,"error":"file too large"}"#);
                            return;
                        }
                    }
                    Err(_) => {
                        write_json(&mut stream, 500, r#"{"ok":false,"error":"read failed"}"#);
                        return;
                    }
                }
            }
            let sha = hex_lower(&hasher.finalize());
            if file.seek(SeekFrom::Start(0)).is_err() {
                write_json(&mut stream, 500, r#"{"ok":false,"error":"seek failed"}"#);
                return;
            }
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {total_hashed}\r\nX-Sha256: {sha}\r\nConnection: close\r\n\r\n"
            );
            if stream.write_all(hdr.as_bytes()).is_err() {
                return;
            }
            let mut remaining = total_hashed;
            while remaining > 0 {
                let to_read = (remaining as usize).min(buf.len());
                match file.read(&mut buf[..to_read]) {
                    Ok(0) => break,
                    Ok(n) => {
                        if stream.write_all(&buf[..n]).is_err() {
                            return;
                        }
                        remaining -= n as u64;
                    }
                    Err(_) => break,
                }
            }
            let _ = stream.flush();
        }
        _ => write_json(&mut stream, 404, r#"{"ok":false,"error":"not found"}"#),
    }
}

fn to_wide_os(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn atomic_replace_file(src: &Path, dest: &Path) -> std::io::Result<()> {
    let src_w = to_wide_os(src.as_os_str());
    let dest_w = to_wide_os(dest.as_os_str());
    let ok = unsafe {
        MoveFileExW(
            src_w.as_ptr(),
            dest_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn allowed_transfer_roots() -> Vec<PathBuf> {
    let mut raw_roots: Vec<PathBuf> = Vec::new();
    if let Ok(custom) = std::env::var("PIULINK_ASSIST_TRANSFER_ROOTS") {
        for part in custom.split(';') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                raw_roots.push(PathBuf::from(trimmed));
            }
        }
    }
    if raw_roots.is_empty() {
        for key in ["USERPROFILE", "PUBLIC", "TEMP", "TMP"] {
            if let Some(v) = std::env::var_os(key) {
                if !v.is_empty() {
                    raw_roots.push(PathBuf::from(v));
                }
            }
        }
        let pd = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        raw_roots.push(pd.join("PiuLink"));
        raw_roots.push(pd.join("PiuLinkAssist"));
        raw_roots.push(system_root_dir().join("Temp"));
        raw_roots.push(std::env::temp_dir());
    }
    let mut out = Vec::new();
    for root in raw_roots {
        if let Ok(canon) = fs::canonicalize(&root) {
            out.push(canon);
        }
    }
    out
}

fn normalize_dos_compare_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped.to_ascii_lowercase()
}

fn canonical_path_within_root(path: &Path, root: &Path) -> bool {
    let p = normalize_dos_compare_path(path);
    let r = normalize_dos_compare_path(root);
    if p == r {
        return true;
    }
    let r_slash = if r.ends_with('\\') || r.ends_with('/') {
        r
    } else {
        format!("{r}\\")
    };
    p.starts_with(&r_slash)
}

fn final_path_by_handle(file: &File) -> Result<PathBuf, &'static str> {
    // `VOLUME_NAME_DOS | FILE_NAME_NORMALIZED == 0`
    let raw_handle = file.as_raw_handle() as *mut std::ffi::c_void;
    let needed = unsafe { GetFinalPathNameByHandleW(raw_handle, std::ptr::null_mut(), 0, 0) };
    if needed == 0 || needed > 32768 {
        return Err("cannot resolve final handle path");
    }
    let mut buf = vec![0u16; needed as usize + 2];
    let written =
        unsafe { GetFinalPathNameByHandleW(raw_handle, buf.as_mut_ptr(), buf.len() as u32, 0) };
    if written == 0 || written as usize >= buf.len() {
        return Err("cannot resolve final handle path");
    }
    let final_str = String::from_utf16_lossy(&buf[..written as usize]);
    if final_str.starts_with(r"\\?\UNC\") {
        return Err("UNC and device paths are not allowed");
    }
    Ok(PathBuf::from(final_str))
}

fn verify_open_handle_within_allowed_roots_against(
    file: &File,
    expect_dir: bool,
    roots: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    let meta = file.metadata().map_err(|_| "stat failed")?;
    if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err("reparse points and symlinks are not allowed");
    }
    if expect_dir {
        if !meta.is_dir() {
            return Err("invalid destination parent directory");
        }
    } else if !meta.is_file() {
        return Err("not a regular file");
    }
    let final_path = final_path_by_handle(file)?;
    if !roots
        .iter()
        .any(|r| canonical_path_within_root(&final_path, r))
    {
        return Err("path outside allowed assist transfer directories");
    }
    Ok(final_path)
}

fn verify_open_handle_within_allowed_roots(
    file: &File,
    expect_dir: bool,
) -> Result<PathBuf, &'static str> {
    let roots = allowed_transfer_roots();
    verify_open_handle_within_allowed_roots_against(file, expect_dir, &roots)
}

fn verify_replace_destination_safe(dest: &Path) -> Result<(), &'static str> {
    let Some(parent) = dest.parent() else {
        return Err("invalid destination parent directory");
    };
    let parent_dir = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(parent)
        .map_err(|_| "cannot open destination parent directory")?;
    verify_open_handle_within_allowed_roots(&parent_dir, true)?;
    if let Ok(dest_meta) = fs::symlink_metadata(dest) {
        if dest_meta.is_dir() || (dest_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err("reparse points and symlinks are not allowed");
        }
    }
    Ok(())
}

fn validate_transfer_path(raw: &str) -> Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty path");
    }
    if trimmed.contains('\0') {
        return Err("invalid path character");
    }
    if trimmed.starts_with(r"\\") || trimmed.starts_with("//") {
        return Err("UNC and device paths are not allowed");
    }
    // Reject NTFS Alternate Data Streams (any ':' outside drive prefix `X:`)
    let after_drive = if trimmed.len() >= 2 && trimmed.as_bytes()[1] == b':' {
        &trimmed[2..]
    } else {
        trimmed
    };
    if after_drive.contains(':') {
        return Err("NTFS alternate data streams are not allowed");
    }

    let path = PathBuf::from(trimmed);
    let mut comps = path.components();
    match (comps.next(), comps.next()) {
        (Some(Component::Prefix(pfx)), Some(Component::RootDir)) => {
            if !matches!(pfx.kind(), Prefix::Disk(_)) {
                return Err("only local drive paths are allowed");
            }
        }
        _ => return Err("path must be an absolute local drive path"),
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("parent directory traversal is not allowed");
    }

    // Reject reparse points along the path and any existing ancestors,
    // and verify the deepest existing ancestor resolves inside an allowed root.
    let mut existing_anchor: Option<PathBuf> = None;
    for ancestor in path.ancestors() {
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            // Stop reparse check at drive root (e.g. `C:\`), which is not user-writable.
            if ancestor.parent().is_some()
                && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
            {
                return Err("reparse points and symlinks are not allowed");
            }
            if existing_anchor.is_none() {
                existing_anchor = Some(ancestor.to_path_buf());
            }
        }
    }
    let Some(anchor) = existing_anchor else {
        return Err("no valid existing parent directory");
    };
    let Ok(canon_anchor) = fs::canonicalize(&anchor) else {
        return Err("cannot resolve path");
    };
    let roots = allowed_transfer_roots();
    if !roots
        .iter()
        .any(|r| canonical_path_within_root(&canon_anchor, r))
    {
        return Err("path outside allowed assist transfer directories");
    }
    let Ok(rel) = path.strip_prefix(&anchor) else {
        return Err("invalid path structure");
    };
    Ok(canon_anchor.join(rel))
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        if k == key {
            return Some(url_decode(v));
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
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

fn write_json(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    };
    let hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(hdr.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_transfer_path_blocks_unc_ads_traversal_and_system_dirs() {
        assert!(validate_transfer_path(r"\\server\share\file.txt").is_err());
        assert!(validate_transfer_path(r"\\.\C:\Windows\win.ini").is_err());
        assert!(validate_transfer_path(r"\\?\C:\Windows\win.ini").is_err());
        assert!(validate_transfer_path(r"C:\Temp\evil.txt:hidden").is_err());
        assert!(validate_transfer_path(r"C:\Users\Public\..\Windows\System32\cmd.exe").is_err());
        assert!(validate_transfer_path(r"C:\Windows\System32\drivers\etc\hosts").is_err());
        assert!(validate_transfer_path("relative\\path.txt").is_err());

        let temp_target = std::env::temp_dir().join("piulink_test_transfer_ok.txt");
        let res = validate_transfer_path(&temp_target.to_string_lossy());
        assert!(res.is_ok(), "temp path should be allowed: {res:?}");
    }

    #[test]
    fn query_param_skips_flag_pairs_without_equals() {
        assert_eq!(
            query_param("flag&path=C%3A%5CTemp%5Ca.txt&x=1", "path").as_deref(),
            Some(r"C:\Temp\a.txt")
        );
        assert_eq!(query_param("onlyflag", "path"), None);
    }

    #[test]
    fn verify_open_handle_checks_final_resolved_path_against_roots() {
        let dir = std::env::temp_dir().join(format!(
            "piulink_assist_toctou_{:08x}",
            rand::random::<u32>()
        ));
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("probe.txt");
        fs::write(&file_path, b"hello").unwrap();

        let f = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&file_path)
            .unwrap();
        let canon_dir = fs::canonicalize(&dir).unwrap();
        assert!(verify_open_handle_within_allowed_roots_against(
            &f,
            false,
            std::slice::from_ref(&canon_dir)
        )
        .is_ok());

        let unrelated_root = PathBuf::from(r"C:\Program Files\NonExistentAllowedRoot");
        assert_eq!(
            verify_open_handle_within_allowed_roots_against(&f, false, &[unrelated_root]),
            Err("path outside allowed assist transfer directories")
        );
        drop(f);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pipe_reader_survives_non_utf8_gbk_bytes_without_silencing_subsequent_lines() {
        // GBK bytes for "管道正在被关闭。" followed by a normal ASCII line.
        let payload: Vec<u8> = [
            b"\xb9\xdc\xb5\xc0\xd5\xfd\xd4\xda\xb1\xbb\xb9\xd8\xb1\xd5\r\n".as_slice(),
            b"after-gbk-ok\r\n".as_slice(),
        ]
        .concat();
        let (tx, rx) = mpsc::channel();
        let healthy = Arc::new(AtomicBool::new(true));
        let handle = spawn_pipe_reader(
            std::io::Cursor::new(payload),
            PipeStream::Stdout,
            tx,
            healthy.clone(),
        );
        handle.join().unwrap();

        let mut lines = Vec::new();
        let mut saw_eof = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                ShellEvent::Line(line) => lines.push(line),
                ShellEvent::Eof(PipeStream::Stdout) => saw_eof = true,
                other => panic!("unexpected event: {other:?}"),
            }
        }
        assert_eq!(lines.len(), 2, "must not abort on non-UTF-8 line");
        assert_eq!(lines[1], "after-gbk-ok");
        assert!(saw_eof);
        assert!(!healthy.load(Ordering::Acquire));
    }

    #[test]
    fn shell_worker_detects_pipe_exit_and_recovers_on_respawn() {
        let gen = AtomicU64::new(0);
        let mut worker = ShellWorker::spawn().expect("spawn powershell");
        let (ok, out) = worker
            .exec("Write-Output 'first-ok'", 10_000, &gen, 0)
            .unwrap_or_else(|_| panic!("first exec failed"));
        assert!(ok);
        assert!(out.contains("first-ok"), "unexpected output: {out:?}");

        // Simulate a single command killing the shell / closing stdout pipe.
        let broken = worker.exec("exit 1", 5_000, &gen, 0);
        assert!(
            matches!(broken, Err(ExecFailure::PipeBroken { .. })),
            "expected PipeBroken after shell exit"
        );
        assert!(!worker.is_healthy());
        worker.kill();

        // Respawning a fresh worker restores stdout cleanly.
        let mut recovered = ShellWorker::spawn().expect("respawn powershell");
        let (ok2, out2) = recovered
            .exec("Write-Output 'recovered-ok'", 10_000, &gen, 0)
            .unwrap_or_else(|_| panic!("recovered exec failed"));
        assert!(ok2);
        assert!(out2.contains("recovered-ok"), "unexpected output: {out2:?}");
        recovered.kill();
    }
}
