use crate::actions::{AppleAppController, DispatchResult};
use serde_json::Value;
use std::collections::HashMap;
use std::ffi::{c_char, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Opaque handle marker type preserved across the C ABI (`*mut PlAppleApp` / `*const PlAppleApp`).
/// Never dereferenced as a Rust heap pointer; values are opaque handle IDs backed by `HANDLE_TABLE`.
pub struct PlAppleApp {
    _opaque: [u8; 0],
}

struct AppSlot {
    is_ios: bool,
    faulted: AtomicBool,
    inner: Mutex<AppleAppController>,
}

const MAX_DISPATCH_JSON_BYTES: usize = 1024 * 1024;

const FALLBACK_ERR_JSON: &str =
    r#"{"ok":false,"action":"","message":"internal error","requiresPasswordVerification":false,"sshUrl":null,"externalUrl":null}"#;

static NEXT_HANDLE_ID: AtomicUsize = AtomicUsize::new(1);
static HANDLE_TABLE: OnceLock<RwLock<HashMap<usize, Arc<AppSlot>>>> = OnceLock::new();

fn handle_table() -> &'static RwLock<HashMap<usize, Arc<AppSlot>>> {
    HANDLE_TABLE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn lookup_slot(app: *const PlAppleApp) -> Option<Arc<AppSlot>> {
    let key = app as usize;
    if key == 0 {
        return None;
    }
    let guard = handle_table().read().unwrap_or_else(|e| e.into_inner());
    guard.get(&key).cloned()
}

fn err_result(action: &str, message: impl Into<String>) -> DispatchResult {
    DispatchResult {
        ok: false,
        action: action.to_owned(),
        message: message.into(),
        requires_password_verification: false,
        ssh_url: None,
        external_url: None,
        permission_guide: None,
        data: None,
    }
}

fn to_c_string(mut text: String) -> *mut c_char {
    if text.as_bytes().contains(&0) {
        text.retain(|c| c != '\0');
    }
    CString::new(text)
        .or_else(|_| CString::new("{}"))
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn serialize_result(result: &DispatchResult) -> String {
    serde_json::to_string(result).unwrap_or_else(|_| FALLBACK_ERR_JSON.to_owned())
}

unsafe fn read_bounded_cstr(ptr: *const c_char, max_len: usize) -> Result<String, &'static str> {
    if ptr.is_null() {
        return Ok("{}".to_owned());
    }
    let mut len = 0usize;
    while len < max_len {
        if *ptr.add(len) == 0 {
            let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
            return std::str::from_utf8(bytes)
                .map(ToOwned::to_owned)
                .map_err(|_| "invalid utf-8 json payload");
        }
        len += 1;
    }
    Err("json payload exceeds max length or missing NUL terminator")
}

unsafe fn read_explicit_len(ptr: *const c_char, len: usize, max_len: usize) -> Result<String, &'static str> {
    if ptr.is_null() || len == 0 {
        return Ok("{}".to_owned());
    }
    if len > max_len || len > isize::MAX as usize {
        return Err("json payload exceeds max length");
    }
    let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len);
    let trimmed = match bytes.iter().position(|&b| b == 0) {
        Some(nul) => &bytes[..nul],
        None => bytes,
    };
    std::str::from_utf8(trimmed)
        .map(ToOwned::to_owned)
        .map_err(|_| "invalid utf-8 json payload")
}

fn recover_poisoned_slot(slot: &AppSlot) {
    let mut guard = match slot.inner.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    *guard = AppleAppController::new(slot.is_ios);
    slot.inner.clear_poison();
    slot.faulted.store(false, Ordering::Release);
}

fn dispatch_mac_str(app: *mut PlAppleApp, raw_res: Result<String, &'static str>) -> *mut c_char {
    let json = catch_unwind(AssertUnwindSafe(|| {
        let Some(slot) = lookup_slot(app.cast_const()) else {
            return serialize_result(&err_result("", "invalid or destroyed app handle"));
        };
        let raw = match raw_res {
            Ok(s) => s,
            Err(msg) => return serialize_result(&err_result("", msg)),
        };
        let payload: Value =
            serde_json::from_str(&raw).unwrap_or_else(|_| Value::Object(Default::default()));
        let action = payload.get("action").and_then(Value::as_str).unwrap_or("");
        if slot.faulted.load(Ordering::Acquire) {
            recover_poisoned_slot(&slot);
            return serialize_result(&err_result(
                action,
                "controller reset after internal fault; please retry",
            ));
        }
        let mut guard = match slot.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                drop(poisoned);
                slot.faulted.store(true, Ordering::Release);
                recover_poisoned_slot(&slot);
                return serialize_result(&err_result(
                    action,
                    "controller lock poisoned; rebuilt clean controller state",
                ));
            }
        };
        let result = guard.dispatch_mac_action(action, &payload);
        serialize_result(&result)
    }))
    .unwrap_or_else(|_| FALLBACK_ERR_JSON.to_owned());
    to_c_string(json)
}

