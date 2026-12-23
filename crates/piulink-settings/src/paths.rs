//! Suite privilege boundary path helpers.
//!
//! Strictly separates:
//! - User-mode Client settings (`settings.json`), writable by the interactive user:
//!   - Windows: `%LOCALAPPDATA%\PiuLink\settings.json`
//!   - macOS:   `~/Library/Application Support/PiuLink/settings.json`
//!   - Linux:   `$XDG_CONFIG_HOME/piulink/settings.json` (fallback `~/.config/piulink/settings.json`)
//!   - Mobile:  `<app_files_dir>/piulink/settings.json`
//! - Admin / Service Host settings (`host-settings.json`), protected by SYSTEM/root ACLs:
//!   - Windows: `%ProgramData%\PiuLink\host-settings.json`
//!   - macOS:   `/Library/Application Support/PiuLink/host-settings.json`
//!   - Linux:   `/etc/piulink/host-settings.json`

use crate::error::{Result, SettingsError};
use std::path::{Path, PathBuf};

pub const CLIENT_SETTINGS_FILENAME: &str = "settings.json";
pub const HOST_SETTINGS_FILENAME: &str = "host-settings.json";

/// Privilege scope of a settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivilegeScope {
    /// User-mode client (and optional user-mode preferences).
    UserClient,
    /// Elevated/service host daemon (SYSTEM on Windows, root/service user on Unix).
    ServiceHost,
}

/// Resolved filesystem paths for a single settings store (primary, lock, rolling backup).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsFilePaths {
    pub scope: PrivilegeScope,
    pub primary: PathBuf,
    pub lock: PathBuf,
    pub backup: PathBuf,
}

impl SettingsFilePaths {
    /// Derive `.lock` and `.bak` companion paths from any primary settings file path.
    pub fn from_primary(scope: PrivilegeScope, primary: PathBuf) -> Self {
        let lock = append_extension(&primary, "lock");
        let backup = append_extension(&primary, "bak");
        Self {
            scope,
            primary,
            lock,
            backup,
        }
    }

    /// Resolve the default user-mode client settings path for the current OS.
    pub fn default_client() -> Self {
        Self::from_primary(PrivilegeScope::UserClient, default_client_settings_path())
    }

    /// Resolve the default admin/service host settings path for the current OS.
    pub fn default_service_host() -> Self {
        Self::from_primary(
            PrivilegeScope::ServiceHost,
            default_service_host_settings_path(),
        )
    }

    /// Resolve mobile/embedded client settings path anchored under `<app_files_dir>/piulink/settings.json`.
    pub fn mobile_client(app_files_dir: impl AsRef<Path>) -> Self {
        Self::from_primary(
            PrivilegeScope::UserClient,
            app_files_dir
                .as_ref()
                .join("piulink")
                .join(CLIENT_SETTINGS_FILENAME),
        )
    }
}

/// Pair of user-mode client and service-mode host paths for Suite installations,
/// enforcing that they never collide on the same path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuitePrivilegePaths {
    pub client: SettingsFilePaths,
    pub host: SettingsFilePaths,
}

impl SuitePrivilegePaths {
    /// Default OS-standard Suite paths.
    pub fn detect() -> Result<Self> {
        Self::new(
            SettingsFilePaths::default_client(),
            SettingsFilePaths::default_service_host(),
        )
    }

    /// Construct from explicit paths, validating that client and host paths are distinct.
    pub fn new(client: SettingsFilePaths, host: SettingsFilePaths) -> Result<Self> {
        ensure_distinct_privilege_boundary(&client.primary, &host.primary)?;
        Ok(Self { client, host })
    }
}

/// Validate that a user-mode client settings path and a service-mode host settings path
/// do not resolve to the same file (prevents local privilege escalation in Suite installs).
pub fn ensure_distinct_privilege_boundary(client_path: &Path, host_path: &Path) -> Result<()> {
    let c_norm = normalize_for_compare(client_path);
    let h_norm = normalize_for_compare(host_path);
    if c_norm == h_norm {
        return Err(SettingsError::PrivilegeBoundaryViolation {
            client: client_path.to_path_buf(),
            host: host_path.to_path_buf(),
        });
    }
    Ok(())
}

/// Returns the canonical user-mode client settings path for the current platform:
/// - Windows: `%LOCALAPPDATA%\PiuLink\settings.json`
/// - macOS:   `~/Library/Application Support/PiuLink/settings.json`
/// - Linux:   `$XDG_CONFIG_HOME/piulink/settings.json` (or `$HOME/.config/piulink/settings.json`)
pub fn default_client_settings_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            if !local_app_data.trim().is_empty() {
                return PathBuf::from(local_app_data)
                    .join("PiuLink")
                    .join(CLIENT_SETTINGS_FILENAME);
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            if !profile.trim().is_empty() {
                return PathBuf::from(profile)
                    .join("AppData")
                    .join("Local")
                    .join("PiuLink")
                    .join(CLIENT_SETTINGS_FILENAME);
            }
        }
        PathBuf::from("PiuLink").join(CLIENT_SETTINGS_FILENAME)
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("PiuLink")
                    .join(CLIENT_SETTINGS_FILENAME);
            }
        }
        PathBuf::from("PiuLink").join(CLIENT_SETTINGS_FILENAME)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg)
                    .join("piulink")
                    .join(CLIENT_SETTINGS_FILENAME);
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            if !home.trim().is_empty() {
                return PathBuf::from(home)
                    .join(".config")
                    .join("piulink")
                    .join(CLIENT_SETTINGS_FILENAME);
            }
        }
        PathBuf::from("piulink").join(CLIENT_SETTINGS_FILENAME)
    }
}

/// Returns the canonical admin/service host settings path for the current platform:
/// - Windows: `%ProgramData%\PiuLink\host-settings.json`
/// - macOS:   `/Library/Application Support/PiuLink/host-settings.json`
/// - Linux:   `/etc/piulink/host-settings.json`
pub fn default_service_host_settings_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(program_data) = std::env::var("ProgramData") {
            if !program_data.trim().is_empty() {
                return PathBuf::from(program_data)
                    .join("PiuLink")
                    .join(HOST_SETTINGS_FILENAME);
            }
        }
        PathBuf::from(r"C:\ProgramData")
            .join("PiuLink")
            .join(HOST_SETTINGS_FILENAME)
    }

    #[cfg(target_os = "macos")]
    {
        PathBuf::from("/Library/Application Support/PiuLink").join(HOST_SETTINGS_FILENAME)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        PathBuf::from("/etc/piulink").join(HOST_SETTINGS_FILENAME)
    }
}

fn append_extension(path: &Path, extra_ext: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".");
    os.push(extra_ext);
    PathBuf::from(os)
}

fn normalize_for_compare(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}
