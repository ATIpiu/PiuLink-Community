//! Pre-allocated 16 KiB crash slot and zero-heap-allocation panic hook.
//!
//! Survives `panic = "abort"` by formatting the crash record into a fixed stack
//! buffer and writing directly to the pre-opened OS handle before aborting.

use crate::redact::redact_in_place_stack;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Once;

pub const CRASH_SLOT_SIZE: usize = 16 * 1024;
pub const CRASH_SLOT_MAGIC: &[u8; 8] = b"PLCRSH01";
pub const CRASH_SLOT_FILENAME: &str = "last-crash.slot";

// Raw OS handle (HANDLE on Windows, fd on Unix). -1 means uninitialized.
// Initialized at most once for the process lifetime so an active handle is
// never closed while another thread may panic and write to it.
static RAW_CRASH_HANDLE: AtomicIsize = AtomicIsize::new(-1);
static CRASH_SLOT_ONCE: Once = Once::new();
static PANIC_HOOK_ONCE: Once = Once::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrashRecord {
    pub kind: String,
    pub utc_us: u64,
    pub mono_us: u64,
    pub boot_id: u64,
    pub tid: u64,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub payload: String,
}

/// Pre-allocate `<log_dir>/last-crash.slot` (16 KiB) and keep its raw OS handle
/// open for zero-alloc writes during panics / SEH exceptions.
///
/// Preserves an existing `PLCRSH01` record until [`recover_last_crash`] runs.
pub fn init_crash_slot(log_dir: &Path) -> io::Result<PathBuf> {
    fs::create_dir_all(log_dir)?;
    let path = log_dir.join(CRASH_SLOT_FILENAME);
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(&path)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = file.metadata() {
            if (meta.permissions().mode() & 0o077) != 0 {
                file.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
        }
    }

    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len < CRASH_SLOT_SIZE as u64 {
        file.set_len(CRASH_SLOT_SIZE as u64)?;
    }

    let mut file_opt = Some(file);
    CRASH_SLOT_ONCE.call_once(|| {
        if let Some(f) = file_opt.take() {
            let raw = leak_raw_handle(f);
            RAW_CRASH_HANDLE.store(raw, Ordering::Release);
        }
    });
    // If CRASH_SLOT_ONCE already ran, `file_opt` is still Some(file) and drops
    // cleanly without touching the already-active `RAW_CRASH_HANDLE`.
    Ok(path)
}

/// Install a process-wide `std::panic::set_hook` that writes directly to the
/// pre-allocated crash slot without heap allocation.
pub fn install_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            let mut file_bytes: &[u8] = b"<unknown>";
            let mut line: u32 = 0;
            let mut col: u32 = 0;
            if let Some(loc) = info.location() {
                file_bytes = loc.file().as_bytes();
                line = loc.line();
                col = loc.column();
            }

            let payload_bytes: &[u8] = if let Some(s) = info.payload().downcast_ref::<&str>() {
                s.as_bytes()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.as_bytes()
            } else {
                b"<non-string panic payload>"
            };

            write_crash_record_raw(
                b"rust_panic",
                crate::utc_us(),
                crate::mono_us(),
                crate::boot_id(),
                crate::current_tid(),
                file_bytes,
                line,
                col,
                payload_bytes,
            );

            prev(info);
        }));
    });
}

/// Write a crash record into the pre-allocated slot using only a fixed stack buffer.
#[allow(clippy::too_many_arguments)]
pub fn write_crash_record_raw(
    kind: &[u8],
    utc_us: u64,
    mono_us: u64,
    boot_id: u64,
    tid: u64,
    file: &[u8],
    line: u32,
    col: u32,
    payload: &[u8],
) {
    let raw = RAW_CRASH_HANDLE.load(Ordering::Acquire);
    if raw == -1 {
        return;
    }
    write_crash_record_to_handle(raw, kind, utc_us, mono_us, boot_id, tid, file, line, col, payload);
}

