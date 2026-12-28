use crate::{stream_bar, windows_bridge_policy};
use piulink_windows_player::{BitrateTelemetry, Input};
use serde::Deserialize;
use std::{
    collections::VecDeque,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::windows::io::AsRawHandle,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{ERROR_IO_PENDING, ERROR_NO_DATA},
    System::Pipes::{
        GetNamedPipeServerProcessId, PeekNamedPipe, SetNamedPipeHandleState, PIPE_NOWAIT,
    },
};

const LIMIT: usize = 65_536;

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum MicrophoneState {
    #[default]
    Off,
    Starting,
    On,
    Stopping,
    Failed,
}

#[derive(Clone, Default)]
pub struct MicrophoneStatus {
    pub state: MicrophoneState,
    pub detail: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MicrophoneMessage {
    protocol_version: u8,
    command: String,
    microphone_state: MicrophoneState,
    #[serde(default)]
    microphone_detail: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToastNoticeMessage {
    protocol_version: u8,
    command: String,
    toast_message: String,
}

fn parse_toast_notice(message: &[u8]) -> Option<String> {
    let parsed = serde_json::from_slice::<ToastNoticeMessage>(message).ok()?;
    if parsed.protocol_version != 1 || parsed.command != "toastNotice" {
        return None;
    }
    let clean: String = parsed
        .toast_message
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    let trimmed = clean.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

pub struct Bridge {
    file: File,
    pending: Vec<u8>,
    outgoing: VecDeque<u8>,
    initial_playing_synced: bool,
}

impl Bridge {
    pub fn open(name: &str) -> io::Result<Self> {
        let server_pid = parse_control_pipe_server_pid(name)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(format!(r"\\.\pipe\{name}"))?;
        let mut observed_pid = 0;
        if unsafe { GetNamedPipeServerProcessId(file.as_raw_handle(), &mut observed_pid) } == 0
            || observed_pid != server_pid
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Unexpected control pipe owner",
            ));
        }
        if unsafe {
            SetNamedPipeHandleState(file.as_raw_handle(), &PIPE_NOWAIT, null_mut(), null_mut())
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            file,
            pending: Vec::new(),
            outgoing: VecDeque::new(),
            initial_playing_synced: false,
        })
    }

    pub fn waiting_for_presentation(&mut self, minimized: bool) -> io::Result<()> {
        self.send(serde_json::json!({
            "protocolVersion": 1, "phase": "waitingForPresentation",
            "firstFrame": false, "minimized": minimized,
        }))
    }

    pub fn report(
        &mut self,
        fps: f64,
        first: bool,
        display: bool,
        rate: BitrateTelemetry,
    ) -> io::Result<()> {
        let request = if display && !first {
            stream_bar::pl_client_stream_display_take()
        } else {
            0
        };
        if !first {
            self.initial_playing_synced = true;
        }
        self.telemetry(fps, first, display, request, Some(rate))
    }

    pub fn request_microphone(&mut self, enabled: bool, port: u16) -> io::Result<()> {
        self.send(serde_json::json!({ "protocolVersion": 1, "microphoneRequested": enabled, "microphonePort": port }))
    }

    pub fn request_open_file_transfer(&mut self) -> io::Result<()> {
        self.send(serde_json::json!({ "protocolVersion": 1, "openFileTransfer": true }))
    }

    pub fn request_open_unlock_screen(&mut self) -> io::Result<()> {
        self.send(serde_json::json!({ "protocolVersion": 1, "openUnlockScreen": true }))
    }

    pub fn request_switch_codec(&mut self, codec: &str) -> io::Result<()> {
        self.send(serde_json::json!({
            "protocolVersion": 1,
            "switchVideoCodec": codec,
        }))
    }

    pub fn request_auto_fit_stream(
        &mut self,
        width: u32,
        height: u32,
        client_dpi_percent: u16,
        fullscreen: bool,
    ) -> io::Result<()> {
        self.send(serde_json::json!({
            "protocolVersion": 1,
            "autoFitStream": {
                "width": width,
                "height": height,
                "clientDpiPercent": client_dpi_percent,
                "fullscreen": fullscreen,
            }
        }))
    }

    pub fn request_remote_display_scale(&mut self, scale_percent: u16) -> io::Result<()> {
        self.send(serde_json::json!({
            "protocolVersion": 1,
            "remoteDisplayScale": scale_percent,
        }))
    }

    pub fn send_dropped_files(
        &mut self,
        paths: &[String],
        drop_nx: f32,
        drop_ny: f32,
    ) -> io::Result<()> {
        self.send(serde_json::json!({
            "protocolVersion": 1,
            "sendDroppedFiles": {
                "paths": paths,
                "dropNx": drop_nx.clamp(0.0, 1.0),
                "dropNy": drop_ny.clamp(0.0, 1.0),
            }
        }))
    }

    pub fn request_drag_out(&mut self) -> io::Result<()> {
        self.send(serde_json::json!({
            "protocolVersion": 1,
            "requestDragOut": true,
        }))
    }

    pub fn poll(
        &mut self,
        fps: f64,
        live: bool,
        ceiling: i32,
        mut microphone: impl FnMut(MicrophoneStatus),
        mut on_display_fps: impl FnMut(u16),
        mut on_display_changed: impl FnMut(),
    ) -> io::Result<Option<Input>> {
        self.flush()?;
        if live {
            let request = stream_bar::pl_client_stream_display_take();
            if request != 0 || !self.initial_playing_synced {
                self.initial_playing_synced = true;
                self.telemetry(fps, false, live, request, None)?;
            }
        }
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                self.file.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        } == 0
        {
            let error = io::Error::last_os_error();
            if matches!(
                error.raw_os_error(),
                Some(code) if code == ERROR_NO_DATA as i32 || code == ERROR_IO_PENDING as i32
            ) {
                available = 0;
            } else {
                return Err(error);
            }
        }
        if available != 0 {
            let mut input = [0; 4096];
            let count = match self
                .file
                .read(&mut input[..(available as usize).min(4096)])
            {
                Ok(n) => n,
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(code)
                            if code == ERROR_NO_DATA as i32 || code == ERROR_IO_PENDING as i32
                    ) =>
                {
                    0
                }
                Err(error) => return Err(error),
            };
            if count > LIMIT - self.pending.len() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Oversized player command",
                ));
            }
            self.pending.extend_from_slice(&input[..count]);
        }
        while let Some(end) = self.pending.iter().position(|&c| c == b'\n') {
            let message: Vec<_> = self.pending.drain(..=end).collect();
            if let Ok(status) = serde_json::from_slice::<MicrophoneMessage>(&message) {
                if status.protocol_version == 1 && status.command == "microphoneStatus" {
                    microphone(MicrophoneStatus {
                        state: status.microphone_state,
                        detail: status
                            .microphone_detail
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(100)
                            .collect(),
                    });
                }
                continue;
            }
            if let Some(toast) = parse_toast_notice(&message) {
                stream_bar::push_hot_apply_toast(toast);
                on_display_changed();
                continue;
            }
            if unsafe {
                stream_bar::pl_client_stream_display_menu_update(message.as_ptr(), message.len())
            } {
                on_display_changed();
                continue;
            }
            let mut value = 0;
            let kind = unsafe {
                windows_bridge_policy::pl_client_bridge_command(
                    message.as_ptr(),
                    message.len(),
                    ceiling,
                    &mut value,
                )
            };
            let control = match kind {
                1 if value >= 500 => Some(Input::Extension {
                    operation: 1,
                    value: value as u32,
                }),
                2 => Some(Input::Extension {
                    operation: 3,
                    value: u32::from(value != 0),
                }),
                3 => {
                    stream_bar::pl_client_stream_display_finish(value != 0);
                    if (15..=480).contains(&value) {
                        on_display_fps(value as u16);
                    }
                    on_display_changed();
                    None
                }
                _ => None,
            };
            if control.is_some() {
                return Ok(control);
            }
        }
        Ok(None)
    }

    fn telemetry(
        &mut self,
        fps: f64,
        first: bool,
        live: bool,
        request: i32,
        rate: Option<BitrateTelemetry>,
    ) -> io::Result<()> {
        let sample = rate.and_then(|stats| stats.sample);
        self.send(serde_json::json!({
            "protocolVersion": 1, "phase": "playing", "firstFrame": first, "fps": fps,
            "displayMenuSupported": live, "displayModeRequest": request,
            "autoBitrateActive": rate.map(|stats| stats.auto_active),
            "targetKbps": rate.and_then(|stats| stats.requested_kbps.or(stats.confirmed_kbps)),
            "bitrateAck": rate.and_then(|stats| stats.confirmed_kbps),
            "receivedMbps": sample.map(|sample| f64::from(sample.received_kbps) / 1000.0),
            "videoNetworkDroppedPercent": sample.and_then(|sample| sample.network_loss_percent),
            "videoFecRecoveredSourcePercent": sample.and_then(|sample| sample.fec_recovered_source_percent),
            "rttMs": sample.and_then(|sample| sample.rtt_ms),
            "renderedFps": sample.and_then(|sample| sample.rendered_fps),
            "renderMs": sample.and_then(|sample| sample.render_ms),
        }))
    }

    fn send(&mut self, message: serde_json::Value) -> io::Result<()> {
        let record = serde_json::to_vec(&message)?;
        if record.len() + 1 > LIMIT - self.outgoing.len() {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Player control reader is not responding",
            ));
        }
        self.outgoing.extend(record);
        self.outgoing.push_back(b'\n');
        self.flush()
    }

    fn flush(&mut self) -> io::Result<()> {
        while !self.outgoing.is_empty() {
            let (bytes, _) = self.outgoing.as_slices();
            match self.file.write(bytes) {
                Ok(0) => break,
                Ok(written) => {
                    self.outgoing.drain(..written);
                }
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(code)
                            if code == ERROR_NO_DATA as i32 || code == ERROR_IO_PENDING as i32
                    ) =>
                {
                    break
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn parse_control_pipe_server_pid(name: &str) -> io::Result<u32> {
    if name.is_empty()
        || name.len() > 160
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid control pipe name",
        ));
    }
    name.strip_prefix("piulink-engine-")
        .and_then(|value| value.split_once('-'))
        .and_then(|(pid, suffix)| {
            if suffix.is_empty() {
                None
            } else {
                pid.parse::<u32>().ok()
            }
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Invalid control pipe origin"))
}

#[cfg(test)]
mod tests {
    use super::{parse_control_pipe_server_pid, parse_toast_notice};

    #[test]
    fn parse_toast_notice_sanitizes_valid_v1_payload_and_rejects_others() {
        assert_eq!(
            parse_toast_notice(
                br#"{"protocolVersion":1,"command":"toastNotice","toastMessage":"  hello\nworld  "}"#
            )
            .as_deref(),
            Some("helloworld")
        );
        assert_eq!(
            parse_toast_notice(
                br#"{"protocolVersion":2,"command":"toastNotice","toastMessage":"hi"}"#
            ),
            None
        );
        assert_eq!(
            parse_toast_notice(
                br#"{"protocolVersion":1,"command":"other","toastMessage":"hi"}"#
            ),
            None
        );
    }

    #[test]
    fn control_pipe_name_validates_strict_character_allowlist() {
        assert_eq!(
            parse_control_pipe_server_pid("piulink-engine-1234-abc_DEF").unwrap(),
            1234
        );
        assert!(parse_control_pipe_server_pid(r"piulink-engine-1234-..\evil").is_err());
        assert!(parse_control_pipe_server_pid("piulink-engine-1234-a/b").is_err());
        assert!(parse_control_pipe_server_pid("piulink-engine-1234-a b").is_err());
        assert!(parse_control_pipe_server_pid("piulink-engine-1234-").is_err());
    }
}
