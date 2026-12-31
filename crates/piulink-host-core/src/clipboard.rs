//! Cross-platform clipboard integration (Win32 `CF_UNICODETEXT` and Linux Wayland/X11).

use anyhow::{bail, Result};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

pub(crate) const MAX_CLIPBOARD_TEXT_BYTES: usize = 1024 * 1024;

/// Default suppression window for remote clipboard write echo/loop prevention.
pub const REMOTE_WRITE_SUPPRESSION_WINDOW: Duration = Duration::from_millis(500);

/// Metadata for the latest remote clipboard write applied to this host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteWriteEntry {
    pub source_peer_fp: String,
    pub sha256_digest: [u8; 32],
    pub written_at: Instant,
}

/// Lightweight loop-prevention cache recording the latest remote clipboard write
/// `(source_peer_fp, sha256_digest, Instant)` with a configurable suppression window
/// (500ms by default) so multi-client and echo writes do not loop infinitely.
#[derive(Debug, Clone)]
pub struct ClipboardLoopGuard {
    latest: Option<RemoteWriteEntry>,
    window: Duration,
}

impl Default for ClipboardLoopGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl ClipboardLoopGuard {
    pub fn new() -> Self {
        Self {
            latest: None,
            window: REMOTE_WRITE_SUPPRESSION_WINDOW,
        }
    }

    pub fn with_window(window: Duration) -> Self {
        Self {
            latest: None,
            window,
        }
    }

    pub fn digest_payload(payload: &[u8]) -> [u8; 32] {
        let mut hasher = Sha256::new();
        hasher.update(payload);
        let digest = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        out
    }

    pub fn record_remote_write(&mut self, source_peer_fp: impl Into<String>, payload: &[u8]) {
        self.record_remote_write_at(source_peer_fp, payload, Instant::now());
    }

    pub fn record_remote_write_at(
        &mut self,
        source_peer_fp: impl Into<String>,
        payload: &[u8],
        now: Instant,
    ) {
        self.latest = Some(RemoteWriteEntry {
            source_peer_fp: source_peer_fp.into(),
            sha256_digest: Self::digest_payload(payload),
            written_at: now,
        });
    }

    /// Returns `true` if `payload` matches the latest remote write's SHA-256 digest
    /// within the suppression window.
    pub fn should_suppress_echo(&self, payload: &[u8]) -> bool {
        self.should_suppress_echo_at(payload, Instant::now())
    }

    pub fn should_suppress_echo_at(&self, payload: &[u8], now: Instant) -> bool {
        let Some(entry) = &self.latest else {
            return false;
        };
        if now.saturating_duration_since(entry.written_at) >= self.window {
            return false;
        }
        entry.sha256_digest == Self::digest_payload(payload)
    }

    /// Returns `true` if broadcasting `payload` back to `target_peer_fp` should be
    /// suppressed because it echoes the latest remote write from that same peer within
    /// the suppression window.
    pub fn should_suppress_for_peer(&self, target_peer_fp: &str, payload: &[u8]) -> bool {
        self.should_suppress_for_peer_at(target_peer_fp, payload, Instant::now())
    }

    pub fn should_suppress_for_peer_at(
        &self,
        target_peer_fp: &str,
        payload: &[u8],
        now: Instant,
    ) -> bool {
        let Some(entry) = &self.latest else {
            return false;
        };
        if now.saturating_duration_since(entry.written_at) >= self.window {
            return false;
        }
        entry.source_peer_fp.eq_ignore_ascii_case(target_peer_fp)
            && entry.sha256_digest == Self::digest_payload(payload)
    }

    pub fn latest(&self) -> Option<&RemoteWriteEntry> {
        self.latest.as_ref()
    }

    pub fn clear(&mut self) {
        self.latest = None;
    }
}

/// Sets the system clipboard text.
pub fn set_clipboard_text(text: &str) -> Result<()> {
    if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
        bail!("Clipboard payload exceeds maximum allowed size.");
    }
    #[cfg(windows)]
    {
        set_windows_clipboard_text(text)
    }
    #[cfg(target_os = "linux")]
    {
        set_linux_clipboard_text(text)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = text;
        bail!("Clipboard write is unsupported on this platform.");
    }
}

