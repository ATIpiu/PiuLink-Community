//! Companion TCP protocol client (Marker 0x02 fingerprint, Marker 0x03 display inventory).

use anyhow::{bail, Context, Result};
use piulink_client_app::CompanionInventory;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_COMPANION_PORT: u16 = 48011;
pub const MARKER_FINGERPRINT: u8 = 0x02;
pub const MARKER_DISPLAY_INVENTORY: u8 = 0x03;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionProbeResult {
    pub host: String,
    pub port: u16,
    pub fingerprint: String,
}

pub(crate) fn connect_with_timeout(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let trimmed = host.trim();
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);
    let addrs: Vec<_> = (unbracketed, port)
        .to_socket_addrs()
        .with_context(|| format!("resolve Companion address {host}:{port}"))?
        .collect();
    if addrs.is_empty() {
        bail!("no socket addresses resolved for Companion at {host}:{port}");
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => return Ok(stream),
            Err(err) => last_err = Some(err),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("failed to connect to Companion at {host}:{port}")))
        .with_context(|| format!("connect to Companion at {host}:{port}"))
}

/// Connects to a PiuLink Host Companion server via TCP Marker `0x02` and reads
/// its 64-byte uppercase ASCII SHA-256 fingerprint.
pub fn probe_companion_fingerprint(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<CompanionProbeResult> {
    let mut stream = connect_with_timeout(host, port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&[MARKER_FINGERPRINT])?;
    stream.flush()?;

    let mut buf = [0u8; 64];
    stream
        .read_exact(&mut buf)
        .context("read 64-byte Companion host fingerprint")?;
    let fp = String::from_utf8(buf.to_vec()).context("fingerprint is not valid UTF-8")?;
    if fp.len() != 64 || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid Companion fingerprint returned: {fp}");
    }
    Ok(CompanionProbeResult {
        host: host.to_string(),
        port,
        fingerprint: fp,
    })
}

