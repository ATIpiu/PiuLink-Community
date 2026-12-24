//! Pure-Rust `PiuLink.ShareTarget.exe` (replaces `PiuLink.ShareTarget.csproj` + C++ launcher).

use anyhow::{bail, Result};
use piulink_host_core::shared_text;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, ExitCode};

fn host_executable_beside() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for name in ["PiuLink.Host.exe", "piulink-host-app.exe"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn run() -> Result<()> {
    // Always prune expired shared-text files (> 7 days) on startup.
    let _ = shared_text::prune_expired();

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        println!(
            "PiuLink.ShareTarget (Pure Rust)\n\
             \n\
             Usage:\n\
               PiuLink.ShareTarget.exe --text <text> [--stage-only]\n\
               PiuLink.ShareTarget.exe --stdin [--stage-only]\n\
               PiuLink.ShareTarget.exe --file <path...>"
        );
        return Ok(());
    }

    let stage_only = args.iter().any(|a| a == "--stage-only");
    match args[0].as_str() {
        "--text" => {
            let Some(text) = args.get(1) else {
                bail!("--text requires a text payload");
            };
            let id = shared_text::create_shared_text(text)?;
            let path = shared_text::path_for(id);
            if stage_only {
                println!("{} {}", id, path.display());
                return Ok(());
            }
            if let Some(host) = host_executable_beside() {
                let status = Command::new(host)
                    .args(["--send-shared-text", &id.to_string()])
                    .status()?;
                if !status.success() {
                    shared_text::delete_shared_text(id);
                    bail!("PiuLink.Host.exe failed to accept shared text");
                }
            } else {
                println!("Staged shared text {} at {}", id, path.display());
            }
        }
        "--stdin" => {
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text)?;
            let id = shared_text::create_shared_text(&text)?;
            let path = shared_text::path_for(id);
            if stage_only {
                println!("{} {}", id, path.display());
                return Ok(());
            }
            if let Some(host) = host_executable_beside() {
                let status = Command::new(host)
                    .args(["--send-shared-text", &id.to_string()])
                    .status()?;
                if !status.success() {
                    shared_text::delete_shared_text(id);
                    bail!("PiuLink.Host.exe failed to accept shared text");
                }
            } else {
                println!("{} {}", id, path.display());
            }
        }
        "--file" => {
            let files: Vec<&String> = args.iter().skip(1).filter(|a| *a != "--stage-only").collect();
            if files.is_empty() {
                bail!("--file requires at least one path (usage: PiuLink.ShareTarget.exe --file <path...>)");
            }
            for f in &files {
                let p = std::path::Path::new(f.as_str());
                if !p.exists() {
                    bail!("Shared file does not exist or is inaccessible: {f}");
                }
            }
            if let Some(host) = host_executable_beside() {
                let mut cmd = Command::new(host);
                cmd.arg("--send");
                for f in &files {
                    cmd.arg(f);
                }
                let status = cmd.status().map_err(|e| {
                    anyhow::anyhow!("Failed to launch PiuLink.Host.exe for file sharing: {e}")
                })?;
                if !status.success() {
                    bail!(
                        "PiuLink.Host.exe rejected shared files (exit code: {:?})",
                        status.code()
                    );
                }
            } else {
                for f in files {
                    println!("Staged file: {f}");
                }
            }
        }
        other => bail!("Unknown option: {other}"),
    }

    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("PiuLink.ShareTarget error: {err}");
            ExitCode::FAILURE
        }
    }
}
