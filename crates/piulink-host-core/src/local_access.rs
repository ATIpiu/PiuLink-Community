//! Windows Named Pipe LocalAccess server & client.
//!
//! Protocol matches `apps/windows-client/rust-client/src/settings/access.rs`:
//! - Default pipe name: `ATIPiuLabs.PiuLink.Host.LocalAccess.v1`
//!   (`\\.\pipe\ATIPiuLabs.PiuLink.Host.LocalAccess.v1`)
//! - Framing: 4-byte little-endian unsigned length prefix + UTF-8 JSON payload.
//! - Request: `WireRequest` (`version: 1`, `command`, optional parameters)
//! - Reply: `WireReply` (`version: 1`, `state: Option<WireState>`, `error: Option<String>`)

use crate::access_authority::{
    ApprovalRequest, AuthorizedDevice, DeviceAccessAuthority, DeviceOutcome,
};
use crate::config::{HostConfig, HostPreferences};
use crate::diagnostics::{detect_lan_ipv4, probe_tailscale, HostDiagnosticsService};
use crate::file_transfer::{
    send_file_to_paired_peers, send_text_to_paired_peers, FileTransferConfig, FileTransferManager,
    StagedFileEntry,
};
use crate::invite_bridge::PreloginInviteBridge;
use crate::models::{ComponentState, HostSnapshot};
use crate::official_links::VIRTUAL_DISPLAY_DRIVER_RELEASES;
use crate::recovery::DisplayRecoveryJournal;
use crate::ssh::{SshAuthorizedKey, SshManager, SshServerStatus};
use crate::virtual_devices::{VirtualDeviceManager, VirtualDeviceStatus};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

pub const DEFAULT_PIPE_NAME: &str = "ATIPiuLabs.PiuLink.Host.LocalAccess.v1";
pub const MAX_REQUEST_BYTES: usize = 16 * 1024;
pub const MAX_REPLY_BYTES: usize = 96 * 1024;
const MAX_APPROVAL_LABEL_UTF16: usize = 140;

/// Redacted view of `FileTransferConfig` returned over LocalAccess IPC.
/// Never exposes the raw bearer token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactedFileTransferConfig {
    pub inbox_dir: String,
    pub listen_port: u16,
    pub token_configured: bool,
    pub token_rotated_at: String,
    pub max_file_size_mb: u64,
}

