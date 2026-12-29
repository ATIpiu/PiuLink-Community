//! Pure-Rust remote microphone output (WASAPI virtual audio + USB/IP UAC1)
//! and default recording-device routing (`RemoteMicrophoneOutput.cs` +
//! `UsbMicrophoneOutput.cs` + `SessionMicrophoneRoute.cs` + `SessionInputStatus.cs` parity).

use anyhow::{bail, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub const SAMPLE_RATE: u32 = 16_000;
pub const CHANNELS: u16 = 1;
pub const BITS_PER_SAMPLE: u16 = 16;
/// 20 ms at 16 kHz mono 16-bit PCM = 640 bytes.
pub const FRAME_BYTES: usize = (SAMPLE_RATE as usize / 50) * (BITS_PER_SAMPLE as usize / 8);

/// RAII lease guard ensuring only one active remote microphone stream at a time.
pub struct MicrophoneSlotGuard {
    active: Arc<AtomicBool>,
}

impl MicrophoneSlotGuard {
    pub fn try_acquire(active: &Arc<AtomicBool>) -> Option<Self> {
        if active
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            Some(Self {
                active: active.clone(),
            })
        } else {
            None
        }
    }
}

impl Drop for MicrophoneSlotGuard {
    fn drop(&mut self) {
        self.active.store(false, Ordering::SeqCst);
    }
}

/// Phase-continuous 16 kHz -> 48 kHz mono s16le linear upsampler for UAC1 USB/IP microphone.
pub fn upsample_16k_to_48k_mono(
    source: &[u8],
    destination: &mut [i16],
    previous: &mut Option<i16>,
) -> Result<()> {
    if source.is_empty() || (source.len() & 1) != 0 || destination.len() != (source.len() / 2) * 3 {
        bail!("Expected signed 16-bit mono PCM and three output samples per input.");
    }
    let mut index = 0usize;
    for chunk in source.chunks_exact(2) {
        let current = i16::from_le_bytes([chunk[0], chunk[1]]);
        let last = previous.unwrap_or(current);
        let a = i32::from(last);
        let b = i32::from(current);
        destination[index] = ((2 * a + b) / 3) as i16;
        destination[index + 1] = ((a + 2 * b) / 3) as i16;
        destination[index + 2] = current;
        index += 3;
        *previous = Some(current);
    }
    Ok(())
}

pub(crate) fn is_vb_cable_16ch_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("16ch") || lower.contains("16 ch")
}

pub(crate) fn is_vb_cable_render_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("cable output") || lower.contains("cable out ") {
        return false;
    }
    lower.contains("cable input")
        || lower.contains("vb-audio virtual cable")
        || lower.contains("cable in ")
}

pub(crate) fn is_vb_cable_capture_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("cable input") || lower.contains("cable in ") {
        return false;
    }
    lower.contains("cable output")
        || lower.contains("vb-audio virtual cable")
        || lower.contains("cable out ")
}

pub(crate) fn is_steam_mic_name(name: &str) -> bool {
    name.to_ascii_lowercase()
        .contains("steam streaming microphone")
}

#[cfg(windows)]
mod win {
    use super::{
        is_steam_mic_name, is_vb_cable_16ch_name, is_vb_cable_capture_name,
        is_vb_cable_render_name, upsample_16k_to_48k_mono, BITS_PER_SAMPLE, CHANNELS, FRAME_BYTES,
        SAMPLE_RATE,
    };
    use anyhow::{anyhow, bail, Result};
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use windows::core::{Interface, GUID, HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, AudioSessionStateActive, ERole,
        IAudioClient, IAudioRenderClient, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
        WAVE_FORMAT_PCM,
    };
    use windows::Win32::System::Com::StructuredStorage::{
        PropVariantClear, PropVariantToStringAlloc, PROPVARIANT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
    };
    use windows_sys::Win32::Foundation::{FreeLibrary, LocalFree, ERROR_SUCCESS, HLOCAL};
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::{
        CreateWellKnownSid, EqualSid, GetAce, GetAclInformation, WinAuthenticatedUserSid,
        WinBuiltinAdministratorsSid, WinBuiltinUsersSid, WinLocalSystemSid, WinWorldSid,
        ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION,
        AclSizeInformation, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, FILE_ATTRIBUTE_REPARSE_POINT, INVALID_FILE_ATTRIBUTES,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    const POLICY_CONFIG_CLSID: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];
    const PIULINK_MIC_INSTANCE_ID: &str = r"ROOT\PIULINKVIRTUALMICROPHONE\0000";

    #[link(name = "cfgmgr32")]
    extern "system" {
        fn CM_Locate_DevNodeW(
            pdn_dev_inst: *mut u32,
            p_device_id: *const u16,
            ul_flags: u32,
        ) -> u32;
        fn CM_Get_Parent(pdn_dev_inst: *mut u32, dn_dev_inst: u32, ul_flags: u32) -> u32;
        fn CM_Get_Device_IDW(
            dn_dev_inst: u32,
            buffer: *mut u16,
            buffer_len: u32,
            ul_flags: u32,
        ) -> u32;
    }

    windows_core::imp::define_interface!(
        IPolicyConfig,
        PolicyVtbl,
        0xf8679f50_850a_41cf_9c72_430f290290c8
    );

    #[repr(C)]
    pub struct PolicyVtbl {
        base: windows_core::IUnknown_Vtbl,
        get_mix_format: usize,
        get_device_format: usize,
        reset_device_format: usize,
        set_device_format: usize,
        period_share_and_property_methods: [usize; 6],
        set_default: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
    }

    windows_core::imp::define_interface!(
        IAudioEndpointVolume,
        AudioEndpointVolumeVtbl,
        0x5cdf2c82_841e_4546_9722_0cf74078229a
    );

    #[repr(C)]
    pub struct AudioEndpointVolumeVtbl {
        base: windows_core::IUnknown_Vtbl,
        register_control_change_notify: usize,
        unregister_control_change_notify: usize,
        get_channel_count: usize,
        set_master_volume_level: usize,
        set_master_volume_level_scalar:
            unsafe extern "system" fn(*mut c_void, f32, *const GUID) -> HRESULT,
        get_master_volume_level: usize,
        get_master_volume_level_scalar:
            unsafe extern "system" fn(*mut c_void, *mut f32) -> HRESULT,
        set_channel_volume_level: usize,
        set_channel_volume_level_scalar: usize,
        get_channel_volume_level: usize,
        get_channel_volume_level_scalar: usize,
        set_mute: unsafe extern "system" fn(*mut c_void, i32, *const GUID) -> HRESULT,
        get_mute: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    }

