//! C ABI exports for Android, iOS, macOS, and HarmonyOS native bridges.

use crate::redact::redact_str;
use std::ffi::{c_char, CStr};
use std::path::PathBuf;

#[inline]
fn ffi_guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Initialize the global telemetry runtime.
///
/// Returns `0` on success, negative error codes on invalid arguments or I/O error.
#[no_mangle]
pub extern "C" fn pl_diag_init(log_dir: *const c_char, role: *const c_char) -> i32 {
    ffi_guard(-4, || {
        if log_dir.is_null() {
            return -1;
        }
        let dir_str = unsafe {
            match CStr::from_ptr(log_dir).to_str() {
                Ok(s) => s,
                Err(_) => return -2,
            }
        };
        let role_str = if role.is_null() {
            "ffi"
        } else {
            unsafe { CStr::from_ptr(role).to_str().unwrap_or("ffi") }
        };

        match crate::init(crate::TelemetryConfig {
            log_dir: PathBuf::from(dir_str),
            role: role_str.to_string(),
            prefix: role_str.to_string(),
            session_id: String::new(),
        }) {
            Ok(()) => 0,
            Err(_) => -3,
        }
    })
}

/// Drain complete recently flushed redacted JSONL lines that fit into
/// `out_buf` (newline-separated, never truncating mid-line).
/// Unconsumed lines are retained in the ring for subsequent calls.
///
/// Always NUL-terminates when `out_cap > 0`.
/// Returns number of bytes written (excluding NUL), `0` if empty or if the
/// next line exceeds `out_cap - 1`, or negative on error.
#[no_mangle]
pub extern "C" fn pl_diag_drain_jsonl(out_buf: *mut c_char, out_cap: usize) -> isize {
    ffi_guard(-1, || {
        if out_buf.is_null() || out_cap == 0 {
            return -1;
        }
        let max_bytes = out_cap.saturating_sub(1);
        let joined = crate::drain_recent_jsonl_bounded(max_bytes);
        if joined.is_empty() {
            unsafe {
                *out_buf = 0;
            }
            return 0;
        }
        write_c_string(&joined, out_buf, out_cap)
    })
}

/// Alias for [`pl_diag_drain_jsonl`] exporting only complete JSONL lines that
/// fit within `out_cap - 1` while retaining unconsumed records in the ring.
#[no_mangle]
pub extern "C" fn pl_diag_export_recent(out_buf: *mut c_char, out_cap: usize) -> isize {
    pl_diag_drain_jsonl(out_buf, out_cap)
}

/// Redact secrets in `input` and write the result into `out_buf`.
///
/// Always NUL-terminates when `out_cap > 0`.
/// Returns number of bytes written (excluding NUL), or negative on error.
#[no_mangle]
pub extern "C" fn pl_diag_redact_str(
    input: *const c_char,
    out_buf: *mut c_char,
    out_cap: usize,
) -> isize {
    ffi_guard(-1, || {
        if input.is_null() || out_buf.is_null() || out_cap == 0 {
            return -1;
        }
        let inp = unsafe {
            match CStr::from_ptr(input).to_str() {
                Ok(s) => s,
                Err(_) => return -2,
            }
        };
        let redacted = redact_str(inp);
        write_c_string(&redacted, out_buf, out_cap)
    })
}

