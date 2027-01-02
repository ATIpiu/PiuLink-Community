use super::{display_context, OutputLease};
use crate::engine_config::AudioSinks;
use anyhow::{ensure, Result};
use std::ffi::c_void;
use windows::{
    core::{IUnknown_Vtbl, Interface, GUID, HRESULT, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Devices::FunctionDiscovery::{
            PKEY_DeviceInterface_FriendlyName, PKEY_Device_DeviceDesc, PKEY_Device_FriendlyName,
        },
        Media::Audio::*,
        System::Com::{
            StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
            *,
        },
    },
};
// The Windows endpoint policy interface used by the original engine. Its methods
// precede SetDefaultEndpoint in the order defined in platform/windows/PolicyConfig.h.
windows_core::imp::define_interface!(
    IPolicyConfig,
    PolicyVtbl,
    0xf8679f50_850a_41cf_9c72_430f290290c8
);
#[repr(C)]
pub struct PolicyVtbl {
    base: IUnknown_Vtbl,
    get_mix_format: usize,
    get_device_format:
        unsafe extern "system" fn(*mut c_void, PCWSTR, i32, *mut *mut WAVEFORMATEX) -> HRESULT,
    reset_device_format: usize,
    set_device_format: unsafe extern "system" fn(
        *mut c_void,
        PCWSTR,
        *mut WAVEFORMATEX,
        *mut WAVEFORMATEX,
    ) -> HRESULT,
    period_share_and_property_methods: [usize; 6],
    set_default: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
}

pub(super) const POLICY_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
pub(super) const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

fn take_string(value: PWSTR) -> Result<String> {
    let text = unsafe { value.to_string() };
    unsafe { CoTaskMemFree(Some(value.as_ptr().cast())) };
    Ok(text?)
}

pub(super) struct Devices(pub(super) IMMDeviceEnumerator);

impl Devices {
    pub(super) fn open() -> Result<Self> {
        Ok(Self(unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?
        }))
    }

    pub(super) fn role(&self, role: ERole) -> Result<String> {
        take_string(unsafe { self.0.GetDefaultAudioEndpoint(eRender, role)?.GetId()? })
    }

    pub(super) fn roles(&self) -> Result<[String; 3]> {
        let console = self.role(eConsole)?;
        let optional = |role| match self.role(role) {
            Ok(id) => Ok(id),
            // Windows can omit a secondary role (E_NOTFOUND). Keep other errors visible.
            Err(err) if err.downcast_ref::<windows::core::Error>()
                .is_some_and(|e| e.code().0 as u32 == 0x80070490) => Ok(console.clone()),
            Err(err) => Err(err),
        };
        Ok([console.clone(), optional(eMultimedia)?, optional(eCommunications)?])
    }

    pub(super) fn endpoints(&self) -> Result<Vec<[String; 4]>> {
        let collection = unsafe { self.0.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)? };
        let mut endpoints = Vec::new();
        for i in 0..unsafe { collection.GetCount()? } {
            let device = unsafe { collection.Item(i)? };
            let id = take_string(unsafe { device.GetId()? })?;
            let mut fields = [id, String::new(), String::new(), String::new()];
            if let Ok(store) = unsafe { device.OpenPropertyStore(STGM_READ) } {
                let keys = [
                    PKEY_Device_FriendlyName,
                    PKEY_Device_DeviceDesc,
                    PKEY_DeviceInterface_FriendlyName,
                ];
                for (out, key) in fields[1..].iter_mut().zip(keys) {
                    if let Ok(mut var) = unsafe { store.GetValue(&key) } {
                        let value = unsafe { PropVariantToStringAlloc(&var) };
                        unsafe { PropVariantClear(&mut var)? };
                        if let Ok(value) = value {
                            *out = take_string(value)?;
                        }
                    }
                }
            }
            endpoints.push(fields);
        }
        Ok(endpoints)
    }
}

pub(super) fn matched<'a>(devices: &'a [[String; 4]], name: &str, adapter_only: bool) -> Option<&'a str> {
    if name.is_empty() {
        return None;
    }
    for index in (if adapter_only { 3 } else { 0 })..4 {
        if let Some(device) = devices.iter().find(|d| d[index] == name) {
            return Some(&device[0]);
        }
    }
    None
}

// Sunshine encodes a virtual endpoint's channel profile and endpoint ID in
// the sink name. The Rust capture route uses the negotiated channel count.
fn virtual_sink_id(sink: &str) -> Option<&str> {
    let encoded = sink.strip_prefix("virtual-")?;
    ["Stereo", "Surround 5.1", "Surround 7.1"]
        .into_iter()
        .find_map(|format| encoded.strip_prefix(format))
}

pub(crate) const NO_SILENT_OUTPUT: &str = "Host audio playback is disabled and the configured virtual speakers are unavailable. Enable a virtual render endpoint on the Host or allow audio playback on the Host.";

#[derive(Debug)]
pub(crate) struct SilentOutputUnavailable;

impl std::fmt::Display for SilentOutputUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(NO_SILENT_OUTPUT) }
}
impl std::error::Error for SilentOutputUnavailable {}