    fn endpoint_set_mute(vol: &IAudioEndpointVolume, muted: bool) -> Result<()> {
        let hr = unsafe {
            (Interface::vtable(vol).set_mute)(
                Interface::as_raw(vol),
                i32::from(muted),
                std::ptr::null(),
            )
        };
        hr.ok().map_err(|e| anyhow!("SetMute({muted}) failed: {e}"))
    }

    fn endpoint_get_mute(vol: &IAudioEndpointVolume) -> Result<bool> {
        let mut muted: i32 = 0;
        let hr = unsafe {
            (Interface::vtable(vol).get_mute)(Interface::as_raw(vol), &mut muted)
        };
        hr.ok().map_err(|e| anyhow!("GetMute failed: {e}"))?;
        Ok(muted != 0)
    }

    fn endpoint_get_volume_scalar(vol: &IAudioEndpointVolume) -> Result<f32> {
        let mut level: f32 = 0.0;
        let hr = unsafe {
            (Interface::vtable(vol).get_master_volume_level_scalar)(
                Interface::as_raw(vol),
                &mut level,
            )
        };
        hr.ok()
            .map_err(|e| anyhow!("GetMasterVolumeLevelScalar failed: {e}"))?;
        Ok(level)
    }

    fn endpoint_set_volume_scalar(vol: &IAudioEndpointVolume, level: f32) -> Result<()> {
        let hr = unsafe {
            (Interface::vtable(vol).set_master_volume_level_scalar)(
                Interface::as_raw(vol),
                level,
                std::ptr::null(),
            )
        };
        hr.ok()
            .map_err(|e| anyhow!("SetMasterVolumeLevelScalar({level}) failed: {e}"))
    }

