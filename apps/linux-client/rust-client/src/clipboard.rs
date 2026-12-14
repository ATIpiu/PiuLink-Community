//! Linux clipboard sync helper supporting Wayland (`wl-copy`/`wl-paste`) and X11 (`xclip`/`xsel`).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardStatus {
    pub backend: String,
    pub available: bool,
    pub session_type: String,
}

#[cfg(unix)]
fn which_exists(bin: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {bin} >/dev/null 2>&1")])
        .status()
        .is_ok_and(|s| s.success())
}

pub fn detect_clipboard_backend() -> ClipboardStatus {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let session_type = if is_wayland {
        "wayland"
    } else if std::env::var_os("DISPLAY").is_some() {
        "x11"
    } else {
        "headless"
    }
    .to_string();

    #[cfg(unix)]
    {
        if is_wayland && which_exists("wl-copy") && which_exists("wl-paste") {
            return ClipboardStatus {
                backend: "wl-clipboard".to_string(),
                available: true,
                session_type,
            };
        }
        if which_exists("xclip") {
            return ClipboardStatus {
                backend: "xclip".to_string(),
                available: true,
                session_type,
            };
        }
        if which_exists("xsel") {
            return ClipboardStatus {
                backend: "xsel".to_string(),
                available: true,
                session_type,
            };
        }
    }

    ClipboardStatus {
        backend: "none".to_string(),
        available: false,
        session_type,
    }
}

pub fn read_clipboard_text() -> Result<String> {
    let status = detect_clipboard_backend();
    match status.backend.as_str() {
        "wl-clipboard" => {
            let out = Command::new("wl-paste").arg("--no-newline").output()?;
            if !out.status.success() {
                bail!("wl-paste exited with {}", out.status);
            }
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        }
        "xclip" => {
            let out = Command::new("xclip")
                .args(["-selection", "clipboard", "-o"])
                .output()?;
            if !out.status.success() {
                bail!("xclip exited with {}", out.status);
            }
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        }
        "xsel" => {
            let out = Command::new("xsel").args(["--clipboard", "--output"]).output()?;
            if !out.status.success() {
                bail!("xsel exited with {}", out.status);
            }
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        }
        _ => bail!("no supported Linux clipboard utility found (install wl-clipboard, xclip, or xsel)"),
    }
}

pub fn write_clipboard_text(text: &str) -> Result<()> {
    let status = detect_clipboard_backend();
    let (program, args): (&str, &[&str]) = match status.backend.as_str() {
        "wl-clipboard" => ("wl-copy", &[]),
        "xclip" => ("xclip", &["-selection", "clipboard", "-i"]),
        "xsel" => ("xsel", &["--clipboard", "--input"]),
        _ => bail!("no supported Linux clipboard utility found (install wl-clipboard, xclip, or xsel)"),
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let exit = child.wait()?;
    if !exit.success() {
        bail!("{program} exited with {exit}");
    }
    Ok(())
}