/// Reads the current system clipboard text if present.
pub fn get_clipboard_text() -> Result<Option<String>> {
    #[cfg(windows)]
    {
        get_windows_clipboard_text()
    }
    #[cfg(target_os = "linux")]
    {
        get_linux_clipboard_text()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        bail!("Clipboard read is unsupported on this platform.")
    }
}

#[cfg(windows)]
fn open_clipboard_with_retry() -> bool {
    use windows_sys::Win32::System::DataExchange::OpenClipboard;
    for _ in 0..5 {
        if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    false
}

#[cfg(windows)]
fn set_windows_clipboard_text(text: &str) -> Result<()> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            bail!("GlobalAlloc failed for clipboard buffer.");
        }
        let locked = GlobalLock(hmem) as *mut u16;
        if locked.is_null() {
            GlobalFree(hmem);
            bail!("GlobalLock failed for clipboard buffer.");
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), locked, wide.len());
        GlobalUnlock(hmem);

        if !open_clipboard_with_retry() {
            GlobalFree(hmem);
            bail!("Failed to open Windows clipboard.");
        }

        if EmptyClipboard() == 0 {
            CloseClipboard();
            GlobalFree(hmem);
            bail!("Failed to empty Windows clipboard.");
        }

        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            CloseClipboard();
            GlobalFree(hmem);
            bail!("SetClipboardData(CF_UNICODETEXT) failed.");
        }
        // Ownership of `hmem` transfers to the OS after SetClipboardData succeeds.
        CloseClipboard();
    }
    Ok(())
}

fn bounded_utf16_prefix(units: &[u16]) -> &[u16] {
    let end = units.iter().position(|&ch| ch == 0).unwrap_or(units.len());
    &units[..end]
}

#[cfg(windows)]
fn get_windows_clipboard_text() -> Result<Option<String>> {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    struct ClipboardCloseGuard;
    impl Drop for ClipboardCloseGuard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    struct GlobalUnlockGuard(HANDLE);
    impl Drop for GlobalUnlockGuard {
        fn drop(&mut self) {
            unsafe {
                GlobalUnlock(self.0);
            }
        }
    }

    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Ok(None);
        }
        if !open_clipboard_with_retry() {
            bail!("Failed to open Windows clipboard.");
        }
        let _close_guard = ClipboardCloseGuard;

        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return Ok(None);
        }
        let byte_size = GlobalSize(handle);
        let max_units = (byte_size / std::mem::size_of::<u16>()).min(MAX_CLIPBOARD_TEXT_BYTES / 2);
        if max_units == 0 {
            return Ok(None);
        }
        let ptr = GlobalLock(handle) as *const u16;
        if ptr.is_null() {
            return Ok(None);
        }
        let _unlock_guard = GlobalUnlockGuard(handle);

        let mut len = 0usize;
        while len < max_units && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let mut text = String::from_utf16_lossy(bounded_utf16_prefix(slice));
        if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
            let mut end = MAX_CLIPBOARD_TEXT_BYTES;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        Ok(Some(text))
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinuxClipboardBackend {
    WlClipboard,
    Xclip,
    Xsel,
    None,
}

#[cfg(any(target_os = "linux", test))]
fn resolve_linux_clipboard_backend(
    is_wayland: bool,
    has_x11: bool,
    has_wl_clipboard: bool,
    has_xclip: bool,
    has_xsel: bool,
) -> LinuxClipboardBackend {
    if is_wayland && has_wl_clipboard {
        return LinuxClipboardBackend::WlClipboard;
    }
    // On Wayland without wl-clipboard, fall back to XWayland X11 utilities when available.
    if has_x11 && has_xclip {
        return LinuxClipboardBackend::Xclip;
    }
    if has_x11 && has_xsel {
        return LinuxClipboardBackend::Xsel;
    }
    LinuxClipboardBackend::None
}

#[cfg(any(target_os = "linux", test))]
fn normalize_wl_paste_bytes(raw: &[u8], used_no_newline: bool) -> &[u8] {
    if used_no_newline {
        raw
    } else {
        raw.strip_suffix(b"\n").unwrap_or(raw)
    }
}

