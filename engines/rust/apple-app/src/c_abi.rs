use crate::actions::{AppleAppController, DispatchResult};
use serde_json::Value;
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

pub struct PlAppleApp {
    inner: Mutex<AppleAppController>,
}

const FALLBACK_ERR_JSON: &str =
    r#"{"ok":false,"action":"","message":"internal error","requiresPasswordVerification":false,"sshUrl":null,"externalUrl":null}"#;

fn to_c_string(text: String) -> *mut c_char {
    CString::new(text)
        .or_else(|_| CString::new("{}"))
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

fn serialize_result(result: &DispatchResult) -> String {
    serde_json::to_string(result).unwrap_or_else(|_| FALLBACK_ERR_JSON.to_owned())
}

#[no_mangle]
pub extern "C" fn pl_apple_app_create(is_ios: i32) -> *mut PlAppleApp {
    catch_unwind(|| {
        Box::into_raw(Box::new(PlAppleApp {
            inner: Mutex::new(AppleAppController::new(is_ios != 0)),
        }))
    })
    .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_destroy(app: *mut PlAppleApp) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !app.is_null() {
            drop(Box::from_raw(app));
        }
    }));
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_mac_json(
    app: *mut PlAppleApp,
    message_json: *const c_char,
) -> *mut c_char {
    let json = catch_unwind(AssertUnwindSafe(|| {
        let Some(app) = app.as_ref() else {
            return serialize_result(&DispatchResult {
                ok: false,
                action: String::new(),
                message: "null app handle".into(),
                requires_password_verification: false,
                ssh_url: None,
                external_url: None,
                permission_guide: None,
                data: None,
            });
        };
        let raw = if message_json.is_null() {
            "{}"
        } else {
            CStr::from_ptr(message_json).to_str().unwrap_or("{}")
        };
        let payload: Value =
            serde_json::from_str(raw).unwrap_or(Value::Object(Default::default()));
        let action = payload.get("action").and_then(Value::as_str).unwrap_or("");
        let mut guard = app.inner.lock().unwrap_or_else(|e| e.into_inner());
        let result = guard.dispatch_mac_action(action, &payload);
        serialize_result(&result)
    }))
    .unwrap_or_else(|_| FALLBACK_ERR_JSON.to_owned());
    to_c_string(json)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_ios_json(
    app: *mut PlAppleApp,
    command_json: *const c_char,
) -> *mut c_char {
    let json = catch_unwind(AssertUnwindSafe(|| {
        let Some(app) = app.as_ref() else {
            return serialize_result(&DispatchResult {
                ok: false,
                action: String::new(),
                message: "null app handle".into(),
                requires_password_verification: false,
                ssh_url: None,
                external_url: None,
                permission_guide: None,
                data: None,
            });
        };
        let raw = if command_json.is_null() {
            "{}"
        } else {
            CStr::from_ptr(command_json).to_str().unwrap_or("{}")
        };
        let payload: Value =
            serde_json::from_str(raw).unwrap_or(Value::Object(Default::default()));
        let cmd = payload.get("command").and_then(Value::as_str).unwrap_or("");
        let mut guard = app.inner.lock().unwrap_or_else(|e| e.into_inner());
        let result = guard.dispatch_ios_command(cmd, &payload);
        serialize_result(&result)
    }))
    .unwrap_or_else(|_| FALLBACK_ERR_JSON.to_owned());
    to_c_string(json)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_state_json(app: *const PlAppleApp) -> *mut c_char {
    let json = catch_unwind(AssertUnwindSafe(|| {
        let Some(app) = app.as_ref() else {
            return "{}".to_owned();
        };
        let guard = app.inner.lock().unwrap_or_else(|e| e.into_inner());
        serde_json::to_string(&guard.state).unwrap_or_else(|_| "{}".to_owned())
    }))
    .unwrap_or_else(|_| "{}".to_owned());
    to_c_string(json)
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_poll_dirty(app: *mut PlAppleApp) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(app) = app.as_ref() else {
            return 0;
        };
        let mut guard = app.inner.lock().unwrap_or_else(|e| e.into_inner());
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
