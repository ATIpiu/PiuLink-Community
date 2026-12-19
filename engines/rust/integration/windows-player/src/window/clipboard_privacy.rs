#![allow(dead_code)]

//! Non-blocking Windows clipboard probes: monotonic change sequence number and
//! password-manager privacy marker detection.
//!
//! Password managers (1Password, KeePassXC, Bitwarden, etc.) attach well-known
//! custom clipboard formats when copying secrets:
//! - `ExcludeClipboardContentFromMonitorProcessing`
//! - `CanIncludeInClipboardHistory`
//! - `Clipboard Viewer Ignore`
//!
//! When any of these marker formats is present, clipboard sync must refuse to
//! read or transmit the clipboard contents.

use std::time::Duration;

/// Windows clipboard monitor exclusion format (modern password managers / Cloud Clipboard).
pub const WIN_EXCLUDE_FROM_MONITOR_FORMAT: &str = "ExcludeClipboardContentFromMonitorProcessing";
/// Windows clipboard history opt-out format (Win10/11 Clipboard History & password managers).
pub const WIN_CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT: &str = "CanIncludeInClipboardHistory";
/// Legacy Windows clipboard viewer ignore convention.
pub const WIN_CLIPBOARD_VIEWER_IGNORE_FORMAT: &str = "Clipboard Viewer Ignore";

/// All Windows sensitive / password-manager clipboard marker format names.
pub const CLIPBOARD_PRIVACY_MARKER_FORMATS: [&str; 3] = [
    WIN_EXCLUDE_FROM_MONITOR_FORMAT,
    WIN_CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT,
    WIN_CLIPBOARD_VIEWER_IGNORE_FORMAT,
];

/// Recommended micro-timeout budget for pre-paste sync checks.
pub const PRE_PASTE_SYNC_BUDGET: Duration = Duration::from_millis(80);

/// Returns `true` if `name` matches any Windows sensitive clipboard marker format
/// (ASCII case-insensitive, matching Windows registered format semantics).
pub fn is_privacy_marker_format(name: &str) -> bool {
    let trimmed = name.trim();
    CLIPBOARD_PRIVACY_MARKER_FORMATS
        .iter()
        .any(|marker| marker.eq_ignore_ascii_case(trimmed))
}

/// Returns `true` if any format name in `formats` is a sensitive privacy marker.
pub fn contains_privacy_marker<'a>(formats: impl IntoIterator<Item = &'a str>) -> bool {
    formats.into_iter().any(is_privacy_marker_format)
}

/// Returns `Some(true)` if the OS clipboard sequence changed since `last_seen`,
/// `Some(false)` if unchanged, or `None` if sequence numbers are unavailable.
pub fn clipboard_changed_since(current: Option<u64>, last_seen: Option<u64>) -> Option<bool> {
    current.map(|seq| last_seen != Some(seq))
}

/// Reads the Windows global clipboard sequence number (`GetClipboardSequenceNumber`).
///
/// Zero-allocation and lock-free (does not call `OpenClipboard`). Returns `None`
/// if the desktop is inaccessible (API returns `0`).
pub fn system_clipboard_change_sequence() -> Option<u64> {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;

    let seq = unsafe { GetClipboardSequenceNumber() };
    (seq != 0).then_some(u64::from(seq))
}

/// Returns `true` when a `CanIncludeInClipboardHistory` payload represents `DWORD(0)`
/// (explicitly opted out of clipboard history / marked private). Non-zero values such
/// as `DWORD(1)` (set by Chromium, Edge, Electron, Office) mean allowed and return `false`.
pub fn is_can_include_in_clipboard_history_denied(payload: &[u8]) -> bool {
    if payload.len() >= std::mem::size_of::<u32>() {
        u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) == 0
    } else if !payload.is_empty() {
        payload.iter().all(|&b| b == 0)
    } else {
        false
    }
}

/// Probes whether the current Windows clipboard carries any sensitive privacy marker.
///
/// Presence-only checks are used for `ExcludeClipboardContentFromMonitorProcessing` and
/// `Clipboard Viewer Ignore`. For `CanIncludeInClipboardHistory`, per Microsoft's spec,
/// the clipboard is opened only when that format is present and treated as private solely
/// when its `DWORD` value is `0`.
pub fn system_clipboard_privacy_marked() -> bool {
    win_probe::privacy_marked()
}

/// Probes whether the current Windows clipboard contains at least one format.
///
/// Helps distinguish a truly emptied clipboard from non-text custom formats (e.g.
/// `CF_HDROP`, `OleSetClipboard`, or application-private formats).
pub fn system_clipboard_has_any_format() -> bool {
    win_probe::has_any_format()
}

mod win_probe {
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, CountClipboardFormats, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};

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

    fn presence_only_marker_ids() -> &'static [u32] {
        static IDS: OnceLock<Vec<u32>> = OnceLock::new();
        IDS.get_or_init(|| {
            [
                super::WIN_EXCLUDE_FROM_MONITOR_FORMAT,
                super::WIN_CLIPBOARD_VIEWER_IGNORE_FORMAT,
            ]
            .iter()
            .filter_map(|name| {
                let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
                let id = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
                (id != 0).then_some(id)
            })
            .collect()
        })
    }

    fn can_include_history_format_id() -> u32 {
        static ID: OnceLock<u32> = OnceLock::new();
        *ID.get_or_init(|| {
            let wide: Vec<u16> = super::WIN_CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
        })
    }

    pub(super) fn privacy_marked() -> bool {
        if presence_only_marker_ids()
            .iter()
            .any(|&id| unsafe { IsClipboardFormatAvailable(id) != 0 })
        {
            return true;
        }
        let history_id = can_include_history_format_id();
        if history_id == 0 || unsafe { IsClipboardFormatAvailable(history_id) == 0 } {
            return false;
        }
        unsafe {
            let mut opened = OpenClipboard(std::ptr::null_mut()) != 0;
            if !opened {
                std::thread::yield_now();
                opened = OpenClipboard(std::ptr::null_mut()) != 0;
            }
            if !opened {
                return false;
            }
            let _close_guard = ClipboardCloseGuard;
            let handle = GetClipboardData(history_id);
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
            super::is_can_include_in_clipboard_history_denied(slice)
        }
    }

    pub(super) fn has_any_format() -> bool {
        unsafe { CountClipboardFormats() > 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::is_can_include_in_clipboard_history_denied;

    #[test]
    fn can_include_in_clipboard_history_only_blocks_dword_zero() {
        assert!(is_can_include_in_clipboard_history_denied(&0u32.to_le_bytes()));
        assert!(!is_can_include_in_clipboard_history_denied(&1u32.to_le_bytes()));
        assert!(!is_can_include_in_clipboard_history_denied(&[]));
    }
}
