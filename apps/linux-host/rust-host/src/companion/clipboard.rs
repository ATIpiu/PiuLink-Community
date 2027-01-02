//! Lightweight Linux clipboard bridge for Companion `/v1/displays/clipboard`.
//!
//! Prefers `wl-paste` / `wl-copy` on Wayland sessions, falling back to `xclip` or `xsel`.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub(super) const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;
const CLIPBOARD_CMD_TIMEOUT: Duration = Duration::from_millis(1500);

static CLIPBOARD_SEQ: AtomicU64 = AtomicU64::new(1);
static LAST_TEXT: Mutex<Option<String>> = Mutex::new(None);
static LAST_FILES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn detect_wayland_display_env() -> Option<String> {
    if let Ok(val) = std::env::var("WAYLAND_DISPLAY") {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = runtime_dir.trim();
        if !trimmed.is_empty() {
            for candidate in ["wayland-0", "wayland-1"] {
                if std::path::Path::new(trimmed).join(candidate).exists() {
                    return Some(candidate.to_owned());
                }
            }
        }
    }
    None
}

fn prefer_wayland() -> bool {
    detect_wayland_display_env().is_some()
}

fn apply_detected_session_env(cmd: &mut Command) {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        if let Some(wayland) = detect_wayland_display_env() {
            cmd.env("WAYLAND_DISPLAY", wayland);
        }
    }
}