/// Connects to a PiuLink Host Companion server via TCP Marker `0x03` and decodes
/// the 4-byte big-endian length-prefixed `CompanionInventory` JSON.
pub fn fetch_companion_displays(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<CompanionInventory> {
    let mut stream = connect_with_timeout(host, port, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(&[MARKER_DISPLAY_INVENTORY])?;
    stream.flush()?;

    let mut len_buf = [0u8; 4];
    stream
        .read_exact(&mut len_buf)
        .context("read Companion inventory length prefix")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 1024 * 1024 {
        bail!("unexpected Companion inventory payload size: {len}");
    }
    let mut body = vec![0u8; len];
    stream
        .read_exact(&mut body)
        .context("read Companion inventory payload")?;
    let raw = String::from_utf8(body).context("Companion inventory is not valid UTF-8")?;
    CompanionInventory::from_json(&raw)
}

fn fp_bytes_to_hex(fp: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in fp {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

/// Connects to a PiuLink Host Companion server over pinned mTLS (`0x16` TLS ClientHello),
/// sends HTTP `GET /v1/displays`, and decodes the `CompanionInventory` JSON body.
pub fn fetch_companion_displays_http_mtls(
    host: &str,
    port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    timeout: Duration,
) -> Result<CompanionInventory> {
    let mut tcp = connect_with_timeout(host, port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name = rustls::pki_types::ServerName::try_from("piulink.local")
        .context("create TLS server name")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("init Companion HTTP mTLS connection")?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    let req = format!(
        "GET /v1/displays HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"
    );
    tls.write_all(req.as_bytes())?;
    tls.flush()?;

    let mut resp = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match tls.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                resp.extend_from_slice(&chunk[..n]);
                if let Some(pos) = resp.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header_str = String::from_utf8_lossy(&resp[..pos]);
                    let content_len = header_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        });
                    if let Some(len) = content_len {
                        if resp.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }
    let pos = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("Companion HTTP /v1/displays missing header separator")?;
    let head = String::from_utf8_lossy(&resp[..pos]);
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        let first_line = head.lines().next().unwrap_or("empty response");
        bail!("Companion GET /v1/displays rejected: {first_line}");
    }
    let raw = String::from_utf8(resp[pos + 4..].to_vec())
        .context("Companion /v1/displays body is not valid UTF-8")?;
    CompanionInventory::from_json(&raw)
}

/// Connects to a PiuLink Host Companion server over pinned mTLS (`0x16` TLS ClientHello),
/// sends Marker `0x03`, and decodes the 4-byte big-endian length-prefixed `CompanionInventory` JSON.
pub fn fetch_companion_displays_mtls(
    host: &str,
    port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    timeout: Duration,
) -> Result<CompanionInventory> {
    let mut tcp = connect_with_timeout(host, port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name = rustls::pki_types::ServerName::try_from("piulink.local")
        .context("create TLS server name")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("init Companion mTLS connection")?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    tls.write_all(&[MARKER_DISPLAY_INVENTORY])?;
    tls.flush()?;

    let mut len_buf = [0u8; 4];
    tls.read_exact(&mut len_buf)
        .context("read mTLS Companion inventory length prefix")?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 1024 * 1024 {
        bail!("unexpected mTLS Companion inventory payload size: {len}");
    }
    let mut body = vec![0u8; len];
    tls.read_exact(&mut body)
        .context("read mTLS Companion inventory payload")?;
    let raw = String::from_utf8(body).context("mTLS Companion inventory is not valid UTF-8")?;
    CompanionInventory::from_json(&raw)
}

/// Calls Companion pinned mTLS `POST /v1/displays/select` with `accessPermit` (aligned with
/// Windows Client `stream/display.rs`) to prepare the host display and open the stream launch gate.
/// Uses the locally persisted `pinned_fp` (never plaintext `probe_companion_fingerprint` or `0x03` fallback).
#[allow(clippy::too_many_arguments)]
pub fn prepare_host_display_select(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    device_key: &crate::device_access::DeviceKey,
    preferred_display_id: Option<&str>,
    smart_super_screen: bool,
    password: Option<&str>,
    timeout: Duration,
) -> Result<Option<String>> {
    // 1. Obtain a fresh Marker 0x01 launchPermit using the persisted host certificate fingerprint
    let pinned_fp_hex = fp_bytes_to_hex(&pinned_fp);
    let access = crate::device_access::exchange_device_access(
        host,
        companion_port,
        &pinned_fp_hex,
        identity,
        device_key,
        password,
        None,
        false,
        timeout,
    )?;
    if !access.authorized {
        return Ok(None);
    }
    let Some(permit) = access.launch_permit else {
        return Ok(None);
    };

    // 2. Pick target display from Companion inventory strictly over pinned mTLS (HTTP /v1/displays -> mTLS 0x03)
    let inv = fetch_companion_displays_http_mtls(host, companion_port, identity, pinned_fp, timeout)
        .or_else(|err| {
            eprintln!("warn: GET /v1/displays failed on {host}:{companion_port}: {err:#}");
            fetch_companion_displays_mtls(host, companion_port, identity, pinned_fp, timeout)
        })?;
    let chosen = preferred_display_id
        .and_then(|id| inv.displays.iter().find(|d| d.device_id == id))
        .or_else(|| inv.displays.iter().find(|d| d.is_selected && !d.is_virtual))
        .or_else(|| inv.displays.iter().find(|d| d.is_primary && !d.is_virtual))
        .or_else(|| inv.displays.iter().find(|d| !d.is_virtual))
        .or_else(|| inv.displays.first());
    let Some(disp) = chosen else {
        return Ok(None);
    };

    let request_id = uuid::Uuid::new_v4().to_string();
    let body = serde_json::to_vec(&serde_json::json!({
        "deviceId": disp.device_id,
        "exclusive": false,
        "smartSuperScreen": smart_super_screen,
        "requestId": request_id,
        "accessPermit": permit,
    }))?;

    // 3. POST /v1/displays/select over pinned Companion mTLS (48011)
    let mut tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name = rustls::pki_types::ServerName::try_from("piulink.local")
        .context("create TLS server name")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("init Companion mTLS display select")?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    let req = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: {host}:{companion_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    tls.write_all(req.as_bytes())?;
    tls.write_all(&body)?;
    tls.flush()?;

    let mut resp = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match tls.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                resp.extend_from_slice(&chunk[..n]);
                if let Some(pos) = resp.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header_str = String::from_utf8_lossy(&resp[..pos]);
                    let content_len = header_str
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if resp.len() >= pos + 4 + content_len {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    let head = String::from_utf8_lossy(&resp);
    if !head.starts_with("HTTP/1.1 200") && !head.starts_with("HTTP/1.0 200") {
        let first_line = head.lines().next().unwrap_or("empty response");
        bail!("Companion /v1/displays/select rejected: {first_line}");
    }
    Ok(Some(request_id))
}

/// Switches active host display by capture index over pinned Companion mTLS `/v1/displays/select`.
pub fn select_host_display_by_index(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    device_key: &crate::device_access::DeviceKey,
    display_index: i32,
    timeout: Duration,
) -> Result<String> {
    let inv = fetch_companion_displays_http_mtls(host, companion_port, identity, pinned_fp, timeout)
        .or_else(|_| fetch_companion_displays_mtls(host, companion_port, identity, pinned_fp, timeout))?;
    let target = inv
        .displays
        .iter()
        .find(|d| i32::try_from(d.capture_index).ok() == Some(display_index))
        .or_else(|| usize::try_from(display_index).ok().and_then(|i| inv.displays.get(i)))
        .ok_or_else(|| anyhow::anyhow!("remote display index {display_index} not found"))?;
    let device_id = target.device_id.clone();
    prepare_host_display_select(
        host,
        companion_port,
        identity,
        pinned_fp,
        device_key,
        Some(&device_id),
        false,
        None,
        timeout,
    )?
    .ok_or_else(|| anyhow::anyhow!("host did not authorize display switch"))?;
    Ok(device_id)
}

// ===== Bidirectional File Transfer (Companion mTLS) =====

const TRANSFER_MAGIC: &[u8; 8] = b"PIULINK1";
const TRANSFER_MAGIC_V2: &[u8; 8] = b"PIULINK2";
const TRANSFER_HEADER_BYTES: usize = 22;
const TRANSFER_V2_EXTENSION_BYTES: usize = 28;
const DROP_FLAG_AUTO_RENAME: u32 = 1;
const TRANSFER_MAX_UPLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB
const TRANSFER_CHUNK_BYTES: usize = 64 * 1024;
const TRANSFER_MODE_TLS_V2: &str = "tls-v2";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteRootEntry {
    pub label: String,
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteListResult {
    pub path: String,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub entries: Vec<RemoteFileEntry>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadTransferResult {
    pub remote_path: String,
    pub local_path: String,
    pub file_name: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadTransferResult {
    pub local_path: String,
    pub file_name: String,
    pub size_bytes: u64,
    pub transfer_port: u16,
}

fn parse_http_status_code(header_text: &str) -> u16 {
    header_text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0)
}

fn find_header_value<'a>(header_text: &'a str, name: &str) -> Option<&'a str> {
    header_text.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

fn mtls_http_request(
    host: &str,
    port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<(u16, String, Vec<u8>)> {
    let mut tcp = connect_with_timeout(host, port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name = rustls::pki_types::ServerName::try_from("piulink.local")
        .context("create TLS server name")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .with_context(|| format!("init Companion mTLS connection for {method} {path}"))?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    let req = if let Some(payload) = body {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        )
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n")
    };
    tls.write_all(req.as_bytes())?;
    if let Some(payload) = body {
        tls.write_all(payload)?;
    }
    tls.flush()?;

    let mut resp = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match tls.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                resp.extend_from_slice(&chunk[..n]);
                if let Some(pos) = resp.windows(4).position(|w| w == b"\r\n\r\n") {
                    let header_str = String::from_utf8_lossy(&resp[..pos]);
                    let content_len = find_header_value(&header_str, "content-length")
                        .and_then(|v| v.parse::<usize>().ok());
                    if let Some(len) = content_len {
                        if resp.len() >= pos + 4 + len {
                            resp.truncate(pos + 4 + len);
                            break;
                        }
                    }
                }
            }
            Err(_) => break,
        }
    }

    let pos = resp
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .with_context(|| format!("Companion HTTP {method} {path} missing header separator"))?;
    let header_str = String::from_utf8_lossy(&resp[..pos]).into_owned();
    let status = parse_http_status_code(&header_str);
    let resp_body = resp[pos + 4..].to_vec();
    Ok((status, header_str, resp_body))
}

fn percent_decode_header(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn sanitize_download_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw)
        .trim();
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '\0'))
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "download.bin".to_string()
    } else {
        cleaned
    }
}

