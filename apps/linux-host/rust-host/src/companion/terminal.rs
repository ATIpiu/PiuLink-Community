//! Remote terminal session manager for Linux Companion `/v1/terminal/*` (`piulink-terminal-v1`).
//!
//! Provides auth-gated PTY terminal session lifecycle compatible with Android/iOS/desktop
//! `CompanionTerminalClient` (`piulink-terminal-v1`) as well as polling endpoints:
//! - `GET    /v1/terminal/sessions`
//! - `POST   /v1/terminal/sessions`
//! - `GET    /v1/terminal/sessions/<id>/attach?cols=<c>&rows=<r>` (`Upgrade: piulink-terminal-v1`)
//! - `GET    /v1/terminal/sessions/<id>/transcript`
//! - `POST   /v1/terminal/sessions/<id>/window`
//! - `GET    /v1/terminal/sessions/<id>/output`
//! - `POST   /v1/terminal/sessions/<id>/input`
//! - `DELETE /v1/terminal/sessions/<id>?removeHistory=<bool>`

use super::sessions::{ActiveSessionGuard, SessionKind};
use super::transport::CompanionIo;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub(super) const TERMINAL_PROTOCOL: &str = "piulink-terminal-v1";
const FRAME_OUTPUT: u8 = 0x01;
const FRAME_INPUT: u8 = 0x02;
const FRAME_RESIZE: u8 = 0x03;
const FRAME_PING: u8 = 0x04;
const FRAME_PONG: u8 = 0x05;
const FRAME_EXIT: u8 = 0x06;
const FRAME_META: u8 = 0x07;
const MAX_FRAME_PAYLOAD: usize = 4 * 1024 * 1024;
const OUTPUT_FRAME_CHUNK: usize = 32 * 1024;

const MAX_SESSIONS: usize = 8;
const MAX_HISTORY_SESSIONS: usize = 16;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_INPUT_BYTES: usize = 64 * 1024;
const DEFAULT_COLS: u16 = 80;
const DEFAULT_ROWS: u16 = 24;

#[derive(Debug, Clone)]
enum PtyEvent {
    Output(Vec<u8>),
    Exited(i32),
}

#[derive(Default)]
struct OutputState {
    buffer: VecDeque<u8>,
    subscribers: Vec<Sender<PtyEvent>>,
}