fn dispatch_ios_str(app: *mut PlAppleApp, raw_res: Result<String, &'static str>) -> *mut c_char {
    let json = catch_unwind(AssertUnwindSafe(|| {
        let Some(slot) = lookup_slot(app.cast_const()) else {
            return serialize_result(&err_result("", "invalid or destroyed app handle"));
        };
        let raw = match raw_res {
            Ok(s) => s,
            Err(msg) => return serialize_result(&err_result("", msg)),
        };
        let payload: Value =
            serde_json::from_str(&raw).unwrap_or_else(|_| Value::Object(Default::default()));
        let cmd = payload.get("command").and_then(Value::as_str).unwrap_or("");
        if slot.faulted.load(Ordering::Acquire) {
            recover_poisoned_slot(&slot);
            return serialize_result(&err_result(
                cmd,
                "controller reset after internal fault; please retry",
            ));
        }
        let mut guard = match slot.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                drop(poisoned);
                slot.faulted.store(true, Ordering::Release);
                recover_poisoned_slot(&slot);
                return serialize_result(&err_result(
                    cmd,
                    "controller lock poisoned; rebuilt clean controller state",
                ));
            }
        };
        let result = guard.dispatch_ios_command(cmd, &payload);
        serialize_result(&result)
    }))
    .unwrap_or_else(|_| FALLBACK_ERR_JSON.to_owned());
    to_c_string(json)
}

