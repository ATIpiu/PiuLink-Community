use std::{ptr, slice, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND},
    System::{
        DataExchange::{
            CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
            IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
        },
        Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
    },
};
use zeroize::Zeroize;

const UNICODE_TEXT: u32 = 13;
const MAXIMUM_UNITS: usize = 32 * 1024;
const MAXIMUM_LOCAL_COPY_UNITS: usize = 512 * 1024;

const PRESENCE_ONLY_PRIVACY_FORMATS: [&str; 2] = [
    "ExcludeClipboardContentFromMonitorProcessing",
    "Clipboard Viewer Ignore",
];
const CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT: &str = "CanIncludeInClipboardHistory";

pub struct Snapshot {
    pub sequence: u32,
    pub text: Option<String>,
    pub applied: bool,
}

struct ClipboardLock;

impl Drop for ClipboardLock {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

pub(crate) unsafe fn read_text(owner: HWND) -> Option<String> {
    if owner.is_null() || OpenClipboard(owner) == 0 {
        return None;
    }
    let _locked = ClipboardLock;
    read()
}

/// Write explicit user-initiated text (e.g. log copy) to the clipboard with a higher size cap.
pub unsafe fn write_local_text(owner: HWND, text: &str) -> bool {
    if owner.is_null() || OpenClipboard(owner) == 0 {
        return false;
    }
    let _locked = ClipboardLock;
    write_bounded(text, MAXIMUM_LOCAL_COPY_UNITS)
}

pub unsafe fn exchange(
    owner: HWND,
    expected: Option<u32>,
    incoming: Option<&str>,
) -> Option<Snapshot> {
    exchange_with_privacy(owner, expected, incoming, false)
}

/// Exchange clipboard contents while optionally enforcing privacy marker checks
/// *inside* the `OpenClipboard` lock to avoid TOCTOU password leakage.
pub unsafe fn exchange_with_privacy(
    owner: HWND,
    expected: Option<u32>,
    incoming: Option<&str>,
    privacy_filter: bool,
) -> Option<Snapshot> {
    if owner.is_null() || OpenClipboard(owner) == 0 {
        return None;
    }
    let _locked = ClipboardLock;
    let sequence = GetClipboardSequenceNumber();
    if privacy_filter && privacy_marked_while_open() {
        return Some(Snapshot {
            sequence,
            text: None,
            applied: false,
        });
    }
    if let (Some(expected), Some(incoming)) = (expected, incoming) {
        if expected == sequence {
            return write_bounded(incoming, MAXIMUM_UNITS).then(|| Snapshot {
                sequence: GetClipboardSequenceNumber(),
                text: None,
                applied: true,
            });
        }
    }
    let text = if expected.is_some_and(|expected| expected != sequence) {
        read()
    } else {
        None
    };
    Some(Snapshot {
        sequence,
        text,
        applied: false,
    })
}

fn is_history_denied(payload: &[u8]) -> bool {
    if payload.len() >= size_of::<u32>() {
        u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]) == 0
    } else if !payload.is_empty() {
        payload.iter().all(|&b| b == 0)
    } else {
        false
    }
}

/// Must only be called while holding an active `OpenClipboard` lock.
/// Uses fail-closed semantics if `CanIncludeInClipboardHistory` is present but unreadable.
unsafe fn privacy_marked_while_open() -> bool {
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
        .any(|&id| IsClipboardFormatAvailable(id) != 0)
    {
        return true;
    }

    static HISTORY_ID: OnceLock<u32> = OnceLock::new();
    let history_id = *HISTORY_ID.get_or_init(|| {
        let wide: Vec<u16> = CAN_INCLUDE_IN_CLIPBOARD_HISTORY_FORMAT
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        RegisterClipboardFormatW(wide.as_ptr())
    });
    if history_id == 0 || IsClipboardFormatAvailable(history_id) == 0 {
        return false;
    }
    let handle = GetClipboardData(history_id);
    if handle.is_null() {
        return true; // fail-closed
    }
    let byte_size = GlobalSize(handle);
    if byte_size == 0 {
        return true; // fail-closed
    }
    let ptr = GlobalLock(handle) as *const u8;
    if ptr.is_null() {
        return true; // fail-closed
    }
    let denied = is_history_denied(slice::from_raw_parts(ptr, byte_size.min(16)));
    GlobalUnlock(handle);
    denied
}

unsafe fn read() -> Option<String> {
    let data = GetClipboardData(UNICODE_TEXT);
    if data.is_null() {
        return None;
    }
    let size = (GlobalSize(data) / size_of::<u16>()).min(MAXIMUM_UNITS + 1);
    let bytes = GlobalLock(data).cast::<u16>();
    if bytes.is_null() {
        return None;
    }
    let contents = decode(slice::from_raw_parts(bytes, size));
    GlobalUnlock(data);
    contents
}

fn decode(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&value| value == 0)?;
    (end <= MAXIMUM_UNITS)
        .then(|| String::from_utf16(&units[..end]).ok())
        .flatten()
}

unsafe fn write_bounded(text: &str, max_units: usize) -> bool {
    let mut units: Vec<_> = text.encode_utf16().take(max_units + 1).collect();
    if units.len() > max_units || units.contains(&0) {
        units.zeroize();
        return false;
    }
    units.push(0);
    let memory = GlobalAlloc(GMEM_MOVEABLE, units.len() * size_of::<u16>());
    if memory.is_null() {
        units.zeroize();
        return false;
    }
    let output = GlobalLock(memory).cast::<u16>();
    if output.is_null() {
        units.zeroize();
        GlobalFree(memory);
        return false;
    }
    ptr::copy_nonoverlapping(units.as_ptr(), output, units.len());
    units.zeroize();
    GlobalUnlock(memory);
    if EmptyClipboard() != 0 && !SetClipboardData(UNICODE_TEXT, memory).is_null() {
        return true; // The system now owns the allocated text.
    }
    GlobalFree(memory);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bounded_terminated_unicode_text_is_copied() {
        assert_eq!(decode(&[0x4e2d, 0x6587, 0]).as_deref(), Some("中文"));
        assert_eq!(decode(&[0xd800, 0]), None);
        assert_eq!(decode(&[1, 2]), None);
        let mut excessive = vec![1; MAXIMUM_UNITS + 1];
        excessive.push(0);
        assert_eq!(decode(&excessive), None);
        assert!(is_history_denied(&0u32.to_le_bytes()));
        assert!(!is_history_denied(&1u32.to_le_bytes()));
    }
}
