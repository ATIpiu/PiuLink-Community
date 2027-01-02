//! Pure-Rust PiuLink Linux Integrated Suite CLI (`piulink-linux`).

use piulink_linux_client::cli::{emit_cli_error, run_cli, wants_json_output};
use std::process::ExitCode;

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let json_mode = wants_json_output(&raw);
    match run_cli("piulink-linux", &raw, false) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            emit_cli_error(&err, json_mode);
            ExitCode::from(1)
        }
    }
}
