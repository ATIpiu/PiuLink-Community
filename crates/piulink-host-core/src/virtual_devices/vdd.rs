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

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn clear_owned_vdd_lease_marker_in(program_data: &Path) {
    let _ = fs::remove_file(program_data.join("PiuLink").join("owned-vdd-lease.marker"));
}

#[cfg(windows)]
fn clear_owned_vdd_lease_marker() {
    let base = std::env::var_os("ProgramData")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    clear_owned_vdd_lease_marker_in(&base);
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

const PNP_EXIT_REBOOT_REQUIRED: i32 = 3010;
const PNP_EXIT_DEVICE_NOT_CONNECTED: i32 = 1167;
const PNP_EXIT_NO_MORE_ITEMS: i32 = 259;
const PNP_EXIT_NOT_FOUND: i32 = 1168;

pub(super) fn should_attempt_1167_recovery(enabled: bool, exit_code: Option<i32>) -> bool {
    enabled && exit_code == Some(PNP_EXIT_DEVICE_NOT_CONNECTED)
}

pub(super) fn is_remove_device_ignorable_exit(exit_code: Option<i32>) -> bool {
    matches!(
        exit_code,
        Some(0 | PNP_EXIT_REBOOT_REQUIRED | PNP_EXIT_NO_MORE_ITEMS | PNP_EXIT_NOT_FOUND)
    )
}

pub(super) fn recover_vdd_1167_with_ops<FRemove, FReinstall, FResolve, FEnable>(
    stale_instance_id: &str,
    mut remove_device: FRemove,
    mut reinstall_and_scan: FReinstall,
    mut resolve_instance_id: FResolve,
    mut enable_device: FEnable,
) -> Result<String>
where
    FRemove: FnMut(&str) -> Result<()>,
    FReinstall: FnMut() -> Result<()>,
    FResolve: FnMut() -> Option<String>,
    FEnable: FnMut(&str) -> Result<()>,
{
    remove_device(stale_instance_id)?;
    reinstall_and_scan()?;
    let target_instance_id = resolve_instance_id().ok_or_else(|| {
        anyhow::anyhow!(
            "Removed phantom virtual display {stale_instance_id}, but no MttVDD device appeared after reinstall and device scan."
        )
    })?;
    if !is_allowed_vdd_instance_id(&target_instance_id) {
        bail!("Recovered virtual display device ({target_instance_id}) did not match PiuLink's safety allow-list.");
    }
    enable_device(&target_instance_id)?;
    Ok(target_instance_id)
}

pub(super) fn find_driver_store_vdd_inf_in(repo_dir: &Path, want_arm64: bool) -> Option<PathBuf> {
    let entries = fs::read_dir(repo_dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let dname = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !dname.starts_with("mttvdd.inf_") {
            continue;
        }
        let arch_matches = if want_arm64 {
            dname.contains("_arm64_")
        } else {
            dname.contains("_amd64_")
        };
        if !arch_matches {
            continue;
        }
        let inf_candidate = fs::read_dir(&p).ok().and_then(|files| {
            files.flatten().find_map(|f| {
                let fp = f.path();
                if fp.is_file()
                    && f.file_name()
                        .to_string_lossy()
                        .eq_ignore_ascii_case("mttvdd.inf")
                {
                    Some(fp)
                } else {
                    None
                }
            })
        });
        if let Some(inf_path) = inf_candidate {
            return Some(inf_path);
        }
    }
    None
}

#[cfg(windows)]
fn resolve_pnputil_path() -> PathBuf {
    let system32 = std::env::var("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32").join("pnputil.exe"))
        .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\pnputil.exe"));
    if system32.is_file() {
        system32
    } else {
        PathBuf::from("pnputil.exe")
    }
}

#[cfg(windows)]
fn find_driver_store_vdd_inf() -> Option<PathBuf> {
    let repo = std::env::var("SystemRoot")
        .map(|r| {
            PathBuf::from(r)
                .join("System32")
                .join("DriverStore")
                .join("FileRepository")
        })
        .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository"));
    find_driver_store_vdd_inf_in(&repo, cfg!(target_arch = "aarch64"))
}

