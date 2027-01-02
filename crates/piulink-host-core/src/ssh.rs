//! Pure-Rust Windows OpenSSH server status probe & `authorized_keys` CRUD manager.

use crate::config::atomic_write;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_SSH_PORT: u16 = 22;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshServerStatus {
    pub installed: bool,
    pub running: bool,
    pub status: String,
    pub username: String,
    pub port: u16,
    pub authorized_keys_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshAuthorizedKey {
    pub key_type: String,
    pub key_data: String,
    pub comment: String,
    pub raw_line: String,
}

static KEY_FILE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn device_key_tag(fp: &str) -> Result<String> {
    if fp.len() != 64 || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Invalid SSH device identity");
    }
    Ok(format!("piulink-device={}", fp.to_ascii_uppercase()))
}

/// Manages `authorized_keys` file operations and OpenSSH server probing.
#[derive(Debug, Clone)]
pub struct SshManager {
    authorized_keys_path: PathBuf,
    sshd_config_path: PathBuf,
}

impl Default for SshManager {
    fn default() -> Self {
        Self {
            authorized_keys_path: default_authorized_keys_path(),
            sshd_config_path: default_sshd_config_path(),
        }
    }
}

impl SshManager {
    pub fn new(authorized_keys_path: PathBuf, sshd_config_path: PathBuf) -> Self {
        Self {
            authorized_keys_path,
            sshd_config_path,
        }
    }

    pub fn authorized_keys_path(&self) -> &Path {
        &self.authorized_keys_path
    }

    pub fn configured_port(&self) -> u16 {
        parse_sshd_config_port(&self.sshd_config_path).unwrap_or(DEFAULT_SSH_PORT)
    }

    pub fn probe_status(&self) -> SshServerStatus {
        let username = std::env::var("USERNAME")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "user".to_string());
        let port = self.configured_port();
        let installed = is_sshd_service_registered();
        let running = TcpStream::connect_timeout(
            &SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(120),
        )
        .is_ok();

        let status = if running {
            "Running".to_string()
        } else if installed {
            "Stopped".to_string()
        } else {
            "Not installed".to_string()
        };

