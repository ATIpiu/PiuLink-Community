//! Lightweight Linux clipboard bridge for Companion `/v1/displays/clipboard`.
//!
//! Prefers `wl-paste` / `wl-copy` on Wayland sessions, falling back to `xclip` or `xsel`.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;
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
    const SCRIPT: &str = r#"import sys, gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk
data = sys.stdin.buffer.read().decode('utf-8', 'replace')
cb = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
cb.set_text(data, -1)
cb.store()
while Gtk.events_pending():
    Gtk.main_iteration()
"#;
    let cmd = gtk3_python_command(SCRIPT);
    run_command_write_with_timeout(cmd, text.as_bytes(), CLIPBOARD_CMD_TIMEOUT)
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

fn gtk3_python_command(script: &str) -> Command {
    let mut cmd = Command::new("python3");
    cmd.args(["-c", script])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    if std::env::var_os("DISPLAY").is_some() {
        cmd.env("GDK_BACKEND", "x11");
    }
    cmd
}

fn read_text_via_gtk3() -> Option<String> {
    const SCRIPT: &str = r#"import sys, gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk
cb = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
t = cb.wait_for_text()
if t is not None:
    sys.stdout.buffer.write(t.encode('utf-8'))
"#;
    let stdout = run_command_output_with_timeout(gtk3_python_command(SCRIPT), CLIPBOARD_CMD_TIMEOUT)?;
    Some(truncate_utf8_bytes(&stdout, MAX_CLIPBOARD_BYTES))
}

fn read_files_via_gtk3() -> Vec<PathBuf> {
    const SCRIPT: &str = r#"import sys, gi
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk, Gdk
cb = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)
for mime in ('text/uri-list', 'x-special/gnome-copied-files'):
    sel = cb.wait_for_contents(Gdk.Atom.intern(mime, False))
    if sel is not None:
        data = sel.get_data()
        if data:
            sys.stdout.buffer.write(data)
            sys.exit(0)
"#;
    let Some(stdout) = run_command_output_with_timeout(gtk3_python_command(SCRIPT), CLIPBOARD_CMD_TIMEOUT) else {
        return Vec::new();
    };
    if !stdout.is_empty() {
        let text = String::from_utf8_lossy(&stdout);
        return parse_uri_list(&text);
    }
    Vec::new()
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