#[allow(clippy::too_many_arguments)]
fn write_crash_record_to_handle(
    raw: isize,
    kind: &[u8],
    utc_us: u64,
    mono_us: u64,
    boot_id: u64,
    tid: u64,
    file: &[u8],
    line: u32,
    col: u32,
    payload: &[u8],
) {

    let mut redacted = [0u8; 768];
    let raw_rlen = redact_in_place_stack(payload, &mut redacted);
    let rlen = trim_incomplete_utf8_tail(&redacted[..raw_rlen]);

    let mut buf = [0u8; 2048];
    let mut w = StackWriter::new(&mut buf);
    w.push(CRASH_SLOT_MAGIC);
    w.push(b"\nkind=");
    w.push(kind);
    w.push(b"\nutc_us=");
    w.push_u64(utc_us);
    w.push(b"\nmono_us=");
    w.push_u64(mono_us);
    w.push(b"\nboot_id=");
    w.push_u64(boot_id);
    w.push(b"\ntid=");
    w.push_u64(tid);
    w.push(b"\nfile=");
    w.push_sanitized(file);
    w.push(b"\nline=");
    w.push_u64(line as u64);
    w.push(b"\ncol=");
    w.push_u64(col as u64);
    w.push(b"\npayload=");
    w.push_sanitized(&redacted[..rlen]);
    w.push(b"\n");

    let n = w.len;
    raw_write_at_zero(raw, &buf[..n]);
}

/// Read and clear an unrecovered crash record from `<log_dir>/last-crash.slot`.
/// Keeps the 16 KiB pre-allocated file in place.
pub fn recover_last_crash(log_dir: &Path) -> Option<CrashRecord> {
    let path = log_dir.join(CRASH_SLOT_FILENAME);
    let mut file = OpenOptions::new().read(true).write(true).open(&path).ok()?;
    let mut raw = vec![0u8; 2048];
    let n = file.read(&mut raw).ok()?;
    if n < CRASH_SLOT_MAGIC.len() || &raw[..CRASH_SLOT_MAGIC.len()] != CRASH_SLOT_MAGIC {
        return None;
    }

    let text = String::from_utf8_lossy(&raw[CRASH_SLOT_MAGIC.len()..n]);
    let mut rec = CrashRecord {
        kind: "unknown".to_string(),
        utc_us: 0,
        mono_us: 0,
        boot_id: 0,
        tid: 0,
        file: String::new(),
        line: 0,
        col: 0,
        payload: String::new(),
    };
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k {
                "kind" => rec.kind = v.to_string(),
                "utc_us" => rec.utc_us = v.parse().unwrap_or(0),
                "mono_us" => rec.mono_us = v.parse().unwrap_or(0),
                "boot_id" => rec.boot_id = v.parse().unwrap_or(0),
                "tid" => rec.tid = v.parse().unwrap_or(0),
                "file" => rec.file = v.to_string(),
                "line" => rec.line = v.parse().unwrap_or(0),
                "col" => rec.col = v.parse().unwrap_or(0),
                "payload" => rec.payload = v.to_string(),
                _ => {}
            }
        }
    }

    // Zero the entire 2048-byte crash record slot and sync without shrinking the pre-allocated file.
    if file.seek(SeekFrom::Start(0)).is_ok() {
        let _ = file.write_all(&[0u8; 2048]);
        let _ = file.flush();
        let _ = file.sync_data();
    }

    Some(rec)
}

/// Trims only a trailing **incomplete** (or malformed) UTF-8 multi-byte sequence
/// at the end of `buf`, preserving complete multi-byte Chinese/Emoji characters.
fn trim_incomplete_utf8_tail(buf: &[u8]) -> usize {
    let len = buf.len();
    if len == 0 {
        return 0;
    }
    let mut cont = 0usize;
    while cont < len && (buf[len - 1 - cont] & 0xC0) == 0x80 {
        cont += 1;
    }
    if cont == len {
        return 0;
    }
    let lead_idx = len - 1 - cont;
    let lead = buf[lead_idx];
    if lead < 0x80 {
        // ASCII lead byte: valid itself, any trailing continuation bytes are orphan.
        return lead_idx + 1;
    }
    let expected_width = match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return lead_idx,
    };
    let actual_width = 1 + cont;
    if actual_width < expected_width {
        // Truncated multi-byte UTF-8 sequence at buffer boundary.
        return lead_idx;
    }
    let candidate_end = lead_idx + expected_width;
    if core::str::from_utf8(&buf[lead_idx..candidate_end]).is_ok() {
        candidate_end
    } else {
        lead_idx
    }
}