        SshServerStatus {
            installed,
            running,
            status,
            username,
            port,
            authorized_keys_path: self.authorized_keys_path.to_string_lossy().to_string(),
        }
    }

    /// Reads and parses all valid OpenSSH public keys from `authorized_keys`.
    pub(crate) fn authorize_device_key(&self, fp: &str, key: &str) -> Result<()> {
        let _guard = KEY_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tag = device_key_tag(fp)?;
        let parsed = parse_single_key(key)?;
        let mut lines = self.read_raw_lines()?;
        for existing in lines.iter().filter_map(|line| parse_single_key(line).ok()) {
            if existing.key_type == parsed.key_type && existing.key_data == parsed.key_data {
                // User-managed keys must keep their original ownership and options.
                if existing.comment.starts_with("piulink-device=") && existing.comment != tag {
                    bail!("SSH key belongs to another paired device");
                }
                return Ok(());
            }
        }
        lines.push(format!("{} {} {}", parsed.key_type, parsed.key_data, tag));
        self.write_raw_lines(&lines)
    }

    pub(crate) fn revoke_device_keys(&self, fp: &str) -> Result<()> {
        let _guard = KEY_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let tag = device_key_tag(fp)?;
        let mut lines = self.read_raw_lines()?;
        let count = lines.len();
        lines.retain(|line| !parse_single_key(line).is_ok_and(|key| key.comment == tag));
        if count != lines.len() {
            self.write_raw_lines(&lines)?;
        }
        Ok(())
    }

    pub fn list_keys(&self) -> Result<Vec<SshAuthorizedKey>> {
        if !self.authorized_keys_path.is_file() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.authorized_keys_path)?;
        Ok(parse_authorized_keys(&content))
    }

    /// Adds a public key to `authorized_keys` (idempotent: replaces matching key line while
    /// preserving comments, blank lines, and unrelated key options).
    pub fn add_key(&self, public_key: &str) -> Result<SshAuthorizedKey> {
        let _guard = KEY_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let parsed = parse_single_key(public_key)?;
        let mut lines = self.read_raw_lines()?;
        let mut replaced = false;
        for line in &mut lines {
            if let Ok(existing) = parse_single_key(line) {
                if existing.key_type == parsed.key_type && existing.key_data == parsed.key_data {
                    *line = parsed.raw_line.clone();
                    replaced = true;
                    break;
                }
            }
        }
        if !replaced {
            lines.push(parsed.raw_line.clone());
        }
        self.write_raw_lines(&lines)?;
        Ok(parsed)
    }

    /// Removes a public key by exact key match only (exact `raw_line`, parsed `(key_type, key_data)`,
    /// or exact `key_data`). Preserves all comments, blank lines, and other keys/options.
    /// Returns `true` if at least one key was removed.
    pub fn remove_key(&self, selector: &str) -> Result<bool> {
        let _guard = KEY_FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let needle = selector.trim();
        if needle.is_empty() {
            bail!("Key selector cannot be empty.");
        }
        let mut lines = self.read_raw_lines()?;
        let before = lines.len();
        let parsed_needle = parse_single_key(needle).ok();
        lines.retain(|line| {
            let Ok(k) = parse_single_key(line) else {
                // Preserve comments, blank lines, and unrecognized lines verbatim.
                return true;
            };
            if let Some(ref target) = parsed_needle {
                !(k.key_type == target.key_type && k.key_data == target.key_data)
            } else {
                k.key_data != needle && k.raw_line != needle
            }
        });
        let removed = lines.len() != before;
        if removed {
            self.write_raw_lines(&lines)?;
        }
        Ok(removed)
    }

    fn read_raw_lines(&self) -> Result<Vec<String>> {
        if !self.authorized_keys_path.is_file() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.authorized_keys_path)?;
        Ok(content.lines().map(ToOwned::to_owned).collect())
    }

    fn write_raw_lines(&self, lines: &[String]) -> Result<()> {
        if let Some(parent) = self.authorized_keys_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = String::new();
        for line in lines {
            out.push_str(line);
            out.push('\n');
        }
        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let parent = self
                .authorized_keys_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let tmp = parent.join(format!(
                ".authorized_keys.tmp.{}.{}",
                std::process::id(),
                uuid::Uuid::new_v4().simple()
            ));
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)?;
            file.write_all(out.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
            if let Err(err) = fs::rename(&tmp, &self.authorized_keys_path) {
                let _ = fs::remove_file(&tmp);
                return Err(err.into());
            }
        }
        #[cfg(windows)]
        {
            if is_administrators_authorized_keys_path(&self.authorized_keys_path) {
                use std::io::Write;
                use std::os::windows::ffi::OsStrExt;
                use windows_sys::Win32::Storage::FileSystem::{
                    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
                };
                let parent = self
                    .authorized_keys_path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or_else(|| Path::new("."));
                let tmp = parent.join(format!(
                    ".authorized_keys.tmp.{}.{}",
                    std::process::id(),
                    uuid::Uuid::new_v4().simple()
                ));
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp)?;
                file.write_all(out.as_bytes())?;
                file.sync_all()?;
                drop(file);
                if let Err(err) = harden_administrators_authorized_keys_acl(&tmp) {
                    let _ = fs::remove_file(&tmp);
                    return Err(err);
                }
                let src_w: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
                let dst_w: Vec<u16> = self
                    .authorized_keys_path
                    .as_os_str()
                    .encode_wide()
                    .chain(Some(0))
                    .collect();
                if unsafe {
                    MoveFileExW(
                        src_w.as_ptr(),
                        dst_w.as_ptr(),
                        MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                    )
                } == 0
                {
                    let err = std::io::Error::last_os_error();
                    let _ = fs::remove_file(&tmp);
                    return Err(err.into());
                }
            } else {
                atomic_write(&self.authorized_keys_path, out.as_bytes())?;
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            atomic_write(&self.authorized_keys_path, out.as_bytes())?;
        }
        Ok(())
    }
}

/// Returns `true` when `path` targets Windows OpenSSH's `administrators_authorized_keys`.
pub fn is_administrators_authorized_keys_path(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("administrators_authorized_keys"))
}

