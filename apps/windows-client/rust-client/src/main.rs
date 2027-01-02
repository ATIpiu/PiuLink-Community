#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--piulink-cli")) {
        return piulink_windows_client::run_cli_from_gui_host();
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("mcp")) {
        return piulink_windows_client::run_cli();
    }
    piulink_windows_client::run_window();
    std::process::ExitCode::SUCCESS
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("PiuLink Windows Client requires Windows.");
    std::process::ExitCode::FAILURE
}
