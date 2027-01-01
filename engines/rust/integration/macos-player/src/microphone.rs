//! macOS client microphone uplink (`PiuLinkMicrophoneCapture` -> mTLS `GET /v1/microphone`).
//!
//! Spawns the bundled `PiuLinkMicrophoneCapture` helper (which writes 640-byte 20 ms 16 kHz
//! 16-bit mono PCM frames to stdout) and streams them over a pinned mTLS connection upgraded
//! with `Upgrade: piulink-microphone-v1` using 1-byte ACK pacing.

use crate::gamestream::{resolve_host_pin_for_target, ClientIdentity};
use base64::Engine as _;
use rustls::pki_types::ServerName;
use rustls::{ClientConnection, StreamOwned};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const SAMPLE_RATE: u32 = 16_000;
pub const FRAME_BYTES: usize = 640; // 20 ms @ 16 kHz mono PCM16
pub const PROTOCOL: &str = "piulink-microphone-v1";
pub const DEFAULT_COMPANION_PORT: u16 = 48011;

const OPEN_TIMEOUT: Duration = Duration::from_secs(8);
// Allow time for Windows Host virtual microphone / USB-IP enumeration.
const UPGRADE_TIMEOUT: Duration = Duration::from_secs(25);
const CONNECT_POLL_SLICE: Duration = Duration::from_millis(200);
const ACK_TIMEOUT: Duration = Duration::from_secs(8);
const HEADER_LIMIT: usize = 8 * 1024;
const STDERR_CAPTURE_LIMIT: usize = 4 * 1024;
const MAX_IN_FLIGHT: u64 = 20;
const ACK_INTERVAL: u64 = 5;
const PACKET_POLL: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MicFailure {
    InactiveSession,
    UpdateHost,
    HostBusy,
    VirtualInput,
    SecureConnection,
    LocalCapture(String),
    PermissionDenied,
    UnsupportedBackend,
    Disconnected,
}

