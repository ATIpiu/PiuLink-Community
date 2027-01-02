//! Unified PiuLink Linux Integrated Suite Desktop GUI (`piulink-linux-client`).
//!
//! Opens the pure-Rust `dlopen` GTK3 + WebKit2GTK 4.1 Matte Glass window by default.
//! Also supports `--smoke-gui` for automated real-machine verification and CLI subcommands.

use piulink_linux_client::cli::{emit_cli_error, run_cli, wants_json_output};
use std::process::ExitCode;

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let json_mode = wants_json_output(&raw);
    match run_cli("piulink-linux-client", &raw, true) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            emit_cli_error(&err, json_mode);
            ExitCode::from(1)
        }
    }
}
