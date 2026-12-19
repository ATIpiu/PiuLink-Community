use serde::{Deserialize, Serialize};
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub windows_build: Option<u32>,
    pub host_version: Option<[u16; 4]>,
    pub stream_service: Service,
    pub display_recovery_errors: Option<u16>,
    pub launch_errors: Option<u16>,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Service {
    Running,
    Stopped,
    Missing,
    Other,
}

/// Validates a single-line human-confirmed command proposal.
///
/// Rejects CR/LF, ASCII control characters, ANSI escape sequences, empty
/// values, and oversized payloads so a remote agent can never silently trigger
/// execution in the user's terminal.
pub fn validate_single_line_command(command: &str) -> Result<(), &'static str> {
    if command.trim().is_empty() {
        return Err("command must not be empty");
    }
    if command.len() > 512 {
        return Err("command exceeds 512 bytes");
    }
    if command.contains('\r') || command.contains('\n') {
        return Err("command must be single-line");
    }
    if command.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("command must not contain control characters");
    }
    if command.contains("\u{1b}[") {
        return Err("command must not contain ANSI escape sequences");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_single_line_command;

    #[test]
    fn validates_single_line_commands() {
        assert!(validate_single_line_command("piulink-host.exe status").is_ok());
        assert!(validate_single_line_command("").is_err());
        assert!(validate_single_line_command("echo a\necho b").is_err());
        assert!(validate_single_line_command("echo a\r").is_err());
        assert!(validate_single_line_command("whoami\x03").is_err());
        assert!(validate_single_line_command(&"a".repeat(513)).is_err());
    }
}

#[cfg(feature = "client")]
pub mod client {
    use std::{error::Error, net::TcpStream};
    use tungstenite::{Message, WebSocket, stream::MaybeTlsStream};
    pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
    pub type Socket = WebSocket<MaybeTlsStream<TcpStream>>;
    pub fn open(path: &str) -> Result<Socket> {
        let base = if cfg!(debug_assertions) && std::env::var_os("ASSIST_LOCAL").is_some() {
            "ws://127.0.0.1:5187"
        } else {
            "wss://47.93.41.226/assist/v1"
        };
        let (mut ws, _) = tungstenite::connect(format!("{base}/{path}"))?;
        ws.set_config(|c| {
            c.max_message_size = Some(2048);
            c.max_frame_size = Some(2048)
        });
        Ok(ws)
    }
    pub fn read(ws: &mut Socket) -> Result<String> {
        loop {
            match ws.read()? {
                Message::Text(t) => return Ok(t.to_string()),
                Message::Ping(_) => ws.flush()?,
                _ => return Err("连接已结束".into()),
            }
        }
    }
}