/// Builds `icacls` arguments that restrict `administrators_authorized_keys` to SYSTEM and
/// Administrators using well-known SIDs so the command works across all Windows UI locales.
pub fn build_icacls_hardening_args(path: &Path) -> Vec<String> {
    vec![
        path.to_string_lossy().into_owned(),
        "/inheritance:r".to_string(),
        "/grant:r".to_string(),
        "*S-1-5-18:(F)".to_string(),
        "*S-1-5-32-544:(F)".to_string(),
    ]
}

#[cfg(windows)]
fn resolve_icacls_exe() -> String {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    let sys_dir = if len > 0 && (len as usize) < buf.len() {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        format!("{root}\\System32")
    };
    format!("{sys_dir}\\icacls.exe")
}

#[cfg(windows)]
fn harden_administrators_authorized_keys_acl(path: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let args = build_icacls_hardening_args(path);
    let output = Command::new(resolve_icacls_exe())
        .args(&args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| anyhow::anyhow!("Failed to run icacls for {}: {e}", path.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        bail!(
            "icacls failed for {} (exit {:?}): {detail}",
            path.display(),
            output.status.code()
        );
    }
    Ok(())
}

pub fn default_authorized_keys_path() -> PathBuf {
    #[cfg(windows)]
    {
        if is_current_user_local_administrator() {
            if let Ok(program_data) = std::env::var("ProgramData") {
                if !program_data.is_empty() {
                    return PathBuf::from(program_data)
                        .join("ssh")
                        .join("administrators_authorized_keys");
                }
            }
            return PathBuf::from(r"C:\ProgramData\ssh\administrators_authorized_keys");
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.is_empty() {
            return PathBuf::from(profile).join(".ssh").join("authorized_keys");
        }
    }
    PathBuf::from(".ssh").join("authorized_keys")
}

#[cfg(windows)]
fn is_current_user_local_administrator() -> bool {
    use std::mem::size_of;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::{
        CheckTokenMembership, CreateWellKnownSid, GetTokenInformation, TokenLinkedToken,
        WinBuiltinAdministratorsSid, TOKEN_LINKED_TOKEN, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut sid_len = 68u32;
    let mut admin_sid = vec![0u8; sid_len as usize];
    if unsafe {
        CreateWellKnownSid(
            WinBuiltinAdministratorsSid,
            null_mut(),
            admin_sid.as_mut_ptr().cast(),
            &mut sid_len,
        )
    } == 0
    {
        return false;
    }

    let mut is_member: i32 = 0;
    if unsafe { CheckTokenMembership(null_mut(), admin_sid.as_mut_ptr().cast(), &mut is_member) } != 0
        && is_member != 0
    {
        return true;
    }

    let mut proc_token = null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut proc_token) } == 0
        || proc_token.is_null()
    {
        return false;
    }
    let proc_token = unsafe { OwnedHandle::from_raw_handle(proc_token) };
    let mut linked = TOKEN_LINKED_TOKEN {
        LinkedToken: null_mut(),
    };
    let mut out_len = 0u32;
    if unsafe {
        GetTokenInformation(
            proc_token.as_raw_handle(),
            TokenLinkedToken,
            (&mut linked as *mut TOKEN_LINKED_TOKEN).cast(),
            size_of::<TOKEN_LINKED_TOKEN>() as u32,
            &mut out_len,
        )
    } == 0
        || linked.LinkedToken.is_null()
    {
        return false;
    }
    let linked_token = unsafe { OwnedHandle::from_raw_handle(linked.LinkedToken) };
    let mut linked_member: i32 = 0;
    unsafe {
        CheckTokenMembership(
            linked_token.as_raw_handle(),
            admin_sid.as_mut_ptr().cast(),
            &mut linked_member,
        ) != 0
            && linked_member != 0
    }
}

const OPENSSH_ENABLE_SCRIPT: &str = "try { $ErrorActionPreference='Stop'; \
    $capability=Get-WindowsCapability -Online -Name 'OpenSSH.Server~~~~0.0.1.0'; \
    if ($capability.State -eq 'InstallPending') { exit 10 }; \
    if ($capability.State -ne 'Installed') { Add-WindowsCapability -Online -Name 'OpenSSH.Server~~~~0.0.1.0' | Out-Null; \
    $capability=Get-WindowsCapability -Online -Name 'OpenSSH.Server~~~~0.0.1.0' }; \
    if (!(Get-Service sshd -ErrorAction SilentlyContinue)) { \
    if ($capability.State -eq 'InstallPending') { exit 10 } else { exit 11 } }; \
    Set-Service sshd -StartupType Automatic; Start-Service sshd; \
    if (!(Get-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -ErrorAction SilentlyContinue)) { \
    New-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -DisplayName 'OpenSSH SSH Server (sshd)' -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow | Out-Null }; exit 0 \
    } catch { exit 1 }";

const OPENSSH_DISABLE_SCRIPT: &str = "try { $ErrorActionPreference='Stop'; \
    if (Get-Service sshd -ErrorAction SilentlyContinue) { Stop-Service sshd -ErrorAction SilentlyContinue; Set-Service sshd -StartupType Disabled }; \
    exit 0 } catch { exit 1 }";

/// Builds the UTF-16LE Base64 `-EncodedCommand` payload for Windows PowerShell OpenSSH setup.
pub fn build_openssh_encoded_command(enabled: bool) -> String {
    use base64::Engine;
    let script = if enabled {
        OPENSSH_ENABLE_SCRIPT
    } else {
        OPENSSH_DISABLE_SCRIPT
    };
    let bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Enables or disables the Windows OpenSSH server (`sshd`), matching `SshTerminalSetup.SetOpenSshAsync`.
/// First tries direct SCM service control when `sshd` is installed and accessible; otherwise
/// launches elevated Windows PowerShell (`runas`) to install/start/stop `sshd` and configure firewall.
pub fn set_openssh_enabled(enabled: bool) -> Result<()> {
    #[cfg(not(windows))]
    {
        let _ = enabled;
        bail!("OpenSSH service management is only supported on Windows.");
    }
    #[cfg(windows)]
    {
        if is_sshd_service_registered() {
            let direct = if enabled {
                crate::service_control::start_service("sshd")
            } else {
                crate::service_control::stop_service("sshd")
            };
            if direct.is_ok() {
                return Ok(());
            }
        }

        let ps = crate::install::system_powershell_exe();
        let encoded = build_openssh_encoded_command(enabled);
        let args = format!("-NoProfile -NonInteractive -EncodedCommand {encoded}");
        let code = crate::virtual_devices::run_elevated_executable(
            &ps,
            &args,
            ps.parent(),
            true,
        )?;
        match code {
            0 => Ok(()),
            10 => bail!("OpenSSH Server installation is pending a Windows restart."),
            11 => bail!("Windows reported OpenSSH Server installed, but the sshd service is not registered."),
            other => bail!("Windows OpenSSH configuration did not complete (exit {other})."),
        }
    }
}

pub fn default_sshd_config_path() -> PathBuf {
    if let Ok(program_data) = std::env::var("ProgramData") {
        if !program_data.is_empty() {
            return PathBuf::from(program_data).join("ssh").join("sshd_config");
        }
    }
    PathBuf::from(r"C:\ProgramData\ssh\sshd_config")
}

pub fn parse_sshd_config_port(path: &Path) -> Option<u16> {
    let content = fs::read_to_string(path).ok()?;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let key = parts.next()?;
        if key.eq_ignore_ascii_case("Port") {
            if let Some(val) = parts.next() {
                if let Ok(port) = val.parse::<u16>() {
                    if port > 0 {
                        return Some(port);
                    }
                }
            }
        }
    }
    None
}

pub fn parse_authorized_keys(content: &str) -> Vec<SshAuthorizedKey> {
    content
        .lines()
        .filter_map(|line| parse_single_key(line).ok())
        .collect()
}

fn is_supported_ssh_key_type(token: &str) -> bool {
    matches!(
        token,
        "ssh-ed25519"
            | "ssh-rsa"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "sk-ssh-ed25519@openssh.com"
            | "sk-ecdsa-sha2-nistp256@openssh.com"
    )
}

fn is_valid_base64_blob(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 16 || bytes.len() % 4 != 0 {
        return false;
    }
    let mut padding_seen = false;
    let mut pad_count = 0usize;
    for &b in bytes {
        if b == b'=' {
            padding_seen = true;
            pad_count += 1;
            if pad_count > 2 {
                return false;
            }
        } else if padding_seen {
            return false;
        } else if !(b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
            return false;
        }
    }
    true
}

const MAX_SSH_KEY_LINE_BYTES: usize = 16_384;
const MAX_SSH_KEY_DATA_BYTES: usize = 12_288;

fn verify_ssh_wire_header(key_type: &str, key_data: &str) -> bool {
    use base64::engine::{Config, DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
    use base64::{alphabet::STANDARD, Engine as _};

    if key_data.len() > MAX_SSH_KEY_DATA_BYTES {
        return false;
    }
    let engine = GeneralPurpose::new(
        &STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_allow_trailing_bits(true)
            .with_decode_padding_mode(DecodePaddingMode::RequireCanonical),
    );
    let Ok(decoded) = engine.decode(key_data) else {
        return false;
    };
    if decoded.len() < 4 {
        return false;
    }
    let alg_len = u32::from_be_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]) as usize;
    if alg_len == 0 || alg_len > 64 || decoded.len() < 4 + alg_len {
        return false;
    }
    std::str::from_utf8(&decoded[4..4 + alg_len]).is_ok_and(|alg| alg == key_type)
}

