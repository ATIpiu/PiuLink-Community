//! Windows Named Pipe LocalAccess server & client.
//!
//! Protocol matches pps/windows-client/rust-client/src/settings/access.rs:
//! - Default pipe name: ATIPiuLabs.PiuLink.Host.LocalAccess.v1
//!   (\\.\pipe\ATIPiuLabs.PiuLink.Host.LocalAccess.v1)
//! - Framing: 4-byte little-endian unsigned length prefix + UTF-8 JSON payload.
//! - Request: WireRequest (ersion: 1, command, optional parameters)
//! - Reply: WireReply (ersion: 1, state: Option<WireState>, error: Option<String>)

mod dispatch;
mod pipe;
mod runtime;
mod shell;
mod wire;

pub use pipe::{full_pipe_path, LocalAccessClient, LocalAccessServer};
pub use runtime::HostRuntimeState;
pub use shell::{
    autostart_command_line, launch_shell_target, pick_files_to_send_dialog,
    query_windows_autostart, set_windows_autostart, supported_languages, AUTOSTART_VALUE_NAME,
};
#[cfg(test)]
pub(crate) use shell::parse_open_file_name_buffer;
pub use wire::{
    LanguageOption, Languages, RedactedFileTransferConfig, WireReply, WireRequest, WireState,
    DEFAULT_PIPE_NAME, MAX_REPLY_BYTES, MAX_REQUEST_BYTES,
};

#[cfg(all(test, windows))]
mod tests;
