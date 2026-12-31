#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod chrome;
#[cfg(windows)]
mod compact;
#[cfg(windows)]
mod frame_pacing;
#[cfg(windows)]
mod hid_pads;
#[cfg(windows)]
mod ipc;
#[cfg(windows)]
mod loading;
#[cfg(windows)]
mod mappings;
#[cfg(windows)]
mod mouse;
#[cfg(windows)]
mod pads;
#[cfg(windows)]
mod performance;
#[cfg(windows)]
mod stats_hud;
#[cfg(windows)]
mod stream_panel;
#[cfg(windows)]
#[path = "client_stream_bar/mod.rs"]
mod stream_bar;
#[cfg(windows)]
mod system_keys;
#[cfg(windows)]
mod virtual_pad;
#[cfg(windows)]
mod window;
#[cfg(windows)]
#[path = "windows_bridge_policy.rs"]
mod windows_bridge_policy;

#[cfg(windows)]
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("unknown panic");
        if let Some(loc) = info.location() {
            eprintln!(
                "PiuLink player panic at {}:{}: {}",
                loc.file(),
                loc.line(),
                payload
            );
        } else {
            eprintln!("PiuLink player panic: {payload}");
        }
        default_hook(info);
    }));
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    install_panic_hook();
    if std::env::args_os()
        .nth(1)
        .is_some_and(|flag| flag == "--piulink-key-mappings")
    {
        return match mappings::edit() {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("PiuLink key mapping: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    match window::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            if let Some(code) = error.raw_os_error() {
                eprintln!(
                    "PiuLink player: {error} [kind={:?} os_err=0x{:08x}]",
                    error.kind(),
                    code as u32
                );
            } else {
                eprintln!("PiuLink player: {error} [kind={:?}]", error.kind());
            }
            if window::retryable_error(&error) {
                std::process::ExitCode::from(10)
            } else {
                std::process::ExitCode::FAILURE
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("PiuLink Windows Player requires Windows.");
}