#[cfg(windows)]
fn find_vdd_recovery_assets() -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    let bundled_inf = find_bundled_vdd_inf();
    let (winget_inf, devcon, settings) = find_winget_vdd_assets();
    let inf = bundled_inf
        .or(winget_inf)
        .or_else(find_driver_store_vdd_inf);
    (inf, devcon, settings)
}

pub(super) fn build_1167_recovery_ps_script(
    pnputil: &Path,
    instance_id: &str,
    inf_path: Option<&Path>,
    devcon_path: Option<&Path>,
) -> String {
    let pnputil_lit = pnputil.to_string_lossy().replace('\'', "''");
    let inst_lit = instance_id.replace('\'', "''");

    let Some(inf) = inf_path else {
        return "$ErrorActionPreference = 'Stop'\nthrow 'No compatible MttVDD driver INF was found to rebuild the virtual display.'\n"
            .to_string();
    };

    let reinstall_block = match devcon_path {
        Some(devcon) => {
            let devcon_lit = devcon.to_string_lossy().replace('\'', "''");
            let inf_lit = inf.to_string_lossy().replace('\'', "''");
            format!(
                "& '{devcon_lit}' install '{inf_lit}' 'Root\\MttVDD' | Out-Null\n\
                 $instRc = if ($LASTEXITCODE -eq 1) {{ 3010 }} else {{ $LASTEXITCODE }}\n\
                 if ($instRc -ne 0 -and $instRc -ne 3010) {{ exit $instRc }}\n"
            )
        }
        None => {
            let inf_lit = inf.to_string_lossy().replace('\'', "''");
            format!(
                "& '{pnputil_lit}' /add-driver '{inf_lit}' /install | Out-Null\n\
                 $instRc = $LASTEXITCODE\n\
                 if ($instRc -ne 0 -and $instRc -ne 259 -and $instRc -ne 3010) {{ exit $instRc }}\n"
            )
        }
    };

    format!(
        "$ErrorActionPreference = 'Stop'\n\
         & '{pnputil_lit}' /remove-device '{inst_lit}' | Out-Null\n\
         $rmRc = $LASTEXITCODE\n\
         if ($rmRc -ne 0 -and $rmRc -ne 3010 -and $rmRc -ne 259 -and $rmRc -ne 1168) {{ exit $rmRc }}\n\
         {reinstall_block}\
         & '{pnputil_lit}' /scan-devices | Out-Null\n\
         $targetId = $null\n\
         $enumPath = 'HKLM:\\SYSTEM\\CurrentControlSet\\Enum\\ROOT\\DISPLAY'\n\
         if (Test-Path $enumPath) {{\n\
             foreach ($k in Get-ChildItem -Path $enumPath -ErrorAction SilentlyContinue) {{\n\
                 $hw = (Get-ItemProperty -Path $k.PSPath -Name HardwareID -ErrorAction SilentlyContinue).HardwareID\n\
                 if (($hw -join ' ') -match 'MttVDD') {{\n\
                     $targetId = 'ROOT\\DISPLAY\\' + $k.PSChildName\n\
                     break\n\
                 }}\n\
             }}\n\
         }}\n\
         if (-not $targetId) {{ exit 1167 }}\n\
         & '{pnputil_lit}' /enable-device $targetId | Out-Null\n\
         $enRc = $LASTEXITCODE\n\
         if ($enRc -eq 3010) {{ exit 0 }}\n\
         exit $enRc"
    )
}

