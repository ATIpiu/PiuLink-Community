//! Linux clipboard sync helper supporting Wayland (`wl-copy`/`wl-paste`) and X11 (`xclip`/`xsel`).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::process::{Command, Stdio};

pub const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardStatus {
    pub backend: String,
    pub available: bool,
    pub session_type: String,
}

/// Truncates a raw UTF-8 byte buffer to at most `max_bytes` without ever slicing
/// through the middle of a multi-byte UTF-8 character.
pub fn truncate_utf8_bytes(bytes: &[u8], max_bytes: usize) -> String {
    if bytes.len() <= max_bytes {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let slice = &bytes[..max_bytes];
    match std::str::from_utf8(slice) {
        Ok(valid) => valid.to_owned(),
        Err(err) => {
            if err.error_len().is_none() {
                // Only an incomplete trailing multi-byte sequence caused by the byte cap.
                String::from_utf8_lossy(&slice[..err.valid_up_to()]).into_owned()
            } else {
                // Invalid UTF-8 earlier in the slice: still avoid splitting a trailing char.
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

/// Truncates a `&str` to at most `max_bytes` on a valid UTF-8 character boundary.
pub fn truncate_utf8_str(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Normalizes `wl-paste` output:
/// - When `--no-newline` was used, `wl-paste` emits the exact clipboard bytes without appending
///   an extra `\n`, so any genuine trailing newline in the copied text is preserved verbatim.
/// - When falling back to `wl-paste` without `--no-newline`, `wl-paste` appends exactly one
///   synthetic trailing `\n`; strip only that single appended newline so genuine trailing
///   newlines are not lost and repeated polls do not echo-loop.
fn normalize_wl_paste_bytes(raw: &[u8], used_no_newline: bool) -> &[u8] {
    if used_no_newline {
        raw
    } else {
        raw.strip_suffix(b"\n").unwrap_or(raw)
    }
}

#[cfg(unix)]
fn which_exists(bin: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
        .status()
        .is_ok_and(|s| s.success())
}

pub fn detect_clipboard_backend() -> ClipboardStatus {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let session_type = if is_wayland {
        "wayland"
    } else if std::env::var_os("DISPLAY").is_some() {
        "x11"
    } else {
        "headless"
    }
    .to_string();

    #[cfg(unix)]
    {
        if is_wayland && which_exists("wl-copy") && which_exists("wl-paste") {
            return ClipboardStatus {
                backend: "wl-clipboard".to_string(),
                available: true,
                session_type,
            };
        }
        if which_exists("xclip") {
            return ClipboardStatus {
                backend: "xclip".to_string(),
                available: true,
                session_type,
            };
        }
        if which_exists("xsel") {
            return ClipboardStatus {
                backend: "xsel".to_string(),
                available: true,
                session_type,
            };
        }
    }

    ClipboardStatus {
        backend: "none".to_string(),
        available: false,
        session_type,
    }
}

fn read_wl_clipboard_text() -> Result<String> {
    // Prefer explicit UTF-8 text MIME with `--no-newline` so `wl-paste` returns exact
    // clipboard bytes without appending a synthetic `\n` (which would cause echo loops)
    // and without stripping real trailing newlines.
    let attempts: &[(&[&str], bool)] = &[
        (&["--no-newline", "--type", "text/plain;charset=utf-8"], true),
        (&["--no-newline", "--type", "text/plain"], true),
        (&["--no-newline"], true),
        (&["--type", "text/plain;charset=utf-8"], false),
    ];
    let mut last_err = String::new();
    for (args, used_no_newline) in attempts {
        let out = Command::new("wl-paste")
            .args(*args)
            .stdin(Stdio::null())
            .output()?;
        if out.status.success() {
            let normalized = normalize_wl_paste_bytes(&out.stdout, *used_no_newline);
            return Ok(truncate_utf8_bytes(normalized, MAX_CLIPBOARD_BYTES));
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr.to_ascii_lowercase().contains("nothing is copied") {
            return Ok(String::new());
        }
        last_err = format!("wl-paste {:?} exited with {} ({stderr})", args, out.status);
    }
    bail!("{last_err}");
}

pub fn read_clipboard_text() -> Result<String> {
    let status = detect_clipboard_backend();
    match status.backend.as_str() {
        "wl-clipboard" => read_wl_clipboard_text(),
        "xclip" => {
            let out = Command::new("xclip")
                .args(["-selection", "clipboard", "-o"])
                .stdin(Stdio::null())
                .output()?;
            if !out.status.success() {
                bail!("xclip exited with {}", out.status);
            }
            Ok(truncate_utf8_bytes(&out.stdout, MAX_CLIPBOARD_BYTES))
        }
        "xsel" => {
            let out = Command::new("xsel")
                .args(["--clipboard", "--output"])
                .stdin(Stdio::null())
                .output()?;
            if !out.status.success() {
                bail!("xsel exited with {}", out.status);
            }
            Ok(truncate_utf8_bytes(&out.stdout, MAX_CLIPBOARD_BYTES))
        }
        _ => bail!("no supported Linux clipboard utility found (install wl-clipboard, xclip, or xsel)"),
    }
}

pub fn write_clipboard_text(text: &str) -> Result<()> {
    let safe_text = truncate_utf8_str(text, MAX_CLIPBOARD_BYTES);
    let status = detect_clipboard_backend();
    if status.backend == "wl-clipboard" {
        if safe_text.is_empty() {
            let exit = Command::new("wl-copy")
                .arg("--clear")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if !exit.success() {
                bail!("wl-copy --clear exited with {exit}");
            }
            return Ok(());
        }
        let mut child = Command::new("wl-copy")
            .args(["--type", "text/plain;charset=utf-8"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(safe_text.as_bytes())?;
        }
        let exit = child.wait()?;
        if !exit.success() {
            bail!("wl-copy exited with {exit}");
        }
        return Ok(());
    }

    let (program, args): (&str, &[&str]) = match status.backend.as_str() {
        "xclip" => ("xclip", &["-selection", "clipboard", "-i"]),
        "xsel" => ("xsel", &["--clipboard", "--input"]),
        _ => bail!("no supported Linux clipboard utility found (install wl-clipboard, xclip, or xsel)"),
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(safe_text.as_bytes())?;
    }
    let exit = child.wait()?;
    if !exit.success() {
        bail!("{program} exited with {exit}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_utf8_bytes_never_splits_multibyte_chars() {
        let sample = "你好世界🚀abc";
        // "你" = 3 bytes, "好" = 3 bytes (6), "世" = 3 bytes (9), "界" = 3 bytes (12), "🚀" = 4 bytes (16)
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 1), "");
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 2), "");
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 3), "你");
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 5), "你");
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 6), "你好");
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 14), "你好世界");
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 16), "你好世界🚀");
        assert!(!truncate_utf8_bytes(sample.as_bytes(), 14).contains('\u{FFFD}'));
    }

    #[test]
    fn truncate_utf8_str_respects_char_boundaries() {
        let sample = "hello你好🚀";
        assert_eq!(truncate_utf8_str(sample, 6), "hello");
        assert_eq!(truncate_utf8_str(sample, 8), "hello你");
        assert_eq!(truncate_utf8_str(sample, 13), "hello你好");
        assert_eq!(truncate_utf8_str(sample, 15), "hello你好🚀");
    }

    #[test]
    fn normalize_wl_paste_preserves_real_trailing_newlines_and_strips_synthetic_only() {
        // With --no-newline: preserve verbatim (including real trailing newlines)
        assert_eq!(normalize_wl_paste_bytes(b"hello", true), b"hello");
        assert_eq!(normalize_wl_paste_bytes(b"hello\n", true), b"hello\n");
        assert_eq!(normalize_wl_paste_bytes(b"hello\n\n", true), b"hello\n\n");

        // Without --no-newline: wl-paste appends one synthetic '\n'; strip only that one
        assert_eq!(normalize_wl_paste_bytes(b"hello\n", false), b"hello");
        assert_eq!(normalize_wl_paste_bytes(b"hello\n\n", false), b"hello\n");
        assert_eq!(normalize_wl_paste_bytes(b"hello", false), b"hello");
    }
}