    /// Ensures a virtual microphone endpoint is unmuted and has audible volume (>= 0.05).
    /// Returns `Some(vol)` if we unmuted it so `Drop` can restore the original mute state.
    fn ensure_endpoint_unmuted_and_audible(
        dev: &IMMDevice,
        label: &str,
    ) -> Option<IAudioEndpointVolume> {
        let vol = match unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) } {
            Ok(v) => v,
            Err(err) => {
                eprintln!("[piulink-host] virtual mic {label} IAudioEndpointVolume activate failed: {err}");
                return None;
            }
        };
        let mut unmuted_by_us = false;
        match endpoint_get_mute(&vol) {
            Ok(true) => {
                if let Err(err) = endpoint_set_mute(&vol, false) {
                    eprintln!("[piulink-host] virtual mic {label} unmute failed: {err}");
                } else {
                    eprintln!("[piulink-host] virtual mic {label} endpoint was muted; unmuted for active session");
                    unmuted_by_us = true;
                }
            }
            Ok(false) => {}
            Err(err) => {
                eprintln!("[piulink-host] virtual mic {label} GetMute failed: {err}");
            }
        }
        match endpoint_get_volume_scalar(&vol) {
            Ok(level) if level < 0.05 => {
                if let Err(err) = endpoint_set_volume_scalar(&vol, 1.0) {
                    eprintln!("[piulink-host] virtual mic {label} volume boost failed: {err}");
                } else {
                    eprintln!(
                        "[piulink-host] virtual mic {label} endpoint volume was {:.2}; raised to 1.00",
                        level
                    );
                }
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("[piulink-host] virtual mic {label} GetMasterVolumeLevelScalar failed: {err}");
            }
        }
        if unmuted_by_us {
            Some(vol)
        } else {
            None
        }
    }

    struct ComInit(bool);
    impl ComInit {
        fn enter() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComInit {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn take_pwstr(ptr: PWSTR) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let s = unsafe { ptr.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(ptr.as_ptr().cast())) };
        s
    }

    fn device_id(dev: &IMMDevice) -> Result<String> {
        let ptr = unsafe { dev.GetId()? };
        Ok(take_pwstr(ptr))
    }

    fn device_friendly_name(dev: &IMMDevice) -> String {
        struct PropVariantGuard(PROPVARIANT);
        impl Drop for PropVariantGuard {
            fn drop(&mut self) {
                unsafe {
                    let _ = PropVariantClear(&mut self.0);
                }
            }
        }
        let Ok(store) = (unsafe { dev.OpenPropertyStore(STGM_READ) }) else {
            return String::new();
        };
        let Ok(raw_prop) = (unsafe { store.GetValue(&PKEY_Device_FriendlyName) }) else {
            return String::new();
        };
        let prop = PropVariantGuard(raw_prop);
        let Ok(pwstr) = (unsafe { PropVariantToStringAlloc(&prop.0) }) else {
            return String::new();
        };
        take_pwstr(pwstr)
    }

    /// Checks whether a WASAPI endpoint's parent PnP devnode is `ROOT\PIULINKVIRTUALMICROPHONE\0000`.
    /// This prevents colliding with a PiuLink virtual speaker render endpoint.
    pub(super) fn owns_piulink_mic_endpoint(endpoint_id: &str) -> bool {
        let swd = wide_nul(&format!(r"SWD\MMDEVAPI\{endpoint_id}"));
        let mut node: u32 = 0;
        if unsafe { CM_Locate_DevNodeW(&mut node, swd.as_ptr(), 0) } != 0 {
            return false;
        }
        let mut parent: u32 = 0;
        if unsafe { CM_Get_Parent(&mut parent, node, 0) } != 0 {
            return false;
        }
        let mut buf = [0u16; 256];
        if unsafe { CM_Get_Device_IDW(parent, buf.as_mut_ptr(), buf.len() as u32, 0) } != 0 {
            return false;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let parent_id = String::from_utf16_lossy(&buf[..len]);
        parent_id.eq_ignore_ascii_case(PIULINK_MIC_INSTANCE_ID)
    }

    struct MatchedEndpoints {
        render: IMMDevice,
        capture: IMMDevice,
        capture_id: String,
        recording_device_name: String,
    }

    fn find_virtual_mic_endpoints(enumerator: &IMMDeviceEnumerator) -> Result<MatchedEndpoints> {
        let mut owned_renders: Vec<IMMDevice> = Vec::new();
        let mut owned_captures: Vec<(IMMDevice, String, String)> = Vec::new();
        let mut vb_renders: Vec<(IMMDevice, bool)> = Vec::new();
        let mut vb_captures: Vec<(IMMDevice, String, String, bool)> = Vec::new();
        let mut steam_render: Option<IMMDevice> = None;
        let mut steam_capture: Option<(IMMDevice, String, String)> = None;

        let renders = unsafe { enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
        let render_count = unsafe { renders.GetCount()? };
        for i in 0..render_count {
            let Ok(dev) = (unsafe { renders.Item(i) }) else {
                continue;
            };
            let Ok(id) = device_id(&dev) else { continue };
            let name = device_friendly_name(&dev);
            if owns_piulink_mic_endpoint(&id) {
                owned_renders.push(dev);
            } else if is_vb_cable_render_name(&name) {
                let lower = name.to_ascii_lowercase();
                let is_16ch = is_vb_cable_16ch_name(&name);
                if lower.contains("cable input") && !is_16ch {
                    vb_renders.insert(0, (dev, is_16ch));
                } else if !is_16ch {
                    let pos = vb_renders
                        .iter()
                        .position(|(_, ch16)| *ch16)
                        .unwrap_or(vb_renders.len());
                    vb_renders.insert(pos, (dev, is_16ch));
                } else {
                    // Always keep 16-channel endpoints last; 2-ch CABLE Input is far more reliable for 16kHz mono PCM.
                    vb_renders.push((dev, is_16ch));
                }
            } else if is_steam_mic_name(&name) && steam_render.is_none() {
                steam_render = Some(dev);
            }
        }

        let captures = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)? };
        let capture_count = unsafe { captures.GetCount()? };
        for i in 0..capture_count {
            let Ok(dev) = (unsafe { captures.Item(i) }) else {
                continue;
            };
            let Ok(id) = device_id(&dev) else { continue };
            let name = device_friendly_name(&dev);
            if owns_piulink_mic_endpoint(&id) {
                owned_captures.push((dev, id, name));
            } else if is_vb_cable_capture_name(&name) {
                let lower = name.to_ascii_lowercase();
                let is_16ch = is_vb_cable_16ch_name(&name);
                if lower.contains("cable output") && !is_16ch {
                    vb_captures.insert(0, (dev, id, name, is_16ch));
                } else if !is_16ch {
                    let pos = vb_captures
                        .iter()
                        .position(|(_, _, _, ch16)| *ch16)
                        .unwrap_or(vb_captures.len());
                    vb_captures.insert(pos, (dev, id, name, is_16ch));
                } else {
                    vb_captures.push((dev, id, name, is_16ch));
                }
            } else if is_steam_mic_name(&name) && steam_capture.is_none() {
                steam_capture = Some((dev, id, name));
            }
        }

        // 1. Prefer PiuLink's owned virtual microphone device (handle residual duplicates deterministically).
        if !owned_renders.is_empty() && !owned_captures.is_empty() {
            if owned_renders.len() > 1 || owned_captures.len() > 1 {
                eprintln!(
                    "[piulink-host] warning: detected multiple PiuLink virtual microphone endpoints (renders={}, captures={}); selecting preferred owned endpoint",
                    owned_renders.len(),
                    owned_captures.len()
                );
            }
            let mut keyed_renders: Vec<(String, IMMDevice)> = owned_renders
                .into_iter()
                .map(|dev| {
                    let id = device_id(&dev).unwrap_or_default();
                    (id, dev)
                })
                .collect();
            keyed_renders.sort_by(|a, b| a.0.cmp(&b.0));
            owned_captures.sort_by(|a, b| a.1.cmp(&b.1));
            let (_, render) = keyed_renders.remove(0);
            let (capture, capture_id, recording_device_name) = owned_captures.remove(0);
            return Ok(MatchedEndpoints {
                render,
                capture,
                capture_id,
                recording_device_name,
            });
        }
        // 2. VB-Cable fallback: pair 2ch-with-2ch (or 16ch-with-16ch) so Pack45 16ch endpoints never mismatch.
        if let Some((render_idx, capture_idx)) = vb_renders.iter().enumerate().find_map(|(ri, (_, r16))| {
            vb_captures
                .iter()
                .enumerate()
                .find(|(_, (_, _, _, c16))| *c16 == *r16)
                .map(|(ci, _)| (ri, ci))
        }) {
            let (render, _) = vb_renders.remove(render_idx);
            let (capture, capture_id, recording_device_name, _) = vb_captures.remove(capture_idx);
            return Ok(MatchedEndpoints {
                render,
                capture,
                capture_id,
                recording_device_name,
            });
        }
        if let (Some((render, _)), Some((capture, capture_id, recording_device_name, _))) =
            (vb_renders.into_iter().next(), vb_captures.into_iter().next())
        {
            return Ok(MatchedEndpoints {
                render,
                capture,
                capture_id,
                recording_device_name,
            });
        }
        // 3. Steam Streaming Microphone fallback.
        if let (Some(render), Some((capture, capture_id, recording_device_name))) =
            (steam_render, steam_capture)
        {
            return Ok(MatchedEndpoints {
                render,
                capture,
                capture_id,
                recording_device_name,
            });
        }
        bail!("No supported virtual microphone pair (PiuLink, VB-Cable, or Steam Streaming Microphone).");
    }

    fn set_default_capture_endpoint(policy: &IPolicyConfig, id: &str, role: ERole) -> Result<()> {
        let wide = wide_nul(id);
        let hr = unsafe {
            (Interface::vtable(policy).set_default)(
                Interface::as_raw(policy),
                PCWSTR(wide.as_ptr()),
                role,
            )
        };
        hr.ok().map_err(|e| anyhow!("SetDefaultEndpoint failed: {e}"))
    }

    /// Returns the friendly recording-device name of the active WASAPI virtual microphone
    /// pair that PiuLink will use for `/v1/microphone` (PiuLinkMic, VB-Cable, or Steam).
    pub fn detected_wasapi_virtual_microphone_name() -> Option<String> {
        let _com = ComInit::enter();
        let enumerator = unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        }
        .ok()?;
        let matched = find_virtual_mic_endpoints(&enumerator).ok()?;
        Some(matched.recording_device_name)
    }

    pub fn has_wasapi_virtual_microphone() -> bool {
        detected_wasapi_virtual_microphone_name().is_some()
    }

    /// Checks whether any Windows application has an active capture audio session on
    /// the host's virtual microphone (`SessionInputStatus.MicrophoneInUse` parity).
    pub fn is_wasapi_virtual_microphone_in_use() -> bool {
        let _com = ComInit::enter();
        let Ok(enumerator) = (unsafe {
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        }) else {
            return false;
        };
        let Ok(matched) = find_virtual_mic_endpoints(&enumerator) else {
            return false;
        };
        let Ok(session_mgr) = (unsafe { matched.capture.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) }) else {
            return false;
        };
        let Ok(sessions) = (unsafe { session_mgr.GetSessionEnumerator() }) else {
            return false;
        };
        let Ok(count) = (unsafe { sessions.GetCount() }) else {
            return false;
        };
        for i in 0..count {
            if let Ok(session) = unsafe { sessions.GetSession(i) } {
                if unsafe { session.GetState() }.ok() == Some(AudioSessionStateActive) {
                    return true;
                }
            }
        }
        false
    }

    pub struct RemoteMicrophoneOutput {
        audio_client: IAudioClient,
        render_client: IAudioRenderClient,
        buffer_frames: u32,
        recording_device_name: String,
        capture_id: String,
        original_defaults: Vec<(ERole, String)>,
        unmuted_endpoints: Vec<IAudioEndpointVolume>,
        // Must be dropped LAST so COM interface pointers release before CoUninitialize().
        _com: ComInit,
    }

    impl RemoteMicrophoneOutput {
        pub fn open() -> Result<Self> {
            let com = ComInit::enter();
            let enumerator: IMMDeviceEnumerator =
                unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
            let matched = find_virtual_mic_endpoints(&enumerator)?;
            let render_name = device_friendly_name(&matched.render);
            eprintln!(
                "[piulink-host] opening virtual microphone pair: render={render_name:?}, capture={:?} (id={})",
                matched.recording_device_name, matched.capture_id
            );

            let mut unmuted_endpoints = Vec::new();
            if let Some(vol) = ensure_endpoint_unmuted_and_audible(&matched.render, "render") {
                unmuted_endpoints.push(vol);
            }
            if let Some(vol) = ensure_endpoint_unmuted_and_audible(&matched.capture, "capture") {
                unmuted_endpoints.push(vol);
            }

            let audio_client: IAudioClient = unsafe { matched.render.Activate(CLSCTX_ALL, None)? };
            let block_align = CHANNELS * (BITS_PER_SAMPLE / 8);
            let wave_format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: CHANNELS,
                nSamplesPerSec: SAMPLE_RATE,
                nAvgBytesPerSec: SAMPLE_RATE * u32::from(block_align),
                nBlockAlign: block_align,
                wBitsPerSample: BITS_PER_SAMPLE,
                cbSize: 0,
            };
            // 160 ms buffer matching RemoteMicrophoneOutput.cs
            let buffer_duration_hns: i64 = 160 * 10_000;
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            unsafe {
                audio_client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    flags,
                    buffer_duration_hns,
                    0,
                    &wave_format,
                    None,
                )?;
            }
            let buffer_frames = unsafe { audio_client.GetBufferSize()? };
            let render_client: IAudioRenderClient = unsafe { audio_client.GetService()? };
            unsafe { audio_client.Start()? };

            let mut original_defaults = Vec::new();
            match unsafe {
                CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG_CLSID, None, CLSCTX_ALL)
            } {
                Ok(policy) => {
                    for role in ROLES {
                        let old_id = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, role) }
                            .ok()
                            .and_then(|dev| device_id(&dev).ok());
                        if old_id.as_deref() != Some(matched.capture_id.as_str()) {
                            if let Some(prev) = old_id {
                                original_defaults.push((role, prev));
                            }
                            if let Err(err) =
                                set_default_capture_endpoint(&policy, &matched.capture_id, role)
                            {
                                eprintln!(
                                    "[piulink-host] set_default_capture_endpoint failed for role {role:?} (target={}): {err}",
                                    matched.capture_id
                                );
                            }
                        }
                    }
                }
                Err(err) => {
                    eprintln!(
                        "[piulink-host] IPolicyConfig unavailable; cannot switch default capture endpoint: {err}"
                    );
                }
            }

            if !original_defaults.is_empty() {
                save_mic_restore_journal(&matched.capture_id, &original_defaults);
            }

            Ok(Self {
                audio_client,
                render_client,
                buffer_frames,
                recording_device_name: matched.recording_device_name,
                capture_id: matched.capture_id,
                original_defaults,
                unmuted_endpoints,
                _com: com,
            })
        }

        pub fn recording_device_name(&self) -> &str {
            &self.recording_device_name
        }

        pub fn write_frame(&self, frame: &[u8]) -> Result<()> {
            if frame.len() != FRAME_BYTES {
                bail!("Invalid PCM frame size: {}", frame.len());
            }
            let frame_count = (FRAME_BYTES / 2) as u32;
            let padding = unsafe { self.audio_client.GetCurrentPadding()? };
            let available = self.buffer_frames.saturating_sub(padding);
            if available < frame_count {
                // Drop stale speech after a network stall instead of blocking or replaying late.
                return Ok(());
            }
            let ptr = unsafe { self.render_client.GetBuffer(frame_count)? };
            unsafe {
                std::ptr::copy_nonoverlapping(frame.as_ptr(), ptr, FRAME_BYTES);
                self.render_client.ReleaseBuffer(frame_count, 0)?;
            }
            Ok(())
        }
    }

    impl Drop for RemoteMicrophoneOutput {
        fn drop(&mut self) {
            unsafe {
                let _ = self.audio_client.Stop();
            }
            for vol in &self.unmuted_endpoints {
                if let Err(err) = endpoint_set_mute(vol, true) {
                    eprintln!("[piulink-host] failed to restore virtual mic mute state: {err}");
                }
            }
            if !self.original_defaults.is_empty() {
                restore_capture_defaults(&self.capture_id, &self.original_defaults);
                clear_mic_restore_journal();
            }
        }
    }

    fn mic_restore_journal_path() -> Option<std::path::PathBuf> {
        let base = std::env::var_os("ProgramData")
            .or_else(|| std::env::var_os("LOCALAPPDATA"))?;
        Some(std::path::PathBuf::from(base).join("PiuLink").join("mic-restore.json"))
    }

    fn role_to_u32(role: ERole) -> u32 {
        role.0 as u32
    }

    fn role_from_u32(val: u32) -> ERole {
        ERole(val as i32)
    }

    fn save_mic_restore_journal(capture_id: &str, original_defaults: &[(ERole, String)]) {
        let Some(path) = mic_restore_journal_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let entries: Vec<(u32, &str)> = original_defaults
            .iter()
            .map(|(role, id)| (role_to_u32(*role), id.as_str()))
            .collect();
        if let Ok(json) = serde_json::to_vec(&serde_json::json!({
            "captureId": capture_id,
            "roles": entries,
        })) {
            let _ = std::fs::write(&path, json);
        }
    }

    fn clear_mic_restore_journal() {
        if let Some(path) = mic_restore_journal_path() {
            let _ = std::fs::remove_file(path);
        }
    }

    fn find_fallback_capture_id(enumerator: &IMMDeviceEnumerator, exclude_id: &str) -> Option<String> {
        let collection = unsafe { enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) }.ok()?;
        let count = unsafe { collection.GetCount() }.ok()?;
        for idx in 0..count {
            let Ok(dev) = (unsafe { collection.Item(idx) }) else {
                continue;
            };
            let Ok(id) = device_id(&dev) else {
                continue;
            };
            if id != exclude_id {
                return Some(id);
            }
        }
        None
    }

    fn restore_capture_defaults(capture_id: &str, original_defaults: &[(ERole, String)]) {
        let Ok(enumerator) =
            (unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) })
        else {
            return;
        };
        let Ok(policy) =
            (unsafe { CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG_CLSID, None, CLSCTX_ALL) })
        else {
            return;
        };
        let mut fallback_id: Option<String> = None;
        for (role, old_id) in original_defaults {
            let current_is_ours = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, *role) }
                .ok()
                .and_then(|d| device_id(&d).ok())
                .is_some_and(|id| id == capture_id);
            if !current_is_ours {
                continue;
            }
            let wide_old = wide_nul(old_id);
            let old_active = unsafe { enumerator.GetDevice(PCWSTR(wide_old.as_ptr())) }
                .ok()
                .and_then(|dev| unsafe { dev.GetState() }.ok())
                == Some(DEVICE_STATE_ACTIVE);
            let target_id = if old_active {
                old_id.as_str()
            } else {
                if fallback_id.is_none() {
                    fallback_id = find_fallback_capture_id(&enumerator, capture_id);
                }
                match fallback_id.as_deref() {
                    Some(fb) => {
                        eprintln!(
                            "[piulink-host] original mic offline for role {role:?}; falling back to active capture endpoint"
                        );
                        fb
                    }
                    None => continue,
                }
            };
            if let Err(err) = set_default_capture_endpoint(&policy, target_id, *role) {
                eprintln!(
                    "[piulink-host] failed to restore default capture endpoint for role {role:?}: {err}"
                );
            }
        }
    }

    /// Recovers default Windows capture endpoints from a prior crash/hard-exit journal.
    pub fn recover_pending_default_capture_endpoints() {
        let Some(path) = mic_restore_journal_path() else {
            return;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            clear_mic_restore_journal();
            return;
        };
        let Some(capture_id) = value.get("captureId").and_then(|v| v.as_str()) else {
            clear_mic_restore_journal();
            return;
        };
        let mut original_defaults = Vec::new();
        if let Some(arr) = value.get("roles").and_then(|v| v.as_array()) {
            for item in arr {
                if let (Some(role_u32), Some(id)) = (
                    item.get(0).and_then(|v| v.as_u64()),
                    item.get(1).and_then(|v| v.as_str()),
                ) {
                    original_defaults.push((role_from_u32(role_u32 as u32), id.to_owned()));
                }
            }
        }
        if !original_defaults.is_empty() {
            let _com = ComInit::enter();
            restore_capture_defaults(capture_id, &original_defaults);
        }
        clear_mic_restore_journal();
    }

    // --- USB/IP UAC1 Microphone (`piulink_usb_devices.dll`) ---

    const EXPECTED_USB_ABI_VERSION: u32 = 1;
    type AbiVersionFn = unsafe extern "C" fn() -> u32;
    type ProbeFn = unsafe extern "C" fn() -> u32;
    type OpenFn = unsafe extern "C" fn(u32, u32) -> *mut c_void;
    type QueryFn = unsafe extern "C" fn(*mut c_void) -> i32;
    type WritePcmFn = unsafe extern "C" fn(*mut c_void, *const i16, u32) -> i32;
    type CloseFn = unsafe extern "C" fn(*mut c_void);

    #[derive(Clone, Copy)]
    struct UsbMicApi {
        probe: ProbeFn,
        open: OpenFn,
        alive: QueryFn,
        requested: QueryFn,
        pcm: WritePcmFn,
        close: CloseFn,
    }

    // Function pointers loaded from a permanently loaded DLL are thread-safe.
    unsafe impl Send for UsbMicApi {}
    unsafe impl Sync for UsbMicApi {}

    fn usb_dll_candidates() -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                paths.push(parent.join("engine").join("piulink_usb_devices.dll"));
                paths.push(parent.join("piulink_usb_devices.dll"));
            }
        }
        paths
    }

    fn is_reparse_path(path: &Path) -> bool {
        let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let attrs = unsafe { GetFileAttributesW(w.as_ptr()) };
        attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }

    fn has_non_reparse_ancestors(path: &Path) -> bool {
        for ancestor in path.ancestors() {
            if ancestor.parent().is_none() {
                break;
            }
            if is_reparse_path(ancestor) {
                return false;
            }
        }
        true
    }

    fn path_writable_by_untrusted_principal(path: &Path) -> bool {
        const WRITE_MASK: u32 = 0x4000_0000 // GENERIC_WRITE
            | 0x1000_0000 // GENERIC_ALL
            | 0x0008_0000 // WRITE_OWNER
            | 0x0004_0000 // WRITE_DAC
            | 0x0001_0000 // DELETE
            | 0x0000_0040 // FILE_DELETE_CHILD
            | 0x0000_0002 // FILE_WRITE_DATA / FILE_ADD_FILE
            | 0x0000_0004 // FILE_APPEND_DATA / FILE_ADD_SUBDIRECTORY
            | 0x0000_0100; // FILE_WRITE_ATTRIBUTES
        const READ_EXEC_MASK: u32 =
            0x8000_0000 | 0x2000_0000 | 0x1000_0000 | 0x0000_0001 | 0x0000_0020;
        const INHERIT_ONLY_ACE: u8 = 0x08;

        let w: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut owner: PSID = std::ptr::null_mut();
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let status = unsafe {
            GetNamedSecurityInfoW(
                w.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if status != ERROR_SUCCESS {
            return true;
        }
        struct SdGuard(PSECURITY_DESCRIPTOR);
        impl Drop for SdGuard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { LocalFree(self.0 as HLOCAL) };
                }
            }
        }
        let _sd_guard = SdGuard(sd);
        if dacl.is_null() || owner.is_null() {
            return true;
        }
        let make_well_known_sid = |well_known| -> Option<Vec<u8>> {
            let mut size = 68u32;
            let mut buf = vec![0u8; size as usize];
            if unsafe {
                CreateWellKnownSid(well_known, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
            } != 0
            {
                Some(buf)
            } else {
                None
            }
        };
        let world_sid = make_well_known_sid(WinWorldSid);
        let mut untrusted_sids: Vec<Vec<u8>> = Vec::new();
        if let Some(s) = world_sid.clone() {
            untrusted_sids.push(s);
        }
        for well_known in [WinBuiltinUsersSid, WinAuthenticatedUserSid] {
            if let Some(s) = make_well_known_sid(well_known) {
                untrusted_sids.push(s);
            }
        }
        if untrusted_sids.is_empty() {
            return true;
        }
        let trusted_sids: Vec<Vec<u8>> = [WinLocalSystemSid, WinBuiltinAdministratorsSid]
            .into_iter()
            .filter_map(make_well_known_sid)
            .collect();
        // NT SERVICE\TrustedInstaller: S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464
        #[repr(C)]
        struct Sid6 {
            revision: u8,
            sub_authority_count: u8,
            identifier_authority: [u8; 6],
            sub_authority: [u32; 6],
        }
        const TRUSTED_INSTALLER_SID: Sid6 = Sid6 {
            revision: 1,
            sub_authority_count: 6,
            identifier_authority: [0, 0, 0, 0, 0, 5],
            sub_authority: [
                80,
                956_008_885,
                3_418_522_649,
                1_831_038_044,
                1_853_292_631,
                2_271_478_464,
            ],
        };
        let owner_trusted = trusted_sids
            .iter()
            .any(|t| unsafe { EqualSid(owner, t.as_ptr().cast_mut().cast()) } != 0)
            || unsafe {
                EqualSid(
                    owner,
                    (&TRUSTED_INSTALLER_SID as *const Sid6).cast_mut().cast(),
                )
            } != 0;
        if !owner_trusted {
            return true;
        }

        let mut info = ACL_SIZE_INFORMATION::default();
        if unsafe {
            GetAclInformation(
                dacl.cast(),
                (&mut info as *mut ACL_SIZE_INFORMATION).cast(),
                std::mem::size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            )
        } == 0
        {
            return true;
        }
        let mut denied_masks = vec![0u32; untrusted_sids.len()];
        for idx in 0..info.AceCount {
            let mut ace_ptr: *mut c_void = std::ptr::null_mut();
            if unsafe { GetAce(dacl.cast(), idx, &mut ace_ptr) } == 0 || ace_ptr.is_null() {
                continue;
            }
            let header = unsafe { &*ace_ptr.cast::<ACE_HEADER>() };
            if (header.AceFlags & INHERIT_ONLY_ACE) != 0 {
                continue;
            }
            if header.AceType == 0 {
                let ace = unsafe { &*ace_ptr.cast::<ACCESS_ALLOWED_ACE>() };
                if (ace.Mask & WRITE_MASK) == 0 {
                    continue;
                }
                let sid_ptr = (&ace.SidStart as *const u32) as PSID;
                let sid_is_trusted = trusted_sids
                    .iter()
                    .any(|t| unsafe { EqualSid(sid_ptr, t.as_ptr().cast_mut().cast()) } != 0)
                    || unsafe {
                        EqualSid(
                            sid_ptr,
                            (&TRUSTED_INSTALLER_SID as *const Sid6).cast_mut().cast(),
                        )
                    } != 0;
                if !sid_is_trusted {
                    let matched_denied = untrusted_sids
                        .iter()
                        .enumerate()
                        .find(|(_, u)| {
                            unsafe { EqualSid(sid_ptr, u.as_ptr().cast_mut().cast()) != 0 }
                        })
                        .map(|(i, _)| denied_masks[i])
                        .unwrap_or(0);
                    if (ace.Mask & !matched_denied & WRITE_MASK) != 0 {
                        return true;
                    }
                }
            } else if header.AceType == 1 {
                let ace = unsafe { &*ace_ptr.cast::<ACCESS_DENIED_ACE>() };
                let sid_ptr = (&ace.SidStart as *const u32) as PSID;
                if (ace.Mask & READ_EXEC_MASK) != 0
                    && trusted_sids
                        .iter()
                        .any(|t| unsafe { EqualSid(sid_ptr, t.as_ptr().cast_mut().cast()) } != 0)
                {
                    return true;
                }
                for (i, u) in untrusted_sids.iter().enumerate() {
                    if unsafe { EqualSid(sid_ptr, u.as_ptr().cast_mut().cast()) } != 0 {
                        denied_masks[i] |= ace.Mask;
                    }
                }
            }
        }
        false
    }

    fn verify_usb_dll_authenticode(dll: &Path) -> bool {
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

        let wide_path = wide_nul(&dll.to_string_lossy());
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
        struct TrustCloseGuard<'a> {
            action: &'a mut windows_sys::core::GUID,
            data: &'a mut WINTRUST_DATA,
        }
        impl Drop for TrustCloseGuard<'_> {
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
        let _close = TrustCloseGuard {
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
        subject.contains("ATIPiu") || subject.contains("PiuLink") || subject.contains("SignPath") || subject.contains("Microsoft")
    }

    pub(crate) fn is_trusted_usb_dll(dll: &Path) -> bool {
        let Some(parent) = dll.parent() else {
            return false;
        };
        if !dll.is_file() || !parent.is_dir() {
            return false;
        }
        if !has_non_reparse_ancestors(dll) {
            eprintln!(
                "[piulink-host] rejected usb dll {}: path contains a reparse point or symlink",
                dll.display()
            );
            return false;
        }
        if path_writable_by_untrusted_principal(dll) {
            eprintln!(
                "[piulink-host] rejected usb dll {}: file is writable by untrusted principal or has deny ACE",
                dll.display()
            );
            return false;
        }
        if path_writable_by_untrusted_principal(parent) {
            eprintln!(
                "[piulink-host] rejected usb dll {}: parent directory is writable by untrusted principal, untrusted owner, or has deny ACE",
                dll.display()
            );
            return false;
        }
        #[cfg(all(not(debug_assertions), not(test)))]
        {
            let exe_signed = std::env::current_exe()
                .ok()
                .is_some_and(|exe| verify_usb_dll_authenticode(&exe));
            if exe_signed && !verify_usb_dll_authenticode(dll) {
                eprintln!(
                    "[piulink-host] rejected usb dll {}: untrusted or missing Authenticode signature (host executable is signed)",
                    dll.display()
                );
                return false;
            }
        }
        #[cfg(any(debug_assertions, test))]
        let _ = verify_usb_dll_authenticode;
        true
    }

    fn load_usb_api() -> Option<UsbMicApi> {
        static CACHE: Mutex<Option<UsbMicApi>> = Mutex::new(None);
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(api) = *guard {
            return Some(api);
        }
        for candidate in usb_dll_candidates() {
            if !is_trusted_usb_dll(&candidate) {
                continue;
            }
            let wide = wide_nul(&candidate.to_string_lossy());
            let module = unsafe {
                LoadLibraryExW(
                    wide.as_ptr(),
                    std::ptr::null_mut(),
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            };
            if module.is_null() {
                continue;
            }
            unsafe {
                let Some(abi_sym) =
                    GetProcAddress(module, b"piulink_usb_abi_version\0".as_ptr())
                else {
                    eprintln!(
                        "[piulink-host] rejected usb dll {}: missing required piulink_usb_abi_version symbol",
                        candidate.display()
                    );
                    FreeLibrary(module);
                    continue;
                };
                let abi_version: AbiVersionFn = std::mem::transmute(abi_sym);
                let actual = abi_version();
                if actual != EXPECTED_USB_ABI_VERSION {
                    eprintln!(
                        "[piulink-host] rejected usb dll {}: ABI version mismatch (got {}, expected {})",
                        candidate.display(),
                        actual,
                        EXPECTED_USB_ABI_VERSION
                    );
                    FreeLibrary(module);
                    continue;
                }
                let (Some(probe), Some(open), Some(alive), Some(requested), Some(pcm), Some(close)) = (
                    GetProcAddress(module, b"piulink_usb_probe\0".as_ptr()),
                    GetProcAddress(module, b"piulink_usb_open\0".as_ptr()),
                    GetProcAddress(module, b"piulink_usb_alive\0".as_ptr()),
                    GetProcAddress(module, b"piulink_usb_pcm_requested\0".as_ptr()),
                    GetProcAddress(module, b"piulink_usb_pcm\0".as_ptr()),
                    GetProcAddress(module, b"piulink_usb_close\0".as_ptr()),
                ) else {
                    eprintln!(
                        "[piulink-host] rejected usb dll {}: missing required piulink_usb_* export symbols",
                        candidate.display()
                    );
                    FreeLibrary(module);
                    continue;
                };
                let api = UsbMicApi {
                    probe: std::mem::transmute(probe),
                    open: std::mem::transmute(open),
                    alive: std::mem::transmute(alive),
                    requested: std::mem::transmute(requested),
                    pcm: std::mem::transmute(pcm),
                    close: std::mem::transmute(close),
                };
                *guard = Some(api);
                return Some(api);
            }
        }
        None
    }

    pub fn usb_microphone_available() -> bool {
        load_usb_api().is_some_and(|api| unsafe { (api.probe)() & 1 != 0 })
    }

    struct RawUsbHandle(*mut c_void);
    unsafe impl Send for RawUsbHandle {}

    pub struct UsbMicrophoneOutput {
        api: UsbMicApi,
        handle: Arc<Mutex<Option<RawUsbHandle>>>,
        previous: Option<i16>,
        samples_48k: Vec<i16>,
    }

    impl UsbMicrophoneOutput {
        pub fn open() -> Result<Self> {
            let Some(api) = load_usb_api() else {
                bail!("USB/IP microphone runtime (piulink_usb_devices.dll) is unavailable.");
            };
            if unsafe { (api.probe)() & 1 } == 0 {
                bail!("USB/IP microphone transport is unavailable.");
            }
            let handle = unsafe { (api.open)(1, 0) };
            if handle.is_null() {
                bail!("USB/IP microphone could not attach.");
            }

            Ok(Self {
                api,
                handle: Arc::new(Mutex::new(Some(RawUsbHandle(handle)))),
                previous: None,
                samples_48k: vec![0i16; (FRAME_BYTES / 2) * 3],
            })
        }

        pub fn recording_device_name(&self) -> &str {
            "PiuLink USB Microphone"
        }

        pub fn in_use_probe(&self) -> Arc<dyn Fn() -> bool + Send + Sync> {
            let api = self.api;
            let handle = self.handle.clone();
            Arc::new(move || {
                let guard = handle.lock().unwrap_or_else(|e| e.into_inner());
                let Some(raw) = guard.as_ref() else {
                    return false;
                };
                unsafe { (api.alive)(raw.0) == 1 && (api.requested)(raw.0) == 1 }
            })
        }

        pub fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
            if frame.len() != FRAME_BYTES {
                bail!("Invalid PCM frame size: {}", frame.len());
            }
            upsample_16k_to_48k_mono(frame, &mut self.samples_48k, &mut self.previous)?;
            let guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
            let Some(raw) = guard.as_ref() else {
                bail!("USB/IP microphone is closed.");
            };
            let ok = unsafe {
                (self.api.pcm)(
                    raw.0,
                    self.samples_48k.as_ptr(),
                    self.samples_48k.len() as u32,
                )
            };
            if ok != 1 {
                bail!("USB/IP microphone stopped accepting audio.");
            }
            Ok(())
        }
    }

    impl Drop for UsbMicrophoneOutput {
        fn drop(&mut self) {
            let mut guard = self.handle.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(raw) = guard.take() {
                unsafe { (self.api.close)(raw.0) };
            }
        }
    }

    pub enum MicrophoneOutput {
        Wasapi(RemoteMicrophoneOutput),
        UsbIp(UsbMicrophoneOutput),
    }

    impl MicrophoneOutput {
        pub fn open(requested_backend: Option<&str>) -> Result<Self> {
            match requested_backend {
                Some("usbip") => Ok(Self::UsbIp(UsbMicrophoneOutput::open()?)),
                Some("wasapi") => Ok(Self::Wasapi(RemoteMicrophoneOutput::open()?)),
                None => match RemoteMicrophoneOutput::open() {
                    Ok(out) => Ok(Self::Wasapi(out)),
                    Err(wasapi_err) => {
                        if usb_microphone_available() {
                            Ok(Self::UsbIp(UsbMicrophoneOutput::open()?))
                        } else {
                            Err(wasapi_err)
                        }
                    }
                },
                Some(other) => bail!("Unsupported microphone backend: {other}"),
            }
        }

        pub fn backend(&self) -> &'static str {
            match self {
                Self::Wasapi(_) => "wasapi",
                Self::UsbIp(_) => "usbip",
            }
        }

        pub fn recording_device_name(&self) -> &str {
            match self {
                Self::Wasapi(out) => out.recording_device_name(),
                Self::UsbIp(out) => out.recording_device_name(),
            }
        }

        pub fn write_frame(&mut self, frame: &[u8]) -> Result<()> {
            match self {
                Self::Wasapi(out) => out.write_frame(frame),
                Self::UsbIp(out) => out.write_frame(frame),
            }
        }

        pub fn usb_in_use_probe(&self) -> Option<Arc<dyn Fn() -> bool + Send + Sync>> {
            match self {
                Self::Wasapi(_) => None,
                Self::UsbIp(out) => Some(out.in_use_probe()),
            }
        }
    }

    pub fn available_microphone_backends() -> Vec<String> {
        let mut backends = Vec::with_capacity(2);
        if has_wasapi_virtual_microphone() {
            backends.push("wasapi".to_string());
        }
        if usb_microphone_available() {
            backends.push("usbip".to_string());
        }
        backends
    }
}