fn allocate_unique_dest_path(dest_dir: &Path, file_name: &str) -> PathBuf {
    let candidate = dest_dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let path_obj = Path::new(file_name);
    let stem = path_obj
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(file_name);
    let ext = path_obj.extension().and_then(|e| e.to_str());
    for idx in 1..=9999u32 {
        let numbered = match ext {
            Some(e) => format!("{stem} ({idx}).{e}"),
            None => format!("{stem} ({idx})"),
        };
        let p = dest_dir.join(numbered);
        if !p.exists() {
            return p;
        }
    }
    dest_dir.join(format!("{}-{file_name}", uuid::Uuid::new_v4()))
}

fn encode_transfer_v1_header(
    device_id: &str,
    token: &str,
    file_name: &str,
    size: u64,
) -> Result<Vec<u8>> {
    if size > TRANSFER_MAX_UPLOAD_BYTES {
        bail!("file exceeds 2 GiB transfer limit ({size} bytes)");
    }
    let dev_len = u16::try_from(device_id.len()).context("deviceId too long")?;
    let tok_len = u16::try_from(token.len()).context("transfer token too long")?;
    let name_len = u16::try_from(file_name.len()).context("file name too long")?;
    if !(8..=128).contains(&dev_len) || !(32..=128).contains(&tok_len) || !(1..=512).contains(&name_len) {
        bail!("invalid transfer header field length");
    }
    let mut header = Vec::with_capacity(
        TRANSFER_HEADER_BYTES + device_id.len() + token.len() + file_name.len(),
    );
    header.extend_from_slice(TRANSFER_MAGIC);
    header.extend_from_slice(&dev_len.to_be_bytes());
    header.extend_from_slice(&tok_len.to_be_bytes());
    header.extend_from_slice(&name_len.to_be_bytes());
    header.extend_from_slice(&size.to_be_bytes());
    header.extend_from_slice(device_id.as_bytes());
    header.extend_from_slice(token.as_bytes());
    header.extend_from_slice(file_name.as_bytes());
    Ok(header)
}