#[no_mangle]
pub extern "C" fn pl_apple_app_create(is_ios: i32) -> *mut PlAppleApp {
    catch_unwind(|| {
        let ios = is_ios != 0;
        let slot = Arc::new(AppSlot {
            is_ios: ios,
            faulted: AtomicBool::new(false),
            inner: Mutex::new(AppleAppController::new(ios)),
        });
        let mut table = handle_table().write().unwrap_or_else(|e| e.into_inner());
        let mut id = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        while id == 0 || table.contains_key(&id) {
            id = NEXT_HANDLE_ID.fetch_add(1, Ordering::Relaxed);
        }
        table.insert(id, slot);
        id as *mut PlAppleApp
    })
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_destroy(app: *mut PlAppleApp) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let key = app as usize;
        if key == 0 {
            return;
        }
        let removed = {
            let mut table = handle_table().write().unwrap_or_else(|e| e.into_inner());
            table.remove(&key)
        };
        drop(removed);
    }));
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_mac_json(
    app: *mut PlAppleApp,
    message_json: *const c_char,
) -> *mut c_char {
    let raw_res = catch_unwind(AssertUnwindSafe(|| {
        read_bounded_cstr(message_json, MAX_DISPATCH_JSON_BYTES)
    }))
    .unwrap_or(Err("internal error reading json payload"));
    dispatch_mac_str(app, raw_res)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_mac_json_len(
    app: *mut PlAppleApp,
    message_json: *const c_char,
    len: usize,
) -> *mut c_char {
    let raw_res = catch_unwind(AssertUnwindSafe(|| {
        read_explicit_len(message_json, len, MAX_DISPATCH_JSON_BYTES)
    }))
    .unwrap_or(Err("internal error reading json payload"));
    dispatch_mac_str(app, raw_res)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_ios_json(
    app: *mut PlAppleApp,
    command_json: *const c_char,
) -> *mut c_char {
    let raw_res = catch_unwind(AssertUnwindSafe(|| {
        read_bounded_cstr(command_json, MAX_DISPATCH_JSON_BYTES)
    }))
    .unwrap_or(Err("internal error reading json payload"));
    dispatch_ios_str(app, raw_res)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_ios_json_len(
    app: *mut PlAppleApp,
    command_json: *const c_char,
    len: usize,
) -> *mut c_char {
    let raw_res = catch_unwind(AssertUnwindSafe(|| {
        read_explicit_len(command_json, len, MAX_DISPATCH_JSON_BYTES)
    }))
    .unwrap_or(Err("internal error reading json payload"));
    dispatch_ios_str(app, raw_res)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_state_json(app: *const PlAppleApp) -> *mut c_char {
    let json = catch_unwind(AssertUnwindSafe(|| {
        let Some(slot) = lookup_slot(app) else {
            return "{}".to_owned();
        };
        let guard = match slot.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                // Read-only state export on poisoned controller without mutating/persisting.
                slot.faulted.store(true, Ordering::Release);
                poisoned.into_inner()
            }
        };
        serde_json::to_string(&guard.state).unwrap_or_else(|_| "{}".to_owned())
    }))
    .unwrap_or_else(|_| "{}".to_owned());
    to_c_string(json)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_poll_dirty(app: *mut PlAppleApp) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(slot) = lookup_slot(app.cast_const()) else {
            return 0;
        };
        if slot.faulted.load(Ordering::Acquire) {
            recover_poisoned_slot(&slot);
            return 1;
        }
        let mut guard = match slot.inner.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                drop(poisoned);
                slot.faulted.store(true, Ordering::Release);
                recover_poisoned_slot(&slot);
                return 1;
            }
        };
        i32::from(guard.poll_background_updates())
    }))
    .unwrap_or(0)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_free_string(ptr: *mut c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !ptr.is_null() {
            drop(CString::from_raw(ptr));
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CStr;

    #[test]
    fn handle_table_prevents_uaf_and_double_free() {
        unsafe {
            let h = pl_apple_app_create(1);
            assert!(!h.is_null());
            pl_apple_app_destroy(h);
            // Second destroy must be a safe no-op.
            pl_apple_app_destroy(h);
            // Post-destroy calls must not UAF and must return deterministic error/empty responses.
            let c_in = CString::new(r#"{"command":"refreshDiscovery"}"#).unwrap();
            let resp = pl_apple_app_dispatch_ios_json(h, c_in.as_ptr());
            assert!(!resp.is_null());
            let resp_str = CStr::from_ptr(resp).to_str().unwrap().to_owned();
            pl_apple_app_free_string(resp);
            assert!(resp_str.contains("\"ok\":false"));

            let state = pl_apple_app_state_json(h);
            let state_str = CStr::from_ptr(state).to_str().unwrap().to_owned();
            pl_apple_app_free_string(state);
            assert_eq!(state_str, "{}");
            assert_eq!(pl_apple_app_poll_dirty(h), 0);
        }
    }

    #[test]
    fn bounded_cstr_and_len_reject_unterminated_or_oversized_payloads() {
        unsafe {
            let h = pl_apple_app_create(0);
            let buf = [b'a'; 16];
            let err = read_bounded_cstr(buf.as_ptr().cast(), 8);
            assert!(err.is_err());

            let no_nul = br#"{"action":"wake"}"#;
            let resp = pl_apple_app_dispatch_mac_json_len(
                h,
                no_nul.as_ptr().cast(),
                no_nul.len(),
            );
            assert!(!resp.is_null());
            let resp_str = CStr::from_ptr(resp).to_str().unwrap().to_owned();
            pl_apple_app_free_string(resp);
            assert!(resp_str.contains("\"action\":\"wake\""));

            let huge = pl_apple_app_dispatch_mac_json_len(
                h,
                no_nul.as_ptr().cast(),
                MAX_DISPATCH_JSON_BYTES + 1,
            );
            let huge_str = CStr::from_ptr(huge).to_str().unwrap().to_owned();
            pl_apple_app_free_string(huge);
            assert!(huge_str.contains("\"ok\":false"));
            pl_apple_app_destroy(h);
        }
    }

    #[test]
    fn to_c_string_strips_embedded_nul_instead_of_returning_empty_object() {
        unsafe {
            let ptr = to_c_string("{\"ok\":true,\"logs\":\"line1\0line2\"}".to_owned());
            assert!(!ptr.is_null());
            let out = CStr::from_ptr(ptr).to_str().unwrap().to_owned();
            pl_apple_app_free_string(ptr);
            assert_eq!(out, "{\"ok\":true,\"logs\":\"line1line2\"}");
        }
    }

    #[test]
    fn poisoned_controller_allows_readonly_state_and_rebuilds_cleanly() {
        unsafe {
            let h = pl_apple_app_create(1);
            let slot = lookup_slot(h).unwrap();
            let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
                let mut g = slot.inner.lock().unwrap();
                g.state.status = "before-panic".to_owned();
                panic!("simulated internal panic");
            }));
            assert!(slot.inner.is_poisoned());

            // Read-only state export succeeds with pre-panic snapshot without mutating state.
            let state_ptr = pl_apple_app_state_json(h);
            let state_str = CStr::from_ptr(state_ptr).to_str().unwrap().to_owned();
            pl_apple_app_free_string(state_ptr);
            assert!(state_str.contains("before-panic"));

            // Mutating dispatch detects poison, rebuilds clean instance, and returns error.
            let req = CString::new(r#"{"command":"refreshDiscovery"}"#).unwrap();
            let resp_ptr = pl_apple_app_dispatch_ios_json(h, req.as_ptr());
            let resp_str = CStr::from_ptr(resp_ptr).to_str().unwrap().to_owned();
            pl_apple_app_free_string(resp_ptr);
            assert!(resp_str.contains("\"ok\":false"));
            assert!(!slot.inner.is_poisoned());

            // Subsequent dispatch succeeds on the clean rebuilt instance.
            let resp2_ptr = pl_apple_app_dispatch_ios_json(h, req.as_ptr());
            let resp2_str = CStr::from_ptr(resp2_ptr).to_str().unwrap().to_owned();
            pl_apple_app_free_string(resp2_ptr);
            assert!(resp2_str.contains("\"ok\":true"));

            pl_apple_app_destroy(h);
        }
    }
}
