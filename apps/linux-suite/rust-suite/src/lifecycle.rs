use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::doctor::{find_binary, resolve_home_dir};
use crate::spec::{
    discover_repo_root, is_forbidden_legacy_name, render_desktop_entry, render_systemd_unit,
    HostMode, DESKTOP_ENTRY_NAME, ICON_FILENAME, OPTIONAL_SUITE_BINARIES, REQUIRED_SUITE_BINARIES,
    SYSTEMD_UNIT_NAME,
};

#[derive(Debug, Clone)]
pub struct InstallUserOptions {
    pub bin_dir: PathBuf,
    pub home_dir: Option<PathBuf>,
    pub icon_path: Option<PathBuf>,
    pub dry_run: bool,
    pub skip_systemctl: bool,
    pub json: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallUserResult {
    pub home_dir: String,
    pub bin_dir: String,
    pub installed_binaries: Vec<String>,
    pub desktop_entry: String,
    pub systemd_unit: String,
    pub icon_installed: Option<String>,
    pub systemd_reloaded: bool,
    pub dry_run: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UninstallUserOptions {
    pub home_dir: Option<PathBuf>,
    pub purge_config: bool,
    pub dry_run: bool,
    pub skip_systemctl: bool,
    pub json: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallUserResult {
    pub home_dir: String,
    pub removed_paths: Vec<String>,
    pub config_preserved: bool,
    pub systemd_stopped: bool,
    pub dry_run: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SetupOptions {
    pub mode: HostMode,
    pub home_dir: Option<PathBuf>,
    pub bin_dir: Option<PathBuf>,
    pub enable_service: bool,
    pub skip_host_cmd: bool,
    pub skip_systemctl: bool,
    pub json: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupResult {
    pub mode: String,
    pub suite_version: String,
    pub config_path: String,
    pub desktop_entry: String,
    pub systemd_unit: String,
    pub host_setup_invoked: bool,
    pub service_enabled: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SuiteConfigFile {
    suite_version: String,
    mode: String,
    pure_rust: bool,
    client_exec: String,
    host_exec: String,
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
            .map_err(|e| format!("failed to chmod '{}' to {:o}: {e}", path.display(), mode))?;
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
    Ok(())
}

fn write_text_file(path: &Path, content: &str, mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create directory '{}': {e}", parent.display()))?;
    }
    let normalized = content.replace("\r\n", "\n");
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(path)
            .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
        file.write_all(normalized.as_bytes())
            .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
        set_mode(path, mode)?;
    }
    #[cfg(not(unix))]
    {
        fs::write(path, normalized.as_bytes())
            .map_err(|e| format!("failed to write '{}': {e}", path.display()))?;
        set_mode(path, mode)?;
    }
    Ok(())
}

fn resolve_default_icon(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if let Some(root) = discover_repo_root() {
        let candidate = root.join("assets/brand/exports/google-play/piulink-google-play-512.png");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let system_icon = PathBuf::from("/usr/share/icons/hicolor/512x512/apps").join(ICON_FILENAME);
    if system_icon.is_file() {
        return Some(system_icon);
    }
    None
}

fn run_systemctl_user(args: &[&str]) -> Result<(), String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .map_err(|e| format!("failed to invoke systemctl: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("systemctl --user {} exited with {}", args.join(" "), output.status)
        } else {
            stderr
        })
    }
}

pub fn install_user(opts: &InstallUserOptions) -> Result<InstallUserResult, String> {
    if !opts.bin_dir.is_dir() {
        return Err(format!(
            "binary source directory '{}' does not exist",
            opts.bin_dir.display()
        ));
    }

    // Reject legacy non-Rust artifacts in --bin-dir
    if let Ok(entries) = fs::read_dir(&opts.bin_dir) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                if is_forbidden_legacy_name(name) {
                    return Err(format!(
                        "refusing to install legacy non-Rust artifact '{}' found in '{}'",
                        name,
                        opts.bin_dir.display()
                    ));
                }
            }
        }
    }

