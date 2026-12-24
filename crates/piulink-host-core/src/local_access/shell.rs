use super::wire::LanguageOption;
use anyhow::{bail, Result};
use std::path::PathBuf;

pub fn supported_languages() -> Vec<LanguageOption> {
    [
        ("system", "System"),
        ("zh-CN", "简体中文"),
        ("en-US", "English"),
        ("zh-TW", "繁體中文"),
        ("ja-JP", "日本語"),
        ("ko-KR", "한국어"),
        ("de-DE", "Deutsch"),
        ("fr-FR", "Français"),
        ("es-419", "Español"),
        ("pt-BR", "Português"),
        ("ru-RU", "Русский"),
        ("pl-PL", "Polski"),
        ("tr-TR", "Türkçe"),
    ]
    .into_iter()
    .map(|(code, display_name)| LanguageOption {
        code: code.to_string(),
        display_name: display_name.to_string(),
    })
    .collect()
}

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub const AUTOSTART_VALUE_NAME: &str = "PiuLinkHost";
pub const CLIENT_AUTOSTART_VALUE_NAME: &str = "PiuLink";
pub const LEGACY_HOST_AUTOSTART_VALUE_NAME: &str = "PiuLink Host";

#[cfg(windows)]
const AUTOSTART_RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const STARTUP_APPROVED_RUN_SUBKEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// Returns `true` when a Windows `StartupApproved\Run` `REG_BINARY` blob marks the
/// startup item as disabled (Task Manager / Windows Settings sets byte 0 to an odd
/// value such as `0x03` or `0x07`, whereas `0x02`/`0x06` means enabled).
pub fn is_startup_approved_disabled(data: &[u8]) -> bool {
    data.first().is_some_and(|&b| (b & 1) == 1)
}

pub fn autostart_command_line() -> String {
    match std::env::current_exe() {
        Ok(exe) => format!("\"{}\" --silent", exe.display()),
        Err(_) => "PiuLink.Host.exe --silent".to_string(),
    }
}

fn validate_shell_target(raw: &str) -> Result<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        bail!("Empty or malformed shell launch target.");
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        if trimmed.chars().any(char::is_whitespace) {
            bail!("URL launch target contains whitespace.");
        }
        return Ok(trimmed);
    }
    if lower.starts_with("ms-settings:") {
        if trimmed.chars().any(char::is_whitespace) {
            bail!("Settings URI contains whitespace.");
        }
        return Ok(trimmed);
    }
    // Reject any other URI schemes (file:, javascript:, ms-msdt:, search-ms:, shell:, etc.).
    let path = std::path::Path::new(trimmed);
    let non_drive = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\\.\"))
        .unwrap_or(trimmed);
    let has_drive = non_drive.len() >= 2
        && non_drive.as_bytes()[0].is_ascii_alphabetic()
        && non_drive.as_bytes()[1] == b':';
    let after_drive = if has_drive { &non_drive[2..] } else { non_drive };
    if after_drive.contains(':') {
        bail!("Disallowed URI scheme or colon syntax in shell target.");
    }
    if path.is_dir() {
        return Ok(trimmed);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    const BLOCKED_EXECUTABLE_EXTS: &[&str] = &[
        "exe", "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "vbe", "js", "jse", "wsf", "wsh",
        "msi", "msp", "msu", "scr", "pif", "com", "hta", "cpl", "msc", "lnk", "url", "reg", "dll",
        "inf", "scf", "shs", "jar",
    ];
    if BLOCKED_EXECUTABLE_EXTS.contains(&ext.as_str()) {
        bail!("Refusing to shell-execute blocked file extension '.{ext}'.");
    }
    if !path.is_file() {
        bail!("Shell launch target is neither an allowed URL/settings URI nor an existing file or directory.");
    }
    Ok(trimmed)
}

/// Launches a Windows shell target (folder path, `ms-settings:*` URI, or `https://` URL)
/// via Win32 `ShellExecuteW("open", target)`.
pub fn launch_shell_target(target: &str) -> Result<()> {
    let trimmed = validate_shell_target(target)?;
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let op = wide("open");
        let file = wide(trimmed);
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if (result as isize) <= 32 {
            bail!(
                "ShellExecuteW failed for '{}' (code {})",
                trimmed,
                result as isize
            );
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = trimmed;
        bail!("Shell launch is only supported on Windows.");
    }
}

#[cfg(test)]
mod shell_target_tests {
    use super::validate_shell_target;

