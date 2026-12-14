//! Wire protocol (`piulink-terminal-v1`), JSON models, ring buffer, and preview extraction.

use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Read, Write};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

pub const PROTOCOL_VERSION: u32 = 1;
pub const UPGRADE_PROTOCOL: &str = "piulink-terminal-v1";
pub const MAX_FRAME_PAYLOAD_BYTES: usize = 2 * 1024 * 1024;
pub const RING_BUFFER_CAPACITY_BYTES: usize = 256 * 1024;
pub const PERSISTED_TRANSCRIPT_MAX_BYTES: usize = 128 * 1024;

pub const FRAME_OUTPUT: u8 = 0x01;
pub const FRAME_INPUT: u8 = 0x02;
pub const FRAME_RESIZE: u8 = 0x03;
pub const FRAME_PING: u8 = 0x04;
pub const FRAME_PONG: u8 = 0x05;
pub const FRAME_EXIT: u8 = 0x06;
pub const FRAME_META: u8 = 0x07;

// Internal local-pipe control frames (never emitted over external mTLS).
pub const PIPE_FRAME_AUTH: u8 = 0x10;
pub const PIPE_FRAME_PID: u8 = 0x11;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalFrame {
    pub frame_type: u8,
    pub payload: Vec<u8>,
}

impl TerminalFrame {
    pub fn new(frame_type: u8, payload: Vec<u8>) -> Self {
        Self { frame_type, payload }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSessionInfo {
    pub id: String,
    pub short_id: String,
    pub title: String,
    pub shell: String,
    pub mode: String,
    pub status: String,
    pub pid: Option<u32>,
    pub cols: u16,
    pub rows: u16,
    pub created_at_utc: String,
    pub last_active_at_utc: String,
    pub exit_code: Option<i32>,
    pub attached_clients: usize,
    pub local_window_open: bool,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalSessionsResponse {
    pub protocol_version: u32,
    pub platform: String,
    pub default_shell: String,
    pub supports_admin: bool,
    pub sessions: Vec<TerminalSessionInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalTranscriptResponse {
    pub id: String,
    pub short_id: String,
    pub status: String,
    pub mode: String,
    pub exit_code: Option<i32>,
    pub transcript_base64: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTerminalSessionRequest {
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
    #[serde(default)]
    pub open_local_window: Option<bool>,
}

pub fn utc_now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

pub fn is_valid_session_id(id: &str) -> bool {
    let len = id.len();
    (4..=64).contains(&len)
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn encode_resize_payload(cols: u16, rows: u16) -> [u8; 4] {
    let c = cols.max(1);
    let r = rows.max(1);
    let mut out = [0u8; 4];
    out[0..2].copy_from_slice(&c.to_be_bytes());
    out[2..4].copy_from_slice(&r.to_be_bytes());
    out
}

pub fn decode_resize_payload(payload: &[u8]) -> Option<(u16, u16)> {
    if payload.len() != 4 {
        return None;
    }
    let cols = u16::from_be_bytes([payload[0], payload[1]]);
    let rows = u16::from_be_bytes([payload[2], payload[3]]);
    if (1..=500).contains(&cols) && (1..=500).contains(&rows) {
        Some((cols, rows))
    } else {
        None
    }
}

pub fn encode_exit_payload(exit_code: i32) -> [u8; 4] {
    exit_code.to_be_bytes()
}

pub fn decode_exit_payload(payload: &[u8]) -> Option<i32> {
    if payload.len() != 4 {
        return None;
    }
    Some(i32::from_be_bytes([
        payload[0], payload[1], payload[2], payload[3],
    ]))
}

pub fn encode_pid_payload(pid: u32) -> [u8; 4] {
    (pid as i32).to_be_bytes()
}

pub fn decode_pid_payload(payload: &[u8]) -> Option<u32> {
    if payload.len() != 4 {
        return None;
    }
    let val = i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
    u32::try_from(val).ok()
}

#[cfg(test)]
pub fn encode_frame(frame_type: u8, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(5 + payload.len());
    buf.push(frame_type);
    buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    buf.extend_from_slice(payload);
    buf
}

pub fn write_frame<W: Write + ?Sized>(
    writer: &mut W,
    frame_type: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    let mut header = [0u8; 5];
    header[0] = frame_type;
    header[1..5].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    writer.write_all(&header)?;
    if !payload.is_empty() {
        writer.write_all(payload)?;
    }
    writer.flush()
}

pub fn read_frame<R: Read + ?Sized>(
    reader: &mut R,
    max_payload_bytes: usize,
) -> std::io::Result<Option<TerminalFrame>> {
    let mut header = [0u8; 5];
    match reader.read(&mut header[..1]) {
        Ok(0) => return Ok(None),
        Ok(_) => {}
        Err(err) => return Err(err),
    }
    reader.read_exact(&mut header[1..5])?;
    let frame_type = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    if len > max_payload_bytes {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            format!("Terminal frame payload too large: {len} bytes"),
        ));
    }
    let mut payload = vec![0u8; len];
    if len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok(Some(TerminalFrame {
        frame_type,
        payload,
    }))
}

/// Stateful frame reader that safely survives `WouldBlock`/`TimedOut` interruptions
/// between partial reads and supports pre-buffered bytes from an HTTP `BufReader`.
pub struct IncrementalFrameReader {
    buf: Vec<u8>,
    max_payload_bytes: usize,
}

pub enum PollFrame {
    Frame(TerminalFrame),
    WouldBlock,
    Eof,
}

impl IncrementalFrameReader {
    pub fn new(initial_bytes: Vec<u8>, max_payload_bytes: usize) -> Self {
        Self {
            buf: initial_bytes,
            max_payload_bytes,
        }
    }

    /// Try to extract a complete frame already in the internal buffer.
    pub fn try_pop_buffered(&mut self) -> std::io::Result<Option<TerminalFrame>> {
        if self.buf.len() < 5 {
            return Ok(None);
        }
        let frame_type = self.buf[0];
        let len =
            u32::from_be_bytes([self.buf[1], self.buf[2], self.buf[3], self.buf[4]]) as usize;
        if len > self.max_payload_bytes {
            return Err(std::io::Error::new(
                ErrorKind::InvalidData,
                format!("Terminal frame payload too large: {len} bytes"),
            ));
        }
        let total = 5 + len;
        if self.buf.len() < total {
            return Ok(None);
        }
        let payload = self.buf[5..total].to_vec();
        self.buf.drain(..total);
        Ok(Some(TerminalFrame {
            frame_type,
            payload,
        }))
    }

    /// Poll `reader` once (non-blocking or short-timeout) and return a frame if ready.
    pub fn poll_read<R: Read + ?Sized>(&mut self, reader: &mut R) -> std::io::Result<PollFrame> {
        if let Some(frame) = self.try_pop_buffered()? {
            return Ok(PollFrame::Frame(frame));
        }
        let mut tmp = [0u8; 4096];
        match reader.read(&mut tmp) {
            Ok(0) => Ok(PollFrame::Eof),
            Ok(n) => {
                self.buf.extend_from_slice(&tmp[..n]);
                if let Some(frame) = self.try_pop_buffered()? {
                    Ok(PollFrame::Frame(frame))
                } else {
                    Ok(PollFrame::WouldBlock)
                }
            }
            Err(err)
                if err.kind() == ErrorKind::WouldBlock
                    || err.kind() == ErrorKind::TimedOut
                    || err.kind() == ErrorKind::Interrupted =>
            {
                Ok(PollFrame::WouldBlock)
            }
            Err(err) => Err(err),
        }
    }
}

/// Fixed-capacity byte ring buffer for terminal scrollback replay and transcript tail.
pub struct TerminalRingBuffer {
    buffer: Vec<u8>,
    start: usize,
    count: usize,
}

impl TerminalRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer: vec![0u8; capacity.max(1)],
            start: 0,
            count: 0,
        }
    }

    pub fn append(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let cap = self.buffer.len();
        if data.len() >= cap {
            self.buffer.copy_from_slice(&data[data.len() - cap..]);
            self.start = 0;
            self.count = cap;
            return;
        }
        let write_pos = (self.start + self.count) % cap;
        let first_part = data.len().min(cap - write_pos);
        self.buffer[write_pos..write_pos + first_part].copy_from_slice(&data[..first_part]);
        let remaining = data.len() - first_part;
        if remaining > 0 {
            self.buffer[..remaining].copy_from_slice(&data[first_part..]);
        }
        let total = self.count + data.len();
        if total > cap {
            let overflow = total - cap;
            self.start = (self.start + overflow) % cap;
            self.count = cap;
        } else {
            self.count = total;
        }
    }

    pub fn snapshot(&self, max_tail_bytes: Option<usize>) -> Vec<u8> {
        if self.count == 0 {
            return Vec::new();
        }
        let cap = self.buffer.len();
        let take = match max_tail_bytes {
            Some(max) => self.count.min(max),
            None => self.count,
        };
        if take == 0 {
            return Vec::new();
        }
        let offset = self.count - take;
        let start = (self.start + offset) % cap;
        let mut out = vec![0u8; take];
        let first_part = take.min(cap - start);
        out[..first_part].copy_from_slice(&self.buffer[start..start + first_part]);
        if take > first_part {
            out[first_part..].copy_from_slice(&self.buffer[..take - first_part]);
        }
        out
    }
}

/// Strip ANSI escape sequences (CSI, OSC, and 2-byte ESC sequences) from UTF-8 text.
pub fn strip_ansi_escapes(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1B {
            i += 1;
            if i >= bytes.len() {
                break;
            }
            match bytes[i] {
                b'[' => {
                    // CSI: ESC [ [0-?]* [ -/]* [@-~]
                    i += 1;
                    while i < bytes.len() && (0x30..=0x3F).contains(&bytes[i]) {
                        i += 1;
                    }
                    while i < bytes.len() && (0x20..=0x2F).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() && (0x40..=0x7E).contains(&bytes[i]) {
                        i += 1;
                    }
                }
                b']' => {
                    // OSC: ESC ] ... (BEL or ESC \)
                    i += 1;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                }
                0x40..=0x5F => {
                    // 2-byte Fe escape sequence
                    i += 1;
                }
                _ => {
                    i += 1;
                }
            }
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Extract the latest printable non-empty line (up to 120 chars) for session list preview.
pub fn extract_preview(current_preview: &str, chunk: &[u8]) -> String {
    let text = String::from_utf8_lossy(chunk);
    let cleaned = strip_ansi_escapes(&text);
    for raw_line in cleaned.split(['\r', '\n']).rev() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let filtered: String = trimmed
            .chars()
            .filter(|ch| !ch.is_control())
            .take(120)
            .collect();
        let result = filtered.trim();
        if !result.is_empty() {
            return result.to_string();
        }
    }
    current_preview.to_string()
}