#[cfg(windows)]
fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(program);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(windows)]
fn recover_vdd_1167_direct(pnputil: &Path, stale_instance_id: &str) -> Result<String> {
    let (inf_path, devcon_path, settings_path) = find_vdd_recovery_assets();
    let Some(inf) = inf_path else {
        bail!(
            "Virtual display {stale_instance_id} failed with exit 1167, and no compatible MttVDD driver package was found to rebuild it. Reinstall the virtual display driver."
        );
    };

    recover_vdd_1167_with_ops(
        stale_instance_id,
        |inst| {
            let out = hidden_command(pnputil)
                .args(["/remove-device", inst])
                .output()?;
            let code = out.status.code();
            if !out.status.success() && !is_remove_device_ignorable_exit(code) {
                bail!(
                    "pnputil /remove-device failed for {inst} (exit {:?}): {} {}",
                    code,
                    String::from_utf8_lossy(&out.stdout).trim(),
                    String::from_utf8_lossy(&out.stderr).trim()
                );
            }
            Ok(())
        },
        || {
            let vdd_dir = get_vdd_settings_dir();
            let target_settings = vdd_dir.join("vdd_settings.xml");
            if !target_settings.is_file() {
                if let Some(src_settings) = settings_path.as_ref().filter(|p| p.is_file()) {
                    let _ = fs::create_dir_all(&vdd_dir);
                    let _ = fs::copy(src_settings, &target_settings);
                }
            }

            if let Err(setup_err) = super::vdd_setup::install_piulink_virtual_display(&inf) {
                if let Some(devcon) = devcon_path.as_ref() {
                    let out = hidden_command(devcon)
                        .args(["install", &inf.to_string_lossy(), r"Root\MttVDD"])
                        .output()?;
                    let code = out.status.code();
                    if !out.status.success() && code != Some(1) && code != Some(3010) {
                        bail!(
                            "SetupAPI reinstall failed ({setup_err}) and devcon install failed (exit {:?}): {} {}",
                            code,
                            String::from_utf8_lossy(&out.stdout).trim(),
                            String::from_utf8_lossy(&out.stderr).trim()
                        );
                    }
                } else {
                    let out = hidden_command(pnputil)
                        .args(["/add-driver", &inf.to_string_lossy(), "/install"])
                        .output()?;
                    let code = out.status.code();
                    if !out.status.success()
                        && !matches!(
                            code,
                            Some(PNP_EXIT_NO_MORE_ITEMS | PNP_EXIT_REBOOT_REQUIRED)
                        )
                    {
                        bail!(
                            "SetupAPI reinstall failed ({setup_err}) and pnputil /add-driver failed (exit {:?}): {} {}",
                            code,
                            String::from_utf8_lossy(&out.stdout).trim(),
                            String::from_utf8_lossy(&out.stderr).trim()
                        );
                    }
                }
            }

            let scan_out = hidden_command(pnputil).arg("/scan-devices").output()?;
            if !scan_out.status.success() {
                bail!(
                    "pnputil /scan-devices failed (exit {:?}): {} {}",
                    scan_out.status.code(),
                    String::from_utf8_lossy(&scan_out.stdout).trim(),
                    String::from_utf8_lossy(&scan_out.stderr).trim()
                );
            }
            Ok(())
        },
        || inspect_vdd(None).instance_id,
        |target_id| {
            if let Err(cm_err) = set_vdd_enabled_cfgmgr32(target_id, true) {
                let out = hidden_command(pnputil)
                    .args(["/enable-device", target_id])
                    .output()?;
                let code = out.status.code();
                if !out.status.success() && code != Some(PNP_EXIT_REBOOT_REQUIRED) {
                    bail!(
                        "cfgmgr32 failed ({cm_err}) and pnputil /enable-device retry failed for {target_id} (exit {:?}): {} {}",
                        code,
                        String::from_utf8_lossy(&out.stdout).trim(),
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
            Ok(())
        },
    )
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
            if !enabled {
                clear_owned_vdd_lease_marker();
            }
            return Ok(before);
        }

        let mut target_instance_id = instance_id.clone();
        if let Err(cm_err) = set_vdd_enabled_cfgmgr32(&instance_id, enabled) {
            let pnputil = resolve_pnputil_path();
            let verb = if enabled {
                "/enable-device"
            } else {
                "/disable-device"
            };
            let out = hidden_command(&pnputil)
                .args([verb, &instance_id])
                .output()?;
            let code = out.status.code();
            if !out.status.success() && code != Some(PNP_EXIT_REBOOT_REQUIRED) {
                if should_attempt_1167_recovery(enabled, code) {
                    target_instance_id = recover_vdd_1167_direct(&pnputil, &instance_id)?;
                } else {
                    bail!(
                        "cfgmgr32 failed ({cm_err}) and pnputil {verb} failed for {instance_id} (exit {:?}): {} {}",
                        code,
                        String::from_utf8_lossy(&out.stdout).trim(),
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
        }

        let mut after = inspect_vdd(Some(&target_instance_id));
        for _ in 0..10 {
            if after.state_known && after.enabled == enabled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
            after = inspect_vdd(Some(&target_instance_id));
        }
        if !after.state_known || after.enabled != enabled {
            bail!("Windows accepted the request, but the virtual display state did not change.");
        }
        if !enabled {
            clear_owned_vdd_lease_marker();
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
            if !enabled {
                clear_owned_vdd_lease_marker();
            }
            return Ok(before);
        }

        let pnputil = resolve_pnputil_path();
        let verb = if enabled {
            "/enable-device"
        } else {
            "/disable-device"
        };
        let params = format!("{verb} \"{instance_id}\"");
        let code = run_elevated_executable(&pnputil, &params, pnputil.parent(), true)?;
        let mut target_instance_id = instance_id.clone();
        if code != 0 && code != PNP_EXIT_REBOOT_REQUIRED as u32 {
            if should_attempt_1167_recovery(enabled, Some(code as i32)) {
                use base64::Engine;
                let (inf_path, devcon_path, settings_path) = find_vdd_recovery_assets();
                let Some(inf) = inf_path else {
                    bail!(
                        "Elevated pnputil {verb} failed for {instance_id} (exit 1167: device not connected or phantom), and no compatible MttVDD driver package was found to rebuild it. Reinstall the virtual display driver or reboot Windows and retry."
                    );
                };
                let vdd_dir = get_vdd_settings_dir();
                let target_settings = vdd_dir.join("vdd_settings.xml");
                if !target_settings.is_file() {
                    if let Some(src_settings) = settings_path.filter(|p| p.is_file()) {
                        let _ = fs::create_dir_all(&vdd_dir);
                        let _ = fs::copy(src_settings, &target_settings);
                    }
                }
                let script = build_1167_recovery_ps_script(
                    &pnputil,
                    &instance_id,
                    Some(inf.as_path()),
                    devcon_path.as_deref(),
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
                let ps_params = format!("-NoProfile -NonInteractive -EncodedCommand {encoded}");
                let rec_code = run_elevated_executable(&ps, &ps_params, ps.parent(), true)?;
                if rec_code != 0 && rec_code != PNP_EXIT_REBOOT_REQUIRED as u32 {
                    bail!(
                        "Elevated pnputil {verb} failed for {instance_id} (exit 1167: device not connected or phantom), and automatic recovery failed (exit {rec_code}). Reinstall the virtual display driver or reboot Windows and retry."
                    );
                }
                let Some(resolved_id) = inspect_vdd(None)
                    .instance_id
                    .filter(|id| is_allowed_vdd_instance_id(id))
                else {
                    bail!(
                        "Automatic recovery completed, but no valid MttVDD instance appeared. Reinstall the virtual display driver or reboot Windows and retry."
                    );
                };
                target_instance_id = resolved_id;
            } else if code == PNP_EXIT_DEVICE_NOT_CONNECTED as u32 {
                bail!(
                    "Elevated pnputil {verb} failed for {instance_id} (exit 1167: device not connected or phantom). Reinstall the virtual display driver or reboot Windows and retry."
                );
            } else {
                bail!("Elevated pnputil {verb} failed for {instance_id} (exit {code}).");
            }
        }

        let mut after = inspect_vdd(Some(&target_instance_id));
        for _ in 0..10 {
            if after.state_known && after.enabled == enabled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
            after = inspect_vdd(Some(&target_instance_id));
        }
        if !after.state_known || after.enabled != enabled {
            bail!("Windows accepted the request, but the virtual display state did not change.");
        }
        if !enabled {
            clear_owned_vdd_lease_marker();
        }
        Ok(after)
    }
}

#[cfg(windows)]
fn download_latest_vdd_release() -> Result<(PathBuf, Option<PathBuf>)> {
    let base_dir = crate::shared_text::local_data_dir()
        .join("PiuLink")
        .join("RustHost")
        .join("vdd-download");
    let ext_dir = base_dir.join("ext");
    let zip_path = base_dir.join("VirtualDisplayDriver-x64.Driver.Only.zip");
    fs::create_dir_all(&base_dir)?;

    let arch_asset = if cfg!(target_arch = "aarch64") {
        "VirtualDisplayDriver-ARM64.Driver.Only.zip"
    } else {
        "VirtualDisplayDriver-x64.Driver.Only.zip"
    };
    let url = format!(
        "https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/latest/download/{arch_asset}"
    );
    let zip_lit = zip_path.to_string_lossy().replace('\'', "''");
    let ext_lit = ext_dir.to_string_lossy().replace('\'', "''");
    let ps = PathBuf::from(
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()),
    )
    .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let cmd = format!(
        "$ErrorActionPreference = 'Stop'; Invoke-WebRequest -Uri '{url}' -OutFile '{zip_lit}' -UseBasicParsing; Expand-Archive -Path '{zip_lit}' -DestinationPath '{ext_lit}' -Force"
    );
    let out = hidden_command(&ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", &cmd])
        .output()?;
    if !out.status.success() {
        bail!(
            "Failed to download VDD release: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let inf = ext_dir.join("MttVDD.inf");
    if !inf.is_file() {
        bail!("Downloaded VDD archive did not contain MttVDD.inf.");
    }
    let settings = ext_dir.join("vdd_settings.xml");
    Ok((inf, settings.is_file().then_some(settings)))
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
            let out = hidden_command("winget.exe").args(args).output();
            match out {
                Err(err) => {
                    winget_diag = format!(" (winget launch failed: {err})");
                }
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

        let mut dl_diag = String::new();
        if inf_path.is_none() {
            match download_latest_vdd_release() {
                Ok((dl_inf, dl_settings)) => {
                    inf_path = Some(dl_inf);
                    if settings_path.is_none() {
                        settings_path = dl_settings;
                    }
                }
                Err(err) => {
                    dl_diag = format!(" (GitHub download failed: {err})");
                }
            }
        }

        let Some(inf) = inf_path else {
            bail!("WinGet and GitHub release download did not provide MttVDD.inf{bundled_diag}{winget_diag}{dl_diag}; please install Virtual Display Driver manually.");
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

pub(crate) fn matches_vdd_adapter(hardware_id: Option<&str>, display_name: &str) -> bool {
    if let Some(hw) = hardware_id {
        let lower = hw.to_ascii_lowercase();
        if lower.contains(r"root\mttvdd")
            || lower.contains("mttvdd")
            || lower.contains("virtualdisplaydriver")
            || lower.contains("virtual_display_driver")
        {
            return true;
        }
    }
    let name_lower = display_name.to_ascii_lowercase();
    name_lower.contains("mttvdd")
        || name_lower.contains("piulink virtual display")
        || name_lower.contains("virtual display driver")
        || name_lower.contains("mikethetech")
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

        let hw_str = hw_ok.then(|| {
            String::from_utf16_lossy(&hw_buf[..(hw_len as usize / 2).min(hw_buf.len())])
        });

        let mut display_name = String::new();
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

        if !matches_vdd_adapter(hw_str.as_deref(), &display_name) {
            continue;
        }
        if display_name.is_empty() {
            display_name = "Virtual Display Driver".to_string();
        }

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

#[cfg(test)]
mod lease_marker_tests {
    use super::*;

    #[test]
    fn clear_owned_vdd_lease_marker_removes_stale_marker_and_ignores_missing() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-vdd-clear-marker-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let marker_dir = dir.join("PiuLink");
        fs::create_dir_all(&marker_dir).unwrap();
        let marker = marker_dir.join("owned-vdd-lease.marker");
        fs::write(&marker, b"1").unwrap();
        assert!(marker.is_file());

        clear_owned_vdd_lease_marker_in(&dir);
        assert!(!marker.exists());

        // Second call when missing is a clean no-op.
        clear_owned_vdd_lease_marker_in(&dir);
        let _ = fs::remove_dir_all(&dir);
    }
}
