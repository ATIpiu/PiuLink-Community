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
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(unix)]
use std::time::{Duration, Instant};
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
    owner: Option<String>,
    shell: String,
    created_at_ms: u64,
    child: Child,
    stdin: Option<ChildStdin>,
    output: Arc<Mutex<VecDeque<u8>>>,
    exit_code: Option<i32>,
}

impl SessionEntry {
    fn terminate_and_reap(&mut self) {
        self.stdin = None;
        #[cfg(unix)]
        {
            let pid = self.child.id() as libc::pid_t;
            if pid > 0 {
                if self.exit_code.is_none() {
                    unsafe {
                        let _ = libc::killpg(pid, libc::SIGTERM);
                    }
                    let deadline = Instant::now() + Duration::from_millis(120);
                    loop {
                        match self.child.try_wait() {
                            Ok(Some(status)) => {
                                self.exit_code = status.code().or(Some(-1));
                                break;
                            }
                            Err(_) => {
                                self.exit_code = Some(-1);
                                break;
                            }
                            Ok(None) if Instant::now() >= deadline => break,
                            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                        }
                    }
                }
                // Ensure no orphaned child processes remain in the session's process group.
                unsafe {
                    let _ = libc::killpg(pid, libc::SIGKILL);
                }
            }
            if self.exit_code.is_none() {
                let _ = self.child.kill();
            }
            if let Ok(status) = self.child.wait() {
                self.exit_code = status.code().or(Some(-1));
            } else if self.exit_code.is_none() {
                self.exit_code = Some(-1);
            }
        }
        #[cfg(not(unix))]
        {
            if self.exit_code.is_none() {
                let _ = self.child.kill();
            }
            if let Ok(status) = self.child.wait() {
                self.exit_code = status.code().or(Some(-1));
            } else if self.exit_code.is_none() {
                self.exit_code = Some(-1);
            }
        }
    }
}

impl Drop for SessionEntry {
    fn drop(&mut self) {
        self.terminate_and_reap();
    }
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

/// Trims the front of the rolling terminal output buffer to at most `max_bytes`
/// without splitting a multi-byte UTF-8 character or an ANSI CSI escape sequence.
fn trim_output_buffer(buf: &mut VecDeque<u8>, max_bytes: usize) {
    if buf.len() <= max_bytes {
        return;
    }
    let slice = buf.make_contiguous();
    let mut cut = slice.len() - max_bytes;

    // 1. Advance past any UTF-8 continuation bytes (10xxxxxx) so we never start mid-codepoint.
    while cut < slice.len() && (slice[cut] & 0xC0) == 0x80 {
        cut += 1;
    }

    // 2. Check whether `cut` landed inside an ANSI escape / CSI sequence whose ESC (0x1B)
    //    was just dropped before `cut`. Scan back up to 32 bytes for an unterminated ESC.
    let lookback_start = cut.saturating_sub(32);
    if let Some(rel_esc) = slice[lookback_start..cut].iter().rposition(|&b| b == 0x1B) {
        let esc_pos = lookback_start + rel_esc;
        let between = &slice[esc_pos + 1..cut];
        let in_incomplete_csi = if between.is_empty() {
            // ESC is immediately before `cut` (e.g. ESC | [31m)
            slice
                .get(cut)
                .is_some_and(|&b| b == b'[' || (0x40..=0x7E).contains(&b))
        } else if between[0] == b'[' {
            // CSI parameters/intermediates are 0x20..=0x3F; final byte is 0x40..=0x7E.
            between[1..].iter().all(|&b| (0x20..=0x3F).contains(&b))
        } else {
            false
        };
        if in_incomplete_csi {
            // Advance past the remainder of this escape sequence (bounded to 32 bytes).
            let limit = (cut + 32).min(slice.len());
            let mut pos = cut;
            if between.is_empty() && slice.get(pos) == Some(&b'[') {
                pos += 1;
            }
            while pos < limit && (0x20..=0x3F).contains(&slice[pos]) {
                pos += 1;
            }
            if pos < limit && (0x40..=0x7E).contains(&slice[pos]) {
                pos += 1;
            }
            cut = pos;
            while cut < slice.len() && (slice[cut] & 0xC0) == 0x80 {
                cut += 1;
            }
        }
    }

    if cut > 0 {
        buf.drain(0..cut);
    }
}

/// Returns a UTF-8 snapshot of `buf`. While a session is still live, any incomplete
/// trailing UTF-8 byte sequence (1..=3 bytes split across a pipe read) is withheld
/// until the remaining bytes arrive so clients never see spurious U+FFFD flicker.
fn decode_output_snapshot(buf: &mut VecDeque<u8>, session_live: bool) -> String {
    let buf = buf.make_contiguous();
    if !session_live {
        return String::from_utf8_lossy(buf).into_owned();
    }
    match std::str::from_utf8(buf) {
        Ok(valid) => valid.to_owned(),
        Err(err) => {
            if err.error_len().is_none() {
                String::from_utf8_lossy(&buf[..err.valid_up_to()]).into_owned()
            } else {
                // Trim any incomplete trailing UTF-8 sequence at the tail while keeping earlier bytes.
                let mut end = buf.len();
                while end > 0 && (buf[end - 1] & 0xC0) == 0x80 {
                    end -= 1;
                }
                if end > 0 {
                    let lead = buf[end - 1];
                    let expected_len = if lead & 0x80 == 0 {
                        1
                    } else if lead & 0xE0 == 0xC0 {
                        2
                    } else if lead & 0xF0 == 0xE0 {
                        3
                    } else if lead & 0xF8 == 0xF0 {
                        4
                    } else {
                        1
                    };
                    if buf.len() - (end - 1) < expected_len {
                        end -= 1;
                    } else {
                        end = buf.len();
                    }
                }
                String::from_utf8_lossy(&buf[..end]).into_owned()
            }
        }
    }
}

fn spawn_output_pump<R: Read + Send + 'static>(mut reader: R, buf: Arc<Mutex<VecDeque<u8>>>) {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(mut guard) = buf.lock() {
                        guard.extend(&chunk[..n]);
                        trim_output_buffer(&mut guard, MAX_OUTPUT_BYTES);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
}

