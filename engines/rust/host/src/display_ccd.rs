use anyhow::{Context, Result};
use std::{io, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INSUFFICIENT_BUFFER, LUID},
};

// wingdi.h packs the mode index into the high half for virtual-aware paths.
// The low half holds the clone group (source) or desktop image index (target).
pub(super) const VIRTUAL_PATH: u32 = 0x8;

pub(super) fn mode_index(flags: u32, word: u32) -> u32 {
    if flags & VIRTUAL_PATH == 0 {
        word
    } else if word >> 16 == 0xffff {
        u32::MAX
    } else {
        word >> 16
    }
}

pub(super) fn mode_word(flags: u32, index: u32, auxiliary: u32) -> u32 {
    if flags & VIRTUAL_PATH == 0 { index } else { (index << 16) | (auxiliary & 0xffff) }
}

pub(super) fn sdk(code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code).into())
    }
}

pub(super) fn identity(adapter: LUID, id: u32) -> [u32; 3] {
    [adapter.LowPart, adapter.HighPart as u32, id]
}

pub(crate) fn validate_current_database() -> Result<()> {
    sdk(unsafe {
        SetDisplayConfig(
            0,
            null_mut(),
            0,
            null_mut(),
            SDC_VALIDATE | SDC_USE_DATABASE_CURRENT,
        )
    })
    .context("Windows display configuration is temporarily unavailable")
}

pub(super) fn query(
    flags: QUERY_DISPLAY_CONFIG_FLAGS,
) -> Result<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    for _ in 0..5 {
        // Callers interpret the mode unions according to the query flags.
        let (mut paths, mut modes) = (0, 0);
        sdk(unsafe { GetDisplayConfigBufferSizes(flags, &mut paths, &mut modes) } as i32)?;
        let mut path_info = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut mode_info = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let mut stored_topology = 0;
        let topology = if flags & QDC_DATABASE_CURRENT != 0 {
            &mut stored_topology
        } else {
            null_mut()
        };
        let status = unsafe {
            QueryDisplayConfig(
                flags,
                &mut paths,
                path_info.as_mut_ptr(),
                &mut modes,
                mode_info.as_mut_ptr(),
                topology,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        sdk(status as i32)?;
        path_info.truncate(paths as usize);
        mode_info.truncate(modes as usize);
        return Ok((path_info, mode_info));
    }
    anyhow::bail!("Windows display layout is still changing")
}

pub(super) fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> Result<String> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
    source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
        size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
        adapterId: path.sourceInfo.adapterId,
        id: path.sourceInfo.id,
    };
    sdk(unsafe { DisplayConfigGetDeviceInfo(&mut source.header) })?;
    Ok(text(&source.viewGdiDeviceName))
}

pub(super) fn target_name(path: &DISPLAYCONFIG_PATH_INFO) -> Result<DISPLAYCONFIG_TARGET_DEVICE_NAME> {
    let mut info = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
    info.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
        size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
        adapterId: path.targetInfo.adapterId,
        id: path.targetInfo.id,
    };
    sdk(unsafe { DisplayConfigGetDeviceInfo(&mut info.header) })
        .context("querying the Windows monitor interface")?;
    Ok(info)
}

pub(super) fn monitor_path(path: &DISPLAYCONFIG_PATH_INFO) -> Result<String> {
    Ok(text(&target_name(path)?.monitorDevicePath))
}

