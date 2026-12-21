use super::probe::wide;
use super::*;
use anyhow::{bail, Result};
use std::mem::size_of;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE,
    REG_SZ,
};

const PIULINK_VDD_INSTANCE_ID: &str = r"ROOT\DISPLAY\PIULINK";
const PIULINK_VDD_HARDWARE_ID: &str = r"ROOT\MttVDD";
const PIULINK_VDD_NAME: &str = "PiuLink Virtual Display";
const JOURNAL_ROOT: &str = r"SOFTWARE\ATIPiu Labs\PiuLink Host\Installer\VirtualDisplay";
const JOURNAL_KEY: &str = r"SOFTWARE\ATIPiu Labs\PiuLink Host\Installer\VirtualDisplay\RustMsi";

const DISPLAY_CLASS_GUID: GUID = GUID::from_u128(0x4d36e968_e325_11ce_bfc1_08002be10318);
const DIF_REMOVE: u32 = 0x05;
const DIF_REGISTERDEVICE: u32 = 0x19;
const SPDIT_COMPATDRIVER: u32 = 2;
const SPDRP_HARDWAREID: u32 = 1;
const SPDRP_FRIENDLYNAME: u32 = 12;
const DI_QUIETINSTALL: u32 = 0x0080_0000;
const DI_ENUMSINGLEINF: u32 = 0x0001_0000;
const DI_FLAGSEX_ALLOWEXCLUDEDDRVS: u32 = 0x0000_0800;
const SPOST_PATH: u32 = 1;
const DN_STARTED: u32 = 0x0000_0008;
const CM_PROB_DISABLED: u32 = 22;
const CM_DISABLE_UI_NOT_OK: u32 = 0x0000_0004;
const CM_DISABLE_PERSIST: u32 = 0x0000_0008;
const ERROR_NO_SUCH_DEVINST: i32 = 0xe000020bu32 as i32;
const ERROR_AUTHENTICODE_PUBLISHER_NOT_TRUSTED: i32 = 0xe0000242u32 as i32;
const ERROR_AUTHENTICODE_TRUST_NOT_ESTABLISHED: i32 = 0xe0000243u32 as i32;
const ERROR_DRIVER_NONNATIVE: i32 = 0xe0000247u32 as i32;

pub(super) fn format_setup_api_code(code: Option<i32>) -> Option<&'static str> {
    match code? {
        ERROR_AUTHENTICODE_PUBLISHER_NOT_TRUSTED => Some(
            "驱动签名发布者未被系统信任（0xE0000242 / ERROR_AUTHENTICODE_PUBLISHER_NOT_TRUSTED），\
             后台非交互安装无法弹出信任提示；请以管理员身份交互运行驱动安装器或在“信任的发布者”中导入证书后重试",
        ),
        ERROR_AUTHENTICODE_TRUST_NOT_ESTABLISHED => Some(
            "驱动签名信任链未建立（0xE0000243 / ERROR_AUTHENTICODE_TRUST_NOT_ESTABLISHED）；\
             请检查系统根证书更新或手动以管理员身份安装签名版驱动",
        ),
        ERROR_DRIVER_NONNATIVE => Some(
            "驱动架构与当前 Windows 系统不匹配（0xE0000247 / ERROR_DRIVER_NONNATIVE）",
        ),
        _ => None,
    }
}