impl MicFailure {
    pub fn message(&self) -> String {
        match self {
            Self::InactiveSession => "请重新连接主机后再开启麦克风。".into(),
            Self::UpdateHost => "请更新 PiuLink 被控端后再使用麦克风。".into(),
            Self::HostBusy => "主机麦克风正在使用，请稍后重试。".into(),
            Self::VirtualInput => {
                "被控端缺少已激活的虚拟麦克风：请在被控端「本机被控 → 显示与运行」点击「一键安装虚拟麦克风」，装完后若仍未识别请重启被控端电脑或在声音设置中启用设备。"
                    .into()
            }
            Self::SecureConnection => "无法验证麦克风安全连接，请确认主机在线并已配对。".into(),
            Self::PermissionDenied => {
                "未获得 macOS 麦克风权限，请在「系统设置 → 隐私与安全性 → 麦克风」中允许 PiuLink 后重试。"
                    .into()
            }
            Self::LocalCapture(detail) if !detail.trim().is_empty() => {
                format!("本机麦克风采集失败：{detail}")
            }
            Self::LocalCapture(_) => {
                "无法使用本机麦克风，请检查 macOS 麦克风权限和默认输入设备。".into()
            }
            Self::UnsupportedBackend => {
                "主机未确认所选麦克风接收方式，请检查主机驱动或改为自动选择。".into()
            }
            Self::Disconnected => "麦克风连接已断开，请重试。".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeInfo {
    pub device_name: String,
    pub backend: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicSnapshot {
    pub available: bool,
    pub state: String, // "off" | "starting" | "on" | "stopping"
    pub detail: String,
}

impl MicSnapshot {
    pub fn toolbar_state_code(&self) -> i32 {
        match self.state.as_str() {
            "on" => 2,
            "starting" | "stopping" => 1,
            _ => 0,
        }
    }
}

pub fn normalize_backend(raw: &str) -> Result<Option<&'static str>, MicFailure> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "auto" | "default" => Ok(None),
        "wasapi" => Ok(Some("wasapi")),
        "usbip" => Ok(Some("usbip")),
        _ => Err(MicFailure::UnsupportedBackend),
    }
}

pub fn is_valid_host_token(host: &str) -> bool {
    let trimmed = host.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 255
        && !trimmed
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b'/' || b == b'\\' || b == b'@')
}

pub fn build_upgrade_request(
    host: &str,
    port: u16,
    session_id: &str,
    backend: Option<&str>,
) -> Result<String, MicFailure> {
    let clean_host = host.trim().trim_matches(['[', ']']);
    if !is_valid_host_token(clean_host) || port == 0 {
        return Err(MicFailure::SecureConnection);
    }
    let session = Uuid::parse_str(session_id.trim()).map_err(|_| MicFailure::InactiveSession)?;
    if !session.to_string().eq_ignore_ascii_case(session_id.trim()) {
        return Err(MicFailure::InactiveSession);
    }
    let selection = match backend {
        None | Some("") => String::new(),
        Some("wasapi") => "X-PiuLink-Microphone-Backend: wasapi\r\n".to_string(),
        Some("usbip") => "X-PiuLink-Microphone-Backend: usbip\r\n".to_string(),
        Some(_) => return Err(MicFailure::UnsupportedBackend),
    };
    let authority = if clean_host.contains(':') {
        format!("[{clean_host}]:{port}")
    } else {
        format!("{clean_host}:{port}")
    };
    Ok(format!(
        "GET /v1/microphone HTTP/1.1\r\n\
         Host: {authority}\r\n\
         Connection: Upgrade\r\n\
         Upgrade: {PROTOCOL}\r\n\
         X-PiuLink-Session: {session}\r\n\
         {selection}\r\n"
    ))
}

fn is_retryable_io(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

pub fn read_upgrade_response(
    input: &mut impl Read,
    requested_backend: Option<&str>,
) -> Result<UpgradeInfo, MicFailure> {
    let mut header = Vec::with_capacity(256);
    while header.len() < HEADER_LIMIT {
        let mut byte = [0u8; 1];
        input
            .read_exact(&mut byte)
            .map_err(|_| MicFailure::Disconnected)?;
        if !matches!(byte[0], b'\r' | b'\n' | b' '..=b'~') {
            return Err(MicFailure::Disconnected);
        }
        header.push(byte[0]);
        if header.ends_with(b"\r\n\r\n") {
            return parse_upgrade_response(&header, requested_backend);
        }
    }
    Err(MicFailure::Disconnected)
}

fn read_upgrade_response_interruptible(
    input: &mut impl Read,
    requested_backend: Option<&str>,
    deadline: Instant,
    stop_flag: &AtomicBool,
) -> Result<UpgradeInfo, MicFailure> {
    let mut header = Vec::with_capacity(256);
    while header.len() < HEADER_LIMIT {
        if stop_flag.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(MicFailure::Disconnected);
        }
        let mut byte = [0u8; 1];
        match input.read(&mut byte) {
            Ok(0) => return Err(MicFailure::Disconnected),
            Ok(_) => {
                if !matches!(byte[0], b'\r' | b'\n' | b' '..=b'~') {
                    return Err(MicFailure::Disconnected);
                }
                header.push(byte[0]);
                if header.ends_with(b"\r\n\r\n") {
                    return parse_upgrade_response(&header, requested_backend);
                }
            }
            Err(err) if is_retryable_io(&err) => continue,
            Err(_) => return Err(MicFailure::Disconnected),
        }
    }
    Err(MicFailure::Disconnected)
}

pub fn parse_upgrade_response(
    header: &[u8],
    requested_backend: Option<&str>,
) -> Result<UpgradeInfo, MicFailure> {
    let text = std::str::from_utf8(header).map_err(|_| MicFailure::Disconnected)?;
    let head = text
        .strip_suffix("\r\n\r\n")
        .ok_or(MicFailure::Disconnected)?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or(MicFailure::Disconnected)?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().ok_or(MicFailure::Disconnected)?;
    if !version.starts_with("HTTP/1.") {
        return Err(MicFailure::Disconnected);
    }
    let code: u16 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(MicFailure::Disconnected)?;

    match code {
        101 => {}
        400 | 403 => return Err(MicFailure::InactiveSession),
        404 => return Err(MicFailure::UpdateHost),
        409 => return Err(MicFailure::HostBusy),
        503 => return Err(MicFailure::VirtualInput),
        _ => return Err(MicFailure::Disconnected),
    }

    let mut connection_val: Option<&str> = None;
    let mut upgrade_val: Option<&str> = None;
    let mut backend_val: Option<&str> = None;
    let mut input_val: Option<&str> = None;
    let mut fallback_device_val: Option<&str> = None;

    for line in lines {
        let (raw_name, raw_value) = line.split_once(':').ok_or(MicFailure::Disconnected)?;
        let name = raw_name.trim();
        let value = raw_value.trim();
        if name.eq_ignore_ascii_case("Connection") {
            if connection_val.replace(value).is_some() {
                return Err(MicFailure::Disconnected);
            }
        } else if name.eq_ignore_ascii_case("Upgrade") {
            if upgrade_val.replace(value).is_some() {
                return Err(MicFailure::Disconnected);
            }
        } else if name.eq_ignore_ascii_case("X-PiuLink-Microphone-Backend") {
            if backend_val.replace(value).is_some() {
                return Err(MicFailure::Disconnected);
            }
        } else if name.eq_ignore_ascii_case("X-PiuLink-Input") {
            if input_val.replace(value).is_some() {
                return Err(MicFailure::Disconnected);
            }
        } else if name.eq_ignore_ascii_case("X-PiuLink-Microphone-Device") {
            if fallback_device_val.replace(value).is_some() {
                return Err(MicFailure::Disconnected);
            }
        }
    }

    if !connection_val.is_some_and(|v| v.eq_ignore_ascii_case("Upgrade"))
        || upgrade_val != Some(PROTOCOL)
    {
        return Err(MicFailure::Disconnected);
    }

    if let Some(req_b) = requested_backend.filter(|s| !s.is_empty()) {
        if backend_val != Some(req_b) {
            return Err(MicFailure::UnsupportedBackend);
        }
    }

    let encoded_device = input_val
        .or(fallback_device_val)
        .ok_or(MicFailure::Disconnected)?;
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded_device)
        .map_err(|_| MicFailure::Disconnected)?;
    let name = String::from_utf8(decoded).map_err(|_| MicFailure::Disconnected)?;
    if name.trim().is_empty()
        || name.encode_utf16().count() > 256
        || name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
    {
        return Err(MicFailure::Disconnected);
    }

