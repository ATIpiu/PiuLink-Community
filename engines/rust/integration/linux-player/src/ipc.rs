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

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlMessage {
    pub protocol_version: Option<u8>,
    pub command: String,
    #[serde(default)]
    pub value: i32,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub vk: Option<u16>,
    #[serde(default)]
    pub modifiers: Option<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IpcCommand {
    SetBitrateKbps(i32),
    SetDisplay(i32),
    SetPrivacyScreen { enabled: bool },
    SetLockOnDisconnect { enabled: bool },
    SendKeyChord { vk: u16, modifiers: u8 },
    SendCtrlAltDel,
    ToggleMute,
    ToggleViewOnly,
    ToggleStats,
    ToggleFullscreen,
    Stop,
}

pub fn parse_control_line(line: &[u8]) -> Option<IpcCommand> {
    let msg: ControlMessage = serde_json::from_slice(line).ok()?;
    if let Some(v) = msg.protocol_version {
        if v != 1 {
            return None;
        }
    }
    match msg.command.as_str() {
        "setBitrateKbps" if msg.value >= 500 => Some(IpcCommand::SetBitrateKbps(msg.value)),
        "setDisplay" => Some(IpcCommand::SetDisplay(msg.value)),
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
        "stop" => Some(IpcCommand::Stop),
        _ => None,
    }
}

#[cfg(unix)]
mod unix_ipc {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    pub struct IpcBridge {
        stream: UnixStream,
        pending: Vec<u8>,
    }

    impl IpcBridge {
        pub fn connect(path: &Path) -> std::io::Result<Self> {
            let stream = UnixStream::connect(path)?;
            stream.set_nonblocking(true)?;
            Ok(Self {
                stream,
                pending: Vec::new(),
            })
        }

        pub fn send_telemetry(&mut self, msg: &TelemetryMessage) {
            if let Ok(mut line) = serde_json::to_vec(msg) {
                line.push(b'\n');
                let _ = self.stream.write_all(&line);
            }
        }

        pub fn send_dropped_files(&mut self, paths: &[String], drop_nx: f32, drop_ny: f32) -> bool {
            if let Some(line) = encode_dropped_files_event(paths, drop_nx, drop_ny) {
                return self.stream.write_all(&line).is_ok();
            }
            false
        }

        pub fn poll_commands(&mut self) -> Vec<IpcCommand> {
            let mut buf = [0u8; 2048];
            loop {
                match self.stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if self.pending.len() + n <= 65_536 {
                            self.pending.extend_from_slice(&buf[..n]);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => break,
                }
            }
            let mut out = Vec::new();
            while let Some(pos) = self.pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.pending.drain(..=pos).collect();
                if let Some(cmd) = parse_control_line(&line) {
                    out.push(cmd);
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

        pub fn send_telemetry(&mut self, _msg: &TelemetryMessage) {}

        pub fn send_dropped_files(&mut self, _paths: &[String], _drop_nx: f32, _drop_ny: f32) -> bool {
            false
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
}
