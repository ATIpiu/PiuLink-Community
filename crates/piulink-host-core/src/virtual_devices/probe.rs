use super::manager::classify_device_name;

#[derive(Debug, Default)]
pub(super) struct RegistryProbeResult {
    pub(super) vdd_devices: Vec<String>,
    pub(super) mic_devices: Vec<String>,
    pub(super) speaker_devices: Vec<String>,
}


#[cfg(windows)]
pub(super) fn probe_virtual_devices_registry() -> RegistryProbeResult {
    let mut out = RegistryProbeResult::default();

    // Display class GUID: {4d36e968-e325-11ce-bfc1-08002be10318}
    let display_names = enumerate_class_driver_descriptions(
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}",
    );
    for name in display_names {
        if classify_device_name(&name) == Some("vdd") && !out.vdd_devices.contains(&name) {
            out.vdd_devices.push(name);
        }
    }

    // Media / Audio class GUID: {4d36e96c-e325-11ce-bfc1-08002be10318}
    let media_names = enumerate_class_driver_descriptions(
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e96c-e325-11ce-bfc1-08002be10318}",
    );
    for name in media_names {
        match classify_device_name(&name) {
            Some("mic") if !out.mic_devices.contains(&name) => out.mic_devices.push(name),
            Some("speaker") if !out.speaker_devices.contains(&name) => {
                out.speaker_devices.push(name)
            }
            _ => {}
        }
    }

    // AudioEndpoint class GUID: {c166523c-fe0c-4a94-a586-f1a80cfbbf3e}
    let endpoint_names = enumerate_class_driver_descriptions(
        r"SYSTEM\CurrentControlSet\Control\Class\{c166523c-fe0c-4a94-a586-f1a80cfbbf3e}",
    );
    for name in endpoint_names {
        match classify_device_name(&name) {
            Some("mic") if !out.mic_devices.contains(&name) => out.mic_devices.push(name),
            Some("speaker") if !out.speaker_devices.contains(&name) => {
                out.speaker_devices.push(name)
            }
            _ => {}
        }
    }

    out
}

#[cfg(not(windows))]
pub(super) fn probe_virtual_devices_registry() -> RegistryProbeResult {
    RegistryProbeResult::default()
}

#[cfg(not(windows))]
pub(super) fn query_default_audio_endpoints() -> (Option<String>, Option<String>) {
    (None, None)
}

#[cfg(not(windows))]
pub(super) fn restore_default_audio_endpoints(_render_id: Option<&str>, _capture_id: Option<&str>) {}

/// Read-only probe checking whether the ViGEmBus kernel driver is installed on this host.
#[cfg(windows)]
pub fn vigembus_installed() -> bool {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::path::PathBuf::from(system_root)
        .join("System32")
        .join("drivers")
        .join("ViGEmBus.sys")
        .is_file()
}

/// Read-only probe checking whether the ViGEmBus kernel driver is installed on this host.
#[cfg(not(windows))]
pub fn vigembus_installed() -> bool {
    false
}

#[cfg(windows)]
pub(super) fn query_default_audio_endpoints() -> (Option<String>, Option<String>) {
    use std::ffi::c_void;
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };

    const CLSID_MMDEVICE_ENUMERATOR: GUID = GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e);
    const IID_IMMDEVICE_ENUMERATOR: GUID = GUID::from_u128(0xa95664d2_9614_4f35_a746_de8db63617e6);

    #[repr(C)]
    struct IMMDeviceEnumeratorVtbl {
        // IUnknown
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        // IMMDeviceEnumerator
        enum_audio_endpoints: *const c_void,
        get_default_audio_endpoint:
            unsafe extern "system" fn(*mut c_void, u32, u32, *mut *mut c_void) -> i32,
    }

    #[repr(C)]
    struct IMMDeviceVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        activate: *const c_void,
        open_property_store: *const c_void,
        get_id: unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> i32,
    }

    unsafe fn get_default_id(enum_ptr: *mut c_void, data_flow: u32) -> Option<String> {
        let vtbl = *(enum_ptr as *const *const IMMDeviceEnumeratorVtbl);
        let mut dev: *mut c_void = std::ptr::null_mut();
        // eConsole = 0
        if ((*vtbl).get_default_audio_endpoint)(enum_ptr, data_flow, 0, &mut dev) < 0 || dev.is_null()
        {
            return None;
        }
        let dev_vtbl = *(dev as *const *const IMMDeviceVtbl);
        let mut id_ptr: *mut u16 = std::ptr::null_mut();
        let hr = ((*dev_vtbl).get_id)(dev, &mut id_ptr);
        ((*dev_vtbl).release)(dev);
        if hr < 0 || id_ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while len < 1024 && *id_ptr.add(len) != 0 {
            len += 1;
        }
        let id = String::from_utf16_lossy(std::slice::from_raw_parts(id_ptr, len));
        CoTaskMemFree(id_ptr as *const c_void);
        Some(id)
    }

    unsafe {
        let init_hr = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut enum_ptr: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_MMDEVICE_ENUMERATOR,
            std::ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IMMDEVICE_ENUMERATOR,
            &mut enum_ptr,
        );
        let res = if hr >= 0 && !enum_ptr.is_null() {
            // eRender = 0, eCapture = 1
            let render = get_default_id(enum_ptr, 0);
            let capture = get_default_id(enum_ptr, 1);
            let vtbl = *(enum_ptr as *const *const IMMDeviceEnumeratorVtbl);
            ((*vtbl).release)(enum_ptr);
            (render, capture)
        } else {
            (None, None)
        };
        if init_hr >= 0 {
            CoUninitialize();
        }
        res
    }
}