    let display_name = if backend_val == Some("usbip") {
        format!("{name}（USB/IP）")
    } else {
        name
    };
    Ok(UpgradeInfo {
        device_name: display_name,
        backend: backend_val.map(ToOwned::to_owned),
    })
}

#[derive(Debug, Clone)]
pub struct AckPacer {
    pub sent: u64,
    pub acknowledged: u64,
    pub ack_deadline: Option<Instant>,
}

impl Default for AckPacer {
    fn default() -> Self {
        Self::new()
    }
}

impl AckPacer {
    pub fn new() -> Self {
        Self {
            sent: 0,
            acknowledged: 0,
            ack_deadline: None,
        }
    }

    pub fn started(&self) -> bool {
        self.acknowledged > 0
    }

    pub fn can_send(&self) -> bool {
        self.sent.saturating_sub(self.acknowledged) < MAX_IN_FLIGHT
    }

    pub fn on_frame_sent(&mut self, now: Instant) {
        self.sent += 1;
        self.ack_deadline.get_or_insert_with(|| now + ACK_TIMEOUT);
    }

    pub fn on_ack_byte(&mut self, byte: u8, now: Instant) -> Result<(), MicFailure> {
        let received = if self.acknowledged == 0 {
            1
        } else {
            ACK_INTERVAL
        };
        if byte != 1 || self.sent.saturating_sub(self.acknowledged) < received {
            return Err(MicFailure::Disconnected);
        }
        self.acknowledged += received;
        self.ack_deadline = (self.sent != self.acknowledged).then(|| now + ACK_TIMEOUT);
        Ok(())
    }

    pub fn is_timed_out(&self, now: Instant) -> bool {
        self.ack_deadline.is_some_and(|at| now >= at)
    }
}

pub fn candidate_mic_capture_paths(
    env_override: Option<&str>,
    exe_path: Option<&Path>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(raw) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        out.push(PathBuf::from(raw));
    }
    if let Some(exe) = exe_path {
        if let Some(dir) = exe.parent() {
            // Bundled inside PiuLink.app/Contents/Helpers/PiuLinkStream.app/Contents/MacOS/PiuLinkStream
            // where PiuLinkMicrophoneCapture lives at PiuLink.app/Contents/Helpers/PiuLinkMicrophoneCapture
            out.push(dir.join("../../../PiuLinkMicrophoneCapture"));
            out.push(dir.join("../Helpers/PiuLinkMicrophoneCapture"));
            out.push(dir.join("PiuLinkMicrophoneCapture"));
            out.push(dir.join("../../Helpers/PiuLinkMicrophoneCapture"));
        }
    }
    out.push(PathBuf::from(
        "/Applications/PiuLink.app/Contents/Helpers/PiuLinkMicrophoneCapture",
    ));
    out
}

pub fn resolve_mic_capture_bin(
    env_override: Option<&str>,
    exe_path: Option<&Path>,
) -> Option<PathBuf> {
    candidate_mic_capture_paths(env_override, exe_path)
        .into_iter()
        .find(|p| p.is_file())
}

struct MicTransport {
    socket: TcpStream,
    connection: ClientConnection,
    device_name: String,
    pacer: AckPacer,
}

fn connect_tcp_interruptible(
    addrs: &[std::net::SocketAddr],
    timeout: Duration,
    stop_flag: &AtomicBool,
) -> Result<TcpStream, MicFailure> {
    let deadline = Instant::now() + timeout;
    for &addr in addrs {
        if stop_flag.load(Ordering::Acquire) {
            return Err(MicFailure::Disconnected);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(TcpStream::connect_timeout(&addr, remaining));
        });
        loop {
            if stop_flag.load(Ordering::Acquire) {
                return Err(MicFailure::Disconnected);
            }
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .min(CONNECT_POLL_SLICE);
            if wait.is_zero() {
                return Err(MicFailure::Disconnected);
            }
            match rx.recv_timeout(wait) {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        }
    }
    Err(MicFailure::Disconnected)
}