impl OutputState {
    fn broadcast(&mut self, event: PtyEvent) {
        self.subscribers
            .retain(|tx| tx.send(event.clone()).is_ok());
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TerminalSessionInfo {
    id: String,
    short_id: String,
    title: String,
    shell: String,
    mode: String,
    status: String,
    pid: u32,
    cols: u16,
    rows: u16,
    created_at_utc: String,
    last_active_at_utc: String,
    exit_code: Option<i32>,
    attached_clients: usize,
    local_window_open: bool,
    preview: String,
    created_at_ms: u64,
    output_bytes: usize,
}

enum SessionInputSink {
    #[allow(dead_code)]
    PtyMaster(File),
    PipedStdin(ChildStdin),
}

impl SessionInputSink {
    fn write_bytes(&mut self, data: &[u8]) -> io::Result<()> {
        match self {
            Self::PtyMaster(f) => {
                f.write_all(data)?;
                f.flush()
            }
            Self::PipedStdin(stdin) => {
                stdin.write_all(data)?;
                stdin.flush()
            }
        }
    }

    #[cfg(unix)]
    fn resize_pty(&self, cols: u16, rows: u16) -> io::Result<()> {
        use std::os::unix::io::AsRawFd;
        if let Self::PtyMaster(f) = self {
            let ws = libc::winsize {
                ws_row: rows.clamp(2, 300),
                ws_col: cols.clamp(2, 500),
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            let rc = unsafe { libc::ioctl(f.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn resize_pty(&self, _cols: u16, _rows: u16) -> io::Result<()> {
        Ok(())
    }
}

struct SessionEntry {
    id: String,
    owner: Option<String>,
    title: String,
    shell: String,
    mode: String,
    cols: u16,
    rows: u16,
    created_at_ms: u64,
    last_active_at_ms: u64,
    child: Child,
    input: Option<SessionInputSink>,
    output: Arc<Mutex<OutputState>>,
    attached_clients: Arc<AtomicUsize>,
    exit_code: Option<i32>,
    exit_broadcasted: bool,
}

impl SessionEntry {
    fn notify_exit_once(&mut self, code: i32) {
        if !self.exit_broadcasted {
            self.exit_broadcasted = true;
            if let Ok(mut guard) = self.output.lock() {
                guard.broadcast(PtyEvent::Exited(code));
            }
        }
    }

    fn terminate_and_reap(&mut self) {
        self.input = None;
        #[cfg(unix)]
        {
            let pid = self.child.id() as libc::pid_t;
            if pid > 0 {
                if self.exit_code.is_none() {
                    unsafe {
                        let _ = libc::killpg(pid, libc::SIGHUP);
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
                if self.exit_code.is_none() {
                    self.exit_code = status.code().or(Some(-1));
                }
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
                if self.exit_code.is_none() {
                    self.exit_code = status.code().or(Some(-1));
                }
            } else if self.exit_code.is_none() {
                self.exit_code = Some(-1);
            }
        }
        self.last_active_at_ms = now_ms();
        let code = self.exit_code.unwrap_or(-1);
        self.notify_exit_once(code);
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
    title: Option<String>,
    mode: Option<String>,
    cols: Option<u16>,
    rows: Option<u16>,
    #[allow(dead_code)]
    open_local_window: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct InputRequest {
    data: String,
}

fn manager() -> &'static Mutex<TerminalManager> {
    static INSTANCE: OnceLock<Mutex<TerminalManager>> = OnceLock::new();
    INSTANCE.get_or_init(|| Mutex::new(TerminalManager::default()))
}

#[cfg(test)]
pub(super) fn terminal_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn format_utc_iso8601(epoch_ms: u64) -> String {
    let total_secs = (epoch_ms / 1000) as i64;
    let millis = epoch_ms % 1000;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let sec = secs_of_day % 60;

    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}.{millis:03}Z")
}

fn short_session_id(id: &str) -> String {
    id.chars().take(6).collect()
}

fn is_valid_session_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id != "."
        && !id.contains("..")
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_token(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn query_param<'a>(query: Option<&'a str>, key: &str) -> Option<&'a str> {
    let q = query?;
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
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

fn write_frame<W: Write>(writer: &mut W, frame_type: u8, payload: &[u8]) -> io::Result<()> {
    if payload.len() > MAX_FRAME_PAYLOAD {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "terminal frame payload exceeds limit",
        ));
    }
    let mut hdr = [0u8; 5];
    hdr[0] = frame_type;
    hdr[1..5].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    writer.write_all(&hdr)?;
    if !payload.is_empty() {
        writer.write_all(payload)?;
    }
    Ok(())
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
            slice
                .get(cut)
                .is_some_and(|&b| b == b'[' || (0x40..=0x7E).contains(&b))
        } else if between[0] == b'[' {
            between[1..].iter().all(|&b| (0x20..=0x3F).contains(&b))
        } else {
            false
        };
        if in_incomplete_csi {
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

fn strip_ansi_preview(raw: &[u8]) -> String {
    let tail_start = raw.len().saturating_sub(2048);
    let text = String::from_utf8_lossy(&raw[tail_start..]);
    let mut clean = String::with_capacity(text.len().min(256));
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    let _ = chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    let _ = chars.next();
                    let mut prev_esc = false;
                    for c in chars.by_ref() {
                        if c == '\x07' || (prev_esc && c == '\\') {
                            break;
                        }
                        prev_esc = c == '\x1b';
                    }
                }
                Some(_) => {
                    let _ = chars.next();
                }
                None => break,
            }
        } else if ch == '\r' {
            clean.push('\n');
        } else if !ch.is_control() || ch == '\n' || ch == '\t' {
            clean.push(ch);
        }
    }
    clean
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(120).collect())
        .unwrap_or_default()
}

fn spawn_output_pump<R: Read + Send + 'static>(mut reader: R, state: Arc<Mutex<OutputState>>) {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let bytes = chunk[..n].to_vec();
                    if let Ok(mut guard) = state.lock() {
                        guard.buffer.extend(&bytes);
                        trim_output_buffer(&mut guard.buffer, MAX_OUTPUT_BYTES);
                        guard.broadcast(PtyEvent::Output(bytes));
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    });
}

fn poll_entry_exit(entry: &mut SessionEntry) -> bool {
    if let Some(code) = entry.exit_code {
        entry.notify_exit_once(code);
        return true;
    }
    match entry.child.try_wait() {
        Ok(Some(status)) => {
            let code = status.code().or_else(|| {
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    status.signal().map(|sig| 128 + sig)
                }
                #[cfg(not(unix))]
                {
                    None
                }
            }).unwrap_or(-1);
            entry.exit_code = Some(code);
            entry.input = None;
            entry.last_active_at_ms = now_ms();
            #[cfg(unix)]
            {
                let pid = entry.child.id() as libc::pid_t;
                if pid > 0 {
                    unsafe {
                        let _ = libc::killpg(pid, libc::SIGKILL);
                    }
                }
            }
            entry.notify_exit_once(code);
            true
        }
        Err(_) => {
            entry.exit_code = Some(-1);
            entry.input = None;
            entry.notify_exit_once(-1);
            true
        }
        Ok(None) => false,
    }
}

/// Reaps any exited child processes and removes them when pruning for flat capacity
/// (unit-tested contract: `prune_exited_sessions` reaps and removes exited entries).
#[cfg(test)]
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

/// Refreshes exit states across all sessions, returns the number of live sessions,
/// and trims excess exited history entries beyond `MAX_HISTORY_SESSIONS`.
fn count_live_and_trim_history(mgr: &mut TerminalManager) -> usize {
    let mut live_count = 0usize;
    let mut exited_with_ts: Vec<(u64, String)> = Vec::new();
    for (id, entry) in mgr.sessions.iter_mut() {
        if poll_entry_exit(entry) {
            exited_with_ts.push((entry.last_active_at_ms, id.clone()));
        } else {
            live_count += 1;
        }
    }
    if exited_with_ts.len() > MAX_HISTORY_SESSIONS {
        exited_with_ts.sort_by_key(|(ts, _)| *ts);
        let to_drop = exited_with_ts.len() - MAX_HISTORY_SESSIONS;
        for (_, id) in exited_with_ts.into_iter().take(to_drop) {
            if let Some(mut entry) = mgr.sessions.remove(&id) {
                entry.terminate_and_reap();
            }
        }
    }
    live_count
}

