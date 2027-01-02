//! Pure-Rust dynamic `dlopen` GTK3 + WebKit2GTK 4.1 desktop window host.
//!
//! Compiles with ZERO `pkg-config` and ZERO C `-dev` headers by loading the
//! versioned runtime shared libraries (`libgtk-3.so.0`, `libwebkit2gtk-4.1.so.0`,
//! `libgobject-2.0.so.0`, `libglib-2.0.so.0`) at runtime via `libc::dlopen`.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuiWindowOptions {
    pub title: String,
    pub url: String,
    pub width: i32,
    pub height: i32,
    pub smoke_mode: bool,
    pub smoke_timeout_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebViewRuntimeInfo {
    pub gtk_available: bool,
    pub webkit_available: bool,
    pub webkit_soname: Option<String>,
    pub display_session: String,
}

/// Extracts `scheme://host[:port]` origin from a loopback UI URL.
pub fn extract_http_origin(url: &str) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }
    Some(format!("http://{authority}"))
}

/// Validates that WebKit2GTK navigation stays locked to the local IPC UI origin.
pub fn is_allowed_webview_uri(uri: &str, allowed_origin: &str) -> bool {
    let trimmed = uri.trim();
    if trimmed.is_empty() || allowed_origin.is_empty() {
        return false;
    }
    let Some(rest) = trimmed.strip_prefix(allowed_origin) else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn should_enable_dev_extras() -> bool {
    cfg!(debug_assertions)
        || matches!(
            std::env::var("PIULINK_WEBVIEW_DEVTOOLS").as_deref(),
            Ok("1") | Ok("true")
        )
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn diagnose_gtk_init_failure() -> String {
    let wayland = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let x11 = std::env::var("DISPLAY").ok().filter(|v| !v.trim().is_empty());
    let ssh = std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some();

    if wayland.is_none() && x11.is_none() {
        if ssh {
            return "gtk_init_check failed: running inside an SSH session with neither WAYLAND_DISPLAY nor DISPLAY set. Use `ssh -X`/`ssh -Y` or run `piulink-linux` CLI commands instead.".to_string();
        }
        return "gtk_init_check failed: neither WAYLAND_DISPLAY nor DISPLAY is set (headless/TTY session). Start a Wayland/X11 desktop session or use `piulink-linux` CLI.".to_string();
    }
    if x11.is_some() && std::env::var_os("XAUTHORITY").is_none() {
        return format!(
            "gtk_init_check failed for DISPLAY={} (XAUTHORITY is unset; check `xhost` or copy ~/.Xauthority).",
            x11.unwrap_or_default()
        );
    }
    format!(
        "gtk_init_check failed (WAYLAND_DISPLAY={:?}, DISPLAY={:?}); ensure a Wayland/X11 compositor is reachable and GTK3/WebKit2GTK runtime packages are installed.",
        wayland, x11
    )
}

#[cfg(unix)]
mod unix_impl {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    const G_PRIORITY_DEFAULT_IDLE: c_int = 200;
    const WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION: c_int = 0;
    const WEBKIT_POLICY_DECISION_TYPE_NEW_WINDOW_ACTION: c_int = 1;

    type GtkInitCheckFn = unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int;
    type GtkEventsPendingFn = unsafe extern "C" fn() -> c_int;
    type GtkMainIterationDoFn = unsafe extern "C" fn(c_int) -> c_int;
    type GtkWindowNewFn = unsafe extern "C" fn(c_int) -> *mut c_void;
    type GtkWindowSetTitleFn = unsafe extern "C" fn(*mut c_void, *const c_char);
    type GtkWindowSetDefaultSizeFn = unsafe extern "C" fn(*mut c_void, c_int, c_int);
    type GtkContainerAddFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
    type GtkWidgetShowAllFn = unsafe extern "C" fn(*mut c_void);
    type GtkMainFn = unsafe extern "C" fn();
    type GtkMainQuitFn = unsafe extern "C" fn();

    type GSignalConnectDataFn = unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_void,
        *mut c_void,
        *const c_void,
        c_int,
    ) -> u64;

    type GSourceFunc = unsafe extern "C" fn(*mut c_void) -> c_int;
    type GDestroyNotify = unsafe extern "C" fn(*mut c_void);
    type GTimeoutAddFn = unsafe extern "C" fn(u32, GSourceFunc, *mut c_void) -> u32;
    type GSourceRemoveFn = unsafe extern "C" fn(u32) -> c_int;
    type GIdleAddFullFn = unsafe extern "C" fn(c_int, GSourceFunc, *mut c_void, GDestroyNotify) -> u32;
    type GFreeFn = unsafe extern "C" fn(*mut c_void);

    type GdkSetAllowedBackendsFn = unsafe extern "C" fn(*const c_char);
    type GdkAtomInternFn = unsafe extern "C" fn(*const c_char, c_int) -> *mut c_void;
    type GtkClipboardGetFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type GtkClipboardSetTextFn = unsafe extern "C" fn(*mut c_void, *const c_char, c_int);
    type GtkClipboardWaitForTextFn = unsafe extern "C" fn(*mut c_void) -> *mut c_char;
    type GtkClipboardStoreFn = unsafe extern "C" fn(*mut c_void);

    type WebKitWebViewNewFn = unsafe extern "C" fn() -> *mut c_void;
    type WebKitWebViewLoadUriFn = unsafe extern "C" fn(*mut c_void, *const c_char);
    type WebKitWebViewGetSettingsFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type WebKitSettingsSetDevExtrasFn = unsafe extern "C" fn(*mut c_void, c_int);
    type WebKitPolicyDecisionUseFn = unsafe extern "C" fn(*mut c_void);
    type WebKitPolicyDecisionIgnoreFn = unsafe extern "C" fn(*mut c_void);
    type WebKitNavPolicyGetActionFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type WebKitNavActionGetRequestFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type WebKitUriRequestGetUriFn = unsafe extern "C" fn(*mut c_void) -> *const c_char;

    struct DynLib(*mut c_void);

    impl DynLib {
        fn open(candidates: &[&str]) -> Option<(Self, String)> {
            for &name in candidates {
                let c_name = CString::new(name).ok()?;
                let handle =
                    unsafe { libc::dlopen(c_name.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
                if !handle.is_null() {
                    return Some((Self(handle), name.to_string()));
                }
            }
            None
        }

        unsafe fn sym<T: Copy>(&self, name: &str) -> Result<T> {
            let c_name = CString::new(name)?;
            let ptr = libc::dlsym(self.0, c_name.as_ptr());
            if ptr.is_null() {
                bail!("dlsym failed for symbol '{name}'");
            }
            Ok(std::mem::transmute_copy(&ptr))
        }
    }

    static GTK_QUIT_FN: AtomicU64 = AtomicU64::new(0);
    static G_IDLE_ADD_FULL_FN: AtomicU64 = AtomicU64::new(0);
    static G_FREE_FN: AtomicU64 = AtomicU64::new(0);
    static GDK_ATOM_INTERN_FN: AtomicU64 = AtomicU64::new(0);
    static GTK_CLIPBOARD_GET_FN: AtomicU64 = AtomicU64::new(0);
    static GTK_CLIPBOARD_SET_TEXT_FN: AtomicU64 = AtomicU64::new(0);
    static GTK_CLIPBOARD_WAIT_FOR_TEXT_FN: AtomicU64 = AtomicU64::new(0);
    static GTK_CLIPBOARD_STORE_FN: AtomicU64 = AtomicU64::new(0);
    static STANDALONE_GTK_CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

    fn ensure_xauthority_fallback_env() {
        if std::env::var_os("DISPLAY").is_none() || std::env::var_os("XAUTHORITY").is_some() {
            return;
        }
        if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            let dir = std::path::PathBuf::from(runtime_dir);
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let mut candidates: Vec<(std::time::SystemTime, std::path::PathBuf)> = entries
                    .flatten()
                    .filter_map(|e| {
                        let name = e.file_name();
                        let name_str = name.to_string_lossy();
                        if !name_str.starts_with(".mutter-Xwaylandauth.") {
                            return None;
                        }
                        let mtime = e
                            .metadata()
                            .ok()
                            .and_then(|m| m.modified().ok())
                            .unwrap_or(std::time::UNIX_EPOCH);
                        Some((mtime, e.path()))
                    })
                    .collect();
                candidates.sort_by_key(|(t, _)| *t);
                if let Some((_, newest)) = candidates.pop() {
                    std::env::set_var("XAUTHORITY", newest);
                    return;
                }
            }
        }
        if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            let xauth = std::path::PathBuf::from(home).join(".Xauthority");
            if xauth.is_file() {
                std::env::set_var("XAUTHORITY", xauth);
            }
        }
    }

    struct StandaloneGtkClipboardApi {
        g_free: GFreeFn,
        gdk_atom_intern: GdkAtomInternFn,
        gtk_clipboard_get: GtkClipboardGetFn,
        gtk_clipboard_set_text: GtkClipboardSetTextFn,
        gtk_clipboard_wait_for_text: GtkClipboardWaitForTextFn,
        gtk_clipboard_store: Option<GtkClipboardStoreFn>,
        gtk_events_pending: Option<GtkEventsPendingFn>,
        gtk_main_iteration_do: Option<GtkMainIterationDoFn>,
    }

    fn init_standalone_gtk_clipboard() -> Result<StandaloneGtkClipboardApi> {
        ensure_xauthority_fallback_env();
        let (glib, _) = DynLib::open(&["libglib-2.0.so.0"])
            .ok_or_else(|| anyhow::anyhow!("failed to dlopen libglib-2.0.so.0"))?;
        let (gdk, _) = DynLib::open(&["libgdk-3.so.0"])
            .ok_or_else(|| anyhow::anyhow!("failed to dlopen libgdk-3.so.0"))?;
        let (gtk, _) = DynLib::open(&["libgtk-3.so.0"])
            .ok_or_else(|| anyhow::anyhow!("failed to dlopen libgtk-3.so.0"))?;

        unsafe {
            // Prefer X11/XWayland when DISPLAY is reachable so short-lived CLI commands can
            // read unfocused clipboard contents and persist writes via Mutter/KWin CLIPBOARD_MANAGER,
            // while automatically falling back to pure Wayland when X11 is absent.
            if std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty()) {
                if let Ok(set_backends) =
                    gdk.sym::<GdkSetAllowedBackendsFn>("gdk_set_allowed_backends")
                {
                    set_backends(c"x11,wayland".as_ptr());
                }
            }
            let gtk_init_check: GtkInitCheckFn = gtk.sym("gtk_init_check")?;
            let mut argc: c_int = 0;
            let mut argv: *mut *mut c_char = ptr::null_mut();
            if gtk_init_check(&mut argc, &mut argv) == 0 {
                bail!("{}", diagnose_gtk_init_failure());
            }

            let api = StandaloneGtkClipboardApi {
                g_free: glib.sym("g_free")?,
                gdk_atom_intern: gdk.sym("gdk_atom_intern")?,
                gtk_clipboard_get: gtk.sym("gtk_clipboard_get")?,
                gtk_clipboard_set_text: gtk.sym("gtk_clipboard_set_text")?,
                gtk_clipboard_wait_for_text: gtk.sym("gtk_clipboard_wait_for_text")?,
                gtk_clipboard_store: gtk.sym("gtk_clipboard_store").ok(),
                gtk_events_pending: gtk.sym("gtk_events_pending").ok(),
                gtk_main_iteration_do: gtk.sym("gtk_main_iteration_do").ok(),
            };

            std::mem::forget(glib);
            std::mem::forget(gdk);
            std::mem::forget(gtk);
            Ok(api)
        }
    }

    struct ClipboardReadTask {
        expired: std::sync::Arc<std::sync::atomic::AtomicBool>,
        tx: Mutex<Option<std::sync::mpsc::Sender<Result<String>>>>,
    }

    unsafe extern "C" fn on_clipboard_read_destroy(data: *mut c_void) {
        if !data.is_null() {
            let task = Box::from_raw(data as *mut ClipboardReadTask);
            if let Ok(mut guard) = task.tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(anyhow::anyhow!(
                        "GTK3 main loop exited before clipboard read task ran"
                    )));
                }
            };
        }
    }

    unsafe extern "C" fn on_clipboard_read_idle(data: *mut c_void) -> c_int {
        if data.is_null() {
            return 0;
        }
        let task = &*(data as *const ClipboardReadTask);
        if task.expired.load(Ordering::Acquire) {
            return 0;
        }
        let atom_fn = GDK_ATOM_INTERN_FN.load(Ordering::Acquire);
        let get_fn = GTK_CLIPBOARD_GET_FN.load(Ordering::Acquire);
        let wait_fn = GTK_CLIPBOARD_WAIT_FOR_TEXT_FN.load(Ordering::Acquire);
        let free_fn = G_FREE_FN.load(Ordering::Acquire);
        let res = if atom_fn != 0 && get_fn != 0 && wait_fn != 0 {
            let gdk_atom_intern: GdkAtomInternFn = std::mem::transmute(atom_fn as usize);
            let gtk_clipboard_get: GtkClipboardGetFn = std::mem::transmute(get_fn as usize);
            let gtk_clipboard_wait_for_text: GtkClipboardWaitForTextFn =
                std::mem::transmute(wait_fn as usize);
            let atom = gdk_atom_intern(c"CLIPBOARD".as_ptr(), 0);
            let cb = gtk_clipboard_get(atom);
            if cb.is_null() {
                Err(anyhow::anyhow!("gtk_clipboard_get returned NULL"))
            } else {
                let raw_ptr = gtk_clipboard_wait_for_text(cb);
                if raw_ptr.is_null() {
                    Ok(String::new())
                } else {
                    let bytes = CStr::from_ptr(raw_ptr).to_bytes();
                    let text = crate::clipboard::truncate_utf8_bytes(
                        bytes,
                        crate::clipboard::MAX_CLIPBOARD_BYTES,
                    );
                    if free_fn != 0 {
                        let g_free: GFreeFn = std::mem::transmute(free_fn as usize);
                        g_free(raw_ptr.cast());
                    }
                    Ok(text)
                }
            }
        } else {
            Err(anyhow::anyhow!("GTK3 clipboard read symbols not initialized"))
        };
        if let Ok(mut guard) = task.tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(res);
            }
        }
        0
    }

    struct ClipboardTask {
        text: CString,
        len: c_int,
        expired: std::sync::Arc<std::sync::atomic::AtomicBool>,
        tx: Mutex<Option<std::sync::mpsc::Sender<Result<()>>>>,
    }

    unsafe extern "C" fn on_clipboard_destroy(data: *mut c_void) {
        if !data.is_null() {
            let task = Box::from_raw(data as *mut ClipboardTask);
            if let Ok(mut guard) = task.tx.lock() {
                if let Some(tx) = guard.take() {
                    let _ = tx.send(Err(anyhow::anyhow!(
                        "GTK3 main loop exited before clipboard task ran"
                    )));
                }
            };
        }
    }

    unsafe extern "C" fn on_clipboard_idle(data: *mut c_void) -> c_int {
        if data.is_null() {
            return 0;
        }
        let task = &*(data as *const ClipboardTask);
        if task.expired.load(Ordering::Acquire) {
            return 0;
        }
        let atom_fn = GDK_ATOM_INTERN_FN.load(Ordering::Acquire);
        let get_fn = GTK_CLIPBOARD_GET_FN.load(Ordering::Acquire);
        let set_fn = GTK_CLIPBOARD_SET_TEXT_FN.load(Ordering::Acquire);
        let store_fn = GTK_CLIPBOARD_STORE_FN.load(Ordering::Acquire);
        let res = if atom_fn != 0 && get_fn != 0 && set_fn != 0 {
            let gdk_atom_intern: GdkAtomInternFn = std::mem::transmute(atom_fn as usize);
            let gtk_clipboard_get: GtkClipboardGetFn = std::mem::transmute(get_fn as usize);
            let gtk_clipboard_set_text: GtkClipboardSetTextFn =
                std::mem::transmute(set_fn as usize);
            let atom = gdk_atom_intern(c"CLIPBOARD".as_ptr(), 0);
            let cb = gtk_clipboard_get(atom);
            if cb.is_null() {
                Err(anyhow::anyhow!("gtk_clipboard_get returned NULL"))
            } else {
                gtk_clipboard_set_text(cb, task.text.as_ptr(), task.len);
                if store_fn != 0 {
                    let gtk_clipboard_store: GtkClipboardStoreFn =
                        std::mem::transmute(store_fn as usize);
                    gtk_clipboard_store(cb);
                }
                Ok(())
            }
        } else {
            Err(anyhow::anyhow!("GTK3 clipboard symbols not initialized"))
        };
        if let Ok(mut guard) = task.tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(res);
            }
        }
        0 // G_SOURCE_REMOVE; GDestroyNotify frees ClipboardTask
    }

    /// Reads UTF-8 text from the native Linux Wayland/X11 clipboard via GTK3 (either through
    /// the active GUI `gtk_main` loop or via standalone GTK3/GDK initialization in CLI mode).
    pub fn get_clipboard_text() -> Result<String> {
        let idle_raw = G_IDLE_ADD_FULL_FN.load(Ordering::Acquire);
        if idle_raw != 0 {
            let (tx, rx) = std::sync::mpsc::channel();
            let expired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let boxed = Box::into_raw(Box::new(ClipboardReadTask {
                expired: std::sync::Arc::clone(&expired),
                tx: Mutex::new(Some(tx)),
            }));
            unsafe {
                let g_idle_add_full: GIdleAddFullFn = std::mem::transmute(idle_raw as usize);
                let source_id = g_idle_add_full(
                    G_PRIORITY_DEFAULT_IDLE,
                    on_clipboard_read_idle,
                    boxed as *mut c_void,
                    on_clipboard_read_destroy,
                );
                if source_id == 0 {
                    on_clipboard_read_destroy(boxed as *mut c_void);
                    bail!("g_idle_add_full failed to schedule clipboard read task");
                }
            }
            return match rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(res) => res,
                Err(_) => {
                    expired.store(true, Ordering::Release);
                    Err(anyhow::anyhow!("timed out reading GTK3 clipboard"))
                }
            };
        }

        let _guard = STANDALONE_GTK_CLIPBOARD_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let api = init_standalone_gtk_clipboard()?;
        unsafe {
            let atom = (api.gdk_atom_intern)(c"CLIPBOARD".as_ptr(), 0);
            let cb = (api.gtk_clipboard_get)(atom);
            if cb.is_null() {
                bail!("gtk_clipboard_get returned NULL");
            }
            let ptr = (api.gtk_clipboard_wait_for_text)(cb);
            if ptr.is_null() {
                return Ok(String::new());
            }
            let bytes = CStr::from_ptr(ptr).to_bytes();
            let out = crate::clipboard::truncate_utf8_bytes(
                bytes,
                crate::clipboard::MAX_CLIPBOARD_BYTES,
            );
            (api.g_free)(ptr.cast());
            Ok(out)
        }
    }

    /// Writes `text` directly into the native Linux Wayland/X11 clipboard via GTK3 (either
    /// through the active GUI `gtk_main` loop or via standalone GTK3/GDK initialization in CLI mode).
    pub fn set_clipboard_text(text: &str) -> Result<()> {
        let safe_text =
            crate::clipboard::truncate_utf8_str(text, crate::clipboard::MAX_CLIPBOARD_BYTES);
        let c_text = CString::new(safe_text)?;
        let len = c_int::try_from(c_text.as_bytes().len())
            .map_err(|_| anyhow::anyhow!("clipboard text length overflow"))?;

        let idle_raw = G_IDLE_ADD_FULL_FN.load(Ordering::Acquire);
        if idle_raw != 0 {
            let (tx, rx) = std::sync::mpsc::channel();
            let expired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let boxed = Box::into_raw(Box::new(ClipboardTask {
                text: c_text,
                len,
                expired: std::sync::Arc::clone(&expired),
                tx: Mutex::new(Some(tx)),
            }));
            unsafe {
                let g_idle_add_full: GIdleAddFullFn = std::mem::transmute(idle_raw as usize);
                let source_id = g_idle_add_full(
                    G_PRIORITY_DEFAULT_IDLE,
                    on_clipboard_idle,
                    boxed as *mut c_void,
                    on_clipboard_destroy,
                );
                if source_id == 0 {
                    on_clipboard_destroy(boxed as *mut c_void);
                    bail!("g_idle_add_full failed to schedule clipboard task");
                }
            }
            return match rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(res) => res,
                Err(_) => {
                    expired.store(true, Ordering::Release);
                    Err(anyhow::anyhow!("timed out writing GTK3 clipboard"))
                }
            };
        }

        let _guard = STANDALONE_GTK_CLIPBOARD_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let api = init_standalone_gtk_clipboard()?;
        unsafe {
            let atom = (api.gdk_atom_intern)(c"CLIPBOARD".as_ptr(), 0);
            let cb = (api.gtk_clipboard_get)(atom);
            if cb.is_null() {
                bail!("gtk_clipboard_get returned NULL");
            }
            (api.gtk_clipboard_set_text)(cb, c_text.as_ptr(), len);
            if let Some(store_fn) = api.gtk_clipboard_store {
                store_fn(cb);
            }
            if let Some(iter_fn) = api.gtk_main_iteration_do {
                let deadline = Instant::now() + std::time::Duration::from_millis(150);
                while Instant::now() < deadline {
                    let has_pending = api
                        .gtk_events_pending
                        .map(|pending_fn| pending_fn() != 0)
                        .unwrap_or(true);
                    if has_pending {
                        iter_fn(0);
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(12));
                        iter_fn(0);
                    }
                }
            }
        }
        Ok(())
    }

    struct PolicyGuardData {
        allowed_origin: String,
        decision_use: WebKitPolicyDecisionUseFn,
        decision_ignore: WebKitPolicyDecisionIgnoreFn,
        get_nav_action: WebKitNavPolicyGetActionFn,
        get_request: WebKitNavActionGetRequestFn,
        get_uri: WebKitUriRequestGetUriFn,
    }

    unsafe extern "C" fn on_policy_destroy(data: *mut c_void, _closure: *mut c_void) {
        if !data.is_null() {
            drop(Box::from_raw(data as *mut PolicyGuardData));
        }
    }

    unsafe extern "C" fn on_decide_policy(
        _webview: *mut c_void,
        decision: *mut c_void,
        decision_type: c_int,
        user_data: *mut c_void,
    ) -> c_int {
        if decision.is_null() || user_data.is_null() {
            return 0;
        }
        let guard = &*(user_data as *const PolicyGuardData);
        if decision_type != WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION
            && decision_type != WEBKIT_POLICY_DECISION_TYPE_NEW_WINDOW_ACTION
        {
            return 0;
        }
        let action = (guard.get_nav_action)(decision);
        if action.is_null() {
            (guard.decision_ignore)(decision);
            return 1;
        }
        let req = (guard.get_request)(action);
        if req.is_null() {
            (guard.decision_ignore)(decision);
            return 1;
        }
        let uri_ptr = (guard.get_uri)(req);
        let allowed = if uri_ptr.is_null() {
            false
        } else {
            let uri = CStr::from_ptr(uri_ptr).to_string_lossy();
            decision_type == WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION
                && is_allowed_webview_uri(&uri, &guard.allowed_origin)
        };
        if allowed {
            (guard.decision_use)(decision);
        } else {
            (guard.decision_ignore)(decision);
        }
        1
    }

    unsafe extern "C" fn on_window_destroy(_widget: *mut c_void, _data: *mut c_void) {
        let raw = GTK_QUIT_FN.load(Ordering::Acquire);
        if raw != 0 {
            let quit: GtkMainQuitFn = std::mem::transmute(raw as usize);
            quit();
        }
    }

    struct SmokeWatch {
        done: Arc<AtomicBool>,
        removed: AtomicBool,
        started: Instant,
        timeout_ms: u64,
    }

    unsafe extern "C" fn on_smoke_poll(data: *mut c_void) -> c_int {
        if data.is_null() {
            return 0;
        }
        let watch = &*(data as *const SmokeWatch);
        if watch.done.load(Ordering::Acquire)
            || watch.started.elapsed().as_millis() as u64 >= watch.timeout_ms
        {
            watch.removed.store(true, Ordering::Release);
            let raw = GTK_QUIT_FN.load(Ordering::Acquire);
            if raw != 0 {
                let quit: GtkMainQuitFn = std::mem::transmute(raw as usize);
                quit();
            }
            return 0; // G_SOURCE_REMOVE
        }
        1 // G_SOURCE_CONTINUE
    }

    pub fn probe_runtime() -> WebViewRuntimeInfo {
        let display_session = if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            "wayland"
        } else if std::env::var_os("DISPLAY").is_some() {
            "x11"
        } else {
            "headless"
        }
        .to_string();

        let gtk = DynLib::open(&["libgtk-3.so.0"]);
        let webkit = DynLib::open(&["libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.0.so.37"]);
        WebViewRuntimeInfo {
            gtk_available: gtk.is_some(),
            webkit_available: webkit.is_some(),
            webkit_soname: webkit.map(|(_, s)| s),
            display_session,
        }
    }

    pub fn run_native_window(
        opts: &GuiWindowOptions,
        smoke_done: Option<Arc<AtomicBool>>,
    ) -> Result<()> {
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            // Avoid EGL/DMABUF crashes in WebKit2GTK 4.1 on Wayland/AMD Radeon Vega
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }

        let (glib, _) = DynLib::open(&["libglib-2.0.so.0"])
            .ok_or_else(|| anyhow::anyhow!("failed to dlopen libglib-2.0.so.0"))?;
        let (gobject, _) = DynLib::open(&["libgobject-2.0.so.0"])
            .ok_or_else(|| anyhow::anyhow!("failed to dlopen libgobject-2.0.so.0"))?;
        let (gtk, _) = DynLib::open(&["libgtk-3.so.0"])
            .ok_or_else(|| anyhow::anyhow!("failed to dlopen libgtk-3.so.0 (install libgtk-3-0)"))?;
        let gdk = DynLib::open(&["libgdk-3.so.0"]);
        let (webkit, _) = DynLib::open(&["libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.0.so.37"])
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "failed to dlopen libwebkit2gtk-4.1.so.0 (or 4.0) (install libwebkit2gtk-4.1-0)"
                )
            })?;

        unsafe {
            let gtk_init_check: GtkInitCheckFn = gtk.sym("gtk_init_check")?;
            let gtk_window_new: GtkWindowNewFn = gtk.sym("gtk_window_new")?;
            let gtk_window_set_title: GtkWindowSetTitleFn = gtk.sym("gtk_window_set_title")?;
            let gtk_window_set_default_size: GtkWindowSetDefaultSizeFn =
                gtk.sym("gtk_window_set_default_size")?;
            let gtk_container_add: GtkContainerAddFn = gtk.sym("gtk_container_add")?;
            let gtk_widget_show_all: GtkWidgetShowAllFn = gtk.sym("gtk_widget_show_all")?;
            let gtk_main: GtkMainFn = gtk.sym("gtk_main")?;
            let gtk_main_quit: GtkMainQuitFn = gtk.sym("gtk_main_quit")?;

            let g_signal_connect_data: GSignalConnectDataFn =
                gobject.sym("g_signal_connect_data")?;
            let g_timeout_add: GTimeoutAddFn = glib.sym("g_timeout_add")?;
            let g_source_remove: Option<GSourceRemoveFn> = glib.sym("g_source_remove").ok();
            if let Ok(idle_fn) = glib.sym::<GIdleAddFullFn>("g_idle_add_full") {
                G_IDLE_ADD_FULL_FN.store(idle_fn as usize as u64, Ordering::Release);
            }
            if let Ok(free_fn) = glib.sym::<GFreeFn>("g_free") {
                G_FREE_FN.store(free_fn as usize as u64, Ordering::Release);
            }
            if let Some((ref gdk_lib, _)) = gdk {
                if let Ok(f) = gdk_lib.sym::<GdkAtomInternFn>("gdk_atom_intern") {
                    GDK_ATOM_INTERN_FN.store(f as usize as u64, Ordering::Release);
                }
            }
            if let Ok(f) = gtk.sym::<GtkClipboardGetFn>("gtk_clipboard_get") {
                GTK_CLIPBOARD_GET_FN.store(f as usize as u64, Ordering::Release);
            }
            if let Ok(f) = gtk.sym::<GtkClipboardSetTextFn>("gtk_clipboard_set_text") {
                GTK_CLIPBOARD_SET_TEXT_FN.store(f as usize as u64, Ordering::Release);
            }
            if let Ok(f) = gtk.sym::<GtkClipboardWaitForTextFn>("gtk_clipboard_wait_for_text") {
                GTK_CLIPBOARD_WAIT_FOR_TEXT_FN.store(f as usize as u64, Ordering::Release);
            }
            if let Ok(f) = gtk.sym::<GtkClipboardStoreFn>("gtk_clipboard_store") {
                GTK_CLIPBOARD_STORE_FN.store(f as usize as u64, Ordering::Release);
            }

            let webkit_web_view_new: WebKitWebViewNewFn = webkit.sym("webkit_web_view_new")?;
            let webkit_web_view_load_uri: WebKitWebViewLoadUriFn =
                webkit.sym("webkit_web_view_load_uri")?;
            let webkit_web_view_get_settings: WebKitWebViewGetSettingsFn =
                webkit.sym("webkit_web_view_get_settings")?;
            let webkit_settings_set_dev_extras: WebKitSettingsSetDevExtrasFn =
                webkit.sym("webkit_settings_set_enable_developer_extras")?;

            let mut argc: c_int = 0;
            let mut argv: *mut *mut c_char = ptr::null_mut();
            if gtk_init_check(&mut argc, &mut argv) == 0 {
                bail!("{}", diagnose_gtk_init_failure());
            }

            GTK_QUIT_FN.store(gtk_main_quit as usize as u64, Ordering::Release);

            let window = gtk_window_new(0); // GTK_WINDOW_TOPLEVEL
            if window.is_null() {
                bail!("gtk_window_new returned NULL");
            }
            let c_title = CString::new(opts.title.as_str())?;
            gtk_window_set_title(window, c_title.as_ptr());
            gtk_window_set_default_size(window, opts.width, opts.height);

            g_signal_connect_data(
                window,
                c"destroy".as_ptr(),
                on_window_destroy as *const c_void,
                ptr::null_mut(),
                ptr::null(),
                0,
            );

            let webview = webkit_web_view_new();
            if webview.is_null() {
                bail!("webkit_web_view_new returned NULL");
            }
            let settings = webkit_web_view_get_settings(webview);
            if !settings.is_null() {
                webkit_settings_set_dev_extras(settings, i32::from(should_enable_dev_extras()));
            }

            if let Some(origin) = extract_http_origin(&opts.url) {
                if let (
                    Ok(decision_use),
                    Ok(decision_ignore),
                    Ok(get_nav_action),
                    Ok(get_request),
                    Ok(get_uri),
                ) = (
                    webkit.sym::<WebKitPolicyDecisionUseFn>("webkit_policy_decision_use"),
                    webkit.sym::<WebKitPolicyDecisionIgnoreFn>("webkit_policy_decision_ignore"),
                    webkit.sym::<WebKitNavPolicyGetActionFn>(
                        "webkit_navigation_policy_decision_get_navigation_action",
                    ),
                    webkit.sym::<WebKitNavActionGetRequestFn>(
                        "webkit_navigation_action_get_request",
                    ),
                    webkit.sym::<WebKitUriRequestGetUriFn>("webkit_uri_request_get_uri"),
                ) {
                    let guard = Box::into_raw(Box::new(PolicyGuardData {
                        allowed_origin: origin,
                        decision_use,
                        decision_ignore,
                        get_nav_action,
                        get_request,
                        get_uri,
                    }));
                    g_signal_connect_data(
                        webview,
                        c"decide-policy".as_ptr(),
                        on_decide_policy as *const c_void,
                        guard as *mut c_void,
                        on_policy_destroy as *const c_void,
                        0,
                    );
                }
            }

            let c_url = CString::new(opts.url.as_str())?;
            webkit_web_view_load_uri(webview, c_url.as_ptr());

            gtk_container_add(window, webview);
            gtk_widget_show_all(window);

            let watch_state = if opts.smoke_mode {
                if let Some(done) = smoke_done {
                    let watch = Box::new(SmokeWatch {
                        done,
                        removed: AtomicBool::new(false),
                        started: Instant::now(),
                        timeout_ms: opts.smoke_timeout_ms.max(1500),
                    });
                    let ptr_watch = Box::into_raw(watch);
                    let source_id = g_timeout_add(100, on_smoke_poll, ptr_watch as *mut c_void);
                    Some((ptr_watch, source_id))
                } else {
                    None
                }
            } else {
                None
            };

            gtk_main();
            G_IDLE_ADD_FULL_FN.store(0, Ordering::Release);

            if let Some((ptr_watch, source_id)) = watch_state {
                if source_id != 0 && !(*ptr_watch).removed.load(Ordering::Acquire) {
                    if let Some(remove_fn) = g_source_remove {
                        remove_fn(source_id);
                    }
                }
                drop(Box::from_raw(ptr_watch));
            }
        }

        // Keep loaded libraries resident for process lifetime (GTK/WebKit do not support dlclose)
        std::mem::forget(glib);
        std::mem::forget(gobject);
        std::mem::forget(gtk);
        std::mem::forget(gdk);
        std::mem::forget(webkit);

        Ok(())
    }
}

