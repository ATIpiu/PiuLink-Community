//! Linux clipboard sync helper supporting Wayland (`wl-copy`/`wl-paste`) and X11 (`xclip`/`xsel`).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

pub const MAX_CLIPBOARD_BYTES: usize = 256 * 1024;
const CLIPBOARD_CMD_TIMEOUT: Duration = Duration::from_millis(2500);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardStatus {
    pub backend: String,
    pub available: bool,
    pub session_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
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

pub fn resolve_clipboard_status(
    is_wayland: bool,
    has_x11_display: bool,
    has_wl_clipboard: bool,
    has_xclip: bool,
    has_xsel: bool,
) -> ClipboardStatus {
    resolve_clipboard_status_with_gtk(
        is_wayland,
        has_x11_display,
        has_wl_clipboard,
        has_xclip,
        has_xsel,
        false,
    )
}

pub fn resolve_clipboard_status_with_gtk(
    is_wayland: bool,
    has_x11_display: bool,
    has_wl_clipboard: bool,
    has_xclip: bool,
    has_xsel: bool,
    has_gtk3: bool,
) -> ClipboardStatus {
    let session_type = if is_wayland {
        "wayland"
    } else if has_x11_display {
        "x11"
    } else {
        "headless"
    }
    .to_string();

    if is_wayland {
        if has_wl_clipboard {
            return ClipboardStatus {
                backend: "wl-clipboard".to_string(),
                available: true,
                session_type,
                warning: None,
            };
        }
        if has_x11_display && has_xclip {
            return ClipboardStatus {
                backend: "xclip".to_string(),
                available: true,
                session_type,
                warning: Some(
                    "Wayland session without wl-clipboard; falling back to xclip via XWayland"
                        .to_string(),
                ),
            };
        }
        if has_x11_display && has_xsel {
            return ClipboardStatus {
                backend: "xsel".to_string(),
                available: true,
                session_type,
                warning: Some(
                    "Wayland session without wl-clipboard; falling back to xsel via XWayland"
                        .to_string(),
                ),
            };
        }
        if has_gtk3 {
            return ClipboardStatus {
                backend: "gtk3".to_string(),
                available: true,
                session_type,
                warning: None,
            };
        }
        return ClipboardStatus {
            backend: "none".to_string(),
            available: false,
            session_type,
            warning: Some(
                "Wayland session detected without wl-clipboard (wl-copy/wl-paste), X11 xclip/xsel, or GTK3 runtime; install wl-clipboard for clipboard sync"
                    .to_string(),
            ),
        };
    }

    if has_x11_display && has_xclip {
        return ClipboardStatus {
            backend: "xclip".to_string(),
            available: true,
            session_type,
            warning: None,
        };
    }
    if has_x11_display && has_xsel {
        return ClipboardStatus {
            backend: "xsel".to_string(),
            available: true,
            session_type,
            warning: None,
        };
    }
    if has_x11_display && has_gtk3 {
        return ClipboardStatus {
            backend: "gtk3".to_string(),
            available: true,
            session_type,
            warning: None,
        };
    }

    ClipboardStatus {
        backend: "none".to_string(),
        available: false,
        session_type,
        warning: Some(if has_x11_display {
            "X11 session detected without xclip, xsel, or GTK3; install xclip or xsel for clipboard sync"
                .to_string()
        } else {
            "No graphical Wayland/X11 display session detected for clipboard sync".to_string()
        }),
    }
}

pub fn detect_clipboard_backend() -> ClipboardStatus {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .is_some_and(|d| {
                std::fs::read_dir(d)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().starts_with(".mutter-Xwaylandauth."))
            });

    #[cfg(unix)]
    {
        let has_wl = which_exists("wl-copy") && which_exists("wl-paste");
        let has_xclip = which_exists("xclip");
        let has_xsel = which_exists("xsel");
        let has_gtk3 = (is_wayland || has_x11) && crate::gtk_webview::probe_runtime().gtk_available;
        resolve_clipboard_status_with_gtk(is_wayland, has_x11, has_wl, has_xclip, has_xsel, has_gtk3)
    }
    #[cfg(not(unix))]
    {
        resolve_clipboard_status(is_wayland, has_x11, false, false, false)
    }
}

