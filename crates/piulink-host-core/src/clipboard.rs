//! Pure-Rust Win32 Clipboard integration (`CF_UNICODETEXT`).

use anyhow::{bail, Result};

const MAX_CLIPBOARD_TEXT_BYTES: usize = 1024 * 1024;

/// Sets the Windows system clipboard text (`CF_UNICODETEXT`).
pub fn set_clipboard_text(text: &str) -> Result<()> {
    if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
        bail!("Clipboard payload exceeds maximum allowed size.");
    }
    #[cfg(windows)]
    {
        set_windows_clipboard_text(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        bail!("Clipboard write is unsupported on this platform.");
    }
}

/// Reads the current Windows system clipboard text (`CF_UNICODETEXT`) if present.
pub fn get_clipboard_text() -> Result<Option<String>> {
    #[cfg(windows)]
    {
        get_windows_clipboard_text()
    }
    #[cfg(not(windows))]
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
}