fn poll_entry_exit(entry: &mut SessionEntry) -> bool {
    if entry.exit_code.is_some() {
        return true;
    }
    match entry.child.try_wait() {
        Ok(Some(status)) => {
            entry.exit_code = status.code().or(Some(-1));
            entry.stdin = None;
            #[cfg(unix)]
            {
                let pid = entry.child.id() as libc::pid_t;
                if pid > 0 {
                    unsafe {
                        let _ = libc::killpg(pid, libc::SIGKILL);
                    }
                }
            }
            true
        }
        Err(_) => {
            // Child already reaped or wait handle invalid: treat as exited so slot is reclaimed.
            entry.exit_code = Some(-1);
            entry.stdin = None;
            true
        }
        Ok(None) => false,
    }
}

fn prune_exited_sessions(mgr: &mut TerminalManager) {
    let exited_ids: Vec<String> = mgr
        .sessions
        .iter_mut()
        .filter_map(|(id, entry)| poll_entry_exit(entry).then(|| id.clone()))
        .collect();
    for id in exited_ids {
        if let Some(mut entry) = mgr.sessions.remove(&id) {
            entry.terminate_and_reap();
        }
    }
}

fn refresh_entry(entry: &mut SessionEntry) -> TerminalSessionInfo {
    let _ = poll_entry_exit(entry);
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

/// Terminates and removes active terminal sessions owned by `owner_filter`
/// (`None` disconnects all sessions across all peers). Returns the count of
/// terminated sessions.
pub(super) fn disconnect_sessions(owner_filter: Option<&str>) -> usize {
    let filter = owner_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_uppercase());
    let removed: Vec<SessionEntry> = {
        let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = mgr
            .sessions
            .iter()
            .filter_map(|(id, entry)| {
                let matches = match filter.as_deref() {
                    None => true,
                    Some(target) => entry
                        .owner
                        .as_deref()
                        .is_some_and(|o| o.eq_ignore_ascii_case(target)),
                };
                matches.then(|| id.clone())
            })
            .collect();
        ids.into_iter()
            .filter_map(|id| mgr.sessions.remove(&id))
            .collect()
    };
    let count = removed.len();
    for mut entry in removed {
        entry.terminate_and_reap();
    }
    count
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

fn validate_terminal_cwd(raw_cwd: &str, home_dir: Option<&Path>) -> Result<PathBuf, &'static str> {
    if raw_cwd.contains('\0') {
        return Err("invalid_cwd");
    }
    let cwd_path = Path::new(raw_cwd);
    if !cwd_path.is_absolute() || !cwd_path.is_dir() {
        return Err("invalid_cwd");
    }
    let canonical_cwd = std::fs::canonicalize(cwd_path).map_err(|_| "invalid_cwd")?;
    if !canonical_cwd.is_dir() {
        return Err("invalid_cwd");
    }
    if canonical_cwd.components().any(|c| match c {
        std::path::Component::Normal(seg) => seg.to_string_lossy().starts_with('.'),
        _ => false,
    }) {
        return Err("cwd_not_allowed");
    }
    let temp_root = std::fs::canonicalize(std::env::temp_dir()).ok();
    let home_root = home_dir.and_then(|h| std::fs::canonicalize(h).ok());
    let in_home = home_root.as_ref().is_some_and(|h| canonical_cwd.starts_with(h));
    let in_temp = temp_root.as_ref().is_some_and(|t| canonical_cwd.starts_with(t));
    if !in_home && !in_temp {
        return Err("cwd_not_allowed");
    }
    Ok(canonical_cwd)
}