pub(super) fn text(value: &[u16]) -> String {
    let end = value
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

pub(super) fn is_owned_adapter_path(path: &str) -> bool {
    owned_adapter_with(path, is_numbered_mttvdd)
}

// Match the service broker's numbered fallback only after checking the exact
// devnode's HardwareIDs. A ROOT\DISPLAY number alone cannot prove ownership.
fn is_numbered_mttvdd(number: u32) -> bool {
    use windows_sys::Win32::Devices::{DeviceAndDriverInstallation::*, Properties::*};
    let instance: Vec<u16> = format!(r"ROOT\DISPLAY\{number:04X}")
        .encode_utf16().chain([0]).collect();
    let mut device = 0;
    if unsafe { CM_Locate_DevNodeW(&mut device, instance.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
        return false;
    }
    let mut ids = [0u16; 256];
    let mut bytes = size_of_val(&ids) as u32;
    let mut kind = 0;
    let result = unsafe {
        CM_Get_DevNode_PropertyW(
            device, &DEVPKEY_Device_HardwareIds, &mut kind,
            ids.as_mut_ptr().cast(), &mut bytes, 0,
        )
    };
    result == CR_SUCCESS && kind == DEVPROP_TYPE_STRING_LIST && bytes % 2 == 0
        && ids.get(..bytes as usize / 2).is_some_and(is_mttvdd_hardware_list)
}

fn is_mttvdd_hardware_list(ids: &[u16]) -> bool {
    ids.strip_suffix(&[0, 0]).is_some_and(|list| {
        list.split(|&u| u == 0).any(|id| {
            String::from_utf16(id).is_ok_and(|s| s.eq_ignore_ascii_case(r"ROOT\MttVDD"))
        })
    })
}

fn owned_adapter_with(path: &str, matches_id: impl FnOnce(u32) -> bool) -> bool {
    path.rsplit_once('#').is_some_and(|(instance, class)| {
        if !(class.starts_with('{') && class.ends_with('}')
            && uuid::Uuid::parse_str(&class[1..class.len() - 1]).is_ok()) {
            return false;
        }
        let Some((prefix, id)) = instance.rsplit_once('#') else { return false };
        prefix.eq_ignore_ascii_case(r"\\?\ROOT#DISPLAY") && (id.eq_ignore_ascii_case("PIULINK")
            || (id.len() == 4 && id.bytes().all(|b| b.is_ascii_hexdigit())
                && u32::from_str_radix(id, 16).is_ok_and(|n| n < 32 && matches_id(n))))
    })
}

pub(super) fn is_physical_output_technology(tech: DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> bool {
    matches!(
        tech,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_SVIDEO
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_COMPOSITE_VIDEO
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_COMPONENT_VIDEO
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_D_JPN
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_SDI
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EXTERNAL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_USB_TUNNEL
            | DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL
    )
}

pub(crate) fn safe_owned_monitor_detach() -> Result<bool> {
    let (paths, _) = query(QDC_ONLY_ACTIVE_PATHS | QDC_VIRTUAL_MODE_AWARE)?;
    let mut physical = false;
    for path in paths {
        let mut name = DISPLAYCONFIG_ADAPTER_NAME::default();
        name.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME,
            size: size_of::<DISPLAYCONFIG_ADAPTER_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: 0,
        };
        sdk(unsafe { DisplayConfigGetDeviceInfo(&mut name.header) })?;
        if is_owned_adapter_path(&text(&name.adapterDevicePath)) {
            return Ok(false); // The interactive topology recovery must detach it first.
        }
        physical |= is_physical_output_technology(path.targetInfo.outputTechnology)
            && !monitor_path(&path)?.trim().is_empty();
    }
    Ok(physical)
}

#[cfg(test)]
mod owned_adapter_tests {
    #[test]
    fn numbered_display_requires_exact_hardware_id() {
        let owns = |s: &str| super::is_mttvdd_hardware_list(&s.encode_utf16().collect::<Vec<_>>());
        assert!(owns("other\0ROOT\\mttvdd\0\0"));
        assert!(!owns("ROOT\\MttVDD2\0\0"));
        assert!(!owns("ROOT\\MttVDD\0"));
    }

    #[test]
    fn compares_the_complete_owned_identity() {
        let class = "{5b45201d-f2f2-4f3b-85bb-30ff1f953599}";
        for (instance, expected) in [("piulink", true), ("piulink2", false), ("0002", false)] {
            assert_eq!(super::owned_adapter_with(&format!(r"\\?\ROOT#DISPLAY#{instance}#{class}"), |_| false), expected);
        }
        for (id, expected) in [("0000", true), ("001f", true), ("0020", false), ("01", false), ("+001", false)] {
            assert_eq!(super::owned_adapter_with(&format!(r"\\?\ROOT#DISPLAY#{id}#{class}"), |_| true), expected);
        }
        assert!(!super::is_owned_adapter_path(r"\\?\ROOT#DISPLAY#PIULINK#{}"));
    }
}
