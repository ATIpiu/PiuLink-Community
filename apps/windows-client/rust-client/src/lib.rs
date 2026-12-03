#![cfg(windows)]

mod auth_dialog;
mod cli;
mod clipboard;
mod commands;
mod devices;
mod invite;
mod native_files;
mod native_session;
mod profile_settings;
mod settings;
pub mod ssh;
mod stream;
mod window;
mod window_style;

pub fn run_window() {
    window::run();
}

pub fn run_cli() -> std::process::ExitCode {
    cli::run()
}
