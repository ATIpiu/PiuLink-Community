use super::inventory::utc_rfc3339_plus_secs;
#[cfg(not(windows))]
use crate::clipboard::get_clipboard_text;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_CONCURRENT_CONNECTIONS: usize = 24;
pub const MAX_CONNECTIONS_PER_PEER: usize = 6;
pub(super) const DISPLAY_LEASE_TTL: Duration = Duration::from_secs(45);
pub(super) const MAX_HEADER_LINES: usize = 32;
pub(super) const MAX_HEADER_LINE_BYTES: usize = 4096;
pub(super) const MAX_HTTP_BODY_BYTES: usize = 8192;
pub(super) const MAX_CLIPBOARD_UTF16_UNITS: usize = 32 * 1024;
pub(super) const MAX_CLIPBOARD_BODY_BYTES: usize = MAX_CLIPBOARD_UTF16_UNITS * 6 + 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionResolution {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDisplayMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedVirtualDisplayInfo {
    pub device_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDisplay {
    pub capture_index: u32,
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub windows_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_output_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<CompanionBounds>,
    pub width: u32,
    pub height: u32,
    #[serde(rename = "refreshRate", alias = "refreshHz")]
    pub refresh_rate: u32,
    pub is_primary: bool,
    pub is_virtual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_percent: Option<u32>,
    #[serde(default)]
    pub scale_options: Vec<u32>,
    #[serde(default)]
    pub modes: Vec<CompanionDisplayMode>,
    #[serde(default)]
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInventoryResponse {
    pub version: u32,
    pub host_fingerprint: String,
    pub virtual_display_available: bool,
    #[serde(default)]
    pub exclusive_display: bool,
    #[serde(default)]
    pub supports_session_displays: bool,
    #[serde(default)]
    pub supports_session_output_keys: bool,
    #[serde(default)]
    pub supports_virtual_desktop_resize: bool,
    #[serde(default)]
    pub supports_window_gathering: bool,
    #[serde(default)]
    pub supports_display_scaling: bool,
    #[serde(default)]
    pub virtual_resolutions: Vec<CompanionResolution>,
    #[serde(default)]
    pub virtual_refresh_rates: Vec<u32>,
    #[serde(default)]
    pub observed_at: String,
    #[serde(default)]
    pub topology_epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_virtual_display: Option<ManagedVirtualDisplayInfo>,
    pub displays: Vec<CompanionDisplay>,
}

pub(super) struct ConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ConnectionGuard {
    pub(super) fn try_acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut cur = active.load(Ordering::Acquire);
        loop {
            if cur >= max {
                return None;
            }
            match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    return Some(Self {
                        active: active.clone(),
                    });
                }
                Err(next) => cur = next,
            }
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn canonical_peer_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}


#[derive(Clone)]
pub(crate) struct PeerConnectionLimiter {
    limit: usize,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

pub(crate) struct PeerSlotGuard {
    ip: IpAddr,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl PeerConnectionLimiter {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(crate) fn try_acquire(&self, ip: IpAddr) -> Option<PeerSlotGuard> {
        let ip = canonical_peer_ip(ip);
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let count = map.entry(ip).or_insert(0);
        if *count >= self.limit {
            return None;
        }
        *count += 1;
        Some(PeerSlotGuard {
            ip,
            active: self.active.clone(),
        })
    }

    #[cfg(test)]
    pub(super) fn active_for(&self, ip: IpAddr) -> usize {
        let ip = canonical_peer_ip(ip);
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&ip)
            .copied()
            .unwrap_or(0)
    }
}

impl Drop for PeerSlotGuard {
    fn drop(&mut self) {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = map.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ActiveDisplayLease {
    pub(super) owner: String,
    pub(super) expires_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClipboardFileEntry {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) modified_unix_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub(super) struct ClipboardSnapshotState {
    pub(super) sequence: u32,
    pub(super) text: Option<String>,
    pub(super) files: Vec<ClipboardFileEntry>,
    pub(super) updated_at: String,
}

impl Default for ClipboardSnapshotState {
    fn default() -> Self {
        Self {
            sequence: 1,
            text: None,
            files: Vec::new(),
            updated_at: utc_rfc3339_plus_secs(0),
        }
    }
}

pub(super) fn default_microphone_backends() -> Vec<String> {
    crate::microphone::available_microphone_backends()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardReadOutcome {
    Text(Option<String>),
    PrivacyBlocked,
}

#[cfg(windows)]
const PRESENCE_ONLY_PRIVACY_FORMATS: &[&str] = &[
    "ExcludeClipboardContentFromMonitorProcessing",
    "Clipboard Viewer Ignore",
];

#[cfg(windows)]
const CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT: &str = "CanIncludeInClipboardHistory";

pub(crate) fn is_can_include_in_clipboard_history_denied(payload: &[u8]) -> bool {
    if payload.len() >= std::mem::size_of::<u32>() {
        u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) == 0
    } else if !payload.is_empty() {
        payload.iter().all(|&b| b == 0)
    } else {
        false
    }
}

#[cfg(windows)]
unsafe fn open_windows_clipboard_with_retry() -> bool {
    use windows_sys::Win32::System::DataExchange::OpenClipboard;
    for attempt in 0..5 {
        if OpenClipboard(std::ptr::null_mut()) != 0 {
            return true;
        }
        if attempt == 0 {
            std::thread::yield_now();
        } else {
            std::thread::sleep(Duration::from_millis(15));
        }
    }
    false
}

/// Checks Windows clipboard privacy markers while the caller ALREADY holds the
/// Win32 `OpenClipboard` lock, eliminating any TOCTOU window between privacy
/// inspection and reading `CF_UNICODETEXT` / `CF_HDROP`.
#[cfg(windows)]
unsafe fn is_windows_clipboard_privacy_blocked_locked() -> bool {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::DataExchange::{
        GetClipboardData, IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

    struct GlobalUnlockGuard(HANDLE);
    impl Drop for GlobalUnlockGuard {
        fn drop(&mut self) {
            unsafe {
                GlobalUnlock(self.0);
            }
        }
    }

    static PRESENCE_IDS: OnceLock<Vec<u32>> = OnceLock::new();
    let presence_ids = PRESENCE_IDS.get_or_init(|| {
        PRESENCE_ONLY_PRIVACY_FORMATS
            .iter()
            .filter_map(|name| {
                let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
                let id = RegisterClipboardFormatW(wide.as_ptr());
                (id != 0).then_some(id)
            })
            .collect()
    });
    if presence_ids
        .iter()
        .any(|&fmt| IsClipboardFormatAvailable(fmt) != 0)
    {
        return true;
    }

    static HISTORY_ID: OnceLock<u32> = OnceLock::new();
    let history_fmt = *HISTORY_ID.get_or_init(|| {
        let wide: Vec<u16> = CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        RegisterClipboardFormatW(wide.as_ptr())
    });
    if history_fmt == 0 || IsClipboardFormatAvailable(history_fmt) == 0 {
        return false;
    }

    let handle = GetClipboardData(history_fmt);
    if handle.is_null() {
        return false;
    }
    let byte_size = GlobalSize(handle);
    if byte_size == 0 {
        return false;
    }
    let ptr = GlobalLock(handle) as *const u8;
    if ptr.is_null() {
        return false;
    }
    let _unlock_guard = GlobalUnlockGuard(handle);
    let slice = std::slice::from_raw_parts(ptr, byte_size.min(16));
    is_can_include_in_clipboard_history_denied(slice)
}

#[cfg(test)]
mod privacy_format_tests {
    use super::is_can_include_in_clipboard_history_denied;

    #[test]
    fn can_include_in_clipboard_history_only_blocks_dword_zero() {
        assert!(is_can_include_in_clipboard_history_denied(&0u32.to_le_bytes()));
        assert!(!is_can_include_in_clipboard_history_denied(&1u32.to_le_bytes()));
        assert!(!is_can_include_in_clipboard_history_denied(&[]));
    }
}

pub(super) fn read_os_clipboard_with_checker<P, R>(
    is_privacy_blocked: P,
    read_text: R,
) -> anyhow::Result<ClipboardReadOutcome>
where
    P: FnOnce() -> bool,
    R: FnOnce() -> anyhow::Result<Option<String>>,
{
    if is_privacy_blocked() {
        return Ok(ClipboardReadOutcome::PrivacyBlocked);
    }
    read_text().map(ClipboardReadOutcome::Text)
}

#[cfg(windows)]
pub(super) fn read_os_clipboard_with_privacy_check() -> anyhow::Result<ClipboardReadOutcome> {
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
        // Acquire a single OpenClipboard lock for both privacy-marker inspection and
        // CF_UNICODETEXT read so no TOCTOU window exists between the two checks.
        if !open_windows_clipboard_with_retry() {
            anyhow::bail!("Failed to open Windows clipboard.");
        }
        let _close_guard = ClipboardCloseGuard;

        if is_windows_clipboard_privacy_blocked_locked() {
            return Ok(ClipboardReadOutcome::PrivacyBlocked);
        }

        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Ok(ClipboardReadOutcome::Text(None));
        }

        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return Ok(ClipboardReadOutcome::Text(None));
        }
        let byte_size = GlobalSize(handle);
        let max_units = (byte_size / std::mem::size_of::<u16>())
            .min(crate::clipboard::MAX_CLIPBOARD_TEXT_BYTES / 2);
        if max_units == 0 {
            return Ok(ClipboardReadOutcome::Text(None));
        }
        let ptr = GlobalLock(handle) as *const u16;
        if ptr.is_null() {
            return Ok(ClipboardReadOutcome::Text(None));
        }
        let _unlock_guard = GlobalUnlockGuard(handle);

        let mut len = 0usize;
        while len < max_units && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let mut text = String::from_utf16_lossy(slice);
        if text.len() > crate::clipboard::MAX_CLIPBOARD_TEXT_BYTES {
            let mut end = crate::clipboard::MAX_CLIPBOARD_TEXT_BYTES;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
        }
        Ok(ClipboardReadOutcome::Text(Some(text)))
    }
}

#[cfg(not(windows))]
pub(super) fn read_os_clipboard_with_privacy_check() -> anyhow::Result<ClipboardReadOutcome> {
    read_os_clipboard_with_checker(|| false, get_clipboard_text)
}

#[cfg(windows)]
pub(super) fn read_os_clipboard_files() -> Vec<std::path::PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable,
    };
    use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};

    const CF_HDROP_ID: u32 = 15;

    struct ClipboardCloseGuard;
    impl Drop for ClipboardCloseGuard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    unsafe {
        if !open_windows_clipboard_with_retry() {
            return Vec::new();
        }
        let _close_guard = ClipboardCloseGuard;

        if is_windows_clipboard_privacy_blocked_locked() {
            return Vec::new();
        }
        if IsClipboardFormatAvailable(CF_HDROP_ID) == 0 {
            return Vec::new();
        }
        let mut paths = Vec::new();
        let handle = GetClipboardData(CF_HDROP_ID);
        if !handle.is_null() {
            let hdrop = handle as HDROP;
            let count = DragQueryFileW(hdrop, u32::MAX, std::ptr::null_mut(), 0);
            for i in 0..count.min(256) {
                let len = DragQueryFileW(hdrop, i, std::ptr::null_mut(), 0);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len as usize + 1];
                let copied = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as u32);
                if copied > 0 {
                    let s = OsString::from_wide(&buf[..copied as usize]);
                    paths.push(std::path::PathBuf::from(s));
                }
            }
        }
        paths
    }
}

