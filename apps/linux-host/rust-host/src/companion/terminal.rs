//! Lightweight remote terminal session manager for Linux Companion `/v1/terminal/*`.
//!
//! Provides auth-gated session lifecycle over standard piped shell processes:
//! - `GET    /v1/terminal/sessions`
//! - `POST   /v1/terminal/sessions`
//! - `GET    /v1/terminal/sessions/<id>/output`
//! - `POST   /v1/terminal/sessions/<id>/input`
//! - `DELETE /v1/terminal/sessions/<id>`

use super::transport::CompanionIo;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const MAX_SESSIONS: usize = 8;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_INPUT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TerminalSessionInfo {
    id: String,
    shell: String,
    status: String,
    created_at_ms: u64,
    output_bytes: usize,
    exit_code: Option<i32>,
}

struct SessionEntry {
    id: String,
    shell: String,
    created_at_ms: u64,
    child: Child,
    stdin: Option<ChildStdin>,
    output: Arc<Mutex<Vec<u8>>>,
    exit_code: Option<i32>,
}

#[derive(Default)]
struct TerminalManager {
    sessions: HashMap<String, SessionEntry>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CreateSessionRequest {
    shell: Option<String>,
    cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
struct InputRequest {
    data: String,
}

fn manager() -> &'static Mutex<TerminalManager> {
    static INSTANCE: OnceLock<Mutex<TerminalManager>> = OnceLock::new();
    INSTANCE.get_or_init(|| Mutex::new(TerminalManager::default()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn is_valid_session_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn write_json<S: CompanionIo>(
    stream: &mut S,
    status: u16,
    reason: &str,
    body: &serde_json::Value,
) -> io::Result<()> {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()
}

fn spawn_output_pump<R: Read + Send + 'static>(mut reader: R, buf: Arc<Mutex<Vec<u8>>>) {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(mut guard) = buf.lock() {
                        guard.extend_from_slice(&chunk[..n]);
                        if guard.len() > MAX_OUTPUT_BYTES {
                            let drop_n = guard.len() - MAX_OUTPUT_BYTES;
                            guard.drain(0..drop_n);
                        }
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
}

fn prune_exited_sessions(mgr: &mut TerminalManager) {
    mgr.sessions.retain(|_, entry| {
        if entry.exit_code.is_some() {
            return false;
        }
        if let Ok(Some(status)) = entry.child.try_wait() {
            entry.exit_code = status.code().or(Some(-1));
            entry.stdin = None;
            return false;
        }
        true
    });
}

fn refresh_entry(entry: &mut SessionEntry) -> TerminalSessionInfo {
    if entry.exit_code.is_none() {
        if let Ok(Some(status)) = entry.child.try_wait() {
            entry.exit_code = status.code().or(Some(-1));
            entry.stdin = None;
        }
    }
    let output_bytes = entry.output.lock().map(|g| g.len()).unwrap_or(0);
    TerminalSessionInfo {
        id: entry.id.clone(),
        shell: entry.shell.clone(),
        status: if entry.exit_code.is_none() {
            "live".to_string()
        } else {
            "exited".to_string()
        },
        created_at_ms: entry.created_at_ms,
        output_bytes,
        exit_code: entry.exit_code,
    }
}

const ALLOWED_SHELLS: &[&str] = &[
    "/bin/sh",
    "/bin/bash",
    "/bin/dash",
    "/bin/zsh",
    "/bin/ash",
    "/bin/fish",
    "/usr/bin/sh",
    "/usr/bin/bash",
    "/usr/bin/dash",
    "/usr/bin/zsh",
    "/usr/bin/fish",
    "/usr/local/bin/bash",
    "/usr/local/bin/zsh",
    "/usr/local/bin/fish",
];

fn is_allowed_shell(shell: &str) -> bool {
    let trimmed = shell.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return false;
    }
    if ALLOWED_SHELLS.contains(&trimmed) {
        return true;
    }
    if !trimmed.starts_with('/') {
        return false;
    }
    if let Ok(contents) = std::fs::read_to_string("/etc/shells") {
        for line in contents.lines() {
            let entry = line.trim();
            if entry.is_empty() || entry.starts_with('#') {
                continue;
            }
            if entry == trimmed {
                return true;
            }
        }
    }
    false
}

fn default_shell() -> String {
    #[cfg(unix)]
    {
        std::env::var("SHELL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| is_allowed_shell(s))
            .unwrap_or_else(|| "/bin/sh".to_string())
    }
    #[cfg(not(unix))]
    {
        "cmd.exe".to_string()
    }
}

pub(super) fn handle_terminal_http<S: CompanionIo>(
    stream: &mut S,
    method: &str,
    path: &str,
    body: &[u8],
) -> io::Result<()> {
    if method == "GET" && path == "/v1/terminal/sessions" {
        let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
        let sessions: Vec<TerminalSessionInfo> = mgr.sessions.values_mut().map(refresh_entry).collect();
        return write_json(
            stream,
            200,
            "OK",
            &serde_json::json!({ "sessions": sessions }),
        );
    }

    if method == "POST" && path == "/v1/terminal/sessions" {
        let req: CreateSessionRequest = if body.is_empty() {
            CreateSessionRequest::default()
        } else {
            match serde_json::from_slice(body) {
                Ok(r) => r,
                Err(_) => {
                    return write_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::json!({ "error": "invalid_json" }),
                    );
                }
            }
        };

        let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
        prune_exited_sessions(&mut mgr);
        if mgr.sessions.len() >= MAX_SESSIONS {
            return write_json(
                stream,
                429,
                "Too Many Requests",
                &serde_json::json!({ "error": "too_many_sessions" }),
            );
        }

        let shell = match req.shell.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(requested) => {
                if !is_allowed_shell(requested) {
                    return write_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::json!({ "error": "shell_not_allowed" }),
                    );
                }
                requested.to_string()
            }
            None => default_shell(),
        };

        let mut cmd = Command::new(&shell);
        if let Some(cwd) = req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if cwd.contains('\0') {
                return write_json(
                    stream,
                    400,
                    "Bad Request",
                    &serde_json::json!({ "error": "invalid_cwd" }),
                );
            }
            let cwd_path = std::path::Path::new(cwd);
            if !cwd_path.is_dir() {
                return write_json(
                    stream,
                    400,
                    "Bad Request",
                    &serde_json::json!({ "error": "invalid_cwd" }),
                );
            }
            let canonical_cwd = std::fs::canonicalize(cwd_path).unwrap_or_else(|_| cwd_path.to_path_buf());
            cmd.current_dir(canonical_cwd);
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                return write_json(
                    stream,
                    503,
                    "Service Unavailable",
                    &serde_json::json!({
                        "error": "terminal_start_failed",
                        "message": err.to_string(),
                    }),
                );
            }
        };

        let stdin = child.stdin.take();
        let output = Arc::new(Mutex::new(Vec::new()));
        if let Some(stdout) = child.stdout.take() {
            spawn_output_pump(stdout, Arc::clone(&output));
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_output_pump(stderr, Arc::clone(&output));
        }

        let id = Uuid::new_v4().simple().to_string();
        let entry = SessionEntry {
            id: id.clone(),
            shell,
            created_at_ms: now_ms(),
            child,
            stdin,
            output,
            exit_code: None,
        };
        let mut entry = entry;
        let info = refresh_entry(&mut entry);
        mgr.sessions.insert(id, entry);
        return write_json(
            stream,
            201,
            "Created",
            &serde_json::to_value(info).unwrap_or_default(),
        );
    }

    if let Some(rest) = path.strip_prefix("/v1/terminal/sessions/") {
        let segments: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
        if segments.is_empty() {
            return write_json(
                stream,
                404,
                "Not Found",
                &serde_json::json!({ "error": "not_found" }),
            );
        }
        let session_id = segments[0];
        if !is_valid_session_id(session_id) {
            return write_json(
                stream,
                400,
                "Bad Request",
                &serde_json::json!({ "error": "invalid_session_id" }),
            );
        }

        if segments.len() == 1 && method == "DELETE" {
            let mut removed = {
                let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
                mgr.sessions.remove(session_id)
            };
            let Some(ref mut entry) = removed else {
                return write_json(
                    stream,
                    404,
                    "Not Found",
                    &serde_json::json!({ "error": "session_not_found" }),
                );
            };
            entry.stdin = None;
            let _ = entry.child.kill();
            let _ = entry.child.wait();
            return write_json(stream, 200, "OK", &serde_json::json!({ "ok": true }));
        }

        if segments.len() == 2 && segments[1] == "output" && method == "GET" {
            let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = mgr.sessions.get_mut(session_id) else {
                return write_json(
                    stream,
                    404,
                    "Not Found",
                    &serde_json::json!({ "error": "session_not_found" }),
                );
            };
            let info = refresh_entry(entry);
            let data = entry
                .output
                .lock()
                .map(|g| String::from_utf8_lossy(&g).into_owned())
                .unwrap_or_default();
            return write_json(
                stream,
                200,
                "OK",
                &serde_json::json!({
                    "id": info.id,
                    "status": info.status,
                    "exitCode": info.exit_code,
                    "data": data,
                }),
            );
        }

        if segments.len() == 2 && segments[1] == "input" && method == "POST" {
            let Ok(req) = serde_json::from_slice::<InputRequest>(body) else {
                return write_json(
                    stream,
                    400,
                    "Bad Request",
                    &serde_json::json!({ "error": "invalid_json" }),
                );
            };
            if req.data.len() > MAX_INPUT_BYTES {
                return write_json(
                    stream,
                    413,
                    "Payload Too Large",
                    &serde_json::json!({ "error": "input_too_large" }),
                );
            }
            let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = mgr.sessions.get_mut(session_id) else {
                return write_json(
                    stream,
                    404,
                    "Not Found",
                    &serde_json::json!({ "error": "session_not_found" }),
                );
            };
            let Some(stdin) = entry.stdin.as_mut() else {
                return write_json(
                    stream,
                    409,
                    "Conflict",
                    &serde_json::json!({ "error": "session_exited" }),
                );
            };
            if let Err(err) = stdin.write_all(req.data.as_bytes()).and_then(|()| stdin.flush()) {
                return write_json(
                    stream,
                    503,
                    "Service Unavailable",
                    &serde_json::json!({
                        "error": "input_write_failed",
                        "message": err.to_string(),
                    }),
                );
            }
            return write_json(stream, 200, "OK", &serde_json::json!({ "ok": true }));
        }
    }

    write_json(
        stream,
        404,
        "Not Found",
        &serde_json::json!({ "error": "not_found" }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_known_shells_and_rejects_arbitrary_binaries() {
        assert!(is_allowed_shell("/bin/sh"));
        assert!(is_allowed_shell("/bin/bash"));
        assert!(is_allowed_shell("/usr/bin/zsh"));
        assert!(is_allowed_shell("/usr/bin/fish"));
        assert!(!is_allowed_shell(""));
        assert!(!is_allowed_shell("sh"));
        assert!(!is_allowed_shell("/usr/bin/python3"));
        assert!(!is_allowed_shell("/bin/rm"));
        assert!(!is_allowed_shell("/bin/sh\0--evil"));
    }

    #[test]
    fn prune_exited_sessions_reaps_completed_children() {
        let mut mgr = TerminalManager::default();
        for i in 0..MAX_SESSIONS {
            let mut cmd = if cfg!(windows) {
                let mut c = Command::new("cmd.exe");
                c.args(["/C", "exit", "0"]);
                c
            } else {
                let mut c = Command::new("/bin/sh");
                c.args(["-c", "exit 0"]);
                c
            };
            let mut child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn short-lived shell");
            let _ = child.wait();
            mgr.sessions.insert(
                format!("session_{i:08}"),
                SessionEntry {
                    id: format!("session_{i:08}"),
                    shell: default_shell(),
                    created_at_ms: now_ms(),
                    child,
                    stdin: None,
                    output: Arc::new(Mutex::new(Vec::new())),
                    exit_code: None,
                },
            );
        }
        assert_eq!(mgr.sessions.len(), MAX_SESSIONS);
        prune_exited_sessions(&mut mgr);
        assert!(mgr.sessions.is_empty(), "all exited sessions must be pruned");
    }
}