#[cfg(not(windows))]
mod non_win {
    use anyhow::{bail, Result};
    use std::sync::Arc;

    pub struct RemoteMicrophoneOutput;

    impl RemoteMicrophoneOutput {
        pub fn open() -> Result<Self> {
            bail!("Virtual microphone is only supported on Windows.");
        }

        pub fn recording_device_name(&self) -> &str {
            ""
        }

        pub fn write_frame(&self, _frame: &[u8]) -> Result<()> {
            bail!("Virtual microphone is only supported on Windows.");
        }
    }

    pub struct MicrophoneOutput;

    impl MicrophoneOutput {
        pub fn open(_requested_backend: Option<&str>) -> Result<Self> {
            bail!("Virtual microphone is only supported on Windows.");
        }

        pub fn backend(&self) -> &'static str {
            ""
        }

        pub fn recording_device_name(&self) -> &str {
            ""
        }

        pub fn write_frame(&mut self, _frame: &[u8]) -> Result<()> {
            bail!("Virtual microphone is only supported on Windows.");
        }

        pub fn usb_in_use_probe(&self) -> Option<Arc<dyn Fn() -> bool + Send + Sync>> {
            None
        }
    }

    pub fn detected_wasapi_virtual_microphone_name() -> Option<String> {
        None
    }

    pub fn has_wasapi_virtual_microphone() -> bool {
        false
    }

    pub fn is_wasapi_virtual_microphone_in_use() -> bool {
        false
    }

    pub fn usb_microphone_available() -> bool {
        false
    }

    pub fn available_microphone_backends() -> Vec<String> {
        Vec::new()
    }
}

