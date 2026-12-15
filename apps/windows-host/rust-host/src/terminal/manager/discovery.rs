use rand::RngCore;
use std::path::PathBuf;

pub fn default_history_directory() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local)
                .join("PiuLink")
                .join("TerminalHistory");
        }
    }
    PathBuf::from(".").join("PiuLink").join("TerminalHistory")
}

pub fn find_executable_on_path(file_name: &str) -> Option<PathBuf> {
    let path_env = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_env) {
        let candidate = dir.join(file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn resolve_pwsh_executable() -> Option<PathBuf> {
    if let Some(found) = find_executable_on_path("pwsh.exe") {
        return Some(found);
    }
    let default_install = PathBuf::from(r"C:\Program Files\PowerShell\7\pwsh.exe");
    if default_install.is_file() {
        return Some(default_install);
    }
    None
}

pub fn detect_default_shell() -> &'static str {
    if resolve_pwsh_executable().is_some() {
        "pwsh"
    } else {
        "powershell"
    }
}

pub fn resolve_shell(requested: Option<&str>) -> Result<(String, String), String> {
    let normalized = match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_ascii_lowercase(),
        None => detect_default_shell().to_string(),
    };
    match normalized.as_str() {
        "pwsh" | "pwsh.exe" => {
            if let Some(pwsh) = resolve_pwsh_executable() {
                Ok(("pwsh".to_string(), format!("\"{}\" -NoLogo", pwsh.display())))
            } else {
                Ok(("powershell".to_string(), "powershell.exe -NoLogo".to_string()))
            }
        }
        "powershell" | "powershell.exe" => {
            Ok(("powershell".to_string(), "powershell.exe -NoLogo".to_string()))
        }
        "cmd" | "cmd.exe" => Ok(("cmd".to_string(), "cmd.exe".to_string())),
        _ => Err(format!(
            "Unsupported shell '{}'. Supported values: pwsh, powershell, cmd.",
            requested.unwrap_or("")
        )),
    }
}

pub fn resolve_windows_terminal_executable() -> Option<PathBuf> {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let candidate = PathBuf::from(local)
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    find_executable_on_path("wt.exe")
}

pub(super) fn random_hex_token(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut s = String::with_capacity(byte_len * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}
