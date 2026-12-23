//! C ABI exports for Android, iOS, macOS, and HarmonyOS native bridges.

use crate::redact::redact_str;
use std::ffi::{c_char, CStr};
use std::path::PathBuf;

/// Initialize the global telemetry runtime.
///
/// Returns `0` on success, negative error codes on invalid arguments or I/O error.
#[no_mangle]
pub extern "C" fn pl_diag_init(log_dir: *const c_char, role: *const c_char) -> i32 {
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
}

/// Drain recently flushed redacted JSONL lines into `out_buf` (newline-separated).
///
/// Always NUL-terminates when `out_cap > 0`.
/// Returns number of bytes written (excluding NUL), `0` if empty, or negative on error.
#[no_mangle]
pub extern "C" fn pl_diag_drain_jsonl(out_buf: *mut c_char, out_cap: usize) -> isize {
    if out_buf.is_null() || out_cap == 0 {
        return -1;
    }
    let lines = crate::drain_recent_jsonl();
    if lines.is_empty() {
        unsafe {
            *out_buf = 0;
        }
        return 0;
    }
    let joined = lines.join("\n");
    write_c_string(&joined, out_buf, out_cap)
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
}