fn local_device_display_name() -> String {
    let raw = std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_else(|| "PiuLink Linux".to_string());
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if cleaned.is_empty() {
        "PiuLink Linux".to_string()
    } else {
        cleaned
    }
}

/// Fetches browseable remote file transfer roots (`GET /v1/transfer/roots`) over pinned Companion mTLS.
pub fn fetch_transfer_roots(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    timeout: Duration,
) -> Result<Vec<RemoteRootEntry>> {
    let (status, headers, body) = mtls_http_request(
        host,
        companion_port,
        identity,
        pinned_fp,
        "GET",
        "/v1/transfer/roots",
        None,
        timeout,
    )?;
    if status != 200 {
        let first_line = headers.lines().next().unwrap_or("empty response");
        let detail = String::from_utf8_lossy(&body);
        bail!("Companion GET /v1/transfer/roots failed ({first_line}): {detail}");
    }
    #[derive(Deserialize)]
    struct RootsReply {
        #[serde(default)]
        roots: Vec<RemoteRootEntry>,
    }
    let parsed: RootsReply =
        serde_json::from_slice(&body).context("parse /v1/transfer/roots response")?;
    Ok(parsed.roots)
}

/// Lists remote directory entries (`POST /v1/transfer/list`) over pinned Companion mTLS.
pub fn fetch_transfer_list(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    path: &str,
    timeout: Duration,
) -> Result<RemoteListResult> {
    let req_body = serde_json::to_vec(&serde_json::json!({ "path": path }))?;
    let (status, headers, body) = mtls_http_request(
        host,
        companion_port,
        identity,
        pinned_fp,
        "POST",
        "/v1/transfer/list",
        Some(&req_body),
        timeout,
    )?;
    if status != 200 {
        let first_line = headers.lines().next().unwrap_or("empty response");
        let detail = String::from_utf8_lossy(&body);
        bail!("Companion POST /v1/transfer/list failed ({first_line}): {detail}");
    }
    serde_json::from_slice(&body).context("parse /v1/transfer/list response")
}