#[cfg(windows)]
pub(super) fn restore_default_audio_endpoints(render_id: Option<&str>, capture_id: Option<&str>) {
    use std::ffi::c_void;
    use windows_sys::core::GUID;
    use windows_sys::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };

    const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

    #[repr(C)]
    struct IPolicyConfigVtbl {
        query_interface: *const c_void,
        add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_mix_format: *const c_void,
        get_device_format: *const c_void,
        reset_device_format: *const c_void,
        set_device_format: *const c_void,
        get_processing_period: *const c_void,
        set_processing_period: *const c_void,
        get_share_mode: *const c_void,
        set_share_mode: *const c_void,
        get_property_value: *const c_void,
        set_property_value: *const c_void,
        set_default_endpoint: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> i32,
    }

    unsafe {
        let init_hr = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let mut pc: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_POLICY_CONFIG,
            std::ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IPOLICY_CONFIG,
            &mut pc,
        );
        if hr >= 0 && !pc.is_null() {
            let vtbl = *(pc as *const *const IPolicyConfigVtbl);
            for id_opt in [render_id, capture_id] {
                if let Some(id) = id_opt.filter(|s| !s.trim().is_empty()) {
                    let w = wide(id);
                    for role in [0u32, 1u32, 2u32] {
                        let _ = ((*vtbl).set_default_endpoint)(pc, w.as_ptr(), role);
                    }
                }
            }
            ((*vtbl).release)(pc);
        }
        if init_hr >= 0 {
            CoUninitialize();
        }
    }
}

#[cfg(windows)]
fn enumerate_class_driver_descriptions(subkey_path: &str) -> Vec<String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_SZ,
    };

    let wide_subkey = wide(subkey_path);
    let mut root: HKEY = null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            wide_subkey.as_ptr(),
            0,
            KEY_READ,
            &mut root,
        )
    };
    if status != ERROR_SUCCESS {
        return Vec::new();
    }

    let mut results = Vec::new();
    let mut index = 0u32;
    let desc_val = wide("DriverDesc");
    let friendly_val = wide("FriendlyName");

    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let enum_status = unsafe {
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
        };
        if enum_status != ERROR_SUCCESS {
            break;
        }
        index += 1;

        let child_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        // Class instance subkeys are 4-digit numbers like "0000", "0001".
        if child_name.len() != 4 || !child_name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }

        let wide_child = wide(&child_name);
        let mut child_key: HKEY = null_mut();
        if unsafe { RegOpenKeyExW(root, wide_child.as_ptr(), 0, KEY_READ, &mut child_key) }
            != ERROR_SUCCESS
        {
            continue;
        }

        for val_name in [&desc_val, &friendly_val] {
            let mut val_type = 0u32;
            let mut data = [0u16; 256];
            let mut byte_len = (data.len() * 2) as u32;
            let q = unsafe {
                RegQueryValueExW(
                    child_key,
                    val_name.as_ptr(),
                    null_mut(),
                    &mut val_type,
                    data.as_mut_ptr().cast(),
                    &mut byte_len,
                )
            };
            if q == ERROR_SUCCESS && val_type == REG_SZ && byte_len >= 2 {
                let u16_len = (byte_len as usize / 2).min(data.len());
                let trimmed = String::from_utf16_lossy(&data[..u16_len])
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                if !trimmed.is_empty() {
                    results.push(trimmed);
                    break;
                }
            }
        }
        unsafe { RegCloseKey(child_key) };
    }

    unsafe { RegCloseKey(root) };
    results
}

#[cfg(windows)]
pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
