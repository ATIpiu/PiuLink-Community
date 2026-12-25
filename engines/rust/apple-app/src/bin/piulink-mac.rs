use piulink_apple_app::c_abi::{
    pl_apple_app_create, pl_apple_app_destroy, pl_apple_app_dispatch_mac_json,
    pl_apple_app_free_string, pl_apple_app_state_json,
};
use piulink_apple_app::markup::build_macos_matte_html;
#[cfg(target_os = "macos")]
use std::ffi::c_void;
use std::ffi::{CStr, CString};

#[cfg(target_os = "macos")]
extern "C" {
    fn pl_macos_run_window(html: *const std::ffi::c_char, app: *mut c_void) -> i32;
}

fn run_self_test() -> Result<(), String> {
    let html = build_macos_matte_html().map_err(|e| e.to_owned())?;
    if html.contains("/* PIULINK_CANONICAL_THEME */")
        || html.contains("/* PIULINK_CANONICAL_ICONS */")
    {
        return Err("unresolved template placeholder in macOS Matte HTML".into());
    }
    unsafe {
        let app = pl_apple_app_create(0);
        if app.is_null() {
            return Err("pl_apple_app_create returned null".into());
        }
        for payload in [
            r#"{"action":"save-new","name":"Pure Rust Mac","address":"fd00::1","port":"48989"}"#,
            r#"{"action":"ssh"}"#,
            r#"{"action":"live-apply-mode","mode":"2560X1440@120"}"#,
            r#"{"action":"host-save-port","port":48989}"#,
            r#"{"action":"wake"}"#,
        ] {
            let c_in = CString::new(payload).map_err(|e| format!("invalid payload: {e}"))?;
            let ptr = pl_apple_app_dispatch_mac_json(app, c_in.as_ptr());
            if ptr.is_null() {
                pl_apple_app_destroy(app);
                return Err(format!("null response for {payload}"));
            }
            let out = CStr::from_ptr(ptr)
                .to_str()
                .map_err(|e| {
                    pl_apple_app_free_string(ptr);
                    pl_apple_app_destroy(app);
                    format!("invalid UTF-8 response for {payload}: {e}")
                })?
                .to_owned();
            pl_apple_app_free_string(ptr);
            if !out.contains("\"ok\":") {
                pl_apple_app_destroy(app);
                return Err(format!("invalid JSON response for {payload}: {out}"));
            }
        }
        let state_ptr = pl_apple_app_state_json(app);
        if state_ptr.is_null() {
            pl_apple_app_destroy(app);
            return Err("pl_apple_app_state_json returned null".into());
        }
        let state_str = CStr::from_ptr(state_ptr)
            .to_str()
            .map_err(|e| {
                pl_apple_app_free_string(state_ptr);
                pl_apple_app_destroy(app);
                format!("invalid UTF-8 state JSON: {e}")
            })?
            .to_owned();
        pl_apple_app_free_string(state_ptr);
        pl_apple_app_destroy(app);
        if !state_str.contains("[fd00::1]:48989") {
            return Err("state missing normalized IPv6 device".into());
        }
    }
    println!(
        "piulink-mac self-test PASSED: HTML={} bytes",
        html.len()
    );
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--cli") {
        let code = piulink_apple_app::cli::run_cli(&args[pos + 1..]);
        std::process::exit(i32::from(code));
    }
    if args.iter().any(|a| a == "--self-test") {
        if let Err(err) = run_self_test() {
            eprintln!("self-test failed: {err}");
            std::process::exit(1);
        }
        return;
    }

    #[cfg(target_os = "macos")]
    {
        std::env::set_var("PIULINK_MAC_REAL_HOST", "1");
        let html = match build_macos_matte_html() {
            Ok(html) => html,
            Err(err) => {
                eprintln!("failed to build macOS Matte Glass HTML: {err}");
                std::process::exit(1);
            }
        };
        let c_html = match CString::new(html) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("HTML contains interior NUL: {err}");
                std::process::exit(1);
            }
        };
        unsafe {
            let app = pl_apple_app_create(0);
            if app.is_null() {
                eprintln!("pl_apple_app_create returned null");
                std::process::exit(1);
            }
            let rc = pl_macos_run_window(c_html.as_ptr(), app.cast());
            pl_apple_app_destroy(app);
            std::process::exit(rc);
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("piulink-mac GUI requires macOS; run with --self-test on other targets.");
        std::process::exit(1);
    }
}