impl From<&FileTransferConfig> for RedactedFileTransferConfig {
    fn from(cfg: &FileTransferConfig) -> Self {
        Self {
            inbox_dir: cfg.inbox_dir.clone(),
            listen_port: cfg.listen_port,
            token_configured: !cfg.token.is_empty(),
            token_rotated_at: cfg.token_rotated_at.clone(),
            max_file_size_mb: cfg.max_file_size_mb,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRequest {
    pub version: u32,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_password: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pref_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pref_value: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_inbox: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_trusted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub send_files: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_text_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rendezvous_servers: Option<Vec<String>>,
}

impl WireRequest {
    pub fn simple(command: impl Into<String>) -> Self {
        Self {
            version: 1,
            command: command.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageOption {
    pub code: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Languages {
    pub selected: String,
    pub options: Vec<LanguageOption>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireState {
    pub ready: bool,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalRequest>,
    pub invitation_presentations: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub languages: Option<Languages>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub devices: Option<Vec<AuthorizedDevice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_outcome: Option<DeviceOutcome>,
    pub has_password: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_password: Option<String>,
    pub public_enabled: bool,
    pub host_port: u16,
    pub addresses: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_fingerprint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorized_device_count: Option<u32>,
    pub auto_start: bool,
    pub silent_start: bool,
    pub recover_windows: bool,
    pub session_guardian: bool,
    pub vdd_installed: bool,
    pub vdd_enabled: bool,
    pub vdd_status: String,
    pub mic_ready: bool,
    pub mic_has_package: bool,
    pub mic_status: String,
    pub tailscale_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailscale_ip: Option<String>,
    pub ssh_running: bool,
    pub ssh_status: String,
    pub ssh_username: String,
    pub ssh_port: u16,
    pub active_stream_count: u32,
    pub companion_listening: bool,
    pub file_transfer_listening: bool,
    pub file_inbox: String,
    #[serde(default)]
    pub rendezvous_servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireReply {
    pub version: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<WireState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub virtual_devices: Option<VirtualDeviceStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_keys: Option<Vec<SshAuthorizedKey>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_transfer: Option<RedactedFileTransferConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staged_files: Option<Vec<StagedFileEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<HostSnapshot>,
}

impl WireReply {
    pub fn ok(state: WireState) -> Self {
        Self {
            version: 1,
            state: Some(state),
            error: None,
            action_message: None,
            virtual_devices: None,
            ssh_keys: None,
            file_transfer: None,
            staged_files: None,
            diagnostics: None,
        }
    }

    pub fn ok_with_message(state: WireState, message: impl Into<String>) -> Self {
        let mut r = Self::ok(state);
        r.action_message = Some(message.into());
        r
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            version: 1,
            state: None,
            error: Some(message.into()),
            action_message: None,
            virtual_devices: None,
            ssh_keys: None,
            file_transfer: None,
            staged_files: None,
            diagnostics: None,
        }
    }
}

pub struct HostRuntimeState {
    pub config: HostConfig,
    pub preferences: HostPreferences,
    pub authority: Arc<Mutex<DeviceAccessAuthority>>,
    pub recovery: DisplayRecoveryJournal,
    pub virtual_devices: VirtualDeviceManager,
    pub ssh: SshManager,
    pub file_transfer: FileTransferManager,
    pub invite_bridge: Option<PreloginInviteBridge>,
    pub cached_vdev: VirtualDeviceStatus,
    pub cached_ssh: SshServerStatus,
    pub cached_tailscale_ready: bool,
    pub cached_tailscale_ip: Option<String>,
    pub allow_shell_launch: bool,
    pub allow_registry_autostart: bool,
    pub companion_listening: bool,
    pub file_transfer_listening: bool,
    pub active_stream_count: u32,
    pub headless: bool,
    pub shutdown_requested: Arc<AtomicBool>,
    pub open_console_requested: Arc<AtomicBool>,
}

impl HostRuntimeState {
    pub fn new(
        config: HostConfig,
        authority: DeviceAccessAuthority,
        recovery: DisplayRecoveryJournal,
        shutdown_requested: Arc<AtomicBool>,
    ) -> Self {
        Self::new_shared(
            config,
            Arc::new(Mutex::new(authority)),
            recovery,
            shutdown_requested,
        )
    }

    pub fn new_shared(
        config: HostConfig,
        authority: Arc<Mutex<DeviceAccessAuthority>>,
        recovery: DisplayRecoveryJournal,
        shutdown_requested: Arc<AtomicBool>,
    ) -> Self {
        let root = config.root_dir.clone();
        let preferences = config.load_preferences();
        let virtual_devices = VirtualDeviceManager::new(
            root.join("virtual-devices-state.json"),
            vec![root.join("drivers")],
        );
        let ssh = SshManager::new(
            root.join("ssh").join("authorized_keys"),
            root.join("ssh").join("sshd_config"),
        );
        let file_transfer = FileTransferManager::new(
            root.join("file-transfer.json"),
            root.join("staging"),
        );
        let cached_vdev = virtual_devices.probe();
        let cached_ssh = ssh.probe_status();
        let (ts_health, cached_tailscale_ip) = probe_tailscale();
        let cached_tailscale_ready = ts_health.state == ComponentState::Ready;
        Self {
            config,
            preferences,
            authority,
            recovery,
            virtual_devices,
            ssh,
            file_transfer,
            invite_bridge: None,
            cached_vdev,
            cached_ssh,
            cached_tailscale_ready,
            cached_tailscale_ip,
            allow_shell_launch: false,
            allow_registry_autostart: false,
            companion_listening: false,
            file_transfer_listening: false,
            active_stream_count: 0,
            headless: true,
            shutdown_requested,
            open_console_requested: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn refresh_probes(&mut self) {
        self.cached_vdev = self.virtual_devices.probe();
        self.cached_ssh = self.ssh.probe_status();
        let (ts_health, ts_ip) = probe_tailscale();
        self.cached_tailscale_ready = ts_health.state == ComponentState::Ready;
        self.cached_tailscale_ip = ts_ip;
        if self.allow_shell_launch {
            let admin_port = self.config.derived_ports().admin;
            if let Ok(st) = crate::stream_admin::get_stream_state_on_port(admin_port, None) {
                self.active_stream_count = st.active_streams;
            }
        }
    }

    fn lock_authority(&self) -> std::sync::MutexGuard<'_, DeviceAccessAuthority> {
        self.authority.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn sync_invite_bridge(&self) {
        if let Some(bridge) = &self.invite_bridge {
            let auth = self.lock_authority();
            let _ = bridge.publish(
                &auth.host_id().to_string(),
                auth.host_fingerprint(),
                auth.invite_link(),
            );
        }
    }

    /// Requires a host password to be configured AND explicitly supplied and verified.
    /// Used when granting permanent device trust (`trustDevice`, `registerDevice(trusted=true)`).
    fn require_verified_password(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if !auth.has_password() {
            return Err("Host password is required for this operation.".to_string());
        }
        let Some(pwd) = provided.filter(|p| !p.is_empty()) else {
            return Err("Host password is required for this operation.".to_string());
        };
        auth.verify_password_checked(pwd)
    }

    /// Requires a host password to be configured before exposing the host via
    /// public/P2P invite or granting trust to a device. If a password is supplied
    /// in the request, it is also verified against the configured host password.
    fn require_password_for_remote_exposure(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if !auth.has_password() {
            return Err("Host password is required for this operation.".to_string());
        }
        if let Some(pwd) = provided.filter(|p| !p.is_empty()) {
            auth.verify_password_checked(pwd)?;
        }
        Ok(())
    }

    /// For local same-user settings and actions: never blocks when no host password
    /// is configured or when invoked locally without a password, but still rejects
    /// an explicitly supplied wrong password.
    fn verify_optional_local_password(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if auth.has_password() {
            if let Some(pwd) = provided.filter(|p| !p.is_empty()) {
                auth.verify_password_checked(pwd)?;
            }
        }
        Ok(())
    }

    pub fn snapshot_state(
        &self,
        include_languages: bool,
        include_devices: bool,
        device_outcome: Option<DeviceOutcome>,
        reveal_password: bool,
    ) -> WireState {
        let (
            enabled,
            link,
            devices,
            current_password,
            approval,
            invitation_presentations,
            has_password,
            host_fingerprint,
            authorized_device_count,
            rendezvous_servers,
        ) = {
            let auth = self.lock_authority();
            let enabled = auth.invite_enabled();
            let link = if enabled {
                auth.invite_link().map(ToOwned::to_owned)
            } else {
                None
            };
            let devices = if include_devices {
                Some(auth.devices().to_vec())
            } else {
                None
            };
            let current_password = if reveal_password {
                auth.reveal_password().map(|z| (*z).clone())
            } else {
                None
            };
            (
                enabled,
                link,
                devices,
                current_password,
                auth.pending_approval(),
                auth.invitation_presentations(),
                auth.has_password(),
                Some(auth.host_fingerprint().to_string()),
                Some(auth.devices().len() as u32),
                auth.rendezvous_servers(),
            )
        };
        let languages = if include_languages {
            Some(Languages {
                selected: self.preferences.language.clone(),
                options: supported_languages(),
            })
        } else {
            None
        };

        let vdd_enabled = self.cached_vdev.vdd_enabled;
        let vdd_status = self.cached_vdev.vdd_status.clone();
        let mic_ready = self.cached_vdev.mic_ready;
        let mic_status = self.cached_vdev.mic_status.clone();
        let ssh_running = self.cached_ssh.running;
        let ssh_status = self.cached_ssh.status.clone();

        WireState {
            ready: true,
            enabled,
            link,
            approval,
            invitation_presentations,
            languages,
            devices,
            device_outcome,
            has_password,
            current_password,
            public_enabled: self.preferences.public_enabled,
            host_port: self.config.get_configured_http_port(),
            addresses: detect_lan_ipv4(),
            host_fingerprint,
            authorized_device_count,
            auto_start: self.preferences.auto_start,
            silent_start: self.preferences.silent_start,
            recover_windows: self.preferences.recover_windows,
            session_guardian: self.preferences.session_guardian,
            vdd_installed: self.cached_vdev.vdd_installed,
            vdd_enabled,
            vdd_status,
            mic_ready,
            mic_has_package: self.cached_vdev.mic_has_package,
            mic_status,
            tailscale_ready: self.cached_tailscale_ready,
            tailscale_ip: self.cached_tailscale_ip.clone(),
            ssh_running,
            ssh_status,
            ssh_username: self.cached_ssh.username.clone(),
            ssh_port: self.cached_ssh.port,
            active_stream_count: self.active_stream_count,
            companion_listening: self.companion_listening,
            file_transfer_listening: self.file_transfer_listening,
            file_inbox: self.preferences.file_inbox.clone(),
            rendezvous_servers,
        }
    }

    pub fn handle_request(&mut self, req: WireRequest) -> WireReply {
        if req.version != 1 {
            return WireReply::err("Unsupported LocalAccess protocol version.");
        }
        self.lock_authority().reload_from_disk();

        match req.command.as_str() {
            "status" => WireReply::ok(self.snapshot_state(false, false, None, false)),
            "revealPassword" => {
                if !self.lock_authority().has_password() {
                    return WireReply::err("No host password is configured.");
                }
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                if self.lock_authority().reveal_password().is_none() {
                    return WireReply::err(
                        "Host password is not available in plaintext; set a new password to change it.",
                    );
                }
                WireReply::ok(self.snapshot_state(false, false, None, true))
            }
            "language" => WireReply::ok(self.snapshot_state(true, false, None, false)),
            "setLanguage" => {
                let Some(code) = req.language_code.as_deref() else {
                    return WireReply::err("Missing languageCode.");
                };
                let Some(canonical) = supported_languages()
                    .into_iter()
                    .find(|opt| opt.code.eq_ignore_ascii_case(code))
                else {
                    return WireReply::err("Unsupported language code.");
                };
                self.preferences.language = canonical.code;
                if let Err(err) = self.config.save_preferences(&self.preferences) {
                    return WireReply::err(format!("Failed to save language: {err}"));
                }
                WireReply::ok(self.snapshot_state(true, false, None, false))
            }
            "devices" => WireReply::ok(self.snapshot_state(false, true, None, false)),
            "registerDevice" => {
                let Some(fp) = req.device_fingerprint.as_deref() else {
                    return WireReply::err("Missing deviceFingerprint.");
                };
                let name = req.name.as_deref().unwrap_or("Remote Device");
                let trusted = req.device_trusted.unwrap_or(false);
                if trusted {
                    if let Err(err) =
                        self.require_verified_password(req.password.as_deref())
                    {
                        return WireReply::err(err);
                    }
                }
                if let Err(err) = self.lock_authority().register_device(fp, name, trusted) {
                    return WireReply::err(err.to_string());
                }
                WireReply::ok(self.snapshot_state(
                    false,
                    true,
                    Some(DeviceOutcome::Changed),
                    false,
                ))
            }
            "trustDevice" | "revokeDeviceTrust" | "removeDevice" => {
                if req.command == "trustDevice" {
                    if let Err(err) =
                        self.require_verified_password(req.password.as_deref())
                    {
                        return WireReply::err(err);
                    }
                } else if let Err(err) =
                    self.verify_optional_local_password(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                let Some(fp) = req.device_fingerprint.as_deref() else {
                    return WireReply::err("Missing deviceFingerprint.");
                };
                let outcome = {
                    let mut auth = self.lock_authority();
                    match req.command.as_str() {
                        "trustDevice" => auth.trust_device(fp, true),
                        "revokeDeviceTrust" => auth.trust_device(fp, false),
                        "removeDevice" => auth.remove_device(fp),
                        _ => unreachable!(),
                    }
                };
                match outcome {
                    Ok(out) => WireReply::ok(self.snapshot_state(false, true, Some(out), false)),
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "setPublic" => {
                let Some(enabled) = req.public_enabled else {
                    return WireReply::err("Missing publicEnabled.");
                };
                if enabled {
                    if let Err(err) =
                        self.require_password_for_remote_exposure(req.password.as_deref())
                    {
                        return WireReply::err(err);
                    }
                } else if let Err(err) =
                    self.verify_optional_local_password(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                self.preferences.public_enabled = enabled;
                if let Err(err) = self.config.save_preferences(&self.preferences) {
                    return WireReply::err(err.to_string());
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "setPassword" => {
                let Some(new_pwd) = req.new_password.as_deref() else {
                    return WireReply::err("Missing newPassword.");
                };
                let res = {
                    let mut auth = self.lock_authority();
                    match req.password.as_deref().filter(|p| !p.is_empty()) {
                        Some(cur) => auth.set_password(Some(cur), new_pwd),
                        None => auth.set_password_local(new_pwd),
                    }
                };
                if let Err(err) = res {
                    return WireReply::err(err.to_string());
                }
                // Resetting or changing the host password must disconnect any active stream session.
                if self.allow_shell_launch {
                    let admin_port = self.config.derived_ports().admin;
                    let _ = crate::stream_admin::close_active_app(Some(admin_port), None);
                }
                self.active_stream_count = 0;
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "clearPassword" => {
                {
                    let mut auth = self.lock_authority();
                    if let Err(err) = auth.clear_password(req.password.as_deref()) {
                        return WireReply::err(err.to_string());
                    }
                    let _ = auth.disable_invite();
                }
                self.sync_invite_bridge();
                if self.preferences.public_enabled {
                    self.preferences.public_enabled = false;
                    if let Err(err) = self.config.save_preferences(&self.preferences) {
                        return WireReply::err(err.to_string());
                    }
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "setHostPort" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let port = req.host_port.filter(|p| *p != 0);
                if let Err(err) = self.config.set_configured_http_port(port) {
                    return WireReply::err(err.to_string());
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "setHostPref" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let (Some(name), Some(value)) = (req.pref_name.as_deref(), req.pref_value) else {
                    return WireReply::err("Missing prefName or prefValue.");
                };
                match name {
                    "autoStart" => {
                        if self.allow_registry_autostart {
                            let cmd = autostart_command_line();
                            if let Err(err) =
                                set_windows_autostart(AUTOSTART_VALUE_NAME, value, &cmd)
                            {
                                return WireReply::err(format!(
                                    "Failed to update Windows startup entry: {err}"
                                ));
                            }
                        }
                        self.preferences.auto_start = value;
                    }
                    "silentStart" => self.preferences.silent_start = value,
                    "recoverWindows" => self.preferences.recover_windows = value,
                    "sessionGuardian" => self.preferences.session_guardian = value,
                    "exclusiveDisplay" => {
                        self.preferences.exclusive_display = value;
                    }
                    "smartDisplay" => {
                        self.preferences.smart_display = value;
                        self.preferences.recover_windows = value;
                    }
                    "staticLowHz" => {
                        self.preferences.static_low_hz = value;
                    }
                    other => return WireReply::err(format!("Unknown preference: {other}")),
                }
                if let Err(err) = self.config.save_preferences(&self.preferences) {
                    return WireReply::err(err.to_string());
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "enableInvite" => {
                if let Err(err) =
                    self.require_password_for_remote_exposure(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                let res = self.lock_authority().enable_invite();
                match res {
                    Ok(_) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "rotateInvite" => {
                if let Err(err) =
                    self.require_password_for_remote_exposure(req.password.as_deref())
                {
                    return WireReply::err(err);
                }
                let res = self.lock_authority().rotate_invite();
                match res {
                    Ok(_) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "disableInvite" => {
                let res = self.lock_authority().disable_invite();
                match res {
                    Ok(()) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "setRendezvousServers" => {
                let servers = req.rendezvous_servers.unwrap_or_default();
                let res = self.lock_authority().set_rendezvous_servers(servers);
                match res {
                    Ok(_) => {
                        self.sync_invite_bridge();
                        WireReply::ok(self.snapshot_state(false, false, None, false))
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "createApproval" => {
                let raw_label = req
                    .approval_label
                    .as_deref()
                    .or(req.name.as_deref())
                    .unwrap_or("Incoming Device Request");
                let label = raw_label.trim();
                if label.is_empty()
                    || label.encode_utf16().count() > MAX_APPROVAL_LABEL_UTF16
                    || label.chars().any(char::is_control)
                {
                    return WireReply::err(
                        "Invalid approval label (must be 1..=140 UTF-16 code units without control characters).",
                    );
                }
                self.lock_authority().set_pending_approval(label);
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "approve" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(id_str) = req.approval.as_deref() else {
                    return WireReply::err("Missing approval id.");
                };
                let Ok(id) = Uuid::parse_str(id_str) else {
                    return WireReply::err("Invalid approval id.");
                };
                if !self.lock_authority().approve(id) {
                    return WireReply::err("No matching pending approval.");
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "rejectApproval" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(id_str) = req.approval.as_deref() else {
                    return WireReply::err("Missing approval id.");
                };
                let Ok(id) = Uuid::parse_str(id_str) else {
                    return WireReply::err("Invalid approval id.");
                };
                if !self.lock_authority().reject_approval(id) {
                    return WireReply::err("No matching pending approval.");
                }
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            "virtualDevices" => {
                let vdev = self.virtual_devices.probe();
                self.cached_vdev = vdev.clone();
                let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                reply.virtual_devices = Some(vdev);
                reply
            }
            "sshKeys" => match self.ssh.list_keys() {
                Ok(keys) => {
                    let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                    reply.ssh_keys = Some(keys);
                    reply
                }
                Err(err) => WireReply::err(err.to_string()),
            },
            "addSshKey" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(key) = req.ssh_key.as_deref() else {
                    return WireReply::err("Missing sshKey.");
                };
                if let Err(err) = self.ssh.add_key(key) {
                    return WireReply::err(err.to_string());
                }
                match self.ssh.list_keys() {
                    Ok(keys) => {
                        let mut reply =
                            WireReply::ok(self.snapshot_state(false, false, None, false));
                        reply.ssh_keys = Some(keys);
                        reply
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "removeSshKey" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(key) = req.ssh_key.as_deref() else {
                    return WireReply::err("Missing sshKey.");
                };
                match self.ssh.remove_key(key) {
                    Ok(true) => match self.ssh.list_keys() {
                        Ok(keys) => {
                            let mut reply =
                                WireReply::ok(self.snapshot_state(false, false, None, false));
                            reply.ssh_keys = Some(keys);
                            reply
                        }
                        Err(err) => WireReply::err(err.to_string()),
                    },
                    Ok(false) => WireReply::err("SSH key not found."),
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "fileTransferConfig" => match self.file_transfer.load_or_create() {
                Ok(cfg) => {
                    let staged = self.file_transfer.list_staged_files().unwrap_or_default();
                    let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                    reply.file_transfer = Some(RedactedFileTransferConfig::from(&cfg));
                    reply.staged_files = Some(staged);
                    reply
                }
                Err(err) => WireReply::err(err.to_string()),
            },
            "setFileInbox" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                let Some(dir) = req.file_inbox.as_deref() else {
                    return WireReply::err("Missing fileInbox.");
                };
                match self.file_transfer.set_inbox_dir(&PathBuf::from(dir)) {
                    Ok(cfg) => {
                        self.preferences.file_inbox = cfg.inbox_dir.clone();
                        let _ = self.config.save_preferences(&self.preferences);
                        let mut reply =
                            WireReply::ok(self.snapshot_state(false, false, None, false));
                        reply.file_transfer = Some(RedactedFileTransferConfig::from(&cfg));
                        reply
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "rotateFileToken" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                match self.file_transfer.rotate_token() {
                    Ok(cfg) => {
                        let mut reply =
                            WireReply::ok(self.snapshot_state(false, false, None, false));
                        reply.file_transfer = Some(RedactedFileTransferConfig::from(&cfg));
                        reply
                    }
                    Err(err) => WireReply::err(err.to_string()),
                }
            }
            "sendFiles" => {
                let Some(paths) = req.send_files.as_ref().filter(|p| !p.is_empty()) else {
                    return WireReply::err("Missing sendFiles.");
                };
                let mut sent_total = 0usize;
                let mut staged_total = 0usize;
                for raw in paths {
                    let path = std::path::Path::new(raw);
                    if !path.is_file() {
                        return WireReply::err(format!("File not found: {}", path.display()));
                    }
                    let (sent, _errs) =
                        send_file_to_paired_peers(&self.file_transfer, &self.config.root_dir, path);
                    if sent > 0 {
                        sent_total += 1;
                    } else {
                        match self.file_transfer.stage_file(path) {
                            Ok(_) => staged_total += 1,
                            Err(err) => return WireReply::err(err.to_string()),
                        }
                    }
                }
                WireReply::ok_with_message(
                    self.snapshot_state(false, false, None, false),
                    format!("Sent {sent_total} file(s), staged {staged_total} file(s)."),
                )
            }
            "sendSharedText" => {
                let Some(id_str) = req.shared_text_id.as_deref() else {
                    return WireReply::err("Missing sharedTextId.");
                };
                let Ok(id) = Uuid::parse_str(id_str) else {
                    return WireReply::err("Invalid sharedTextId.");
                };
                let text = match crate::shared_text::read_shared_text(id) {
                    Ok(t) => t,
                    Err(err) => return WireReply::err(err.to_string()),
                };
                let file_name = format!("piulink-shared-text-{}.txt", id.simple());
                let (sent, _errs) = send_text_to_paired_peers(
                    &self.file_transfer,
                    &self.config.root_dir,
                    &file_name,
                    &text,
                );
                if sent > 0 {
                    crate::shared_text::delete_shared_text(id);
                    WireReply::ok_with_message(
                        self.snapshot_state(false, false, None, false),
                        format!("Sent shared text ({} bytes) to {sent} peer(s).", text.len()),
                    )
                } else {
                    WireReply::ok_with_message(
                        self.snapshot_state(false, false, None, false),
                        format!(
                            "Loaded shared text ({} bytes); retained until a paired peer is available.",
                            text.len()
                        ),
                    )
                }
            }
            "diagnostics" => {
                let snapshot = HostDiagnosticsService::new(self.config.clone()).check();
                let mut reply = WireReply::ok(self.snapshot_state(false, false, None, false));
                reply.diagnostics = Some(snapshot);
                reply
            }
            "hostAction" => {
                let action = req.action_name.as_deref().unwrap_or_default();
                let is_privileged = matches!(
                    action,
                    "enableSsh"
                        | "disableSsh"
                        | "disableVdd"
                        | "wingetVdd"
                        | "openHostConsole"
                        | "createVdd"
                        | "installMic"
                        | "endStream"
                        | "disconnectStream"
                        | "repairDesktop"
                        | "recoverWindows"
                        | "shutdown"
                        | "exit"
                );
                if is_privileged {
                    if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                        return WireReply::err(err);
                    }
                }
                match action {
                    "refreshStatus" => {
                        self.refresh_probes();
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Host status refreshed.",
                        )
                    }
                    "repairDesktop" => match self.recovery.repair_desktop() {
                        Ok(report) => WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            report.message,
                        ),
                        Err(err) => WireReply::err(err.to_string()),
                    },
                    "recoverWindows" => {
                        let report = match self.recovery.repair_desktop() {
                            Ok(report) => report,
                            Err(err) => return WireReply::err(err.to_string()),
                        };
                        let msg = if self.allow_shell_launch && !report.had_pending_journal {
                            let moved = crate::display_topology::gather_windows_to_primary();
                            format!("Recovered {moved} window(s) onto the primary display.")
                        } else {
                            report.message
                        };
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            msg,
                        )
                    }
                    "endStream" | "disconnectStream" => {
                        let msg = if self.allow_shell_launch {
                            let admin_port = self.config.derived_ports().admin;
                            match crate::stream_admin::close_active_app(Some(admin_port), None) {
                                Ok(_) => {
                                    self.active_stream_count = 0;
                                    "Streaming session disconnected.".to_string()
                                }
                                Err(err) => {
                                    self.active_stream_count =
                                        crate::stream_admin::get_stream_state_on_port(
                                            admin_port, None,
                                        )
                                        .map(|s| s.active_streams)
                                        .unwrap_or(0);
                                    if self.active_stream_count == 0 {
                                        "No active streaming session to disconnect.".to_string()
                                    } else {
                                        return WireReply::err(format!(
                                            "Failed to disconnect streaming session: {err}"
                                        ));
                                    }
                                }
                            }
                        } else {
                            self.active_stream_count = 0;
                            "Streaming session disconnected.".to_string()
                        };
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            msg,
                        )
                    }
                    "createVdd" => {
                        self.preferences.exclusive_display = true;
                        let _ = self.config.save_preferences(&self.preferences);
                        if self.allow_shell_launch {
                            let req_id = Uuid::new_v4().to_string();
                            let owner = self.lock_authority().host_fingerprint().to_string();
                            let enabled_via_service =
                                crate::stream_admin::virtual_display_enable(None, &req_id, &owner)
                                    .is_ok_and(|s| s.enabled);
                            if !enabled_via_service {
                                if let Err(err) =
                                    crate::virtual_devices::set_vdd_enabled_elevated(true)
                                {
                                    self.cached_vdev = self.virtual_devices.probe();
                                    return WireReply::err(format!(
                                        "Failed to enable virtual display: {err}"
                                    ));
                                }
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual display enabled (live status: {}).",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            let msg = if self.cached_vdev.vdd_installed {
                                format!(
                                    "Virtual display driver detected; toggling active state requires elevated driver control (live status: {}).",
                                    self.cached_vdev.vdd_status
                                )
                            } else {
                                format!(
                                    "Virtual display driver is not installed; install MttVDD first (live status: {}).",
                                    self.cached_vdev.vdd_status
                                )
                            };
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                msg,
                            )
                        }
                    }
                    "disableVdd" => {
                        self.preferences.exclusive_display = false;
                        let _ = self.config.save_preferences(&self.preferences);
                        if self.allow_shell_launch {
                            let disabled_via_service =
                                crate::stream_admin::virtual_display_disable(None)
                                    .is_ok_and(|s| !s.enabled);
                            if !disabled_via_service {
                                if let Err(err) =
                                    crate::virtual_devices::set_vdd_enabled_elevated(false)
                                {
                                    self.cached_vdev = self.virtual_devices.probe();
                                    return WireReply::err(format!(
                                        "Failed to disable virtual display: {err}"
                                    ));
                                }
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual display disabled (live status: {}).",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual display preference disabled (live status: {}).",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        }
                    }
                    "wingetVdd" => {
                        if self.allow_shell_launch {
                            if let Err(err) = crate::virtual_devices::install_vdd_from_winget() {
                                self.cached_vdev = self.virtual_devices.probe();
                                return WireReply::err(format!(
                                    "WinGet virtual display install failed: {err}"
                                ));
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual display driver installed via WinGet (live status: {}).",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        } else {
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "winget install MikeTheTech.VirtualDisplayDriver (live status: {})",
                                    self.cached_vdev.vdd_status
                                ),
                            )
                        }
                    }
                    "openVddReleases" => {
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(VIRTUAL_DISPLAY_DRIVER_RELEASES) {
                                return WireReply::err(format!(
                                    "Failed to open VDD releases URL: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            VIRTUAL_DISPLAY_DRIVER_RELEASES,
                        )
                    }
                    "installMic" => {
                        if self.allow_shell_launch {
                            let direct = self
                                .virtual_devices
                                .dispatch_flag_with_os("--msi-install-microphone", true);
                            if let Err(first_err) = direct {
                                let elevated = std::env::current_exe().ok().and_then(|exe| {
                                    crate::virtual_devices::run_elevated_executable(
                                        &exe,
                                        "--msi-install-microphone",
                                        exe.parent(),
                                        true,
                                    )
                                    .ok()
                                });
                                if elevated != Some(0) {
                                    self.cached_vdev = self.virtual_devices.probe();
                                    return WireReply::err(format!(
                                        "Virtual microphone installation failed: {first_err}"
                                    ));
                                }
                            }
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual microphone setup completed (live status: {}).",
                                    self.cached_vdev.mic_status
                                ),
                            )
                        } else {
                            let _ = self
                                .virtual_devices
                                .dispatch_flag("--msi-install-microphone");
                            self.cached_vdev = self.virtual_devices.probe();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "Virtual microphone setup requires elevated driver installation (live status: {}).",
                                    self.cached_vdev.mic_status
                                ),
                            )
                        }
                    }
                    "openSoundSettings" => {
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target("ms-settings:sound") {
                                return WireReply::err(format!(
                                    "Failed to open Windows Sound settings: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "ms-settings:sound",
                        )
                    }
                    "enableSsh" => {
                        if self.allow_shell_launch {
                            if let Err(err) = crate::ssh::set_openssh_enabled(true) {
                                self.cached_ssh = self.ssh.probe_status();
                                return WireReply::err(format!(
                                    "Failed to enable OpenSSH Server: {err}"
                                ));
                            }
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!("OpenSSH Server enabled (live status: {}).", self.cached_ssh.status),
                            )
                        } else {
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "OpenSSH service control requires elevated SCM privileges (live status: {}).",
                                    self.cached_ssh.status
                                ),
                            )
                        }
                    }
                    "disableSsh" => {
                        if self.allow_shell_launch {
                            if let Err(err) = crate::ssh::set_openssh_enabled(false) {
                                self.cached_ssh = self.ssh.probe_status();
                                return WireReply::err(format!(
                                    "Failed to disable OpenSSH Server: {err}"
                                ));
                            }
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!("OpenSSH Server disabled (live status: {}).", self.cached_ssh.status),
                            )
                        } else {
                            self.cached_ssh = self.ssh.probe_status();
                            WireReply::ok_with_message(
                                self.snapshot_state(false, false, None, false),
                                format!(
                                    "OpenSSH service control requires elevated SCM privileges (live status: {}).",
                                    self.cached_ssh.status
                                ),
                            )
                        }
                    }
                    "openWebAccess" => {
                        let url = format!(
                            "http://127.0.0.1:{}",
                            self.config.get_configured_http_port()
                        );
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(&url) {
                                return WireReply::err(format!("Failed to open Web Access: {err}"));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            url,
                        )
                    }
                    "openSendFiles" => {
                        if self.allow_shell_launch {
                            let ft = self.file_transfer.clone();
                            let root_dir = self.config.root_dir.clone();
                            let _ = std::thread::Builder::new()
                                .name("piulink-send-files-dialog".to_string())
                                .spawn(move || {
                                    if let Ok(paths) = pick_files_to_send_dialog() {
                                        for path in paths {
                                            let (sent, _errs) =
                                                send_file_to_paired_peers(&ft, &root_dir, &path);
                                            if sent == 0 {
                                                let _ = ft.stage_file(&path);
                                            }
                                        }
                                    }
                                });
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Send files dialog opened.",
                        )
                    }
                    "openInbox" => {
                        let inbox = PathBuf::from(&self.preferences.file_inbox);
                        let _ = std::fs::create_dir_all(&inbox);
                        let inbox_str = inbox.to_string_lossy().to_string();
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(&inbox_str) {
                                return WireReply::err(format!(
                                    "Failed to open inbox folder: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            inbox_str,
                        )
                    }
                    "openHostLogs" => {
                        let logs_dir = self.config.root_dir.join("logs");
                        let _ = std::fs::create_dir_all(&logs_dir);
                        let logs_str = logs_dir.to_string_lossy().to_string();
                        if self.allow_shell_launch {
                            if let Err(err) = launch_shell_target(&logs_str) {
                                return WireReply::err(format!(
                                    "Failed to open host logs folder: {err}"
                                ));
                            }
                        }
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            logs_str,
                        )
                    }
                    "openHostConsole" => {
                        self.open_console_requested.store(true, Ordering::SeqCst);
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Host status console signaled.",
                        )
                    }
                    "shutdown" | "exit" => {
                        self.shutdown_requested.store(true, Ordering::SeqCst);
                        WireReply::ok_with_message(
                            self.snapshot_state(false, false, None, false),
                            "Host shutdown requested.",
                        )
                    }
                    other => WireReply::err(format!("Unsupported hostAction: {other}")),
                }
            }
            "exit" => {
                if let Err(err) = self.verify_optional_local_password(req.password.as_deref()) {
                    return WireReply::err(err);
                }
                self.shutdown_requested.store(true, Ordering::SeqCst);
                WireReply::ok(self.snapshot_state(false, false, None, false))
            }
            other => WireReply::err(format!("Unknown command: {other}")),
        }
    }
}

pub fn supported_languages() -> Vec<LanguageOption> {
    [
        ("system", "System"),
        ("zh-CN", "简体中文"),
        ("en-US", "English"),
        ("zh-TW", "繁體中文"),
        ("ja-JP", "日本語"),
        ("ko-KR", "한국어"),
        ("de-DE", "Deutsch"),
        ("fr-FR", "Français"),
        ("es-419", "Español"),
        ("pt-BR", "Português"),
        ("ru-RU", "Русский"),
        ("pl-PL", "Polski"),
        ("tr-TR", "Türkçe"),
    ]
    .into_iter()
    .map(|(code, display_name)| LanguageOption {
        code: code.to_string(),
        display_name: display_name.to_string(),
    })
    .collect()
}

pub fn full_pipe_path(pipe_name: &str) -> String {
    if pipe_name.starts_with(r"\\.\pipe\") {
        pipe_name.to_string()
    } else {
        format!(r"\\.\pipe\{pipe_name}")
    }
}

/// Real Windows Named Pipe server implementing `LocalAccessServer`.
#[cfg(windows)]
pub struct LocalAccessServer {
    pipe_path: String,
    state: Arc<Mutex<HostRuntimeState>>,
    stop: Arc<AtomicBool>,
}

#[cfg(windows)]
impl LocalAccessServer {
    pub fn new(pipe_name: &str, state: Arc<Mutex<HostRuntimeState>>) -> Self {
        let stop = state
            .lock()
            .map(|s| s.shutdown_requested.clone())
            .unwrap_or_else(|_| Arc::new(AtomicBool::new(false)));
        Self {
            pipe_path: full_pipe_path(pipe_name),
            state,
            stop,
        }
    }

    pub fn pipe_path(&self) -> &str {
        &self.pipe_path
    }

    /// Runs the named pipe accept loop until `stop` (or `exit` command) is signaled.
    pub fn serve_blocking(&self) -> Result<()> {
        use std::ffi::c_void;
        use std::fs::OpenOptions;
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use std::ptr::null_mut;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Foundation::{
            GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_CONNECTED,
            HANDLE, INVALID_HANDLE_VALUE,
        };
        use windows_sys::Win32::Security::Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        };
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_ACCESS_DUPLEX, SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
        };
        use windows_sys::Win32::System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PeekNamedPipe,
            PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        const MAX_PIPE_WORKERS: usize = 16;
        const CONNECTION_READ_TIMEOUT: Duration = Duration::from_secs(5);

        struct LocalMem(*mut c_void);
        impl Drop for LocalMem {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { LocalFree(self.0) };
                }
            }
        }

        struct WorkerGuard(Arc<AtomicUsize>);
        impl WorkerGuard {
            fn try_acquire(active: &Arc<AtomicUsize>) -> Option<Self> {
                let mut cur = active.load(Ordering::Acquire);
                loop {
                    if cur >= MAX_PIPE_WORKERS {
                        return None;
                    }
                    match active.compare_exchange_weak(
                        cur,
                        cur + 1,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => return Some(Self(active.clone())),
                        Err(next) => cur = next,
                    }
                }
            }
        }
        impl Drop for WorkerGuard {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }

        fn current_user_dacl() -> Result<LocalMem> {
            let mut token_raw: HANDLE = null_mut();
            if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token_raw) } == 0 {
                bail!("OpenProcessToken failed");
            }
            let token = unsafe { OwnedHandle::from_raw_handle(token_raw) };
            let mut size = 0u32;
            unsafe {
                GetTokenInformation(token.as_raw_handle(), TokenUser, null_mut(), 0, &mut size);
            }
            if (size as usize) < std::mem::size_of::<TOKEN_USER>() || size > 65536 {
                bail!("GetTokenInformation size failed");
            }
            let mut buf = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
            if unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    buf.as_mut_ptr().cast(),
                    size,
                    &mut size,
                )
            } == 0
            {
                bail!("GetTokenInformation failed");
            }
            let user = unsafe { &*buf.as_ptr().cast::<TOKEN_USER>() };
            let mut sid_ptr = null_mut();
            if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut sid_ptr) } == 0 {
                bail!("ConvertSidToStringSidW failed");
            }
            let _sid_guard = LocalMem(sid_ptr.cast());
            let len = (0..256)
                .find(|&i| unsafe { *sid_ptr.add(i) == 0 })
                .ok_or_else(|| anyhow!("Invalid SID string"))?;
            let sid = String::from_utf16(unsafe { std::slice::from_raw_parts(sid_ptr, len) })?;
            let sddl = wide(&format!("D:P(A;;GRGW;;;{sid})"));
            let mut sd = null_mut();
            if unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    null_mut(),
                )
            } == 0
            {
                bail!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed");
            }
            Ok(LocalMem(sd))
        }

        fn read_exact_with_deadline(
            handle: HANDLE,
            mut buf: &mut [u8],
            deadline: Instant,
        ) -> std::io::Result<()> {
            while !buf.is_empty() {
                let mut avail = 0u32;
                let peek_ok = unsafe {
                    PeekNamedPipe(handle, null_mut(), 0, null_mut(), &mut avail, null_mut())
                };
                if peek_ok == 0 {
                    let code = unsafe { GetLastError() };
                    if code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA {
                        return Err(std::io::ErrorKind::UnexpectedEof.into());
                    }
                    return Err(std::io::Error::from_raw_os_error(code as i32));
                }
                if avail == 0 {
                    if Instant::now() >= deadline {
                        return Err(std::io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                let to_read = (buf.len() as u32).min(avail);
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(handle, buf.as_mut_ptr(), to_read, &mut read, null_mut())
                };
                if ok == 0 {
                    let code = unsafe { GetLastError() };
                    if code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA {
                        return Err(std::io::ErrorKind::UnexpectedEof.into());
                    }
                    return Err(std::io::Error::from_raw_os_error(code as i32));
                }
                if read == 0 {
                    return Err(std::io::ErrorKind::UnexpectedEof.into());
                }
                buf = &mut buf[read as usize..];
            }
            Ok(())
        }

        fn write_all_handle(handle: HANDLE, mut buf: &[u8]) -> std::io::Result<()> {
            while !buf.is_empty() {
                let mut written = 0u32;
                let ok = unsafe {
                    WriteFile(
                        handle,
                        buf.as_ptr(),
                        buf.len() as u32,
                        &mut written,
                        null_mut(),
                    )
                };
                if ok == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if written == 0 {
                    return Err(std::io::ErrorKind::WriteZero.into());
                }
                buf = &buf[written as usize..];
            }
            Ok(())
        }

        let wide_name = wide(&self.pipe_path);
        let dacl = current_user_dacl()?;
        let active_workers = Arc::new(AtomicUsize::new(0));
        let mut first_instance = true;

        while !self.stop.load(Ordering::SeqCst) {
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: dacl.0,
                bInheritHandle: 0,
            };
            let open_mode = if first_instance {
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                PIPE_ACCESS_DUPLEX
            };
            let handle = unsafe {
                CreateNamedPipeW(
                    wide_name.as_ptr(),
                    open_mode,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    MAX_PIPE_WORKERS as u32,
                    MAX_REPLY_BYTES as u32,
                    MAX_REQUEST_BYTES as u32,
                    100,
                    &sa,
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                bail!(
                    "CreateNamedPipeW({}) failed: {}",
                    self.pipe_path,
                    std::io::Error::last_os_error()
                );
            }
            first_instance = false;
            let pipe = unsafe { OwnedHandle::from_raw_handle(handle) };

            let connected = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if !connected {
                continue;
            }
            if self.stop.load(Ordering::SeqCst) {
                unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
                break;
            }

            let Some(worker_guard) = WorkerGuard::try_acquire(&active_workers) else {
                unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };
                continue;
            };

            let state = self.state.clone();
            let stop = self.stop.clone();
            let pipe_path_for_wake = self.pipe_path.clone();
            std::thread::spawn(move || {
                let _guard = worker_guard;
                let deadline = Instant::now() + CONNECTION_READ_TIMEOUT;
                let mut len_buf = [0u8; 4];
                if read_exact_with_deadline(pipe.as_raw_handle(), &mut len_buf, deadline).is_ok() {
                    let len = u32::from_le_bytes(len_buf) as usize;
                    let reply = if (1..=MAX_REQUEST_BYTES).contains(&len) {
                        let mut req_bytes = vec![0u8; len];
                        if read_exact_with_deadline(
                            pipe.as_raw_handle(),
                            &mut req_bytes,
                            deadline,
                        )
                        .is_ok()
                        {
                            match serde_json::from_slice::<WireRequest>(&req_bytes) {
                                Ok(req) => match state.lock() {
                                    Ok(mut guard) => guard.handle_request(req),
                                    Err(_) => WireReply::err("Host state lock poisoned."),
                                },
                                Err(err) => {
                                    WireReply::err(format!("Invalid JSON request: {err}"))
                                }
                            }
                        } else {
                            WireReply::err("Failed to read request body before deadline.")
                        }
                    } else {
                        WireReply::err("Invalid request frame length.")
                    };

                    let reply_bytes = match serde_json::to_vec(&reply) {
                        Ok(bytes) if bytes.len() <= MAX_REPLY_BYTES => bytes,
                        _ => serde_json::to_vec(&WireReply::err(
                            "Reply exceeded maximum frame size.",
                        ))
                        .unwrap_or_default(),
                    };
                    if !reply_bytes.is_empty() && reply_bytes.len() <= MAX_REPLY_BYTES {
                        let header = (reply_bytes.len() as u32).to_le_bytes();
                        let _ = write_all_handle(pipe.as_raw_handle(), &header);
                        let _ = write_all_handle(pipe.as_raw_handle(), &reply_bytes);
                        unsafe { FlushFileBuffers(pipe.as_raw_handle()) };
                    }
                }

                unsafe { DisconnectNamedPipe(pipe.as_raw_handle()) };

                if stop.load(Ordering::SeqCst) {
                    // Wake the accept loop if it is already waiting in ConnectNamedPipe.
                    let _ = OpenOptions::new()
                        .read(true)
                        .write(true)
                        .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
                        .open(&pipe_path_for_wake);
                }
            });
        }
        Ok(())
    }
}

/// Synchronous named pipe client for `piulink-host.exe` CLI and `PiuLink.Host.exe --exit`.
#[cfg(windows)]
pub struct LocalAccessClient;

#[cfg(windows)]
impl LocalAccessClient {
    pub fn send(pipe_name: &str, request: &WireRequest, timeout_ms: u32) -> Result<WireReply> {
        use std::fs::OpenOptions;
        use std::io::{Read, Write};
        use std::os::windows::fs::OpenOptionsExt;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Storage::FileSystem::{
            SECURITY_ANONYMOUS, SECURITY_SQOS_PRESENT,
        };
        use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

        let path = full_pipe_path(pipe_name);
        let wide_path = wide(&path);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms as u64);

        let mut pipe = loop {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS)
                .open(&path)
            {
                Ok(file) => break file,
                Err(err) if matches!(err.raw_os_error(), Some(2 | 231)) => {
                    if Instant::now() >= deadline {
                        bail!("Timed out connecting to LocalAccess pipe {path}");
                    }
                    unsafe { WaitNamedPipeW(wide_path.as_ptr(), 100) };
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(err) => bail!("Failed to open LocalAccess pipe {path}: {err}"),
            }
        };

        let body = serde_json::to_vec(request)?;
        pipe.write_all(&(body.len() as u32).to_le_bytes())?;
        pipe.write_all(&body)?;
        pipe.flush()?;

        let mut len_buf = [0u8; 4];
        pipe.read_exact(&mut len_buf)?;
        let len = u32::from_le_bytes(len_buf) as usize;
        if !(1..=MAX_REPLY_BYTES).contains(&len) {
            bail!("Invalid reply length {len}");
        }
        let mut resp_buf = vec![0u8; len];
        pipe.read_exact(&mut resp_buf)?;
        let reply: WireReply = serde_json::from_slice(&resp_buf)?;
        Ok(reply)
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub const AUTOSTART_VALUE_NAME: &str = "PiuLinkHost";

#[cfg(windows)]
const AUTOSTART_RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn autostart_command_line() -> String {
    match std::env::current_exe() {
        Ok(exe) => format!("\"{}\" --silent", exe.display()),
        Err(_) => "PiuLink.Host.exe --silent".to_string(),
    }
}

/// Launches a Windows shell target (folder path, `ms-settings:*` URI, or `https://` URL)
/// via Win32 `ShellExecuteW("open", target)`.
pub fn launch_shell_target(target: &str) -> Result<()> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        bail!("Empty shell launch target.");
    }
    #[cfg(windows)]
    {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let op = wide("open");
        let file = wide(trimmed);
        let result = unsafe {
            ShellExecuteW(
                null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        };
        if (result as isize) <= 32 {
            bail!(
                "ShellExecuteW failed for '{}' (code {})",
                trimmed,
                result as isize
            );
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = trimmed;
        bail!("Shell launch is only supported on Windows.");
    }
}

/// Parses the double-NUL-terminated UTF-16 buffer returned by Win32 `GetOpenFileNameW`
/// (`OFN_ALLOWMULTISELECT | OFN_EXPLORER`).
/// - Single selection: `["C:\\dir\\file.txt", ""]` -> `[C:\dir\file.txt]`
/// - Multi selection: `["C:\\dir", "a.txt", "b.txt", ""]` -> `[C:\dir\a.txt, C:\dir\b.txt]`
pub(crate) fn parse_open_file_name_buffer(buf: &[u16]) -> Vec<PathBuf> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    while start < buf.len() {
        let end = buf[start..]
            .iter()
            .position(|&c| c == 0)
            .map(|rel| start + rel)
            .unwrap_or(buf.len());
        if end == start {
            break;
        }
        parts.push(String::from_utf16_lossy(&buf[start..end]));
        start = end + 1;
    }
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => {
            let dir = PathBuf::from(&parts[0]);
            parts[1..].iter().map(|name| dir.join(name)).collect()
        }
    }
}

/// Opens a native Win32 multi-file picker dialog (`GetOpenFileNameW` from `comdlg32.dll`).
pub fn pick_files_to_send_dialog() -> Result<Vec<PathBuf>> {
    #[cfg(not(windows))]
    {
        bail!("File picker dialog is only supported on Windows.");
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::ptr::{null, null_mut};

        #[repr(C)]
        struct OpenFileNameW {
            l_struct_size: u32,
            hwnd_owner: *mut c_void,
            h_instance: *mut c_void,
            lpstr_filter: *const u16,
            lpstr_custom_filter: *mut u16,
            n_max_cust_filter: u32,
            n_filter_index: u32,
            lpstr_file: *mut u16,
            n_max_file: u32,
            lpstr_file_title: *mut u16,
            n_max_file_title: u32,
            lpstr_initial_dir: *const u16,
            lpstr_title: *const u16,
            flags: u32,
            n_file_offset: u16,
            n_file_extension: u16,
            lpstr_def_ext: *const u16,
            l_cust_data: isize,
            lpfn_hook: *const c_void,
            lp_template_name: *const u16,
            pv_reserved: *mut c_void,
            dw_reserved: u32,
            flags_ex: u32,
        }

        #[link(name = "comdlg32")]
        extern "system" {
            fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
        }

        const OFN_ALLOWMULTISELECT: u32 = 0x0000_0200;
        const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
        const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
        const OFN_EXPLORER: u32 = 0x0008_0000;
        const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

        let filter: Vec<u16> = "All Files (*.*)\0*.*\0\0".encode_utf16().collect();
        let title = wide("Send Files via PiuLink");
        let mut file_buf = vec![0u16; 32 * 1024];

        let mut ofn = OpenFileNameW {
            l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            hwnd_owner: null_mut(),
            h_instance: null_mut(),
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as u32,
            lpstr_file_title: null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: null(),
            lpstr_title: title.as_ptr(),
            flags: OFN_ALLOWMULTISELECT
                | OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: null(),
            l_cust_data: 0,
            lpfn_hook: null(),
            lp_template_name: null(),
            pv_reserved: null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe { GetOpenFileNameW(&mut ofn) };
        if ok == 0 {
            return Ok(Vec::new());
        }
        Ok(parse_open_file_name_buffer(&file_buf))
    }
}

/// Queries whether `value_name` is registered under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn query_windows_autostart(value_name: &str) -> Result<bool> {
    #[cfg(windows)]
    {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        };

        let subkey = wide(AUTOSTART_RUN_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let open_res = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
        };
        if open_res == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        if open_res != ERROR_SUCCESS {
            bail!("RegOpenKeyExW(Run) failed with Win32 error {open_res}");
        }
        let val_w = wide(value_name);
        let mut reg_type = 0u32;
        let mut size = 0u32;
        let query_res = unsafe {
            RegQueryValueExW(
                hkey,
                val_w.as_ptr(),
                null_mut(),
                &mut reg_type,
                null_mut(),
                &mut size,
            )
        };
        unsafe { RegCloseKey(hkey) };
        match query_res {
            ERROR_SUCCESS => Ok(size > 2),
            ERROR_FILE_NOT_FOUND => Ok(false),
            other => bail!("RegQueryValueExW({value_name}) failed with Win32 error {other}"),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = value_name;
        Ok(false)
    }
}

/// Registers or removes `value_name` under
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
pub fn set_windows_autostart(value_name: &str, enabled: bool, command_line: &str) -> Result<()> {
    #[cfg(windows)]
    {
        use std::ptr::null_mut;
        use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY,
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        };

        let subkey = wide(AUTOSTART_RUN_SUBKEY);
        let mut hkey: HKEY = null_mut();
        let create_res = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                null_mut(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null_mut(),
                &mut hkey,
                null_mut(),
            )
        };
        if create_res != ERROR_SUCCESS {
            bail!("RegCreateKeyExW(Run) failed with Win32 error {create_res}");
        }

        let val_w = wide(value_name);
        let res = if enabled {
            let data_w = wide(command_line);
            let byte_len = (data_w.len() * std::mem::size_of::<u16>()) as u32;
            unsafe {
                RegSetValueExW(
                    hkey,
                    val_w.as_ptr(),
                    0,
                    REG_SZ,
                    data_w.as_ptr().cast(),
                    byte_len,
                )
            }
        } else {
            let del = unsafe { RegDeleteValueW(hkey, val_w.as_ptr()) };
            if del == ERROR_FILE_NOT_FOUND {
                ERROR_SUCCESS
            } else {
                del
            }
        };
        unsafe { RegCloseKey(hkey) };
        if res != ERROR_SUCCESS {
            bail!("Failed to update HKCU Run value '{value_name}' (Win32 error {res})");
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (value_name, enabled, command_line);
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn windows_autostart_hkcu_round_trip_cleans_up() {
        let test_val = format!("PiuLinkHostTest_{}", Uuid::new_v4().simple());
        assert!(!query_windows_autostart(&test_val).unwrap());
        set_windows_autostart(&test_val, true, r#""C:\PiuLink\PiuLink.Host.exe" --silent"#)
            .unwrap();
        assert!(query_windows_autostart(&test_val).unwrap());
        set_windows_autostart(&test_val, false, "").unwrap();
        assert!(!query_windows_autostart(&test_val).unwrap());
    }

    #[test]
    fn local_access_password_policy_only_blocks_public_invite_and_trusted_devices_without_password() {
        let dir = std::env::temp_dir().join(format!("piulink-la-policy-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let config = HostConfig::new(dir.clone());
        let authority = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
        let recovery = DisplayRecoveryJournal::new(dir.join("recovery.json"));
        let stop = Arc::new(AtomicBool::new(false));
        let mut rt = HostRuntimeState::new(config, authority, recovery, stop);

        // Without password: local settings & actions MUST succeed.
        for pref in ["autoStart", "exclusiveDisplay", "staticLowHz", "sessionGuardian"] {
            let mut req = WireRequest::simple("setHostPref");
            req.pref_name = Some(pref.into());
            req.pref_value = Some(true);
            let rep = rt.handle_request(req);
            assert!(rep.error.is_none(), "setHostPref({pref}) must succeed without password: {:?}", rep.error);
        }
        for action in ["createVdd", "disableVdd", "installMic", "repairDesktop"] {
            let mut req = WireRequest::simple("hostAction");
            req.action_name = Some(action.into());
            let rep = rt.handle_request(req);
            assert!(rep.error.is_none(), "hostAction({action}) must succeed without password: {:?}", rep.error);
        }
        let mut pub_off = WireRequest::simple("setPublic");
        pub_off.public_enabled = Some(false);
        assert!(rt.handle_request(pub_off).error.is_none());

        // Without password: enabling public/P2P invite & trusting devices MUST fail.
        for cmd in ["enableInvite", "rotateInvite"] {
            let rep = rt.handle_request(WireRequest::simple(cmd));
            assert_eq!(
                rep.error.as_deref(),
                Some("Host password is required for this operation."),
                "{cmd} must require a host password when none is set"
            );
        }
        let mut pub_on = WireRequest::simple("setPublic");
        pub_on.public_enabled = Some(true);
        assert_eq!(
            rt.handle_request(pub_on).error.as_deref(),
            Some("Host password is required for this operation.")
        );

        let fp = "AB".repeat(32);
        let mut reg_trusted = WireRequest::simple("registerDevice");
        reg_trusted.device_fingerprint = Some(fp.clone());
        reg_trusted.name = Some("Tablet".into());
        reg_trusted.device_trusted = Some(true);
        assert_eq!(
            rt.handle_request(reg_trusted).error.as_deref(),
            Some("Host password is required for this operation.")
        );

        // Register untrusted device without password, then trusting it MUST fail without password.
        let mut reg_untrusted = WireRequest::simple("registerDevice");
        reg_untrusted.device_fingerprint = Some(fp.clone());
        reg_untrusted.name = Some("Tablet".into());
        reg_untrusted.device_trusted = Some(false);
        assert!(rt.handle_request(reg_untrusted).error.is_none());

        let mut trust_req = WireRequest::simple("trustDevice");
        trust_req.device_fingerprint = Some(fp.clone());
        assert_eq!(
            rt.handle_request(trust_req).error.as_deref(),
            Some("Host password is required for this operation.")
        );

        // Set a host password: now invite, public/P2P, trustDevice, AND local settings all succeed.
        let mut set_pwd = WireRequest::simple("setPassword");
        set_pwd.new_password = Some("SafeHostPass123!".into());
        assert!(rt.handle_request(set_pwd).state.unwrap().has_password);

        let mut pref_after = WireRequest::simple("setHostPref");
        pref_after.pref_name = Some("autoStart".into());
        pref_after.pref_value = Some(false);
        assert!(rt.handle_request(pref_after).error.is_none());

        assert!(rt.handle_request(WireRequest::simple("enableInvite")).state.unwrap().enabled);
        assert!(rt.handle_request(WireRequest::simple("rotateInvite")).state.unwrap().enabled);

        let mut pub_on2 = WireRequest::simple("setPublic");
        pub_on2.public_enabled = Some(true);
        assert!(rt.handle_request(pub_on2).state.unwrap().public_enabled);

        // trustDevice MUST require explicit password verification even after password is set.
        let mut trust_no_pwd = WireRequest::simple("trustDevice");
        trust_no_pwd.device_fingerprint = Some(fp.clone());
        assert_eq!(
            rt.handle_request(trust_no_pwd).error.as_deref(),
            Some("Host password is required for this operation.")
        );

        let mut trust_ok = WireRequest::simple("trustDevice");
        trust_ok.device_fingerprint = Some(fp.clone());
        trust_ok.password = Some("SafeHostPass123!".into());
        assert!(rt.handle_request(trust_ok).error.is_none());

        // Resetting host password clears active stream count (disconnects active sessions).
        rt.active_stream_count = 1;
        let mut reset_pwd = WireRequest::simple("setPassword");
        reset_pwd.new_password = Some("SafeHostPass456!".into());
        assert!(rt.handle_request(reset_pwd).error.is_none());
        assert_eq!(rt.active_stream_count, 0);

        // Explicitly providing a wrong password still fails.
        let mut bad_pub = WireRequest::simple("setPublic");
        bad_pub.public_enabled = Some(true);
        bad_pub.password = Some("WrongPassword99".into());
        assert!(rt.handle_request(bad_pub).error.is_some());

        // "approve" and "rejectApproval" must succeed locally without requiring a password even when a host password is set.
        let pending = rt
            .handle_request(WireRequest::simple("createApproval"))
            .state
            .unwrap()
            .approval
            .expect("pending approval created");
        let mut approve_req = WireRequest::simple("approve");
        approve_req.approval = Some(pending.id.to_string());
        let approve_rep = rt.handle_request(approve_req);
        assert!(
            approve_rep.error.is_none(),
            "approve must not require password: {:?}",
            approve_rep.error
        );

        let pending2 = rt
            .handle_request(WireRequest::simple("createApproval"))
            .state
            .unwrap()
            .approval
            .expect("second pending approval created");
        let mut reject_req = WireRequest::simple("rejectApproval");
        reject_req.approval = Some(pending2.id.to_string());
        let reject_rep = rt.handle_request(reject_req);
        assert!(
            reject_rep.error.is_none(),
            "rejectApproval must not require password: {:?}",
            reject_rep.error
        );

        // "clearPassword" must disable invite and reset public_enabled = false.
        let mut clear_req = WireRequest::simple("clearPassword");
        clear_req.password = Some("SafeHostPass456!".into());
        let cleared_state = rt
            .handle_request(clear_req)
            .state
            .expect("clearPassword should succeed");
        assert!(!cleared_state.has_password);
        assert!(!cleared_state.enabled, "clearPassword must disable invite");
        assert!(
            !cleared_state.public_enabled,
            "clearPassword must disable public_enabled"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_file_name_buffer_parses_single_and_multi_selection_and_static_low_hz_persists() {
        let single: Vec<u16> = "C:\\Users\\demo\\report.pdf\0\0".encode_utf16().collect();
        assert_eq!(
            parse_open_file_name_buffer(&single),
            vec![PathBuf::from(r"C:\Users\demo\report.pdf")]
        );

        let multi: Vec<u16> = "C:\\Users\\demo\0a.txt\0b.png\0\0".encode_utf16().collect();
        assert_eq!(
            parse_open_file_name_buffer(&multi),
            vec![
                PathBuf::from(r"C:\Users\demo\a.txt"),
                PathBuf::from(r"C:\Users\demo\b.png"),
            ]
        );

        let empty: Vec<u16> = vec![0, 0];
        assert!(parse_open_file_name_buffer(&empty).is_empty());

        // Verify staticLowHz preference persists to disk.
        let dir = std::env::temp_dir().join(format!("piulink-static-low-hz-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = HostConfig::new(dir.clone());
        let auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
        let rec = DisplayRecoveryJournal::new(dir.join("recovery.json"));
        let mut rt = HostRuntimeState::new(cfg.clone(), auth, rec, Arc::new(AtomicBool::new(false)));
        let mut req = WireRequest::simple("setHostPref");
        req.pref_name = Some("staticLowHz".into());
        req.pref_value = Some(true);
        assert!(rt.handle_request(req).error.is_none());
        assert!(cfg.load_preferences().static_low_hz);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
