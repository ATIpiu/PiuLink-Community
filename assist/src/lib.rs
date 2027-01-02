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
    use std::{
        error::Error,
        net::{TcpStream, ToSocketAddrs},
        time::Duration,
    };
    use tungstenite::{
        Message, WebSocket, client::IntoClientRequest, client_tls, stream::MaybeTlsStream,
    };
    pub type Result<T> = std::result::Result<T, Box<dyn Error>>;
    pub type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

    fn assist_base_url() -> String {
        if let Ok(custom) = std::env::var("PIULINK_ASSIST_URL") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return trimmed.trim_end_matches('/').to_string();
            }
        }
        if cfg!(debug_assertions) && std::env::var_os("ASSIST_LOCAL").is_some() {
            "ws://127.0.0.1:5187".to_string()
        } else {
            "wss://piulink.atipiu.org/assist/v1".to_string()
        }
    }

    pub fn open(path: &str) -> Result<Socket> {
        let base = assist_base_url();
        let url = format!("{base}/{path}");
        let req = url.as_str().into_client_request()?;
        let host = req.uri().host().ok_or("missing host in assist URL")?;
        let scheme = req.uri().scheme_str().unwrap_or("wss");
        let port = req
            .uri()
            .port_u16()
            .unwrap_or(if scheme == "ws" { 80 } else { 443 });
        let addrs: Vec<_> = (host, port).to_socket_addrs()?.collect();
        let mut last_err = None;
        let mut stream_opt = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, Duration::from_secs(10)) {
                Ok(s) => {
                    stream_opt = Some(s);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let stream = match stream_opt {
            Some(s) => s,
            None => {
                return Err(Box::new(last_err.unwrap_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::AddrNotAvailable, "no resolved address")
                })));
            }
        };
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let (mut ws, _) = client_tls(req, stream)?;
        // Keep the handshake timeout short, then allow the relay's code and
        // confirmation windows (600 s and 120 s) plus transport slack.
        let wait = Some(Duration::from_secs(if path == "user" { 615 } else { 135 }));
        match ws.get_mut() {
            MaybeTlsStream::Plain(s) => s.set_read_timeout(wait)?,
            MaybeTlsStream::Rustls(s) => s.get_mut().set_read_timeout(wait)?,
            _ => return Err("不支持的协助连接类型".into()),
        }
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
                Message::Pong(_) => continue,
                _ => return Err("连接已结束".into()),
            }
        }
    }
}