pub fn parse_single_key(line: &str) -> Result<SshAuthorizedKey> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        bail!("Empty or comment line is not a valid SSH public key.");
    }
    if trimmed.len() > MAX_SSH_KEY_LINE_BYTES {
        bail!("SSH public key line exceeds maximum allowed length.");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("SSH public key contains control characters.");
    }
    let mut parts = trimmed.split_whitespace();
    let Some(key_type) = parts.next() else {
        bail!("Missing SSH key type.");
    };
    if !is_supported_ssh_key_type(key_type) {
        bail!("Unsupported SSH key type or disallowed key options: {key_type}");
    }
    let Some(key_data) = parts.next() else {
        bail!("Missing SSH key material.");
    };
    if !is_valid_base64_blob(key_data) || !verify_ssh_wire_header(key_type, key_data) {
        bail!("Invalid base64 or SSH wire header in key material.");
    }
    let comment = parts.collect::<Vec<_>>().join(" ");
    let mut raw_line = String::new();
    raw_line.push_str(key_type);
    raw_line.push(' ');
    raw_line.push_str(key_data);
    if !comment.is_empty() {
        raw_line.push(' ');
        raw_line.push_str(&comment);
    }
    Ok(SshAuthorizedKey {
        key_type: key_type.to_string(),
        key_data: key_data.to_string(),
        comment,
        raw_line,
    })
}

