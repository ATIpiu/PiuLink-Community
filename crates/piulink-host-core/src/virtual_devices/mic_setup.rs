use super::probe::wide;
use super::vdd_setup::{SpDevinfoData, SpDrvinfoDataW};
use anyhow::{bail, Result};
use std::mem::size_of;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;

const PIULINK_MIC_INSTANCE_ID: &str = r"ROOT\PIULINKVIRTUALMICROPHONE\0000";
const PIULINK_MIC_HARDWARE_ID: &str = r"ROOT\PiuLinkMic";
const LEGACY_MIC_HARDWARE_ID: &str = r"ROOT\SteamStreamingMicrophone";
const PIULINK_MIC_NAME: &str = "PiuLink 虚拟麦克风";

const MEDIA_CLASS_GUID: GUID = GUID::from_u128(0x4d36e96c_e325_11ce_bfc1_08002be10318);
const DIF_REMOVE: u32 = 0x05;
const DIF_REGISTERDEVICE: u32 = 0x19;
const SPDRP_HARDWAREID: u32 = 1;
const SPDRP_FRIENDLYNAME: u32 = 12;
const SPOST_PATH: u32 = 1;
const CM_DRP_HARDWAREID: u32 = 2;
const CM_DRP_SERVICE: u32 = 5;
const ERROR_NO_SUCH_DEVINST: i32 = 0xe000020bu32 as i32;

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
    fn CM_Locate_DevNodeW(pdn_dev_inst: *mut u32, p_device_id: *const u16, ul_flags: u32) -> u32;
    fn CM_Get_DevNode_Registry_PropertyW(
        dn_dev_inst: u32,
        ul_property: u32,
        pul_reg_data_type: *mut u32,
        buffer: *mut u8,
        pul_length: *mut u32,
        ul_flags: u32,
    ) -> u32;
}

struct MicDevSet(isize);

impl Drop for MicDevSet {
    fn drop(&mut self) {
        if self.0 != -1 && self.0 != 0 {
            unsafe {
                SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }
}

fn device_property_matches(property: u32, expected: &str) -> bool {
    let instance_w = wide(PIULINK_MIC_INSTANCE_ID);
    let mut node: u32 = 0;
    if unsafe { CM_Locate_DevNodeW(&mut node, instance_w.as_ptr(), 0) } != 0 {
        return false;
    }
    let mut buf = [0u16; 256];
    let mut bytes = (buf.len() * 2) as u32;
    let mut reg_type = 0u32;
    if unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            node,
            property,
            &mut reg_type,
            buf.as_mut_ptr().cast::<u8>(),
            &mut bytes,
            0,
        )
    } != 0
    {
        return false;
    }
    let u16_len = (bytes as usize / 2).min(buf.len());
    let first_nul = buf[..u16_len]
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(u16_len);
    let text = String::from_utf16_lossy(&buf[..first_nul]);
    text.eq_ignore_ascii_case(expected)
}

fn has_native_driver() -> bool {
    device_property_matches(CM_DRP_SERVICE, "PiuLinkMic")
}

fn has_legacy_hardware_id() -> bool {
    device_property_matches(CM_DRP_HARDWAREID, LEGACY_MIC_HARDWARE_ID)
}

fn set_property_wide(set: isize, dev: &mut SpDevinfoData, prop: u32, value: &[u16]) -> Result<()> {
    let bytes_len = (value.len() * 2) as u32;
    let ok = unsafe {
        SetupDiSetDeviceRegistryPropertyW(
            set,
            dev,
            prop,
            value.as_ptr().cast::<u8>(),
            bytes_len,
        )
    };
    if ok == 0 {
        bail!(
            "SetupDiSetDeviceRegistryPropertyW(prop={prop}) failed: {}",
            std::io::Error::last_os_error()
        );
    }
    Ok(())
}

fn multi_sz(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0u16, 0u16]).collect()
}

