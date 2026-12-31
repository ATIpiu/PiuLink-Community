#[cfg(windows)]
use super::probe::wide;
pub use super::vdd_settings::COMMON_ASPECT_PRESETS;
use super::vdd_settings::get_vdd_settings_dir;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Returns the pre-registered virtual display aspect-ratio presets
/// (16:9, 16:10, 3:2, 21:9, 4:3).
pub fn common_aspect_presets() -> &'static [(u32, u32)] {
    COMMON_ASPECT_PRESETS
}

/// Finds the pre-registered aspect-ratio preset closest in aspect ratio and pixel
/// area to `(width, height)`.
pub fn nearest_aspect_preset(width: u32, height: u32) -> (u32, u32) {
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let target_aspect = w / h;
    let target_area = w * h;
    COMMON_ASPECT_PRESETS
        .iter()
        .copied()
        .min_by(|&(aw, ah), &(bw, bh)| {
            let a_aspect_err = ((aw as f64 / ah as f64) - target_aspect).abs();
            let b_aspect_err = ((bw as f64 / bh as f64) - target_aspect).abs();
            let a_area_err = ((aw as f64 * ah as f64) - target_area).abs() / target_area;
            let b_area_err = ((bw as f64 * bh as f64) - target_area).abs() / target_area;
            let a_score = a_aspect_err * 4.0 + a_area_err;
            let b_score = b_aspect_err * 4.0 + b_area_err;
            a_score
                .partial_cmp(&b_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or((1920, 1080))
}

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

/// Validates that an instance ID matches `ROOT\DISPLAY\<subkey>` or `ROOT\MTTVDD\<subkey>`
/// with safe characters only.
pub fn is_allowed_vdd_instance_id(instance_id: &str) -> bool {
    let lower = instance_id.to_ascii_lowercase();
    let rest = lower
        .strip_prefix(r"root\display\")
        .or_else(|| lower.strip_prefix(r"root\mttvdd\"));
    let Some(rest) = rest else {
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

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn sync_owned_vdd_idle_disabled_marker_in(program_data: &Path, enabled: bool) {
    let marker = program_data
        .join("PiuLink")
        .join("owned-vdd-idle-disabled.marker");
    if enabled {
        let _ = fs::remove_file(marker);
    } else {
        if let Some(parent) = marker.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(marker, b"1");
    }
}

#[cfg(windows)]
fn program_data_root() -> PathBuf {
    std::env::var_os("ProgramData")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"))
}

#[cfg(windows)]
fn clear_owned_vdd_lease_marker() {
    clear_owned_vdd_lease_marker_in(&program_data_root());
}

#[cfg(windows)]
fn sync_owned_vdd_idle_disabled_marker(enabled: bool) {
    sync_owned_vdd_idle_disabled_marker_in(&program_data_root(), enabled);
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
pub(super) fn resolve_pnputil_path() -> PathBuf {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if len > 0 && (len as usize) < buf.len() {
        let sys_dir = String::from_utf16_lossy(&buf[..len as usize]);
        return PathBuf::from(sys_dir).join("pnputil.exe");
    }
    std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32")
        .join("pnputil.exe")
}

#[cfg(windows)]
pub(super) fn resolve_powershell_path() -> PathBuf {
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 512];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if len > 0 && (len as usize) < buf.len() {
        let sys_dir = String::from_utf16_lossy(&buf[..len as usize]);
        return PathBuf::from(sys_dir).join(r"WindowsPowerShell\v1.0\powershell.exe");
    }
    std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe")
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
                 if (($hw | Where-Object {{ $_ -match '^ROOT\\\\MttVDD$' }}) -and $k.PSChildName -match '^[A-Za-z0-9_.-]+$') {{\n\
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
pub(super) fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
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
            sync_owned_vdd_idle_disabled_marker(enabled);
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
        sync_owned_vdd_idle_disabled_marker(enabled);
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
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, TerminateProcess, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

    const ELEVATED_EXEC_TIMEOUT_MS: u32 = 180_000;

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
        let wait_rc = WaitForSingleObject(sei.hProcess, ELEVATED_EXEC_TIMEOUT_MS);
        if wait_rc == WAIT_TIMEOUT {
            let _ = TerminateProcess(sei.hProcess, 1);
            CloseHandle(sei.hProcess);
            bail!(
                "Elevated execution timed out after {} ms for '{}'.",
                ELEVATED_EXEC_TIMEOUT_MS,
                exe.display()
            );
        }
        if wait_rc != WAIT_OBJECT_0 {
            let err = std::io::Error::last_os_error();
            CloseHandle(sei.hProcess);
            bail!(
                "WaitForSingleObject failed (status={wait_rc}) for '{}': {err}",
                exe.display()
            );
        }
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
            sync_owned_vdd_idle_disabled_marker(enabled);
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
                let ps = resolve_powershell_path();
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
        sync_owned_vdd_idle_disabled_marker(enabled);
        Ok(after)
    }
}

const VDD_PINNED_VERSION: &str = "25.7.23";
const VDD_25_7_23_X86_ZIP_SHA256: &str =
    "E24210692B442B39AF763536330CE78B423F19342B7A7792C26DE3944E418B3A";
const VDD_25_7_23_ARM64_ZIP_SHA256: &str =
    "DCD487161469C726BAB60F174A7E7F70EE02AFD437CAD0D5C0E6755953DE5A25";
const VDD_25_7_23_X64_DLL_SHA256: &str =
    "C9CA837F57A98FBD43BC416A7F535A95843626E7759EAF85CF0CD7CE334DBB05";
const VDD_25_7_23_X64_INF_SHA256: &str =
    "550D211FE481E74DFE3F9D724ED78BE48B3A9113405965D683D9373E8D672F5D";
const VDD_25_7_23_X64_CAT_SHA256: &str =
    "08A0093FC9B2E32B287A6F8A77CA4DE0A31830D29FC33D2B13A918DC859468F6";
const VDD_25_7_23_ARM64_DLL_SHA256: &str =
    "9BD5429A71F2103309B291C18D97DAA5E2D8E1A35794F375AE718F1F1EB27C4F";
const VDD_25_7_23_ARM64_INF_SHA256: &str =
    "A8B8D1C939EE49BB44B4CC3EF9A820B9943B1DBFA456D5B6880B6F106B51011B";
const VDD_25_7_23_ARM64_CAT_SHA256: &str =
    "9E62DD01DE5D80773819E6C92C76DACB175B4632E0D551026975DA5F815B5A97";

pub(super) fn is_allowed_vdd_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return false;
    };
    if rest.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        host.as_str(),
        "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "piulink.atipiu.org"
            | "atipiu.org"
    )
}

fn sha256_file_upper(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    let bytes = fs::read(path)?;
    let digest = Sha256::digest(&bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02X}"));
    }
    Ok(out)
}

pub(super) fn verify_vdd_package_hashes(inf_path: &Path, want_arm64: bool) -> Result<()> {
    let Some(inf_dir) = inf_path.parent() else {
        bail!("MttVDD.inf 路径无效");
    };
    let (expected_inf, expected_dll, expected_cat) = if want_arm64 {
        (
            VDD_25_7_23_ARM64_INF_SHA256,
            VDD_25_7_23_ARM64_DLL_SHA256,
            VDD_25_7_23_ARM64_CAT_SHA256,
        )
    } else {
        (
            VDD_25_7_23_X64_INF_SHA256,
            VDD_25_7_23_X64_DLL_SHA256,
            VDD_25_7_23_X64_CAT_SHA256,
        )
    };
    let checks = [
        ("MttVDD.inf", inf_path.to_path_buf(), expected_inf),
        ("MttVDD.dll", inf_dir.join("MttVDD.dll"), expected_dll),
        ("mttvdd.cat", inf_dir.join("mttvdd.cat"), expected_cat),
    ];
    for (label, path, expected) in checks {
        if !path.is_file() {
            bail!("虚拟屏驱动包缺少校验文件: {label}");
        }
        let actual = sha256_file_upper(&path)?;
        if actual != expected {
            bail!(
                "虚拟屏驱动文件 {label} SHA-256 校验失败: expected {expected}, got {actual}"
            );
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(super) fn has_non_reparse_ancestors(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    };

    for ancestor in path.ancestors() {
        if ancestor.parent().is_none() {
            break;
        }
        let w: Vec<u16> = ancestor.as_os_str().encode_wide().chain(Some(0)).collect();
        let attrs = unsafe { GetFileAttributesW(w.as_ptr()) };
        if attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return false;
        }
    }
    true
}

#[cfg(windows)]
pub(super) fn verify_microsoft_signed_executable(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::Cryptography::{
        CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE,
    };
    use windows_sys::Win32::Security::WinTrust::{
        WTHelperGetProvCertFromChain, WTHelperGetProvSignerFromChain,
        WTHelperProvDataFromStateData, WinVerifyTrust, WINTRUST_ACTION_GENERIC_VERIFY_V2,
        WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO, WTD_CHOICE_FILE, WTD_REVOKE_NONE,
        WTD_STATEACTION_CLOSE, WTD_STATEACTION_VERIFY, WTD_UI_NONE,
    };

    if !path.is_file() || !has_non_reparse_ancestors(path) {
        return false;
    }
    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: wide_path.as_ptr(),
        hFile: null_mut(),
        pgKnownSubject: null_mut(),
    };
    let mut trust_data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: null_mut(),
        pSIPClientData: null_mut(),
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        hWVTStateData: null_mut(),
        pwszURLReference: null_mut(),
        dwProvFlags: 0,
        dwUIContext: 0,
        pSignatureSettings: null_mut(),
    };
    struct CloseGuard<'a> {
        action: &'a mut windows_sys::core::GUID,
        data: &'a mut WINTRUST_DATA,
    }
    impl Drop for CloseGuard<'_> {
        fn drop(&mut self) {
            if !self.data.hWVTStateData.is_null() {
                self.data.dwStateAction = WTD_STATEACTION_CLOSE;
                unsafe {
                    let _ = WinVerifyTrust(
                        null_mut(),
                        self.action,
                        (self.data as *mut WINTRUST_DATA).cast(),
                    );
                }
                self.data.hWVTStateData = null_mut();
            }
        }
    }
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let status = unsafe {
        WinVerifyTrust(
            null_mut(),
            &mut action,
            (&mut trust_data as *mut WINTRUST_DATA).cast(),
        )
    };
    let state_data = trust_data.hWVTStateData;
    let _close = CloseGuard {
        action: &mut action,
        data: &mut trust_data,
    };
    if status != 0 || state_data.is_null() {
        return false;
    }
    let prov_data = unsafe { WTHelperProvDataFromStateData(state_data) };
    if prov_data.is_null() {
        return false;
    }
    let signer = unsafe { WTHelperGetProvSignerFromChain(prov_data, 0, 0, 0) };
    if signer.is_null() {
        return false;
    }
    let leaf_cert = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
    if leaf_cert.is_null() {
        return false;
    }
    let p_cert = unsafe { (*leaf_cert).pCert };
    if p_cert.is_null() {
        return false;
    }
    let mut name_buf = [0u16; 256];
    let chars = unsafe {
        CertGetNameStringW(
            p_cert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            name_buf.as_mut_ptr(),
            name_buf.len() as u32,
        )
    };
    if chars <= 1 {
        return false;
    }
    let subject = String::from_utf16_lossy(&name_buf[..(chars as usize).saturating_sub(1)]);
    subject.contains("Microsoft")
}

#[cfg(windows)]
pub(super) fn verify_trusted_vdd_cache_assets(
    ps: &Path,
    inf_path: &Path,
    want_arm64: bool,
) -> Result<()> {
    if !has_non_reparse_ancestors(inf_path) {
        bail!(
            "拒绝加载含重解析点/符号链接的缓存驱动路径: {}",
            inf_path.display()
        );
    }
    verify_vdd_package_hashes(inf_path, want_arm64)?;
    verify_vdd_authenticode_signatures(ps, inf_path)
}

#[cfg(windows)]
fn verify_vdd_authenticode_signatures(ps: &Path, inf_path: &Path) -> Result<()> {
    let Some(inf_dir) = inf_path.parent() else {
        bail!("MttVDD.inf 路径无效");
    };
    let dll_lit = inf_dir.join("MttVDD.dll").to_string_lossy().replace('\'', "''");
    let cat_lit = inf_dir.join("mttvdd.cat").to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ErrorActionPreference = 'Stop'; \
         foreach ($f in @('{dll_lit}', '{cat_lit}')) {{ \
           $sig = Get-AuthenticodeSignature -FilePath $f; \
           if ($sig.Status -ne 'Valid') {{ throw \"Authenticode invalid for $f ($($sig.Status))\" }}; \
           if ($sig.SignerCertificate.Subject -notmatch 'SignPath Foundation|Microsoft') {{ throw \"Untrusted signer for $f ($($sig.SignerCertificate.Subject))\" }} \
         }}"
    );
    let out = hidden_command(ps)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("虚拟屏驱动 Authenticode 签名验证失败: {stderr}");
    }
    Ok(())
}

pub(super) fn vdd_release_download_urls(want_arm64: bool) -> Vec<String> {
    let arch_asset = if want_arm64 {
        "VirtualDisplayDriver-ARM64.Driver.Only.zip"
    } else {
        "VirtualDisplayDriver-x86.Driver.Only.zip"
    };
    vec![
        format!(
            "https://piulink.atipiu.org:8443/releases/drivers/vdd/{VDD_PINNED_VERSION}/{arch_asset}"
        ),
        format!(
            "https://github.com/VirtualDrivers/Virtual-Display-Driver/releases/download/{VDD_PINNED_VERSION}/{arch_asset}"
        ),
        format!(
            "https://piulink.atipiu.org/releases/drivers/vdd/{VDD_PINNED_VERSION}/{arch_asset}"
        ),
    ]
}

pub(super) fn is_rejected_archive_content_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    matches!(
        mime.as_str(),
        "text/html"
            | "application/xhtml+xml"
            | "text/plain"
            | "application/json"
            | "text/xml"
            | "application/xml"
    )
}

const MAX_VDD_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn verify_vdd_archive_sha256(path: &Path, expected_sha256: &str) -> Result<()> {
    let expected = expected_sha256.trim().to_ascii_uppercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("驱动压缩包预期 SHA-256 格式无效: {expected_sha256}");
    }
    let actual = sha256_file_upper(path)?;
    if actual != expected {
        bail!("驱动压缩包 SHA-256 校验失败: expected {expected}, got {actual}");
    }
    Ok(())
}

pub(super) fn download_vdd_archive_to_file(url: &str, dest_path: &Path) -> Result<u64> {
    download_vdd_archive_to_file_verified(url, dest_path, is_allowed_vdd_download_url, None)
}

pub(super) fn download_vdd_archive_to_file_checked(
    url: &str,
    dest_path: &Path,
    allow_url: impl Fn(&str) -> bool,
) -> Result<u64> {
    download_vdd_archive_to_file_verified(url, dest_path, allow_url, None)
}

pub(super) fn download_vdd_archive_to_file_verified(
    url: &str,
    dest_path: &Path,
    allow_url: impl Fn(&str) -> bool,
    expected_sha256: Option<&str>,
) -> Result<u64> {
    use std::io::Read;

    if !allow_url(url) {
        bail!("拒绝非官方允许的 VDD 下载地址: {url}");
    }

    let cfg = ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let agent = ureq::Agent::new_with_config(cfg);
    let user_agent = format!("PiuLink-Host/{}", env!("CARGO_PKG_VERSION"));

    let mut current_url = url.to_string();
    let mut resp = None;
    for _ in 0..=10 {
        let candidate = agent
            .get(&current_url)
            .header("User-Agent", &user_agent)
            .header("Accept", "application/octet-stream, */*")
            .call()
            .map_err(|err| anyhow::anyhow!("网络请求失败: {err}"))?;
        let status = candidate.status();
        if status.is_redirection() {
            let Some(loc) = candidate
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            else {
                bail!("HTTP {status}: 缺少 Location 重定向头");
            };
            if loc.starts_with("//") {
                bail!("拒绝协议相对重定向地址: {loc}");
            }
            let next_url = if loc.starts_with("https://") || loc.starts_with("http://") {
                loc.to_string()
            } else if loc.starts_with('/') {
                let scheme = if current_url.starts_with("https://") {
                    "https://"
                } else if current_url.starts_with("http://") {
                    "http://"
                } else {
                    bail!("无法解析重定向源站: {current_url}");
                };
                let origin = current_url
                    .strip_prefix(scheme)
                    .and_then(|r| r.split('/').next())
                    .map(|auth| format!("{scheme}{auth}"))
                    .ok_or_else(|| anyhow::anyhow!("无法解析重定向源站: {current_url}"))?;
                format!("{origin}{loc}")
            } else {
                bail!("不支持的相对重定向路径: {loc}");
            };
            if !allow_url(&next_url) {
                bail!("拒绝重定向到非官方允许域名: {next_url}");
            }
            current_url = next_url;
            continue;
        }
        resp = Some(candidate);
        break;
    }
    let mut resp = resp.ok_or_else(|| anyhow::anyhow!("下载重定向次数超过上限"))?;
    let status = resp.status();
    if !status.is_success() {
        let snippet = resp
            .body_mut()
            .read_to_string()
            .unwrap_or_default()
            .chars()
            .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
            .collect::<String>()
            .trim()
            .chars()
            .take(160)
            .collect::<String>();
        if snippet.is_empty() {
            bail!("HTTP {status}");
        }
        bail!("HTTP {status}: {snippet}");
    }
    if let Some(ct) = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
    {
        if is_rejected_archive_content_type(ct) {
            bail!("下载响应 Content-Type 为 {ct}，疑似命中网页兜底响应而非驱动压缩包");
        }
    }
    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut out = fs::File::create(dest_path)?;
    let mut reader = resp.body_mut().as_reader().take(MAX_VDD_ARCHIVE_BYTES + 1);
    let written = std::io::copy(&mut reader, &mut out)?;
    drop(out);
    if written == 0 {
        let _ = fs::remove_file(dest_path);
        bail!("下载响应体为空");
    }
    if written > MAX_VDD_ARCHIVE_BYTES {
        let _ = fs::remove_file(dest_path);
        bail!("驱动压缩包超过大小限制 ({} MiB)", MAX_VDD_ARCHIVE_BYTES / (1024 * 1024));
    }
    if dest_path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        let mut magic = [0u8; 4];
        let is_zip = fs::File::open(dest_path)
            .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut magic))
            .is_ok()
            && magic == [0x50, 0x4B, 0x03, 0x04];
        if !is_zip {
            let _ = fs::remove_file(dest_path);
            bail!("下载响应不是有效的 ZIP 驱动压缩包（可能命中了网页兜底响应）");
        }
    }
    if let Some(expected) = expected_sha256 {
        if let Err(err) = verify_vdd_archive_sha256(dest_path, expected) {
            let _ = fs::remove_file(dest_path);
            return Err(err);
        }
    }
    Ok(written)
}

