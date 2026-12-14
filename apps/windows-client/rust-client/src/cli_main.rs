#[cfg(windows)]
mod shim {
    use std::ffi::OsStr;
    use std::path::PathBuf;
    use std::process::{Command, ExitCode, Stdio};

    const CTRL_C_EVENT: u32 = 0;
    const CTRL_BREAK_EVENT: u32 = 1;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }

    unsafe extern "system" fn ignore_ctrl_events(event: u32) -> i32 {
        if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
            1
        } else {
            0
        }
    }

    fn resolve_client_host_exe() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let dir = exe.parent()?;
        for candidate in ["PiuLink.Client.Rust.exe", "piulink-windows-client.exe"] {
            let path = dir.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }

    pub fn run() -> ExitCode {
        let Some(target) = resolve_client_host_exe() else {
            eprintln!(
                "Could not locate PiuLink.Client.Rust.exe next to piulink.exe."
            );
            return ExitCode::from(1);
        };

        unsafe {
            SetConsoleCtrlHandler(Some(ignore_ctrl_events), 1);
        }

        let status = Command::new(&target)
            .arg(OsStr::new("--piulink-cli"))
            .args(std::env::args_os().skip(1))
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status();

        unsafe {
            SetConsoleCtrlHandler(Some(ignore_ctrl_events), 0);
        }

        match status {
            Ok(exit) => ExitCode::from((exit.code().unwrap_or(1) & 0xFF) as u8),
            Err(error) => {
                eprintln!(
                    "Failed to launch {} for CLI dispatch: {error}",
                    target.display()
                );
                ExitCode::from(1)
            }
        }
    }
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    shim::run()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("PiuLink Windows Client requires Windows.");
    std::process::ExitCode::FAILURE
}
