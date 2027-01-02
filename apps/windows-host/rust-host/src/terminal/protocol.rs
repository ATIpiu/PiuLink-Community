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
    /// Up to 32 bytes immediately preceding `buffer[start]` that were evicted on wraparound,
    /// allowing `snapshot` to detect and skip partial ANSI CSI sequences split across wrap.
    evicted_prefix: [u8; 32],
    evicted_prefix_len: usize,
}

impl TerminalRingBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer: vec![0u8; capacity.max(1)],
            start: 0,
            count: 0,
            evicted_prefix: [0u8; 32],
            evicted_prefix_len: 0,
        }
    }

    fn record_evicted_prefix(&mut self, evicted: &[u8]) {
        if evicted.is_empty() {
            return;
        }
        if evicted.len() >= 32 {
            self.evicted_prefix
                .copy_from_slice(&evicted[evicted.len() - 32..]);
            self.evicted_prefix_len = 32;
        } else {
            let keep_old = (32 - evicted.len()).min(self.evicted_prefix_len);
            if keep_old > 0 {
                let old_start = self.evicted_prefix_len - keep_old;
                self.evicted_prefix.copy_within(old_start..self.evicted_prefix_len, 0);
            }
            self.evicted_prefix[keep_old..keep_old + evicted.len()].copy_from_slice(evicted);
            self.evicted_prefix_len = keep_old + evicted.len();
        }
    }

    fn read_linear_range(&self, logical_offset: usize, len: usize, dst: &mut [u8]) {
        if len == 0 {
            return;
        }
        let cap = self.buffer.len();
        let start = (self.start + logical_offset) % cap;
        let first_part = len.min(cap - start);
        dst[..first_part].copy_from_slice(&self.buffer[start..start + first_part]);
        if len > first_part {
            dst[first_part..len].copy_from_slice(&self.buffer[..len - first_part]);
        }
    }

    pub fn append(&mut self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let cap = self.buffer.len();
        if data.len() >= cap {
            let dropped_from_data = data.len() - cap;
            if dropped_from_data >= 32 {
                self.record_evicted_prefix(&data[dropped_from_data - 32..dropped_from_data]);
            } else {
                let need_from_old = (32 - dropped_from_data).min(self.count);
                if need_from_old > 0 {
                    let mut tmp = [0u8; 32];
                    self.read_linear_range(
                        self.count - need_from_old,
                        need_from_old,
                        &mut tmp[..need_from_old],
                    );
                    self.record_evicted_prefix(&tmp[..need_from_old]);
                }
                self.record_evicted_prefix(&data[..dropped_from_data]);
            }
            self.buffer.copy_from_slice(&data[data.len() - cap..]);
            self.start = 0;
            self.count = cap;
            return;
        }
        let total = self.count + data.len();
        if total > cap {
            let overflow = total - cap;
            let keep_evicted = overflow.min(32);
            let mut tmp = [0u8; 32];
            self.read_linear_range(overflow - keep_evicted, keep_evicted, &mut tmp[..keep_evicted]);
            self.record_evicted_prefix(&tmp[..keep_evicted]);
        }
        let write_pos = (self.start + self.count) % cap;
        let first_part = data.len().min(cap - write_pos);
        self.buffer[write_pos..write_pos + first_part].copy_from_slice(&data[..first_part]);
        let remaining = data.len() - first_part;
        if remaining > 0 {
            self.buffer[..remaining].copy_from_slice(&data[first_part..]);
        }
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
        let take = match max_tail_bytes {
            Some(max) => self.count.min(max),
            None => self.count,
        };
        if take == 0 {
            return Vec::new();
        }
        let offset = self.count - take;
        let mut out = vec![0u8; take];
        self.read_linear_range(offset, take, &mut out);

        // If bytes were truncated before `out[0]` (either via wraparound or `max_tail_bytes`),
        // align the leading edge so we never emit orphan UTF-8 continuation bytes or partial CSI tails.
        let front_was_cut = offset > 0 || self.evicted_prefix_len > 0;
        if front_was_cut {
            // Reconstruct up to 32 bytes immediately preceding `out[0]`.
            let mut lookback = [0u8; 32];
            let lookback_len = if offset >= 32 {
                self.read_linear_range(offset - 32, 32, &mut lookback);
                32
            } else {
                let from_evicted = (32 - offset).min(self.evicted_prefix_len);
                if from_evicted > 0 {
                    let ev_start = self.evicted_prefix_len - from_evicted;
                    lookback[..from_evicted]
                        .copy_from_slice(&self.evicted_prefix[ev_start..self.evicted_prefix_len]);
                }
                if offset > 0 {
                    self.read_linear_range(0, offset, &mut lookback[from_evicted..from_evicted + offset]);
                }
                from_evicted + offset
            };
            let trim_front = leading_utf8_and_csi_trim_offset(&lookback[..lookback_len], &out);
            if trim_front > 0 {
                out.drain(..trim_front);
            }
        }
        out
    }
}