fn wait_child_with_timeout(child: &mut Child, program: &str, timeout: Duration) -> Result<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{program} timed out after {}ms", timeout.as_millis());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn run_output_with_timeout(program: &str, args: &[&str], timeout: Duration) -> Result<Output> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            pipe.read_to_end(&mut buf)?;
            Ok(buf)
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let mut buf = Vec::new();
            pipe.read_to_end(&mut buf)?;
            Ok(buf)
        })
    });
    let status = wait_child_with_timeout(&mut child, program, timeout)?;
    let stdout = match stdout_handle {
        Some(h) => h
            .join()
            .map_err(|_| anyhow::anyhow!("{program} stdout reader thread panicked"))?
            .map_err(|err| anyhow::anyhow!("failed to read {program} stdout: {err}"))?,
        None => Vec::new(),
    };
    let stderr = match stderr_handle {
        Some(h) => h
            .join()
            .map_err(|_| anyhow::anyhow!("{program} stderr reader thread panicked"))?
            .map_err(|err| anyhow::anyhow!("failed to read {program} stderr: {err}"))?,
        None => Vec::new(),
    };
    Ok(Output {
        status,
        stdout,
        stderr,
    })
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
        let out = run_output_with_timeout("wl-paste", args, CLIPBOARD_CMD_TIMEOUT)?;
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

fn is_not_found_err(err: &anyhow::Error) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn read_xclip_text() -> Result<String> {
    let out = run_output_with_timeout("xclip", &["-selection", "clipboard", "-o"], CLIPBOARD_CMD_TIMEOUT)?;
    if !out.status.success() {
        bail!("xclip exited with {}", out.status);
    }
    Ok(truncate_utf8_bytes(&out.stdout, MAX_CLIPBOARD_BYTES))
}

fn read_xsel_text() -> Result<String> {
    let out = run_output_with_timeout("xsel", &["--clipboard", "--output"], CLIPBOARD_CMD_TIMEOUT)?;
    if !out.status.success() {
        bail!("xsel exited with {}", out.status);
    }
    Ok(truncate_utf8_bytes(&out.stdout, MAX_CLIPBOARD_BYTES))
}

fn write_x11_clipboard_text(program: &str, args: &[&str], safe_text: &str) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(safe_text.as_bytes())?;
    }
    let exit = wait_child_with_timeout(&mut child, program, CLIPBOARD_CMD_TIMEOUT)?;
    if !exit.success() {
        bail!("{program} exited with {exit}");
    }
    Ok(())
}

pub fn read_clipboard_text() -> Result<String> {
    let status = detect_clipboard_backend();
    match status.backend.as_str() {
        "wl-clipboard" => match read_wl_clipboard_text() {
            Ok(text) => Ok(text),
            Err(err) if is_not_found_err(&err) => read_xclip_text()
                .or_else(|_| read_xsel_text())
                .or_else(|_| crate::gtk_webview::get_clipboard_text())
                .or(Err(err)),
            Err(err) => crate::gtk_webview::get_clipboard_text().or(Err(err)),
        },
        "xclip" => read_xclip_text().or_else(|e| crate::gtk_webview::get_clipboard_text().or(Err(e))),
        "xsel" => read_xsel_text().or_else(|e| crate::gtk_webview::get_clipboard_text().or(Err(e))),
        "gtk3" => crate::gtk_webview::get_clipboard_text(),
        _ => crate::gtk_webview::get_clipboard_text().map_err(|_| {
            anyhow::anyhow!(
                "{}",
                status.warning.unwrap_or_else(|| {
                    "no supported Linux clipboard utility found (install wl-clipboard, xclip, xsel, or libgtk-3-0)"
                        .to_string()
                })
            )
        }),
    }
}