/// Installs or updates the `ROOT\PIULINKVIRTUALMICROPHONE\0000` virtual microphone devnode
/// using SetupAPI + DiInstallDevice (matching `VirtualMicrophoneDevice.cs`).
pub(super) fn install_piulink_virtual_microphone(inf_path: &Path) -> Result<()> {
    let inf_str = inf_path.to_string_lossy();
    if inf_str.len() >= 260 {
        bail!("The virtual microphone driver path exceeds 259 characters.");
    }
    if !inf_path.is_file() {
        bail!("Virtual microphone INF not found: {}", inf_path.display());
    }

    let inf_w = wide(&inf_str);
    unsafe {
        SetupSetNonInteractiveMode(1);
        if SetupCopyOEMInfW(
            inf_w.as_ptr(),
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
                "SetupCopyOEMInfW failed for {}: {}",
                inf_path.display(),
                std::io::Error::last_os_error()
            );
        }
    }

    let raw_set = unsafe { SetupDiCreateDeviceInfoList(&MEDIA_CLASS_GUID, 0) };
    if raw_set == -1 || raw_set == 0 {
        bail!(
            "SetupDiCreateDeviceInfoList failed: {}",
            std::io::Error::last_os_error()
        );
    }
    let set = MicDevSet(raw_set);

    let mut device = SpDevinfoData {
        cb_size: size_of::<SpDevinfoData>() as u32,
        class_guid: MEDIA_CLASS_GUID,
        dev_inst: 0,
        reserved: 0,
    };
    let instance_w = wide(PIULINK_MIC_INSTANCE_ID);
    let name_w = wide(PIULINK_MIC_NAME);
    let hw_id_w = multi_sz(PIULINK_MIC_HARDWARE_ID);

    let existed =
        unsafe { SetupDiOpenDeviceInfoW(set.0, instance_w.as_ptr(), 0, 0, &mut device) } != 0;
    if !existed {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(ERROR_NO_SUCH_DEVINST) {
            bail!("SetupDiOpenDeviceInfoW failed: {err}");
        }
        let created = unsafe {
            SetupDiCreateDeviceInfoW(
                set.0,
                instance_w.as_ptr(),
                &MEDIA_CLASS_GUID,
                name_w.as_ptr(),
                0,
                0,
                &mut device,
            )
        };
        if created == 0 {
            bail!(
                "SetupDiCreateDeviceInfoW failed: {}",
                std::io::Error::last_os_error()
            );
        }
        set_property_wide(set.0, &mut device, SPDRP_HARDWAREID, &hw_id_w)?;
        set_property_wide(set.0, &mut device, SPDRP_FRIENDLYNAME, &name_w)?;
        if unsafe { SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set.0, &mut device) } == 0 {
            bail!(
                "SetupDiCallClassInstaller(DIF_REGISTERDEVICE) failed: {}",
                std::io::Error::last_os_error()
            );
        }
    }

    let migrating = existed && has_legacy_hardware_id();
    let bind_result = (|| -> Result<()> {
        set_property_wide(set.0, &mut device, SPDRP_HARDWAREID, &hw_id_w)?;
        let mut need_reboot: i32 = 0;
        let ok = unsafe {
            DiInstallDevice(0, set.0, &mut device, null_mut(), 0, &mut need_reboot)
        };
        if ok == 0 {
            bail!(
                "DiInstallDevice failed for PiuLinkMic: {}",
                std::io::Error::last_os_error()
            );
        }
        if need_reboot != 0 || !has_native_driver() {
            bail!("PiuLink microphone driver binding is not active (reboot={need_reboot}).");
        }
        set_property_wide(set.0, &mut device, SPDRP_FRIENDLYNAME, &name_w)?;
        Ok(())
    })();

    if let Err(err) = bind_result {
        if !existed {
            let _ = unsafe { SetupDiCallClassInstaller(DIF_REMOVE, set.0, &mut device) };
        } else if migrating {
            let legacy_w = multi_sz(LEGACY_MIC_HARDWARE_ID);
            let _ = set_property_wide(set.0, &mut device, SPDRP_HARDWAREID, &legacy_w);
            let mut reboot = 0i32;
            let _ = unsafe { DiInstallDevice(0, set.0, &mut device, null_mut(), 0, &mut reboot) };
        }
        return Err(err);
    }

    Ok(())
}

/// Removes the owned `ROOT\PIULINKVIRTUALMICROPHONE\0000` devnode during MSI rollback.
pub(super) fn rollback_piulink_virtual_microphone() -> Result<()> {
    let raw_set = unsafe { SetupDiCreateDeviceInfoList(&MEDIA_CLASS_GUID, 0) };
    if raw_set == -1 || raw_set == 0 {
        return Ok(());
    }
    let set = MicDevSet(raw_set);
    let mut device = SpDevinfoData {
        cb_size: size_of::<SpDevinfoData>() as u32,
        class_guid: MEDIA_CLASS_GUID,
        dev_inst: 0,
        reserved: 0,
    };
    let instance_w = wide(PIULINK_MIC_INSTANCE_ID);
    if unsafe { SetupDiOpenDeviceInfoW(set.0, instance_w.as_ptr(), 0, 0, &mut device) } != 0 {
        let _ = unsafe { SetupDiCallClassInstaller(DIF_REMOVE, set.0, &mut device) };
    }
    Ok(())
}
