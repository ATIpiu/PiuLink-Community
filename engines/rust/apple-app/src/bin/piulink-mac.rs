use piulink_apple_app::c_abi::{
    pl_apple_app_create, pl_apple_app_destroy, pl_apple_app_dispatch_mac_json,
    pl_apple_app_free_string, pl_apple_app_state_json,
};
use piulink_apple_app::markup::build_macos_matte_html;
use std::ffi::{CStr, CString};

#[cfg(target_os = "macos")]
extern "C" {
    fn pl_macos_run_window(html: *const std::ffi::c_char) -> i32;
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
    if args.get(1).is_some_and(|a| a == "mcp") {
        std::process::exit(i32::from(piulink_apple_app::cli::run_cli(&args[1..])));
    }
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
        // If someone runs `/Applications/PiuLink.app/Contents/MacOS/piulink-mac` directly from a
        // shell or script instead of LaunchServices, macOS TCC attributes ScreenCapture/Accessibility
        // checks to the raw Unix executable path (`piulink-mac` with a terminal icon) instead of
        // `PiuLink.app` (`labs.atipiu.piulink.mac`). Re-launch through `/usr/bin/open -a` so TCC
        // always binds to the outer `PiuLink.app` bundle.
        let launched_via_ls = std::env::var("XPC_SERVICE_NAME")
            .unwrap_or_default()
            .starts_with("application.")
            && std::env::var("__CFBundleIdentifier")
                .map(|id| id.starts_with("labs.atipiu.piulink"))
                .unwrap_or(false);
        if !launched_via_ls && std::env::var("PIULINK_DIRECT_EXEC").as_deref() != Ok("1") {
            if let Ok(exe) = std::env::current_exe() {
                let exe_str = exe.to_string_lossy();
                if !exe_str.contains("/AppTranslocation/") {
                    if let Some(bundle) = exe.ancestors().find(|p| {
                        p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("app"))
                    }) {
                        let mut open_cmd = std::process::Command::new("/usr/bin/open");
                        open_cmd.arg("-a").arg(bundle);
                        if args.len() > 1 {
                            open_cmd.arg("--args").args(&args[1..]);
                        }
                        if open_cmd.status().is_ok_and(|st| st.success()) {
                            std::process::exit(0);
                        }
                    }
                }
            }
        }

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
            let rc = pl_macos_run_window(c_html.as_ptr());
            std::process::exit(rc);
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        eprintln!("piulink-mac GUI requires macOS; run with --self-test on other targets.");
        std::process::exit(1);
    }
}