/// Downloads a remote file (`POST /v1/transfer/download`) over pinned Companion mTLS, streaming directly
/// into `dest_dir` without buffering the whole file in memory.
pub fn download_transfer_file(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    remote_path: &str,
    dest_dir: &Path,
    timeout: Duration,
) -> Result<DownloadTransferResult> {
    let req_body = serde_json::to_vec(&serde_json::json!({ "path": remote_path }))?;
    let mut tcp = connect_with_timeout(host, companion_port, timeout)?;
    let io_timeout = timeout.max(Duration::from_secs(120));
    tcp.set_read_timeout(Some(io_timeout))?;
    tcp.set_write_timeout(Some(io_timeout))?;

    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name = rustls::pki_types::ServerName::try_from("piulink.local")
        .context("create TLS server name")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("init Companion mTLS download connection")?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    let req = format!(
        "POST /v1/transfer/download HTTP/1.1\r\nHost: {host}:{companion_port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        req_body.len()
    );
    tls.write_all(req.as_bytes())?;
    tls.write_all(&req_body)?;
    tls.flush()?;

    // Read HTTP response headers first
    let mut header_buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        let n = tls
            .read(&mut tmp)
            .context("read Companion /v1/transfer/download headers")?;
        if n == 0 {
            bail!("Companion /v1/transfer/download closed before sending headers");
        }
        header_buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = header_buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if header_buf.len() > 64 * 1024 {
            bail!("Companion /v1/transfer/download headers exceeded 64 KiB");
        }
    };

    let header_str = String::from_utf8_lossy(&header_buf[..header_end]).into_owned();
    let status = parse_http_status_code(&header_str);
    let initial_body = &header_buf[header_end + 4..];

    if status != 200 {
        let mut err_body = initial_body.to_vec();
        let mut rest = [0u8; 2048];
        if let Ok(n) = tls.read(&mut rest) {
            err_body.extend_from_slice(&rest[..n]);
        }
        let first_line = header_str.lines().next().unwrap_or("empty response");
        let detail = String::from_utf8_lossy(&err_body);
        bail!("Companion POST /v1/transfer/download failed ({first_line}): {detail}");
    }

    let expected_len = find_header_value(&header_str, "content-length")
        .and_then(|v| v.parse::<u64>().ok());
    let raw_name = find_header_value(&header_str, "x-file-name")
        .map(percent_decode_header)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| remote_path.to_string());
    let file_name = sanitize_download_filename(&raw_name);

    fs::create_dir_all(dest_dir)
        .with_context(|| format!("create download directory {}", dest_dir.display()))?;
    let (dest_path, mut out_file) = {
        let mut attempt = 0u32;
        loop {
            let candidate = allocate_unique_dest_path(dest_dir, &file_name);
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => break (candidate, file),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && attempt < 16 => {
                    attempt += 1;
                    continue;
                }
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("create download file {}", candidate.display()));
                }
            }
        }
    };

    let mut written: u64 = 0;
    if !initial_body.is_empty() {
        let to_write = match expected_len {
            Some(total) => initial_body.len().min(total as usize),
            None => initial_body.len(),
        };
        if let Err(err) = out_file.write_all(&initial_body[..to_write]) {
            drop(out_file);
            let _ = fs::remove_file(&dest_path);
            return Err(err).context("write initial download body");
        }
        written += to_write as u64;
    }

    let mut buf = vec![0u8; TRANSFER_CHUNK_BYTES];
    loop {
        if let Some(total) = expected_len {
            if written >= total {
                break;
            }
        }
        let max_read = match expected_len {
            Some(total) => ((total - written) as usize).min(buf.len()),
            None => buf.len(),
        };
        match tls.read(&mut buf[..max_read]) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(err) = out_file.write_all(&buf[..n]) {
                    drop(out_file);
                    let _ = fs::remove_file(&dest_path);
                    return Err(err).context("write download body");
                }
                written += n as u64;
            }
            Err(err) => {
                drop(out_file);
                let _ = fs::remove_file(&dest_path);
                return Err(err).context("stream download body from Companion");
            }
        }
    }
    if let Err(err) = out_file.flush() {
        drop(out_file);
        let _ = fs::remove_file(&dest_path);
        return Err(err).context("flush downloaded file");
    }

    if let Some(total) = expected_len {
        if written < total {
            drop(out_file);
            let _ = fs::remove_file(&dest_path);
            bail!("incomplete download: received {written} of {total} bytes");
        }
    }

    Ok(DownloadTransferResult {
        remote_path: remote_path.to_string(),
        local_path: dest_path.to_string_lossy().to_string(),
        file_name,
        size_bytes: written,
    })
}