fn refresh_entry(entry: &mut SessionEntry) -> TerminalSessionInfo {
    let _ = poll_entry_exit(entry);
    let (output_bytes, preview) = entry
        .output
        .lock()
        .map(|mut g| {
            let slice = g.buffer.make_contiguous();
            (slice.len(), strip_ansi_preview(slice))
        })
        .unwrap_or((0, String::new()));
    let pid = entry.child.id();
    TerminalSessionInfo {
        id: entry.id.clone(),
        short_id: short_session_id(&entry.id),
        title: entry.title.clone(),
        shell: entry.shell.clone(),
        mode: entry.mode.clone(),
        status: if entry.exit_code.is_none() {
            "live".to_string()
        } else {
            "exited".to_string()
        },
        pid,
        cols: entry.cols,
        rows: entry.rows,
        created_at_utc: format_utc_iso8601(entry.created_at_ms),
        last_active_at_utc: format_utc_iso8601(entry.last_active_at_ms),
        exit_code: entry.exit_code,
        attached_clients: entry.attached_clients.load(Ordering::Acquire),
        local_window_open: false,
        preview,
        created_at_ms: entry.created_at_ms,
        output_bytes,
    }
}

/// Terminates and removes active terminal sessions owned by `owner_filter`
/// (`None` disconnects all sessions across all peers). Returns the count of
/// terminated sessions.
pub(super) fn disconnect_sessions(owner_filter: Option<&str>) -> usize {
    let _ = super::sessions::disconnect_sessions(SessionKind::Terminal, owner_filter);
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
            .unwrap_or_else(|| {
                if Path::new("/bin/bash").exists() {
                    "/bin/bash".to_string()
                } else {
                    "/bin/sh".to_string()
                }
            })
    }
    #[cfg(not(unix))]
    {
        "cmd.exe".to_string()
    }
}

fn is_running_as_root() -> bool {
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(unix))]
    {
        false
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
    let in_home = home_root
        .as_ref()
        .is_some_and(|h| canonical_cwd.starts_with(h));
    let in_temp = temp_root
        .as_ref()
        .is_some_and(|t| canonical_cwd.starts_with(t));
    if !in_home && !in_temp {
        return Err("cwd_not_allowed");
    }
    Ok(canonical_cwd)
}

#[cfg(unix)]
fn open_unix_pty(cols: u16, rows: u16) -> io::Result<(File, File)> {
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};

    let master_raw =
        unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if master_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let master_fd = unsafe { OwnedFd::from_raw_fd(master_raw) };
    unsafe {
        let flags = libc::fcntl(master_fd.as_raw_fd(), libc::F_GETFD);
        if flags >= 0 {
            let _ = libc::fcntl(master_fd.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
    }
    if unsafe { libc::grantpt(master_fd.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::unlockpt(master_fd.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }

    let mut pts_buf = [0 as libc::c_char; 256];
    let rc = unsafe { libc::ptsname_r(master_fd.as_raw_fd(), pts_buf.as_mut_ptr(), pts_buf.len()) };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }

    let slave_raw =
        unsafe { libc::open(pts_buf.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if slave_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    let slave_fd = unsafe { OwnedFd::from_raw_fd(slave_raw) };

    let ws = libc::winsize {
        ws_row: rows.clamp(2, 300),
        ws_col: cols.clamp(2, 500),
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe {
        let _ = libc::ioctl(master_fd.as_raw_fd(), libc::TIOCSWINSZ as _, &ws);
    }

    Ok((File::from(master_fd), File::from(slave_fd)))
}

fn spawn_terminal_process(
    shell: &str,
    cwd: Option<&Path>,
    cols: u16,
    rows: u16,
    output: &Arc<Mutex<OutputState>>,
) -> io::Result<(Child, Option<SessionInputSink>)> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if let Ok((master_file, slave_file)) = open_unix_pty(cols, rows) {
            let reader_master = master_file.try_clone()?;
            let slave_stdin = slave_file.try_clone()?;
            let slave_stdout = slave_file.try_clone()?;
            let slave_stderr = slave_file;

            let mut cmd = Command::new(shell);
            if let Some(dir) = cwd {
                cmd.current_dir(dir);
            } else if let Some(home) = std::env::var_os("HOME") {
                let home_path = PathBuf::from(home);
                if home_path.is_dir() {
                    cmd.current_dir(home_path);
                }
            }
            cmd.env("TERM", "xterm-256color")
                .env("COLORTERM", "truecolor")
                .stdin(Stdio::from(slave_stdin))
                .stdout(Stdio::from(slave_stdout))
                .stderr(Stdio::from(slave_stderr));
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let _ = libc::ioctl(0, libc::TIOCSCTTY as _, 0 as libc::c_int);
                    Ok(())
                });
            }
            let child = cmd.spawn()?;
            spawn_output_pump(reader_master, Arc::clone(output));
            return Ok((child, Some(SessionInputSink::PtyMaster(master_file))));
        }
    }

    let _ = (cols, rows);
    let mut cmd = Command::new(shell);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    cmd.env("TERM", "xterm-256color")
        .stdin(Stdio::piped())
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
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take().map(SessionInputSink::PipedStdin);
    if let Some(stdout) = child.stdout.take() {
        spawn_output_pump(stdout, Arc::clone(output));
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_output_pump(stderr, Arc::clone(output));
    }
    Ok((child, stdin))
}

