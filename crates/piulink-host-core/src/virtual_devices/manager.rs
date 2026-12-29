use super::probe::{
    probe_virtual_devices_registry, query_default_audio_endpoints, restore_default_audio_endpoints,
};
use super::vdd::inspect_vdd;
#[cfg(windows)]
use super::mic_setup;
#[cfg(windows)]
use super::vdd_setup;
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
    #[serde(default)]
    pub speaker_has_package: bool,
    #[serde(default)]
    pub speaker_status: String,
    pub speaker_devices: Vec<String>,
    #[serde(default)]
    pub vigembus_installed: bool,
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
            speaker_has_package: false,
            speaker_status: "Not installed".to_string(),
            speaker_devices: Vec::new(),
            vigembus_installed: false,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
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
                || dir.join("microphone").join("PiuLinkMic.inf").is_file()
                || dir.join("vbaudio_cable.inf").is_file()
        })
    }

    pub fn has_speaker_package(&self) -> bool {
        self.driver_search_dirs.iter().any(|dir| {
            dir.join("speaker").join("PiuLinkSpeaker.inf").is_file()
                || dir.join("speaker").join("SteamStreamingSpeakers.inf").is_file()
                || dir.join("PiuLinkSpeaker.inf").is_file()
                || dir.join("vbaudio_cable.inf").is_file()
        })
    }

    pub fn has_display_package(&self) -> bool {
        self.driver_search_dirs.iter().any(|dir| {
            dir.join("display").join("MttVDD.inf").is_file()
                || dir.join("MttVDD.inf").is_file()
                || dir.join("display").join("PiuLinkDisplay.inf").is_file()
                || dir.join("PiuLinkDisplay.inf").is_file()
        })
    }

    /// Probes Windows registry (PowerShell-free) for installed virtual displays, mics, and speakers.
    pub fn probe(&self) -> VirtualDeviceStatus {
        let probed = probe_virtual_devices_registry();
        let vdd_info = inspect_vdd(None);
        let mic_has_package = self.has_mic_package();
        let speaker_has_package = self.has_speaker_package();
        let vdd_installed = vdd_info.installed || !probed.vdd_devices.is_empty();
        let vdd_enabled = vdd_info.installed && vdd_info.enabled;
        let detected_wasapi_mic = crate::microphone::detected_wasapi_virtual_microphone_name();
        let mic_ready = detected_wasapi_mic.is_some();
        let speaker_ready = !probed.speaker_devices.is_empty();

        let vdd_devices = if vdd_info.installed {
            vec![vdd_info.display_name.clone()]
        } else if !probed.vdd_devices.is_empty() {
            probed.vdd_devices.clone()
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
        let mut mic_devices = probed.mic_devices;
        let mic_status = if let Some(ref name) = detected_wasapi_mic {
            if !name.is_empty() && !mic_devices.iter().any(|d| d.eq_ignore_ascii_case(name)) {
                mic_devices.insert(0, name.clone());
            }
            if name.is_empty() {
                "已就绪 · PiuLink 已识别 (WASAPI 虚拟麦克风)".to_string()
            } else {
                format!("已就绪 · PiuLink 已识别：{name}")
            }
        } else if !mic_devices.is_empty() {
            format!(
                "已安装驱动但 PiuLink 暂未识别到活跃端点（{}），请重启电脑或在声音设置中启用设备",
                mic_devices.join(", ")
            )
        } else if mic_has_package {
            "驱动包已就绪（未安装）".to_string()
        } else {
            "未安装".to_string()
        };

        let speaker_status = if !probed.speaker_devices.is_empty() {
            format!("Ready ({})", probed.speaker_devices.join(", "))
        } else if speaker_has_package {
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
            mic_devices,
            speaker_ready,
            speaker_has_package,
            speaker_status,
            speaker_devices: probed.speaker_devices,
            vigembus_installed: super::probe::vigembus_installed(),
        }
    }

    fn save_state_with_machine_mirror(
        &self,
        state: &VirtualDeviceInstallState,
        mirror_programdata: bool,
    ) -> Result<()> {
        self.save_state(state)?;
        #[cfg(windows)]
        if mirror_programdata {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if let Some(pd) = std::env::var_os("ProgramData").map(PathBuf::from) {
                let dir = pd.join("PiuLink");
                let pd_safe = fs::symlink_metadata(&pd)
                    .is_ok_and(|m| (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0);
                if pd_safe {
                    let _ = fs::create_dir_all(&dir);
                    let dir_safe = fs::symlink_metadata(&dir).is_ok_and(|m| {
                        m.is_dir() && (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0
                    });
                    let target = dir.join("virtual-devices-state.json");
                    let target_safe = match fs::symlink_metadata(&target) {
                        Ok(m) => {
                            m.is_file()
                                && (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0
                        }
                        Err(_) => true,
                    };
                    if dir_safe && target_safe && target != self.state_path {
                        if let Ok(bytes) = serde_json::to_vec_pretty(state) {
                            let _ = atomic_write(&target, &bytes);
                        }
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = mirror_programdata;
        Ok(())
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
        let mut state = self.load_state();
        let now = now_rfc3339();
        if real_os {
            if let Err(err) = self.execute_real_msi_driver_action(action) {
                let err_msg = format!("{}: {err:#}", action.flag_name());
                match action {
                    MsiDeviceAction::InstallDisplay
                    | MsiDeviceAction::RollbackDisplay
                    | MsiDeviceAction::CommitDisplay => {
                        state.display_phase = Some("failed".to_string());
                        state.display_error = Some(err_msg.clone());
                    }
                    MsiDeviceAction::InstallMicrophone
                    | MsiDeviceAction::RollbackMicrophone
                    | MsiDeviceAction::CommitMicrophone => {
                        state.microphone_phase = Some("failed".to_string());
                        state.microphone_error = Some(err_msg.clone());
                    }
                    MsiDeviceAction::InstallSpeaker
                    | MsiDeviceAction::RollbackSpeaker
                    | MsiDeviceAction::CommitSpeaker => {
                        state.speaker_phase = Some("failed".to_string());
                        state.speaker_error = Some(err_msg.clone());
                    }
                }
                state.last_error = Some(err_msg);
                state.last_action = Some(action.flag_name().to_string());
                state.updated_at = Some(now);
                let _ = self.save_state_with_machine_mirror(&state, true);
                return Err(err);
            }
        }
        match action {
            MsiDeviceAction::InstallDisplay => {
                state.display_phase = Some("installed".to_string());
                state.display_error = None;
            }
            MsiDeviceAction::RollbackDisplay => {
                state.display_phase = Some("rolled-back".to_string());
                state.display_error = None;
            }
            MsiDeviceAction::CommitDisplay => {
                state.display_phase = Some("committed".to_string());
                state.display_error = None;
            }
            MsiDeviceAction::InstallMicrophone => {
                state.microphone_phase = Some("installed".to_string());
                state.microphone_error = None;
            }
            MsiDeviceAction::RollbackMicrophone => {
                state.microphone_phase = Some("rolled-back".to_string());
                state.microphone_error = None;
            }
            MsiDeviceAction::CommitMicrophone => {
                state.microphone_phase = Some("committed".to_string());
                state.microphone_error = None;
            }
            MsiDeviceAction::InstallSpeaker => {
                state.speaker_phase = Some("installed".to_string());
                state.speaker_error = None;
            }
            MsiDeviceAction::RollbackSpeaker => {
                state.speaker_phase = Some("rolled-back".to_string());
                state.speaker_error = None;
            }
            MsiDeviceAction::CommitSpeaker => {
                state.speaker_phase = Some("committed".to_string());
                state.speaker_error = None;
            }
        }
        state.last_error = state
            .display_error
            .clone()
            .or_else(|| state.microphone_error.clone())
            .or_else(|| state.speaker_error.clone());
        state.last_action = Some(action.flag_name().to_string());
        state.updated_at = Some(now);
        self.save_state_with_machine_mirror(&state, real_os)?;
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
            use std::os::windows::process::CommandExt;
            use std::process::Command;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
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
                    .creation_flags(CREATE_NO_WINDOW)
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
                    ]) {
                        mic_setup::install_piulink_virtual_microphone(&inf)?;
                    } else if let Some(inf) = self.find_inf(&["vbaudio_cable.inf"]) {
                        run_pnputil_install(inf, "microphone")?;
                    }
                }
                MsiDeviceAction::RollbackMicrophone => {
                    mic_setup::rollback_piulink_virtual_microphone()?;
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
                        .creation_flags(CREATE_NO_WINDOW)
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


/// Classifies a Windows PnP / driver description string into a PiuLink-supported
/// virtual display (MttVDD / PiuLink Virtual Display), mic, or speaker.
pub fn classify_device_name(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if !lower.contains("gameviewer")
        && (lower.contains("mttvdd")
            || lower.contains("iddsampledriver")
            || lower.contains("piulink virtual display")
            || lower.contains("virtual display driver")
            || lower.contains("vdd by mtt")
            || lower.contains("mtt1337")
            || lower.contains("mikethetech"))
    {
        return Some("vdd");
    }
    if lower.contains("piulinkmic")
        || lower.contains("piulink virtual mic")
        || lower.contains("cable output")
        || lower.contains("vb-audio virtual cable")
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

fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "2026-01-01T00:00:00Z".to_string())
}