/// Uploads a local file to the remote host using Companion `POST /v1/transfer/pair` + pinned mTLS
/// `PIULINK1` binary transfer protocol (matching Windows/Android clients).
pub fn upload_transfer_file(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    local_path: &Path,
    timeout: Duration,
) -> Result<UploadTransferResult> {
    let meta = fs::symlink_metadata(local_path)
        .with_context(|| format!("stat local file {}", local_path.display()))?;
    if meta.file_type().is_symlink() {
        bail!("refusing to upload symlink: {}", local_path.display());
    }
    if !meta.is_file() {
        bail!("not a regular file: {}", local_path.display());
    }
    let size = meta.len();
    if size > TRANSFER_MAX_UPLOAD_BYTES {
        bail!("file exceeds 2 GiB transfer limit ({size} bytes)");
    }
    let file_name = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("invalid file name for {}", local_path.display()))?
        .to_string();

    let device_id = format!("linux-{}", identity.fingerprint);
    let device_name = local_device_display_name();

    // 1. Pair / authorize transfer session via Companion mTLS POST /v1/transfer/pair
    let pair_req = serde_json::to_vec(&serde_json::json!({
        "deviceId": device_id,
        "deviceName": device_name,
        "refreshOnly": true,
        "transport": TRANSFER_MODE_TLS_V2,
    }))?;
    let (status, headers, body) = mtls_http_request(
        host,
        companion_port,
        identity,
        pinned_fp,
        "POST",
        "/v1/transfer/pair",
        Some(&pair_req),
        timeout,
    )?;
    if !(200..=299).contains(&status) {
        let first_line = headers.lines().next().unwrap_or("empty response");
        let detail = String::from_utf8_lossy(&body);
        bail!("Companion POST /v1/transfer/pair rejected ({first_line}): {detail}");
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PairReply {
        token: String,
        port: u16,
        transport: String,
    }
    let reply: PairReply =
        serde_json::from_slice(&body).context("parse /v1/transfer/pair reply")?;
    if reply.transport != TRANSFER_MODE_TLS_V2
        || reply.port == 0
        || !(32..=128).contains(&reply.token.len())
    {
        bail!("host returned invalid tls-v2 transfer authorization");
    }

    // 2. Connect via pinned mTLS to host transfer port and transmit PIULINK1 header + payload
    let header_bytes = encode_transfer_v1_header(&device_id, &reply.token, &file_name, size)?;
    let mut tcp = connect_with_timeout(host, reply.port, timeout)?;
    let io_timeout = timeout.max(Duration::from_secs(120));
    tcp.set_read_timeout(Some(io_timeout))?;
    tcp.set_write_timeout(Some(io_timeout))?;

    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name = rustls::pki_types::ServerName::try_from("piulink.local")
        .context("create TLS server name")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("init mTLS file upload connection")?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    tls.write_all(&header_bytes)
        .context("write PIULINK1 transfer header")?;

    let mut input = File::open(local_path)
        .with_context(|| format!("open local file {}", local_path.display()))?;
    let mut chunk = vec![0u8; TRANSFER_CHUNK_BYTES];
    let mut sent: u64 = 0;
    while sent < size {
        let to_read = ((size - sent) as usize).min(chunk.len());
        let n = input.read(&mut chunk[..to_read])?;
        if n == 0 {
            bail!("unexpected EOF reading local file {}", local_path.display());
        }
        tls.write_all(&chunk[..n])
            .context("write file payload chunk")?;
        sent += n as u64;
    }
    tls.flush().context("flush uploaded file payload")?;

    let mut ack = [0u8; 1];
    tls.read_exact(&mut ack)
        .context("await host transfer save acknowledgement")?;
    if ack[0] != 1 {
        bail!("host rejected or failed to save uploaded file (ack={})", ack[0]);
    }

    Ok(UploadTransferResult {
        local_path: local_path.to_string_lossy().to_string(),
        file_name,
        size_bytes: size,
        transfer_port: reply.port,
    })
}

fn encode_transfer_v2_header(
    device_id: &str,
    token: &str,
    file_name: &str,
    size: u64,
    drop_nx: f32,
    drop_ny: f32,
    transfer_id: [u8; 16],
) -> Result<Vec<u8>> {
    if size > TRANSFER_MAX_UPLOAD_BYTES {
        bail!("file exceeds 2 GiB transfer limit ({size} bytes)");
    }
    let dev_len = u16::try_from(device_id.len()).context("device id too long")?;
    let tok_len = u16::try_from(token.len()).context("transfer token too long")?;
    let name_len = u16::try_from(file_name.len()).context("file name too long")?;
    if !(8..=128).contains(&dev_len)
        || !(32..=128).contains(&tok_len)
        || !(1..=512).contains(&name_len)
    {
        bail!("invalid transfer header field length");
    }
    let mut header = Vec::with_capacity(
        TRANSFER_HEADER_BYTES
            + device_id.len()
            + token.len()
            + file_name.len()
            + TRANSFER_V2_EXTENSION_BYTES,
    );
    header.extend_from_slice(TRANSFER_MAGIC_V2);
    header.extend_from_slice(&dev_len.to_be_bytes());
    header.extend_from_slice(&tok_len.to_be_bytes());
    header.extend_from_slice(&name_len.to_be_bytes());
    header.extend_from_slice(&size.to_be_bytes());
    header.extend_from_slice(device_id.as_bytes());
    header.extend_from_slice(token.as_bytes());
    header.extend_from_slice(file_name.as_bytes());
    header.extend_from_slice(&drop_nx.to_be_bytes());
    header.extend_from_slice(&drop_ny.to_be_bytes());
    header.extend_from_slice(&DROP_FLAG_AUTO_RENAME.to_be_bytes());
    header.extend_from_slice(&transfer_id);
    Ok(header)
}