/// Computes how many leading bytes of `slice` must be skipped when `preceding` (up to 32 bytes)
/// was truncated right before `slice[0]`, advancing past leading UTF-8 continuation bytes
/// (`10xxxxxx`) and incomplete ANSI CSI escape tails.
fn leading_utf8_and_csi_trim_offset(preceding: &[u8], slice: &[u8]) -> usize {
    let mut cut = 0usize;
    while cut < slice.len() && (slice[cut] & 0xC0) == 0x80 {
        cut += 1;
    }

    // Build a small combined window `[preceding (<=32 bytes) | slice[..cut]]` to check for an
    // unterminated ESC / CSI sequence that began before `cut`.
    let pre_len = preceding.len().min(32);
    let pre = &preceding[preceding.len() - pre_len..];
    let head_copied = cut.min(32);
    let mut window = [0u8; 64];
    window[..pre.len()].copy_from_slice(pre);
    window[pre.len()..pre.len() + head_copied].copy_from_slice(&slice[cut - head_copied..cut]);
    let win = &window[..pre.len() + head_copied];

    if let Some(esc_pos) = win.iter().rposition(|&b| b == 0x1B) {
        let between = &win[esc_pos + 1..];
        let in_incomplete_csi = if between.is_empty() {
            slice
                .get(cut)
                .is_some_and(|&b| b == b'[' || (0x40..=0x7E).contains(&b))
        } else if between[0] == b'[' {
            between[1..].iter().all(|&b| (0x20..=0x3F).contains(&b))
        } else {
            false
        };
        if in_incomplete_csi {
            let limit = (cut + 32).min(slice.len());
            let mut pos = cut;
            if between.is_empty() && slice.get(pos) == Some(&b'[') {
                pos += 1;
            }
            while pos < limit && (0x20..=0x3F).contains(&slice[pos]) {
                pos += 1;
            }
            if pos < limit && (0x40..=0x7E).contains(&slice[pos]) {
                pos += 1;
            }
            cut = pos;
            while cut < slice.len() && (slice[cut] & 0xC0) == 0x80 {
                cut += 1;
            }
        }
    }
    cut
}

/// Buffers trailing 1..=3 byte incomplete UTF-8 multi-byte sequences across fixed-size
/// ConPTY pipe `read()` chunks so multi-byte Chinese/Emoji characters straddling an
/// 8 KiB read boundary are never split into `U+FFFD` replacement characters.
#[derive(Default)]
pub struct Utf8ChunkStitcher {
    carry: [u8; 3],
    carry_len: usize,
}

impl Utf8ChunkStitcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Combines any carried incomplete UTF-8 prefix from the previous read with `chunk`,
    /// holding back a new incomplete 1..=3 byte UTF-8 prefix at the end (if any).
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        if chunk.is_empty() {
            return Vec::new();
        }
        let mut combined = Vec::with_capacity(self.carry_len + chunk.len());
        if self.carry_len > 0 {
            combined.extend_from_slice(&self.carry[..self.carry_len]);
            self.carry_len = 0;
        }
        combined.extend_from_slice(chunk);

        let hold = incomplete_utf8_suffix_len(&combined);
        if hold > 0 {
            let split_at = combined.len() - hold;
            self.carry[..hold].copy_from_slice(&combined[split_at..]);
            self.carry_len = hold;
            combined.truncate(split_at);
        }
        combined
    }

    /// Flushes any remaining carried bytes at stream EOF.
    pub fn finish(&mut self) -> Vec<u8> {
        if self.carry_len == 0 {
            return Vec::new();
        }
        let out = self.carry[..self.carry_len].to_vec();
        self.carry_len = 0;
        out
    }
}

/// Returns the length (`1..=3`) of a valid but incomplete trailing UTF-8 codepoint prefix
/// at the end of `buf`, or `0` if `buf` ends on a complete codepoint (or invalid byte).
fn incomplete_utf8_suffix_len(buf: &[u8]) -> usize {
    let len = buf.len();
    if len == 0 {
        return 0;
    }
    let max_back = len.min(3);
    let mut cont = 0usize;
    while cont < max_back && (buf[len - 1 - cont] & 0xC0) == 0x80 {
        cont += 1;
    }
    if cont >= len || cont == 3 {
        // Either all bytes are continuation bytes or we already saw 3 continuation bytes
        // (so total width >= 4, which cannot be an *incomplete* UTF-8 sequence).
        return 0;
    }
    let lead_idx = len - 1 - cont;
    let lead = buf[lead_idx];
    let expected_width = match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => return 0,
    };
    let actual_width = 1 + cont;
    if actual_width < expected_width {
        // Verify that the partial prefix is actually valid UTF-8 so far (`error_len() == None`).
        match std::str::from_utf8(&buf[lead_idx..]) {
            Err(err) if err.valid_up_to() == 0 && err.error_len().is_none() => actual_width,
            _ => 0,
        }
    } else {
        0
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