fn write_c_string(s: &str, out_buf: *mut c_char, out_cap: usize) -> isize {
    let max_bytes = out_cap.saturating_sub(1);
    let mut len = s.len().min(max_bytes);
    // Walk back to a UTF-8 char boundary.
    while len > 0 && !s.is_char_boundary(len) {
        len -= 1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_bytes().as_ptr(), out_buf as *mut u8, len);
        *out_buf.add(len) = 0;
    }
    len as isize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::writer::drain_complete_lines_bounded;
    use std::collections::VecDeque;
    use std::ffi::CString;

    #[test]
    fn ffi_redact_str_works() {
        let inp = CString::new(r#"Bearer tok123 {"api_key":"k999"}"#).unwrap();
        let mut buf = vec![0u8; 128];
        let written = pl_diag_redact_str(inp.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len());
        assert!(written > 0);
        let out = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_str()
            .unwrap();
        assert!(!out.contains("tok123"));
        assert!(!out.contains("k999"));
        assert!(out.contains("[REDACTED]"));
    }

    #[test]
    fn ffi_redact_str_respects_utf8_char_boundaries_and_nul_termination() {
        // "你好世界" is 4 chars x 3 bytes = 12 bytes; "🚀" is 4 bytes.
        let inp = CString::new("你好世界🚀").unwrap();

        // out_cap = 1 -> only NUL terminator fits
        let mut buf = vec![0xAAu8; 1];
        let n = pl_diag_redact_str(inp.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len());
        assert_eq!(n, 0);
        assert_eq!(buf[0], 0);

        // out_cap = 3 -> max_bytes = 2, cannot fit 3-byte '你', must write 0 bytes + NUL
        let mut buf = vec![0xAAu8; 3];
        let n = pl_diag_redact_str(inp.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len());
        assert_eq!(n, 0);
        assert_eq!(buf[0], 0);

        // out_cap = 6 -> max_bytes = 5, aligns back to 3 bytes ("你") + NUL
        let mut buf = vec![0xAAu8; 6];
        let n = pl_diag_redact_str(inp.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len());
        assert_eq!(n, 3);
        assert_eq!(buf[3], 0);
        let out = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_str()
            .unwrap();
        assert_eq!(out, "你");

        // out_cap = 15 -> max_bytes = 14, '🚀' starts at 12 (4 bytes), aligns back to 12 ("你好世界")
        let mut buf = vec![0xAAu8; 15];
        let n = pl_diag_redact_str(inp.as_ptr(), buf.as_mut_ptr() as *mut c_char, buf.len());
        assert_eq!(n, 12);
        assert_eq!(buf[12], 0);
        let out = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_str()
            .unwrap();
        assert_eq!(out, "你好世界");
    }

    #[test]
    fn bounded_export_never_truncates_mid_jsonl_line_and_retains_unconsumed() {
        let l1 = r#"{"msg":"line1"}"#.to_string(); // 15 bytes
        let l2 = r#"{"msg":"你好"}"#.to_string(); // 16 bytes (6 bytes for 你好)
        let l3 = r#"{"msg":"line3"}"#.to_string(); // 15 bytes
        let mut ring = VecDeque::from([l1.clone(), l2.clone(), l3.clone()]);

        // < 1 line fits (out_cap - 1 = 10 < 15): returns empty, retains all 3 lines.
        let mut buf = vec![0xAAu8; 11];
        let chunk = drain_complete_lines_bounded(&mut ring, buf.len() - 1);
        let n = write_c_string(&chunk, buf.as_mut_ptr() as *mut c_char, buf.len());
        assert_eq!(n, 0);
        assert_eq!(buf[0], 0);
        assert_eq!(ring.len(), 3);

        // Exact 1 line fits (out_cap = 16 -> max_bytes = 15): drains l1, retains l2 & l3.
        let mut buf = vec![0xAAu8; l1.len() + 1];
        let chunk = drain_complete_lines_bounded(&mut ring, buf.len() - 1);
        let n = write_c_string(&chunk, buf.as_mut_ptr() as *mut c_char, buf.len());
        assert_eq!(n as usize, l1.len());
        assert_eq!(buf[l1.len()], 0);
        let out = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_str()
            .unwrap();
        assert_eq!(out, l1);
        assert_eq!(ring.len(), 2);

        // Multiple lines including Unicode: buffer fits l2 + '\n' + l3 exactly.
        let total = l2.len() + 1 + l3.len();
        let mut buf = vec![0xAAu8; total + 1];
        let chunk = drain_complete_lines_bounded(&mut ring, buf.len() - 1);
        let n = write_c_string(&chunk, buf.as_mut_ptr() as *mut c_char, buf.len());
        assert_eq!(n as usize, total);
        assert_eq!(buf[total], 0);
        let out = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
            .to_str()
            .unwrap();
        assert_eq!(out, format!("{l2}\n{l3}"));
        assert!(ring.is_empty());
    }
}
