#[cfg(windows)]
use super::probe::wide;
use super::vdd_settings::get_vdd_settings_dir;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Detailed PnP status of the installed MttVDD / Indirect Display adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VddDeviceInfo {
    pub installed: bool,
    pub enabled: bool,
    pub state_known: bool,
    pub instance_id: Option<String>,
    pub display_name: String,
    pub problem_code: Option<u32>,
}

impl Default for VddDeviceInfo {
    fn default() -> Self {
        Self {
            installed: false,
            enabled: false,
            state_known: true,
            instance_id: None,
            display_name: "Virtual Display Driver".to_string(),
            problem_code: None,
        }
    }
}

/// Validates that an instance ID matches `ROOT\DISPLAY\<subkey>` with safe characters only.
pub fn is_allowed_vdd_instance_id(instance_id: &str) -> bool {
    let Some(rest) = instance_id
        .strip_prefix(r"ROOT\DISPLAY\")
        .or_else(|| instance_id.strip_prefix(r"root\display\"))
    else {
        return false;
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// Inspects `HKLM\SYSTEM\CurrentControlSet\Enum\ROOT\DISPLAY` and `cfgmgr32` DevNode status
/// for the MikeTheTech (`Root\MttVDD`) / PiuLink virtual display adapter.
pub fn inspect_vdd(expected_instance_id: Option<&str>) -> VddDeviceInfo {
    #[cfg(windows)]
    {
        inspect_vdd_windows(expected_instance_id)
    }
    #[cfg(not(windows))]
    {
        let _ = expected_instance_id;
        VddDeviceInfo::default()
    }
}

pub fn is_vdd_installed() -> bool {
    inspect_vdd(None).installed
}

pub fn is_vdd_enabled() -> bool {
    inspect_vdd(None).enabled
}

#[cfg(windows)]
fn set_vdd_enabled_cfgmgr32(instance_id: &str, enabled: bool) -> Result<()> {
    #[link(name = "cfgmgr32")]
    extern "system" {
        fn CM_Locate_DevNodeW(
            pdn_dev_inst: *mut u32,
            p_device_id: *const u16,
            ul_flags: u32,
        ) -> u32;
        fn CM_Enable_DevNode(dn_dev_inst: u32, ul_flags: u32) -> u32;
        fn CM_Disable_DevNode(dn_dev_inst: u32, ul_flags: u32) -> u32;
    }

    const CR_SUCCESS: u32 = 0;
    const CM_DISABLE_UI_NOT_OK: u32 = 0x0000_0004;
    const CM_DISABLE_PERSIST: u32 = 0x0000_0008;

    let wide_inst = wide(instance_id);
    let mut node: u32 = 0;
    let loc = unsafe { CM_Locate_DevNodeW(&mut node, wide_inst.as_ptr(), 0) };
    if loc != CR_SUCCESS {
        bail!("CM_Locate_DevNodeW failed for {instance_id} (CR=0x{loc:x})");
    }
    let res = unsafe {
        if enabled {
            CM_Enable_DevNode(node, 0)
        } else {
            CM_Disable_DevNode(node, CM_DISABLE_UI_NOT_OK | CM_DISABLE_PERSIST)
        }
    };
    if res != CR_SUCCESS {
        bail!(
            "CM_{}_DevNode failed for {instance_id} (CR=0x{res:x})",
            if enabled { "Enable" } else { "Disable" }
        );
    }
    Ok(())
}

/// Enables, disables, or restarts the installed MttVDD adapter via `cfgmgr32`
/// (with `pnputil.exe` fallback) and polls `CM_Get_DevNode_Status` until the target state is confirmed.
pub fn set_vdd_enabled(enabled: bool) -> Result<VddDeviceInfo> {
    #[cfg(not(windows))]
    {
        let _ = enabled;
        bail!("MttVDD control is only supported on Windows");
    }
    #[cfg(windows)]
    {
        use std::process::Command;

        let before = inspect_vdd(None);
        if !before.installed || !before.state_known {
            bail!("Install the supported virtual display driver first.");
        }
        let Some(instance_id) = before.instance_id.clone() else {
            bail!("Virtual display instance ID is unavailable.");
        };
        if !is_allowed_vdd_instance_id(&instance_id) {
            bail!("The installed display device did not match PiuLink's safety allow-list.");
        }
        if before.enabled == enabled {
            return Ok(before);
        }

        if let Err(cm_err) = set_vdd_enabled_cfgmgr32(&instance_id, enabled) {
            let system32 = std::env::var("SystemRoot")
                .map(|r| PathBuf::from(r).join("System32").join("pnputil.exe"))
                .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\pnputil.exe"));
            let pnputil = if system32.is_file() {
                system32
            } else {
                PathBuf::from("pnputil.exe")
            };

            let verb = if enabled {
                "/enable-device"
            } else {
                "/disable-device"
            };
            let out = Command::new(&pnputil)
                .args([verb, &instance_id])
                .output()?;
            let code = out.status.code();
            if !out.status.success() && code != Some(3010) {
                bail!(
                    "cfgmgr32 failed ({cm_err}) and pnputil {verb} failed for {instance_id} (exit {:?}): {} {}",
                    code,
                    String::from_utf8_lossy(&out.stdout).trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
        }

        let mut after = inspect_vdd(Some(&instance_id));
        for _ in 0..10 {
            if after.state_known && after.enabled == enabled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
            after = inspect_vdd(Some(&instance_id));
        }
        if !after.state_known || after.enabled != enabled {
            bail!("Windows accepted the request, but the virtual display state did not change.");
        }
        Ok(after)
    }
}

/// Launches an executable elevated via Win32 `ShellExecuteExW("runas")`, waits for completion,
/// and returns its process exit code.
#[cfg(windows)]
pub(crate) fn run_elevated_executable(
    exe: &Path,
    args: &str,
    working_dir: Option<&Path>,
    hide_window: bool,
) -> Result<u32> {
    use std::ptr::null;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

    let verb_w = wide("runas");
    let exe_w = wide(&exe.to_string_lossy());
    let args_w = wide(args);
    let dir_w = working_dir.map(|d| wide(&d.to_string_lossy()));

    let mut sei: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_NOCLOSEPROCESS;
    sei.lpVerb = verb_w.as_ptr();
    sei.lpFile = exe_w.as_ptr();
    sei.lpParameters = if args.is_empty() {
        null()
    } else {
        args_w.as_ptr()
    };
    sei.lpDirectory = match &dir_w {
        Some(w) => w.as_ptr(),
        None => null(),
    };
    sei.nShow = if hide_window { SW_HIDE } else { SW_SHOWNORMAL };

    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if ok == 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(1223) {
            bail!("Elevation was cancelled by the user.");
        }
        bail!("ShellExecuteExW(runas) failed for '{}': {err}", exe.display());
    }
    if sei.hProcess.is_null() {
        return Ok(0);
    }
    unsafe {
        WaitForSingleObject(sei.hProcess, INFINITE);
        let mut exit_code: u32 = 1;
        let got = GetExitCodeProcess(sei.hProcess, &mut exit_code);
        CloseHandle(sei.hProcess);
        if got == 0 {
            bail!(
                "GetExitCodeProcess failed for '{}': {}",
                exe.display(),
                std::io::Error::last_os_error()
            );
        }
        Ok(exit_code)
    }
}

#[cfg(not(windows))]
pub(crate) fn run_elevated_executable(
    _exe: &Path,
    _args: &str,
    _working_dir: Option<&Path>,
    _hide_window: bool,
) -> Result<u32> {
    bail!("Elevated execution is only supported on Windows.");
}

/// Enables or disables the allow-listed MttVDD adapter, falling back to UAC-elevated
/// `pnputil.exe` when the current process is unelevated (matching `VirtualDisplayControlService.SetEnabledAsync`).
pub fn set_vdd_enabled_elevated(enabled: bool) -> Result<VddDeviceInfo> {
    if let Ok(info) = set_vdd_enabled(enabled) {
        return Ok(info);
    }
    #[cfg(not(windows))]
    {
        bail!("MttVDD control is only supported on Windows");
    }
    #[cfg(windows)]
    {
        let before = inspect_vdd(None);
        if !before.installed || !before.state_known {
            bail!("Install the supported virtual display driver first.");
        }
        let Some(instance_id) = before.instance_id.clone() else {
            bail!("Virtual display instance ID is unavailable.");
        };
        if !is_allowed_vdd_instance_id(&instance_id) {
            bail!("The installed display device did not match PiuLink's safety allow-list.");
        }
        if before.enabled == enabled {
            return Ok(before);
        }

        let system32 = std::env::var("SystemRoot")
            .map(|r| PathBuf::from(r).join("System32").join("pnputil.exe"))
            .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\pnputil.exe"));
        let pnputil = if system32.is_file() {
            system32
        } else {
            PathBuf::from("pnputil.exe")
        };
        let verb = if enabled {
            "/enable-device"
        } else {
            "/disable-device"
        };
        let params = format!("{verb} \"{instance_id}\"");
        let code = run_elevated_executable(&pnputil, &params, pnputil.parent(), true)?;
        if code != 0 && code != 3010 {
            if code == 1167 {
                bail!(
                    "Elevated pnputil {verb} failed for {instance_id} (exit 1167: device not connected or phantom). Reinstall the virtual display driver or reboot Windows and retry."
                );
            }
            bail!("Elevated pnputil {verb} failed for {instance_id} (exit {code}).");
        }

        let mut after = inspect_vdd(Some(&instance_id));
        for _ in 0..10 {
            if after.state_known && after.enabled == enabled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
            after = inspect_vdd(Some(&instance_id));
        }
        if !after.state_known || after.enabled != enabled {
            bail!("Windows accepted the request, but the virtual display state did not change.");
        }
        Ok(after)
    }
}

/// Installs MikeTheTech VirtualDisplayDriver via `winget` (`VirtualDrivers.Virtual-Display-Driver`
/// version `25.7.23`) and registers `Root\MttVDD` with `devcon.exe`, matching
/// `VirtualDisplayControlService.InstallFromWinGetAsync`.
pub fn install_vdd_from_winget() -> Result<VddDeviceInfo> {
    #[cfg(not(windows))]
    {
        bail!("WinGet virtual display installation is only supported on Windows.");
    }
    #[cfg(windows)]
    {
        use base64::Engine;
        use std::process::Command;

        let before = inspect_vdd(None);
        if before.installed {
            return Ok(before);
        }

        // Prefer bundled drivers/display/MttVDD.inf via SetupAPI (works on Win10 without WinGet/devcon).
        let mut bundled_diag = String::new();
        if let Some(bundled_inf) = find_bundled_vdd_inf() {
            match super::vdd_setup::install_piulink_virtual_display(&bundled_inf) {
                Ok(()) => {
                    let after = inspect_vdd(None);
                    if after.installed {
                        return Ok(after);
                    }
                    bundled_diag = format!(
                        " (bundled INF {} completed without registering Root\\MttVDD)",
                        bundled_inf.display()
                    );
                }
                Err(err) => {
                    bundled_diag = format!(" (bundled INF install failed: {err})");
                }
            }
        }

        let (mut inf_path, mut devcon_path, mut settings_path) = find_winget_vdd_assets();
        let mut winget_diag = String::new();
        if inf_path.is_none() {
            let args = [
                "install",
                "--id=VirtualDrivers.Virtual-Display-Driver",
                "-e",
                "--version",
                "25.7.23",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ];
            let out = Command::new("winget.exe").args(args).output();
            match out {
                Err(err) => bail!("Failed to launch winget: {err}{bundled_diag}"),
                Ok(output) => {
                    if !output.status.success() {
                        winget_diag = format!(
                            " (winget exit {:?}: {} {})",
                            output.status.code(),
                            String::from_utf8_lossy(&output.stdout).trim(),
                            String::from_utf8_lossy(&output.stderr).trim()
                        );
                    }
                }
            }
            let found = find_winget_vdd_assets();
            inf_path = found.0;
            devcon_path = found.1;
            settings_path = found.2;
        }

        let Some(inf) = inf_path else {
            bail!("WinGet did not provide MttVDD.inf{winget_diag}; please install Virtual Display Driver from the releases page.");
        };

        // Ensure C:\VirtualDisplayDriver\vdd_settings.xml exists before driver arrival.
        let vdd_dir = get_vdd_settings_dir();
        let target_settings = vdd_dir.join("vdd_settings.xml");
        if !target_settings.is_file() {
            if let Some(src_settings) = settings_path.filter(|p| p.is_file()) {
                let _ = fs::create_dir_all(&vdd_dir);
                let _ = fs::copy(src_settings, &target_settings);
            }
        }

        if devcon_path.is_none() {
            super::vdd_setup::install_piulink_virtual_display(&inf)?;
            let after = inspect_vdd(None);
            if after.installed {
                return Ok(after);
            }
            bail!("WinGet Virtual Display Driver package is missing devcon.exe and direct SetupAPI install did not register Root\\MttVDD.");
        }
        let devcon = devcon_path.unwrap();

        let inf_lit = inf.to_string_lossy().replace('\'', "''");
        let devcon_lit = devcon.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$ErrorActionPreference = 'Stop'\n\
             & '{devcon_lit}' install '{inf_lit}' 'Root\\MttVDD'\n\
             $rc = if ($LASTEXITCODE -eq 1) {{ 3010 }} else {{ $LASTEXITCODE }}\n\
             exit $rc"
        );
        let utf16: Vec<u8> = script
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
        let ps = PathBuf::from(
            std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()),
        )
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let params = format!("-NoProfile -NonInteractive -EncodedCommand {encoded}");
        let code = run_elevated_executable(&ps, &params, ps.parent(), true)?;
        if code != 0 && code != 3010 {
            bail!("Virtual display driver installation failed (exit {code}).");
        }

        for _ in 0..15 {
            let after = inspect_vdd(None);
            if after.installed {
                return Ok(after);
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        bail!("Driver installer completed, but Windows has not detected Root\\MttVDD yet.");
    }
}

#[cfg(windows)]
fn find_bundled_vdd_inf() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let bundled = dir.join("drivers").join("display");
    if !bundled.is_dir() {
        return None;
    }
    let want_arm64 = cfg!(target_arch = "aarch64");
    let mut stack = vec![bundled];
    let mut best = None;
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let dname = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if (!want_arm64 && dname == "arm64")
                    || (want_arm64 && (dname == "x64" || dname == "x86"))
                {
                    continue;
                }
                stack.push(p);
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if lower == "mttvdd.inf" {
                let path_lower = p.to_string_lossy().to_ascii_lowercase();
                let is_arm_path =
                    path_lower.contains("\\arm64\\") || path_lower.contains("/arm64/");
                if is_arm_path == want_arm64 {
                    best = Some(p);
                    break;
                }
            }
        }
    }
    best
}

#[cfg(windows)]
fn find_winget_vdd_assets() -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    let mut roots = Vec::new();
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let pkgs = PathBuf::from(local_app_data)
            .join("Microsoft")
            .join("WinGet")
            .join("Packages");
        if pkgs.is_dir() {
            if let Ok(entries) = fs::read_dir(&pkgs) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if name.starts_with("virtualdrivers.virtual-display-driver") {
                        roots.push(entry.path());
                    }
                }
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("drivers").join("display");
            if bundled.is_dir() {
                roots.push(bundled);
            }
        }
    }

    // WinGet 25.7.23 ships the NTamd64 driver under `SignedDrivers\x86\VDD\MttVDD.inf`
    // and the ARM64 driver under `SignedDrivers\ARM64\VDD\MttVDD.inf`.
    let want_arm64 = cfg!(target_arch = "aarch64");
    let mut inf = None;
    let mut devcon = None;
    let mut settings = None;
    let mut stack = roots;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                let dname = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if (!want_arm64 && dname == "arm64") || (want_arm64 && (dname == "x64" || dname == "x86")) {
                    continue;
                }
                stack.push(p);
                continue;
            }
            let lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
            let path_lower = p.to_string_lossy().to_ascii_lowercase();
            if lower == "mttvdd.inf" {
                let is_arm_path = path_lower.contains("\\arm64\\") || path_lower.contains("/arm64/");
                let matches_arch = is_arm_path == want_arm64;
                if matches_arch && (inf.is_none() || path_lower.contains("signeddrivers")) {
                    inf = Some(p);
                }
            } else if lower == "devcon.exe" && devcon.is_none() {
                devcon = Some(p);
            } else if lower == "vdd_settings.xml" && settings.is_none() {
                settings = Some(p);
            }
        }
    }
    (inf, devcon, settings)
}

