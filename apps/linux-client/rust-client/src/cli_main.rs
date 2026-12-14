//! Pure-Rust PiuLink Linux Integrated Suite CLI (`piulink-linux`).

use piulink_linux_client::cli::run_cli;
use std::process::ExitCode;

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match run_cli("piulink-linux", &raw, false) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}
