//! Pure-Rust Remote Microphone capture (`AAudioInput` 16kHz mono PCM16) +
//! mTLS `GET /v1/microphone` (`piulink-microphone-v1`) streaming client.
//! Replaces Java `RemoteMicrophone` + `MicrophoneWire`.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use base64::Engine;
use rustls::pki_types::ServerName;
use serde::Serialize;

use crate::aaudio::AAudioInput;
use crate::android_app::identity::AndroidIdentity;

const SAMPLE_RATE: i32 = 16_000;
const FRAME_SAMPLES: usize = 320; // 20 ms @ 16 kHz
const PROTOCOL: &str = "piulink-microphone-v1";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MicStatus {
    pub state: String, // "connecting" | "ready" | "stopped"
    pub recording_device: Option<String>,
    pub backend: Option<String>,
    pub stop_reason: Option<String>, // "rejected_404" | "rejected_409" | "rejected_503" | "rejected_403" | "capture_failed" | "tls_failed" | "connection_lost"
    pub error: Option<String>,
}

struct ActiveMicSession {
    stop_flag: Arc<AtomicBool>,
    status: Arc<Mutex<MicStatus>>,
    stopped_at: Arc<Mutex<Option<Instant>>>,
}

fn is_valid_header_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| matches!(b, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

fn is_valid_host_token(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && !host
            .bytes()
            .any(|b| b <= 0x20 || b == 0x7f || b == b'/' || b == b'\\' || b == b'@')
}

struct MicSessionGuard {
    id: String,
    status: Arc<Mutex<MicStatus>>,
    stopped_at: Arc<Mutex<Option<Instant>>>,
}

impl Drop for MicSessionGuard {
    fn drop(&mut self) {
        {
            let mut st = self.status.lock().unwrap_or_else(|e| e.into_inner());
            if st.state != "stopped" {
                st.state = "stopped".into();
                if st.stop_reason.is_none() {
                    st.stop_reason = Some("connection_lost".into());
                }
            }
        }
        if let Ok(mut at) = self.stopped_at.lock() {
            if at.is_none() {
                *at = Some(Instant::now());
            }
        }
        let mut guard = sessions().lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|sid, sess| {
            if sid == &self.id {
                return true;
            }
            let stale = sess
                .stopped_at
                .lock()
                .ok()
                .and_then(|g| *g)
                .is_some_and(|t| t.elapsed() > Duration::from_secs(30));
            !stale
        });
    }
}

fn sessions() -> &'static Mutex<HashMap<String, ActiveMicSession>> {
    static MAP: OnceLock<Mutex<HashMap<String, ActiveMicSession>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("mic-{n}")
}

fn read_header_line<R: Read>(reader: &mut R) -> Result<String> {
    let mut line = Vec::with_capacity(128);
    let mut byte = [0u8; 1];
    while line.len() < 1536 {
        reader.read_exact(&mut byte)?;
        if byte[0] == b'\r' {
            reader.read_exact(&mut byte)?;
            if byte[0] != b'\n' {
                bail!("invalid line ending");
            }
            return Ok(String::from_utf8(line)?);
        }
        if byte[0] < 32 || byte[0] > 126 {
            bail!("invalid header character");
        }
        line.push(byte[0]);
    }
    bail!("oversize microphone header");
}