pub fn write_clipboard_text(text: &str) -> Result<()> {
    let safe_text = truncate_utf8_str(text, MAX_CLIPBOARD_BYTES);
    let status = detect_clipboard_backend();
    if status.backend == "wl-clipboard" {
        let wl_res: Result<()> = if safe_text.is_empty() {
            match Command::new("wl-copy")
                .arg("--clear")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    let s = wait_child_with_timeout(&mut child, "wl-copy --clear", CLIPBOARD_CMD_TIMEOUT)?;
                    if s.success() {
                        Ok(())
                    } else {
                        bail!("wl-copy --clear exited with {s}")
                    }
                }
                Err(e) => Err(e.into()),
            }
        } else {
            match Command::new("wl-copy")
                .args(["--type", "text/plain;charset=utf-8"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    if let Some(mut stdin) = child.stdin.take() {
                        stdin.write_all(safe_text.as_bytes())?;
                    }
                    let exit = wait_child_with_timeout(&mut child, "wl-copy", CLIPBOARD_CMD_TIMEOUT)?;
                    if !exit.success() {
                        bail!("wl-copy exited with {exit}");
                    }
                    Ok(())
                }
                Err(e) => Err(e.into()),
            }
        };
        return match wl_res {
            Ok(()) => Ok(()),
            Err(err) if is_not_found_err(&err) => write_x11_clipboard_text(
                "xclip",
                &["-selection", "clipboard", "-i"],
                safe_text,
            )
            .or_else(|_| {
                write_x11_clipboard_text("xsel", &["--clipboard", "--input"], safe_text)
            })
            .or_else(|_| crate::gtk_webview::set_clipboard_text(safe_text))
            .or(Err(err)),
            Err(err) => crate::gtk_webview::set_clipboard_text(safe_text).or(Err(err)),
        };
    }

    match status.backend.as_str() {
        "xclip" => write_x11_clipboard_text("xclip", &["-selection", "clipboard", "-i"], safe_text)
            .or_else(|e| crate::gtk_webview::set_clipboard_text(safe_text).or(Err(e))),
        "xsel" => write_x11_clipboard_text("xsel", &["--clipboard", "--input"], safe_text)
            .or_else(|e| crate::gtk_webview::set_clipboard_text(safe_text).or(Err(e))),
        "gtk3" => crate::gtk_webview::set_clipboard_text(safe_text),
        _ => crate::gtk_webview::set_clipboard_text(safe_text).map_err(|_| {
            anyhow::anyhow!(
                "{}",
                status.warning.unwrap_or_else(|| {
                    "no supported Linux clipboard utility found (install wl-clipboard, xclip, xsel, or libgtk-3-0)"
                        .to_string()
                })
            )
        }),
    }
}

/// Synchronize changes only. Neither side's pre-session clipboard is replayed
/// on connect, after an error, or after concurrent streams become ambiguous.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    None,
    Upload,
    Download,
}

fn clipboard_change(previous: Option<&(String, u64)>, local: &str, sequence: u64) -> Change {
    match previous {
        Some((text, seq)) if text != local && *seq == sequence && !local.is_empty() => Change::Upload,
        Some((text, seq)) if text == local && *seq != sequence => Change::Download,
        _ => Change::None,
    }
}

