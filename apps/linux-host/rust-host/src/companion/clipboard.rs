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
        if let Ok(out) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                text = Some(truncate_utf8_bytes(&out.stdout, MAX_CLIPBOARD_BYTES));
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
            if !text.is_empty() {
                let _ = stdin.write_all(text.as_bytes());
            }
        }
        if let Ok(status) = child.wait() {
            if status.success() {
                if let Ok(mut guard) = LAST_TEXT.lock() {
                    *guard = Some(text.to_owned());
                }
                let seq = CLIPBOARD_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
                return Ok(seq);
            }
        }
    }

    Err("clipboard_unavailable")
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
}
