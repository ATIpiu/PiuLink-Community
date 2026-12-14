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

#[cfg(unix)]
mod unix_impl {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Instant;

    type GtkInitCheckFn = unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int;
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
    type GTimeoutAddFn = unsafe extern "C" fn(u32, GSourceFunc, *mut c_void) -> u32;

    type WebKitWebViewNewFn = unsafe extern "C" fn() -> *mut c_void;
    type WebKitWebViewLoadUriFn = unsafe extern "C" fn(*mut c_void, *const c_char);
    type WebKitWebViewGetSettingsFn = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type WebKitSettingsSetDevExtrasFn = unsafe extern "C" fn(*mut c_void, c_int);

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

    unsafe extern "C" fn on_window_destroy(_widget: *mut c_void, _data: *mut c_void) {
        let raw = GTK_QUIT_FN.load(Ordering::Acquire);
        if raw != 0 {
            let quit: GtkMainQuitFn = std::mem::transmute(raw as usize);
            quit();
        }
    }

    struct SmokeWatch {
        done: Arc<AtomicBool>,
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
            .ok_or_else(|| anyhow::anyhow!("failed to dlopen libgtk-3.so.0"))?;
        let (webkit, _) = DynLib::open(&["libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.0.so.37"])
            .ok_or_else(|| {
                anyhow::anyhow!("failed to dlopen libwebkit2gtk-4.1.so.0 (or 4.0)")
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
                bail!("gtk_init_check failed (check WAYLAND_DISPLAY / DISPLAY / XAUTHORITY)");
            }

            GTK_QUIT_FN.store(gtk_main_quit as usize as u64, Ordering::Release);

            let window = gtk_window_new(0); // GTK_WINDOW_TOPLEVEL
            if window.is_null() {
                bail!("gtk_window_new returned NULL");
            }
            let c_title = CString::new(opts.title.as_str())?;
            gtk_window_set_title(window, c_title.as_ptr());
            gtk_window_set_default_size(window, opts.width, opts.height);

            let destroy_sig = CString::new("destroy")?;
            g_signal_connect_data(
                window,
                destroy_sig.as_ptr(),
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
                webkit_settings_set_dev_extras(settings, 1);
            }

            let c_url = CString::new(opts.url.as_str())?;
            webkit_web_view_load_uri(webview, c_url.as_ptr());

            gtk_container_add(window, webview);
            gtk_widget_show_all(window);

            let _watch_box = if opts.smoke_mode {
                if let Some(done) = smoke_done {
                    let watch = Box::new(SmokeWatch {
                        done,
                        started: Instant::now(),
                        timeout_ms: opts.smoke_timeout_ms.max(1500),
                    });
                    let ptr_watch = Box::into_raw(watch);
                    g_timeout_add(100, on_smoke_poll, ptr_watch as *mut c_void);
                    Some(ptr_watch)
                } else {
                    None
                }
            } else {
                None
            };

            gtk_main();

            if let Some(ptr_watch) = _watch_box {
                drop(Box::from_raw(ptr_watch));
            }
        }

        // Keep loaded libraries resident for process lifetime (GTK/WebKit do not support dlclose)
        std::mem::forget(glib);
        std::mem::forget(gobject);
        std::mem::forget(gtk);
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
}

#[cfg(unix)]
pub use unix_impl::{probe_runtime, run_native_window};
#[cfg(not(unix))]
pub use non_unix_impl::{probe_runtime, run_native_window};
