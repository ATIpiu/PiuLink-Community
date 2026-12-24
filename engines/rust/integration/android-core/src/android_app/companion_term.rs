//! Pure-Rust full-duplex `piulink-terminal-v1` Companion Terminal transport over paired mTLS.
//! Replaces Java `CompanionTerminalTransport` (`SSLSocket` + `PairedSocketTls`).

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

use crate::android_app::identity::AndroidIdentity;

const PROTOCOL: &str = "piulink-terminal-v1";
const FRAME_OUTPUT: u8 = 0x01;
const FRAME_INPUT: u8 = 0x02;
const FRAME_RESIZE: u8 = 0x03;
const FRAME_PING: u8 = 0x04;
const FRAME_PONG: u8 = 0x05;
const FRAME_EXIT: u8 = 0x06;
const FRAME_META: u8 = 0x07;
const MAX_FRAME_PAYLOAD: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct SharedState {
    output: Vec<u8>,
    meta_jsons: Vec<String>,
    exit_code: Option<i32>,
    closed: bool,
    pending_writes: Vec<(u8, Vec<u8>)>,
}

struct ActiveTermConn {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<SharedState>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TermPollResult {
    pub output_b64: String,
    pub meta_jsons: Vec<String>,
    pub exit_code: Option<i32>,
    pub closed: bool,
}

fn conns() -> &'static Mutex<HashMap<String, ActiveTermConn>> {
    static MAP: OnceLock<Mutex<HashMap<String, ActiveTermConn>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("cterm-{n}")
}

fn read_header_line<R: Read>(reader: &mut R) -> Result<String> {
    let mut line = Vec::with_capacity(128);
    let mut b = [0u8; 1];
    while line.len() < 2048 {
        reader.read_exact(&mut b)?;
        if b[0] == b'\r' {
            reader.read_exact(&mut b)?;
            if b[0] != b'\n' {
                bail!("invalid CRLF in terminal header");
            }
            return Ok(String::from_utf8(line)?);
        }
        if b[0] == b'\n' {
            return Ok(String::from_utf8(line)?);
        }
        line.push(b[0]);
    }
    bail!("oversize terminal HTTP header");
}

fn write_frame<W: Write>(writer: &mut W, frame_type: u8, payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_FRAME_PAYLOAD {
        bail!("frame payload too large");
    }
    let mut hdr = [0u8; 5];
    hdr[0] = frame_type;
    hdr[1..5].copy_from_slice(&(payload.len() as u32).to_be_bytes());
    writer.write_all(&hdr)?;
    if !payload.is_empty() {
        writer.write_all(payload)?;
    }
    writer.flush()?;
    Ok(())
}

pub fn is_valid_session_id(session_id: &str) -> bool {
    !session_id.is_empty()
        && session_id.len() <= 128
        && session_id != "."
        && !session_id.contains("..")
        && session_id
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

pub fn connect(
    host: &str,
    port: u16,
    session_id: &str,
    cols: u16,
    rows: u16,
    server_cert_der: &[u8],
    identity: &AndroidIdentity,
) -> Result<String> {
    if !is_valid_host_token(host) {
        bail!("invalid terminal host");
    }
    if !is_valid_session_id(session_id) {
        bail!("invalid terminal session_id");
    }
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        bail!("unable to resolve {host}:{port}");
    }
    let mut tcp = None;
    let mut last_err = None;
    for addr in &addrs {
        match TcpStream::connect_timeout(addr, Duration::from_secs(7)) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last_err = Some(e),
        }
    }
    let tcp = tcp.ok_or_else(|| {
        last_err
            .map(anyhow::Error::from)
            .unwrap_or_else(|| anyhow::anyhow!("unable to connect to {host}:{port}"))
    })?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(10)))?;

    let tls_cfg = identity.build_tls_config(Some(server_cert_der))?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("piulink.local".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let safe_cols = cols.clamp(2, 500);
    let safe_rows = rows.clamp(2, 300);
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let req = format!(
        "GET /v1/terminal/sessions/{session_id}/attach?cols={safe_cols}&rows={safe_rows} HTTP/1.1\r\n\
         Host: {authority}\r\n\
         Connection: Upgrade\r\n\
         Upgrade: {PROTOCOL}\r\n\r\n"
    );
    tls.write_all(req.as_bytes())?;
    tls.flush()?;

    let status_line = read_header_line(&mut tls)?;
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let mut upgraded = false;
    let mut conn_upgrade = false;
    for _ in 0..32 {
        let line = read_header_line(&mut tls)?;
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("Upgrade") && val.eq_ignore_ascii_case(PROTOCOL) {
                upgraded = true;
            } else if key.eq_ignore_ascii_case("Connection")
                && val.split(',').any(|t| t.trim().eq_ignore_ascii_case("Upgrade"))
            {
                conn_upgrade = true;
            }
        }
    }
    if code != 101 {
        bail!("HTTP_{code}: Terminal attach rejected (HTTP {code})");
    }
    if !upgraded || !conn_upgrade {
        bail!("Incomplete terminal upgrade headers");
    }

    let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(25)));
    let id = next_id();
    let stop = Arc::new(AtomicBool::new(false));
    let state = Arc::new(Mutex::new(SharedState::default()));

    conns()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(
            id.clone(),
            ActiveTermConn {
                stop: Arc::clone(&stop),
                state: Arc::clone(&state),
            },
        );

    let stop_bg = Arc::clone(&stop);
    let state_bg = Arc::clone(&state);
    std::thread::Builder::new()
        .name(format!("piulink-cterm-{id}"))
        .spawn(move || {
            run_io_loop(tls, stop_bg, state_bg);
        })
        .ok();

    Ok(id)
}

