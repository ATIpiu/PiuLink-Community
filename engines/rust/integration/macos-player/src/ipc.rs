use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AutoFitStreamRequest {
    pub width: u32,
    pub height: u32,
    pub fullscreen: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DisplayTabItem {
    pub index: u32,
    #[serde(default)]
    pub id: String,
    pub title: String,
    #[serde(default, alias = "primary")]
    pub is_primary: bool,
    #[serde(default, alias = "selected")]
    pub current: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SelectDisplayRequest {
    pub display_index: u32,
    #[serde(default)]
    pub display_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SelectDisplayMessage {
    pub protocol_version: u8,
    pub select_display: SelectDisplayRequest,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub select_display: Option<SelectDisplayRequest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mic_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mic_state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mic_detail: Option<String>,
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
    #[serde(default)]
    pub displays: Vec<DisplayTabItem>,
    #[serde(default)]
    pub switched: bool,
    #[serde(default)]
    pub request_id: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IpcCommand {
    SetBitrateKbps(i32),
    SetDisplay(i32),
    SetDisplays {
        displays: Vec<DisplayTabItem>,
        switched: bool,
        request_id: Option<u64>,
        error: Option<String>,
    },
    SetDisplayFailed {
        request_id: Option<u64>,
        error: String,
    },
    SetMode { width: u32, height: u32, fps: u32 },
    SetZoom(u16),
    ToggleViewOnly,
    SetViewOnly(bool),
    SetMuted(bool),
    SetFullscreen(bool),
    SetCompact(bool),
    SetLocalCursor(bool),
    SetCursorScale(i32),
    SetHud(u8),
    ToggleMic,
    SetMic(bool),
    SendShortcut { modifiers: i32, keycode: i32 },
    Stop,
}

/// Decision for applying an incoming `setDisplays` / `setDisplayFailed` response
/// against the currently pending display switch request ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayResponseDisposition {
    /// Stale out-of-order response from an older request; ignore completely.
    IgnoreStale,
    /// Normal inventory refresh while a switch is still in flight; keep pending state.
    ApplyKeepPending,
    /// Matches the active pending switch (or no switch is pending); apply and clear pending.
    ApplyClearPending,
}

pub fn classify_display_switch_response(
    pending_req_id: Option<u64>,
    last_completed_req_id: u64,
    response_req_id: Option<u64>,
    _is_switch_completion: bool,
) -> DisplayResponseDisposition {
    match (pending_req_id, response_req_id) {
        (Some(pending), Some(resp)) => {
            if resp == pending {
                DisplayResponseDisposition::ApplyClearPending
            } else {
                DisplayResponseDisposition::IgnoreStale
            }
        }
        // An ID-less response (even with switched=true or an error) must never clear
        // a newer in-flight display switch that carries an explicit requestId.
        (Some(_), None) => DisplayResponseDisposition::ApplyKeepPending,
        (None, Some(resp)) => {
            if resp <= last_completed_req_id {
                DisplayResponseDisposition::IgnoreStale
            } else {
                DisplayResponseDisposition::ApplyClearPending
            }
        }
        (None, None) => DisplayResponseDisposition::ApplyClearPending,
    }
}

pub fn encode_select_display_line(
    display_index: u32,
    display_id: &str,
    request_id: u64,
) -> Vec<u8> {
    let msg = SelectDisplayMessage {
        protocol_version: 1,
        select_display: SelectDisplayRequest {
            display_index,
            display_id: display_id.trim().to_owned(),
            request_id: Some(request_id),
        },
    };
    let mut line = serde_json::to_vec(&msg).unwrap_or_default();
    if !line.is_empty() {
        line.push(b'\n');
    }
    line
}

fn is_generic_display_name(s: &str, one_based_index: usize) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with(r"\\.\display") || lower.starts_with("display") && lower[7..].trim().chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    matches!(
        lower.as_str(),
        "display"
            | "monitor"
            | "screen"
            | "default"
            | "generic pnp monitor"
            | "通用即插即用监视器"
            | "显示器"
            | "屏幕"
    ) || lower == format!("screen {one_based_index}")
        || lower == format!("monitor {one_based_index}")
        || lower == format!("display {one_based_index}")
        || trimmed == format!("屏幕 {one_based_index}")
        || trimmed == format!("显示器 {one_based_index}")
}

pub fn format_display_tab_title(
    index: usize,
    raw_name: &str,
    width: u32,
    height: u32,
    is_virtual: bool,
) -> String {
    let num = index + 1;
    let cleaned = raw_name
        .trim()
        .trim_start_matches(r"\\.\")
        .split(" · ")
        .next()
        .unwrap_or("")
        .trim();
    if is_virtual {
        return format!("屏幕 {num} · 虚拟");
    }
    if !is_generic_display_name(cleaned, num) {
        let mut short: String = cleaned.chars().take(18).collect();
        if cleaned.chars().count() > 18 {
            short.push('…');
        }
        let prefix_num = format!("{num} · ");
        if short.starts_with(&prefix_num) {
            return short;
        }
        return format!("{num} · {short}");
    }
    if width > 0 && height > 0 {
        format!("屏幕 {num} · {width}×{height}")
    } else {
        format!("屏幕 {num}")
    }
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
        "setDisplays" => Some(IpcCommand::SetDisplays {
            displays: msg.displays,
            switched: msg.switched,
            request_id: msg.request_id,
            error: msg.error.filter(|s| !s.trim().is_empty()),
        }),
        "setDisplayFailed" | "controlFailed" => Some(IpcCommand::SetDisplayFailed {
            request_id: msg.request_id,
            error: msg
                .error
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "切换屏幕失败".to_owned()),
        }),
        "setMode" if msg.width >= 320 && msg.height >= 240 => Some(IpcCommand::SetMode {
            width: msg.width,
            height: msg.height,
            fps: msg.fps.clamp(15, 360),
        }),
        "setZoom" if msg.value > 0 => Some(IpcCommand::SetZoom(
            crate::zoom::ViewportZoom::snap_percent(msg.value.min(u16::MAX as i32) as u16)
                .percent(),
        )),
        "toggleViewOnly" => Some(IpcCommand::ToggleViewOnly),
        "setViewOnly" => Some(IpcCommand::SetViewOnly(msg.value != 0)),
        "setMuted" => Some(IpcCommand::SetMuted(msg.value != 0)),
        "setFullscreen" => Some(IpcCommand::SetFullscreen(msg.value != 0)),
        "setCompact" => Some(IpcCommand::SetCompact(msg.value != 0)),
        "setLocalCursor" => Some(IpcCommand::SetLocalCursor(msg.value != 0)),
        "setCursorScale" => Some(IpcCommand::SetCursorScale(msg.value.clamp(1, 200))),
        "setHud" if (0..=2).contains(&msg.value) => Some(IpcCommand::SetHud(msg.value as u8)),
        "toggleMic" => Some(IpcCommand::ToggleMic),
        "setMic" => Some(IpcCommand::SetMic(msg.value != 0)),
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
                self.write_raw_line(&line);
            }
        }

        pub fn send_select_display(
            &mut self,
            display_index: u32,
            display_id: &str,
            request_id: u64,
        ) {
            if self.closed {
                return;
            }
            let line = encode_select_display_line(display_index, display_id, request_id);
            if !line.is_empty() {
                self.write_raw_line(&line);
            }
        }

        fn write_raw_line(&mut self, line: &[u8]) {
            if let Err(err) = self.stream.write_all(line) {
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

        pub fn send_select_display(
            &mut self,
            _display_index: u32,
            _display_id: &str,
            _request_id: u64,
        ) {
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
            select_display: None,
            mic_available: None,
            mic_state: None,
            mic_detail: None,
        };
        let without = serde_json::to_string(&base).unwrap();
        assert!(!without.contains("autoFitStream"));
        assert!(!without.contains("selectDisplay"));
        assert!(!without.contains("micAvailable"));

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

    #[test]
    fn parses_set_displays_downlink_and_failure_commands() {
        let line = r#"{"protocolVersion":1,"command":"setDisplays","switched":true,"requestId":7,"displays":[{"index":0,"id":"disp-1","title":"1 · DELL U2723QE","isPrimary":true,"current":false},{"index":1,"id":"disp-2","title":"屏幕 2 · 2560×1440","primary":false,"selected":true}]}"#.as_bytes();
        let cmd = parse_control_line(line).expect("parse setDisplays");
        assert_eq!(
            cmd,
            IpcCommand::SetDisplays {
                displays: vec![
                    DisplayTabItem {
                        index: 0,
                        id: "disp-1".into(),
                        title: "1 · DELL U2723QE".into(),
                        is_primary: true,
                        current: false,
                    },
                    DisplayTabItem {
                        index: 1,
                        id: "disp-2".into(),
                        title: "屏幕 2 · 2560×1440".into(),
                        is_primary: false,
                        current: true,
                    },
                ],
                switched: true,
                request_id: Some(7),
                error: None,
            }
        );

        let fail_line = r#"{"protocolVersion":1,"command":"setDisplayFailed","requestId":7,"error":"目标显示器不可用"}"#.as_bytes();
        assert_eq!(
            parse_control_line(fail_line),
            Some(IpcCommand::SetDisplayFailed {
                request_id: Some(7),
                error: "目标显示器不可用".into(),
            })
        );

        // Protocol version mismatch must be rejected cleanly.
        let bad_ver = br#"{"protocolVersion":2,"command":"setDisplays","displays":[]}"#;
        assert_eq!(parse_control_line(bad_ver), None);

        for (command, value, expected) in [
            ("setViewOnly", 1, IpcCommand::SetViewOnly(true)),
            ("setViewOnly", 0, IpcCommand::SetViewOnly(false)),
            ("setMuted", 1, IpcCommand::SetMuted(true)),
            ("setFullscreen", 1, IpcCommand::SetFullscreen(true)),
            ("setCompact", 0, IpcCommand::SetCompact(false)),
            ("setLocalCursor", 0, IpcCommand::SetLocalCursor(false)),
            ("setCursorScale", 900, IpcCommand::SetCursorScale(200)),
            ("setHud", 2, IpcCommand::SetHud(2)),
        ] {
            let line = serde_json::json!({"protocolVersion":1, "command": command, "value": value});
            assert_eq!(parse_control_line(line.to_string().as_bytes()), Some(expected));
        }
        let zoom_line = br#"{"protocolVersion":1,"command":"setZoom","value":150}"#;
        assert_eq!(parse_control_line(zoom_line), Some(IpcCommand::SetZoom(150)));

        let toggle_mic = br#"{"protocolVersion":1,"command":"toggleMic"}"#;
        assert_eq!(parse_control_line(toggle_mic), Some(IpcCommand::ToggleMic));

        let set_mic_on = br#"{"protocolVersion":1,"command":"setMic","value":1}"#;
        assert_eq!(parse_control_line(set_mic_on), Some(IpcCommand::SetMic(true)));
        let set_mic_off = br#"{"protocolVersion":1,"command":"setMic","value":0}"#;
        assert_eq!(parse_control_line(set_mic_off), Some(IpcCommand::SetMic(false)));
    }

    #[test]
    fn encodes_select_display_uplink_line() {
        let encoded = encode_select_display_line(1, r"\\.\DISPLAY2", 42);
        assert_eq!(encoded.last(), Some(&b'\n'));
        let parsed: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(parsed["protocolVersion"], 1);
        assert_eq!(parsed["selectDisplay"]["displayIndex"], 1);
        assert_eq!(parsed["selectDisplay"]["displayId"], r"\\.\DISPLAY2");
        assert_eq!(parsed["selectDisplay"]["requestId"], 42);
    }

    #[test]
    fn display_switch_request_id_ignores_out_of_order_and_preserves_pending_on_refresh() {
        // Pending request #3: out-of-order response for #2 must be ignored.
        assert_eq!(
            classify_display_switch_response(Some(3), 1, Some(2), true),
            DisplayResponseDisposition::IgnoreStale
        );
        // Normal inventory refresh (request_id=None, switched=false) must NOT clear pending #3.
        assert_eq!(
            classify_display_switch_response(Some(3), 1, None, false),
            DisplayResponseDisposition::ApplyKeepPending
        );
        // ID-less switched=true (request_id=None, is_switch_completion=true) must ALSO NOT clear pending #3.
        assert_eq!(
            classify_display_switch_response(Some(3), 1, None, true),
            DisplayResponseDisposition::ApplyKeepPending
        );
        // Matching response #3 clears pending.
        assert_eq!(
            classify_display_switch_response(Some(3), 1, Some(3), true),
            DisplayResponseDisposition::ApplyClearPending
        );
        // Late response #2 after #3 already completed must be ignored.
        assert_eq!(
            classify_display_switch_response(None, 3, Some(2), true),
            DisplayResponseDisposition::IgnoreStale
        );
        // Out-of-band switch with a newer request_id (or ID-less when nothing is pending) applies.
        assert_eq!(
            classify_display_switch_response(None, 3, Some((1u64 << 48) + 1), true),
            DisplayResponseDisposition::ApplyClearPending
        );
        assert_eq!(
            classify_display_switch_response(None, 3, None, true),
            DisplayResponseDisposition::ApplyClearPending
        );
    }

    #[test]
    fn formats_display_tab_titles_concisely() {
        assert_eq!(
            format_display_tab_title(0, r"\\.\DISPLAY1", 2560, 1440, false),
            "屏幕 1 · 2560×1440"
        );
        assert_eq!(
            format_display_tab_title(1, "DELL U2723QE · 3840×2160@60Hz", 3840, 2160, false),
            "2 · DELL U2723QE"
        );
        assert_eq!(
            format_display_tab_title(2, "PiuLink Virtual Display", 1920, 1080, true),
            "屏幕 3 · 虚拟"
        );
        assert_eq!(
            format_display_tab_title(0, "Generic PnP Monitor", 0, 0, false),
            "屏幕 1"
        );
    }
}
