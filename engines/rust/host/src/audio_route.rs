use crate::engine_config::AudioSinks;
use anyhow::{ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{ffi::c_void, fs, io::Write, path::PathBuf};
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

pub struct Route {
    pub sinks: AudioSinks,
    pub local_playback: bool,
    pub continuous: bool,
}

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

const POLICY_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const ROLES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

fn take_string(value: PWSTR) -> Result<String> {
    let text = unsafe { value.to_string() };
    unsafe { CoTaskMemFree(Some(value.as_ptr().cast())) };
    Ok(text?)
}

struct Devices(IMMDeviceEnumerator);

impl Devices {
    fn open() -> Result<Self> {
        Ok(Self(unsafe {
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?
        }))
    }

    fn role(&self, role: ERole) -> Result<String> {
        take_string(unsafe { self.0.GetDefaultAudioEndpoint(eRender, role)?.GetId()? })
    }

    fn roles(&self) -> Result<[String; 3]> {
        Ok([
            self.role(eConsole)?,
            self.role(eMultimedia)?,
            self.role(eCommunications)?,
        ])
    }

    fn endpoints(&self) -> Result<Vec<[String; 4]>> {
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

fn matched<'a>(devices: &'a [[String; 4]], name: &str, adapter_only: bool) -> Option<&'a str> {
    for index in (if adapter_only { 3 } else { 0 })..4 {
        if let Some(device) = devices.iter().find(|d| d[index] == name) {
            return Some(&device[0]);
        }
    }
    None
}

impl Route {
    fn select<'a>(&self, devices: &'a [[String; 4]], default: &'a str) -> Result<(&'a str, bool)> {
        let physical = self.sinks.physical.as_deref();
        if !self.local_playback || (physical.is_none() && default.is_empty()) {
            let virtual_name = self.sinks.virtual_sink.as_deref();
            if let Some(id) = matched(
                devices,
                virtual_name.unwrap_or("Steam Streaming Speakers"),
                virtual_name.is_none(),
            ) {
                return Ok((id, true));
            }
        }
        let result = match physical {
            Some(name) => {
                matched(devices, name, false).context("configured audio sink is unavailable")
            }
            None => Ok(default),
        }?;
        Ok((result, false))
    }

    pub fn acquire(self, channels: u8) -> Result<OutputLease> {
        let mut lease = OutputLease::lock()?;
        lease.restore()?;
        let devices = Devices::open()?;
        if self.local_playback && self.sinks.physical.is_none() && devices.role(eConsole).is_ok() {
            return Ok(lease);
        }
        let previous = devices.roles()?;
        let inventory = devices.endpoints()?;
        let (selected, virtual_device) = self.select(&inventory, &previous[0])?;
        let target = selected.to_owned();
        if target == previous[0] && !virtual_device {
            return Ok(lease);
        }
        let policy = unsafe { CoCreateInstance(&POLICY_CLIENT, None, CLSCTX_ALL)? };
        let mut pending = Pending {
            target,
            previous,
            format: None,
        };
        if virtual_device {
            let reference = device_format(&policy, &pending.previous[0])?;
            let bits = crate::audio_format::valid_bits(&reference)
                .context("invalid reference audio format")?;
            let old = device_format(&policy, &pending.target)?;
            let mut accepted = false;
            for candidate in crate::audio_format::candidates(channels, bits) {
                if old == candidate {
                    accepted = true;
                    break;
                }
                pending.format = Some(FormatChange {
                    original: old.clone(),
                    selected: candidate.clone(),
                });
                lease.record(&pending)?;
                let applied = apply_format(&policy, &pending.target, &candidate);
                let readback = device_format(&policy, &pending.target)?;
                if applied.is_ok() && readback == candidate {
                    accepted = true;
                    break;
                }
                if readback != old {
                    // A driver may substitute a different format even when SetDeviceFormat
                    // reports success. Remember what it actually applied so Drop can undo it.
                    pending.format = Some(FormatChange {
                        original: old.clone(),
                        selected: readback,
                    });
                    lease.record(&pending)?;
                    anyhow::bail!("virtual audio format differs from the negotiated format");
                }
                pending.format = None;
            }
            ensure!(
                accepted,
                "virtual output does not support the negotiated audio format"
            );
        }
        lease.record(&pending)?;
        for role in ROLES {
            set_default(&policy, &pending.target, role)?;
        }
        ensure!(
            devices.roles()?.iter().all(|d| d == &pending.target),
            "audio output switch was not applied"
        );
        eprintln!("Audio: session output selected");
        Ok(lease)
    }
}