pub(super) fn format_setup_api_error(context: &str, err: &std::io::Error) -> String {
    match format_setup_api_code(err.raw_os_error()) {
        Some(hint) => format!("{context} failed: {hint} ({err})"),
        None => format!("{context} failed: {err}"),
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SpDevinfoData {
    pub(super) cb_size: u32,
    pub(super) class_guid: GUID,
    pub(super) dev_inst: u32,
    pub(super) reserved: usize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SpDevinstallParamsW {
    cb_size: u32,
    flags: u32,
    flags_ex: u32,
    hwnd_parent: isize,
    install_msg_handler: isize,
    install_msg_handler_context: isize,
    file_queue: isize,
    class_install_reserved: usize,
    reserved: u32,
    driver_path: [u16; 260],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct SpDrvinfoDataW {
    cb_size: u32,
    driver_type: u32,
    reserved: usize,
    description: [u16; 256],
    mfg_name: [u16; 256],
    provider_name: [u16; 256],
    driver_date: FILETIME,
    driver_version: u64,
}

#[link(name = "setupapi")]
extern "system" {
    fn SetupSetNonInteractiveMode(non_interactive: i32) -> i32;
    fn SetupCopyOEMInfW(
        source_inf_file_name: *const u16,
        oem_source_media_location: *const u16,
        oem_source_media_type: u32,
        copy_style: u32,
        destination_inf_file_name: *mut u16,
        destination_inf_file_name_size: u32,
        required_size: *mut u32,
        destination_inf_file_name_component: *mut *mut u16,
    ) -> i32;
    fn SetupDiCreateDeviceInfoList(class_guid: *const GUID, hwnd_parent: isize) -> isize;
    fn SetupDiDestroyDeviceInfoList(device_info_set: isize) -> i32;
    fn SetupDiCreateDeviceInfoW(
        device_info_set: isize,
        device_name: *const u16,
        class_guid: *const GUID,
        device_description: *const u16,
        hwnd_parent: isize,
        creation_flags: u32,
        device_info_data: *mut SpDevinfoData,
    ) -> i32;
    fn SetupDiOpenDeviceInfoW(
        device_info_set: isize,
        device_instance_id: *const u16,
        hwnd_parent: isize,
        open_flags: u32,
        device_info_data: *mut SpDevinfoData,
    ) -> i32;
    fn SetupDiSetDeviceRegistryPropertyW(
        device_info_set: isize,
        device_info_data: *mut SpDevinfoData,
        property: u32,
        property_buffer: *const u8,
        property_buffer_size: u32,
    ) -> i32;
    fn SetupDiCallClassInstaller(
        install_function: u32,
        device_info_set: isize,
        device_info_data: *mut SpDevinfoData,
    ) -> i32;
    fn SetupDiGetDeviceInstallParamsW(
        device_info_set: isize,
        device_info_data: *mut SpDevinfoData,
        device_install_params: *mut SpDevinstallParamsW,
    ) -> i32;
    fn SetupDiSetDeviceInstallParamsW(
        device_info_set: isize,
        device_info_data: *mut SpDevinfoData,
        device_install_params: *const SpDevinstallParamsW,
    ) -> i32;
    fn SetupDiBuildDriverInfoList(
        device_info_set: isize,
        device_info_data: *mut SpDevinfoData,
        driver_type: u32,
    ) -> i32;
    fn SetupDiEnumDriverInfoW(
        device_info_set: isize,
        device_info_data: *mut SpDevinfoData,
        driver_type: u32,
        member_index: u32,
        driver_info_data: *mut SpDrvinfoDataW,
    ) -> i32;
}

#[link(name = "newdev")]
extern "system" {
    fn DiInstallDevice(
        hwnd_parent: isize,
        device_info_set: isize,
        device_info_data: *mut SpDevinfoData,
        driver_info_data: *mut SpDrvinfoDataW,
        flags: u32,
        need_reboot: *mut i32,
    ) -> i32;
}

#[link(name = "cfgmgr32")]
extern "system" {
    fn CM_Locate_DevNodeW(
        pdn_dev_inst: *mut u32,
        p_device_id: *const u16,
        ul_flags: u32,
    ) -> u32;
    fn CM_Enable_DevNode(dn_dev_inst: u32, ul_flags: u32) -> u32;
    fn CM_Disable_DevNode(dn_dev_inst: u32, ul_flags: u32) -> u32;
    fn CM_Get_DevNode_Status(
        pul_status: *mut u32,
        pul_problem_number: *mut u32,
        dn_dev_inst: u32,
        ul_flags: u32,
    ) -> u32;
}

struct DisplaySet(isize);
impl Drop for DisplaySet {
    fn drop(&mut self) {
        if self.0 != -1 && self.0 != 0 {
            unsafe {
                SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }
}

fn open_display_set() -> Result<DisplaySet> {
    let h = unsafe { SetupDiCreateDeviceInfoList(&DISPLAY_CLASS_GUID, 0) };
    if h == -1 || h == 0 {
        bail!(
            "SetupDiCreateDeviceInfoList failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(DisplaySet(h))
}

fn new_devinfo() -> SpDevinfoData {
    let mut d: SpDevinfoData = unsafe { std::mem::zeroed() };
    d.cb_size = size_of::<SpDevinfoData>() as u32;
    d
}

fn set_reg_prop_wide(
    set: &DisplaySet,
    dev: &mut SpDevinfoData,
    prop: u32,
    value_with_nulls: &str,
) -> Result<()> {
    let units: Vec<u16> = value_with_nulls.encode_utf16().collect();
    let bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * 2)
    };
    let ok = unsafe {
        SetupDiSetDeviceRegistryPropertyW(set.0, dev, prop, bytes.as_ptr(), bytes.len() as u32)
    };
    if ok == 0 {
        bail!(
            "SetupDiSetDeviceRegistryPropertyW({prop}) failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

fn wait_for_device_state(dev_inst: u32, started: bool) -> bool {
    let expected_problem = if started { 0 } else { CM_PROB_DISABLED };
    for _ in 0..60 {
        let mut status = 0u32;
        let mut problem = 0u32;
        if unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev_inst, 0) } == 0
            && problem == expected_problem
            && ((status & DN_STARTED) != 0) == started
        {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    false
}

fn write_install_journal() {
    let subkey = wide(JOURNAL_KEY);
    let mut hkey: HKEY = null_mut();
    if unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            subkey.as_ptr(),
            0,
            null_mut(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            null_mut(),
            &mut hkey,
            null_mut(),
        )
    } == ERROR_SUCCESS
    {
        for (name, val) in [
            ("Instance", PIULINK_VDD_INSTANCE_ID),
            ("HardwareId", PIULINK_VDD_HARDWARE_ID),
        ] {
            let wn = wide(name);
            let wv = wide(val);
            unsafe {
                let _ = RegSetValueExW(
                    hkey,
                    wn.as_ptr(),
                    0,
                    REG_SZ,
                    wv.as_ptr().cast(),
                    (wv.len() * 2) as u32,
                );
            }
        }
        unsafe { RegCloseKey(hkey) };
    }
}

fn read_install_journal_matches() -> bool {
    let subkey = wide(JOURNAL_KEY);
    let mut hkey: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) }
        != ERROR_SUCCESS
    {
        return false;
    }
    let read_str = |name: &str| -> Option<String> {
        let wn = wide(name);
        let mut vt = 0u32;
        let mut buf = [0u16; 256];
        let mut blen = (buf.len() * 2) as u32;
        let q = unsafe {
            RegQueryValueExW(
                hkey,
                wn.as_ptr(),
                null_mut(),
                &mut vt,
                buf.as_mut_ptr().cast(),
                &mut blen,
            )
        };
        if q == ERROR_SUCCESS && vt == REG_SZ && blen >= 2 {
            Some(
                String::from_utf16_lossy(&buf[..(blen as usize / 2).min(buf.len())])
                    .trim_end_matches('\0')
                    .to_string(),
            )
        } else {
            None
        }
    };
    let inst_ok = read_str("Instance")
        .map(|s| s.eq_ignore_ascii_case(PIULINK_VDD_INSTANCE_ID))
        .unwrap_or(false);
    let hw_ok = read_str("HardwareId")
        .map(|s| s.eq_ignore_ascii_case(PIULINK_VDD_HARDWARE_ID))
        .unwrap_or(false);
    unsafe { RegCloseKey(hkey) };
    inst_ok && hw_ok
}

pub(super) fn commit_piulink_virtual_display() {
    let root = wide(JOURNAL_ROOT);
    let child = wide("RustMsi");
    let mut hkey: HKEY = null_mut();
    if unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, root.as_ptr(), 0, KEY_WRITE, &mut hkey) }
        == ERROR_SUCCESS
    {
        unsafe {
            let _ = RegDeleteTreeW(hkey, child.as_ptr());
            RegCloseKey(hkey);
        }
    }
}

/// Creates `ROOT\DISPLAY\PIULINK` (`ROOT\MttVDD`), installs `MttVDD.inf` via `DiInstallDevice`,
/// sets `SPDRP_FRIENDLYNAME = "PiuLink Virtual Display"`, provisions `vdd_settings.xml`,
/// and disables the adapter persistently until streaming/Super Screen enables it.
pub(super) fn install_piulink_virtual_display(inf_path: &Path) -> Result<()> {
    let existing = inspect_vdd(None);
    if existing.installed {
        if !existing
            .instance_id
            .as_deref()
            .map(|id| id.eq_ignore_ascii_case(PIULINK_VDD_INSTANCE_ID))
            .unwrap_or(false)
        {
            return Ok(());
        }
        let xml_upgraded =
            provision_vdd_settings_from_dir(inf_path, &get_vdd_settings_dir()).unwrap_or(false);
        if existing.state_known
            && ((existing.problem_code.is_some()
                && existing.problem_code != Some(CM_PROB_DISABLED))
                || (existing.enabled && xml_upgraded))
        {
            let wide_inst = wide(PIULINK_VDD_INSTANCE_ID);
            let mut node = 0u32;
            if unsafe { CM_Locate_DevNodeW(&mut node, wide_inst.as_ptr(), 0) } == 0 {
                unsafe {
                    let _ =
                        CM_Disable_DevNode(node, CM_DISABLE_UI_NOT_OK | CM_DISABLE_PERSIST);
                }
                let _ = wait_for_device_state(node, false);
                unsafe {
                    let _ = CM_Enable_DevNode(node, 0);
                }
                let _ = wait_for_device_state(node, true);
            }
        }
        return Ok(());
    }

    if !inf_path.is_file() {
        bail!("Bundled virtual display driver is missing: {}", inf_path.display());
    }
    let inf_str = inf_path.to_string_lossy();
    if inf_str.len() >= 260 {
        bail!("The virtual display driver path exceeds SetupAPI's 259-char limit.");
    }
    let inf_wide = wide(&inf_str);
    let inst_wide = wide(PIULINK_VDD_INSTANCE_ID);
    let name_wide = wide(PIULINK_VDD_NAME);

    unsafe {
        SetupSetNonInteractiveMode(1);
        if SetupCopyOEMInfW(
            inf_wide.as_ptr(),
            null(),
            SPOST_PATH,
            0,
            null_mut(),
            0,
            null_mut(),
            null_mut(),
        ) == 0
        {
            bail!(
                "{}",
                format_setup_api_error("SetupCopyOEMInfW", &std::io::Error::last_os_error())
            );
        }
    }

    let set = open_display_set()?;
    let mut device = new_devinfo();
    if unsafe {
        SetupDiCreateDeviceInfoW(
            set.0,
            inst_wide.as_ptr(),
            &DISPLAY_CLASS_GUID,
            name_wide.as_ptr(),
            0,
            0,
            &mut device,
        )
    } == 0
    {
        bail!(
            "SetupDiCreateDeviceInfoW failed: {}",
            std::io::Error::last_os_error()
        );
    }

    set_reg_prop_wide(&set, &mut device, SPDRP_HARDWAREID, "ROOT\\MttVDD\0\0")?;
    set_reg_prop_wide(
        &set,
        &mut device,
        SPDRP_FRIENDLYNAME,
        "PiuLink Virtual Display\0",
    )?;

    write_install_journal();

    if unsafe { SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, &mut device) } == 0 {
        bail!(
            "SetupDiCallClassInstaller(DIF_REGISTERDEVICE) failed: {}",
            std::io::Error::last_os_error()
        );
    }

    let mut params: SpDevinstallParamsW = unsafe { std::mem::zeroed() };
    params.cb_size = size_of::<SpDevinstallParamsW>() as u32;
    if unsafe { SetupDiGetDeviceInstallParamsW(set.0, &mut device, &mut params) } == 0 {
        bail!(
            "SetupDiGetDeviceInstallParamsW failed: {}",
            std::io::Error::last_os_error()
        );
    }
    params.flags |= DI_QUIETINSTALL | DI_ENUMSINGLEINF;
    params.flags_ex |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
    let copy_len = inf_wide.len().min(params.driver_path.len());
    params.driver_path[..copy_len].copy_from_slice(&inf_wide[..copy_len]);
    if unsafe { SetupDiSetDeviceInstallParamsW(set.0, &mut device, &params) } == 0 {
        bail!(
            "SetupDiSetDeviceInstallParamsW failed: {}",
            std::io::Error::last_os_error()
        );
    }

    if unsafe { SetupDiBuildDriverInfoList(set.0, &mut device, SPDIT_COMPATDRIVER) } == 0 {
        bail!(
            "SetupDiBuildDriverInfoList failed: {}",
            std::io::Error::last_os_error()
        );
    }

    let mut drv: SpDrvinfoDataW = unsafe { std::mem::zeroed() };
    drv.cb_size = size_of::<SpDrvinfoDataW>() as u32;
    if unsafe { SetupDiEnumDriverInfoW(set.0, &mut device, SPDIT_COMPATDRIVER, 0, &mut drv) }
        == 0
    {
        bail!(
            "SetupDiEnumDriverInfoW failed: {}",
            std::io::Error::last_os_error()
        );
    }

    let mut reboot: i32 = 0;
    if unsafe { DiInstallDevice(0, set.0, &mut device, &mut drv, 0, &mut reboot) } == 0 {
        bail!(
            "{}",
            format_setup_api_error("DiInstallDevice", &std::io::Error::last_os_error())
        );
    }

    let mut owned = new_devinfo();
    if unsafe { SetupDiOpenDeviceInfoW(set.0, inst_wide.as_ptr(), 0, 0, &mut owned) } == 0 {
        bail!(
            "SetupDiOpenDeviceInfoW failed: {}",
            std::io::Error::last_os_error()
        );
    }
    if owned.dev_inst != device.dev_inst {
        bail!("The new virtual display adapter did not match PiuLink ownership.");
    }
    set_reg_prop_wide(
        &set,
        &mut owned,
        SPDRP_FRIENDLYNAME,
        "PiuLink Virtual Display\0",
    )?;

    if !wait_for_device_state(owned.dev_inst, true) {
        if reboot != 0 {
            bail!("The virtual display needs a restart before Windows can use it.");
        }
        bail!("Windows did not start the installed virtual display adapter.");
    }

    let _ = provision_vdd_settings_from_dir(inf_path, &get_vdd_settings_dir());

    let disable_res = unsafe {
        CM_Disable_DevNode(owned.dev_inst, CM_DISABLE_UI_NOT_OK | CM_DISABLE_PERSIST)
    };
    if disable_res != 0 {
        bail!(
            "Windows could not disable the new virtual display adapter (CONFIGRET 0x{disable_res:X})."
        );
    }
    if !wait_for_device_state(owned.dev_inst, false) {
        bail!("Windows did not confirm that the new virtual display adapter was disabled.");
    }

    Ok(())
}

pub(super) fn rollback_piulink_virtual_display() -> Result<()> {
    if !read_install_journal_matches() {
        return Ok(());
    }
    let set = open_display_set()?;
    let mut device = new_devinfo();
    let inst_wide = wide(PIULINK_VDD_INSTANCE_ID);
    if unsafe { SetupDiOpenDeviceInfoW(set.0, inst_wide.as_ptr(), 0, 0, &mut device) } != 0 {
        if unsafe { SetupDiCallClassInstaller(DIF_REMOVE, set.0, &mut device) } == 0 {
            bail!(
                "SetupDiCallClassInstaller(DIF_REMOVE) failed: {}",
                std::io::Error::last_os_error()
            );
        }
    } else {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_NO_SUCH_DEVINST) {
            bail!("SetupDiOpenDeviceInfoW during rollback failed: {err}");
        }
    }
    commit_piulink_virtual_display();
    Ok(())
}