fn run_command_output_with_timeout(mut cmd: Command, timeout: Duration) -> Option<Vec<u8>> {
    apply_detected_session_env(&mut cmd);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut limited = stdout.take((MAX_CLIPBOARD_BYTES + 1) as u64);
        let _ = limited.read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let bytes = reader.join().unwrap_or_default();
                return status.success().then_some(bytes);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

fn run_command_write_with_timeout(
    mut cmd: Command,
    payload: &[u8],
    timeout: Duration,
) -> bool {
    apply_detected_session_env(&mut cmd);
    let Ok(mut child) = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if !payload.is_empty() && stdin.write_all(payload).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Truncates a raw UTF-8 byte buffer to at most `max_bytes` without ever splitting
/// a multi-byte UTF-8 sequence.
fn truncate_utf8_bytes(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.len() <= max_bytes {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let slice = &bytes[..max_bytes];
    match std::str::from_utf8(slice) {
        Ok(valid) => valid.to_owned(),
        Err(err) => {
            if err.error_len().is_none() {
                String::from_utf8_lossy(&slice[..err.valid_up_to()]).into_owned()
            } else {
                let mut end = slice.len();
                while end > 0 && (slice[end - 1] & 0xC0) == 0x80 {
                    end -= 1;
                }
                if end > 0 {
                    let lead = slice[end - 1];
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
                    if slice.len() - (end - 1) < expected_len {
                        end -= 1;
                    } else {
                        end = slice.len();
                    }
                }
                String::from_utf8_lossy(&slice[..end]).into_owned()
            }
        }
    }
}

pub(super) fn read_text() -> Result<(String, u64), &'static str> {
    let candidates: &[(&str, &[&str])] = if prefer_wayland() {
        &[
            ("wl-paste", &["--no-newline", "--type", "text/plain;charset=utf-8"]),
            ("wl-paste", &["--no-newline", "--type", "text/plain"]),
            ("wl-paste", &["--no-newline"]),
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
            ("wl-paste", &["--no-newline", "--type", "text/plain;charset=utf-8"]),
            ("wl-paste", &["--no-newline", "--type", "text/plain"]),
        ]
    };

    let mut text = None;
    for (bin, args) in candidates {
        let mut cmd = Command::new(bin);
        cmd.args(*args);
        if let Some(stdout) = run_command_output_with_timeout(cmd, CLIPBOARD_CMD_TIMEOUT) {
            text = Some(truncate_utf8_bytes(&stdout, MAX_CLIPBOARD_BYTES));
            break;
        }
    }

    if text.is_none() {
        text = read_text_via_gtk3();
    }

    let Some(content) = text else {
        return Err("clipboard_unavailable");
    };

    let seq = if let Ok(mut guard) = LAST_TEXT.lock() {
        if guard.as_deref() != Some(content.as_str()) {
            *guard = Some(content.clone());
            CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed) + 1
        } else {
            CLIPBOARD_SEQ.load(Ordering::Relaxed)
        }
    } else {
        CLIPBOARD_SEQ.load(Ordering::Relaxed)
    };

    Ok((content, seq))
}

pub(super) fn write_text(text: &str) -> Result<u64, &'static str> {
    if text.len() > MAX_CLIPBOARD_BYTES {
        return Err("clipboard_too_large");
    }

    let candidates: &[(&str, &[&str])] = if prefer_wayland() {
        if text.is_empty() {
            &[
                ("wl-copy", &["--clear"]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        } else {
            &[
                ("wl-copy", &["--type", "text/plain;charset=utf-8"]),
                ("wl-copy", &[]),
                ("xclip", &["-selection", "clipboard"]),
                ("xsel", &["--clipboard", "--input"]),
            ]
        }
    } else {
        &[
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
            ("wl-copy", &["--type", "text/plain;charset=utf-8"]),
        ]
    };

    for (bin, args) in candidates {
        let mut cmd = Command::new(bin);
        cmd.args(*args);
        if run_command_write_with_timeout(cmd, text.as_bytes(), CLIPBOARD_CMD_TIMEOUT) {
            if let Ok(mut guard) = LAST_TEXT.lock() {
                *guard = Some(text.to_owned());
            }
            let seq = CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
            return Ok(seq);
        }
    }

    if write_text_via_gtk3(text) {
        if let Ok(mut guard) = LAST_TEXT.lock() {
            *guard = Some(text.to_owned());
        }
        let seq = CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        return Ok(seq);
    }

    Err("clipboard_unavailable")
}

fn write_text_via_gtk3(text: &str) -> bool {
    gtk_exchange("write", text).is_some()
}

fn percent_decode_uri_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn parse_uri_list(raw: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "copy" || trimmed == "cut" {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("file://") {
            let path_part = if let Some(after_local) = rest.strip_prefix("localhost/") {
                format!("/{after_local}")
            } else if rest.starts_with('/') {
                rest.to_string()
            } else {
                continue;
            };
            let decoded = percent_decode_uri_path(&path_part);
            if !decoded.is_empty() {
                paths.push(PathBuf::from(decoded));
            }
        }
    }
    paths
}

pub(super) fn read_files() -> Vec<PathBuf> {
    let candidates: &[(&str, &[&str])] = if prefer_wayland() {
        &[
            ("wl-paste", &["--no-newline", "--type", "text/uri-list"]),
            ("wl-paste", &["--no-newline", "--type", "x-special/gnome-copied-files"]),
            ("xclip", &["-selection", "clipboard", "-t", "text/uri-list", "-o"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-t", "text/uri-list", "-o"]),
            ("xclip", &["-selection", "clipboard", "-t", "x-special/gnome-copied-files", "-o"]),
            ("wl-paste", &["--no-newline", "--type", "text/uri-list"]),
        ]
    };

    for (bin, args) in candidates {
        let mut cmd = Command::new(bin);
        cmd.args(*args);
        if let Some(stdout) = run_command_output_with_timeout(cmd, CLIPBOARD_CMD_TIMEOUT) {
            if !stdout.is_empty() {
                let text = String::from_utf8_lossy(&stdout);
                let paths = parse_uri_list(&text);
                if !paths.is_empty() {
                    return paths;
                }
            }
        }
    }
    read_files_via_gtk3()
}

// Keep GTK alive between polls. On X11 and Wayland the process which owns
// the selection must continue serving requests after set_text returns.
#[cfg(unix)]
struct GtkClipboard {
    socket: std::os::unix::net::UnixStream,
    child: std::process::Child,
}

#[cfg(unix)]
impl Drop for GtkClipboard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
impl GtkClipboard {
    fn spawn() -> Option<Self> {
        use std::os::fd::OwnedFd;
        use std::os::unix::net::UnixStream;
        const SCRIPT: &str = r#"import sys, gi, json, struct
gi.require_version('Gtk', '3.0')
gi.require_version('Gdk', '3.0')
from gi.repository import Gtk, Gdk, GLib
cb = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
def dispatch(_, condition):
    line = sys.stdin.buffer.readline()
    if not line:
        Gtk.main_quit()
        return False
    try:
        op, text = json.loads(line)
        data = b''
        if op == 'write':
            cb.set_text(text, -1)
            if cb.wait_for_text() != text:
                raise ValueError('selection not retained')
        elif op == 'text':
            data = (cb.wait_for_text() or '').encode('utf-8')
        elif op == 'files':
            for mime in ('text/uri-list', 'x-special/gnome-copied-files'):
                s = cb.wait_for_contents(Gdk.Atom.intern(mime, False))
                if s is not None and s.get_data():
                    data = bytes(s.get_data())
                    break
        else:
            raise ValueError('unknown operation')
        data = data[:262144]
        sys.stdout.buffer.write(struct.pack('>I', len(data)) + data)
        sys.stdout.buffer.flush()
        return True
    except Exception:
        Gtk.main_quit()
        return False
GLib.io_add_watch(sys.stdin, GLib.IO_IN | GLib.IO_HUP, dispatch)
Gtk.main()
"#;
        let (socket, peer) = UnixStream::pair().ok()?;
        socket.set_read_timeout(Some(CLIPBOARD_CMD_TIMEOUT)).ok()?;
        socket.set_write_timeout(Some(CLIPBOARD_CMD_TIMEOUT)).ok()?;
        let mut cmd = Command::new("python3");
        apply_detected_session_env(&mut cmd);
        // Native Wayland normally denies clipboard access without a focused
        // surface. Use the compositor's XWayland bridge when available.
        if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
            cmd.env("GDK_BACKEND", "x11,wayland");
        }
        let child = cmd.args(["-I", "-u", "-c", SCRIPT])
            .stdin(OwnedFd::from(peer.try_clone().ok()?))
            .stdout(OwnedFd::from(peer))
            .stderr(Stdio::null())
            .spawn().ok()?;
        Some(Self { socket, child })
    }

    fn request(&mut self, op: &str, value: &str) -> Option<Vec<u8>> {
        let mut request = serde_json::to_vec(&(op, value)).ok()?;
        request.push(b'\n');
        self.socket.write_all(&request).ok()?;
        let mut length = [0; 4];
        self.socket.read_exact(&mut length).ok()?;
        let length = u32::from_be_bytes(length) as usize;
        if length > MAX_CLIPBOARD_BYTES { return None; }
        let mut data = vec![0; length];
        self.socket.read_exact(&mut data).ok()?;
        Some(data)
    }
}

#[cfg(unix)]
fn gtk_exchange(op: &str, value: &str) -> Option<Vec<u8>> {
    static GTK: Mutex<(Option<GtkClipboard>, Option<Instant>)> = Mutex::new((None, None));
    let mut state = GTK.lock().ok()?;
    if state.1.is_some_and(|failed| failed.elapsed() < Duration::from_secs(5)) {
        return None;
    }
    if state.0.is_none() { state.0 = GtkClipboard::spawn(); }
    let reply = state.0.as_mut().and_then(|helper| helper.request(op, value));
    if reply.is_none() {
        *state = (None, Some(Instant::now()));
    }
    reply
}

#[cfg(not(unix))]
fn gtk_exchange(_: &str, _: &str) -> Option<Vec<u8>> { None }

fn read_text_via_gtk3() -> Option<String> {
    let bytes = gtk_exchange("text", "")?;
    Some(truncate_utf8_bytes(&bytes, MAX_CLIPBOARD_BYTES))
}

fn read_files_via_gtk3() -> Vec<PathBuf> {
    let bytes = gtk_exchange("files", "").unwrap_or_default();
    parse_uri_list(&String::from_utf8_lossy(&bytes))
}

pub(super) fn bump_sequence_if_files_changed(file_paths: &[String]) -> u64 {
    if let Ok(mut guard) = LAST_FILES.lock() {
        if guard.as_slice() != file_paths {
            *guard = file_paths.to_vec();
            return CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        }
    }
    CLIPBOARD_SEQ.load(Ordering::Relaxed)
}

pub(super) fn trigger_drag_out_copy() {
    let _ = Command::new("xdotool")
        .args(["key", "--clearmodifiers", "Escape"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    std::thread::sleep(std::time::Duration::from_millis(45));
    let _ = Command::new("xdotool")
        .args(["key", "--clearmodifiers", "ctrl+c"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_utf8_bytes_preserves_valid_boundaries() {
        let s = "中文测试🎉ok";
        assert_eq!(truncate_utf8_bytes(s.as_bytes(), 5), "中");
        assert_eq!(truncate_utf8_bytes(s.as_bytes(), 6), "中文");
        assert_eq!(truncate_utf8_bytes(s.as_bytes(), 14), "中文测试");
        assert_eq!(truncate_utf8_bytes(s.as_bytes(), 16), "中文测试🎉");
        assert!(!truncate_utf8_bytes(s.as_bytes(), 14).contains('\u{FFFD}'));
    }

    #[test]
    fn command_timeout_kills_hanging_process_without_blocking() {
        #[cfg(unix)]
        let cmd = {
            let mut c = Command::new("sleep");
            c.arg("5");
            c
        };
        #[cfg(windows)]
        let cmd = {
            let mut c = Command::new("ping");
            c.args(["-n", "6", "127.0.0.1"]);
            c
        };
        let started = Instant::now();
        let ok = run_command_write_with_timeout(cmd, b"", Duration::from_millis(120));
        assert!(!ok, "hanging command must time out and return false");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "timeout guard must bound execution time"
        );
    }
}