#[cfg(any(target_os = "linux", test))]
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

#[cfg(target_os = "linux")]
fn which_exists(bin: &str) -> bool {
    std::process::Command::new("sh")
        .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(target_os = "linux")]
fn detect_linux_clipboard_backend() -> (LinuxClipboardBackend, bool, bool) {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let has_x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    let has_wl = which_exists("wl-copy") && which_exists("wl-paste");
    let has_xclip = which_exists("xclip");
    let has_xsel = which_exists("xsel");
    let backend = resolve_linux_clipboard_backend(is_wayland, has_x11, has_wl, has_xclip, has_xsel);
    (backend, is_wayland, has_x11)
}

#[cfg(any(target_os = "linux", test))]
fn linux_clipboard_missing_backend_message(is_wayland: bool, has_x11: bool, op: &str) -> String {
    if is_wayland {
        "Wayland session detected without wl-clipboard (wl-copy/wl-paste); install it with: sudo apt install wl-clipboard"
            .to_string()
    } else if has_x11 {
        "X11 session detected without xclip or xsel; install it with: sudo apt install xclip"
            .to_string()
    } else {
        format!("No graphical Wayland/X11 display session detected for clipboard {op}")
    }
}

#[cfg(target_os = "linux")]
fn set_linux_clipboard_text(text: &str) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let (backend, is_wayland, has_x11) = detect_linux_clipboard_backend();
    match backend {
        LinuxClipboardBackend::WlClipboard => {
            if text.is_empty() {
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
                stdin.write_all(text.as_bytes())?;
            }
            let exit = child.wait()?;
            if !exit.success() {
                bail!("wl-copy exited with {exit}");
            }
            Ok(())
        }
        LinuxClipboardBackend::Xclip | LinuxClipboardBackend::Xsel => {
            let (program, args): (&str, &[&str]) = if backend == LinuxClipboardBackend::Xclip {
                ("xclip", &["-selection", "clipboard", "-i"])
            } else {
                ("xsel", &["--clipboard", "--input"])
            };
            let mut child = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(text.as_bytes())?;
            }
            let exit = child.wait()?;
            if !exit.success() {
                bail!("{program} exited with {exit}");
            }
            Ok(())
        }
        LinuxClipboardBackend::None => {
            bail!(
                "{}",
                linux_clipboard_missing_backend_message(is_wayland, has_x11, "write")
            );
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn is_wl_paste_empty_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("nothing is copied") || lower.contains("no selection")
}

#[cfg(any(target_os = "linux", test))]
fn is_wl_paste_no_suitable_type_stderr(stderr: &str) -> bool {
    stderr.to_ascii_lowercase().contains("no suitable type")
}

#[cfg(any(target_os = "linux", test))]
fn is_xclip_empty_or_missing_target_stderr(stderr: &str) -> bool {
    let trimmed = stderr.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.contains("target") && lower.contains("not available")
}

