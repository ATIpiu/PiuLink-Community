//! A foreground GameStream host for the macOS integrated application.
#[cfg(target_os = "macos")]
#[path = "../../../host/src/admin_pin.rs"]
#[allow(dead_code)]
mod admin_pin;
#[cfg(target_os = "macos")]
mod applications;
#[cfg(target_os = "macos")]
mod audio;
#[cfg(target_os = "macos")]
mod clipboard;
#[cfg(target_os = "macos")]
#[path = "../../../host/src/codec_support.rs"]
mod codec_support;
#[cfg(target_os = "macos")]
mod control;
#[cfg(target_os = "macos")]
mod device_access;
#[cfg(target_os = "macos")]
mod display_modes;
#[cfg(target_os = "macos")]
mod displays;
#[cfg(target_os = "macos")]
mod enrollment_transport;
#[cfg(target_os = "macos")]
mod gamepad_input;
#[cfg(target_os = "macos")]
mod gamepad_native;
#[cfg(target_os = "macos")]
use piulink_macos_capture::input;
#[cfg(target_os = "macos")]
#[path = "../../../host/src/enrollment.rs"]
#[allow(dead_code)]
mod enrollment;
#[cfg(target_os = "macos")]
#[path = "../../../host/src/identity.rs"]
#[allow(dead_code)]
mod identity;
#[cfg(target_os = "macos")]
mod microphone;
#[cfg(target_os = "macos")]
mod network;
#[cfg(target_os = "macos")]
#[path = "../../../host/src/paired_clients.rs"]
#[allow(dead_code)]
mod paired_clients;
#[cfg(target_os = "macos")]
#[path = "../../sunshine/pairing.rs"]
mod pairing;
#[cfg(target_os = "macos")]
mod server;
#[cfg(target_os = "macos")]
mod session;
#[cfg(target_os = "macos")]
mod transfer;
#[cfg(target_os = "macos")]
mod virtual_displays;

#[cfg(target_os = "macos")]
#[path = "../../sunshine/announce.rs"]
#[allow(dead_code)]
mod announce;
#[cfg(target_os = "macos")]
#[path = "../../wire/host_address.rs"]
#[allow(dead_code)]
mod listener;
#[cfg(target_os = "macos")]
#[path = "../../../host/src/media_udp.rs"]
#[allow(dead_code)]
mod media_udp;
#[cfg(target_os = "macos")]
#[path = "../../wire/rtsp_record.rs"]
#[allow(dead_code)]
mod rtsp_record;
#[cfg(target_os = "macos")]
#[path = "../../wire/rtsp_setup_target.rs"]
#[allow(dead_code)]
mod rtsp_setup_target;

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    server::run()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("PiuLinkHost requires macOS.");
    std::process::exit(1);
}