impl MicTransport {
    fn open(
        host: &str,
        port: u16,
        session_id: &str,
        host_pin: &str,
        backend: Option<&str>,
        stop_flag: &AtomicBool,
    ) -> Result<Self, MicFailure> {
        if stop_flag.load(Ordering::Acquire) {
            return Err(MicFailure::Disconnected);
        }
        let request = build_upgrade_request(host, port, session_id, backend)?;
        let identity = ClientIdentity::load_or_create().map_err(|_| MicFailure::SecureConnection)?;
        let tls_cfg = identity
            .rustls_config_pinned(Some(host_pin))
            .map_err(|_| MicFailure::SecureConnection)?;

        let clean_host = host.trim().trim_matches(['[', ']']);
        let addrs: Vec<_> = (clean_host, port)
            .to_socket_addrs()
            .map_err(|_| MicFailure::Disconnected)?
            .collect();
        let mut tcp = connect_tcp_interruptible(&addrs, OPEN_TIMEOUT, stop_flag)?;
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_read_timeout(Some(CONNECT_POLL_SLICE));
        let _ = tcp.set_write_timeout(Some(CONNECT_POLL_SLICE));

        let server_name = ServerName::try_from(clean_host.to_string())
            .or_else(|_| ServerName::try_from("piulink.local".to_string()))
            .map_err(|_| MicFailure::SecureConnection)?;
        let mut conn =
            ClientConnection::new(tls_cfg, server_name).map_err(|_| MicFailure::SecureConnection)?;

        // Complete TLS handshake with periodic stop_flag checks.
        let open_deadline = Instant::now() + OPEN_TIMEOUT;
        while conn.is_handshaking() {
            if stop_flag.load(Ordering::Acquire) || Instant::now() >= open_deadline {
                return Err(MicFailure::Disconnected);
            }
            while conn.wants_write() {
                match conn.write_tls(&mut tcp) {
                    Ok(0) => return Err(MicFailure::Disconnected),
                    Ok(_) => {}
                    Err(err) if is_retryable_io(&err) => {
                        if stop_flag.load(Ordering::Acquire) || Instant::now() >= open_deadline {
                            return Err(MicFailure::Disconnected);
                        }
                    }
                    Err(_) => return Err(MicFailure::Disconnected),
                }
            }
            if conn.wants_read() {
                match conn.read_tls(&mut tcp) {
                    Ok(0) => return Err(MicFailure::Disconnected),
                    Ok(_) => {
                        conn.process_new_packets()
                            .map_err(|_| MicFailure::SecureConnection)?;
                    }
                    Err(err) if is_retryable_io(&err) => {
                        if stop_flag.load(Ordering::Acquire) || Instant::now() >= open_deadline {
                            return Err(MicFailure::Disconnected);
                        }
                    }
                    Err(_) => return Err(MicFailure::Disconnected),
                }
            }
        }

        // Send HTTP Upgrade request and flush TLS records with periodic stop_flag checks.
        conn.writer()
            .write_all(request.as_bytes())
            .map_err(|_| MicFailure::Disconnected)?;
        while conn.wants_write() {
            if stop_flag.load(Ordering::Acquire) || Instant::now() >= open_deadline {
                return Err(MicFailure::Disconnected);
            }
            match conn.write_tls(&mut tcp) {
                Ok(0) => return Err(MicFailure::Disconnected),
                Ok(_) => {}
                Err(err) if is_retryable_io(&err) => continue,
                Err(_) => return Err(MicFailure::Disconnected),
            }
        }

        let mut stream = StreamOwned::new(conn, tcp);
        let upgrade_deadline = Instant::now() + UPGRADE_TIMEOUT;
        let info =
            read_upgrade_response_interruptible(&mut stream, backend, upgrade_deadline, stop_flag)?;
        let (mut connection, socket) = stream.into_parts();
        socket
            .set_nodelay(true)
            .map_err(|_| MicFailure::Disconnected)?;
        socket
            .set_nonblocking(true)
            .map_err(|_| MicFailure::Disconnected)?;
        connection.set_buffer_limit(Some(FRAME_BYTES * 2));
        Ok(Self {
            socket,
            connection,
            device_name: info.device_name,
            pacer: AckPacer::new(),
        })
    }

    fn started(&self) -> bool {
        self.pacer.started()
    }

    fn take_device_name(&mut self) -> String {
        std::mem::take(&mut self.device_name)
    }

    fn send(&mut self, frame: &[u8]) -> Result<(), MicFailure> {
        if !self.pacer.can_send() || self.connection.wants_write() {
            return Ok(());
        }
        self.connection
            .writer()
            .write_all(frame)
            .map_err(|_| MicFailure::Disconnected)?;
        self.pacer.on_frame_sent(Instant::now());
        self.flush()
    }