pub(super) fn read_hklm_sz(subkey: &str, value_name: &str) -> Option<String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
    };

    let wide_subkey = wide(subkey);
    let wide_val = wide(value_name);
    let mut key: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, wide_subkey.as_ptr(), 0, KEY_READ, &mut key) }
        != ERROR_SUCCESS
    {
        return None;
    }
    let mut val_type = 0u32;
    let mut data = [0u16; 512];
    let mut byte_len = (data.len() * 2) as u32;
    let q = unsafe {
        RegQueryValueExW(
            key,
            wide_val.as_ptr(),
            null_mut(),
            &mut val_type,
            data.as_mut_ptr().cast(),
            &mut byte_len,
        )
    };
    unsafe { RegCloseKey(key) };
    if q == ERROR_SUCCESS && val_type == REG_SZ && byte_len >= 2 {
        let u16_len = (byte_len as usize / 2).min(data.len());
        let s = String::from_utf16_lossy(&data[..u16_len])
            .trim_end_matches('\0')
            .trim()
            .to_string();
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

#[cfg(windows)]
fn inspect_vdd_windows(expected_instance_id: Option<&str>) -> VddDeviceInfo {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_MULTI_SZ, REG_SZ,
    };

    #[link(name = "cfgmgr32")]
    extern "system" {
        fn CM_Locate_DevNodeW(
            pdn_dev_inst: *mut u32,
            p_device_id: *const u16,
            ul_flags: u32,
        ) -> u32;
        fn CM_Get_DevNode_Status(
            pul_status: *mut u32,
            pul_problem_number: *mut u32,
            dn_dev_inst: u32,
            ul_flags: u32,
        ) -> u32;
    }

    const CR_SUCCESS: u32 = 0;
    const DN_STARTED: u32 = 0x0000_0008;
    const CM_PROB_DISABLED: u32 = 22;

    let enum_root = wide(r"SYSTEM\CurrentControlSet\Enum\ROOT\DISPLAY");
    let mut root: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, enum_root.as_ptr(), 0, KEY_READ, &mut root) }
        != ERROR_SUCCESS
    {
        return VddDeviceInfo::default();
    }

    let hw_val = wide("HardwareID");
    let friendly_val = wide("FriendlyName");
    let desc_val = wide("DeviceDesc");
    let mut candidates: Vec<VddDeviceInfo> = Vec::new();
    let mut index = 0u32;

    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        if unsafe {
            RegEnumKeyExW(
                root,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        } != ERROR_SUCCESS
        {
            break;
        }
        index += 1;
        let subkey = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        let instance_id = format!(r"ROOT\DISPLAY\{subkey}");
        if let Some(expected) = expected_instance_id {
            if !instance_id.eq_ignore_ascii_case(expected) {
                continue;
            }
        }
        if !is_allowed_vdd_instance_id(&instance_id) {
            continue;
        }

        let wide_sub = wide(&subkey);
        let mut dev_key: HKEY = null_mut();
        if unsafe { RegOpenKeyExW(root, wide_sub.as_ptr(), 0, KEY_READ, &mut dev_key) }
            != ERROR_SUCCESS
        {
            continue;
        }

        let mut hw_type = 0u32;
        let mut hw_buf = [0u16; 512];
        let mut hw_len = (hw_buf.len() * 2) as u32;
        let hw_ok = unsafe {
            RegQueryValueExW(
                dev_key,
                hw_val.as_ptr(),
                null_mut(),
                &mut hw_type,
                hw_buf.as_mut_ptr().cast(),
                &mut hw_len,
            )
        } == ERROR_SUCCESS
            && (hw_type == REG_MULTI_SZ || hw_type == REG_SZ)
            && hw_len >= 2;

        let is_mttvdd = if hw_ok {
            let hw_str = String::from_utf16_lossy(&hw_buf[..(hw_len as usize / 2).min(hw_buf.len())]);
            let lower = hw_str.to_ascii_lowercase();
            lower.contains(r"root\mttvdd") || lower.contains("mttvdd")
        } else {
            false
        };

        if !is_mttvdd {
            unsafe { RegCloseKey(dev_key) };
            continue;
        }

        let mut display_name = "Virtual Display Driver".to_string();
        for val in [&friendly_val, &desc_val] {
            let mut vt = 0u32;
            let mut dbuf = [0u16; 256];
            let mut dlen = (dbuf.len() * 2) as u32;
            if unsafe {
                RegQueryValueExW(
                    dev_key,
                    val.as_ptr(),
                    null_mut(),
                    &mut vt,
                    dbuf.as_mut_ptr().cast(),
                    &mut dlen,
                )
            } == ERROR_SUCCESS
                && vt == REG_SZ
                && dlen >= 2
            {
                let s = String::from_utf16_lossy(&dbuf[..(dlen as usize / 2).min(dbuf.len())])
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                if !s.is_empty() {
                    display_name = s;
                    break;
                }
            }
        }
        unsafe { RegCloseKey(dev_key) };

        let wide_inst = wide(&instance_id);
        let mut dev_node: u32 = 0;
        let locate_res = unsafe { CM_Locate_DevNodeW(&mut dev_node, wide_inst.as_ptr(), 0) };
        if locate_res != CR_SUCCESS {
            candidates.push(VddDeviceInfo {
                installed: true,
                enabled: false,
                state_known: false,
                instance_id: Some(instance_id),
                display_name,
                problem_code: None,
            });
            continue;
        }

        let mut node_status: u32 = 0;
        let mut problem_code: u32 = 0;
        let status_res = unsafe {
            CM_Get_DevNode_Status(&mut node_status, &mut problem_code, dev_node, 0)
        };
        if status_res != CR_SUCCESS {
            candidates.push(VddDeviceInfo {
                installed: true,
                enabled: false,
                state_known: false,
                instance_id: Some(instance_id),
                display_name,
                problem_code: None,
            });
            continue;
        }

        let enabled = problem_code != CM_PROB_DISABLED && (node_status & DN_STARTED) != 0;
        candidates.push(VddDeviceInfo {
            installed: true,
            enabled,
            state_known: true,
            instance_id: Some(instance_id),
            display_name,
            problem_code: if problem_code == 0 {
                None
            } else {
                Some(problem_code)
            },
        });
    }

    unsafe { RegCloseKey(root) };

    if let Some(enabled_dev) = candidates.iter().find(|c| c.state_known && c.enabled) {
        return enabled_dev.clone();
    }
    if let Some(disabled_dev) = candidates
        .iter()
        .find(|c| c.state_known && matches!(c.problem_code, None | Some(CM_PROB_DISABLED)))
    {
        return disabled_dev.clone();
    }
    candidates
        .into_iter()
        .find(|c| c.state_known)
        .unwrap_or_default()
}
