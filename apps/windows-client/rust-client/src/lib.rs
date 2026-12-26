#![cfg(windows)]

mod ai_assist;
mod auth_dialog;
mod cli;
mod clipboard;
mod commands;
mod devices;
mod invite;
#[path = "../../../../crates/piulink-client-app/src/key_mapping.rs"]
pub(crate) mod key_mapping;
mod matte_icons;
mod matte_theme;
mod matte_ui;
mod mcp;
mod native_files;
mod native_session;
mod profile_settings;
mod settings;
pub mod ssh;
mod stream;
mod tray;
mod webview2_runtime;
mod window;
mod window_style;

pub fn run_window() {
    if std::env::args_os().any(|arg| arg == "--classic-ui") {
        window::run();
    } else {
        matte_ui::run_matte_window();
    }
}

pub fn run_cli() -> std::process::ExitCode {
    cli::run()
}

pub fn run_cli_from_gui_host() -> std::process::ExitCode {
    cli::attach_parent_console_preserving_stdio();
    cli::run_with_skip(2)
}