pub(super) fn handle_terminal_http<S: CompanionIo>(
    stream: &mut S,
    method: &str,
    path: &str,
    body: &[u8],
    owner: Option<&str>,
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
            let home_dir = std::env::var_os("HOME").map(PathBuf::from);
            match validate_terminal_cwd(cwd, home_dir.as_deref()) {
                Ok(canonical_cwd) => {
                    cmd.current_dir(canonical_cwd);
                }
                Err(code) => {
                    let (status, reason) = if code == "cwd_not_allowed" {
                        (403, "Forbidden")
                    } else {
                        (400, "Bad Request")
                    };
                    return write_json(stream, status, reason, &serde_json::json!({ "error": code }));
                }
            }
        }
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setpgid(0, 0) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }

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
        let output = Arc::new(Mutex::new(VecDeque::new()));
        if let Some(stdout) = child.stdout.take() {
            spawn_output_pump(stdout, Arc::clone(&output));
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_output_pump(stderr, Arc::clone(&output));
        }

        let id = Uuid::new_v4().simple().to_string();
        let normalized_owner = owner
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase());
        let audit_cwd = req.cwd.as_deref().map(str::trim).unwrap_or("<default>");
        let audit_owner = normalized_owner.as_deref().unwrap_or("<unknown>");
        crate::host_state::append_host_log(&format!(
            "[terminal] session created id={id} owner={audit_owner} shell={shell} cwd={audit_cwd}"
        ));
        let mut entry = SessionEntry {
            id: id.clone(),
            owner: normalized_owner,
            shell,
            created_at_ms: now_ms(),
            child,
            stdin,
            output,
            exit_code: None,
        };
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
            entry.terminate_and_reap();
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
            let is_live = info.exit_code.is_none();
            let data = entry
                .output
                .lock()
                .map(|mut g| decode_output_snapshot(&mut g, is_live))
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
            if poll_entry_exit(entry) {
                return write_json(
                    stream,
                    409,
                    "Conflict",
                    &serde_json::json!({ "error": "session_exited" }),
                );
            }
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

    fn spawn_exiting_child() -> Child {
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
        child
    }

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
            let child = spawn_exiting_child();
            mgr.sessions.insert(
                format!("session_{i:08}"),
                SessionEntry {
                    id: format!("session_{i:08}"),
                    owner: Some("PEER_A".to_string()),
                    shell: default_shell(),
                    created_at_ms: now_ms(),
                    child,
                    stdin: None,
                    output: Arc::new(Mutex::new(VecDeque::new())),
                    exit_code: None,
                },
            );
        }
        assert_eq!(mgr.sessions.len(), MAX_SESSIONS);
        prune_exited_sessions(&mut mgr);
        assert!(mgr.sessions.is_empty(), "all exited sessions must be pruned");
    }

    #[test]
    fn trim_output_buffer_never_splits_multibyte_utf8_or_ansi_csi() {
        // Multi-byte UTF-8: each CJK char is 3 bytes.
        let mut buf = VecDeque::from("你好世界测试输出".as_bytes().to_vec()); // 24 bytes
        trim_output_buffer(&mut buf, 10); // raw cut=14 lands mid-character
        let text = String::from_utf8(buf.into_iter().collect())
            .expect("trimmed buffer must be valid UTF-8");
        assert_eq!(text, "测试输出".strip_prefix('测').unwrap_or("试输出"));
        assert!(!text.contains('\u{FFFD}'));

        // ANSI CSI escape sequence split right after ESC or mid-CSI.
        let mut ansi = VecDeque::from(b"prefix\x1b[38;5;196mhello\x1b[0m".to_vec());
        // Keep last 15 bytes -> raw cut lands inside `\x1b[38;5;196m`
        trim_output_buffer(&mut ansi, 15);
        let ansi_text = String::from_utf8(ansi.into_iter().collect()).expect("valid UTF-8");
        assert_eq!(ansi_text, "hello\x1b[0m");
    }

    #[test]
    fn decode_output_snapshot_withholds_incomplete_trailing_utf8_while_live() {
        let mut bytes = "你好".as_bytes().to_vec();
        bytes.extend_from_slice(&"世".as_bytes()[..2]); // incomplete 3-byte char
        let mut deque = VecDeque::from(bytes);
        assert_eq!(decode_output_snapshot(&mut deque, true), "你好");
        assert!(decode_output_snapshot(&mut deque, false).contains('\u{FFFD}'));
    }

    #[test]
    fn disconnect_sessions_terminates_matching_peer_only() {
        let _ = disconnect_sessions(None);
        {
            let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
            mgr.sessions.insert(
                "term_peer_a_1".to_string(),
                SessionEntry {
                    id: "term_peer_a_1".to_string(),
                    owner: Some("AAAA".to_string()),
                    shell: default_shell(),
                    created_at_ms: now_ms(),
                    child: spawn_exiting_child(),
                    stdin: None,
                    output: Arc::new(Mutex::new(VecDeque::new())),
                    exit_code: Some(0),
                },
            );
            mgr.sessions.insert(
                "term_peer_b_1".to_string(),
                SessionEntry {
                    id: "term_peer_b_1".to_string(),
                    owner: Some("BBBB".to_string()),
                    shell: default_shell(),
                    created_at_ms: now_ms(),
                    child: spawn_exiting_child(),
                    stdin: None,
                    output: Arc::new(Mutex::new(VecDeque::new())),
                    exit_code: Some(0),
                },
            );
        }
        assert_eq!(disconnect_sessions(Some("aaaa")), 1);
        assert_eq!(disconnect_sessions(Some("aaaa")), 0);
        assert_eq!(disconnect_sessions(None), 1);
    }

    #[test]
    fn terminal_cwd_rejects_sensitive_and_outside_paths() {
        let fake_home = std::env::temp_dir().join(format!("piulink_term_cwd_{}", std::process::id()));
        let docs = fake_home.join("Documents");
        let ssh = fake_home.join(".ssh");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(&ssh).unwrap();

        assert!(validate_terminal_cwd(&docs.to_string_lossy(), Some(&fake_home)).is_ok());
        assert_eq!(
            validate_terminal_cwd(&ssh.to_string_lossy(), Some(&fake_home)),
            Err("cwd_not_allowed")
        );
        #[cfg(unix)]
        assert_eq!(
            validate_terminal_cwd("/etc", Some(&fake_home)),
            Err("cwd_not_allowed")
        );

        let _ = std::fs::remove_dir_all(&fake_home);
    }
}