    #[test]
    fn validate_shell_target_allows_safe_uris_and_blocks_scripts_and_schemes() {
        assert!(validate_shell_target("https://github.com/atipiu/PiuLink").is_ok());
        assert!(validate_shell_target("ms-settings:display").is_ok());
        assert!(validate_shell_target("javascript:alert(1)").is_err());
        assert!(validate_shell_target("ms-msdt:/id PCWDiagnostic").is_err());
        assert!(validate_shell_target("file:///C:/Windows/System32/cmd.exe").is_err());
        assert!(validate_shell_target(r"C:\Windows\System32\cmd.exe").is_err());
        assert!(validate_shell_target(r"C:\temp\payload.ps1").is_err());
    }
}

/// Parses the double-NUL-terminated UTF-16 buffer returned by Win32 `GetOpenFileNameW`
/// (`OFN_ALLOWMULTISELECT | OFN_EXPLORER`).
/// - Single selection: `["C:\\dir\\file.txt", ""]` -> `[C:\dir\file.txt]`
/// - Multi selection: `["C:\\dir", "a.txt", "b.txt", ""]` -> `[C:\dir\a.txt, C:\dir\b.txt]`
pub(crate) fn parse_open_file_name_buffer(buf: &[u16]) -> Vec<PathBuf> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    while start < buf.len() {
        let end = buf[start..]
            .iter()
            .position(|&c| c == 0)
            .map(|rel| start + rel)
            .unwrap_or(buf.len());
        if end == start {
            break;
        }
        parts.push(String::from_utf16_lossy(&buf[start..end]));
        start = end + 1;
    }
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => {
            let dir = PathBuf::from(&parts[0]);
            parts[1..].iter().map(|name| dir.join(name)).collect()
        }
    }
}

/// Opens a native Win32 multi-file picker dialog (`GetOpenFileNameW` from `comdlg32.dll`).
pub fn pick_files_to_send_dialog() -> Result<Vec<PathBuf>> {
    #[cfg(not(windows))]
    {
        bail!("File picker dialog is only supported on Windows.");
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::ptr::{null, null_mut};

        #[repr(C)]
        struct OpenFileNameW {
            l_struct_size: u32,
            hwnd_owner: *mut c_void,
            h_instance: *mut c_void,
            lpstr_filter: *const u16,
            lpstr_custom_filter: *mut u16,
            n_max_cust_filter: u32,
            n_filter_index: u32,
            lpstr_file: *mut u16,
            n_max_file: u32,
            lpstr_file_title: *mut u16,
            n_max_file_title: u32,
            lpstr_initial_dir: *const u16,
            lpstr_title: *const u16,
            flags: u32,
            n_file_offset: u16,
            n_file_extension: u16,
            lpstr_def_ext: *const u16,
            l_cust_data: isize,
            lpfn_hook: *const c_void,
            lp_template_name: *const u16,
            pv_reserved: *mut c_void,
            dw_reserved: u32,
            flags_ex: u32,
        }

        #[link(name = "comdlg32")]
        extern "system" {
            fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
        }

        const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
        const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
        const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
        const OFN_EXPLORER: u32 = 0x0008_0000;
        const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

        let filter: Vec<u16> = "All Files (*.*)\0*.*\0\0".encode_utf16().collect();
        let title = wide("Send Files via PiuLink");
        let mut file_buf = vec![0u16; 32 * 1024];

        let mut ofn = OpenFileNameW {
            l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            hwnd_owner: null_mut(),
            h_instance: null_mut(),
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as u32,
            lpstr_file_title: null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: null(),
            lpstr_title: title.as_ptr(),
            flags: OFN_ALLOWMULTISELECT
                | OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: null(),
            l_cust_data: 0,
            lpfn_hook: null(),
            lp_template_name: null(),
            pv_reserved: null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe { GetOpenFileNameW(&mut ofn) };
        if ok == 0 {
            return Ok(Vec::new());
        }
        Ok(parse_open_file_name_buffer(&file_buf))
    }
}

/// Reads the raw command line registered for `value_name` under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, if present and non-empty.
pub fn query_windows_autostart_raw(value_name: &str) -> Result<Option<String>> {
    #[cfg(windows)]
    {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            REG_EXPAND_SZ, REG_SZ,
        };

        let subkey = wide(AUTOSTART_RUN_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let open_res = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
        };
        if open_res == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if open_res != ERROR_SUCCESS {
            bail!("RegOpenKeyExW(Run) failed with Win32 error {open_res}");
        }
        let val_w = wide(value_name);
        let mut reg_type = 0u32;
        let mut size = 0u32;
        let query_res = unsafe {
            RegQueryValueExW(
                hkey,
                val_w.as_ptr(),
                null_mut(),
                &mut reg_type,
                null_mut(),
                &mut size,
            )
        };
        if query_res == ERROR_FILE_NOT_FOUND {
            unsafe { RegCloseKey(hkey) };
            return Ok(None);
        }
        if query_res != ERROR_SUCCESS {
            unsafe { RegCloseKey(hkey) };
            bail!("RegQueryValueExW({value_name}) failed with Win32 error {query_res}");
        }
        if (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) || size <= 2 {
            unsafe { RegCloseKey(hkey) };
            return Ok(None);
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(std::mem::size_of::<u16>())];
        let mut read_size = size;
        let read_res = unsafe {
            RegQueryValueExW(
                hkey,
                val_w.as_ptr(),
                null_mut(),
                &mut reg_type,
                buf.as_mut_ptr().cast(),
                &mut read_size,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if read_res != ERROR_SUCCESS {
            bail!("RegQueryValueExW({value_name}) read failed with Win32 error {read_res}");
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            Ok(None)
        } else {
            Ok(Some(trimmed.to_string()))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = value_name;
        Ok(None)
    }
}

#[cfg(windows)]
fn is_windows_startup_approved_disabled(value_name: &str) -> bool {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_BINARY,
    };

    let subkey = wide(STARTUP_APPROVED_RUN_SUBKEY);
    let mut hkey: HKEY = null_mut();
    let open_res = unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
    };
    if open_res != ERROR_SUCCESS {
        return false;
    }
    let val_w = wide(value_name);
    let mut reg_type = 0u32;
    let mut buf = [0u8; 64];
    let mut size = buf.len() as u32;
    let query_res = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            null_mut(),
            &mut reg_type,
            buf.as_mut_ptr(),
            &mut size,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if query_res != ERROR_SUCCESS || reg_type != REG_BINARY || size == 0 {
        return false;
    }
    let slice_len = (size as usize).min(buf.len());
    is_startup_approved_disabled(&buf[..slice_len])
}

#[cfg(windows)]
fn clear_windows_startup_approved(value_name: &str) {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
    };

    let subkey = wide(STARTUP_APPROVED_RUN_SUBKEY);
    let mut hkey: HKEY = null_mut();
    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if open_res != ERROR_SUCCESS {
        return;
    }
    let val_w = wide(value_name);
    unsafe {
        let _ = RegDeleteValueW(hkey, val_w.as_ptr());
        RegCloseKey(hkey);
    }
}

