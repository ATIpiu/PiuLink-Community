//! Unified PiuLink Linux Integrated Suite Desktop GUI (`piulink-linux-client`).
//!
//! Opens the pure-Rust `dlopen` GTK3 + WebKit2GTK 4.1 Matte Glass window by default.
//! Also supports `--smoke-gui` for automated real-machine verification and CLI subcommands.

use piulink_linux_client::cli::run_cli;
use std::process::ExitCode;

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match run_cli("piulink-linux-client", &raw, true) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}