pub(crate) fn sync_active_session(
    players: std::sync::Weak<crate::player::PlayerManager>,
    session: String,
    paths: crate::ClientPaths,
    host: String,
    port: u16,
    identity: crate::gamestream::ClientIdentity,
    pin: [u8; 32],
) {
    let _ = std::thread::Builder::new().name("piulink-clipboard".into()).spawn(move || {
        let mut previous = None;
        let active = || {
            let live: Vec<_> = players.upgrade()?.list().into_iter().filter(|s| s.running).collect();
            let current = live.iter().find(|s| s.session_id == session)?;
            if !crate::load_ui_prefs(&paths).sync_clipboard { return None; }
            let playing = current.telemetry.as_ref().is_some_and(|v| v["firstFrame"] == true);
            Some(live.len() == 1 && playing)
        };
        let request = |body: Option<&[u8]>| -> Option<serde_json::Value> {
            let (status, _, bytes) = crate::companion::mtls_http_request(
                &host, port, &identity, pin, if body.is_some() { "POST" } else { "GET" },
                "/v1/displays/clipboard", body, Duration::from_secs(2),
            ).ok()?;
            if status != 200 { return None; }
            serde_json::from_slice(&bytes).ok()
        };
        loop {
            std::thread::sleep(Duration::from_millis(600));
            match active() {
                None => break,
                Some(false) => { previous = None; continue; }
                Some(true) => {}
            }
            previous = (|| {
                let remote = request(None)?;
                if remote["available"] == false || remote["files"].as_array().is_some_and(|a| !a.is_empty()) {
                    return None;
                }
                let sequence = remote["sequence"].as_u64()?;
                let local = read_clipboard_text().ok()?;
                if active() != Some(true) { return None; }
                match clipboard_change(previous.as_ref(), &local, sequence) {
                    Change::None => Some((local, sequence)),
                    Change::Download => {
                        let text = remote["text"].as_str()?;
                        if !text.is_empty() && text != local && text.len() <= MAX_CLIPBOARD_BYTES {
                            write_clipboard_text(text).ok()?;
                            Some((text.to_string(), sequence))
                        } else { Some((local, sequence)) }
                    }
                    Change::Upload => {
                        let body = serde_json::to_vec(&serde_json::json!({
                            "text":local, "sequence":sequence,
                        })).ok()?;
                        let ack = request(Some(&body))?;
                        if ack["applied"] != true { return None; }
                        Some((local, ack["sequence"].as_u64()?))
                    }
                }
            })();
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn clipboard_changes_exclude_old_contents_simultaneous_changes_and_echoes() {
        use super::{clipboard_change, Change};
        let last = Some(("before".into(), 42));
        assert_eq!(clipboard_change(None, "before", 42), Change::None);
        assert_eq!(clipboard_change(last.as_ref(), "new", 42), Change::Upload);
        assert_eq!(clipboard_change(last.as_ref(), "before", 43), Change::Download);
        assert_eq!(clipboard_change(last.as_ref(), "new", 43), Change::None);
        assert_eq!(clipboard_change(last.as_ref(), "before", 42), Change::None);
        assert_eq!(clipboard_change(last.as_ref(), "", 42), Change::None);
    }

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

    #[test]
    fn wayland_without_wl_clipboard_falls_back_to_x11_when_available() {
        let st_xclip = resolve_clipboard_status(true, true, false, true, true);
        assert_eq!(st_xclip.session_type, "wayland");
        assert_eq!(st_xclip.backend, "xclip");
        assert!(st_xclip.available);
        assert!(st_xclip
            .warning
            .as_deref()
            .is_some_and(|w| w.contains("xclip")));

        let st_xsel = resolve_clipboard_status(true, true, false, false, true);
        assert_eq!(st_xsel.session_type, "wayland");
        assert_eq!(st_xsel.backend, "xsel");
        assert!(st_xsel.available);
        assert!(st_xsel
            .warning
            .as_deref()
            .is_some_and(|w| w.contains("xsel")));

        let st_none = resolve_clipboard_status(true, false, false, true, true);
        assert_eq!(st_none.session_type, "wayland");
        assert_eq!(st_none.backend, "none");
        assert!(!st_none.available);
        assert!(st_none
            .warning
            .as_deref()
            .is_some_and(|w| w.contains("wl-clipboard")));

        let wl_ok = resolve_clipboard_status(true, false, true, false, false);
        assert_eq!(wl_ok.backend, "wl-clipboard");
        assert!(wl_ok.available);
        assert!(wl_ok.warning.is_none());

        let x11_ok = resolve_clipboard_status(false, true, false, true, false);
        assert_eq!(x11_ok.backend, "xclip");
        assert!(x11_ok.available);

        // GNOME Wayland or X11 without wl-clipboard/xclip/xsel falls back to built-in GTK3
        let wl_gtk = resolve_clipboard_status_with_gtk(true, true, false, false, false, true);
        assert_eq!(wl_gtk.session_type, "wayland");
        assert_eq!(wl_gtk.backend, "gtk3");
        assert!(wl_gtk.available);
        assert!(wl_gtk.warning.is_none());

        let x11_gtk = resolve_clipboard_status_with_gtk(false, true, false, false, false, true);
        assert_eq!(x11_gtk.session_type, "x11");
        assert_eq!(x11_gtk.backend, "gtk3");
        assert!(x11_gtk.available);
    }
}
