use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
    mpsc, Arc, Mutex,
};
use std::thread;
use std::time::{Duration, Instant};

use piulink_tunnel::assist_p2p::{self, AssistP2pHandle, PeerOffer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const MAX_TRANSFER_BYTES: u64 = 512 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_HEADER_LINES: usize = 64;
const MAX_CONCURRENT_CONNS: usize = 8;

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

struct ShellWorker {
    child: Child,
    stdin: ChildStdin,
    line_rx: mpsc::Receiver<String>,
}

impl ShellWorker {
    fn spawn() -> Result<Self, String> {
        let mut child = Command::new(system_powershell_exe())
            .args([
                "-NoLogo",
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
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

        let (tx, rx) = mpsc::channel::<String>();
        let tx_out = tx.clone();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if tx_out.send(line).is_err() {
                    break;
                }
            }
        });
        thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });

        Ok(Self {
            child,
            stdin,
            line_rx: rx,
        })
    }

    fn id(&self) -> u32 {
        self.child.id()
    }

    fn exec(
        &mut self,
        cmd: &str,
        timeout_ms: u64,
        interrupt_gen: &AtomicU64,
        expected_gen: u64,
    ) -> Result<(bool, String), String> {
        while self.line_rx.try_recv().is_ok() {}
        let marker = format!("__PL_P2P_DONE_{:08x}__", rand::random::<u32>());
        let payload = format!("{cmd}\r\nWrite-Output \"{marker}\"\r\n");
        self.stdin
            .write_all(payload.as_bytes())
            .and_then(|_| self.stdin.flush())
            .map_err(|e| format!("write shell stdin: {e}"))?;

        let deadline = Instant::now() + Duration::from_millis(timeout_ms.max(500));
        let mut lines = Vec::new();
        while Instant::now() < deadline {
            if interrupt_gen.load(Ordering::Acquire) != expected_gen {
                return Err("shell interrupted".into());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.line_rx.recv_timeout(left.min(Duration::from_millis(150))) {
                Ok(line) => {
                    if line.trim() == marker {
                        return Ok((true, lines.join("\n")));
                    }
                    lines.push(line);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("shell process exited".into());
                }
            }
        }
        Ok((false, lines.join("\n")))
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

struct SharedState {
    token: String,
    port: u16,
    shell: Mutex<Option<ShellWorker>>,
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
                        if prev >= MAX_CONCURRENT_CONNS {
                            active_conns.fetch_sub(1, Ordering::AcqRel);
                            write_json(&mut stream, 503, r#"{"ok":false,"error":"too many connections"}"#);
                            continue;
                        }
                        let st = shared_bg.clone();
                        let counter = active_conns.clone();
                        let _ = thread::Builder::new().spawn(move || {
                            handle_connection(stream, &st);
                            counter.fetch_sub(1, Ordering::AcqRel);
                        });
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
            let expected_gen = state.interrupt_gen.load(Ordering::Acquire);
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
                    let resp = serde_json::json!({
                        "ok": true,
                        "timeout": !completed,
                        "output": output,
                    });
                    write_json(&mut stream, 200, &resp.to_string());
                }
                Err(e) => {
                    state.active_shell_pid.store(0, Ordering::Release);
                    if let Some(dead) = guard.take() {
                        dead.kill();
                    }
                    let resp = serde_json::json!({ "ok": false, "error": e });
                    write_json(&mut stream, 500, &resp.to_string());
                }
            }
        }
        ("POST", "/interrupt") => {
            state.interrupt_gen.fetch_add(1, Ordering::AcqRel);
            let pid = state.active_shell_pid.swap(0, Ordering::AcqRel);
            if pid != 0 {
                terminate_process_tree(pid);
            }
            // Always drop the worker: after taskkill the powershell child is dead,
            // and a stale worker left in the mutex would swallow the next /exec
            // until its timeout.
            if let Ok(mut guard) = state.shell.try_lock() {
                if let Some(shell) = guard.take() {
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
                    let _ = fs::create_dir_all(parent);
                }
            }
            let tmp = dest.with_extension(format!("tmp.{:08x}", rand::random::<u32>()));
            let mut file = match File::create(&tmp) {
                Ok(f) => f,
                Err(e) => {
                    let resp = serde_json::json!({ "ok": false, "error": format!("create file failed: {e}") });
                    write_json(&mut stream, 500, &resp.to_string());
                    return;
                }
            };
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
            let _ = file.flush();
            drop(file);
            if dest.exists() {
                let _ = fs::remove_file(&dest);
            }
            if let Err(e) = fs::rename(&tmp, &dest) {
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
            let mut file = match File::open(&src) {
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
            if !meta.is_file() {
                write_json(&mut stream, 400, r#"{"ok":false,"error":"not a regular file"}"#);
                return;
            }
            let len = meta.len();
            if len > MAX_TRANSFER_BYTES {
                write_json(&mut stream, 413, r#"{"ok":false,"error":"file too large"}"#);
                return;
            }
            let mut hasher = Sha256::new();
            let mut buf = [0u8; 64 * 1024];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => hasher.update(&buf[..n]),
                    Err(_) => {
                        write_json(&mut stream, 500, r#"{"ok":false,"error":"read failed"}"#);
                        return;
                    }
                }
            }
            let sha = hex_lower(&hasher.finalize());
            if let Ok(mut f2) = File::open(&src) {
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {len}\r\nX-Sha256: {sha}\r\nConnection: close\r\n\r\n"
                );
                if stream.write_all(hdr.as_bytes()).is_err() {
                    return;
                }
                while let Ok(n) = f2.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if stream.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                let _ = stream.flush();
            }
        }
        _ => write_json(&mut stream, 404, r#"{"ok":false,"error":"not found"}"#),
    }
}

fn validate_transfer_path(raw: &str) -> Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty path");
    }
    if trimmed.contains('\0') {
        return Err("invalid path character");
    }
    if trimmed.starts_with(r"\\.\") || trimmed.starts_with(r"\\?\") {
        return Err("device paths are not allowed");
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("path must be absolute");
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("parent directory traversal is not allowed");
    }
    Ok(path)
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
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