struct StackWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> StackWriter<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    fn push(&mut self, bytes: &[u8]) {
        let avail = self.buf.len().saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
    }

    fn push_sanitized(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if self.len >= self.buf.len() {
                break;
            }
            self.buf[self.len] = if b == b'\n' || b == b'\r' { b' ' } else { b };
            self.len += 1;
        }
    }

    fn push_u64(&mut self, mut v: u64) {
        let mut tmp = [0u8; 20];
        let mut i = 20;
        if v == 0 {
            self.push(b"0");
            return;
        }
        while v > 0 {
            i -= 1;
            tmp[i] = b'0' + (v % 10) as u8;
            v /= 10;
        }
        self.push(&tmp[i..]);
    }
}

#[cfg(windows)]
fn leak_raw_handle(file: fs::File) -> isize {
    use std::os::windows::io::IntoRawHandle;
    file.into_raw_handle() as isize
}

#[cfg(windows)]
fn raw_write_at_zero(handle: isize, data: &[u8]) {
    extern "system" {
        fn SetFilePointerEx(
            hFile: isize,
            liDistanceToMove: i64,
            lpNewFilePointer: *mut i64,
            dwMoveMethod: u32,
        ) -> i32;
        fn WriteFile(
            hFile: isize,
            lpBuffer: *const u8,
            nNumberOfBytesToWrite: u32,
            lpNumberOfBytesWritten: *mut u32,
            lpOverlapped: *mut u8,
        ) -> i32;
        fn FlushFileBuffers(hFile: isize) -> i32;
    }
    const FILE_BEGIN: u32 = 0;
    let mut written: u32 = 0;
    unsafe {
        let _ = SetFilePointerEx(handle, 0, std::ptr::null_mut(), FILE_BEGIN);
        let _ = WriteFile(
            handle,
            data.as_ptr(),
            data.len() as u32,
            &mut written,
            std::ptr::null_mut(),
        );
        let _ = FlushFileBuffers(handle);
    }
}

#[cfg(unix)]
fn leak_raw_handle(file: fs::File) -> isize {
    use std::os::unix::io::IntoRawFd;
    file.into_raw_fd() as isize
}

#[cfg(unix)]
fn raw_write_at_zero(fd: isize, data: &[u8]) {
    extern "C" {
        fn lseek(fd: i32, offset: i64, whence: i32) -> i64;
        fn write(fd: i32, buf: *const u8, count: usize) -> isize;
        fn fsync(fd: i32) -> i32;
    }
    const SEEK_SET: i32 = 0;
    unsafe {
        let _ = lseek(fd as i32, 0, SEEK_SET);
        let _ = write(fd as i32, data.as_ptr(), data.len());
        let _ = fsync(fd as i32);
    }
}

#[cfg(not(any(windows, unix)))]
fn leak_raw_handle(_file: fs::File) -> isize {
    -1
}

