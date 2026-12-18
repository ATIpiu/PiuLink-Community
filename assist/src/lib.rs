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