#[cfg(windows)]
fn is_sshd_service_registered() -> bool {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };

    let subkey: Vec<u16> = r"SYSTEM\CurrentControlSet\Services\sshd"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key: HKEY = null_mut();
    let status = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut key) };
    if status == ERROR_SUCCESS {
        unsafe { RegCloseKey(key) };
        true
    } else {
        false
    }
}

#[cfg(not(windows))]
fn is_sshd_service_registered() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink-ssh-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ssh_authorized_keys_crud_and_sshd_config_port() {
        let dir = temp_dir("crud");
        let keys_path = dir.join("authorized_keys");
        let cfg_path = dir.join("sshd_config");
        fs::write(&cfg_path, "# comment\nPort 2222\n").unwrap();

        let key1 = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== alice@tablet";
        let key2 = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABAQMockKeyDataTwo1234567890== bob@laptop";

        // Seed file with a comment and an options-prefixed key that must be preserved.
        fs::write(
            &keys_path,
            "# Admin keys\nno-port-forwarding,from=\"10.0.0.1\" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPreservedOptKey1234567890== ops@bastion\n",
        )
        .unwrap();

        let mgr = SshManager::new(keys_path.clone(), cfg_path);
        assert_eq!(mgr.configured_port(), 2222);
        assert_eq!(mgr.list_keys().unwrap().len(), 0);

        let fp = "A1".repeat(32);
        let other = "B2".repeat(32);
        mgr.authorize_device_key(&fp, key1).unwrap();
        mgr.authorize_device_key(&fp, key1).unwrap();
        assert!(mgr.authorize_device_key(&other, key1).is_err());
        mgr.revoke_device_keys(&other).unwrap();
        assert_eq!(mgr.list_keys().unwrap().len(), 1);
        mgr.revoke_device_keys(&fp.to_ascii_lowercase()).unwrap();
        assert!(mgr.list_keys().unwrap().is_empty());
        let added1 = mgr.add_key(key1).unwrap();
        mgr.authorize_device_key(&fp, key1).unwrap();
        mgr.revoke_device_keys(&fp).unwrap();
        assert_eq!(mgr.list_keys().unwrap().len(), 1);
        assert_eq!(added1.key_type, "ssh-ed25519");
        assert_eq!(added1.comment, "alice@tablet");

        // Adding same key with updated comment deduplicates.
        mgr.add_key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== alice@ipad")
            .unwrap();
        mgr.add_key(key2).unwrap();

        let listed = mgr.list_keys().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].comment, "alice@ipad");

        // Reject invalid key & invalid base64
        assert!(mgr.add_key("not-a-key 123").is_err());
        assert!(mgr.add_key("ssh-ed25519 not-valid-base64===").is_err());
        assert!(mgr.add_key("ssh-ed25519 AAAA=BBBBCCCCDDDD").is_err());

        // Removing by comment MUST NOT delete any key
        assert!(!mgr.remove_key("alice@ipad").unwrap());
        assert_eq!(mgr.list_keys().unwrap().len(), 2);

        // Remove by full key and by exact key_data
        assert!(mgr.remove_key(key2).unwrap());
        assert_eq!(mgr.list_keys().unwrap().len(), 1);
        assert!(mgr
            .remove_key("AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901==")
            .unwrap());
        assert_eq!(mgr.list_keys().unwrap().len(), 0);
        assert!(!mgr.remove_key("nonexistent").unwrap());

        // Comment and options-prefixed key remain intact on disk
        let final_content = fs::read_to_string(&keys_path).unwrap();
        assert!(final_content.contains("# Admin keys"));
        assert!(final_content.contains("no-port-forwarding,from=\"10.0.0.1\""));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_single_key_rejects_options_and_accepts_valid_ed25519() {
        let valid = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== alice@laptop";
        let parsed = parse_single_key(valid).expect("valid ssh-ed25519 key should be accepted");
        assert_eq!(parsed.key_type, "ssh-ed25519");
        assert_eq!(parsed.key_data, "AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901==");
        assert_eq!(parsed.comment, "alice@laptop");

        for rejected in [
            r#"command="/bin/sh" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== evil"#,
            r#"permitopen="127.0.0.1:22" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== evil"#,
            r#"from="10.0.0.1" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== evil"#,
            r#"environment="FOO=bar" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== evil"#,
            r#"no-port-forwarding,command="/bin/sh" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataOne12345678901== evil"#,
        ] {
            assert!(
                parse_single_key(rejected).is_err(),
                "expected option-prefixed SSH key to be rejected: {rejected}"
            );
        }
    }

    #[test]
    fn openssh_encoded_command_produces_valid_utf16le_base64() {
        use base64::Engine;
        for enabled in [true, false] {
            let enc = build_openssh_encoded_command(enabled);
            let raw = base64::engine::general_purpose::STANDARD
                .decode(&enc)
                .unwrap();
            assert_eq!(raw.len() % 2, 0);
            let u16s: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let decoded = String::from_utf16(&u16s).unwrap();
            assert!(decoded.contains("sshd"));
            if enabled {
                assert!(decoded.contains("Start-Service sshd"));
                assert!(decoded.contains("OpenSSH-Server-In-TCP"));
            } else {
                assert!(decoded.contains("Stop-Service sshd"));
            }
        }
    }

    #[test]
    fn icacls_hardening_args_use_well_known_sids() {
        let admin_path = Path::new(r"C:\ProgramData\ssh\administrators_authorized_keys");
        assert!(is_administrators_authorized_keys_path(admin_path));
        assert!(is_administrators_authorized_keys_path(Path::new(
            r"C:\ProgramData\ssh\ADMINISTRATORS_AUTHORIZED_KEYS"
        )));
        assert!(!is_administrators_authorized_keys_path(Path::new(
            r"C:\Users\alice\.ssh\authorized_keys"
        )));

        let args = build_icacls_hardening_args(admin_path);
        assert_eq!(
            args,
            vec![
                r"C:\ProgramData\ssh\administrators_authorized_keys",
                "/inheritance:r",
                "/grant:r",
                "*S-1-5-18:(F)",
                "*S-1-5-32-544:(F)",
            ]
        );
    }
}