#[cfg(target_os = "linux")]
fn get_linux_clipboard_text() -> Result<Option<String>> {
    use std::process::{Command, Stdio};

    let (backend, is_wayland, has_x11) = detect_linux_clipboard_backend();
    match backend {
        LinuxClipboardBackend::WlClipboard => {
            let attempts: &[(&[&str], bool)] = &[
                (&["--no-newline", "--type", "text/plain;charset=utf-8"], true),
                (&["--no-newline", "--type", "text/plain"], true),
                (&["--type", "text/plain;charset=utf-8"], false),
                (&["--type", "text/plain"], false),
            ];
            let mut last_err = String::new();
            let mut saw_no_suitable_type = false;
            for (args, used_no_newline) in attempts {
                let out = Command::new("wl-paste")
                    .args(*args)
                    .stdin(Stdio::null())
                    .output()?;
                if out.status.success() {
                    let normalized = normalize_wl_paste_bytes(&out.stdout, *used_no_newline);
                    return Ok(Some(truncate_utf8_bytes(normalized, MAX_CLIPBOARD_TEXT_BYTES)));
                }
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if is_wl_paste_empty_stderr(&stderr) {
                    return Ok(None);
                }
                if is_wl_paste_no_suitable_type_stderr(&stderr) {
                    saw_no_suitable_type = true;
                }
                last_err = format!("wl-paste {:?} exited with {} ({stderr})", args, out.status);
            }
            if saw_no_suitable_type {
                return Ok(None);
            }
            bail!("{last_err}");
        }
        LinuxClipboardBackend::Xclip => {
            let attempts: &[&[&str]] = &[
                &["-selection", "clipboard", "-t", "UTF8_STRING", "-o"],
                &["-selection", "clipboard", "-o"],
            ];
            let mut last_err = String::new();
            let mut all_empty_or_missing_target = true;
            for args in attempts {
                let out = Command::new("xclip")
                    .args(*args)
                    .stdin(Stdio::null())
                    .output()?;
                if out.status.success() {
                    return Ok(Some(truncate_utf8_bytes(&out.stdout, MAX_CLIPBOARD_TEXT_BYTES)));
                }
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if !is_xclip_empty_or_missing_target_stderr(&stderr) {
                    all_empty_or_missing_target = false;
                }
                last_err = format!("xclip {:?} exited with {} ({stderr})", args, out.status);
            }
            if all_empty_or_missing_target {
                return Ok(None);
            }
            bail!("{last_err}");
        }
        LinuxClipboardBackend::Xsel => {
            let out = Command::new("xsel")
                .args(["--clipboard", "--output"])
                .stdin(Stdio::null())
                .output()?;
            if !out.status.success() {
                bail!("xsel exited with {}", out.status);
            }
            Ok(Some(truncate_utf8_bytes(&out.stdout, MAX_CLIPBOARD_TEXT_BYTES)))
        }
        LinuxClipboardBackend::None => {
            bail!(
                "{}",
                linux_clipboard_missing_backend_message(is_wayland, has_x11, "read")
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_oversized_clipboard_payload() {
        let huge = "a".repeat(MAX_CLIPBOARD_TEXT_BYTES + 1);
        assert!(set_clipboard_text(&huge).is_err());
    }

    #[test]
    fn bounded_utf16_prefix_handles_non_nul_terminated_and_nul_terminated_buffers() {
        let non_terminated = [b'P' as u16, b'i' as u16, b'u' as u16];
        assert_eq!(
            String::from_utf16_lossy(bounded_utf16_prefix(&non_terminated)),
            "Piu"
        );
        let terminated = [b'H' as u16, b'i' as u16, 0, b'X' as u16];
        assert_eq!(
            String::from_utf16_lossy(bounded_utf16_prefix(&terminated)),
            "Hi"
        );
    }

    #[test]
    fn linux_clipboard_backend_selection_matches_client_rules() {
        // Wayland without wl-clipboard falls back to XWayland X11 utilities when available.
        assert_eq!(
            resolve_linux_clipboard_backend(true, true, false, true, true),
            LinuxClipboardBackend::Xclip
        );
        assert_eq!(
            resolve_linux_clipboard_backend(true, true, false, false, true),
            LinuxClipboardBackend::Xsel
        );
        // Pure Wayland without wl-clipboard and without X11 returns None.
        assert_eq!(
            resolve_linux_clipboard_backend(true, false, false, true, true),
            LinuxClipboardBackend::None
        );
        assert_eq!(
            resolve_linux_clipboard_backend(true, false, true, false, false),
            LinuxClipboardBackend::WlClipboard
        );
        assert_eq!(
            resolve_linux_clipboard_backend(false, true, false, true, true),
            LinuxClipboardBackend::Xclip
        );
        assert_eq!(
            resolve_linux_clipboard_backend(false, true, false, false, true),
            LinuxClipboardBackend::Xsel
        );
        assert_eq!(
            resolve_linux_clipboard_backend(false, false, true, true, true),
            LinuxClipboardBackend::None
        );
    }

    #[test]
    fn linux_wl_paste_normalization_and_utf8_truncation() {
        assert_eq!(normalize_wl_paste_bytes(b"hello\n", true), b"hello\n");
        assert_eq!(normalize_wl_paste_bytes(b"hello\n", false), b"hello");
        assert_eq!(normalize_wl_paste_bytes(b"hello\n\n", false), b"hello\n");
        let sample = "你好世界🚀";
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 5), "你");
        assert_eq!(truncate_utf8_bytes(sample.as_bytes(), 14), "你好世界");
    }

    #[test]
    fn linux_clipboard_stderr_classification_handles_empty_and_non_text() {
        assert!(is_wl_paste_empty_stderr("Nothing is copied"));
        assert!(is_wl_paste_empty_stderr("No selection"));
        assert!(!is_wl_paste_empty_stderr("Failed to connect to compositor"));

        assert!(is_wl_paste_no_suitable_type_stderr("No suitable type of content copied"));
        assert!(!is_wl_paste_no_suitable_type_stderr("Nothing is copied"));

        assert!(is_xclip_empty_or_missing_target_stderr(""));
        assert!(is_xclip_empty_or_missing_target_stderr("   "));
        assert!(is_xclip_empty_or_missing_target_stderr("Error: target UTF8_STRING not available"));
        assert!(is_xclip_empty_or_missing_target_stderr("Error: target STRING not available"));
        assert!(!is_xclip_empty_or_missing_target_stderr("Error: Can't open display: :99"));
    }

    #[test]
    fn linux_clipboard_missing_backend_messages_include_install_hints() {
        let wayland_msg = linux_clipboard_missing_backend_message(true, true, "read");
        assert!(
            wayland_msg.contains("sudo apt install wl-clipboard"),
            "expected Wayland install hint, got: {wayland_msg}"
        );

        let x11_msg = linux_clipboard_missing_backend_message(false, true, "write");
        assert!(
            x11_msg.contains("sudo apt install xclip"),
            "expected X11 install hint, got: {x11_msg}"
        );

        let headless_msg = linux_clipboard_missing_backend_message(false, false, "read");
        assert!(headless_msg.contains("No graphical Wayland/X11 display session"));
    }

    #[test]
    fn clipboard_loop_guard_suppresses_echo_within_500ms_window_only() {
        let mut guard = ClipboardLoopGuard::new();
        let t0 = Instant::now();
        assert!(!guard.should_suppress_echo_at(b"hello", t0));

        guard.record_remote_write_at("AA11BB22", b"hello", t0);
        assert_eq!(
            guard.latest().map(|e| e.source_peer_fp.as_str()),
            Some("AA11BB22")
        );

        // Same payload within 500ms is suppressed.
        assert!(guard.should_suppress_echo_at(b"hello", t0 + Duration::from_millis(100)));
        assert!(guard.should_suppress_echo_at(b"hello", t0 + Duration::from_millis(499)));

        // Different payload within 500ms is NOT suppressed.
        assert!(!guard.should_suppress_echo_at(b"world", t0 + Duration::from_millis(100)));

        // Identical payload at/after 500ms window expiry is NOT suppressed.
        assert!(!guard.should_suppress_echo_at(b"hello", t0 + Duration::from_millis(500)));
        assert!(!guard.should_suppress_echo_at(b"hello", t0 + Duration::from_millis(750)));
    }

    #[test]
    fn clipboard_loop_guard_peer_suppression_isolates_origin_peer() {
        let mut guard = ClipboardLoopGuard::new();
        let t0 = Instant::now();
        guard.record_remote_write_at("PEER_A_FP", b"shared-text", t0);

        // Origin peer (case-insensitive) is suppressed within window.
        assert!(guard.should_suppress_for_peer_at(
            "peer_a_fp",
            b"shared-text",
            t0 + Duration::from_millis(200)
        ));
        // Another connected peer is NOT suppressed so multi-device sync can fan out.
        assert!(!guard.should_suppress_for_peer_at(
            "PEER_B_FP",
            b"shared-text",
            t0 + Duration::from_millis(200)
        ));
        // After window expires, origin peer is no longer suppressed.
        assert!(!guard.should_suppress_for_peer_at(
            "PEER_A_FP",
            b"shared-text",
            t0 + Duration::from_millis(500)
        ));

        guard.clear();
        assert!(guard.latest().is_none());
        assert!(!guard.should_suppress_echo_at(b"shared-text", t0 + Duration::from_millis(50)));
    }
}