fn device_format(policy: &IPolicyConfig, id: &str) -> Result<Vec<u8>> {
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

fn apply_format(policy: &IPolicyConfig, id: &str, data: &[u8]) -> Result<()> {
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

fn set_default(policy: &IPolicyConfig, id: &str, role: ERole) -> Result<()> {
    let id = HSTRING::from(id);
    unsafe { (policy.vtable().set_default)(policy.as_raw(), PCWSTR(id.as_ptr()), role).ok()? };
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Pending {
    previous: [String; 3],
    target: String,
    #[serde(default)]
    format: Option<FormatChange>,
}
#[derive(Serialize, Deserialize)]
struct FormatChange {
    original: Vec<u8>,
    selected: Vec<u8>,
}

fn recovery_path() -> Result<PathBuf> {
    Ok(
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("missing LocalAppData")?)
            .join("PiuLink")
            .join("RustAudioRecovery")
            .join("route.json"),
    )
}

pub struct OutputLease {
    _lock: fs::File,
    path: PathBuf,
    owned: bool,
}

impl OutputLease {
    fn lock() -> Result<Self> {
        let path = recovery_path()?;
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join("route.lock"))?;
        lock.try_lock_exclusive()
            .context("audio output is owned by another Host")?;
        Ok(Self {
            _lock: lock,
            path,
            owned: false,
        })
    }

    fn record(&mut self, pending: &Pending) -> Result<()> {
        let mut temp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        serde_json::to_writer(&mut temp, pending)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        if self.owned {
            temp.persist(&self.path)?;
        } else {
            temp.persist_noclobber(&self.path)?;
        }
        self.owned = true;
        Ok(())
    }

    fn restore(&mut self) -> Result<()> {
        if !self.path.try_exists()? {
            return Ok(());
        }
        let pending: Pending = serde_json::from_slice(&fs::read(&self.path)?)?;
        let devices = Devices::open()?;
        let current = devices.roles()?;
        // Windows may link roles. Preserve any independent user choice even when
        // updating the console role also changes the multimedia role.
        let desired = std::array::from_fn::<_, 3, _>(|i| {
            if current[i] == pending.target {
                &pending.previous[i]
            } else {
                &current[i]
            }
        });
        let policy = unsafe { CoCreateInstance(&POLICY_CLIENT, None, CLSCTX_ALL)? };
        for (role, id) in ROLES.into_iter().zip(desired) {
            if devices.role(role)? != *id {
                set_default(&policy, id, role)?;
            }
        }
        ensure!(
            devices
                .roles()?
                .iter()
                .zip(desired)
                .all(|(current, expected)| current == expected),
            "audio output restoration incomplete"
        );
        if let Some(format) = pending.format {
            let current = device_format(&policy, &pending.target)?;
            if current == format.selected && current != format.original {
                apply_format(&policy, &pending.target, &format.original)?;
                ensure!(
                    device_format(&policy, &pending.target)? == format.original,
                    "virtual output format restoration incomplete"
                );
            }
        }
        fs::remove_file(&self.path)?;
        self.owned = false;
        eprintln!("Audio: session output restored");
        Ok(())
    }
}

impl Drop for OutputLease {
    fn drop(&mut self) {
        if self.owned {
            if let Err(e) = self.restore() {
                eprintln!("Audio: output restoration pending: {e}");
            }
        }
    }
}

pub fn recover_on_start() -> Result<()> {
    if !recovery_path()?.try_exists()? {
        return Ok(());
    }
    let mut lease = OutputLease::lock()?;
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let result = lease.restore();
    unsafe { CoUninitialize() };
    result
}