fn virtual_input<'a>(devices: &'a [[String; 4]], label: &str) -> Option<&'a str> {
    devices.iter().find(|device| device[1..].iter().any(|field| {
        let base = field.split_once(" (").map_or(field.as_str(), |(base, _)| base);
        base.trim().eq_ignore_ascii_case(label)
    })).map(|d| d[0].as_str())
}

pub(super) fn virtual_endpoint<'a>(sinks: &AudioSinks, devices: &'a [[String; 4]]) -> Option<&'a str> {
    match sinks.virtual_sink.as_deref() {
        Some(name) => match virtual_sink_id(name) {
            Some(id) => devices.iter().map(|device| device[0].as_str()).find(|value| *value == id),
            None => matched(devices, name, false),
        },
        None => matched(devices, "PiuLink 虚拟扬声器", true)
            .or_else(|| matched(devices, "PiuLink Virtual Speakers", true))
            .or_else(|| matched(devices, "PiuLinkSpeaker", true))
            .or_else(|| matched(devices, "Steam Streaming Speakers", true))
            .or_else(|| virtual_input(devices, "CABLE Input"))
            .or_else(|| virtual_input(devices, "VoiceMeeter Input")),
    }
}

pub(crate) fn require_silent_output(sinks: &AudioSinks) -> Result<()> {
    display_context::com(|| {
        let devices = Devices::open()?;
        if virtual_endpoint(sinks, &devices.endpoints()?).is_some() {
            return Ok(());
        }
        #[cfg(target_arch = "x86_64")]
        if sinks.install_steam_drivers && sinks.virtual_sink.is_none() {
            let mut lease = OutputLease::lock()?;
            lease.restore()?;
            if let Err(error) = lease.try_install_speakers(&devices) {
                eprintln!("Audio: optional virtual speaker setup: {error:#}");
                lease.restore()?;
            }
            if virtual_endpoint(sinks, &devices.endpoints()?).is_some() {
                return Ok(());
            }
        }
        Err(SilentOutputUnavailable.into())
    })
}

pub(super) fn device_format(policy: &IPolicyConfig, id: &str) -> Result<Vec<u8>> {
    let id = HSTRING::from(id);
    let mut ptr: *mut WAVEFORMATEX = std::ptr::null_mut();
    unsafe {
        (policy.vtable().get_device_format)(policy.as_raw(), PCWSTR(id.as_ptr()), 0, &mut ptr)
            .ok()?;
        ensure!(!ptr.is_null(), "missing policy audio format");
        let size = size_of::<WAVEFORMATEX>() + usize::from((*ptr).cbSize);
        let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), size).to_vec();
        CoTaskMemFree(Some(ptr.cast()));
        ensure!(
            crate::audio_format::valid_bits(&bytes).is_some(),
            "invalid Windows audio format"
        );
        Ok(bytes)
    }
}

pub(super) fn apply_format(policy: &IPolicyConfig, id: &str, data: &[u8]) -> Result<()> {
    ensure!(
        crate::audio_format::valid_bits(data).is_some(),
        "invalid saved audio format"
    );
    let id = HSTRING::from(id);
    let mut format = data.to_vec();
    let mut mix = WAVEFORMATEXTENSIBLE::default();
    unsafe {
        (policy.vtable().set_device_format)(
            policy.as_raw(),
            PCWSTR(id.as_ptr()),
            format.as_mut_ptr().cast(),
            &raw mut mix.Format,
        )
        .ok()?;
    }
    Ok(())
}

pub(super) fn preferred_bits(policy: &IPolicyConfig, id: &str) -> u16 {
    device_format(policy, id)
        .ok()
        .and_then(|bytes| crate::audio_format::valid_bits(&bytes))
        .unwrap_or(32)
}

pub(super) fn set_default(policy: &IPolicyConfig, id: &str, role: ERole) -> Result<()> {
    let id = HSTRING::from(id);
    unsafe { (policy.vtable().set_default)(policy.as_raw(), PCWSTR(id.as_ptr()), role).ok()? };
    Ok(())
}

#[cfg(test)]
mod virtual_sink_tests {
    use super::*;
    use super::super::{AudioRouteCoordinator, FormatChange, Pending, Route};
    use std::{fs, sync::Arc};

    #[test]
    fn recognizes_endpoint_label_without_matching_arbitrary_speakers() {
        for label in ["CABLE Input (VB-Audio Virtual Cable)", "Voicemeeter Input (VB-Audio)"] {
            let devices = [
                ["speakers", "Main Speakers", "Speakers", "CABLE Input Backup"].map(str::to_owned),
                ["virtual", label, "Input", "VB-Audio"].map(str::to_owned),
            ];
            assert_eq!(virtual_endpoint(&AudioSinks::default(), &devices), Some("virtual"));
        }
    }

    #[test]
    fn extracts_supported_virtual_sink_profiles_and_preserves_endpoint_id() {
        for input in [
            "virtual-Stereo{0.0.0.00000000}.{ABC}",
            "virtual-Surround 5.1{0.0.0.00000000}.{ABC}",
            "virtual-Surround 7.1{0.0.0.00000000}.{ABC}",
        ] {
            assert_eq!(virtual_sink_id(input), Some("{0.0.0.00000000}.{ABC}"));
        }
    }