    let mut missing = Vec::new();
    for bin in REQUIRED_SUITE_BINARIES {
        if !opts.bin_dir.join(bin).is_file() {
            missing.push(*bin);
        }
    }
    if !missing.is_empty() {
        return Err(format!(
            "missing required pure-Rust suite binaries in '{}': {}",
            opts.bin_dir.display(),
            missing.join(", ")
        ));
    }

    let home_dir = resolve_home_dir(opts.home_dir.as_deref());
    let dest_bin_dir = home_dir.join(".local/bin");
    let apps_dir = home_dir.join(".local/share/applications");
    let icons_dir = home_dir.join(".local/share/icons/hicolor/512x512/apps");
    let systemd_dir = home_dir.join(".config/systemd/user");

    let mut installed_binaries = Vec::new();
    let mut notes = Vec::new();

    if !opts.dry_run {
        fs::create_dir_all(&dest_bin_dir)
            .map_err(|e| format!("failed to create '{}': {e}", dest_bin_dir.display()))?;
    }

    for bin in REQUIRED_SUITE_BINARIES
        .iter()
        .chain(OPTIONAL_SUITE_BINARIES.iter())
    {
        let src = opts.bin_dir.join(bin);
        if !src.is_file() {
            continue;
        }
        let dst = dest_bin_dir.join(bin);
        if !opts.dry_run {
            let tmp = dst.with_extension(format!("tmp.{}", std::process::id()));
            fs::copy(&src, &tmp).map_err(|e| {
                format!(
                    "failed to copy '{}' to '{}': {e}",
                    src.display(),
                    tmp.display()
                )
            })?;
            if let Err(e) = set_mode(&tmp, 0o755) {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
            if let Err(e) = fs::rename(&tmp, &dst) {
                let _ = fs::remove_file(&tmp);
                return Err(format!(
                    "failed to atomically replace '{}' from '{}': {e}",
                    dst.display(),
                    tmp.display()
                ));
            }
        }
        installed_binaries.push(dst.display().to_string());
    }

    let icon_installed = match resolve_default_icon(opts.icon_path.as_deref()) {
        Some(src_icon) => {
            let dst_icon = icons_dir.join(ICON_FILENAME);
            if !opts.dry_run {
                fs::create_dir_all(&icons_dir)
                    .map_err(|e| format!("failed to create '{}': {e}", icons_dir.display()))?;
                fs::copy(&src_icon, &dst_icon).map_err(|e| {
                    format!(
                        "failed to copy icon '{}' to '{}': {e}",
                        src_icon.display(),
                        dst_icon.display()
                    )
                })?;
                set_mode(&dst_icon, 0o644)?;
            }
            Some(dst_icon.display().to_string())
        }
        None => {
            notes.push("brand icon not found; skipped icon installation".to_string());
            None
        }
    };

    let client_exec = dest_bin_dir.join("piulink-linux-client");
    let desktop_path = apps_dir.join(DESKTOP_ENTRY_NAME);
    let unit_path = systemd_dir.join(SYSTEMD_UNIT_NAME);

    if !opts.dry_run {
        write_text_file(
            &desktop_path,
            &render_desktop_entry(&client_exec.display().to_string()),
            0o644,
        )?;
        write_text_file(
            &unit_path,
            &render_systemd_unit("%h/.local/bin/piulink-linux-host"),
            0o644,
        )?;
    }

    let systemd_reloaded = if opts.dry_run || opts.skip_systemctl {
        false
    } else {
        match run_systemctl_user(&["daemon-reload"]) {
            Ok(()) => true,
            Err(err) => {
                notes.push(format!("systemctl --user daemon-reload skipped: {err}"));
                false
            }
        }
    };

    Ok(InstallUserResult {
        home_dir: home_dir.display().to_string(),
        bin_dir: dest_bin_dir.display().to_string(),
        installed_binaries,
        desktop_entry: desktop_path.display().to_string(),
        systemd_unit: unit_path.display().to_string(),
        icon_installed,
        systemd_reloaded,
        dry_run: opts.dry_run,
        notes,
    })
}

pub fn uninstall_user(opts: &UninstallUserOptions) -> Result<UninstallUserResult, String> {
    let home_dir = resolve_home_dir(opts.home_dir.as_deref());
    let mut removed_paths = Vec::new();
    let mut notes = Vec::new();

    let systemd_stopped = if opts.dry_run || opts.skip_systemctl {
        false
    } else {
        match run_systemctl_user(&["disable", "--now", SYSTEMD_UNIT_NAME]) {
            Ok(()) => true,
            Err(err) => {
                notes.push(format!("systemctl --user disable --now skipped: {err}"));
                false
            }
        }
    };

    let mut targets: Vec<PathBuf> = REQUIRED_SUITE_BINARIES
        .iter()
        .chain(OPTIONAL_SUITE_BINARIES.iter())
        .map(|bin| home_dir.join(".local/bin").join(bin))
        .collect();

    for legacy in [
        "piulink-host",
        "piulink-client",
        "piulink-host-setup-user",
        "piulink-suite-setup",
    ] {
        targets.push(home_dir.join(".local/bin").join(legacy));
    }

    targets.push(home_dir.join(".local/share/applications").join(DESKTOP_ENTRY_NAME));
    targets.push(home_dir.join(".local/share/applications/piulink-client.desktop"));
    targets.push(home_dir.join(".local/share/applications/piulink-suite-setup.desktop"));
    targets.push(
        home_dir
            .join(".local/share/icons/hicolor/512x512/apps")
            .join(ICON_FILENAME),
    );
    targets.push(
        home_dir
            .join(".local/share/icons/hicolor/512x512/apps/piulink-client.png"),
    );
    targets.push(
        home_dir
            .join(".config/systemd/user")
            .join(SYSTEMD_UNIT_NAME),
    );

    for path in targets {
        if path.exists() || path.is_symlink() {
            if !opts.dry_run {
                fs::remove_file(&path)
                    .map_err(|e| format!("failed to remove '{}': {e}", path.display()))?;
            }
            removed_paths.push(path.display().to_string());
        }
    }

    // Always remove ephemeral cache directories on uninstall while preserving config/pairings.
    for cache_dir in [
        home_dir.join(".cache/piulink"),
        home_dir.join(".cache/piulink-linux"),
    ] {
        if cache_dir.exists() {
            if !opts.dry_run {
                fs::remove_dir_all(&cache_dir)
                    .map_err(|e| format!("failed to remove '{}': {e}", cache_dir.display()))?;
            }
            removed_paths.push(cache_dir.display().to_string());
        }
    }

    if opts.purge_config {
        for dir in [
            home_dir.join(".config/piulink"),
            home_dir.join(".local/share/piulink-linux"),
            home_dir.join(".local/share/piulink"),
            home_dir.join(".local/state/piulink"),
        ] {
            if dir.exists() {
                if !opts.dry_run {
                    fs::remove_dir_all(&dir)
                        .map_err(|e| format!("failed to remove '{}': {e}", dir.display()))?;
                }
                removed_paths.push(dir.display().to_string());
            }
        }
    } else {
        notes.push("user configuration and pairings preserved (pass --purge-config to remove)".to_string());
    }

    if !opts.dry_run && !opts.skip_systemctl {
        let _ = run_systemctl_user(&["daemon-reload"]);
    }

    Ok(UninstallUserResult {
        home_dir: home_dir.display().to_string(),
        removed_paths,
        config_preserved: !opts.purge_config,
        systemd_stopped,
        dry_run: opts.dry_run,
        notes,
    })
}

pub fn setup_suite(opts: &SetupOptions, suite_version: &str) -> Result<SetupResult, String> {
    let home_dir = resolve_home_dir(opts.home_dir.as_deref());
    let config_dir = home_dir.join(".config/piulink");
    let data_dir = home_dir.join(".local/share/piulink-linux");

    fs::create_dir_all(&config_dir)
        .map_err(|e| format!("failed to create '{}': {e}", config_dir.display()))?;
    fs::create_dir_all(&data_dir)
        .map_err(|e| format!("failed to create '{}': {e}", data_dir.display()))?;
    set_mode(&config_dir, 0o700)?;
    set_mode(&data_dir, 0o700)?;

    let client_bin = find_binary("piulink-linux-client", opts.bin_dir.as_deref(), &home_dir)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/piulink-linux-client"));
    let host_bin = find_binary("piulink-linux-host", opts.bin_dir.as_deref(), &home_dir)
        .unwrap_or_else(|| PathBuf::from("/usr/bin/piulink-linux-host"));

    let config_path = config_dir.join("suite.json");
    let config = SuiteConfigFile {
        suite_version: suite_version.to_string(),
        mode: opts.mode.as_str().to_string(),
        pure_rust: true,
        client_exec: client_bin.display().to_string(),
        host_exec: host_bin.display().to_string(),
    };
    let json = serde_json::to_string_pretty(&config)
        .map_err(|e| format!("failed to serialize suite config: {e}"))?;
    write_text_file(&config_path, &(json + "\n"), 0o600)?;

    let desktop_path = home_dir
        .join(".local/share/applications")
        .join(DESKTOP_ENTRY_NAME);
    write_text_file(
        &desktop_path,
        &render_desktop_entry(&client_bin.display().to_string()),
        0o644,
    )?;

    let unit_path = home_dir
        .join(".config/systemd/user")
        .join(SYSTEMD_UNIT_NAME);
    let unit_exec = if host_bin.starts_with(&home_dir) {
        let rel = host_bin.strip_prefix(&home_dir).unwrap_or(&host_bin);
        format!("%h/{}", rel.display().to_string().replace('\\', "/"))
    } else {
        host_bin.display().to_string()
    };
    write_text_file(&unit_path, &render_systemd_unit(&unit_exec), 0o644)?;

    let mut notes = Vec::new();
    let mut host_setup_invoked = false;

    if !opts.skip_host_cmd {
        if host_bin.is_file() {
            match Command::new(&host_bin)
                .args(["setup", opts.mode.as_str()])
                .output()
            {
                Ok(out) if out.status.success() => {
                    host_setup_invoked = true;
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    notes.push(format!(
                        "piulink-linux-host setup {} returned {}: {}",
                        opts.mode.as_str(),
                        out.status,
                        stderr
                    ));
                }
                Err(err) => {
                    notes.push(format!("failed to invoke piulink-linux-host setup: {err}"));
                }
            }
        } else {
            notes.push(format!(
                "piulink-linux-host not found at '{}'; skipped host-specific setup",
                host_bin.display()
            ));
        }
    }

    let mut service_enabled = false;
    if !opts.skip_systemctl {
        if let Err(err) = run_systemctl_user(&["daemon-reload"]) {
            notes.push(format!("systemctl --user daemon-reload skipped: {err}"));
        } else if opts.enable_service {
            match run_systemctl_user(&["enable", "--now", SYSTEMD_UNIT_NAME]) {
                Ok(()) => service_enabled = true,
                Err(err) => notes.push(format!("systemctl --user enable --now skipped: {err}")),
            }
        }
    }

    Ok(SetupResult {
        mode: opts.mode.as_str().to_string(),
        suite_version: suite_version.to_string(),
        config_path: config_path.display().to_string(),
        desktop_entry: desktop_path.display().to_string(),
        systemd_unit: unit_path.display().to_string(),
        host_setup_invoked,
        service_enabled,
        notes,
    })
}