#[cfg(not(windows))]
pub(super) fn read_os_clipboard_files() -> Vec<std::path::PathBuf> {
    Vec::new()
}

/// Cancels an in-progress remote Explorer drag (`Esc`) and copies the active selection (`Ctrl+C`)
/// so the Host clipboard holds the dragged file(s) for on-demand virtual drag-out.
#[cfg(windows)]
pub(super) fn trigger_remote_drag_out_copy() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL,
        VK_ESCAPE,
    };

    let make_key = |vk: u16, up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };

    unsafe {
        // 1. Cancel the active OLE drag in Explorer without dropping/moving the item.
        let esc = [make_key(VK_ESCAPE, false), make_key(VK_ESCAPE, true)];
        SendInput(
            esc.len() as u32,
            esc.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
    std::thread::sleep(Duration::from_millis(45));
    unsafe {
        // 2. Copy the currently selected item(s) to the OS clipboard as CF_HDROP.
        const VK_C: u16 = 0x43;
        let copy = [
            make_key(VK_CONTROL, false),
            make_key(VK_C, false),
            make_key(VK_C, true),
            make_key(VK_CONTROL, true),
        ];
        SendInput(
            copy.len() as u32,
            copy.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(not(windows))]
pub(super) fn trigger_remote_drag_out_copy() {}

pub(super) fn is_valid_clipboard_text(text: &str) -> bool {
    !text.contains('\0')
        && text
            .encode_utf16()
            .take(MAX_CLIPBOARD_UTF16_UNITS + 1)
            .count()
            <= MAX_CLIPBOARD_UTF16_UNITS
}

/// Owner's interactive approval decision for an untrusted client connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Allow this connection and persist permanent device trust.
    Trust,
    /// Allow this single connection (issue a launch permit) without saving permanent trust.
    AllowOnce,
    /// Deny the connection.
    Deny,
}

/// Bidirectional stream passed to `/v1/terminal/*` handlers.
pub trait TerminalHttpStream: Read + Write {
    /// Configure the underlying socket for full-duplex low-latency binary framing.
    fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()>;

    /// Configure the underlying socket for low-latency microphone PCM framing.
    fn set_microphone_streaming_mode(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Parsed HTTP request forwarded to the `/v1/terminal/*` handler.
pub struct TerminalHttpRequest<'a> {
    pub method: &'a str,
    pub raw_target: &'a str,
    pub headers: &'a HashMap<String, String>,
    pub body: Vec<u8>,
    pub initial_stream_bytes: Vec<u8>,
    pub peer_fingerprint: Option<&'a str>,
}

pub type TerminalRouteHandler = Arc<
    dyn Fn(TerminalHttpRequest<'_>, &mut dyn TerminalHttpStream) -> std::io::Result<()>
        + Send
        + Sync,
>;


