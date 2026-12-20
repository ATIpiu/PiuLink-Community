//! Portable C ABI for `piulink-tunnel` (used by iOS, macOS, HarmonyOS, and C/ObjC/Swift shells).

use crate::{mobile_compat, updates, Config, InputConfig, Role, TunnelSession};
use std::{
    ffi::{c_char, c_int, c_void, CStr, CString},
    path::Path,
    ptr, slice,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

fn cstr_to_str<'a>(p: *const c_char) -> Result<&'a str, String> {
    if p.is_null() {
        return Ok("");
    }
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map_err(|_| "invalid UTF-8 string".to_string())
}

fn write_out_cstr(out: *mut *mut c_char, value: &str) {
    if out.is_null() {
        return;
    }
    let clean = value.replace('\0', " ");
    if let Ok(cs) = CString::new(clean) {
        unsafe { *out = cs.into_raw() };
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

const MAX_FFI_CRYPTO_BYTES: usize = 64 * 1024;

unsafe fn checked_bytes<'a>(
    bytes: *const u8,
    length: usize,
    max_len: usize,
) -> Result<&'a [u8], String> {
    if length == 0 {
        return Ok(&[]);
    }
    if bytes.is_null() || length > max_len {
        return Err("invalid byte buffer".to_string());
    }
    Ok(slice::from_raw_parts(bytes, length))
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_start_json(
    config_json: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut TunnelSession {
    let res = (|| -> Result<TunnelSession, String> {
        let raw = cstr_to_str(config_json)?;
        let input: InputConfig =
            serde_json::from_str(raw).map_err(|_| "invalid PiuLink tunnel configuration".to_string())?;
        let ephemeral = input.role == Role::Source && input.tcp_ports.is_empty();
        let cfg = Config::from_input(input, ephemeral, 0);
        TunnelSession::start(cfg, None)
    })();
    match res {
        Ok(s) => Box::into_raw(Box::new(s)),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_start_invite(
    link: *const c_char,
    cert_pem: *const u8,
    cert_len: usize,
    key_pem: *const u8,
    key_len: usize,
    pinned_der: *const u8,
    pinned_len: usize,
    error_out: *mut *mut c_char,
) -> *mut TunnelSession {
    let res = (|| -> Result<TunnelSession, String> {
        let link_str = cstr_to_str(link)?;
        let cert = checked_bytes(cert_pem, cert_len, MAX_FFI_CRYPTO_BYTES)?;
        let key = checked_bytes(key_pem, key_len, MAX_FFI_CRYPTO_BYTES)?;
        let pinned = checked_bytes(pinned_der, pinned_len, MAX_FFI_CRYPTO_BYTES)?;
        mobile_compat::start_invite(link_str, cert, key, pinned)
    })();
    match res {
        Ok(s) => Box::into_raw(Box::new(s)),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_alive(session: *const TunnelSession) -> c_int {
    if session.is_null() {
        0
    } else {
        i32::from((*session).alive())
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_file_transfer_port(session: *const TunnelSession) -> c_int {
    if session.is_null() {
        0
    } else {
        (*session).file_transfer_local_port() as c_int
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_peer_address(session: *const TunnelSession) -> *mut c_char {
    let s = if session.is_null() {
        ""
    } else {
        (*session).peer_address()
    };
    CString::new(s).map(CString::into_raw).unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_stats_json(session: *const TunnelSession) -> *mut c_char {
    let json = if session.is_null() {
        "{}".to_owned()
    } else {
        serde_json::to_string(&(*session).stats()).unwrap_or_else(|_| "{}".into())
    };
    CString::new(json).map(CString::into_raw).unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn pl_tunnel_stop(session: *mut TunnelSession) {
    if !session.is_null() {
        let boxed = Box::from_raw(session);
        boxed.stop();
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_parse_access_invite(
    link: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    match cstr_to_str(link).and_then(mobile_compat::parse_access_invite) {
        Ok(inv) => CString::new(serde_json::to_string(&inv).unwrap_or_default())
            .map(CString::into_raw)
            .unwrap_or(ptr::null_mut()),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_certificate_pin(
    der: *const u8,
    der_len: usize,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let res = (|| {
        let bytes = checked_bytes(der, der_len, MAX_FFI_CRYPTO_BYTES)?;
        mobile_compat::certificate_pin(bytes)
    })();
    match res {
        Ok(pin) => CString::new(pin).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_read_access_pin(
    host: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    pl_mobile_read_access_pin_at(host, 0, error_out)
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_read_access_pin_at(
    host: *const c_char,
    companion_port: u16,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    match cstr_to_str(host).and_then(|h| mobile_compat::read_access_pin_at(h, companion_port)) {
        Ok(pin) => CString::new(pin).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

pub type PlSignCallback = Option<
    unsafe extern "C" fn(
        ctx: *mut c_void,
        transcript: *const u8,
        transcript_len: usize,
        sig_out: *mut u8,
        sig_cap: usize,
        sig_len_out: *mut usize,
    ) -> c_int,
>;

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_authorize_device(
    host: *const c_char,
    pin: *const c_char,
    cert_pem: *const u8,
    cert_len: usize,
    key_pem: *const u8,
    key_len: usize,
    pub_key: *const u8,
    pub_len: usize,
    sign_cb: PlSignCallback,
    sign_ctx: *mut c_void,
    name: *const c_char,
    password: *const c_char,
    secret: *const c_char,
    once: c_int,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    pl_mobile_authorize_device_at(
        host,
        mobile_compat::DEFAULT_COMPANION_PORT,
        pin,
        cert_pem,
        cert_len,
        key_pem,
        key_len,
        pub_key,
        pub_len,
        sign_cb,
        sign_ctx,
        name,
        password,
        secret,
        once,
        error_out,
    )
}

pub struct PlCancelToken {
    cancelled: Arc<AtomicBool>,
}

#[no_mangle]
pub extern "C" fn pl_mobile_cancel_token_new() -> *mut PlCancelToken {
    Box::into_raw(Box::new(PlCancelToken {
        cancelled: Arc::new(AtomicBool::new(false)),
    }))
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_cancel_token_cancel(token: *const PlCancelToken) {
    if !token.is_null() {
        (*token).cancelled.store(true, Ordering::Relaxed);
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_cancel_token_free(token: *mut PlCancelToken) {
    if !token.is_null() {
        drop(Box::from_raw(token));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_authorize_device_at(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert_pem: *const u8,
    cert_len: usize,
    key_pem: *const u8,
    key_len: usize,
    pub_key: *const u8,
    pub_len: usize,
    sign_cb: PlSignCallback,
    sign_ctx: *mut c_void,
    name: *const c_char,
    password: *const c_char,
    secret: *const c_char,
    once: c_int,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    pl_mobile_authorize_device_at_cancellable(
        host,
        companion_port,
        pin,
        cert_pem,
        cert_len,
        key_pem,
        key_len,
        pub_key,
        pub_len,
        sign_cb,
        sign_ctx,
        name,
        password,
        secret,
        once,
        ptr::null(),
        error_out,
    )
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_authorize_device_at_cancellable(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert_pem: *const u8,
    cert_len: usize,
    key_pem: *const u8,
    key_len: usize,
    pub_key: *const u8,
    pub_len: usize,
    sign_cb: PlSignCallback,
    sign_ctx: *mut c_void,
    name: *const c_char,
    password: *const c_char,
    secret: *const c_char,
    once: c_int,
    cancel_token: *const PlCancelToken,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let res = (|| -> Result<mobile_compat::AccessGrant, String> {
        let host_s = cstr_to_str(host)?;
        let pin_s = cstr_to_str(pin)?;
        let name_s = cstr_to_str(name)?;
        let pass_s = cstr_to_str(password)?;
        let sec_s = cstr_to_str(secret)?;
        let cert = checked_bytes(cert_pem, cert_len, MAX_FFI_CRYPTO_BYTES)?;
        let key = checked_bytes(key_pem, key_len, MAX_FFI_CRYPTO_BYTES)?;
        let pk = checked_bytes(pub_key, pub_len, MAX_FFI_CRYPTO_BYTES)?;
        let cb = sign_cb.ok_or_else(|| "missing device signer".to_string())?;
        let cancel = if cancel_token.is_null() {
            None
        } else {
            Some(Arc::clone(&(*cancel_token).cancelled))
        };
        mobile_compat::authorize_device_at_cancellable(
            host_s,
            companion_port,
            pin_s,
            cert,
            key,
            pk,
            |transcript| {
                let mut buf = vec![0u8; 512];
                let mut written = 0usize;
                let rc = cb(
                    sign_ctx,
                    transcript.as_ptr(),
                    transcript.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut written,
                );
                if rc != 0 || written == 0 || written > buf.len() {
                    return Err("device key signature failed".into());
                }
                buf.truncate(written);
                Ok(buf)
            },
            name_s,
            pass_s,
            sec_s,
            once != 0,
            cancel,
        )
    })();
    match res {
        Ok(grant) => CString::new(serde_json::to_string(&grant).unwrap_or_default())
            .map(CString::into_raw)
            .unwrap_or(ptr::null_mut()),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_prepare_desktop(
    host: *const c_char,
    pin: *const c_char,
    cert_pem: *const u8,
    cert_len: usize,
    key_pem: *const u8,
    key_len: usize,
    permit: *const c_char,
    request_id: *const c_char,
    error_out: *mut *mut c_char,
) -> c_int {
    let res = (|| -> Result<(), String> {
        let cert = checked_bytes(cert_pem, cert_len, MAX_FFI_CRYPTO_BYTES)?;
        let key = checked_bytes(key_pem, key_len, MAX_FFI_CRYPTO_BYTES)?;
        mobile_compat::prepare_desktop(
            cstr_to_str(host)?,
            cstr_to_str(pin)?,
            cert,
            key,
            cstr_to_str(permit)?,
            cstr_to_str(request_id)?,
        )
    })();
    match res {
        Ok(()) => 0,
        Err(e) => {
            write_out_cstr(error_out, &e);
            -1
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_check_update(
    channel: *const c_char,
    installed: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let res = (|| -> Result<String, String> {
        let rel = updates::check(cstr_to_str(channel)?, cstr_to_str(installed)?)?;
        serde_json::to_string(&rel).map_err(|e| e.to_string())
    })();
    match res {
        Ok(json) => CString::new(json).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_prepare_update(
    channel: *const c_char,
    installed: *const c_char,
    cache: *const c_char,
    seed: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let res = (|| -> Result<String, String> {
        let out = updates::prepare(
            cstr_to_str(channel)?,
            cstr_to_str(installed)?,
            cstr_to_str(cache)?,
            cstr_to_str(seed)?,
        )?;
        serde_json::to_string(&out).map_err(|e| e.to_string())
    })();
    match res {
        Ok(json) => CString::new(json).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_prepare_confirmed_update(
    channel: *const c_char,
    installed: *const c_char,
    cache: *const c_char,
    seed: *const c_char,
    version: *const c_char,
    sha256: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let res = (|| -> Result<String, String> {
        let out = updates::prepare_confirmed(
            cstr_to_str(channel)?,
            cstr_to_str(installed)?,
            cstr_to_str(cache)?,
            cstr_to_str(seed)?,
            cstr_to_str(version)?,
            cstr_to_str(sha256)?,
        )?;
        serde_json::to_string(&out).map_err(|e| e.to_string())
    })();
    match res {
        Ok(json) => CString::new(json).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(e) => {
            write_out_cstr(error_out, &e);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_read_display_inventory(
    host: *const c_char,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    pl_mobile_read_display_inventory_at(
        host,
        mobile_compat::DEFAULT_COMPANION_PORT,
        pin,
        cert,
        cert_len,
        key,
        key_len,
        error_out,
    )
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_read_display_inventory_at(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let result = (|| {
        let inventory = mobile_compat::read_display_inventory_at(
            cstr_to_str(host)?,
            companion_port,
            cstr_to_str(pin)?,
            mobile_bytes(cert, cert_len)?,
            mobile_bytes(key, key_len)?,
        )?;
        serde_json::to_string(&inventory).map_err(|err| err.to_string())
    })();
    match result {
        Ok(json) => CString::new(json)
            .map(CString::into_raw)
            .unwrap_or(ptr::null_mut()),
        Err(err) => {
            write_out_cstr(error_out, &err);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_mac_session_displays(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    session: *const c_char,
    expected: *const c_char,
    target: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let result = (|| {
        let outputs = mobile_compat::mac_session_displays(
            cstr_to_str(host)?,
            companion_port,
            cstr_to_str(pin)?,
            mobile_bytes(cert, cert_len)?,
            mobile_bytes(key, key_len)?,
            cstr_to_str(session)?,
            cstr_to_str(expected)?,
            cstr_to_str(target)?,
        )?;
        serde_json::to_string(&outputs).map_err(|error| error.to_string())
    })();
    match result {
        Ok(json) => CString::new(json)
            .map(CString::into_raw)
            .unwrap_or(ptr::null_mut()),
        Err(error) => {
            write_out_cstr(error_out, &error);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_windows_session_display(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    session: *const c_char,
    switch_to: std::os::raw::c_int,
    output: *const c_char,
    width: u32,
    height: u32,
    fps: u32,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let result = (|| {
        let mode = match switch_to {
            -1 => None,
            0 => Some(mobile_compat::WindowsDisplayChange::SuperScreen(false)),
            1 => Some(mobile_compat::WindowsDisplayChange::SuperScreen(true)),
            2 => Some(mobile_compat::WindowsDisplayChange::PhysicalMode {
                key: cstr_to_str(output)?,
                mode: mobile_compat::WindowsDesktopMode { width, height, fps },
            }),
            3 => Some(mobile_compat::WindowsDisplayChange::StreamMode {
                key: cstr_to_str(output)?,
                fps,
            }),
            _ => return Err("invalid Windows session display action".to_string()),
        };
        let state = mobile_compat::windows_super_screen(
            cstr_to_str(host)?,
            companion_port,
            cstr_to_str(pin)?,
            mobile_bytes(cert, cert_len)?,
            mobile_bytes(key, key_len)?,
            cstr_to_str(session)?,
            mode,
        )?;
        serde_json::to_string(&state).map_err(|error| error.to_string())
    })();
    match result {
        Ok(json) => CString::new(json).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(error) => {
            write_out_cstr(error_out, &error);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_query_text_focus(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    session: *const c_char,
    error_out: *mut *mut c_char,
) -> std::os::raw::c_int {
    let result = (|| {
        mobile_compat::query_text_input_focus(
            cstr_to_str(host)?,
            companion_port,
            cstr_to_str(pin)?,
            mobile_bytes(cert, cert_len)?,
            mobile_bytes(key, key_len)?,
            cstr_to_str(session)?,
        )
    })();
    match result {
        Ok(true) => 1,
        Ok(false) => 0,
        Err(error) => {
            write_out_cstr(error_out, &error);
            -1
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_prepare_desktop_on_display(
    host: *const c_char,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    permit: *const c_char,
    request_id: *const c_char,
    display_id: *const c_char,
    exclusive: c_int,
    error_out: *mut *mut c_char,
) -> c_int {
    pl_mobile_prepare_desktop_on_display_at(
        host,
        mobile_compat::DEFAULT_COMPANION_PORT,
        pin,
        cert,
        cert_len,
        key,
        key_len,
        permit,
        request_id,
        display_id,
        exclusive,
        error_out,
    )
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_prepare_desktop_on_display_at(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    permit: *const c_char,
    request_id: *const c_char,
    display_id: *const c_char,
    exclusive: c_int,
    error_out: *mut *mut c_char,
) -> c_int {
    let result = (|| {
        mobile_compat::prepare_desktop_on_display_at(
            cstr_to_str(host)?,
            companion_port,
            cstr_to_str(pin)?,
            mobile_bytes(cert, cert_len)?,
            mobile_bytes(key, key_len)?,
            cstr_to_str(permit)?,
            cstr_to_str(request_id)?,
            cstr_to_str(display_id)?,
            exclusive != 0,
        )
    })();
    mobile_result(result, error_out)
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_abort_desktop(
    host: *const c_char,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    request_id: *const c_char,
    error_out: *mut *mut c_char,
) -> c_int {
    pl_mobile_abort_desktop_at(
        host,
        mobile_compat::DEFAULT_COMPANION_PORT,
        pin,
        cert,
        cert_len,
        key,
        key_len,
        request_id,
        error_out,
    )
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_abort_desktop_at(
    host: *const c_char,
    companion_port: u16,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    request_id: *const c_char,
    error_out: *mut *mut c_char,
) -> c_int {
    let result = (|| {
        mobile_compat::abort_desktop_at(
            cstr_to_str(host)?,
            companion_port,
            cstr_to_str(pin)?,
            mobile_bytes(cert, cert_len)?,
            mobile_bytes(key, key_len)?,
            cstr_to_str(request_id)?,
        )
    })();
    mobile_result(result, error_out)
}

#[no_mangle]
pub unsafe extern "C" fn pl_mobile_read_pinned_server_info(
    host: *const c_char,
    https_port: u16,
    pin: *const c_char,
    cert: *const u8,
    cert_len: usize,
    key: *const u8,
    key_len: usize,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let result = (|| {
        let xml = mobile_compat::read_pinned_server_info(
            cstr_to_str(host)?,
            https_port,
            cstr_to_str(pin)?,
            mobile_bytes(cert, cert_len)?,
            mobile_bytes(key, key_len)?,
        )?;
        CString::new(xml).map_err(|_| "invalid Host server information".to_string())
    })();
    match result {
        Ok(cs) => cs.into_raw(),
        Err(err) => {
            write_out_cstr(error_out, &err);
            ptr::null_mut()
        }
    }
}

unsafe fn mobile_bytes<'a>(bytes: *const u8, length: usize) -> Result<&'a [u8], String> {
    checked_bytes(bytes, length, MAX_FFI_CRYPTO_BYTES)
}

fn mobile_result(result: Result<(), String>, error_out: *mut *mut c_char) -> c_int {
    match result {
        Ok(()) => 0,
        Err(err) => {
            write_out_cstr(error_out, &err);
            -1
        }
    }
}

/// Sends a regular file to a previously paired receiver. The caller owns the supplied
/// bytes, opaque context and callbacks until this synchronous call has returned.
/// Returns 0 for a positive receipt, -1 for a transfer failure or explicit rejection,
/// and -2 if the receiver may have saved the file but did not confirm doing so.
#[no_mangle]
pub unsafe extern "C" fn pl_mobile_send_file(
    host: *const c_char,
    companion_port: u16,
    tunnel_file_port: u16,
    host_certificate: *const u8,
    host_certificate_len: usize,
    client_certificate: *const u8,
    client_certificate_len: usize,
    client_key: *const u8,
    client_key_len: usize,
    device_name: *const c_char,
    path: *const c_char,
    active: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    progress: Option<unsafe extern "C" fn(*mut c_void, u64, u64)>,
    context: *mut c_void,
    error_out: *mut *mut c_char,
) -> c_int {
    let result = (|| {
        if host_certificate.is_null()
            || client_certificate.is_null()
            || client_key.is_null()
            || !(1..=64 * 1024).contains(&host_certificate_len)
            || !(1..=64 * 1024).contains(&client_certificate_len)
            || !(1..=64 * 1024).contains(&client_key_len)
        {
            return Err("A saved host certificate and a valid client identity are required.".into());
        }
        let request = mobile_compat::FileSend {
            host: cstr_to_str(host)?,
            companion_port,
            tunnel_file_port,
            host_certificate: slice::from_raw_parts(host_certificate, host_certificate_len),
            client_certificate_pem: slice::from_raw_parts(
                client_certificate,
                client_certificate_len,
            ),
            client_key_pem: slice::from_raw_parts(client_key, client_key_len),
            device_name: cstr_to_str(device_name)?,
            path: Path::new(cstr_to_str(path)?),
        };
        mobile_compat::send_file(
            request,
            || active.is_none_or(|callback| callback(context) != 0),
            |sent, total| {
                if let Some(callback) = progress {
                    callback(context, sent, total);
                }
            },
        )
    })();
    match result {
        Ok(()) => 0,
        Err(mobile_compat::FileSendError::Failed(error)) => {
            write_out_cstr(error_out, &error);
            -1
        }
        Err(mobile_compat::FileSendError::SaveUnconfirmed) => {
            write_out_cstr(
                error_out,
                "The host did not confirm saving. Check its Downloads folder before retrying.",
            );
            -2
        }
    }
}

// -----------------------------------------------------------------------------
// Bidirectional file transfer helpers (remote roots / list / download) over
// the same paired mTLS Companion HTTPS transport as `pl_mobile_send_file`.
// -----------------------------------------------------------------------------

#[derive(Debug)]
struct TransferSpkiPinVerifier {
    expected_spki_upper: String,
    algorithms: rustls::crypto::WebPkiSupportedAlgorithms,
}

impl rustls::client::danger::ServerCertVerifier for TransferSpkiPinVerifier {
    fn verify_server_cert(
        &self,
        leaf: &rustls::pki_types::CertificateDer<'_>,
        _chain: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use sha2::Digest;
        use subtle::ConstantTimeEq;
        const CERT_CLOCK_SKEW_SECS: i64 = 300;
        let Ok((_, parsed)) = x509_parser::parse_x509_certificate(leaf.as_ref()) else {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        };
        let actual = mobile_compat::hex_upper(&sha2::Sha256::digest(parsed.public_key().raw));
        if !bool::from(actual.as_bytes().ct_eq(self.expected_spki_upper.as_bytes())) {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::UnknownIssuer,
            ));
        }
        let now_secs = i64::try_from(now.as_secs()).unwrap_or(i64::MAX);
        let not_before = parsed.validity().not_before.timestamp();
        let not_after = parsed.validity().not_after.timestamp();
        if now_secs < not_before.saturating_sub(CERT_CLOCK_SKEW_SECS) {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidYet,
            ));
        }
        if now_secs > not_after.saturating_add(CERT_CLOCK_SKEW_SECS) {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::Expired,
            ));
        }
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

fn open_transfer_mtls(
    host: &str,
    companion_port: u16,
    host_certificate: &[u8],
    client_certificate_pem: &[u8],
    client_key_pem: &[u8],
    io_timeout: std::time::Duration,
) -> Result<(rustls::StreamOwned<rustls::ClientConnection, std::net::TcpStream>, String), String> {
    use std::io::BufReader;
    use std::net::{TcpStream, ToSocketAddrs};
    use std::time::Duration;

    if companion_port == 0 {
        return Err("The paired host did not advertise a companion service.".into());
    }
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.is_empty()
        || !bare.is_ascii()
        || bare.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err("Invalid host route.".into());
    }
    let pin = mobile_compat::certificate_pin(host_certificate)?;
    let mut cert_reader = BufReader::new(client_certificate_pem);
    let cert = rustls_pemfile::certs(&mut cert_reader)
        .next()
        .transpose()
        .map_err(|_| "Invalid client certificate.".to_string())?
        .ok_or_else(|| "Missing client certificate.".to_string())?;
    let mut key_reader = BufReader::new(client_key_pem);
    let key = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|_| "Invalid client private key.".to_string())?
        .ok_or_else(|| "Missing client private key.".to_string())?;

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = TransferSpkiPinVerifier {
        expected_spki_upper: pin,
        algorithms: provider.signature_verification_algorithms,
    };
    let tls_cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|_| "Invalid TLS configuration.".to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(vec![cert], key)
        .map_err(|_| "Invalid client TLS identity.".to_string())?;

    let authority = if bare.contains(':') {
        let ip_only = bare.split('%').next().unwrap_or(bare);
        format!("[{ip_only}]:{companion_port}")
    } else {
        format!("{bare}:{companion_port}")
    };
    let addr = (bare, companion_port)
        .to_socket_addrs()
        .map_err(|_| "Could not resolve host address.".to_string())?
        .next()
        .ok_or_else(|| "Could not resolve host address.".to_string())?;
    let sock = TcpStream::connect_timeout(&addr, Duration::from_secs(6))
        .map_err(|_| "Could not connect to the paired host.".to_string())?;
    let _ = sock.set_read_timeout(Some(io_timeout));
    let _ = sock.set_write_timeout(Some(io_timeout));
    let conn = rustls::ClientConnection::new(
        Arc::new(tls_cfg),
        rustls::pki_types::ServerName::try_from("piulink").unwrap(),
    )
    .map_err(|e| e.to_string())?;
    Ok((rustls::StreamOwned::new(conn, sock), authority))
}

fn read_http_head<R: std::io::Read>(
    stream: &mut R,
    max_head: usize,
) -> Result<(u16, Option<u64>, Vec<u8>), String> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() >= max_head {
            return Err("Response headers too large.".into());
        }
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("Failed reading response: {e}"))?;
        if n == 0 {
            return Err("Connection closed before HTTP headers completed.".into());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut resp = httparse::Response::new(&mut headers);
    match resp.parse(&buf[..header_end]) {
        Ok(httparse::Status::Complete(_)) => {}
        _ => return Err("Invalid HTTP response from host.".into()),
    }
    let status = resp.code.unwrap_or(0);
    let mut content_length: Option<u64> = None;
    for h in resp.headers.iter() {
        if h.name.eq_ignore_ascii_case("content-length") {
            if let Ok(s) = std::str::from_utf8(h.value) {
                content_length = s.trim().parse::<u64>().ok();
            }
        }
    }
    let leftover = buf[header_end..].to_vec();
    Ok((status, content_length, leftover))
}

fn transfer_json_call(
    host: &str,
    companion_port: u16,
    host_certificate: &[u8],
    client_certificate_pem: &[u8],
    client_key_pem: &[u8],
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    response_limit: usize,
) -> Result<String, String> {
    use std::io::{Read, Write};
    use std::time::Duration;

    let (mut tls, authority) = open_transfer_mtls(
        host,
        companion_port,
        host_certificate,
        client_certificate_pem,
        client_key_pem,
        Duration::from_secs(12),
    )?;
    let content_headers = body.map_or_else(String::new, |b| {
        format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            b.len()
        )
    });
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {authority}\r\nAccept: application/json\r\n{content_headers}Connection: close\r\n\r\n"
    );
    tls.write_all(req.as_bytes())
        .map_err(|_| "Failed to send request to host.".to_string())?;
    if let Some(b) = body {
        tls.write_all(b)
            .map_err(|_| "Failed to send request body to host.".to_string())?;
    }
    tls.flush()
        .map_err(|_| "Failed to flush request to host.".to_string())?;

    let (status, content_length, mut out) = read_http_head(&mut tls, 16 * 1024)?;
    let limit = content_length
        .map(|l| (l as usize).min(response_limit))
        .unwrap_or(response_limit);
    let mut chunk = [0u8; 8192];
    while out.len() < limit {
        let to_read = (limit - out.len()).min(chunk.len());
        match tls.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) if content_length.is_none() && !out.is_empty() => break,
            Err(e) => return Err(format!("Failed reading host response: {e}")),
        }
    }
    if !(200..=299).contains(&status) {
        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out) {
            if let Some(code) = val.get("error").and_then(|v| v.as_str()) {
                return Err(format!("Host transfer error ({status}): {code}"));
            }
        }
        return Err(format!("Host transfer service returned HTTP {status}."));
    }
    String::from_utf8(out).map_err(|_| "Host returned non-UTF-8 JSON.".to_string())
}

/// Lists available remote root directories on the paired host (`GET /v1/transfer/roots`).
#[no_mangle]
pub unsafe extern "C" fn pl_mobile_transfer_roots(
    host: *const c_char,
    companion_port: u16,
    host_certificate: *const u8,
    host_certificate_len: usize,
    client_certificate: *const u8,
    client_certificate_len: usize,
    client_key: *const u8,
    client_key_len: usize,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let res = (|| -> Result<String, String> {
        let host_s = cstr_to_str(host)?;
        let host_cert = checked_bytes(host_certificate, host_certificate_len, MAX_FFI_CRYPTO_BYTES)?;
        let client_cert =
            checked_bytes(client_certificate, client_certificate_len, MAX_FFI_CRYPTO_BYTES)?;
        let client_k = checked_bytes(client_key, client_key_len, MAX_FFI_CRYPTO_BYTES)?;
        if host_cert.is_empty() || client_cert.is_empty() || client_k.is_empty() {
            return Err("A saved host certificate and client identity are required.".into());
        }
        transfer_json_call(
            host_s,
            companion_port,
            host_cert,
            client_cert,
            client_k,
            "GET",
            "/v1/transfer/roots",
            None,
            256 * 1024,
        )
    })();
    match res {
        Ok(json) => CString::new(json).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(err) => {
            write_out_cstr(error_out, &err);
            ptr::null_mut()
        }
    }
}

/// Lists entries inside a remote directory on the paired host (`POST /v1/transfer/list`).
#[no_mangle]
pub unsafe extern "C" fn pl_mobile_transfer_list(
    host: *const c_char,
    companion_port: u16,
    host_certificate: *const u8,
    host_certificate_len: usize,
    client_certificate: *const u8,
    client_certificate_len: usize,
    client_key: *const u8,
    client_key_len: usize,
    remote_path: *const c_char,
    error_out: *mut *mut c_char,
) -> *mut c_char {
    let res = (|| -> Result<String, String> {
        let host_s = cstr_to_str(host)?;
        let path_s = cstr_to_str(remote_path)?;
        let host_cert = checked_bytes(host_certificate, host_certificate_len, MAX_FFI_CRYPTO_BYTES)?;
        let client_cert =
            checked_bytes(client_certificate, client_certificate_len, MAX_FFI_CRYPTO_BYTES)?;
        let client_k = checked_bytes(client_key, client_key_len, MAX_FFI_CRYPTO_BYTES)?;
        if host_cert.is_empty() || client_cert.is_empty() || client_k.is_empty() {
            return Err("A saved host certificate and client identity are required.".into());
        }
        let payload = serde_json::to_vec(&serde_json::json!({ "path": path_s }))
            .map_err(|_| "Could not encode directory request.".to_string())?;
        transfer_json_call(
            host_s,
            companion_port,
            host_cert,
            client_cert,
            client_k,
            "POST",
            "/v1/transfer/list",
            Some(&payload),
            2 * 1024 * 1024,
        )
    })();
    match res {
        Ok(json) => CString::new(json).map(CString::into_raw).unwrap_or(ptr::null_mut()),
        Err(err) => {
            write_out_cstr(error_out, &err);
            ptr::null_mut()
        }
    }
}

/// Downloads a remote file from the paired host (`POST /v1/transfer/download`) into `dest_path`.
/// Returns 0 on success, -1 on failure or cancellation.
#[no_mangle]
pub unsafe extern "C" fn pl_mobile_transfer_download(
    host: *const c_char,
    companion_port: u16,
    host_certificate: *const u8,
    host_certificate_len: usize,
    client_certificate: *const u8,
    client_certificate_len: usize,
    client_key: *const u8,
    client_key_len: usize,
    remote_path: *const c_char,
    dest_path: *const c_char,
    active: Option<unsafe extern "C" fn(*mut c_void) -> c_int>,
    progress: Option<unsafe extern "C" fn(*mut c_void, u64, u64)>,
    context: *mut c_void,
    error_out: *mut *mut c_char,
) -> c_int {
    use std::io::{Read, Write};
    use std::time::Duration;

    let is_active = || active.is_none_or(|cb| cb(context) != 0);
    let res = (|| -> Result<(), String> {
        if !is_active() {
            return Err("Download cancelled.".into());
        }
        let host_s = cstr_to_str(host)?;
        let remote_s = cstr_to_str(remote_path)?;
        let dest_s = cstr_to_str(dest_path)?;
        if remote_s.is_empty() || dest_s.is_empty() {
            return Err("Remote and destination paths are required.".into());
        }
        let host_cert = checked_bytes(host_certificate, host_certificate_len, MAX_FFI_CRYPTO_BYTES)?;
        let client_cert =
            checked_bytes(client_certificate, client_certificate_len, MAX_FFI_CRYPTO_BYTES)?;
        let client_k = checked_bytes(client_key, client_key_len, MAX_FFI_CRYPTO_BYTES)?;
        if host_cert.is_empty() || client_cert.is_empty() || client_k.is_empty() {
            return Err("A saved host certificate and client identity are required.".into());
        }
        let payload = serde_json::to_vec(&serde_json::json!({ "path": remote_s }))
            .map_err(|_| "Could not encode download request.".to_string())?;
        let (mut tls, authority) = open_transfer_mtls(
            host_s,
            companion_port,
            host_cert,
            client_cert,
            client_k,
            Duration::from_secs(30),
        )?;
        let req = format!(
            "POST /v1/transfer/download HTTP/1.1\r\nHost: {authority}\r\nAccept: application/octet-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        tls.write_all(req.as_bytes())
            .map_err(|_| "Failed to send download request.".to_string())?;
        tls.write_all(&payload)
            .map_err(|_| "Failed to send download request body.".to_string())?;
        tls.flush()
            .map_err(|_| "Failed to flush download request.".to_string())?;

        let (status, content_length, leftover) = read_http_head(&mut tls, 16 * 1024)?;
        if !(200..=299).contains(&status) {
            let mut err_body = leftover;
            let mut tmp = [0u8; 2048];
            while err_body.len() < 8192 {
                match tls.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => err_body.extend_from_slice(&tmp[..n]),
                }
            }
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&err_body) {
                if let Some(code) = val.get("error").and_then(|v| v.as_str()) {
                    return Err(format!("Download failed ({status}): {code}"));
                }
            }
            return Err(format!("Host download returned HTTP {status}."));
        }

        let total = content_length.unwrap_or(0);
        let dest = Path::new(dest_s);
        let mut file = std::fs::File::create(dest)
            .map_err(|e| format!("Could not create destination file: {e}"))?;
        let mut received: u64 = 0;
        let write_result = (|| -> Result<(), String> {
            if !leftover.is_empty() {
                file.write_all(&leftover)
                    .map_err(|e| format!("Failed writing downloaded file: {e}"))?;
                received += leftover.len() as u64;
                if let Some(cb) = progress {
                    cb(context, received, total);
                }
            }
            let mut chunk = [0u8; 65536];
            loop {
                if !is_active() {
                    return Err("Download cancelled.".into());
                }
                if let Some(expected) = content_length {
                    if received >= expected {
                        break;
                    }
                }
                match tls.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        file.write_all(&chunk[..n])
                            .map_err(|e| format!("Failed writing downloaded file: {e}"))?;
                        received += n as u64;
                        if let Some(cb) = progress {
                            cb(context, received, total);
                        }
                    }
                    Err(ref e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::Interrupted
                                | std::io::ErrorKind::WouldBlock
                                | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        if !is_active() {
                            return Err("Download cancelled.".into());
                        }
                        continue;
                    }
                    Err(e) => return Err(format!("Download interrupted: {e}")),
                }
            }
            file.flush()
                .map_err(|e| format!("Failed flushing downloaded file: {e}"))?;
            if let Some(expected) = content_length {
                if received < expected {
                    return Err("Download ended prematurely.".into());
                }
            }
            Ok(())
        })();
        if write_result.is_err() {
            drop(file);
            let _ = std::fs::remove_file(dest);
        }
        write_result
    })();
    match res {
        Ok(()) => 0,
        Err(err) => {
            write_out_cstr(error_out, &err);
            -1
        }
    }
}