#[allow(clippy::too_many_arguments)]
pub fn start_session(
    host: String,
    port: u16,
    session_uuid: String,
    server_cert_der: Vec<u8>,
    identity: AndroidIdentity,
    requested_backend: Option<String>,
    preferred_input_device_id: Option<i32>,
    use_voice_comm: bool,
) -> String {
    let id = next_id();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let status = Arc::new(Mutex::new(MicStatus {
        state: "connecting".into(),
        recording_device: None,
        backend: None,
        stop_reason: None,
        error: None,
    }));
    let stopped_at = Arc::new(Mutex::new(None));

    {
        let mut map = sessions().lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, sess| {
            !sess
                .stopped_at
                .lock()
                .ok()
                .and_then(|g| *g)
                .is_some_and(|t| t.elapsed() > Duration::from_secs(30))
        });
        map.insert(
            id.clone(),
            ActiveMicSession {
                stop_flag: Arc::clone(&stop_flag),
                status: Arc::clone(&status),
                stopped_at: Arc::clone(&stopped_at),
            },
        );
    }

    let id_thread = id.clone();
    let spawn_res = std::thread::Builder::new()
        .name(format!("piulink-mic-{id}"))
        .spawn(move || {
            let _guard = MicSessionGuard {
                id: id_thread,
                status: Arc::clone(&status),
                stopped_at: Arc::clone(&stopped_at),
            };
            run_mic_loop(
                &host,
                port,
                &session_uuid,
                &server_cert_der,
                &identity,
                requested_backend.as_deref(),
                preferred_input_device_id,
                use_voice_comm,
                &stop_flag,
                &status,
            );
        });
    if let Err(e) = spawn_res {
        if let Some(sess) = sessions().lock().unwrap_or_else(|e| e.into_inner()).get(&id) {
            let mut st = sess.status.lock().unwrap_or_else(|e| e.into_inner());
            st.state = "stopped".into();
            st.stop_reason = Some("capture_failed".into());
            st.error = Some(format!("failed to spawn mic thread: {e}"));
            if let Ok(mut at) = sess.stopped_at.lock() {
                *at = Some(Instant::now());
            }
        }
    }

    id
}

pub fn poll_session(id: &str) -> Option<MicStatus> {
    let mut guard = sessions().lock().unwrap_or_else(|e| e.into_inner());
    let status = guard
        .get(id)
        .map(|s| s.status.lock().unwrap_or_else(|e| e.into_inner()).clone());
    if status.as_ref().is_some_and(|st| st.state == "stopped") {
        guard.remove(id);
    }
    status
}

pub fn stop_session(id: &str) {
    if let Some(session) = sessions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(id)
    {
        session.stop_flag.store(true, Ordering::SeqCst);
    }
}