/// Queries whether `value_name` is registered under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` AND not disabled in
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run`.
pub fn query_windows_autostart(value_name: &str) -> Result<bool> {
    #[cfg(windows)]
    {
        if query_windows_autostart_raw(value_name)?.is_none() {
            return Ok(false);
        }
        Ok(!is_windows_startup_approved_disabled(value_name))
    }
    #[cfg(not(windows))]
    {
        let _ = value_name;
        Ok(false)
    }
}

/// Registers or removes `value_name` under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, and clears any stale
/// `StartupApproved\Run` override so Task Manager disablement is lifted when
/// the user explicitly re-enables autostart in PiuLink.
pub fn set_windows_autostart(value_name: &str, enabled: bool, command_line: &str) -> Result<()> {
    #[cfg(windows)]
    {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        };

        let subkey = wide(AUTOSTART_RUN_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let create_res = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                null_mut(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null_mut(),
                &mut hkey,
                null_mut(),
            )
        };
        if create_res != ERROR_SUCCESS {
            bail!("RegCreateKeyExW(Run) failed with Win32 error {create_res}");
        }

        let val_w = wide(value_name);
        let res = if enabled {
            let data_w = wide(command_line);
            let byte_len = (data_w.len() * std::mem::size_of::<u16>()) as u32;
            unsafe {
                RegSetValueExW(
                    hkey,
                    val_w.as_ptr(),
                    0,
                    REG_SZ,
                    data_w.as_ptr().cast(),
                    byte_len,
                )
            }
        } else {
            let del = unsafe { RegDeleteValueW(hkey, val_w.as_ptr()) };
            if del == ERROR_FILE_NOT_FOUND {
                ERROR_SUCCESS
            } else {
                del
            }
        };
        unsafe { RegCloseKey(hkey) };
        if res != ERROR_SUCCESS {
            bail!("Failed to update HKCU Run value '{value_name}' (Win32 error {res})");
        }
        clear_windows_startup_approved(value_name);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (value_name, enabled, command_line);
        Ok(())
    }
}

/// Removes the legacy spaced `PiuLink Host` Run entry and its StartupApproved override.
pub fn clear_legacy_windows_autostart() {
    let _ = set_windows_autostart(LEGACY_HOST_AUTOSTART_VALUE_NAME, false, "");
}
