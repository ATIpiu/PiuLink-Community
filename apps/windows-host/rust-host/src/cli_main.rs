//! Thin console shim for `piulink-host.exe` that forwards CLI invocations to
//! the sibling `PiuLink.Host.exe --cli ...` (or `piulink-host-app.exe` in dev/test),
//! avoiding duplicating `piulink-host-core` across two multi-MiB executables.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

fn resolve_host_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for candidate in ["PiuLink.Host.exe", "piulink-host-app.exe"] {
        let path = dir.join(candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

fn main() -> ExitCode {
    let Some(host_exe) = resolve_host_binary() else {
        eprintln!("piulink-host: unable to locate sibling PiuLink.Host.exe");
        return ExitCode::FAILURE;
    };

    let mut args: Vec<OsString> = Vec::with_capacity(8);
    args.push(OsString::from("--cli"));
    args.extend(std::env::args_os().skip(1));

    match Command::new(&host_exe)
        .args(&args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
    {
        Ok(status) => {
            let code = status.code().unwrap_or(1);
            ExitCode::from((code & 0xFF) as u8)
        }
        Err(err) => {
            eprintln!("piulink-host: failed to launch {}: {err}", host_exe.display());
            ExitCode::FAILURE
        }
    }
}