#[cfg(windows)]
pub use win::{
    available_microphone_backends, detected_wasapi_virtual_microphone_name,
    has_wasapi_virtual_microphone, is_wasapi_virtual_microphone_in_use,
    recover_pending_default_capture_endpoints, usb_microphone_available, MicrophoneOutput,
    RemoteMicrophoneOutput,
};
#[cfg(not(windows))]
pub fn recover_pending_default_capture_endpoints() {}
#[cfg(not(windows))]
pub use non_win::{
    available_microphone_backends, detected_wasapi_virtual_microphone_name,
    has_wasapi_virtual_microphone, is_wasapi_virtual_microphone_in_use, usb_microphone_available,
    MicrophoneOutput, RemoteMicrophoneOutput,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsample_16k_to_48k_preserves_phase_across_frames() {
        let frame1: Vec<u8> = [0i16, 300, 600]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let frame2: Vec<u8> = [900i16, 600, 300]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let mut out1 = [0i16; 9];
        let mut out2 = [0i16; 9];
        let mut prev = None;
        upsample_16k_to_48k_mono(&frame1, &mut out1, &mut prev).unwrap();
        assert_eq!(out1, [0, 0, 0, 100, 200, 300, 400, 500, 600]);
        assert_eq!(prev, Some(600));
        upsample_16k_to_48k_mono(&frame2, &mut out2, &mut prev).unwrap();
        assert_eq!(out2, [700, 800, 900, 800, 700, 600, 500, 400, 300]);
        assert_eq!(prev, Some(300));
    }

    #[test]
    fn endpoint_name_classifiers_avoid_speaker_collisions() {
        assert!(is_vb_cable_render_name("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(is_vb_cable_render_name("CABLE In 16ch (VB-Audio Virtual Cable)"));
        assert!(is_vb_cable_render_name("扬声器 (VB-Audio Virtual Cable)"));
        assert!(!is_vb_cable_render_name("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(!is_vb_cable_render_name("CABLE Out 16ch (VB-Audio Virtual Cable)"));
        assert!(is_vb_cable_capture_name("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(is_vb_cable_capture_name("CABLE Out 16ch (VB-Audio Virtual Cable)"));
        assert!(!is_vb_cable_capture_name("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(!is_vb_cable_capture_name("CABLE In 16ch (VB-Audio Virtual Cable)"));
        assert!(is_vb_cable_16ch_name("CABLE In 16ch (VB-Audio Virtual Cable)"));
        assert!(is_vb_cable_16ch_name("CABLE Out 16ch (VB-Audio Virtual Cable)"));
        assert!(!is_vb_cable_16ch_name("CABLE Input (VB-Audio Virtual Cable)"));
        assert!(!is_vb_cable_16ch_name("CABLE Output (VB-Audio Virtual Cable)"));
        assert!(is_steam_mic_name("麦克风 (Steam Streaming Microphone)"));
        assert!(is_steam_mic_name("扬声器 (Steam Streaming Microphone)"));
        assert!(!is_steam_mic_name("扬声器 (Steam Streaming Speakers)"));
    }

    #[test]
    #[ignore]
    #[cfg(windows)]
    fn live_wasapi_virtual_microphone_open_and_write_smoke() {
        assert!(
            has_wasapi_virtual_microphone(),
            "expected a WASAPI virtual microphone on this Windows machine"
        );
        let backends = available_microphone_backends();
        eprintln!("[live-test] available backends: {:?}", backends);
        let mut out = MicrophoneOutput::open(Some("wasapi"))
            .expect("MicrophoneOutput::open(wasapi) should succeed");
        eprintln!(
            "[live-test] opened backend={} recording_device={}",
            out.backend(),
            out.recording_device_name()
        );
        let frame = [0u8; FRAME_BYTES];
        for _ in 0..10 {
            out.write_frame(&frame).expect("write_frame should succeed");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        eprintln!("[live-test] wrote 10 PCM frames cleanly");
    }

    #[cfg(windows)]
    #[test]
    fn trusted_usb_dll_rejects_nonexistent_and_user_temp_dirs() {
        let dir = std::env::temp_dir().join(format!("piulink-usb-mic-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_dll = dir.join("piulink_usb_devices.dll");
        assert!(!win::is_trusted_usb_dll(&fake_dll));
        std::fs::write(&fake_dll, b"MZfake").unwrap();
        assert!(!win::is_trusted_usb_dll(&fake_dll));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
