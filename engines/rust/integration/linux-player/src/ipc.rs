use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryMessage {
    pub protocol_version: u8,
    pub phase: String,
    pub first_frame: bool,
    pub fps: f64,
    pub decoded_frames: u64,
    pub audio_packets: u64,
    pub rtt_ms: i32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DroppedFilesPayload<'a> {
    pub paths: &'a [String],
    pub drop_nx: f32,
    pub drop_ny: f32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DroppedFilesIpcMessage<'a> {
    pub protocol_version: u8,
    pub send_dropped_files: DroppedFilesPayload<'a>,
}

pub fn encode_dropped_files_event(paths: &[String], drop_nx: f32, drop_ny: f32) -> Option<Vec<u8>> {
    let msg = DroppedFilesIpcMessage {
        protocol_version: 1,
        send_dropped_files: DroppedFilesPayload {
            paths,
            drop_nx,
            drop_ny,
        },
    };
    let mut line = serde_json::to_vec(&msg).ok()?;
    line.push(b'\n');
    Some(line)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySelectPayload {
    pub display_index: i32,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplaySelectIpcMessage {
    pub protocol_version: u8,
    pub select_display: DisplaySelectPayload,
}

pub fn encode_display_select_event(display_index: i32) -> Option<Vec<u8>> {
    let msg = DisplaySelectIpcMessage {
        protocol_version: 1,
        select_display: DisplaySelectPayload { display_index },
    };
    let mut line = serde_json::to_vec(&msg).ok()?;
    line.push(b'\n');
    Some(line)
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlErrorIpcMessage<'a> {
    pub protocol_version: u8,
    pub error: &'a str,
    pub command: &'a str,
    pub detail: &'a str,
}

pub fn encode_control_error_event(command: &str, detail: &str) -> Option<Vec<u8>> {
    let msg = ControlErrorIpcMessage {
        protocol_version: 1,
        error: "control_failed",
        command,
        detail,
    };
    let mut line = serde_json::to_vec(&msg).ok()?;
    line.push(b'\n');
    Some(line)
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayTabInfo {
    pub index: i32,
    #[serde(default)]
    pub title: String,
    #[serde(default, alias = "isPrimary")]
    pub primary: bool,
    #[serde(default, alias = "isSelected")]
    pub current: bool,
    #[serde(default, alias = "virtual")]
    pub is_virtual: bool,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlMessage {
    pub protocol_version: Option<u8>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub value: i32,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub vk: Option<u16>,
    #[serde(default)]
    pub modifiers: Option<u8>,
    #[serde(default)]
    pub displays: Option<Vec<DisplayTabInfo>>,
    #[serde(default)]
    pub applied_display_index: Option<i32>,
    #[serde(default, alias = "targetDisplayIndex")]
    pub display_index: Option<i32>,
    #[serde(default)]
    pub request_id: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IpcCommand {
    SetBitrateKbps(i32),
    SetDisplay(i32),
    SetDisplays {
        displays: Vec<DisplayTabInfo>,
        applied_display_index: Option<i32>,
    },
    ControlFailed {
        command: String,
        detail: String,
        display_index: Option<i32>,
        request_id: Option<String>,
    },
    SetPrivacyScreen { enabled: bool },
    SetLockOnDisconnect { enabled: bool },
    SendKeyChord { vk: u16, modifiers: u8 },
    SendCtrlAltDel,
    ToggleMute,
    ToggleViewOnly,
    ToggleStats,
    ToggleFullscreen,
    SetViewportZoom(u16),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    CycleViewportZoom,
    Stop,
}

pub fn parse_control_line(line: &[u8]) -> Option<IpcCommand> {
    let msg: ControlMessage = serde_json::from_slice(line).ok()?;
    if let Some(v) = msg.protocol_version {
        if v != 1 {
            return None;
        }
    }
    if msg.error.as_deref() == Some("control_failed") {
        let cmd = if msg.command.trim().is_empty() {
            "selectDisplay".to_string()
        } else {
            msg.command
        };
        return Some(IpcCommand::ControlFailed {
            command: cmd,
            detail: msg.detail.unwrap_or_default(),
            display_index: msg.display_index,
            request_id: msg.request_id.filter(|s| !s.trim().is_empty()),
        });
    }
    match msg.command.as_str() {
        "setBitrateKbps" if msg.value >= 500 => Some(IpcCommand::SetBitrateKbps(msg.value)),
        "setDisplay" => Some(IpcCommand::SetDisplay(msg.value)),
        "setDisplays" => Some(IpcCommand::SetDisplays {
            displays: msg.displays.unwrap_or_default(),
            applied_display_index: msg.applied_display_index,
        }),
        "control_failed" | "controlFailed" => Some(IpcCommand::ControlFailed {
            command: "selectDisplay".to_string(),
            detail: msg.detail.unwrap_or_default(),
            display_index: msg.display_index,
            request_id: msg.request_id.filter(|s| !s.trim().is_empty()),
        }),
        "setPrivacyScreen" => Some(IpcCommand::SetPrivacyScreen {
            enabled: msg.enabled.unwrap_or(msg.value != 0),
        }),
        "setLockOnDisconnect" => Some(IpcCommand::SetLockOnDisconnect {
            enabled: msg.enabled.unwrap_or(msg.value != 0),
        }),
        "sendKeyChord" => {
            let vk = msg
                .vk
                .or_else(|| (msg.value > 0 && msg.value <= 0xFFFF).then_some(msg.value as u16))?;
            if vk == 0 {
                return None;
            }
            Some(IpcCommand::SendKeyChord {
                vk,
                modifiers: msg.modifiers.unwrap_or(0),
            })
        }
        "sendCtrlAltDel" => Some(IpcCommand::SendCtrlAltDel),
        "toggleMute" => Some(IpcCommand::ToggleMute),
        "toggleViewOnly" => Some(IpcCommand::ToggleViewOnly),
        "toggleStats" => Some(IpcCommand::ToggleStats),
        "toggleFullscreen" => Some(IpcCommand::ToggleFullscreen),
        "setViewportZoom" | "setZoom" if (50..=400).contains(&msg.value) => {
            Some(IpcCommand::SetViewportZoom(
                crate::yuv::ViewportZoom::from_percent(msg.value as u16).percent(),
            ))
        }
        "zoomIn" | "viewportZoomIn" => Some(IpcCommand::ZoomIn),
        "zoomOut" | "viewportZoomOut" => Some(IpcCommand::ZoomOut),
        "zoomReset" | "resetViewportZoom" | "resetZoom" => Some(IpcCommand::ZoomReset),
        "cycleViewportZoom" | "cycleZoom" => Some(IpcCommand::CycleViewportZoom),
        "stop" => Some(IpcCommand::Stop),
        _ => None,
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
const MAX_IPC_LINE_BYTES: usize = 65_536;

#[cfg_attr(not(unix), allow(dead_code))]
fn process_ipc_chunk(
    pending: &mut Vec<u8>,
    discarding_oversize: &mut bool,
    chunk: &[u8],
    out: &mut Vec<IpcCommand>,
) {
    let mut slice = chunk;
    if *discarding_oversize {
        if let Some(nl) = slice.iter().position(|&b| b == b'\n') {
            *discarding_oversize = false;
            slice = &slice[nl + 1..];
        } else {
            return;
        }
    }
    if pending.len() + slice.len() > MAX_IPC_LINE_BYTES {
        pending.clear();
        if let Some(nl) = slice.iter().position(|&b| b == b'\n') {
            *discarding_oversize = false;
            slice = &slice[nl + 1..];
            if slice.len() > MAX_IPC_LINE_BYTES {
                *discarding_oversize = true;
                return;
            }
        } else {
            *discarding_oversize = true;
            return;
        }
    }
    pending.extend_from_slice(slice);
    while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = pending.drain(..=pos).collect();
        if let Some(cmd) = parse_control_line(&line) {
            out.push(cmd);
        }
    }
}

#[cfg(unix)]
mod unix_ipc {
    use super::*;
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::net::UnixStream;

    pub struct IpcBridge {
        stream: UnixStream,
        pending: Vec<u8>,
        discarding_oversize_line: bool,
        closed: bool,
    }

    impl IpcBridge {
        pub fn connect(path: &Path) -> std::io::Result<Self> {
            let stream = UnixStream::connect(path)?;
            stream.set_nonblocking(true)?;
            Ok(Self {
                stream,
                pending: Vec::new(),
                discarding_oversize_line: false,
                closed: false,
            })
        }

        fn write_all_checked(&mut self, bytes: &[u8]) -> bool {
            if self.closed {
                return false;
            }
            match self.stream.write_all(bytes) {
                Ok(()) => true,
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::BrokenPipe
                            | ErrorKind::ConnectionReset
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::NotConnected
                            | ErrorKind::UnexpectedEof
                    ) =>
                {
                    self.closed = true;
                    false
                }
                Err(_) => false,
            }
        }

        pub fn send_raw(&mut self, bytes: &[u8]) -> bool {
            self.write_all_checked(bytes)
        }

        pub fn send_telemetry(&mut self, msg: &TelemetryMessage) {
            if self.closed {
                return;
            }
            if let Ok(mut line) = serde_json::to_vec(msg) {
                line.push(b'\n');
                let _ = self.write_all_checked(&line);
            }
        }

        pub fn send_dropped_files(&mut self, paths: &[String], drop_nx: f32, drop_ny: f32) -> bool {
            if let Some(line) = encode_dropped_files_event(paths, drop_nx, drop_ny) {
                return self.write_all_checked(&line);
            }
            false
        }

        pub fn send_display_select(&mut self, display_index: i32) -> bool {
            if let Some(line) = encode_display_select_event(display_index) {
                return self.write_all_checked(&line);
            }
            false
        }

        pub fn send_control_error(&mut self, command: &str, detail: &str) -> bool {
            if let Some(line) = encode_control_error_event(command, detail) {
                return self.write_all_checked(&line);
            }
            false
        }

        pub fn is_closed(&self) -> bool {
            self.closed
        }

        pub fn poll_commands(&mut self) -> Vec<IpcCommand> {
            if self.closed {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut buf = [0u8; 2048];
            loop {
                match self.stream.read(&mut buf) {
                    Ok(0) => {
                        self.closed = true;
                        break;
                    }
                    Ok(n) => {
                        process_ipc_chunk(
                            &mut self.pending,
                            &mut self.discarding_oversize_line,
                            &buf[..n],
                            &mut out,
                        );
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => {
                        self.closed = true;
                        break;
                    }
                }
            }
            out
        }
    }
}

#[cfg(not(unix))]
mod unix_ipc {
    use super::*;

    pub struct IpcBridge;

    impl IpcBridge {
        pub fn connect(_path: &Path) -> std::io::Result<Self> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "Unix domain sockets are unsupported on this platform",
            ))
        }

        pub fn send_raw(&mut self, _bytes: &[u8]) -> bool {
            false
        }

        pub fn send_telemetry(&mut self, _msg: &TelemetryMessage) {}

        pub fn send_dropped_files(&mut self, _paths: &[String], _drop_nx: f32, _drop_ny: f32) -> bool {
            false
        }

        pub fn send_display_select(&mut self, _display_index: i32) -> bool {
            false
        }

        pub fn send_control_error(&mut self, _command: &str, _detail: &str) -> bool {
            false
        }

        pub fn is_closed(&self) -> bool {
            true
        }

        pub fn poll_commands(&mut self) -> Vec<IpcCommand> {
            Vec::new()
        }
    }
}

pub use unix_ipc::IpcBridge;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ipc_control_commands() {
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"setBitrateKbps","value":25000}"#),
            Some(IpcCommand::SetBitrateKbps(25000))
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"setBitrateKbps","value":100}"#),
            None
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"stop"}"#),
            Some(IpcCommand::Stop)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":2,"command":"stop"}"#),
            None
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"setPrivacyScreen","enabled":true}"#),
            Some(IpcCommand::SetPrivacyScreen { enabled: true })
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"setLockOnDisconnect","value":1}"#),
            Some(IpcCommand::SetLockOnDisconnect { enabled: true })
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"sendKeyChord","vk":76,"modifiers":8}"#),
            Some(IpcCommand::SendKeyChord { vk: 76, modifiers: 8 })
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"sendCtrlAltDel"}"#),
            Some(IpcCommand::SendCtrlAltDel)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"toggleMute"}"#),
            Some(IpcCommand::ToggleMute)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"toggleViewOnly"}"#),
            Some(IpcCommand::ToggleViewOnly)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"toggleStats"}"#),
            Some(IpcCommand::ToggleStats)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"toggleFullscreen"}"#),
            Some(IpcCommand::ToggleFullscreen)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"setViewportZoom","value":125}"#),
            Some(IpcCommand::SetViewportZoom(125))
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"setZoom","value":200}"#),
            Some(IpcCommand::SetViewportZoom(200))
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"setViewportZoom","value":0}"#),
            None
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"zoomIn"}"#),
            Some(IpcCommand::ZoomIn)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"zoomOut"}"#),
            Some(IpcCommand::ZoomOut)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"zoomReset"}"#),
            Some(IpcCommand::ZoomReset)
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"cycleViewportZoom"}"#),
            Some(IpcCommand::CycleViewportZoom)
        );
    }

    #[test]
    fn parses_set_displays_and_control_failed_commands() {
        let raw = r#"{
            "protocolVersion": 1,
            "command": "setDisplays",
            "displays": [
                {"index": 0, "title": "Screen 1 *", "primary": true, "current": true, "width": 2560, "height": 1440},
                {"index": 1, "title": "屏幕 2 (虚拟屏)", "primary": false, "current": false, "isVirtual": true, "width": 1920, "height": 1080}
            ]
        }"#
        .as_bytes();
        assert_eq!(
            parse_control_line(raw),
            Some(IpcCommand::SetDisplays {
                displays: vec![
                    DisplayTabInfo {
                        index: 0,
                        title: "Screen 1 *".to_string(),
                        primary: true,
                        current: true,
                        is_virtual: false,
                        width: Some(2560),
                        height: Some(1440),
                    },
                    DisplayTabInfo {
                        index: 1,
                        title: "屏幕 2 (虚拟屏)".to_string(),
                        primary: false,
                        current: false,
                        is_virtual: true,
                        width: Some(1920),
                        height: Some(1080),
                    },
                ],
                applied_display_index: None,
            })
        );

        let applied_raw = br#"{"protocolVersion":1,"command":"setDisplays","appliedDisplayIndex":1,"displays":[]}"#;
        assert_eq!(
            parse_control_line(applied_raw),
            Some(IpcCommand::SetDisplays {
                displays: vec![],
                applied_display_index: Some(1),
            })
        );

        assert_eq!(
            parse_control_line(
                br#"{"protocolVersion":1,"error":"control_failed","command":"selectDisplay","displayIndex":1,"requestId":"req-7","detail":"Companion timeout"}"#
            ),
            Some(IpcCommand::ControlFailed {
                command: "selectDisplay".to_string(),
                detail: "Companion timeout".to_string(),
                display_index: Some(1),
                request_id: Some("req-7".to_string()),
            })
        );
        assert_eq!(
            parse_control_line(br#"{"protocolVersion":1,"command":"control_failed","detail":"denied"}"#),
            Some(IpcCommand::ControlFailed {
                command: "selectDisplay".to_string(),
                detail: "denied".to_string(),
                display_index: None,
                request_id: None,
            })
        );

        let line = encode_display_select_event(2).expect("encode selectDisplay");
        assert!(line.ends_with(b"\n"));
        let val: serde_json::Value = serde_json::from_slice(&line).expect("valid json");
        assert_eq!(val["protocolVersion"], 1);
        assert_eq!(val["selectDisplay"]["displayIndex"], 2);
    }

    #[test]
    fn encodes_dropped_files_ipc_event_line() {
        let paths = vec!["/tmp/report.pdf".to_string()];
        let line = encode_dropped_files_event(&paths, 0.5, 0.25).expect("encoded drop line");
        assert!(line.ends_with(b"\n"));
        let val: serde_json::Value = serde_json::from_slice(&line).expect("valid json");
        assert_eq!(val["protocolVersion"], 1);
        assert_eq!(val["sendDroppedFiles"]["paths"][0], "/tmp/report.pdf");
    }

    #[test]
    fn oversize_ipc_line_resyncs_at_next_newline() {
        let mut pending = Vec::new();
        let mut discarding = false;
        let mut out = Vec::new();
        let huge = vec![b'x'; MAX_IPC_LINE_BYTES + 128];
        process_ipc_chunk(&mut pending, &mut discarding, &huge, &mut out);
        assert!(discarding);
        assert!(pending.is_empty());
        assert!(out.is_empty());

        let tail = b"garbage_rest\n{\"protocolVersion\":1,\"command\":\"toggleStats\"}\n";
        process_ipc_chunk(&mut pending, &mut discarding, tail, &mut out);
        assert!(!discarding);
        assert_eq!(out, vec![IpcCommand::ToggleStats]);
    }
}
