use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoFitStreamRequest {
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetryMessage {
    pub protocol_version: u8,
    pub phase: String,
    pub first_frame: bool,
    pub fps: f64,
    pub received_mbps: f64,
    pub decoded_frames: u64,
    pub audio_packets: u64,
    pub rtt_ms: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_fit_stream: Option<AutoFitStreamRequest>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlMessage {
    pub protocol_version: Option<u8>,
    pub command: String,
    #[serde(default)]
    pub value: i32,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub fps: u32,
    #[serde(default)]
    pub modifiers: i32,
    #[serde(default)]
    pub keycode: i32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IpcCommand {
    SetBitrateKbps(i32),
    SetDisplay(i32),
    SetMode { width: u32, height: u32, fps: u32 },
    ToggleViewOnly,
    SendShortcut { modifiers: i32, keycode: i32 },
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
        "setMode" if msg.width >= 320 && msg.height >= 240 => Some(IpcCommand::SetMode {
            width: msg.width,
            height: msg.height,
            fps: msg.fps.clamp(15, 360),
        }),
        "toggleViewOnly" => Some(IpcCommand::ToggleViewOnly),
        "sendShortcut" if msg.keycode > 0 => Some(IpcCommand::SendShortcut {
            modifiers: msg.modifiers,
            keycode: msg.keycode,
        }),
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
        closed: bool,
    }

    impl IpcBridge {
        pub fn connect(path: &Path) -> std::io::Result<Self> {
            let stream = UnixStream::connect(path)?;
            stream.set_nonblocking(true)?;
            Ok(Self {
                stream,
                pending: Vec::new(),
                closed: false,
            })
        }

        pub fn is_closed(&self) -> bool {
            self.closed
        }

        pub fn send_telemetry(&mut self, msg: &TelemetryMessage) {
            if self.closed {
                return;
            }
            if let Ok(mut line) = serde_json::to_vec(msg) {
                line.push(b'\n');
                if let Err(err) = self.stream.write_all(&line) {
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::BrokenPipe
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::NotConnected
                    ) {
                        self.closed = true;
                    }
                }
            }
        }

        pub fn poll_commands(&mut self) -> Vec<IpcCommand> {
            if self.closed {
                return Vec::new();
            }
            const MAX_PENDING: usize = 65_536;
            let mut buf = [0u8; 2048];
            let mut overflowed = false;
            loop {
                match self.stream.read(&mut buf) {
                    Ok(0) => {
                        self.closed = true;
                        break;
                    }
                    Ok(n) => {
                        if self.pending.len() + n <= MAX_PENDING {
                            self.pending.extend_from_slice(&buf[..n]);
                        } else {
                            overflowed = true;
                            // Resync on the next newline instead of wedging the 64KB buffer forever.
                            self.pending.clear();
                            if let Some(nl) = buf[..n].iter().rposition(|&b| b == b'\n') {
                                let rest = &buf[nl + 1..n];
                                if rest.len() <= MAX_PENDING {
                                    self.pending.extend_from_slice(rest);
                                }
                            }
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => {
                        self.closed = true;
                        break;
                    }
                }
            }
            if overflowed {
                eprintln!("PiuLinkStream: IPC command line exceeded 64KB; resynchronized stream");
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
    fn telemetry_serializes_auto_fit_stream_only_when_present() {
        let base = TelemetryMessage {
            protocol_version: 1,
            phase: "streaming".into(),
            first_frame: false,
            fps: 60.0,
            received_mbps: 12.5,
            decoded_frames: 100,
            audio_packets: 200,
            rtt_ms: 8,
            session_id: None,
            auto_fit_stream: None,
        };
        let without = serde_json::to_string(&base).unwrap();
        assert!(!without.contains("autoFitStream"));

        let with_resize = TelemetryMessage {
            auto_fit_stream: Some(AutoFitStreamRequest {
                width: 2560,
                height: 1600,
                fullscreen: true,
            }),
            ..base
        };
        let json = serde_json::to_string(&with_resize).unwrap();
        assert!(json.contains("\"autoFitStream\":{\"width\":2560,\"height\":1600,\"fullscreen\":true}"));
    }
}