    #[test]
    fn preserves_sunshine_prefix_and_format_matching_rules() {
        assert_eq!(virtual_sink_id("virtual-Stereo"), Some(""));
        for input in [
            "Virtual-Stereo{ID}",
            "virtual-stereo{ID}",
            "virtual-Surround 5{ID}",
            "physical-Stereo{ID}",
            "virtual-Unknown{ID}",
        ] {
            assert_eq!(virtual_sink_id(input), None, "{input}");
        }
        assert_eq!(virtual_sink_id("virtual-StereoX"), Some("X"));
    }

    #[test]
    fn silent_playback_falls_back_to_physical_when_virtual_endpoint_is_unavailable() {
        let physical = [["{physical}", "Speakers", "speaker", "Physical"].map(str::to_owned)];
        let mut route = Route {
            sinks: AudioSinks { install_steam_drivers: false, ..Default::default() },
            local_playback: false, continuous: false, ownership: Default::default(),
        };
        assert_eq!(route.select(&physical, "{physical}").unwrap(), ("{physical}", false));
        route.sinks.virtual_sink = Some("Missing endpoint".into());
        assert_eq!(route.select(&physical, "{physical}").unwrap(), ("{physical}", false));
        assert!(route.select(&[], "").is_err());
        route.local_playback = true;
        assert_eq!(route.select(&physical, "{physical}").unwrap(), ("{physical}", false));
    }

    #[test]
    #[ignore = "queries real Windows audio endpoints without changing roles or installing drivers"]
    fn unavailable_named_endpoint_does_not_change_windows_playback_roles() -> Result<()> {
        let read = || display_context::com(|| display_context::read_defaults(&Devices::open()?));
        let original = read()?;
        let settings = AudioSinks {
            physical: None, virtual_sink: Some(format!("PiuLink absent {}", uuid::Uuid::new_v4())),
            install_steam_drivers: false,
        };
        let error = require_silent_output(&settings).unwrap_err();
        assert!(error.is::<SilentOutputUnavailable>());
        assert_eq!(read()?, original);
        Ok(())
    }

    #[test]
    fn pending_restore_requires_an_independent_default_and_no_driver_install() {
        let mut pending = Pending {
            generation: None, driver_wait_until_ms: None, previous: Default::default(),
            target: "offline".into(), linked: [Some("linked".into()), None, None], format: None,
        };
        assert!(pending.can_use_independent_default("independent"));
        for id in ["", "offline", "linked"] { assert!(!pending.can_use_independent_default(id)); }
        pending.driver_wait_until_ms = Some(400);
        assert!(!pending.can_use_independent_default("independent"));
    }

    #[test]
    #[ignore = "reads real Windows endpoints using an isolated fake offline-route journal"]
    fn offline_virtual_format_does_not_disable_current_default_capture() -> Result<()> {
        display_context::com(|| {
            let original = display_context::read_defaults(&Devices::open()?)?;
            let directory = std::env::temp_dir().join(format!("piulink-audio-test-{}", uuid::Uuid::new_v4()));
            let path = directory.join("route.json");
            let lease = OutputLease::lock_path(path.clone())?;
            let pending = Pending {
                generation: Some(uuid::Uuid::new_v4().to_string()), driver_wait_until_ms: None,
                previous: Default::default(), linked: Default::default(),
                target: format!("missing-{}", uuid::Uuid::new_v4()),
                format: Some(FormatChange { original: vec![1], selected: vec![2], before_apply: None }),
            };
            lease.write_pending(&pending, false)?;
            let route = Route { sinks: AudioSinks { install_steam_drivers: false, ..Default::default() },
                local_playback: true, continuous: false, ownership: Default::default() };
            let lease = route.acquire_locked(2, lease)?;
            assert_eq!(lease.pending()?.unwrap().generation, pending.generation);
            assert!(!lease.managed_virtual);
            assert_eq!(display_context::read_defaults(&Devices::open()?)?, original);
            // Remove only our synthetic journal before dropping the lease.
            fs::remove_file(path)?;
            drop(lease);
            fs::remove_dir_all(directory)?;
            Ok(())
        })
    }

    #[test]
    fn encoded_virtual_sink_routes_by_endpoint_id() {
        let devices = vec![
            ["{physical}", "Speakers", "speaker", "Physical"].map(str::to_owned),
            [
                "{virtual}",
                "Virtual Speakers",
                "speaker",
                "Steam Streaming Speakers",
            ]
            .map(str::to_owned),
        ];
        let route = Route {
            sinks: AudioSinks {
                physical: None,
                virtual_sink: Some("virtual-Surround 5.1{virtual}".into()),
                ..AudioSinks::default()
            },
            local_playback: false,
            continuous: false,
            ownership: Arc::new(AudioRouteCoordinator::default()),
        };
        assert_eq!(
            route.select(&devices, "{physical}").unwrap(),
            ("{virtual}", true)
        );
    }
}
