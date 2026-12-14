//! Pure-Rust Windows virtual display (MttVDD / Indirect Display), virtual microphone
//! (`PiuLinkMic` / VB-Cable), virtual speaker detection (PowerShell-free Win32 registry probe),
//! and MSI / setup-audio custom action state handlers.

use crate::config::atomic_write;
use crate::shared_text::local_data_dir;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// Snapshot of detected virtual display, virtual microphone, and virtual speaker devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDeviceStatus {
    pub vdd_installed: bool,
    pub vdd_enabled: bool,
    pub vdd_status: String,
    pub vdd_devices: Vec<String>,
    pub mic_ready: bool,
    pub mic_has_package: bool,
    pub mic_status: String,
    pub mic_devices: Vec<String>,
    pub speaker_ready: bool,
    pub speaker_devices: Vec<String>,
}

impl Default for VirtualDeviceStatus {
    fn default() -> Self {
        Self {
            vdd_installed: false,
            vdd_enabled: false,
            vdd_status: "Not installed".to_string(),
            vdd_devices: Vec::new(),
            mic_ready: false,
            mic_has_package: false,
            mic_status: "Not installed".to_string(),
            mic_devices: Vec::new(),
            speaker_ready: false,
            speaker_devices: Vec::new(),
        }
    }
}

/// Supported MSI custom actions for virtual display, microphone, and speaker drivers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MsiDeviceAction {
    InstallDisplay,
    RollbackDisplay,
    CommitDisplay,
    InstallMicrophone,
    RollbackMicrophone,
    CommitMicrophone,
    InstallSpeaker,
    RollbackSpeaker,
    CommitSpeaker,
}

impl MsiDeviceAction {
    pub fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "--msi-install-display" => Some(Self::InstallDisplay),
            "--msi-rollback-display" => Some(Self::RollbackDisplay),
            "--msi-commit-display" => Some(Self::CommitDisplay),
            "--msi-install-microphone" => Some(Self::InstallMicrophone),
            "--msi-rollback-microphone" => Some(Self::RollbackMicrophone),
            "--msi-commit-microphone" => Some(Self::CommitMicrophone),
            "--msi-install-speaker" => Some(Self::InstallSpeaker),
            "--msi-rollback-speaker" => Some(Self::RollbackSpeaker),
            "--msi-commit-speaker" => Some(Self::CommitSpeaker),
            _ => None,
        }
    }

    pub fn flag_name(self) -> &'static str {
        match self {
            Self::InstallDisplay => "--msi-install-display",
            Self::RollbackDisplay => "--msi-rollback-display",
            Self::CommitDisplay => "--msi-commit-display",
            Self::InstallMicrophone => "--msi-install-microphone",
            Self::RollbackMicrophone => "--msi-rollback-microphone",
            Self::CommitMicrophone => "--msi-commit-microphone",
            Self::InstallSpeaker => "--msi-install-speaker",
            Self::RollbackSpeaker => "--msi-rollback-speaker",
            Self::CommitSpeaker => "--msi-commit-speaker",
        }
    }
}

/// Supported setup audio state preservation actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SetupAudioAction {
    SaveSetupAudio,
    RestoreSetupAudio,
}

impl SetupAudioAction {
    pub fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "--save-setup-audio" => Some(Self::SaveSetupAudio),
            "--restore-setup-audio" => Some(Self::RestoreSetupAudio),
            _ => None,
        }
    }

    pub fn flag_name(self) -> &'static str {
        match self {
            Self::SaveSetupAudio => "--save-setup-audio",
            Self::RestoreSetupAudio => "--restore-setup-audio",
        }
    }
}

/// Persisted MSI driver lifecycle & setup audio snapshot state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDeviceInstallState {
    pub display_phase: Option<String>,
    pub microphone_phase: Option<String>,
    #[serde(default)]
    pub speaker_phase: Option<String>,
    pub saved_audio_snapshot: Option<SavedAudioSnapshot>,
    pub last_action: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAudioSnapshot {
    pub saved_at: String,
    pub detected_mics: Vec<String>,
    pub detected_speakers: Vec<String>,
    pub restored: bool,
    #[serde(default)]
    pub default_render_id: Option<String>,
    #[serde(default)]
    pub default_capture_id: Option<String>,
}

/// Manages virtual device probing and MSI/setup-audio state persistence.
#[derive(Debug, Clone)]
pub struct VirtualDeviceManager {
    state_path: PathBuf,
    driver_search_dirs: Vec<PathBuf>,
}

