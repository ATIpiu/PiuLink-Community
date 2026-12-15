use std::ptr;

use windows_sys::{
    core::HRESULT,
    Win32::{
        Foundation::{GlobalFree, E_OUTOFMEMORY},
        System::{
            Com::{STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL},
            DataExchange::{
                GetClipboardSequenceNumber, IsClipboardFormatAvailable, RegisterClipboardFormatW,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND},
        },
        UI::Shell::{CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW},
    },
};

use super::super::{
    build_origin_marker_bytes, serialize_file_group_descriptor_w, VirtualFileDescriptor,
    VirtualFileError, WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT,
};

// ============================================================================
// Clipboard format registration & origin marker
// ============================================================================

static CF_FILE_DESCRIPTOR_W: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
static CF_FILE_CONTENTS: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
static CF_VIRTUAL_ORIGIN: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

fn cache_registered_format(
    id: u32,
    slot: &'static std::sync::OnceLock<u16>,
    label: &str,
) -> Result<u16, VirtualFileError> {
    if id == 0 || id > u32::from(u16::MAX) {
        return Err(VirtualFileError::Platform {
            reason: format!("RegisterClipboardFormatW failed for {label} (returned {id})"),
        });
    }
    let fmt = id as u16;
    let _ = slot.set(fmt);
    Ok(fmt)
}

pub fn clipboard_format_file_descriptor_w() -> Result<u16, VirtualFileError> {
    if let Some(&cached) = CF_FILE_DESCRIPTOR_W.get() {
        return Ok(cached);
    }
    let id = unsafe { RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) };
    cache_registered_format(id, &CF_FILE_DESCRIPTOR_W, "CFSTR_FILEDESCRIPTORW")
}

pub fn clipboard_format_file_contents() -> Result<u16, VirtualFileError> {
    if let Some(&cached) = CF_FILE_CONTENTS.get() {
        return Ok(cached);
    }
    let id = unsafe { RegisterClipboardFormatW(CFSTR_FILECONTENTS) };
    cache_registered_format(id, &CF_FILE_CONTENTS, "CFSTR_FILECONTENTS")
}

/// Registers and returns the Win32 clipboard format ID for `PiuLinkVirtualClipboardOrigin`.
pub fn clipboard_format_virtual_origin() -> Result<u16, VirtualFileError> {
    if let Some(&cached) = CF_VIRTUAL_ORIGIN.get() {
        return Ok(cached);
    }
    let wide: Vec<u16> = WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let id = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    cache_registered_format(id, &CF_VIRTUAL_ORIGIN, WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT)
}

/// Lock-free check whether the Windows clipboard currently advertises `PiuLinkVirtualClipboardOrigin`.
pub fn system_clipboard_has_win_virtual_origin() -> bool {
    let Ok(cf) = clipboard_format_virtual_origin() else {
        return false;
    };
    unsafe { IsClipboardFormatAvailable(u32::from(cf)) != 0 }
}

/// Returns the current Windows clipboard change sequence number.
pub fn system_clipboard_sequence_number() -> Option<u64> {
    let seq = unsafe { GetClipboardSequenceNumber() };
    (seq != 0).then_some(u64::from(seq))
}

/// Allocates a moveable zero-initialized `HGLOBAL` `STGMEDIUM` from raw bytes.
fn build_hglobal_medium_from_bytes(bytes: &[u8]) -> Result<STGMEDIUM, HRESULT> {
    let hglobal = unsafe { GlobalAlloc(GHND, bytes.len()) };
    if hglobal.is_null() {
        return Err(E_OUTOFMEMORY);
    }
    let locked = unsafe { GlobalLock(hglobal) }.cast::<u8>();
    if locked.is_null() {
        unsafe {
            let _ = GlobalFree(hglobal);
        }
        return Err(E_OUTOFMEMORY);
    }
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), locked, bytes.len());
        GlobalUnlock(hglobal);
    }
    Ok(STGMEDIUM {
        tymed: TYMED_HGLOBAL as u32,
        u: STGMEDIUM_0 { hGlobal: hglobal },
        pUnkForRelease: ptr::null_mut(),
    })
}

pub(crate) fn build_origin_marker_medium() -> Result<STGMEDIUM, HRESULT> {
    let magic = build_origin_marker_bytes();
    build_hglobal_medium_from_bytes(&magic)
}

pub(crate) fn build_file_group_descriptor_medium(
    files: &[VirtualFileDescriptor],
) -> Result<STGMEDIUM, HRESULT> {
    let bytes = serialize_file_group_descriptor_w(files);
    build_hglobal_medium_from_bytes(&bytes)
}
