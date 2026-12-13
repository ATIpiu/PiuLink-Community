//! Pure-Rust remote microphone WASAPI output and default recording-device routing
//! (`RemoteMicrophoneOutput.cs` + `SessionMicrophoneRoute.cs` parity).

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

#[cfg(windows)]
mod win {
    use super::{BITS_PER_SAMPLE, CHANNELS, FRAME_BYTES, SAMPLE_RATE};
    use anyhow::{anyhow, bail, Result};
    use std::ffi::c_void;
    use windows::core::{Interface, GUID, HRESULT, PCWSTR, PWSTR};
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        eCapture, eCommunications, eConsole, eMultimedia, eRender, ERole, IAudioClient,
        IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
        AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
        AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE_ACTIVE, WAVEFORMATEX,
        WAVE_FORMAT_PCM,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
    };

    const POLICY_CONFIG_CLSID: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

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
        let Ok(store) = (unsafe { dev.OpenPropertyStore(STGM_READ) }) else {
            return String::new();
        };
        let Ok(prop) = (unsafe { store.GetValue(&PKEY_Device_FriendlyName) }) else {
            return String::new();
        };
        let Ok(pwstr) = (unsafe { PropVariantToStringAlloc(&prop) }) else {
            return String::new();
        };
        take_pwstr(pwstr)
    }

    fn is_piulink_mic_name(name: &str, id: &str) -> bool {
        let lower_name = name.to_ascii_lowercase();
        let lower_id = id.to_ascii_lowercase();
        lower_name.contains("piulink") || lower_id.contains("piulinkmic")
    }

    fn is_vb_cable_name(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        lower.contains("vb-audio virtual cable")
            || lower.contains("cable input")
            || lower.contains("cable output")
    }

    struct MatchedEndpoints {
        render: IMMDevice,
        capture_id: String,
        recording_device_name: String,
    }

    fn find_virtual_mic_endpoints(enumerator: &IMMDeviceEnumerator) -> Result<MatchedEndpoints> {
        let mut piulink_render: Option<IMMDevice> = None;
        let mut piulink_capture: Option<(String, String)> = None;
        let mut vb_renders: Vec<(IMMDevice, String)> = Vec::new();
        let mut vb_capture: Option<(String, String)> = None;

        let renders = unsafe {
            enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?
        };
        let render_count = unsafe { renders.GetCount()? };
        for i in 0..render_count {
            let Ok(dev) = (unsafe { renders.Item(i) }) else {
                continue;
            };
            let Ok(id) = device_id(&dev) else { continue };
            let name = device_friendly_name(&dev);
            if is_piulink_mic_name(&name, &id) && piulink_render.is_none() {
                piulink_render = Some(dev);
            } else if is_vb_cable_name(&name) {
                if !name.to_ascii_lowercase().contains("16 ch") {
                    vb_renders.insert(0, (dev, name));
                } else {
                    vb_renders.push((dev, name));
                }
            }
        }

        let captures = unsafe {
            enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?
        };
        let capture_count = unsafe { captures.GetCount()? };
        for i in 0..capture_count {
            let Ok(dev) = (unsafe { captures.Item(i) }) else {
                continue;
            };
            let Ok(id) = device_id(&dev) else { continue };
            let name = device_friendly_name(&dev);
            if is_piulink_mic_name(&name, &id) && piulink_capture.is_none() {
                piulink_capture = Some((id, name));
            } else if is_vb_cable_name(&name) && vb_capture.is_none() {
                vb_capture = Some((id, name));
            }
        }

        if let (Some(render), Some((capture_id, capture_name))) = (piulink_render, piulink_capture) {
            return Ok(MatchedEndpoints {
                render,
                capture_id,
                recording_device_name: capture_name,
            });
        }
        if let (Some((render, _)), Some((capture_id, capture_name))) =
            (vb_renders.into_iter().next(), vb_capture)
        {
            return Ok(MatchedEndpoints {
                render,
                capture_id,
                recording_device_name: capture_name,
            });
        }
        bail!("No supported virtual microphone pair.");
    }

    fn set_default_capture_endpoint(policy: &IPolicyConfig, id: &str, role: ERole) -> Result<()> {
        let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
        let hr = unsafe {
            (Interface::vtable(policy).set_default)(
                Interface::as_raw(policy),
                PCWSTR(wide.as_ptr()),
                role,
            )
        };
        hr.ok().map_err(|e| anyhow!("SetDefaultEndpoint failed: {e}"))
    }

    pub struct RemoteMicrophoneOutput {
        _com: ComInit,
        audio_client: IAudioClient,
        render_client: IAudioRenderClient,
        buffer_frames: u32,
        recording_device_name: String,
        capture_id: String,
        original_defaults: Vec<(ERole, String)>,
    }

    impl RemoteMicrophoneOutput {
        pub fn open() -> Result<Self> {
            let com = ComInit::enter();
            let enumerator: IMMDeviceEnumerator =
                unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
            let matched = find_virtual_mic_endpoints(&enumerator)?;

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
            if let Ok(policy) =
                unsafe { CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG_CLSID, None, CLSCTX_ALL) }
            {
                for role in ROLES {
                    if let Ok(dev) = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, role) } {
                        if let Ok(old_id) = device_id(&dev) {
                            if old_id != matched.capture_id {
                                original_defaults.push((role, old_id));
                                let _ = set_default_capture_endpoint(&policy, &matched.capture_id, role);
                            }
                        }
                    }
                }
            }

            Ok(Self {
                _com: com,
                audio_client,
                render_client,
                buffer_frames,
                recording_device_name: matched.recording_device_name,
                capture_id: matched.capture_id,
                original_defaults,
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
            if self.original_defaults.is_empty() {
                return;
            }
            if let Ok(enumerator) =
                unsafe { CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            {
                if let Ok(policy) =
                    unsafe { CoCreateInstance::<_, IPolicyConfig>(&POLICY_CONFIG_CLSID, None, CLSCTX_ALL) }
                {
                    for (role, old_id) in &self.original_defaults {
                        let current_is_ours = unsafe { enumerator.GetDefaultAudioEndpoint(eCapture, *role) }
                            .ok()
                            .and_then(|d| device_id(&d).ok())
                            .is_some_and(|id| id == self.capture_id);
                        if !current_is_ours {
                            continue;
                        }
                        if let Ok(wide_old) = std::panic::catch_unwind(|| {
                            old_id.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>()
                        }) {
                            if let Ok(dev) = unsafe { enumerator.GetDevice(PCWSTR(wide_old.as_ptr())) } {
                                if unsafe { dev.GetState() }.ok() == Some(DEVICE_STATE_ACTIVE) {
                                    let _ = set_default_capture_endpoint(&policy, old_id, *role);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod non_win {
    use anyhow::{bail, Result};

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
}

#[cfg(windows)]
pub use win::RemoteMicrophoneOutput;
#[cfg(not(windows))]
pub use non_win::RemoteMicrophoneOutput;
