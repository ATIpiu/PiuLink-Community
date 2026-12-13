//! Pure-Rust Win32 Clipboard integration (`CF_UNICODETEXT`).
//!
//! Replaces C# WPF `Clipboard.SetText` / `DisplayCompanionServer.HandleSessionClipboardAsync`
//! without any .NET or WPF dependency.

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
        Ok(())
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
        Ok(None)
    }
}

#[cfg(windows)]
fn set_windows_clipboard_text(text: &str) -> Result<()> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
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

        // Retry briefly if another process holds the clipboard lock.
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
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

#[cfg(windows)]
fn get_windows_clipboard_text() -> Result<Option<String>> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Ok(None);
        }
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            bail!("Failed to open Windows clipboard.");
        }
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            CloseClipboard();
            return Ok(None);
        }
        let ptr = GlobalLock(handle) as *const u16;
        if ptr.is_null() {
            CloseClipboard();
            return Ok(None);
        }
        let mut len = 0usize;
        while len < (MAX_CLIPBOARD_TEXT_BYTES / 2) && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        let text = String::from_utf16_lossy(slice);
        GlobalUnlock(handle);
        CloseClipboard();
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
}