#[allow(clippy::too_many_arguments)]
fn run_mic_loop(
    host: &str,
    port: u16,
    session_uuid: &str,
    server_cert_der: &[u8],
    identity: &AndroidIdentity,
    requested_backend: Option<&str>,
    preferred_input_device_id: Option<i32>,
    use_voice_comm: bool,
    stop_flag: &Arc<AtomicBool>,
    status: &Arc<Mutex<MicStatus>>,
) {
    let set_stopped = |reason: &str, err: String| {
        let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
        st.state = "stopped".into();
        st.stop_reason = Some(reason.into());
        st.error = Some(err);
    };

    if !is_valid_host_token(host) {
        set_stopped("rejected_403", "invalid microphone host".into());
        return;
    }
    if !is_valid_header_token(session_uuid) {
        set_stopped("rejected_403", "invalid microphone session identifier".into());
        return;
    }
    if let Some(b) = requested_backend.filter(|s| !s.is_empty()) {
        if !is_valid_header_token(b) {
            set_stopped("rejected_403", "invalid microphone backend parameter".into());
            return;
        }
    }

    let addrs: Vec<SocketAddr> = match (host, port).to_socket_addrs() {
        Ok(it) => it.collect(),
        Err(e) => {
            set_stopped("connection_lost", format!("resolve failed: {e}"));
            return;
        }
    };
    if addrs.is_empty() {
        set_stopped("connection_lost", "no resolved address".into());
        return;
    }

    let mut tcp_opt = None;
    let mut last_connect_err = None;
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, Duration::from_secs(5)) {
            Ok(s) => {
                tcp_opt = Some(s);
                break;
            }
            Err(e) => last_connect_err = Some(e),
        }
    }
    let Some(tcp) = tcp_opt else {
        let err_msg = last_connect_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "no reachable address".into());
        set_stopped("connection_lost", format!("connect failed: {err_msg}"));
        return;
    };
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(25)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));

    let tls_cfg = match identity.build_tls_config(Some(server_cert_der)) {
        Ok(c) => c,
        Err(e) => {
            set_stopped("tls_failed", format!("tls config failed: {e}"));
            return;
        }
    };
    let server_name = match ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("piulink.local".to_string()))
    {
        Ok(name) => name,
        Err(e) => {
            set_stopped("tls_failed", format!("invalid server name: {e}"));
            return;
        }
    };
    let conn = match rustls::ClientConnection::new(tls_cfg, server_name) {
        Ok(c) => c,
        Err(e) => {
            set_stopped("tls_failed", format!("tls conn failed: {e}"));
            return;
        }
    };
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let mut req = format!(
        "GET /v1/microphone HTTP/1.1\r\nHost: {authority}\r\nConnection: Upgrade\r\nUpgrade: {PROTOCOL}\r\nX-PiuLink-Session: {session_uuid}\r\n"
    );
    if let Some(b) = requested_backend.filter(|s| !s.is_empty()) {
        req.push_str(&format!("X-PiuLink-Microphone-Backend: {b}\r\n"));
    }
    req.push_str("\r\n");

    if let Err(e) = tls.write_all(req.as_bytes()).and_then(|_| tls.flush()) {
        set_stopped("tls_failed", format!("handshake write failed: {e}"));
        return;
    }

    let status_line = match read_header_line(&mut tls) {
        Ok(l) => l,
        Err(e) => {
            set_stopped("connection_lost", format!("status line failed: {e}"));
            return;
        }
    };
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if code != 101 {
        let reason = match code {
            404 => "rejected_404",
            409 => "rejected_409",
            503 => "rejected_503",
            400 | 403 => "rejected_403",
            _ => "connection_lost",
        };
        set_stopped(reason, format!("host rejected microphone: HTTP {code}"));
        return;
    }

    let mut device_name: Option<String> = None;
    let mut backend: Option<String> = None;
    let mut upgraded = false;
    let mut connection_upgrade = false;
    for _ in 0..16 {
        let line = match read_header_line(&mut tls) {
            Ok(l) => l,
            Err(e) => {
                set_stopped("connection_lost", format!("header read failed: {e}"));
                return;
            }
        };
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("Upgrade") {
                upgraded = val == PROTOCOL;
            } else if key.eq_ignore_ascii_case("Connection") {
                connection_upgrade = val.eq_ignore_ascii_case("Upgrade");
            } else if key.eq_ignore_ascii_case("X-PiuLink-Microphone-Backend") {
                backend = Some(val.to_string());
            } else if key.eq_ignore_ascii_case("X-PiuLink-Input") {
                if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(val) {
                    if let Ok(s) = String::from_utf8(decoded) {
                        device_name = Some(s);
                    }
                }
            }
        }
    }

    if let Some(req_b) = requested_backend.filter(|s| !s.is_empty()) {
        if backend.as_deref() != Some(req_b) {
            set_stopped("rejected_503", format!("backend mismatch: wanted {req_b}, got {backend:?}"));
            return;
        }
    }

    if !upgraded || !connection_upgrade || device_name.as_deref().unwrap_or("").is_empty() {
        set_stopped("connection_lost", "incomplete microphone upgrade".into());
        return;
    }

    let mut input = match AAudioInput::open_with_options(
        SAMPLE_RATE,
        1,
        preferred_input_device_id,
        use_voice_comm,
    ) {
        Ok(i) => i,
        Err(e) => {
            set_stopped("capture_failed", e);
            return;
        }
    };
    if let Err(e) = input.start() {
        set_stopped("capture_failed", e);
        return;
    }
    let mut input_rate = input.sample_rate().max(8_000);
    if input_rate != SAMPLE_RATE {
        eprintln!(
            "AAudioInput negotiated {input_rate} Hz instead of {SAMPLE_RATE} Hz; enabling linear resampling"
        );
    }

    {
        let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
        st.state = "ready".into();
        st.recording_device = device_name;
        st.backend = backend;
    }

    let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(5)));
    let mut samples = [0i16; FRAME_SAMPLES];
    let mut resampled = [0i16; FRAME_SAMPLES * 2];
    let mut frame_bytes = [0u8; FRAME_SAMPLES * 4];
    let mut resample_frac_q16: u64 = 0;
    let mut resample_prev: i16 = 0;
    let mut last_ack = Instant::now();
    const REOPEN_BACKOFF_MS: [u64; 3] = [100, 250, 500];

    while !stop_flag.load(Ordering::Relaxed) {
        match input.read(&mut samples, 40_000_000) {
            Ok(n) if n > 0 => {
                let count = n.min(FRAME_SAMPLES);
                let out_slice = if input_rate == SAMPLE_RATE {
                    &samples[..count]
                } else {
                    let step_q16 = ((input_rate as u64) << 16) / (SAMPLE_RATE as u64);
                    let mut out_len = 0usize;
                    let mut in_idx = 0usize;
                    while out_len < resampled.len() && in_idx < count {
                        let w1 = (resample_frac_q16 & 0xFFFF) as i32;
                        let w0 = 65_536 - w1;
                        let cur = samples[in_idx] as i32;
                        let prev = resample_prev as i32;
                        resampled[out_len] = ((prev * w0 + cur * w1) >> 16) as i16;
                        out_len += 1;
                        let next_pos = resample_frac_q16 + step_q16;
                        let adv = (next_pos >> 16) as usize;
                        resample_frac_q16 = next_pos & 0xFFFF;
                        for _ in 0..adv {
                            if in_idx < count {
                                resample_prev = samples[in_idx];
                                in_idx += 1;
                            }
                        }
                    }
                    &resampled[..out_len]
                };
                for (i, s) in out_slice.iter().enumerate() {
                    let le = s.to_le_bytes();
                    frame_bytes[2 * i] = le[0];
                    frame_bytes[2 * i + 1] = le[1];
                }
                if !out_slice.is_empty() {
                    if let Err(e) = tls.write_all(&frame_bytes[..out_slice.len() * 2]) {
                        set_stopped("connection_lost", format!("mic write failed: {e}"));
                        break;
                    }
                }
            }
            Ok(_) => {}
            Err(-899) => {
                // AAUDIO_ERROR_DISCONNECTED (e.g. Bluetooth/USB mic route change): reopen with backoff
                input.stop();
                let mut reopened = None;
                let mut last_err = String::new();
                for &delay_ms in &REOPEN_BACKOFF_MS {
                    let deadline = Instant::now() + Duration::from_millis(delay_ms);
                    while Instant::now() < deadline {
                        if stop_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    if stop_flag.load(Ordering::Relaxed) {
                        break;
                    }
                    match AAudioInput::open_with_options(
                        SAMPLE_RATE,
                        1,
                        preferred_input_device_id,
                        use_voice_comm,
                    )
                    .and_then(|mut ni| {
                        ni.start()?;
                        Ok(ni)
                    }) {
                        Ok(ni) => {
                            reopened = Some(ni);
                            break;
                        }
                        Err(e) => {
                            last_err = e;
                        }
                    }
                }
                if let Some(ni) = reopened {
                    input_rate = ni.sample_rate().max(8_000);
                    resample_frac_q16 = 0;
                    resample_prev = 0;
                    input = ni;
                } else if !stop_flag.load(Ordering::Relaxed) {
                    set_stopped(
                        "capture_failed",
                        format!("AAudio reopen failed after backoff: {last_err}"),
                    );
                    break;
                }
            }
            Err(rc) => {
                set_stopped("capture_failed", format!("AAudio read error: {rc}"));
                break;
            }
        }

        // Non-blocking drain of host ACK bytes
        let mut ack = [0u8; 8];
        match tls.read(&mut ack) {
            Ok(0) => {
                set_stopped("connection_lost", "host closed microphone stream".into());
                break;
            }
            Ok(n) => {
                if ack[..n].iter().any(|&b| b != 1) {
                    set_stopped("connection_lost", "host rejected microphone stream".into());
                    break;
                }
                last_ack = Instant::now();
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                if last_ack.elapsed() > Duration::from_secs(15) {
                    set_stopped("connection_lost", "microphone ACK timeout".into());
                    break;
                }
            }
            Err(e) => {
                set_stopped("connection_lost", format!("mic ack read failed: {e}"));
                break;
            }
        }
    }

    input.stop();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_token_validation_blocks_crlf_and_injection() {
        assert!(is_valid_header_token("sess-123_abc.def"));
        assert!(!is_valid_header_token(""));
        assert!(!is_valid_header_token("abc\r\nEvil-Header: 1"));
        assert!(!is_valid_header_token("abc\nxyz"));
        assert!(!is_valid_header_token("abc def"));
        assert!(!is_valid_header_token("abc/def"));
        assert!(!is_valid_header_token("abc?x=1"));
        assert!(!is_valid_host_token("127.0.0.1\r\nX: y"));
        assert!(is_valid_host_token("192.168.1.10"));
    }
}