/// Uploads a dropped local file to the remote host using `PIULINK2` with normalized drop
/// coordinates `(drop_nx, drop_ny)`, automatically falling back to `PIULINK1` when the host
/// does not support V2 or coordinates are out of `[0.0, 1.0]`.
#[allow(clippy::too_many_arguments)]
pub fn upload_dropped_transfer_file(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    local_path: &Path,
    drop_nx: f32,
    drop_ny: f32,
    timeout: Duration,
) -> Result<UploadTransferResult> {
    let has_coords = (0.0..=1.0).contains(&drop_nx) && (0.0..=1.0).contains(&drop_ny);
    if !has_coords {
        return upload_transfer_file(host, companion_port, identity, pinned_fp, local_path, timeout);
    }

    match upload_transfer_file_v2(
        host,
        companion_port,
        identity,
        pinned_fp,
        local_path,
        drop_nx,
        drop_ny,
        timeout,
    ) {
        Ok(res) => Ok(res),
        Err(v2_err) => {
            crate::append_client_log(&format!(
                "drop-upload PIULINK2 failed ({v2_err}), falling back to PIULINK1"
            ));
            upload_transfer_file(host, companion_port, identity, pinned_fp, local_path, timeout)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn upload_transfer_file_v2(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    local_path: &Path,
    drop_nx: f32,
    drop_ny: f32,
    timeout: Duration,
) -> Result<UploadTransferResult> {
    let meta = fs::symlink_metadata(local_path)
        .with_context(|| format!("stat local file {}", local_path.display()))?;
    if meta.file_type().is_symlink() {
        bail!("refusing to upload symlink: {}", local_path.display());
    }
    if !meta.is_file() {
        bail!("not a regular file: {}", local_path.display());
    }
    let size = meta.len();
    if size > TRANSFER_MAX_UPLOAD_BYTES {
        bail!("file exceeds 2 GiB transfer limit ({size} bytes)");
    }
    let file_name = local_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("invalid file name for {}", local_path.display()))?
        .to_string();

    let device_id = format!("linux-{}", identity.fingerprint);
    let device_name = local_device_display_name();

    let pair_req = serde_json::to_vec(&serde_json::json!({
        "deviceId": device_id,
        "deviceName": device_name,
        "refreshOnly": true,
        "transport": TRANSFER_MODE_TLS_V2,
    }))?;
    let (status, headers, body) = mtls_http_request(
        host,
        companion_port,
        identity,
        pinned_fp,
        "POST",
        "/v1/transfer/pair",
        Some(&pair_req),
        timeout,
    )?;
    if !(200..=299).contains(&status) {
        let first_line = headers.lines().next().unwrap_or("empty response");
        let detail = String::from_utf8_lossy(&body);
        bail!("Companion POST /v1/transfer/pair rejected ({first_line}): {detail}");
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct PairReply {
        token: String,
        port: u16,
        transport: String,
    }
    let reply: PairReply =
        serde_json::from_slice(&body).context("parse /v1/transfer/pair reply")?;
    if reply.transport != TRANSFER_MODE_TLS_V2
        || reply.port == 0
        || !(32..=128).contains(&reply.token.len())
    {
        bail!("host returned invalid tls-v2 transfer authorization");
    }

    let transfer_id = *uuid::Uuid::new_v4().as_bytes();
    let header_bytes = encode_transfer_v2_header(
        &device_id,
        &reply.token,
        &file_name,
        size,
        drop_nx,
        drop_ny,
        transfer_id,
    )?;
    let mut tcp = connect_with_timeout(host, reply.port, timeout)?;
    let io_timeout = timeout.max(Duration::from_secs(120));
    tcp.set_read_timeout(Some(io_timeout))?;
    tcp.set_write_timeout(Some(io_timeout))?;

    let tls_cfg = identity.rustls_config(Some(pinned_fp))?;
    let server_name = rustls::pki_types::ServerName::try_from("piulink.local")
        .context("create TLS server name")?;
    let mut conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("init mTLS file upload connection")?;
    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);

    tls.write_all(&header_bytes)
        .context("write PIULINK2 transfer header")?;

    let mut input = File::open(local_path)
        .with_context(|| format!("open local file {}", local_path.display()))?;
    let mut chunk = vec![0u8; TRANSFER_CHUNK_BYTES];
    let mut sent: u64 = 0;
    while sent < size {
        let to_read = ((size - sent) as usize).min(chunk.len());
        let n = input.read(&mut chunk[..to_read])?;
        if n == 0 {
            bail!("unexpected EOF reading local file {}", local_path.display());
        }
        tls.write_all(&chunk[..n])
            .context("write file payload chunk")?;
        sent += n as u64;
    }
    tls.flush().context("flush uploaded file payload")?;

    let mut ack = [0u8; 1];
    tls.read_exact(&mut ack)
        .context("await host PIULINK2 transfer acknowledgement")?;
    if ack[0] == 2 {
        // V2 structured JSON ack: u16 big-endian length + JSON body.
        let mut len_buf = [0u8; 2];
        tls.read_exact(&mut len_buf)
            .context("read PIULINK2 ack length")?;
        let ack_len = u16::from_be_bytes(len_buf) as usize;
        if ack_len == 0 || ack_len > 16 * 1024 {
            bail!("invalid PIULINK2 ack payload length: {}", ack_len);
        }
        let mut ack_body = vec![0u8; ack_len];
        tls.read_exact(&mut ack_body)
            .context("read PIULINK2 ack body")?;
        let parsed: serde_json::Value = serde_json::from_slice(&ack_body)
            .context("parse PIULINK2 ack JSON")?;
        if parsed.get("ok").and_then(|v| v.as_bool()) == Some(false) {
            let reason = parsed
                .get("error")
                .or_else(|| parsed.get("message"))
                .and_then(|v| v.as_str())
                .unwrap_or("rejected");
            bail!("host rejected PIULINK2 upload: {}", reason);
        }
    } else if ack[0] != 1 {
        bail!("host rejected PIULINK2 upload (ack={})", ack[0]);
    }

    Ok(UploadTransferResult {
        local_path: local_path.to_string_lossy().to_string(),
        file_name,
        size_bytes: size,
        transfer_port: reply.port,
    })
}

#[cfg(test)]
mod transfer_tests {
    use super::*;

    #[test]
    fn encodes_piulink2_drop_transfer_header() {
        let dev = "linux-0123456789ABCDEF";
        let tok = "A".repeat(48);
        let tid = [0x42u8; 16];
        let hdr = encode_transfer_v2_header(dev, &tok, "demo.txt", 4096, 0.25, 0.75, tid).unwrap();
        assert_eq!(&hdr[..8], b"PIULINK2");
        let ext_start = TRANSFER_HEADER_BYTES + dev.len() + tok.len() + "demo.txt".len();
        assert_eq!(hdr.len(), ext_start + TRANSFER_V2_EXTENSION_BYTES);
        let nx = f32::from_be_bytes(hdr[ext_start..ext_start + 4].try_into().unwrap());
        let ny = f32::from_be_bytes(hdr[ext_start + 4..ext_start + 8].try_into().unwrap());
        let flags = u32::from_be_bytes(hdr[ext_start + 8..ext_start + 12].try_into().unwrap());
        assert!((nx - 0.25).abs() < 1e-6);
        assert!((ny - 0.75).abs() < 1e-6);
        assert_eq!(flags, DROP_FLAG_AUTO_RENAME);
        assert_eq!(&hdr[ext_start + 12..ext_start + 28], &tid);
    }

    #[test]
    fn encodes_piulink1_transfer_header() {
        let dev = "linux-0123456789ABCDEF";
        let tok = "A".repeat(48);
        let hdr = encode_transfer_v1_header(dev, &tok, "demo.txt", 4096).unwrap();
        assert_eq!(&hdr[..8], b"PIULINK1");
        assert_eq!(u16::from_be_bytes([hdr[8], hdr[9]]) as usize, dev.len());
        assert_eq!(u16::from_be_bytes([hdr[10], hdr[11]]) as usize, tok.len());
        assert_eq!(u16::from_be_bytes([hdr[12], hdr[13]]) as usize, "demo.txt".len());
        assert_eq!(u64::from_be_bytes(hdr[14..22].try_into().unwrap()), 4096);
        assert_eq!(&hdr[22..22 + dev.len()], dev.as_bytes());
    }

    #[test]
    fn percent_decodes_and_sanitizes_download_names() {
        assert_eq!(
            percent_decode_header("%E6%B5%8B%E8%AF%95%20file.txt"),
            "测试 file.txt"
        );
        assert_eq!(sanitize_download_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_download_filename("C:\\Users\\a\\report.pdf"), "report.pdf");
        assert_eq!(sanitize_download_filename(".."), "download.bin");
    }
}
