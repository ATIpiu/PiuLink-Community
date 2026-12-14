//! Pure-Rust PiuLink Linux Host library.
//!
//! Replaces the legacy .NET `PiuLink.Host.Linux` daemon and CLI with a single
//! dependency-free Rust binary supporting X11, Wayland/Niri, PipeWire/PulseAudio,
//! loginctl auto-unlock, OpenSSH approval, Sunshine/piulink-stream-host control,
//! and the TCP 48011 Companion server.

pub mod auto_unlock;
pub mod companion;
pub mod direct_invite;
pub mod display;
pub mod host_state;
pub mod internal_media;
pub mod invite;
pub mod microphone;
pub mod ssh_approval;
pub mod sunshine_control;
