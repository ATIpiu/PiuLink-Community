#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod auth_dialog;
#[cfg(windows)]
mod clipboard;
mod commands;
#[cfg(windows)]
mod devices;
#[cfg(windows)]
mod native_files;
#[cfg(windows)]
mod native_session;
#[cfg(windows)]
mod window;
#[cfg(windows)]
mod window_style;

#[cfg(windows)]
fn main() {
    window::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("PiuLink Windows Client requires Windows.");
}