    fn pump(&mut self) -> Result<(), MicFailure> {
        self.flush()?;
        if self.connection.wants_read() {
            match self.connection.read_tls(&mut self.socket) {
                Ok(0) => return Err(MicFailure::Disconnected),
                Ok(_) => self
                    .connection
                    .process_new_packets()
                    .map(|_| ())
                    .map_err(|_| MicFailure::Disconnected)?,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return Err(MicFailure::Disconnected),
            }
        }
        let mut bytes = [0u8; 32];
        match self.connection.reader().read(&mut bytes) {
            Ok(0) => return Err(MicFailure::Disconnected),
            Ok(length) => {
                let now = Instant::now();
                for &b in &bytes[..length] {
                    self.pacer.on_ack_byte(b, now)?;
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return Err(MicFailure::Disconnected),
        }
        if self.pacer.is_timed_out(Instant::now()) {
            return Err(MicFailure::Disconnected);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), MicFailure> {
        if self.connection.wants_write() {
            match self.connection.write_tls(&mut self.socket) {
                Ok(0) => return Err(MicFailure::Disconnected),
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => return Err(MicFailure::Disconnected),
            }
        }
        Ok(())
    }
}

struct SharedMicState {
    snapshot: MicSnapshot,
    pending_toast: Option<String>,
}

pub struct MicrophoneController {
    host: String,
    companion_port: u16,
    session_id: Option<String>,
    host_pin: Option<String>,
    requested_backend_raw: String,
    capture_bin: Option<PathBuf>,
    shared: Arc<Mutex<SharedMicState>>,
    stop_flag: Option<Arc<AtomicBool>>,
    worker: Option<JoinHandle<()>>,
}

impl MicrophoneController {
    pub fn new(
        host: String,
        companion_port: u16,
        session_id: Option<String>,
        host_pin: Option<String>,
        requested_backend_raw: String,
        capture_bin: Option<PathBuf>,
    ) -> Self {
        let available = capture_bin.as_ref().is_some_and(|p| p.is_file());
        Self {
            host,
            companion_port: if companion_port == 0 {
                DEFAULT_COMPANION_PORT
            } else {
                companion_port
            },
            session_id,
            host_pin,
            requested_backend_raw,
            capture_bin,
            shared: Arc::new(Mutex::new(SharedMicState {
                snapshot: MicSnapshot {
                    available,
                    state: "off".to_string(),
                    detail: String::new(),
                },
                pending_toast: None,
            })),
            stop_flag: None,
            worker: None,
        }
    }

    pub fn from_env(
        host: String,
        session_id: Option<String>,
        host_pin: Option<String>,
    ) -> Self {
        let companion_port = std::env::var("PIULINK_COMPANION_PORT")
            .ok()
            .and_then(|s| s.trim().parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_COMPANION_PORT);
        let requested_backend = std::env::var("PIULINK_HOST_MIC").unwrap_or_default();
        let env_bin = std::env::var("PIULINK_MIC_CAPTURE_BIN").ok();
        let exe = std::env::current_exe().ok();
        let capture_bin = resolve_mic_capture_bin(env_bin.as_deref(), exe.as_deref());
        Self::new(
            host,
            companion_port,
            session_id,
            host_pin,
            requested_backend,
            capture_bin,
        )
    }

    pub fn is_available(&self) -> bool {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .available
    }

    pub fn is_active(&self) -> bool {
        let st = &self
            .shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .state;
        matches!(st.as_str(), "starting" | "on")
    }

    pub fn snapshot(&self) -> MicSnapshot {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
    }

    pub fn take_toast(&mut self) -> Option<String> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_toast
            .take()
    }

    pub fn toggle(&mut self) {
        if self.is_active() {
            self.set_enabled(false);
        } else {
            self.set_enabled(true);
        }
    }

    pub fn set_enabled(&mut self, enable: bool) {
        if !enable {
            self.stop_with_toast(true);
            return;
        }
        if self.is_active() {
            return;
        }
        self.reap_finished_worker();

        let Some(capture_bin) = self.capture_bin.clone().filter(|p| p.is_file()) else {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.snapshot.available = false;
            g.snapshot.state = "off".into();
            g.snapshot.detail = "未找到 PiuLinkMicrophoneCapture 麦克风采集组件。".into();
            g.pending_toast = Some("麦克风不可用：缺少采集组件".into());
            return;
        };

        let backend = match normalize_backend(&self.requested_backend_raw) {
            Ok(b) => b.map(ToOwned::to_owned),
            Err(err) => {
                let msg = err.message();
                let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                g.snapshot.state = "off".into();
                g.snapshot.detail = msg.clone();
                g.pending_toast = Some(msg);
                return;
            }
        };

        let host_pin = match resolve_host_pin_for_target(&self.host, self.host_pin.as_deref()) {
            Ok(pin) => pin,
            Err(_) => {
                let msg = MicFailure::SecureConnection.message();
                let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                g.snapshot.state = "off".into();
                g.snapshot.detail = msg.clone();
                g.pending_toast = Some(msg);
                return;
            }
        };

        let session_id = self
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|s| Uuid::parse_str(s).is_ok())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| Uuid::new_v4().to_string());

        let stop_flag = Arc::new(AtomicBool::new(false));
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.snapshot.available = true;
            g.snapshot.state = "starting".into();
            g.snapshot.detail = "正在连接远程虚拟麦克风…".into();
            g.pending_toast = Some("正在开启麦克风回传…".into());
        }

        let host = self.host.clone();
        let port = self.companion_port;
        let shared = Arc::clone(&self.shared);
        let flag = Arc::clone(&stop_flag);
        match thread::Builder::new()
            .name("piulink-mac-mic".into())
            .spawn(move || {
                run_mic_worker(
                    &host,
                    port,
                    &session_id,
                    &host_pin,
                    backend.as_deref(),
                    &capture_bin,
                    &flag,
                    &shared,
                );
            }) {
            Ok(handle) => {
                self.stop_flag = Some(stop_flag);
                self.worker = Some(handle);
            }
            Err(err) => {
                let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                g.snapshot.state = "off".into();
                g.snapshot.detail = format!("无法启动麦克风线程：{err}");
                g.pending_toast = Some("无法启动麦克风线程".into());
            }
        }
    }

    pub fn stop(&mut self) {
        self.stop_with_toast(false);
    }

    fn stop_with_toast(&mut self, notify: bool) {
        let was_active = self.is_active();
        if let Some(ref flag) = self.stop_flag {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        self.stop_flag = None;
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.snapshot.state = "off".into();
        if was_active {
            g.snapshot.detail.clear();
            if notify {
                g.pending_toast = Some("麦克风回传 · 已关闭".into());
            }
        }
    }

    fn reap_finished_worker(&mut self) {
        if self.worker.as_ref().is_some_and(|h| h.is_finished()) {
            if let Some(h) = self.worker.take() {
                let _ = h.join();
            }
            self.stop_flag = None;
        }
    }
}