impl Default for VirtualDeviceManager {
    fn default() -> Self {
        let state_path = local_data_dir()
            .join("PiuLink")
            .join("RustHost")
            .join("virtual-devices-state.json");
        let mut dirs = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                dirs.push(parent.join("drivers"));
                dirs.push(parent.join("PiuLinkMic"));
            }
        }
        Self {
            state_path,
            driver_search_dirs: dirs,
        }
    }
}

impl VirtualDeviceManager {
    pub fn new(state_path: PathBuf, driver_search_dirs: Vec<PathBuf>) -> Self {
        Self {
            state_path,
            driver_search_dirs,
        }
    }

    pub fn state_path(&self) -> &Path {
        &self.state_path
    }

    pub fn load_state(&self) -> VirtualDeviceInstallState {
        fs::read(&self.state_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save_state(&self, state: &VirtualDeviceInstallState) -> Result<()> {
        if let Some(parent) = self.state_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = serde_json::to_vec_pretty(state)?;
        atomic_write(&self.state_path, &bytes)
    }

    pub fn has_mic_package(&self) -> bool {
        self.driver_search_dirs.iter().any(|dir| {
            dir.join("PiuLinkMic.inf").is_file()
                || dir.join("PiuLinkMic").join("PiuLinkMic.inf").is_file()
                || dir.join("vbaudio_cable.inf").is_file()
        })
    }

    /// Probes Windows registry (PowerShell-free) for installed virtual displays, mics, and speakers.
    pub fn probe(&self) -> VirtualDeviceStatus {
        let probed = probe_virtual_devices_registry();
        let vdd_info = inspect_vdd(None);
        let mic_has_package = self.has_mic_package();
        let vdd_installed = vdd_info.installed;
        let vdd_enabled = vdd_info.installed && vdd_info.enabled;
        let mic_ready = !probed.mic_devices.is_empty();
        let speaker_ready = !probed.speaker_devices.is_empty();

        let vdd_devices = if vdd_info.installed {
            vec![vdd_info.display_name.clone()]
        } else {
            Vec::new()
        };

        let vdd_status = if vdd_installed {
            if vdd_enabled {
                format!("Enabled ({})", vdd_devices.join(", "))
            } else {
                format!("Installed ({})", vdd_devices.join(", "))
            }
        } else {
            "Not installed".to_string()
        };
        let mic_status = if mic_ready {
            format!("Ready ({})", probed.mic_devices.join(", "))
        } else if mic_has_package {
            "Package ready (not installed)".to_string()
        } else {
            "Not installed".to_string()
        };

        VirtualDeviceStatus {
            vdd_installed,
            vdd_enabled,
            vdd_status,
            vdd_devices,
            mic_ready,
            mic_has_package,
            mic_status,
            mic_devices: probed.mic_devices,
            speaker_ready,
            speaker_devices: probed.speaker_devices,
        }
    }

    /// Handles `--msi-{install|rollback|commit}-{display|microphone|speaker}` with deterministic state transitions.
    pub fn handle_msi_action(&self, action: MsiDeviceAction) -> Result<VirtualDeviceInstallState> {
        self.handle_msi_action_with_os(action, false)
    }

    /// Handles MSI driver lifecycle actions, optionally executing `pnputil.exe` when `real_os` is true.
    pub fn handle_msi_action_with_os(
        &self,
        action: MsiDeviceAction,
        real_os: bool,
    ) -> Result<VirtualDeviceInstallState> {
        if real_os {
            self.execute_real_msi_driver_action(action)?;
        }
        let mut state = self.load_state();
        let now = now_rfc3339();
        match action {
            MsiDeviceAction::InstallDisplay => {
                state.display_phase = Some("installed".to_string());
            }
            MsiDeviceAction::RollbackDisplay => {
                state.display_phase = Some("rolled-back".to_string());
            }
            MsiDeviceAction::CommitDisplay => {
                state.display_phase = Some("committed".to_string());
            }
            MsiDeviceAction::InstallMicrophone => {
                state.microphone_phase = Some("installed".to_string());
            }
            MsiDeviceAction::RollbackMicrophone => {
                state.microphone_phase = Some("rolled-back".to_string());
            }
            MsiDeviceAction::CommitMicrophone => {
                state.microphone_phase = Some("committed".to_string());
            }
            MsiDeviceAction::InstallSpeaker => {
                state.speaker_phase = Some("installed".to_string());
            }
            MsiDeviceAction::RollbackSpeaker => {
                state.speaker_phase = Some("rolled-back".to_string());
            }
            MsiDeviceAction::CommitSpeaker => {
                state.speaker_phase = Some("committed".to_string());
            }
        }
        state.last_action = Some(action.flag_name().to_string());
        state.updated_at = Some(now);
        self.save_state(&state)?;
        Ok(state)
    }

    fn find_inf(&self, candidates: &[&str]) -> Option<PathBuf> {
        for dir in &self.driver_search_dirs {
            for rel in candidates {
                let p = dir.join(rel);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }

    fn execute_real_msi_driver_action(&self, action: MsiDeviceAction) -> Result<()> {
        #[cfg(not(windows))]
        {
            let _ = action;
            Ok(())
        }
        #[cfg(windows)]
        {
            use std::process::Command;
            let system32 = std::env::var("SystemRoot")
                .map(|r| PathBuf::from(r).join("System32").join("pnputil.exe"))
                .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\pnputil.exe"));
            let pnputil = if system32.is_file() {
                system32
            } else {
                PathBuf::from("pnputil.exe")
            };

            let run_pnputil_install = |inf: PathBuf, kind: &str| -> Result<()> {
                let inf_str = inf.to_string_lossy();
                if inf_str.len() >= 260 {
                    bail!("The virtual {kind} driver path exceeds 259 characters.");
                }
                let out = Command::new(&pnputil)
                    .args(["/add-driver", &inf_str, "/install"])
                    .output()?;
                // 0 = OK, 259 (ERROR_NO_MORE_ITEMS) = already up-to-date, 3010 = reboot required.
                if !matches!(out.status.code(), Some(0 | 259 | 3010)) {
                    bail!(
                        "pnputil failed installing virtual {kind} driver (exit {:?}): {} {}",
                        out.status.code(),
                        String::from_utf8_lossy(&out.stdout).trim(),
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
                Ok(())
            };

            match action {
                MsiDeviceAction::InstallDisplay => {
                    if let Some(inf) = self.find_inf(&[
                        "display/MttVDD.inf",
                        "MttVDD.inf",
                        "display/PiuLinkDisplay.inf",
                        "PiuLinkDisplay.inf",
                    ]) {
                        vdd_setup::install_piulink_virtual_display(&inf)?;
                    }
                }
                MsiDeviceAction::RollbackDisplay => {
                    vdd_setup::rollback_piulink_virtual_display()?;
                }
                MsiDeviceAction::CommitDisplay => {
                    vdd_setup::commit_piulink_virtual_display();
                }
                MsiDeviceAction::InstallMicrophone => {
                    if let Some(inf) = self.find_inf(&[
                        "microphone/PiuLinkMic.inf",
                        "PiuLinkMic/PiuLinkMic.inf",
                        "PiuLinkMic.inf",
                        "vbaudio_cable.inf",
                    ]) {
                        run_pnputil_install(inf, "microphone")?;
                    }
                }
                MsiDeviceAction::RollbackMicrophone => {
                    let _ = Command::new(&pnputil)
                        .args(["/remove-device", r"ROOT\PIULINKVIRTUALMICROPHONE\0000"])
                        .output();
                }
                MsiDeviceAction::InstallSpeaker => {
                    if let Some(inf) = self.find_inf(&[
                        "speaker/PiuLinkSpeaker.inf",
                        "speaker/SteamStreamingSpeakers.inf",
                        "PiuLinkSpeaker.inf",
                    ]) {
                        run_pnputil_install(inf, "speaker")?;
                    }
                }
                MsiDeviceAction::RollbackSpeaker => {
                    let _ = Command::new(&pnputil)
                        .args(["/remove-device", r"ROOT\PIULINKVIRTUALSPEAKER\0000"])
                        .output();
                }
                MsiDeviceAction::CommitMicrophone | MsiDeviceAction::CommitSpeaker => {}
            }
            Ok(())
        }
    }

    /// Handles `--save-setup-audio` and `--restore-setup-audio` state preservation.
    pub fn handle_setup_audio(
        &self,
        action: SetupAudioAction,
    ) -> Result<VirtualDeviceInstallState> {
        self.handle_setup_audio_with_os(action, false)
    }

    /// Handles setup audio preservation, optionally querying/restoring Windows CoreAudio defaults.
    pub fn handle_setup_audio_with_os(
        &self,
        action: SetupAudioAction,
        real_os: bool,
    ) -> Result<VirtualDeviceInstallState> {
        let mut state = self.load_state();
        let now = now_rfc3339();
        match action {
            SetupAudioAction::SaveSetupAudio => {
                let probed = probe_virtual_devices_registry();
                let (default_render_id, default_capture_id) = if real_os {
                    query_default_audio_endpoints()
                } else {
                    (None, None)
                };
                state.saved_audio_snapshot = Some(SavedAudioSnapshot {
                    saved_at: now.clone(),
                    detected_mics: probed.mic_devices,
                    detected_speakers: probed.speaker_devices,
                    restored: false,
                    default_render_id,
                    default_capture_id,
                });
            }
            SetupAudioAction::RestoreSetupAudio => {
                if let Some(snap) = state.saved_audio_snapshot.as_mut() {
                    if real_os {
                        restore_default_audio_endpoints(
                            snap.default_render_id.as_deref(),
                            snap.default_capture_id.as_deref(),
                        );
                    }
                    snap.restored = true;
                } else {
                    state.saved_audio_snapshot = Some(SavedAudioSnapshot {
                        saved_at: now.clone(),
                        detected_mics: Vec::new(),
                        detected_speakers: Vec::new(),
                        restored: true,
                        default_render_id: None,
                        default_capture_id: None,
                    });
                }
            }
        }
        state.last_action = Some(action.flag_name().to_string());
        state.updated_at = Some(now);
        self.save_state(&state)?;
        Ok(state)
    }

    /// Dispatch a CLI flag string to either an MSI action or setup-audio action.
    pub fn dispatch_flag(&self, flag: &str) -> Result<VirtualDeviceInstallState> {
        self.dispatch_flag_with_os(flag, false)
    }

    /// Dispatch a CLI flag string, optionally running real OS driver operations.
    pub fn dispatch_flag_with_os(
        &self,
        flag: &str,
        real_os: bool,
    ) -> Result<VirtualDeviceInstallState> {
        if let Some(msi) = MsiDeviceAction::from_flag(flag) {
            return self.handle_msi_action_with_os(msi, real_os);
        }
        if let Some(audio) = SetupAudioAction::from_flag(flag) {
            return self.handle_setup_audio_with_os(audio, real_os);
        }
        bail!("Unsupported virtual device action flag: {flag}");
    }
}

#[derive(Debug, Default)]
struct RegistryProbeResult {
    vdd_devices: Vec<String>,
    mic_devices: Vec<String>,
    speaker_devices: Vec<String>,
}

/// Classifies a Windows PnP / driver description string into virtual display, mic, or speaker.
pub fn classify_device_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if lower.contains("mttvdd")
        || lower.contains("iddsampledriver")
        || lower.contains("virtual display")
        || lower.contains("parsec virtual display")
        || lower.contains("indirect display")
    {
        return Some("vdd");
    }
    if lower.contains("piulinkmic")
        || lower.contains("piulink virtual mic")
        || lower.contains("cable output")
        || (lower.contains("virtual") && lower.contains("mic"))
    {
        return Some("mic");
    }
    if lower.contains("piulink speaker")
        || lower.contains("steam streaming speakers")
        || lower.contains("cable input")
        || (lower.contains("virtual") && lower.contains("speaker"))
    {
        return Some("speaker");
    }
    None
}

#[cfg(windows)]
fn probe_virtual_devices_registry() -> RegistryProbeResult {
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
fn probe_virtual_devices_registry() -> RegistryProbeResult {
    RegistryProbeResult::default()
}

#[cfg(not(windows))]
fn query_default_audio_endpoints() -> (Option<String>, Option<String>) {
    (None, None)
}

#[cfg(not(windows))]
fn restore_default_audio_endpoints(_render_id: Option<&str>, _capture_id: Option<&str>) {}

#[cfg(windows)]
fn query_default_audio_endpoints() -> (Option<String>, Option<String>) {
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
fn restore_default_audio_endpoints(render_id: Option<&str>, capture_id: Option<&str>) {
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
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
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

/// Enables, disables, or restarts the installed MttVDD adapter via `pnputil.exe`
/// and polls `CM_Get_DevNode_Status` until the target state is confirmed.
pub fn set_vdd_enabled(enabled: bool) -> Result<VddDeviceInfo> {
    #[cfg(not(windows))]
    {
        let _ = enabled;
        bail!("MttVDD control is only supported on Windows");
    }
    #[cfg(windows)]
    {
        use std::process::Command;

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
            return Ok(before);
        }

        let system32 = std::env::var("SystemRoot")
            .map(|r| PathBuf::from(r).join("System32").join("pnputil.exe"))
            .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\pnputil.exe"));
        let pnputil = if system32.is_file() {
            system32
        } else {
            PathBuf::from("pnputil.exe")
        };

        let verb = if enabled {
            "/enable-device"
        } else {
            "/disable-device"
        };
        let out = Command::new(&pnputil)
            .args([verb, &instance_id])
            .output()?;
        if !out.status.success() {
            bail!(
                "pnputil {verb} failed for {instance_id} (exit {:?}): {} {}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout).trim(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }

        let mut after = inspect_vdd(Some(&instance_id));
        for _ in 0..10 {
            if after.state_known && after.enabled == enabled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
            after = inspect_vdd(Some(&instance_id));
        }
        if !after.state_known || after.enabled != enabled {
            bail!("Windows accepted the request, but the virtual display state did not change.");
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
            return Ok(before);
        }

        let system32 = std::env::var("SystemRoot")
            .map(|r| PathBuf::from(r).join("System32").join("pnputil.exe"))
            .unwrap_or_else(|_| PathBuf::from(r"C:\Windows\System32\pnputil.exe"));
        let pnputil = if system32.is_file() {
            system32
        } else {
            PathBuf::from("pnputil.exe")
        };
        let verb = if enabled {
            "/enable-device"
        } else {
            "/disable-device"
        };
        let params = format!("{verb} \"{instance_id}\"");
        let code = run_elevated_executable(&pnputil, &params, pnputil.parent(), true)?;
        if code != 0 {
            bail!("Elevated pnputil {verb} failed for {instance_id} (exit {code}).");
        }

        let mut after = inspect_vdd(Some(&instance_id));
        for _ in 0..10 {
            if after.state_known && after.enabled == enabled {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(350));
            after = inspect_vdd(Some(&instance_id));
        }
        if !after.state_known || after.enabled != enabled {
            bail!("Windows accepted the request, but the virtual display state did not change.");
        }
        Ok(after)
    }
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
        use std::process::Command;

        let before = inspect_vdd(None);
        if before.installed {
            return Ok(before);
        }

        let (mut inf_path, mut devcon_path, mut settings_path) = find_winget_vdd_assets();
        if inf_path.is_none() || devcon_path.is_none() {
            let args = [
                "install",
                "--id=VirtualDrivers.Virtual-Display-Driver",
                "-e",
                "--version",
                "25.7.23",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ];
            let out = Command::new("winget.exe").args(args).output();
            if let Err(err) = out {
                bail!("Failed to launch winget: {err}");
            }
            let found = find_winget_vdd_assets();
            inf_path = found.0;
            devcon_path = found.1;
            settings_path = found.2;
        }

        let Some(inf) = inf_path else {
            bail!("WinGet did not provide MttVDD.inf; please install Virtual Display Driver from the releases page.");
        };
        let Some(devcon) = devcon_path else {
            bail!("WinGet Virtual Display Driver package is missing devcon.exe.");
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

/// Returns the MttVDD settings directory (`VDDPATH` registry value or `C:\VirtualDisplayDriver`).
pub fn get_vdd_settings_dir() -> PathBuf {
    #[cfg(windows)]
    {
        for subkey in [
            r"SOFTWARE\MttVDD",
            r"SOFTWARE\MikeTheTech\VirtualDisplayDriver",
        ] {
            if let Some(val) = read_hklm_sz(subkey, "VDDPATH") {
                if !val.trim().is_empty() {
                    return PathBuf::from(val.trim());
                }
            }
        }
    }
    PathBuf::from(r"C:\VirtualDisplayDriver")
}

/// Parses `<monitors><count>N</count></monitors>` from `vdd_settings.xml`.
pub fn parse_vdd_monitor_count(xml: &str) -> Option<u32> {
    let monitors_start = xml.find("<monitors>")?;
    let monitors_end = xml[monitors_start..].find("</monitors>")? + monitors_start;
    let section = &xml[monitors_start..monitors_end];
    let count_start = section.find("<count>")? + "<count>".len();
    let count_end = section[count_start..].find("</count>")? + count_start;
    section[count_start..count_end].trim().parse::<u32>().ok()
}

pub fn get_vdd_monitor_count() -> Option<u32> {
    let xml_path = get_vdd_settings_dir().join("vdd_settings.xml");
    let content = fs::read_to_string(xml_path).ok()?;
    parse_vdd_monitor_count(&content)
}

/// Sends a UTF-16LE command to MttVDD's named pipe (`\\.\pipe\MTTVirtualDisplayPipe`).
pub fn send_vdd_pipe_command(command: &str) -> Result<()> {
    #[cfg(not(windows))]
    {
        let _ = command;
        bail!("MTTVirtualDisplayPipe is only available on Windows");
    }
    #[cfg(windows)]
    {
        use std::io::Write;
        let utf16_bytes: Vec<u8> = command
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let mut pipe = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(r"\\.\pipe\MTTVirtualDisplayPipe")?;
        pipe.write_all(&utf16_bytes)?;
        pipe.flush()?;
        Ok(())
    }
}

/// Sets the MttVDD monitor count via `MTTVirtualDisplayPipe` (`SETDISPLAYCOUNT N`).
pub fn set_vdd_monitor_count(target_count: u32) -> Result<()> {
    if target_count > 16 {
        bail!("MttVDD monitor count {target_count} exceeds maximum (16)");
    }
    send_vdd_pipe_command(&format!("SETDISPLAYCOUNT {target_count}"))?;
    for _ in 0..12 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if get_vdd_monitor_count() == Some(target_count) {
            return Ok(());
        }
        if target_count == 0 && !crate::display_topology::has_available_mttvdd_target() {
            return Ok(());
        }
    }
    Ok(())
}

/// Creates an additional MttVDD virtual output (`count + 1`) up to 16 outputs.
pub fn create_vdd_output() -> Result<u32> {
    let info = inspect_vdd(None);
    if !info.installed {
        bail!("driver_required");
    }
    if !info.enabled || !info.state_known {
        bail!("enable_driver");
    }
    let current = get_vdd_monitor_count().ok_or_else(|| anyhow::anyhow!("driver_unavailable"))?;
    if current >= 16 {
        bail!("limit_reached");
    }
    let next = current + 1;
    set_vdd_monitor_count(next)?;
    Ok(next)
}

/// Ensures `(width, height, fps)` is present in a `vdd_settings.xml` file.
/// Respects `<CustomEdid>true</CustomEdid>` and avoids exceeding MttVDD's safe mode table limit.
/// Returns `Ok(true)` if the file was modified.
pub fn ensure_vdd_resolution_in_xml(
    xml_path: &Path,
    width: u32,
    height: u32,
    fps: Option<u32>,
) -> Result<bool> {
    if !xml_path.is_file() {
        return Ok(false);
    }
    let raw = fs::read_to_string(xml_path)?;
    // Strip UTF-8 BOM if present.
    let mut xml = raw.strip_prefix('\u{feff}').unwrap_or(&raw).to_string();
    let lower = xml.to_ascii_lowercase();
    if lower.contains("<customedid>true</customedid>") {
        return Ok(false);
    }

    let mut changed = raw.starts_with('\u{feff}');
    let target_fps = fps.unwrap_or(60).clamp(15, 480);

    // Ensure global refresh rate exists if `<global>` block is present.
    if let Some(global_end) = xml.find("</global>") {
        let global_start = xml[..global_end].rfind("<global>").unwrap_or(0);
        let global_slice = &xml[global_start..global_end];
        let tag = format!("<g_refresh_rate>{target_fps}</g_refresh_rate>");
        if !global_slice.contains(&tag) {
            xml.insert_str(global_end, &format!("  {tag}\n  "));
            changed = true;
        }
    }

    // Ensure resolution entry exists in `<resolutions>`.
    if let Some(res_end) = xml.find("</resolutions>") {
        let res_start = xml[..res_end].rfind("<resolutions>").unwrap_or(0);
        let res_slice = &xml[res_start..res_end];
        let w_tag = format!("<width>{width}</width>");
        let h_tag = format!("<height>{height}</height>");
        let already_present = res_slice
            .split("</resolution>")
            .any(|block| block.contains(&w_tag) && block.contains(&h_tag));
        if !already_present {
            let entry = format!(
                "  <resolution>\n      <width>{width}</width>\n      <height>{height}</height>\n      <refresh_rate>{target_fps}</refresh_rate>\n    </resolution>\n  "
            );
            xml.insert_str(res_end, &entry);
            changed = true;
        }
    }

    if !changed {
        return Ok(false);
    }

    atomic_write(xml_path, xml.as_bytes())?;
    Ok(true)
}

/// Ensures a custom `(width, height, fps)` mode is registered in the host's `vdd_settings.xml`.
pub fn ensure_vdd_custom_mode(width: u32, height: u32, fps: Option<u32>) -> Result<bool> {
    let xml_path = get_vdd_settings_dir().join("vdd_settings.xml");
    ensure_vdd_resolution_in_xml(&xml_path, width, height, fps)
}

/// Ensures curated streaming resolutions and refresh rates (60/90/120/144 Hz) exist in `vdd_settings.xml`.
pub fn ensure_vdd_curated_settings() -> Result<bool> {
    let xml_path = get_vdd_settings_dir().join("vdd_settings.xml");
    if !xml_path.is_file() {
        return Ok(false);
    }
    let mut any_changed = false;
    for (w, h) in [
        (1920, 1080),
        (2560, 1440),
        (2560, 1600),
        (3840, 2160),
        (1280, 720),
    ] {
        if ensure_vdd_resolution_in_xml(&xml_path, w, h, Some(60))? {
            any_changed = true;
        }
    }
    for hz in [60, 90, 120, 144] {
        if ensure_vdd_resolution_in_xml(&xml_path, 1920, 1080, Some(hz))? {
            any_changed = true;
        }
    }
    Ok(any_changed)
}

#[cfg(windows)]
fn read_hklm_sz(subkey: &str, value_name: &str) -> Option<String> {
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

        let is_mttvdd = if hw_ok {
            let hw_str = String::from_utf16_lossy(&hw_buf[..(hw_len as usize / 2).min(hw_buf.len())]);
            let lower = hw_str.to_ascii_lowercase();
            lower.contains(r"root\mttvdd") || lower.contains("mttvdd")
        } else {
            false
        };

        if !is_mttvdd {
            unsafe { RegCloseKey(dev_key) };
            continue;
        }

        let mut display_name = "Virtual Display Driver".to_string();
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
    candidates
        .into_iter()
        .find(|c| c.state_known)
        .unwrap_or_default()
}

/// Copies `vdd_settings.xml` from the driver directory beside `inf_path` into `target_dir`
/// if missing, and upgrades it with curated streaming resolutions/rates.
pub fn provision_vdd_settings_from_dir(inf_path: &Path, target_dir: &Path) -> Result<bool> {
    let target_xml = target_dir.join("vdd_settings.xml");
    if !target_xml.is_file() {
        if let Some(inf_dir) = inf_path.parent() {
            let packaged = inf_dir.join("vdd_settings.xml");
            if packaged.is_file() {
                fs::create_dir_all(target_dir)?;
                fs::copy(&packaged, &target_xml)?;
            }
        }
    }
    if !target_xml.is_file() {
        return Ok(false);
    }
    let mut changed = false;
    for (w, h) in [
        (1920, 1080),
        (2560, 1440),
        (2560, 1600),
        (3840, 2160),
        (1280, 720),
    ] {
        if ensure_vdd_resolution_in_xml(&target_xml, w, h, Some(60))? {
            changed = true;
        }
    }
    for hz in [60, 90, 120, 144] {
        if ensure_vdd_resolution_in_xml(&target_xml, 1920, 1080, Some(hz))? {
            changed = true;
        }
    }
    Ok(changed)
}

#[cfg(windows)]
mod vdd_setup {
    use super::*;
    use std::mem::size_of;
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

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct SpDevinfoData {
        cb_size: u32,
        class_guid: GUID,
        dev_inst: u32,
        reserved: usize,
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

    /// 1:1 port of C# `VirtualDisplaySetup.Install`:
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
                    "SetupCopyOEMInfW failed: {}",
                    std::io::Error::last_os_error()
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
                "DiInstallDevice failed: {}",
                std::io::Error::last_os_error()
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
}

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "2026-01-01T00:00:00Z".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink-vdev-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn classifies_virtual_display_mic_and_speaker_names() {
        assert_eq!(classify_device_name("MttVDD Virtual Display"), Some("vdd"));
        assert_eq!(classify_device_name("IddSampleDriver"), Some("vdd"));
        assert_eq!(classify_device_name("PiuLinkMic Virtual Audio"), Some("mic"));
        assert_eq!(classify_device_name("CABLE Output (VB-Audio)"), Some("mic"));
        assert_eq!(
            classify_device_name("Steam Streaming Speakers"),
            Some("speaker")
        );
        assert_eq!(classify_device_name("NVIDIA GeForce RTX 5090 D"), None);
    }

    #[test]
    fn msi_and_setup_audio_actions_persist_state() {
        let dir = temp_dir("msi");
        let pkg_dir = dir.join("drivers");
        fs::create_dir_all(&pkg_dir).unwrap();
        fs::write(pkg_dir.join("PiuLinkMic.inf"), b"; test inf").unwrap();

        let mgr = VirtualDeviceManager::new(dir.join("vdev.json"), vec![pkg_dir]);
        assert!(mgr.has_mic_package());

        let s1 = mgr.dispatch_flag("--msi-install-display").unwrap();
        assert_eq!(s1.display_phase.as_deref(), Some("installed"));

        let s2 = mgr.dispatch_flag("--msi-rollback-display").unwrap();
        assert_eq!(s2.display_phase.as_deref(), Some("rolled-back"));

        let s3 = mgr.dispatch_flag("--msi-commit-display").unwrap();
        assert_eq!(s3.display_phase.as_deref(), Some("committed"));

        let s4 = mgr.dispatch_flag("--msi-install-microphone").unwrap();
        assert_eq!(s4.microphone_phase.as_deref(), Some("installed"));

        let s5 = mgr.dispatch_flag("--msi-rollback-microphone").unwrap();
        assert_eq!(s5.microphone_phase.as_deref(), Some("rolled-back"));

        let s6 = mgr.dispatch_flag("--msi-commit-microphone").unwrap();
        assert_eq!(s6.microphone_phase.as_deref(), Some("committed"));

        let s7 = mgr.dispatch_flag("--save-setup-audio").unwrap();
        assert!(!s7.saved_audio_snapshot.as_ref().unwrap().restored);

        let s8 = mgr.dispatch_flag("--restore-setup-audio").unwrap();
        assert!(s8.saved_audio_snapshot.as_ref().unwrap().restored);

        assert!(mgr.dispatch_flag("--unknown-flag").is_err());

        let status = mgr.probe();
        assert!(status.mic_has_package);
        assert!(!status.vdd_status.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn vdd_instance_id_allowlist_and_xml_helpers_work() {
        assert!(is_allowed_vdd_instance_id(r"ROOT\DISPLAY\0000"));
        assert!(is_allowed_vdd_instance_id(r"root\display\PIULINK_VDD.1"));
        assert!(!is_allowed_vdd_instance_id(r"PCI\VEN_10DE\0000"));
        assert!(!is_allowed_vdd_instance_id(r"ROOT\DISPLAY\0000; calc.exe"));
        assert!(!is_allowed_vdd_instance_id(r"ROOT\DISPLAY\"));

        let sample_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<vdd_settings>
  <monitors>
    <count>1</count>
  </monitors>
  <global>
    <g_refresh_rate>60</g_refresh_rate>
  </global>
  <resolutions>
    <resolution>
      <width>1920</width>
      <height>1080</height>
      <refresh_rate>60</refresh_rate>
    </resolution>
  </resolutions>
</vdd_settings>"#;
        assert_eq!(parse_vdd_monitor_count(sample_xml), Some(1));
        assert_eq!(parse_vdd_monitor_count("<vdd_settings/>"), None);

        let dir = temp_dir("vdd-xml");
        let xml_path = dir.join("vdd_settings.xml");
        fs::write(&xml_path, sample_xml).unwrap();

        // Adding an already-present resolution + rate is a no-op.
        assert!(!ensure_vdd_resolution_in_xml(&xml_path, 1920, 1080, Some(60)).unwrap());

        // Adding a custom resolution + rate updates XML.
        assert!(ensure_vdd_resolution_in_xml(&xml_path, 2560, 1600, Some(120)).unwrap());
        let updated = fs::read_to_string(&xml_path).unwrap();
        assert!(updated.contains("<width>2560</width>"));
        assert!(updated.contains("<height>1600</height>"));
        assert!(updated.contains("<g_refresh_rate>120</g_refresh_rate>"));

        // Second call for same custom resolution is a no-op.
        assert!(!ensure_vdd_resolution_in_xml(&xml_path, 2560, 1600, Some(120)).unwrap());

        // CustomEdid=true must not be modified.
        let custom_edid_xml = "<vdd_settings><options><CustomEdid>true</CustomEdid></options><resolutions></resolutions></vdd_settings>";
        fs::write(&xml_path, custom_edid_xml).unwrap();
        assert!(!ensure_vdd_resolution_in_xml(&xml_path, 3840, 2160, Some(144)).unwrap());

        // Limit > 16 must fail immediately.
        assert!(set_vdd_monitor_count(17).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn provision_vdd_settings_copies_and_upgrades_from_driver_dir() {
        let dir = temp_dir("vdd-provision");
        let driver_dir = dir.join("drivers").join("display");
        let target_dir = dir.join("vdd_target");
        fs::create_dir_all(&driver_dir).unwrap();
        let inf = driver_dir.join("MttVDD.inf");
        fs::write(&inf, "; inf").unwrap();
        fs::write(
            driver_dir.join("vdd_settings.xml"),
            "<vdd_settings><monitors><count>1</count></monitors><global></global><resolutions></resolutions></vdd_settings>",
        )
        .unwrap();

        assert!(provision_vdd_settings_from_dir(&inf, &target_dir).unwrap());
        let provisioned = fs::read_to_string(target_dir.join("vdd_settings.xml")).unwrap();
        assert!(provisioned.contains("<width>1920</width>"));
        assert!(provisioned.contains("<width>2560</width>"));
        assert!(provisioned.contains("<g_refresh_rate>120</g_refresh_rate>"));

        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            use std::mem::size_of;
            assert_eq!(size_of::<vdd_setup::SpDevinfoData>(), 32);
            assert_eq!(size_of::<vdd_setup::SpDevinstallParamsW>(), 584);
            assert_eq!(size_of::<vdd_setup::SpDrvinfoDataW>(), 1568);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
