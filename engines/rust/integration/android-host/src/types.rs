use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Configuration for starting the Android phone Host runtime.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostConfig {
    pub data_dir: PathBuf,
    pub device_name: String,
    pub base_port: u16,
    pub screen_width: u32,
    pub screen_height: u32,
    pub refresh_hz: u32,
}

impl Default for HostConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("."),
            device_name: "Android".to_owned(),
            base_port: 48989,
            screen_width: 1080,
            screen_height: 2400,
            refresh_hz: 60,
        }
    }
}

/// Live snapshot of the Android Host runtime state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HostStatus {
    pub running: bool,
    pub device_name: String,
    pub host_id: String,
    pub fingerprint: String,
    pub http_port: u16,
    pub https_port: u16,
    pub rtsp_port: u16,
    pub companion_port: u16,
    pub local_ip: String,
    pub screen_width: u32,
    pub screen_height: u32,
    pub refresh_hz: u32,
    pub active_session: bool,
    pub access_password: String,
    pub pending_pin_client: Option<String>,
    pub pending_approval_client: Option<String>,
    pub paired_count: usize,
    pub video_frames_sent: u64,
    pub audio_frames_sent: u64,
    pub input_events_received: u64,
    pub last_error: Option<String>,
}

/// Events emitted by the Android Host protocol core for the Android UI / MediaProjection layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum HostEvent {
    StartCapture {
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
        codec: String,
    },
    StopCapture,
    RequestIdr,
    UpdateBitrate {
        bitrate_kbps: u32,
    },
    PinRequested {
        client_name: String,
        unique_id: String,
    },
    ApprovalRequested {
        client_name: String,
        fingerprint: String,
    },
    PeerConnected {
        name: String,
    },
    PeerDisconnected,
    InputMouseAbs {
        x: i16,
        y: i16,
        ref_w: i16,
        ref_h: i16,
    },
    InputMouseRel {
        dx: i16,
        dy: i16,
    },
    InputMouseButton {
        down: bool,
        button: u8,
    },
    InputMouseScroll {
        clicks: i16,
    },
    InputKey {
        vk_code: u16,
        down: bool,
        modifiers: u8,
    },
    InputText {
        text: String,
    },
    InputTouch {
        pointer_id: u32,
        event_type: u8,
        x: f32,
        y: f32,
    },
    ClipboardText {
        text: String,
    },
}