fn run_io_loop(
    mut tls: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<SharedState>>,
) {
    let mut last_ping = Instant::now();
    let mut hdr_buf = [0u8; 5];
    let mut hdr_pos = 0usize;

    while !stop.load(Ordering::Relaxed) {
        // Flush queued outbound frames
        let outbound: Vec<(u8, Vec<u8>)> = {
            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut st.pending_writes)
        };
        for (ft, payload) in outbound {
            if write_frame(&mut tls, ft, &payload).is_err() {
                stop.store(true, Ordering::Relaxed);
                break;
            }
        }
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if last_ping.elapsed() >= Duration::from_secs(15) {
            last_ping = Instant::now();
            if write_frame(&mut tls, FRAME_PING, &[]).is_err() {
                break;
            }
        }

        // Read frame header incrementally with 25ms timeout
        match tls.read(&mut hdr_buf[hdr_pos..]) {
            Ok(0) => break,
            Ok(n) => {
                hdr_pos += n;
                if hdr_pos < 5 {
                    continue;
                }
                hdr_pos = 0;
                let frame_type = hdr_buf[0];
                let len = u32::from_be_bytes([hdr_buf[1], hdr_buf[2], hdr_buf[3], hdr_buf[4]]) as usize;
                if len > MAX_FRAME_PAYLOAD {
                    break;
                }
                let mut payload = vec![0u8; len];
                if len > 0 {
                    let _ = tls.sock.set_read_timeout(Some(Duration::from_secs(10)));
                    let ok = tls.read_exact(&mut payload).is_ok();
                    let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(25)));
                    if !ok {
                        break;
                    }
                }
                match frame_type {
                    FRAME_OUTPUT => {
                        if !payload.is_empty() {
                            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                            st.output.extend_from_slice(&payload);
                        }
                    }
                    FRAME_PING => {
                        let _ = write_frame(&mut tls, FRAME_PONG, &[]);
                    }
                    FRAME_PONG => {}
                    FRAME_EXIT => {
                        let code = if payload.len() >= 4 {
                            i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]])
                        } else {
                            0
                        };
                        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                        st.exit_code = Some(code);
                        st.closed = true;
                        break;
                    }
                    FRAME_META => {
                        if let Ok(json) = String::from_utf8(payload) {
                            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                            st.meta_jsons.push(json);
                        }
                    }
                    _ => {}
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }

    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    st.closed = true;
}

pub fn send_input(conn_id: &str, data: Vec<u8>) -> Result<()> {
    let guard = conns().lock().unwrap_or_else(|e| e.into_inner());
    let conn = guard
        .get(conn_id)
        .ok_or_else(|| anyhow::anyhow!("terminal connection not found"))?;
    conn.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pending_writes
        .push((FRAME_INPUT, data));
    Ok(())
}

pub fn resize(conn_id: &str, cols: u16, rows: u16) -> Result<()> {
    let guard = conns().lock().unwrap_or_else(|e| e.into_inner());
    let conn = guard
        .get(conn_id)
        .ok_or_else(|| anyhow::anyhow!("terminal connection not found"))?;
    let mut payload = Vec::with_capacity(4);
    payload.extend_from_slice(&cols.clamp(1, 500).to_be_bytes());
    payload.extend_from_slice(&rows.clamp(1, 300).to_be_bytes());
    conn.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pending_writes
        .push((FRAME_RESIZE, payload));
    Ok(())
}

pub fn poll(conn_id: &str) -> TermPollResult {
    let guard = conns().lock().unwrap_or_else(|e| e.into_inner());
    let Some(conn) = guard.get(conn_id) else {
        return TermPollResult {
            output_b64: String::new(),
            meta_jsons: Vec::new(),
            exit_code: None,
            closed: true,
        };
    };
    let mut st = conn.state.lock().unwrap_or_else(|e| e.into_inner());
    let out = std::mem::take(&mut st.output);
    let metas = std::mem::take(&mut st.meta_jsons);
    TermPollResult {
        output_b64: if out.is_empty() {
            String::new()
        } else {
            base64::engine::general_purpose::STANDARD.encode(&out)
        },
        meta_jsons: metas,
        exit_code: st.exit_code,
        closed: st.closed,
    }
}

pub fn close(conn_id: &str) {
    if let Some(conn) = conns()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(conn_id)
    {
        conn.stop.store(true, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_id_validation_blocks_path_traversal_and_http_injection() {
        assert!(is_valid_session_id("term-01_a.b"));
        assert!(!is_valid_session_id(""));
        assert!(!is_valid_session_id("."));
        assert!(!is_valid_session_id(".."));
        assert!(!is_valid_session_id("../admin"));
        assert!(!is_valid_session_id("a..b"));
        assert!(!is_valid_session_id("abc/def"));
        assert!(!is_valid_session_id("abc?admin=1"));
        assert!(!is_valid_session_id("abc\r\nHost: evil"));
        assert!(!is_valid_host_token("127.0.0.1\r\n"));
    }
}