impl Drop for MicrophoneController {
    fn drop(&mut self) {
        self.stop();
    }
}

fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[allow(clippy::too_many_arguments)]
fn run_mic_worker(
    host: &str,
    port: u16,
    session_id: &str,
    host_pin: &str,
    backend: Option<&str>,
    capture_bin: &Path,
    stop_flag: &Arc<AtomicBool>,
    shared: &Arc<Mutex<SharedMicState>>,
) {
    let fail = |err: MicFailure| {
        if stop_flag.load(Ordering::Acquire) {
            return;
        }
        let msg = err.message();
        let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
        g.snapshot.state = "off".into();
        g.snapshot.detail = msg.clone();
        g.pending_toast = Some(msg);
    };

    // Spawn PiuLinkMicrophoneCapture first and wait for the first captured PCM frame before
    // upgrading /v1/microphone. This prevents macOS TCC permission prompts (>5s) from hitting
    // the remote Host's idle timeout or prematurely switching the Host's default recording device.
    let mut child = match Command::new(capture_bin)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            fail(MicFailure::LocalCapture(format!(
                "启动采集组件失败：{err}"
            )));
            return;
        }
    };

    let stderr_buf = Arc::new(Mutex::new(String::new()));
    let mut stderr_handle = child.stderr.take().map(|mut stderr| {
        let sink = Arc::clone(&stderr_buf);
        thread::spawn(move || {
            let mut buf = [0u8; 512];
            let mut collected = Vec::new();
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if collected.len() < STDERR_CAPTURE_LIMIT {
                            let remain = STDERR_CAPTURE_LIMIT - collected.len();
                            collected.extend_from_slice(&buf[..n.min(remain)]);
                        }
                    }
                }
            }
            if !collected.is_empty() {
                let text = String::from_utf8_lossy(&collected).trim().to_string();
                if !text.is_empty() {
                    *sink.lock().unwrap_or_else(|e| e.into_inner()) = text;
                }
            }
        })
    });

    let Some(mut stdout) = child.stdout.take() else {
        kill_and_reap(&mut child);
        if let Some(h) = stderr_handle.take() {
            let _ = h.join();
        }
        fail(MicFailure::LocalCapture("无法读取采集音频管道".into()));
        return;
    };

    // Bounded channel ensures slow networks drop excess PCM frames cleanly without
    // blocking the helper or accumulating stale speech latency.
    let (frame_tx, frame_rx) = mpsc::sync_channel::<[u8; FRAME_BYTES]>(4);
    let reader_stop = Arc::clone(stop_flag);
    let reader_handle = thread::spawn(move || {
        let mut buf = [0u8; FRAME_BYTES];
        while !reader_stop.load(Ordering::Acquire) {
            if stdout.read_exact(&mut buf).is_err() {
                break;
            }
            match frame_tx.try_send(buf) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
                Err(mpsc::TrySendError::Disconnected(_)) => break,
            }
        }
    });

    // Wait for the first captured PCM frame (completing any macOS TCC consent dialog)
    // before opening the remote /v1/microphone upgrade.
    let first_frame = loop {
        if stop_flag.load(Ordering::Acquire) {
            kill_and_reap(&mut child);
            let _ = reader_handle.join();
            if let Some(h) = stderr_handle.take() {
                let _ = h.join();
            }
            return;
        }
        match frame_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(frame) => break frame,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let code = child.wait().ok().and_then(|st| st.code()).unwrap_or(-1);
                let _ = reader_handle.join();
                if let Some(h) = stderr_handle.take() {
                    let _ = h.join();
                }
                let stderr_detail = stderr_buf
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .trim()
                    .to_string();
                let err = match code {
                    2 => MicFailure::PermissionDenied,
                    3 if !stderr_detail.is_empty() => MicFailure::LocalCapture(format!(
                        "未检测到可用的音频输入设备（{stderr_detail}）"
                    )),
                    3 => MicFailure::LocalCapture("未检测到可用的音频输入设备".into()),
                    _ if !stderr_detail.is_empty() => MicFailure::LocalCapture(format!(
                        "采集进程异常退出（代码 {code}：{stderr_detail}）"
                    )),
                    _ => MicFailure::LocalCapture(format!("采集进程异常退出（代码 {code}）")),
                };
                fail(err);
                return;
            }
        }
    };

    let mut transport = match MicTransport::open(
        host,
        port,
        session_id,
        host_pin,
        backend,
        stop_flag.as_ref(),
    ) {
        Ok(t) => t,
        Err(err) => {
            kill_and_reap(&mut child);
            let _ = reader_handle.join();
            if let Some(h) = stderr_handle.take() {
                let _ = h.join();
            }
            fail(err);
            return;
        }
    };

    let mut announced_ready = false;
    let mut failure: Option<MicFailure> = None;

    if let Err(err) = transport.send(&first_frame) {
        failure = Some(err);
    }

    while failure.is_none() && !stop_flag.load(Ordering::Acquire) {
        if let Err(err) = transport.pump() {
            failure = Some(err);
            break;
        }
        if !announced_ready && transport.started() {
            announced_ready = true;
            let dev = transport.take_device_name();
            let detail = format!("麦克风已回传至「{dev}」");
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            g.snapshot.state = "on".into();
            g.snapshot.detail = detail.clone();
            g.pending_toast = Some(detail);
        }

        let mut helper_closed = false;
        loop {
            match frame_rx.try_recv() {
                Ok(frame) => {
                    if let Err(err) = transport.send(&frame) {
                        failure = Some(err);
                        break;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    helper_closed = true;
                    break;
                }
            }
        }
        if failure.is_some() {
            break;
        }
        if helper_closed {
            if !stop_flag.load(Ordering::Acquire) {
                let code = child
                    .wait()
                    .ok()
                    .and_then(|st| st.code())
                    .unwrap_or(-1);
                if let Some(h) = stderr_handle.take() {
                    let _ = h.join();
                }
                let stderr_detail = stderr_buf
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .trim()
                    .to_string();
                failure = Some(match code {
                    2 => MicFailure::PermissionDenied,
                    3 if !stderr_detail.is_empty() => {
                        MicFailure::LocalCapture(format!("未检测到可用的音频输入设备（{stderr_detail}）"))
                    }
                    3 => MicFailure::LocalCapture("未检测到可用的音频输入设备".into()),
                    _ if !stderr_detail.is_empty() => MicFailure::LocalCapture(format!(
                        "采集进程异常退出（代码 {code}：{stderr_detail}）"
                    )),
                    _ => MicFailure::LocalCapture(format!("采集进程异常退出（代码 {code}）")),
                });
            }
            break;
        }

        thread::sleep(PACKET_POLL);
    }

    kill_and_reap(&mut child);
    drop(frame_rx);
    let _ = reader_handle.join();
    if let Some(h) = stderr_handle.take() {
        let _ = h.join();
    }

    if let Some(err) = failure {
        fail(err);
    } else {
        let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
        g.snapshot.state = "off".into();
        g.snapshot.detail.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_UUID: &str = "6440a733-0212-492d-a919-7682f25bcb48";

    fn sample_upgrade_response(device_name: &str, backend: Option<&str>) -> String {
        let b_hdr = backend
            .map(|b| format!("X-PiuLink-Microphone-Backend: {b}\r\n"))
            .unwrap_or_default();
        format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Connection: Upgrade\r\n\
             Upgrade: {PROTOCOL}\r\n\
             {b_hdr}\
             X-PiuLink-Input: {}\r\n\r\n",
            base64::engine::general_purpose::STANDARD.encode(device_name)
        )
    }

    #[test]
    fn builds_valid_upgrade_request_and_rejects_invalid_inputs() {
        let req = build_upgrade_request("192.168.1.20", 48011, SAMPLE_UUID, Some("wasapi")).unwrap();
        assert!(req.starts_with("GET /v1/microphone HTTP/1.1\r\n"));
        assert!(req.contains("Host: 192.168.1.20:48011\r\n"));
        assert!(req.contains("Connection: Upgrade\r\n"));
        assert!(req.contains("Upgrade: piulink-microphone-v1\r\n"));
        assert!(req.contains(&format!("X-PiuLink-Session: {SAMPLE_UUID}\r\n")));
        assert!(req.contains("X-PiuLink-Microphone-Backend: wasapi\r\n"));
        assert!(req.ends_with("\r\n\r\n"));

        let v6 = build_upgrade_request("fd00::1", 48011, SAMPLE_UUID, None).unwrap();
        assert!(v6.contains("Host: [fd00::1]:48011\r\n"));
        assert!(!v6.contains("X-PiuLink-Microphone-Backend:"));

        assert_eq!(
            build_upgrade_request("192.168.1.20\r\nEvil: 1", 48011, SAMPLE_UUID, None),
            Err(MicFailure::SecureConnection)
        );
        assert_eq!(
            build_upgrade_request("192.168.1.20", 48011, "not-a-uuid", None),
            Err(MicFailure::InactiveSession)
        );
        assert_eq!(
            build_upgrade_request("192.168.1.20", 48011, SAMPLE_UUID, Some("invalid")),
            Err(MicFailure::UnsupportedBackend)
        );
    }

    #[test]
    fn parses_upgrade_response_statuses_headers_and_device_names() {
        let ok = sample_upgrade_response("PiuLink 虚拟麦克风", None);
        let parsed = read_upgrade_response(&mut ok.as_bytes(), None).unwrap();
        assert_eq!(parsed.device_name, "PiuLink 虚拟麦克风");
        assert_eq!(parsed.backend, None);

        let usb = sample_upgrade_response("PiuLink 虚拟麦克风", Some("usbip"));
        let parsed_usb = read_upgrade_response(&mut usb.as_bytes(), Some("usbip")).unwrap();
        assert_eq!(parsed_usb.device_name, "PiuLink 虚拟麦克风（USB/IP）");
        assert_eq!(parsed_usb.backend.as_deref(), Some("usbip"));

        assert_eq!(
            read_upgrade_response(&mut usb.as_bytes(), Some("wasapi")),
            Err(MicFailure::UnsupportedBackend)
        );
        assert_eq!(
            read_upgrade_response(&mut b"HTTP/1.1 404 Not Found\r\n\r\n".as_slice(), None),
            Err(MicFailure::UpdateHost)
        );
        assert_eq!(
            read_upgrade_response(&mut b"HTTP/1.1 409 Conflict\r\n\r\n".as_slice(), None),
            Err(MicFailure::HostBusy)
        );
        assert_eq!(
            read_upgrade_response(&mut b"HTTP/1.1 503 Service Unavailable\r\n\r\n".as_slice(), None),
            Err(MicFailure::VirtualInput)
        );
        assert_eq!(
            read_upgrade_response(&mut b"HTTP/1.1 403 Forbidden\r\n\r\n".as_slice(), None),
            Err(MicFailure::InactiveSession)
        );

        let forged = sample_upgrade_response("bad\nname", None);
        assert_eq!(
            read_upgrade_response(&mut forged.as_bytes(), None),
            Err(MicFailure::Disconnected)
        );
    }

    #[test]
    fn ack_pacer_enforces_initial_ack_interval_window_and_timeout() {
        let mut pacer = AckPacer::new();
        let t0 = Instant::now();
        assert!(!pacer.started());
        assert!(pacer.can_send());

        // 1st frame -> 1-byte ACK acknowledges 1 frame immediately
        pacer.on_frame_sent(t0);
        assert_eq!(pacer.sent, 1);
        pacer.on_ack_byte(1, t0 + Duration::from_millis(20)).unwrap();
        assert!(pacer.started());
        assert_eq!(pacer.acknowledged, 1);
        assert!(pacer.ack_deadline.is_none());

        // Next 5 frames -> next ACK acknowledges 5 frames
        for i in 0..5 {
            pacer.on_frame_sent(t0 + Duration::from_millis(40 + i * 20));
        }
        assert_eq!(pacer.sent, 6);
        pacer.on_ack_byte(1, t0 + Duration::from_millis(150)).unwrap();
        assert_eq!(pacer.acknowledged, 6);

        // Fill in-flight window to MAX_IN_FLIGHT (20) -> can_send becomes false
        for i in 0..MAX_IN_FLIGHT {
            assert!(pacer.can_send());
            pacer.on_frame_sent(t0 + Duration::from_millis(200 + i));
        }
        assert!(!pacer.can_send());
        assert!(!pacer.is_timed_out(t0 + Duration::from_secs(2)));
        assert!(pacer.is_timed_out(t0 + ACK_TIMEOUT + Duration::from_secs(1)));

        // Invalid ACK byte is rejected
        assert_eq!(pacer.on_ack_byte(2, t0), Err(MicFailure::Disconnected));
    }

    #[test]
    fn candidate_helper_paths_prioritize_env_and_bundle_helpers() {
        let exe = Path::new("/Applications/PiuLink.app/Contents/Helpers/PiuLinkStream.app/Contents/MacOS/PiuLinkStream");
        let paths = candidate_mic_capture_paths(Some("/custom/mic-helper"), Some(exe));
        assert_eq!(paths[0], PathBuf::from("/custom/mic-helper"));
        assert_eq!(
            paths[1],
            PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkStream.app/Contents/MacOS/../../../PiuLinkMicrophoneCapture")
        );
        assert_eq!(
            paths[2],
            PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkStream.app/Contents/MacOS/../Helpers/PiuLinkMicrophoneCapture")
        );
    }

    #[test]
    fn interruptible_upgrade_read_respects_stop_flag_and_retries_timeouts() {
        struct FlakyReader {
            data: Vec<u8>,
            pos: usize,
            timeouts_before_byte: usize,
            remaining_timeouts: usize,
        }
        impl Read for FlakyReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.remaining_timeouts > 0 {
                    self.remaining_timeouts -= 1;
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "slice timeout"));
                }
                if self.pos >= self.data.len() {
                    return Ok(0);
                }
                buf[0] = self.data[self.pos];
                self.pos += 1;
                self.remaining_timeouts = self.timeouts_before_byte;
                Ok(1)
            }
        }

        let stop = AtomicBool::new(false);
        let ok = sample_upgrade_response("PiuLink 虚拟麦克风", Some("wasapi"));
        let mut reader = FlakyReader {
            data: ok.into_bytes(),
            pos: 0,
            timeouts_before_byte: 1,
            remaining_timeouts: 2,
        };
        let parsed = read_upgrade_response_interruptible(
            &mut reader,
            Some("wasapi"),
            Instant::now() + Duration::from_secs(5),
            &stop,
        )
        .unwrap();
        assert_eq!(parsed.device_name, "PiuLink 虚拟麦克风");
        assert_eq!(parsed.backend.as_deref(), Some("wasapi"));

        // When stop_flag is set, a stalled reader aborts immediately.
        struct AlwaysTimeoutReader;
        impl Read for AlwaysTimeoutReader {
            fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::TimedOut, "stalled"))
            }
        }
        stop.store(true, Ordering::SeqCst);
        assert_eq!(
            read_upgrade_response_interruptible(
                &mut AlwaysTimeoutReader,
                None,
                Instant::now() + Duration::from_secs(25),
                &stop,
            ),
            Err(MicFailure::Disconnected)
        );
    }
}
