use crate::actions::{AppleAppController, DispatchResult};
use serde_json::Value;
use std::ffi::{c_char, CStr, CString};

pub struct PlAppleApp {
    inner: AppleAppController,
}

fn to_c_string(text: String) -> *mut c_char {
    CString::new(text)
        .unwrap_or_else(|_| CString::new("{}").unwrap())
        .into_raw()
}

#[no_mangle]
pub extern "C" fn pl_apple_app_create(is_ios: i32) -> *mut PlAppleApp {
    Box::into_raw(Box::new(PlAppleApp {
        inner: AppleAppController::new(is_ios != 0),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_destroy(app: *mut PlAppleApp) {
    if !app.is_null() {
        drop(Box::from_raw(app));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_mac_json(
    app: *mut PlAppleApp,
    message_json: *const c_char,
) -> *mut c_char {
    let Some(app) = app.as_mut() else {
        return to_c_string(serde_json::to_string(&DispatchResult {
            ok: false,
            action: String::new(),
            message: "null app handle".into(),
            requires_password_verification: false,
            ssh_url: None,
            external_url: None,
        }).unwrap());
    };
    let raw = if message_json.is_null() {
        "{}"
    } else {
        CStr::from_ptr(message_json).to_str().unwrap_or("{}")
    };
    let payload: Value = serde_json::from_str(raw).unwrap_or(Value::Object(Default::default()));
    let action = payload.get("action").and_then(Value::as_str).unwrap_or("");
    let result = app.inner.dispatch_mac_action(action, &payload);
    to_c_string(serde_json::to_string(&result).unwrap())
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_dispatch_ios_json(
    app: *mut PlAppleApp,
    command_json: *const c_char,
) -> *mut c_char {
    let Some(app) = app.as_mut() else {
        return to_c_string(serde_json::to_string(&DispatchResult {
            ok: false,
            action: String::new(),
            message: "null app handle".into(),
            requires_password_verification: false,
            ssh_url: None,
            external_url: None,
        }).unwrap());
    };
    let raw = if command_json.is_null() {
        "{}"
    } else {
        CStr::from_ptr(command_json).to_str().unwrap_or("{}")
    };
    let payload: Value = serde_json::from_str(raw).unwrap_or(Value::Object(Default::default()));
    let cmd = payload.get("command").and_then(Value::as_str).unwrap_or("");
    let result = app.inner.dispatch_ios_command(cmd, &payload);
    to_c_string(serde_json::to_string(&result).unwrap())
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_state_json(app: *const PlAppleApp) -> *mut c_char {
    let Some(app) = app.as_ref() else {
        return to_c_string("{}".into());
    };
    to_c_string(serde_json::to_string(&app.inner.state).unwrap())
}

#[no_mangle]
pub unsafe extern "C" fn pl_apple_app_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}
