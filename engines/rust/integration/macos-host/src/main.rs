//! Compatibility entry point for the macOS Host runtime.
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    piulink_macos_capture::run_host()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("PiuLinkHost requires macOS.");
    std::process::exit(1);
}
