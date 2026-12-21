//! Lightweight Linux clipboard bridge for Companion `/v1/displays/clipboard`.
//!
//! Prefers `wl-paste` / `wl-copy` on Wayland sessions, falling back to `xclip` or `xsel`.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;

static CLIPBOARD_SEQ: AtomicU64 = AtomicU64::new(1);
static LAST_TEXT: Mutex<Option<String>> = Mutex::new(None);

fn prefer_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

pub(super) fn read_text() -> Result<(String, u64), &'static str> {
    let candidates: &[(&str, &[&str])] = if prefer_wayland() {
        &[
            ("wl-paste", &["--no-newline", "--type", "text/plain"]),
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
            ("wl-paste", &["--no-newline", "--type", "text/plain"]),
        ]
    };

    let mut text = None;
    for (bin, args) in candidates {
        if let Ok(out) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                let mut bytes = out.stdout;
                if bytes.len() > MAX_CLIPBOARD_BYTES {
                    bytes.truncate(MAX_CLIPBOARD_BYTES);
                }
                text = Some(String::from_utf8_lossy(&bytes).into_owned());
                break;
            }
        }
    }

    let Some(content) = text else {
        return Err("clipboard_unavailable");
    };

    let seq = if let Ok(mut guard) = LAST_TEXT.lock() {
        if guard.as_deref() != Some(content.as_str()) {
            *guard = Some(content.clone());
            CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed)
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
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    } else {
        &[
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
            ("wl-copy", &[]),
        ]
    };

    for (bin, args) in candidates {
        let mut child = match Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => continue,
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        if let Ok(status) = child.wait() {
            if status.success() {
                if let Ok(mut guard) = LAST_TEXT.lock() {
                    *guard = Some(text.to_owned());
                }
                let seq = CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed);
                return Ok(seq);
            }
        }
    }

    Err("clipboard_unavailable")
}
