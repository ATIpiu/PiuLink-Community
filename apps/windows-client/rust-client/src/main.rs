#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod auth_dialog;
#[cfg(windows)]
mod clipboard;
mod commands;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() {
    window::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("PiuLink Windows Client requires Windows.");
}