struct AttachedClientGuard {
    counter: Arc<AtomicUsize>,
}

impl AttachedClientGuard {
    fn acquire(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self { counter }
    }
}

impl Drop for AttachedClientGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

fn write_output_chunks<W: Write>(writer: &mut W, bytes: &[u8]) -> io::Result<()> {
    for chunk in bytes.chunks(OUTPUT_FRAME_CHUNK) {
        write_frame(writer, FRAME_OUTPUT, chunk)?;
    }
    Ok(())
}

fn handle_attach_upgrade<S: CompanionIo>(
    stream: &mut S,
    session_id: &str,
    headers: &HashMap<String, String>,
    query: Option<&str>,
    owner: Option<&str>,
) -> io::Result<()> {
    let upgrade_ok = headers
        .get("upgrade")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(TERMINAL_PROTOCOL))
        && headers.get("connection").is_some_and(|v| {
            v.split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("upgrade"))
        });
    if !upgrade_ok {
        return write_json(
            stream,
            426,
            "Upgrade Required",
            &serde_json::json!({
                "error": "upgrade_required",
                "protocol": TERMINAL_PROTOCOL,
            }),
        );
    }

    let req_cols = query_param(query, "cols")
        .and_then(|v| v.parse::<u16>().ok())
        .map(|c| c.clamp(2, 500));
    let req_rows = query_param(query, "rows")
        .and_then(|v| v.parse::<u16>().ok())
        .map(|r| r.clamp(2, 300));

    let (rx, scrollback, attached_guard, initial_info, initial_exit): (
        Receiver<PtyEvent>,
        Vec<u8>,
        AttachedClientGuard,
        TerminalSessionInfo,
        Option<i32>,
    ) = {
        let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = mgr.sessions.get_mut(session_id) else {
            return write_json(
                stream,
                404,
                "Not Found",
                &serde_json::json!({ "error": "session_not_found" }),
            );
        };
        let _ = poll_entry_exit(entry);
        if entry.exit_code.is_none() {
            if let (Some(c), Some(r)) = (req_cols, req_rows) {
                entry.cols = c;
                entry.rows = r;
                if let Some(ref sink) = entry.input {
                    let _ = sink.resize_pty(c, r);
                }
            }
        }
        entry.last_active_at_ms = now_ms();

        let (tx, rx) = mpsc::channel();
        let scrollback = match entry.output.lock() {
            Ok(mut out_guard) => {
                let bytes = out_guard.buffer.make_contiguous().to_vec();
                out_guard.subscribers.push(tx);
                bytes
            }
            Err(_) => Vec::new(),
        };
        let guard = AttachedClientGuard::acquire(Arc::clone(&entry.attached_clients));
        let info = refresh_entry(entry);
        let exit = entry.exit_code;
        (rx, scrollback, guard, info, exit)
    };

    let upgrade_resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Connection: Upgrade\r\n\
         Upgrade: {TERMINAL_PROTOCOL}\r\n\r\n"
    );
    stream.write_all(upgrade_resp.as_bytes())?;
    stream.flush()?;
    let _ = stream.clear_read_deadline();

    let _attached = attached_guard;
    let session_guard = ActiveSessionGuard::register(SessionKind::Terminal, owner);

    if let Ok(meta_bytes) = serde_json::to_vec(&initial_info) {
        write_frame(stream, FRAME_META, &meta_bytes)?;
    }
    if !scrollback.is_empty() {
        write_output_chunks(stream, &scrollback)?;
    }
    if let Some(code) = initial_exit {
        write_frame(stream, FRAME_EXIT, &code.to_be_bytes())?;
        stream.flush()?;
        return Ok(());
    }
    stream.flush()?;

    let _ = stream.set_read_timeout(Some(Duration::from_millis(15)));
    let mut hdr_buf = [0u8; 5];
    let mut hdr_pos = 0usize;
    let mut payload_buf: Vec<u8> = Vec::new();
    let mut payload_len = 0usize;
    let mut payload_pos = 0usize;
    let mut reading_payload = false;

    let mut last_rx = Instant::now();
    let mut last_ping = Instant::now();
    let mut last_exit_poll = Instant::now();

    loop {
        if session_guard.is_cancelled() {
            break;
        }

        // 1. Drain all queued PTY output and exit notifications.
        let mut coalesced_out: Vec<u8> = Vec::new();
        let mut exited_code: Option<i32> = None;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                PtyEvent::Output(bytes) => {
                    coalesced_out.extend_from_slice(&bytes);
                    if coalesced_out.len() >= OUTPUT_FRAME_CHUNK * 2 {
                        break;
                    }
                }
                PtyEvent::Exited(code) => {
                    exited_code = Some(code);
                }
            }
        }
        if !coalesced_out.is_empty() {
            write_output_chunks(stream, &coalesced_out)?;
            stream.flush()?;
        }

        if exited_code.is_none() && last_exit_poll.elapsed() >= Duration::from_millis(60) {
            last_exit_poll = Instant::now();
            let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = mgr.sessions.get_mut(session_id) {
                if poll_entry_exit(entry) {
                    exited_code = entry.exit_code;
                }
            } else {
                exited_code = Some(-1);
            }
        }

        if let Some(code) = exited_code {
            // Drain any trailing output emitted right before process exit.
            let mut tail_out = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    tail_out.extend_from_slice(&bytes);
                }
            }
            if !tail_out.is_empty() {
                write_output_chunks(stream, &tail_out)?;
            }
            let final_meta = {
                let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
                mgr.sessions.get_mut(session_id).map(refresh_entry)
            };
            if let Some(info) = final_meta {
                if let Ok(meta_bytes) = serde_json::to_vec(&info) {
                    let _ = write_frame(stream, FRAME_META, &meta_bytes);
                }
            }
            write_frame(stream, FRAME_EXIT, &code.to_be_bytes())?;
            stream.flush()?;
            break;
        }

        if last_ping.elapsed() >= Duration::from_secs(20) {
            last_ping = Instant::now();
            write_frame(stream, FRAME_PING, &[])?;
            stream.flush()?;
        }
        if last_rx.elapsed() >= Duration::from_secs(90) {
            break;
        }

        // 2. Non-blocking / 15ms-timeout incremental frame read from client.
        let read_res = if !reading_payload {
            stream.read(&mut hdr_buf[hdr_pos..])
        } else {
            stream.read(&mut payload_buf[payload_pos..payload_len])
        };

        match read_res {
            Ok(0) => break,
            Ok(n) => {
                last_rx = Instant::now();
                if !reading_payload {
                    hdr_pos += n;
                    if hdr_pos < 5 {
                        continue;
                    }
                    hdr_pos = 0;
                    let len = u32::from_be_bytes([hdr_buf[1], hdr_buf[2], hdr_buf[3], hdr_buf[4]])
                        as usize;
                    if len > MAX_FRAME_PAYLOAD {
                        break;
                    }
                    payload_len = len;
                    payload_pos = 0;
                    if len > 0 {
                        payload_buf.resize(len, 0);
                        reading_payload = true;
                        continue;
                    }
                } else {
                    payload_pos += n;
                    if payload_pos < payload_len {
                        continue;
                    }
                    reading_payload = false;
                }

                let frame_type = hdr_buf[0];
                let payload = &payload_buf[..payload_len];
                match frame_type {
                    FRAME_INPUT => {
                        if !payload.is_empty() && payload.len() <= MAX_INPUT_BYTES {
                            let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(entry) = mgr.sessions.get_mut(session_id) {
                                if !poll_entry_exit(entry) {
                                    entry.last_active_at_ms = now_ms();
                                    if let Some(ref mut sink) = entry.input {
                                        let _ = sink.write_bytes(payload);
                                    }
                                }
                            }
                        }
                    }
                    FRAME_RESIZE => {
                        if payload.len() >= 4 {
                            let cols =
                                u16::from_be_bytes([payload[0], payload[1]]).clamp(2, 500);
                            let rows =
                                u16::from_be_bytes([payload[2], payload[3]]).clamp(2, 300);
                            let updated_meta = {
                                let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(entry) = mgr.sessions.get_mut(session_id) {
                                    entry.cols = cols;
                                    entry.rows = rows;
                                    entry.last_active_at_ms = now_ms();
                                    if !poll_entry_exit(entry) {
                                        if let Some(ref sink) = entry.input {
                                            let _ = sink.resize_pty(cols, rows);
                                        }
                                    }
                                    Some(refresh_entry(entry))
                                } else {
                                    None
                                }
                            };
                            if let Some(info) = updated_meta {
                                if let Ok(meta_bytes) = serde_json::to_vec(&info) {
                                    write_frame(stream, FRAME_META, &meta_bytes)?;
                                    stream.flush()?;
                                }
                            }
                        }
                    }
                    FRAME_PING => {
                        write_frame(stream, FRAME_PONG, &[])?;
                        stream.flush()?;
                    }
                    FRAME_PONG => {}
                    _ => {}
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }

    Ok(())
}

pub(super) fn handle_terminal_http<S: CompanionIo>(
    stream: &mut S,
    method: &str,
    raw_target: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
    owner: Option<&str>,
) -> io::Result<()> {
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (raw_target, None),
    };

    if method == "GET" && path == "/v1/terminal/sessions" {
        let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
        let _ = count_live_and_trim_history(&mut mgr);
        let mut sessions: Vec<TerminalSessionInfo> =
            mgr.sessions.values_mut().map(refresh_entry).collect();
        sessions.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
        return write_json(
            stream,
            200,
            "OK",
            &serde_json::json!({
                "protocolVersion": "1",
                "platform": "linux",
                "defaultShell": default_shell(),
                "supportsAdmin": is_running_as_root(),
                "sessions": sessions,
            }),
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

        let requested_admin = req
            .mode
            .as_deref()
            .is_some_and(|m| m.trim().eq_ignore_ascii_case("admin"));
        if requested_admin && !is_running_as_root() {
            return write_json(
                stream,
                403,
                "Forbidden",
                &serde_json::json!({ "error": "admin_elevation_denied" }),
            );
        }
        let mode = if requested_admin { "admin" } else { "standard" }.to_string();

        let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
        let live_count = count_live_and_trim_history(&mut mgr);
        if live_count >= MAX_SESSIONS {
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

        let validated_cwd = match req.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(cwd) => {
                let home_dir = std::env::var_os("HOME").map(PathBuf::from);
                match validate_terminal_cwd(cwd, home_dir.as_deref()) {
                    Ok(canonical_cwd) => Some(canonical_cwd),
                    Err(code) => {
                        let (status, reason) = if code == "cwd_not_allowed" {
                            (403, "Forbidden")
                        } else {
                            (400, "Bad Request")
                        };
                        return write_json(
                            stream,
                            status,
                            reason,
                            &serde_json::json!({ "error": code }),
                        );
                    }
                }
            }
            None => None,
        };

        let cols = req.cols.unwrap_or(DEFAULT_COLS).clamp(2, 500);
        let rows = req.rows.unwrap_or(DEFAULT_ROWS).clamp(2, 300);
        let title = req
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            .map(|s| s.chars().take(80).collect::<String>())
            .unwrap_or_else(|| {
                Path::new(&shell)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("shell")
                    .to_string()
            });

        let output = Arc::new(Mutex::new(OutputState::default()));
        let (child, input) = match spawn_terminal_process(
            &shell,
            validated_cwd.as_deref(),
            cols,
            rows,
            &output,
        ) {
            Ok(pair) => pair,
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

        let id = Uuid::new_v4().simple().to_string();
        let normalized_owner = owner
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_uppercase());
        let audit_cwd = req.cwd.as_deref().map(str::trim).unwrap_or("<default>");
        let audit_owner = normalized_owner.as_deref().unwrap_or("<unknown>");
        crate::host_state::append_host_log(&format!(
            "[terminal] session created id={id} owner={audit_owner} shell={shell} cols={cols} rows={rows} cwd={audit_cwd}"
        ));
        let created_ms = now_ms();
        let mut entry = SessionEntry {
            id: id.clone(),
            owner: normalized_owner,
            title,
            shell,
            mode,
            cols,
            rows,
            created_at_ms: created_ms,
            last_active_at_ms: created_ms,
            child,
            input,
            output,
            attached_clients: Arc::new(AtomicUsize::new(0)),
            exit_code: None,
            exit_broadcasted: false,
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
        let Some(decoded_id) = percent_decode_token(segments[0]) else {
            return write_json(
                stream,
                400,
                "Bad Request",
                &serde_json::json!({ "error": "invalid_session_id" }),
            );
        };
        let session_id = decoded_id.as_str();
        if !is_valid_session_id(session_id) {
            return write_json(
                stream,
                400,
                "Bad Request",
                &serde_json::json!({ "error": "invalid_session_id" }),
            );
        }

        if segments.len() == 1 && method == "DELETE" {
            let keep_history = query_param(query, "removeHistory")
                .is_some_and(|v| v.eq_ignore_ascii_case("false") || v == "0");
            if keep_history {
                let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
                let Some(entry) = mgr.sessions.get_mut(session_id) else {
                    return write_json(
                        stream,
                        404,
                        "Not Found",
                        &serde_json::json!({ "error": "session_not_found" }),
                    );
                };
                entry.terminate_and_reap();
                let info = refresh_entry(entry);
                return write_json(
                    stream,
                    200,
                    "OK",
                    &serde_json::json!({
                        "ok": true,
                        "id": info.id,
                        "status": info.status,
                        "exitCode": info.exit_code,
                    }),
                );
            }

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

        if segments.len() == 2 && segments[1] == "attach" && method == "GET" {
            return handle_attach_upgrade(stream, session_id, headers, query, owner);
        }

        if segments.len() == 2 && segments[1] == "transcript" && method == "GET" {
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
            let raw_bytes = entry
                .output
                .lock()
                .map(|mut g| g.buffer.make_contiguous().to_vec())
                .unwrap_or_default();
            let transcript_b64 = BASE64_STANDARD.encode(&raw_bytes);
            return write_json(
                stream,
                200,
                "OK",
                &serde_json::json!({
                    "id": info.id,
                    "shortId": info.short_id,
                    "status": info.status,
                    "mode": info.mode,
                    "exitCode": info.exit_code,
                    "transcriptBase64": transcript_b64,
                }),
            );
        }

        if segments.len() == 2 && segments[1] == "window" && method == "POST" {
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
            return write_json(
                stream,
                200,
                "OK",
                &serde_json::to_value(info).unwrap_or_default(),
            );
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
                .map(|mut g| decode_output_snapshot(&mut g.buffer, is_live))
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
            let Some(sink) = entry.input.as_mut() else {
                return write_json(
                    stream,
                    409,
                    "Conflict",
                    &serde_json::json!({ "error": "session_exited" }),
                );
            };
            entry.last_active_at_ms = now_ms();
            if let Err(err) = sink.write_bytes(req.data.as_bytes()) {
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

    fn make_dummy_entry(id: &str, owner: Option<&str>, exit_code: Option<i32>) -> SessionEntry {
        let now = now_ms();
        SessionEntry {
            id: id.to_string(),
            owner: owner.map(str::to_string),
            title: "sh".to_string(),
            shell: default_shell(),
            mode: "standard".to_string(),
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
            created_at_ms: now,
            last_active_at_ms: now,
            child: spawn_exiting_child(),
            input: None,
            output: Arc::new(Mutex::new(OutputState::default())),
            attached_clients: Arc::new(AtomicUsize::new(0)),
            exit_code,
            exit_broadcasted: exit_code.is_some(),
        }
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
            let id = format!("session_{i:08}");
            mgr.sessions
                .insert(id.clone(), make_dummy_entry(&id, Some("PEER_A"), None));
        }
        assert_eq!(mgr.sessions.len(), MAX_SESSIONS);
        prune_exited_sessions(&mut mgr);
        assert!(mgr.sessions.is_empty(), "all exited sessions must be pruned");
    }

    #[test]
    fn trim_output_buffer_never_splits_multibyte_utf8_or_ansi_csi() {
        let mut buf = VecDeque::from("你好世界测试输出".as_bytes().to_vec());
        trim_output_buffer(&mut buf, 10);
        let text = String::from_utf8(buf.into_iter().collect())
            .expect("trimmed buffer must be valid UTF-8");
        assert_eq!(text, "测试输出".strip_prefix('测').unwrap_or("试输出"));
        assert!(!text.contains('\u{FFFD}'));

        let mut ansi = VecDeque::from(b"prefix\x1b[38;5;196mhello\x1b[0m".to_vec());
        trim_output_buffer(&mut ansi, 15);
        let ansi_text = String::from_utf8(ansi.into_iter().collect()).expect("valid UTF-8");
        assert_eq!(ansi_text, "hello\x1b[0m");
    }

    #[test]
    fn decode_output_snapshot_withholds_incomplete_trailing_utf8_while_live() {
        let mut bytes = "你好".as_bytes().to_vec();
        bytes.extend_from_slice(&"世".as_bytes()[..2]);
        let mut deque = VecDeque::from(bytes);
        assert_eq!(decode_output_snapshot(&mut deque, true), "你好");
        assert!(decode_output_snapshot(&mut deque, false).contains('\u{FFFD}'));
    }

    #[test]
    fn disconnect_sessions_terminates_matching_peer_only() {
        let _lock = terminal_test_lock();
        let _ = disconnect_sessions(None);
        {
            let mut mgr = manager().lock().unwrap_or_else(|e| e.into_inner());
            mgr.sessions.insert(
                "term_peer_a_1".to_string(),
                make_dummy_entry("term_peer_a_1", Some("AAAA"), Some(0)),
            );
            mgr.sessions.insert(
                "term_peer_b_1".to_string(),
                make_dummy_entry("term_peer_b_1", Some("BBBB"), Some(0)),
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

    #[cfg(unix)]
    #[test]
    fn pty_upgrade_attach_resize_transcript_and_delete_query_params_roundtrip() {
        use std::net::{TcpListener, TcpStream};

        let _lock = terminal_test_lock();
        let _ = disconnect_sessions(None);

        let run_req = |method: &str,
                       target: &str,
                       hdrs: HashMap<String, String>,
                       body: &[u8]|
         -> Vec<u8> {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let m = method.to_string();
            let t = target.to_string();
            let b = body.to_vec();
            let srv = std::thread::spawn(move || {
                let (mut sock, _) = listener.accept().unwrap();
                handle_terminal_http(&mut sock, &m, &t, &hdrs, &b, Some("PEER_TERM")).unwrap();
            });
            let mut client = TcpStream::connect(addr).unwrap();
            let mut out = Vec::new();
            client.read_to_end(&mut out).unwrap();
            srv.join().unwrap();
            out
        };

        // 1. Create a real PTY session with cols/rows and title
        let create_body = br#"{"shell":"/bin/sh","title":"Ops Shell","cols":90,"rows":30}"#;
        let create_raw = run_req(
            "POST",
            "/v1/terminal/sessions",
            HashMap::new(),
            create_body,
        );
        let create_str = String::from_utf8(create_raw).unwrap();
        assert!(create_str.starts_with("HTTP/1.1 201 Created"), "{create_str}");
        let create_json: serde_json::Value =
            serde_json::from_str(create_str.split_once("\r\n\r\n").unwrap().1).unwrap();
        let sid = create_json["id"].as_str().unwrap().to_string();
        assert_eq!(create_json["cols"], 90);
        assert_eq!(create_json["rows"], 30);
        assert_eq!(create_json["status"], "live");
        assert_eq!(create_json["title"], "Ops Shell");

        // 2. Attach over HTTP 101 `Upgrade: piulink-terminal-v1`, resize, run echo, and detach
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let attach_target = format!("/v1/terminal/sessions/{sid}/attach?cols=100&rows=32");
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut hdrs = HashMap::new();
            hdrs.insert("upgrade".to_string(), TERMINAL_PROTOCOL.to_string());
            hdrs.insert("connection".to_string(), "Upgrade".to_string());
            handle_terminal_http(&mut sock, "GET", &attach_target, &hdrs, &[], Some("PEER_TERM"))
                .unwrap();
        });

        let mut client = TcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        // Read 101 headers
        let mut hdr_bytes = Vec::new();
        let mut b1 = [0u8; 1];
        while !hdr_bytes.ends_with(b"\r\n\r\n") {
            client.read_exact(&mut b1).unwrap();
            hdr_bytes.push(b1[0]);
        }
        let hdr_text = String::from_utf8(hdr_bytes).unwrap();
        assert!(hdr_text.starts_with("HTTP/1.1 101 Switching Protocols"), "{hdr_text}");

        // Send resize (120x40), ping, and a command echoing a marker + stty size
        let mut resize_payload = Vec::new();
        resize_payload.extend_from_slice(&120u16.to_be_bytes());
        resize_payload.extend_from_slice(&40u16.to_be_bytes());
        write_frame(&mut client, FRAME_RESIZE, &resize_payload).unwrap();
        write_frame(&mut client, FRAME_PING, &[]).unwrap();
        write_frame(
            &mut client,
            FRAME_INPUT,
            b"echo PIU_PTY_OK_$(stty size 2>/dev/null || echo NOSIZE)\n",
        )
        .unwrap();
        client.flush().unwrap();

        let mut saw_meta = false;
        let mut saw_pong = false;
        let mut collected_out = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let mut fhdr = [0u8; 5];
            client.read_exact(&mut fhdr).unwrap();
            let ft = fhdr[0];
            let flen = u32::from_be_bytes([fhdr[1], fhdr[2], fhdr[3], fhdr[4]]) as usize;
            let mut fpay = vec![0u8; flen];
            if flen > 0 {
                client.read_exact(&mut fpay).unwrap();
            }
            match ft {
                FRAME_META => saw_meta = true,
                FRAME_PONG => saw_pong = true,
                FRAME_OUTPUT => {
                    collected_out.extend_from_slice(&fpay);
                    if String::from_utf8_lossy(&collected_out).contains("PIU_PTY_OK_40 120")
                        && saw_meta
                        && saw_pong
                    {
                        break;
                    }
                }
                _ => {}
            }
        }
        let out_str = String::from_utf8_lossy(&collected_out);
        assert!(saw_meta, "must receive FRAME_META");
        assert!(saw_pong, "must receive FRAME_PONG");
        assert!(
            out_str.contains("PIU_PTY_OK_40 120"),
            "PTY must reflect ioctl(TIOCSWINSZ) 40x120, got: {out_str}"
        );
        drop(client);
        srv.join().unwrap();

        // 3. GET /transcript returns base64 transcript containing our output
        let tr_raw = run_req(
            "GET",
            &format!("/v1/terminal/sessions/{sid}/transcript"),
            HashMap::new(),
            &[],
        );
        let tr_str = String::from_utf8(tr_raw).unwrap();
        assert!(tr_str.starts_with("HTTP/1.1 200 OK"), "{tr_str}");
        let tr_json: serde_json::Value =
            serde_json::from_str(tr_str.split_once("\r\n\r\n").unwrap().1).unwrap();
        let decoded_tr = BASE64_STANDARD
            .decode(tr_json["transcriptBase64"].as_str().unwrap())
            .unwrap();
        assert!(String::from_utf8_lossy(&decoded_tr).contains("PIU_PTY_OK_40 120"));

        // 4. DELETE with ?removeHistory=false terminates the live shell (no 400 invalid_session_id!)
        // while keeping exited history, and DELETE with ?removeHistory=true removes it completely.
        let del_keep = String::from_utf8(run_req(
            "DELETE",
            &format!("/v1/terminal/sessions/{sid}?removeHistory=false"),
            HashMap::new(),
            &[],
        ))
        .unwrap();
        assert!(del_keep.starts_with("HTTP/1.1 200 OK"), "{del_keep}");

        let list_raw = String::from_utf8(run_req(
            "GET",
            "/v1/terminal/sessions",
            HashMap::new(),
            &[],
        ))
        .unwrap();
        let list_json: serde_json::Value =
            serde_json::from_str(list_raw.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(list_json["platform"], "linux");
        assert_eq!(list_json["sessions"][0]["status"], "exited");

        let del_purge = String::from_utf8(run_req(
            "DELETE",
            &format!("/v1/terminal/sessions/{sid}?removeHistory=true"),
            HashMap::new(),
            &[],
        ))
        .unwrap();
        assert!(del_purge.starts_with("HTTP/1.1 200 OK"), "{del_purge}");

        let list_empty = String::from_utf8(run_req(
            "GET",
            "/v1/terminal/sessions",
            HashMap::new(),
            &[],
        ))
        .unwrap();
        let list_empty_json: serde_json::Value =
            serde_json::from_str(list_empty.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert!(list_empty_json["sessions"].as_array().unwrap().is_empty());
    }
}