pub(super) fn find_vdd_assets_in_dir(
    root: &Path,
    want_arm64: bool,
) -> (Option<PathBuf>, Option<PathBuf>, Option<PathBuf>) {
    if !root.is_dir() {
        return (None, None, None);
    }
    let mut inf = None;
    let mut devcon = None;
    let mut settings = None;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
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
            let path_lower = p.to_string_lossy().to_ascii_lowercase();
            if lower == "mttvdd.inf" {
                let is_arm_path =
                    path_lower.contains("\\arm64\\") || path_lower.contains("/arm64/");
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

pub(super) fn format_vdd_install_missing_inf_error(
    winget_missing: bool,
    bundled_diag: &str,
    winget_diag: &str,
    dl_diag: &str,
) -> String {
    let prefix = if winget_missing {
        "当前系统未安装 WinGet（常见于 LTSC / 精简版 Windows），且自动下载虚拟屏驱动包失败"
    } else {
        "未能通过本地驱动包、WinGet 或在线下载获取 MttVDD.inf 虚拟屏驱动"
    };
    format!(
        "{prefix}。请检查网络连接后重试，或点击「官方驱动页」手动下载安装 Virtual Display Driver。详情：{bundled_diag}{winget_diag}{dl_diag}"
    )
}

#[cfg(windows)]
fn vdd_download_cache_dir() -> PathBuf {
    crate::shared_text::local_data_dir()
        .join("PiuLink")
        .join("RustHost")
        .join("vdd-download")
}

#[cfg(windows)]
fn download_latest_vdd_release() -> Result<(PathBuf, Option<PathBuf>)> {
    let want_arm64 = cfg!(target_arch = "aarch64");
    let base_dir = vdd_download_cache_dir();
    let ext_dir = base_dir.join("ext");
    let zip_path = base_dir.join(if want_arm64 {
        "VirtualDisplayDriver-ARM64.Driver.Only.zip"
    } else {
        "VirtualDisplayDriver-x86.Driver.Only.zip"
    });
    fs::create_dir_all(&base_dir)?;

    let ps = resolve_powershell_path();
    let zip_lit = zip_path.to_string_lossy().replace('\'', "''");
    let ext_lit = ext_dir.to_string_lossy().replace('\'', "''");

    let expected_zip_sha256 = if want_arm64 {
        VDD_25_7_23_ARM64_ZIP_SHA256
    } else {
        VDD_25_7_23_X86_ZIP_SHA256
    };
    let mut errors = Vec::new();
    for url in vdd_release_download_urls(want_arm64) {
        if !is_allowed_vdd_download_url(&url) {
            errors.push(format!("{url}: 非官方允许域名"));
            continue;
        }
        let _ = fs::remove_file(&zip_path);
        let _ = fs::remove_dir_all(&ext_dir);
        if let Err(err) = download_vdd_archive_to_file_verified(
            &url,
            &zip_path,
            is_allowed_vdd_download_url,
            Some(expected_zip_sha256),
        ) {
            let _ = fs::remove_file(&zip_path);
            errors.push(format!("{url}: {err}"));
            continue;
        }
        let cmd = format!(
            "$ErrorActionPreference = 'Stop'; \
             Add-Type -AssemblyName System.IO.Compression.FileSystem; \
             [System.IO.Directory]::CreateDirectory('{ext_lit}') | Out-Null; \
             $destFull = [IO.Path]::GetFullPath('{ext_lit}').TrimEnd('\\') + '\\'; \
             $zip = [System.IO.Compression.ZipFile]::OpenRead('{zip_lit}'); \
             try {{ \
               foreach ($entry in $zip.Entries) {{ \
                 if ([string]::IsNullOrEmpty($entry.Name)) {{ continue }}; \
                 $target = [IO.Path]::GetFullPath([IO.Path]::Combine($destFull, $entry.FullName)); \
                 if (-not $target.StartsWith($destFull, [StringComparison]::OrdinalIgnoreCase)) {{ throw \"ZipSlip rejected: $($entry.FullName)\" }}; \
                 [System.IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target)) | Out-Null; \
                 [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $target, $true); \
               }} \
             }} finally {{ $zip.Dispose() }}"
        );
        let out = hidden_command(&ps)
            .args(["-NoProfile", "-NonInteractive", "-Command", &cmd])
            .output();
        match out {
            Ok(output) if output.status.success() => {
                let (inf, _, settings) = find_vdd_assets_in_dir(&ext_dir, want_arm64);
                if let Some(inf_path) = inf {
                    if let Err(err) = verify_vdd_package_hashes(&inf_path, want_arm64)
                        .and_then(|()| verify_vdd_authenticode_signatures(&ps, &inf_path))
                    {
                        let _ = fs::remove_file(&zip_path);
                        let _ = fs::remove_dir_all(&ext_dir);
                        errors.push(format!("{url}: {err}"));
                        continue;
                    }
                    return Ok((inf_path, settings));
                }
                errors.push(format!("{url}: 压缩包内未找到 MttVDD.inf"));
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                errors.push(format!("{url}: 解压失败: {stderr}"));
            }
            Err(err) => {
                errors.push(format!("{url}: 解压失败: {err}"));
            }
        }
    }
    bail!("下载虚拟屏驱动包失败（{}）", errors.join("；"));
}

/// Installs MikeTheTech VirtualDisplayDriver via local bundled/cached package, `winget`,
/// or direct official/mirror download + `SetupAPI`/`pnputil`/`devcon` fallback.
pub fn install_vdd_from_winget() -> Result<VddDeviceInfo> {
    #[cfg(not(windows))]
    {
        bail!("虚拟显示器驱动安装仅支持 Windows 平台。");
    }
    #[cfg(windows)]
    {
        use base64::Engine;

        let before = inspect_vdd(None);
        if before.installed {
            return Ok(before);
        }

        // 1. Prefer bundled drivers/display/MttVDD.inf via SetupAPI (works without WinGet/devcon).
        let mut bundled_diag = String::new();
        if let Some(bundled_inf) = find_bundled_vdd_inf() {
            match super::vdd_setup::install_piulink_virtual_display(&bundled_inf) {
                Ok(()) => {
                    let after = inspect_vdd(None);
                    if after.installed {
                        return Ok(after);
                    }
                    bundled_diag = format!(
                        " (内置驱动 {} 安装完成但未注册 Root\\MttVDD)",
                        bundled_inf.display()
                    );
                }
                Err(err) => {
                    bundled_diag = format!(" (内置驱动直接安装失败: {err})");
                }
            }
        }

        // 2. Check local WinGet package cache, previous download cache, and Windows DriverStore.
        let ps = resolve_powershell_path();
        let want_arm64 = cfg!(target_arch = "aarch64");
        let (mut inf_path, mut devcon_path, mut settings_path) = find_winget_vdd_assets();
        if let Some(ref candidate_inf) = inf_path {
            if let Err(err) = verify_trusted_vdd_cache_assets(&ps, candidate_inf, want_arm64) {
                eprintln!("[vdd] ignoring unverified WinGet VDD package: {err}");
                inf_path = None;
                devcon_path = None;
                settings_path = None;
            }
        }
        if inf_path.is_none() {
            let ext_dir = vdd_download_cache_dir().join("ext");
            let (cached_inf, cached_devcon, cached_settings) =
                find_vdd_assets_in_dir(&ext_dir, want_arm64);
            if let Some(candidate_inf) = cached_inf {
                match verify_trusted_vdd_cache_assets(&ps, &candidate_inf, want_arm64) {
                    Ok(()) => {
                        inf_path = Some(candidate_inf);
                        if devcon_path.is_none() {
                            devcon_path = cached_devcon;
                        }
                        if settings_path.is_none() {
                            settings_path = cached_settings;
                        }
                    }
                    Err(err) => {
                        eprintln!("[vdd] purging unverified cached VDD directory: {err}");
                        let _ = fs::remove_dir_all(&ext_dir);
                    }
                }
            }
        }
        if inf_path.is_none() {
            inf_path = find_driver_store_vdd_inf();
        }

        // 3. Try winget when no local INF is available; gracefully skip if winget is absent (LTSC/stripped Windows).
        let mut winget_diag = String::new();
        let mut winget_missing = false;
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
            let out = hidden_command("winget.exe")
                .args(args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut child| {
                    use std::io::Read;
                    use std::sync::{
                        atomic::{AtomicU64, Ordering},
                        Arc,
                    };
                    let started = std::time::Instant::now();
                    let last_activity_ms = Arc::new(AtomicU64::new(0));
                    // Drain stdout/stderr concurrently so winget progress output cannot
                    // fill the OS pipe buffer and deadlock try_wait until timeout.
                    let stdout_handle = child.stdout.take().map(|mut pipe| {
                        let activity = Arc::clone(&last_activity_ms);
                        std::thread::spawn(move || {
                            let mut buf = Vec::new();
                            let mut chunk = [0u8; 1024];
                            loop {
                                match pipe.read(&mut chunk) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        activity.store(
                                            started.elapsed().as_millis() as u64,
                                            Ordering::Relaxed,
                                        );
                                        buf.extend_from_slice(&chunk[..n]);
                                    }
                                }
                            }
                            buf
                        })
                    });
                    let stderr_handle = child.stderr.take().map(|mut pipe| {
                        let activity = Arc::clone(&last_activity_ms);
                        std::thread::spawn(move || {
                            let mut buf = Vec::new();
                            let mut chunk = [0u8; 1024];
                            loop {
                                match pipe.read(&mut chunk) {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => {
                                        activity.store(
                                            started.elapsed().as_millis() as u64,
                                            Ordering::Relaxed,
                                        );
                                        buf.extend_from_slice(&chunk[..n]);
                                    }
                                }
                            }
                            buf
                        })
                    });
                    let deadline = started + std::time::Duration::from_secs(90);
                    let stall_limit_ms = 30_000u64;
                    let status = loop {
                        match child.try_wait()? {
                            Some(status) => break status,
                            None => {
                                let now = std::time::Instant::now();
                                let elapsed_ms = now.saturating_duration_since(started).as_millis() as u64;
                                let idle_ms = elapsed_ms.saturating_sub(last_activity_ms.load(Ordering::Relaxed));
                                if now >= deadline || idle_ms >= stall_limit_ms {
                                    let reason = if now >= deadline {
                                        "winget install timed out after 90s"
                                    } else {
                                        "winget install stalled without output for 30s"
                                    };
                                    let _ = child.kill();
                                    let _ = child.wait();
                                    if let Some(h) = stdout_handle {
                                        let _ = h.join();
                                    }
                                    if let Some(h) = stderr_handle {
                                        let _ = h.join();
                                    }
                                    return Err(std::io::Error::new(
                                        std::io::ErrorKind::TimedOut,
                                        reason,
                                    ));
                                }
                                std::thread::sleep(std::time::Duration::from_millis(100));
                            }
                        }
                    };
                    let stdout = stdout_handle
                        .and_then(|h| h.join().ok())
                        .unwrap_or_default();
                    let stderr = stderr_handle
                        .and_then(|h| h.join().ok())
                        .unwrap_or_default();
                    Ok(std::process::Output {
                        status,
                        stdout,
                        stderr,
                    })
                });
            match out {
                Err(err) => {
                    if err.kind() == std::io::ErrorKind::NotFound {
                        winget_missing = true;
                        winget_diag = " (系统未安装 winget，已自动切换直链下载回退)".to_string();
                    } else {
                        winget_diag = format!(" (winget 启动失败: {err})");
                    }
                }
                Ok(output) => {
                    if !output.status.success() {
                        winget_diag = format!(
                            " (winget 退出码 {:?}: {} {})",
                            output.status.code(),
                            String::from_utf8_lossy(&output.stdout).trim(),
                            String::from_utf8_lossy(&output.stderr).trim()
                        );
                    }
                }
            }
            let found = find_winget_vdd_assets();
            if let Some(candidate_inf) = found.0 {
                if verify_trusted_vdd_cache_assets(&ps, &candidate_inf, want_arm64).is_ok() {
                    inf_path = Some(candidate_inf);
                    devcon_path = found.1;
                    settings_path = found.2;
                }
            }
        }
        devcon_path = devcon_path.filter(|d| verify_microsoft_signed_executable(d));

        // 4. Fallback: directly download official/mirror VDD driver archive.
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
                    dl_diag = format!(" ({err})");
                }
            }
        }

        let Some(inf) = inf_path else {
            bail!(
                "{}",
                format_vdd_install_missing_inf_error(
                    winget_missing,
                    &bundled_diag,
                    &winget_diag,
                    &dl_diag,
                )
            );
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

        // 5. Try direct SetupAPI install first (fast path when already elevated).
        let setup_err = match super::vdd_setup::install_piulink_virtual_display(&inf) {
            Ok(()) => {
                let after = inspect_vdd(None);
                if after.installed {
                    return Ok(after);
                }
                Some("SetupAPI 安装完成但尚未检测到 Root\\MttVDD".to_string())
            }
            Err(err) => Some(err.to_string()),
        };

        // 6. Elevated fallback: prefer devcon if present, otherwise pnputil /add-driver /install + /scan-devices.
        let inf_lit = inf.to_string_lossy().replace('\'', "''");
        let pnputil = resolve_pnputil_path();
        let pnputil_lit = pnputil.to_string_lossy().replace('\'', "''");
        let script = if let Some(devcon) = devcon_path.as_ref() {
            let devcon_lit = devcon.to_string_lossy().replace('\'', "''");
            format!(
                "$ErrorActionPreference = 'Stop'\n\
                 & '{devcon_lit}' install '{inf_lit}' 'Root\\MttVDD'\n\
                 $rc = if ($LASTEXITCODE -eq 1) {{ 3010 }} else {{ $LASTEXITCODE }}\n\
                 if ($rc -ne 0 -and $rc -ne 3010) {{\n\
                     & '{pnputil_lit}' /add-driver '{inf_lit}' /install\n\
                     $rc = $LASTEXITCODE\n\
                     & '{pnputil_lit}' /scan-devices | Out-Null\n\
                 }}\n\
                 if ($rc -eq 259 -or $rc -eq 3010) {{ exit 0 }}\n\
                 exit $rc"
            )
        } else {
            format!(
                "$ErrorActionPreference = 'Stop'\n\
                 & '{pnputil_lit}' /add-driver '{inf_lit}' /install\n\
                 $rc = $LASTEXITCODE\n\
                 & '{pnputil_lit}' /scan-devices | Out-Null\n\
                 if ($rc -eq 259 -or $rc -eq 3010) {{ exit 0 }}\n\
                 exit $rc"
            )
        };
        let utf16: Vec<u8> = script
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
        let ps = resolve_powershell_path();
        let params = format!("-NoProfile -NonInteractive -EncodedCommand {encoded}");
        let code = run_elevated_executable(&ps, &params, ps.parent(), true).map_err(|err| {
            let setup_note = setup_err
                .as_deref()
                .map(|s| format!("（SetupAPI：{s}）"))
                .unwrap_or_default();
            anyhow::anyhow!(
                "提权安装虚拟屏驱动失败：{err}{setup_note}。请在弹出的系统权限提示中点击「是」，或点击「官方驱动页」手动安装。"
            )
        })?;
        if code != 0 && code != 3010 {
            let setup_note = setup_err
                .as_deref()
                .map(|s| format!("（SetupAPI：{s}）"))
                .unwrap_or_default();
            bail!(
                "虚拟屏驱动安装未成功（退出码 {code}）{setup_note}。请尝试点击「官方驱动页」手动安装，或重启 Windows 后重试。"
            );
        }

        for _ in 0..15 {
            let after = inspect_vdd(None);
            if after.installed {
                return Ok(after);
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        bail!(
            "驱动安装程序已执行完成，但 Windows 暂未识别到 Root\\MttVDD 虚拟显示适配器。请重启系统或点击「官方驱动页」手动安装。"
        );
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
            || lower.contains("iddsampledriver")
        {
            return true;
        }
    }
    let name_lower = display_name.to_ascii_lowercase();
    name_lower.contains("mttvdd")
        || name_lower.contains("piulink virtual display")
        || name_lower.contains("virtual display driver")
        || name_lower.contains("vdd by mtt")
        || name_lower.contains("mtt1337")
        || name_lower.contains("mikethetech")
        || name_lower.contains("iddsampledriver")
}

pub(super) fn select_best_vdd_candidate(candidates: Vec<VddDeviceInfo>) -> VddDeviceInfo {
    const CM_PROB_DISABLED: u32 = 22;

    if let Some(enabled_dev) = candidates.iter().find(|c| c.state_known && c.enabled) {
        return enabled_dev.clone();
    }
    if let Some(disabled_dev) = candidates
        .iter()
        .find(|c| c.state_known && matches!(c.problem_code, None | Some(CM_PROB_DISABLED)))
    {
        return disabled_dev.clone();
    }
    if let Some(known_dev) = candidates.iter().find(|c| c.state_known) {
        return known_dev.clone();
    }
    // Preserve installed phantom/unlocated VDD adapters instead of falsely reporting Not installed.
    candidates
        .into_iter()
        .find(|c| c.installed)
        .unwrap_or_default()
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
    const CM_LOCATE_DEVNODE_PHANTOM: u32 = 0x0000_0001;
    const DN_STARTED: u32 = 0x0000_0008;
    const CM_PROB_DISABLED: u32 = 22;

    let hw_val = wide("HardwareID");
    let friendly_val = wide("FriendlyName");
    let desc_val = wide("DeviceDesc");
    let mut candidates: Vec<VddDeviceInfo> = Vec::new();

    for (enum_subkey, prefix) in [
        (r"SYSTEM\CurrentControlSet\Enum\ROOT\DISPLAY", r"ROOT\DISPLAY"),
        (r"SYSTEM\CurrentControlSet\Enum\ROOT\MTTVDD", r"ROOT\MTTVDD"),
    ] {
        let enum_root = wide(enum_subkey);
        let mut root: HKEY = null_mut();
        if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, enum_root.as_ptr(), 0, KEY_READ, &mut root) }
            != ERROR_SUCCESS
        {
            continue;
        }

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
            let instance_id = format!(r"{prefix}\{subkey}");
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
            let is_phantom = if locate_res != CR_SUCCESS {
                let phantom_res = unsafe {
                    CM_Locate_DevNodeW(&mut dev_node, wide_inst.as_ptr(), CM_LOCATE_DEVNODE_PHANTOM)
                };
                phantom_res == CR_SUCCESS
            } else {
                false
            };
            if locate_res != CR_SUCCESS && !is_phantom {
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

            let enabled =
                !is_phantom && problem_code != CM_PROB_DISABLED && (node_status & DN_STARTED) != 0;
            candidates.push(VddDeviceInfo {
                installed: true,
                enabled,
                state_known: !is_phantom,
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
    }

    select_best_vdd_candidate(candidates)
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

    #[test]
    fn sync_owned_vdd_idle_disabled_marker_writes_on_disable_and_clears_on_enable() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-vdd-idle-marker-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let marker = dir.join("PiuLink").join("owned-vdd-idle-disabled.marker");

        sync_owned_vdd_idle_disabled_marker_in(&dir, false);
        assert!(marker.is_file());

        sync_owned_vdd_idle_disabled_marker_in(&dir, true);
        assert!(!marker.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_vdd_archive_rejects_protocol_relative_redirect() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                let resp = "HTTP/1.1 302 Found\r\nLocation: //evil.example/vdd.zip\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let dir = std::env::temp_dir().join(format!(
            "piulink-vdd-redir-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("vdd.zip");
        let err = download_vdd_archive_to_file_checked(
            &format!("http://{addr}/start"),
            &dest,
            |u| u.starts_with(&format!("http://{addr}/")),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("协议相对重定向"),
            "expected protocol-relative redirect rejection, got: {err}"
        );
        assert!(!dest.exists());
        srv.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_vdd_archive_verifies_expected_sha256_and_removes_on_mismatch() {
        use sha2::{Digest, Sha256};
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let payload = b"PK\x03\x04fake-vdd-archive-payload-for-sha256-test";
        let expected_hex: String = Sha256::digest(payload)
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let payload_copy = payload.to_vec();
        let srv = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload_copy.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(&payload_copy);
                }
            }
        });

        let dir = std::env::temp_dir().join(format!(
            "piulink-vdd-sha256-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("vdd.zip");
        let allow_local = |u: &str| u.starts_with(&format!("http://{addr}/"));

        // Matching digest succeeds.
        let written = download_vdd_archive_to_file_verified(
            &format!("http://{addr}/ok"),
            &dest,
            allow_local,
            Some(&expected_hex),
        )
        .unwrap();
        assert_eq!(written as usize, payload.len());
        assert_eq!(fs::read(&dest).unwrap(), payload);

        // Mismatched digest fails and cleans up the downloaded file.
        let bad_digest = "0".repeat(64);
        let err = download_vdd_archive_to_file_verified(
            &format!("http://{addr}/bad"),
            &dest,
            allow_local,
            Some(&bad_digest),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("SHA-256"), "expected SHA-256 failure, got: {err}");
        assert!(!dest.exists(), "mismatched archive should be deleted");

        srv.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
