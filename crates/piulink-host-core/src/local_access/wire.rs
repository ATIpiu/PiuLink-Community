use crate::access_authority::{ApprovalRequest, AuthorizedDevice, DeviceOutcome};
use crate::file_transfer::{FileTransferConfig, StagedFileEntry};
use crate::models::HostSnapshot;
use crate::ssh::SshAuthorizedKey;
use crate::virtual_devices::VirtualDeviceStatus;
use serde::{Deserialize, Serialize};

pub const DEFAULT_PIPE_NAME: &str = "ATIPiuLabs.PiuLink.Host.LocalAccess.v1";
pub const MAX_REQUEST_BYTES: usize = 16 * 1024;
pub const MAX_REPLY_BYTES: usize = 96 * 1024;
pub(super) const MAX_APPROVAL_LABEL_UTF16: usize = 140;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp_password_rotation_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp_password_rotation_minutes: Option<u32>,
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
    pub exclusive_display: bool,
    pub smart_display: bool,
    pub static_low_hz: bool,
    pub session_guardian: bool,
    #[serde(default = "default_true")]
    pub auto_unlock_enabled: bool,
    pub vdd_installed: bool,
    pub vdd_enabled: bool,
    pub vdd_status: String,
    #[serde(default = "default_true")]
    pub has_physical_display: bool,
    #[serde(default = "default_true")]
    pub display_ready: bool,
    pub mic_ready: bool,
    pub mic_has_package: bool,
    pub mic_status: String,
    #[serde(default)]
    pub speaker_ready: bool,
    #[serde(default)]
    pub speaker_has_package: bool,
    #[serde(default)]
    pub speaker_status: String,
    #[serde(default)]
    pub vigembus_installed: bool,
    pub tailscale_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tailscale_ip: Option<String>,
    pub ssh_running: bool,
    pub ssh_status: String,
    pub ssh_username: String,
    pub ssh_port: u16,
    #[serde(default = "default_true")]
    pub stream_service_running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_service_state: Option<String>,
    #[serde(default = "default_true")]
    pub stream_port_listening: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_engine_issue: Option<String>,
    #[serde(default)]
    pub service_stopped: bool,
    pub active_stream_count: u32,
    #[serde(default)]
    pub active_stream_fingerprints: Vec<String>,
    pub companion_listening: bool,
    pub file_transfer_listening: bool,
    pub file_inbox: String,
    #[serde(default)]
    pub rendezvous_servers: Vec<String>,
    #[serde(default)]
    pub remote_code: String,
    #[serde(default)]
    pub temp_password: String,
    #[serde(default)]
    pub temp_password_rotation_mode: String,
    #[serde(default)]
    pub temp_password_rotation_minutes: u32,
    #[serde(default)]
    pub temp_password_updated_at_epoch_secs: u64,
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

fn default_true() -> bool {
    true
}