#[cfg(not(unix))]
mod non_unix_impl {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    pub fn probe_runtime() -> WebViewRuntimeInfo {
        WebViewRuntimeInfo {
            gtk_available: false,
            webkit_available: false,
            webkit_soname: None,
            display_session: "non-unix".to_string(),
        }
    }

    pub fn run_native_window(
        _opts: &GuiWindowOptions,
        _smoke_done: Option<Arc<AtomicBool>>,
    ) -> Result<()> {
        bail!("GTK3+WebKit2GTK native window host is only supported on Linux/Unix")
    }

    pub fn get_clipboard_text() -> Result<String> {
        bail!("GTK3 clipboard is only supported on Linux/Unix")
    }

    pub fn set_clipboard_text(_text: &str) -> Result<()> {
        bail!("GTK3 clipboard is only supported on Linux/Unix")
    }
}

#[cfg(unix)]
pub use unix_impl::{get_clipboard_text, probe_runtime, run_native_window, set_clipboard_text};
#[cfg(not(unix))]
pub use non_unix_impl::{get_clipboard_text, probe_runtime, run_native_window, set_clipboard_text};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webview_origin_lock_allows_only_local_ipc_origin() {
        let origin = extract_http_origin("http://127.0.0.1:45678/?token=abc").unwrap();
        assert_eq!(origin, "http://127.0.0.1:45678");
        assert!(is_allowed_webview_uri("http://127.0.0.1:45678/", &origin));
        assert!(is_allowed_webview_uri("http://127.0.0.1:45678/theme.css", &origin));
        assert!(is_allowed_webview_uri("http://127.0.0.1:45678/?token=abc", &origin));
        assert!(!is_allowed_webview_uri("http://127.0.0.1:45678.evil.com/", &origin));
        assert!(!is_allowed_webview_uri("http://127.0.0.1:9999/", &origin));
        assert!(!is_allowed_webview_uri("https://example.com/", &origin));
        assert!(!is_allowed_webview_uri("file:///etc/passwd", &origin));
        assert!(!is_allowed_webview_uri("javascript:alert(1)", &origin));
    }
}