#[cfg(not(any(windows, unix)))]
fn raw_write_at_zero(_handle: isize, _data: &[u8]) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crash_slot_prealloc_write_and_recover() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-telemetry-crash-{}",
            std::process::id()
        ));
        let dir2 = std::env::temp_dir().join(format!(
            "piulink-telemetry-crash-2-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir2);

        let path = init_crash_slot(&dir).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), CRASH_SLOT_SIZE as u64);

        // Calling init_crash_slot again must NOT replace or close the active RAW_CRASH_HANDLE.
        let handle_before = RAW_CRASH_HANDLE.load(Ordering::Acquire);
        assert_ne!(handle_before, -1);
        let path2 = init_crash_slot(&dir2).unwrap();
        assert_eq!(fs::metadata(&path2).unwrap().len(), CRASH_SLOT_SIZE as u64);
        assert_eq!(RAW_CRASH_HANDLE.load(Ordering::Acquire), handle_before);

        // Test raw write & recovery on an isolated file handle so parallel tests
        // initializing the process-global slot in another directory never interfere.
        let slot_file = OpenOptions::new().read(true).write(true).open(&path).unwrap();
        #[cfg(windows)]
        let raw = {
            use std::os::windows::io::AsRawHandle;
            slot_file.as_raw_handle() as isize
        };
        #[cfg(unix)]
        let raw = {
            use std::os::unix::io::AsRawFd;
            slot_file.as_raw_fd() as isize
        };
        write_crash_record_to_handle(
            raw,
            b"rust_panic",
            123456,
            7890,
            42,
            99,
            b"src/foo.rs",
            17,
            5,
            b"boom token=supersecret123",
        );
        drop(slot_file);

        let rec = recover_last_crash(&dir).expect("should recover crash");
        assert_eq!(rec.kind, "rust_panic");
        assert_eq!(rec.utc_us, 123456);
        assert_eq!(rec.mono_us, 7890);
        assert_eq!(rec.file, "src/foo.rs");
        assert_eq!(rec.line, 17);
        assert_eq!(rec.col, 5);
        assert!(!rec.payload.contains("supersecret123"));
        assert!(rec.payload.contains("[REDACTED]"));

        // Second recovery returns None, file remains pre-allocated, and full 2048-byte record is wiped.
        assert!(recover_last_crash(&dir).is_none());
        assert_eq!(fs::metadata(&path).unwrap().len(), CRASH_SLOT_SIZE as u64);
        let wiped = fs::read(&path).unwrap();
        assert!(wiped[..2048].iter().all(|&b| b == 0));

        // Verify secrets spanning across the 768-byte output boundary are still redacted.
        let mut long_payload = vec![b'A'; 762];
        long_payload.extend_from_slice(b" token=supersecret999");
        let slot_file = OpenOptions::new().read(true).write(true).open(&path).unwrap();
        #[cfg(windows)]
        let raw = {
            use std::os::windows::io::AsRawHandle;
            slot_file.as_raw_handle() as isize
        };
        #[cfg(unix)]
        let raw = {
            use std::os::unix::io::AsRawFd;
            slot_file.as_raw_fd() as isize
        };
        write_crash_record_to_handle(
            raw,
            b"rust_panic",
            1,
            2,
            3,
            4,
            b"src/bar.rs",
            1,
            1,
            &long_payload,
        );
        drop(slot_file);
        let rec2 = recover_last_crash(&dir).expect("should recover boundary crash");
        assert!(!rec2.payload.contains("supersecret999"));

        // Verify complete multi-byte UTF-8 characters (Chinese / Emoji) at the end of
        // short and boundary-aligned payloads are preserved verbatim, while genuinely
        // truncated trailing UTF-8 sequences at the 768-byte cap are trimmed cleanly.
        for msg in ["连接失败", "被控端崩溃", "中", "panic: 内存不足🚀"] {
            let slot_file = OpenOptions::new().read(true).write(true).open(&path).unwrap();
            #[cfg(windows)]
            let raw = {
                use std::os::windows::io::AsRawHandle;
                slot_file.as_raw_handle() as isize
            };
            #[cfg(unix)]
            let raw = {
                use std::os::unix::io::AsRawFd;
                slot_file.as_raw_fd() as isize
            };
            write_crash_record_to_handle(
                raw,
                b"rust_panic",
                10,
                20,
                30,
                40,
                b"src/utf8.rs",
                8,
                2,
                msg.as_bytes(),
            );
            drop(slot_file);
            let recovered = recover_last_crash(&dir).expect("should recover utf8 crash");
            assert_eq!(recovered.payload, msg);
        }

        // Exact 768-byte cap ending with a complete 3-byte Chinese char (765 ASCII + 3 bytes)
        // preserves the final char; 766 ASCII + 2 truncated bytes trims only the 2 bytes.
        let mut exact_768 = vec![b'x'; 765];
        exact_768.extend_from_slice("败".as_bytes());
        assert_eq!(exact_768.len(), 768);
        assert_eq!(trim_incomplete_utf8_tail(&exact_768), 768);

        let mut trunc_768 = vec![b'x'; 766];
        trunc_768.extend_from_slice(&"败".as_bytes()[..2]);
        assert_eq!(trunc_768.len(), 768);
        assert_eq!(trim_incomplete_utf8_tail(&trunc_768), 766);

        let mut trunc_emoji_768 = vec![b'x'; 767];
        trunc_emoji_768.push("🚀".as_bytes()[0]);
        assert_eq!(trunc_emoji_768.len(), 768);
        assert_eq!(trim_incomplete_utf8_tail(&trunc_emoji_768), 767);

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&dir2);
    }
}
