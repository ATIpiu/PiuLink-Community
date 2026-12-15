//! Companion TCP protocol client (Marker 0x02 fingerprint, Marker 0x03 display inventory).

use anyhow::{bail, Context, Result};
use piulink_client_app::CompanionInventory;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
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

/// Connects to a PiuLink Host Companion server over mTLS (`0x16` TLS ClientHello),
/// sends HTTP `GET /v1/displays`, and decodes the `CompanionInventory` JSON body.
pub fn fetch_companion_displays_http_mtls(
    host: &str,
    port: u16,
    identity: &crate::gamestream::ClientIdentity,
    timeout: Duration,
) -> Result<CompanionInventory> {
    let mut tcp = connect_with_timeout(host, port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let tls_cfg = identity.rustls_config(None)?;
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

/// Connects to a PiuLink Host Companion server over mTLS (`0x16` TLS ClientHello),
/// sends Marker `0x03`, and decodes the 4-byte big-endian length-prefixed `CompanionInventory` JSON.
pub fn fetch_companion_displays_mtls(
    host: &str,
    port: u16,
    identity: &crate::gamestream::ClientIdentity,
    timeout: Duration,
) -> Result<CompanionInventory> {
    let mut tcp = connect_with_timeout(host, port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;

    let tls_cfg = identity.rustls_config(None)?;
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

/// Calls Companion mTLS `POST /v1/displays/select` with `accessPermit` (aligned with
/// Windows Client `stream/display.rs`) to prepare the host display and open the stream launch gate.
pub fn prepare_host_display_select(
    host: &str,
    companion_port: u16,
    identity: &crate::gamestream::ClientIdentity,
    device_key: &crate::device_access::DeviceKey,
    preferred_display_id: Option<&str>,
    password: Option<&str>,
    timeout: Duration,
) -> Result<Option<String>> {
    // 1. Obtain a fresh Marker 0x01 launchPermit (auto-authorized for already-paired certs or password)
    let probe = probe_companion_fingerprint(host, companion_port, timeout)?;
    let access = crate::device_access::exchange_device_access(
        host,
        companion_port,
        &probe.fingerprint,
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

    // 2. Pick target display from Companion inventory (HTTP mTLS GET /v1/displays -> mTLS 0x03 -> plaintext 0x03 fallback)
    let inv = fetch_companion_displays_http_mtls(host, companion_port, identity, timeout)
        .or_else(|err| {
            eprintln!("warn: GET /v1/displays failed on {host}:{companion_port}: {err:#}");
            fetch_companion_displays_mtls(host, companion_port, identity, timeout)
        })
        .or_else(|err| {
            eprintln!("warn: mTLS 0x03 displays failed on {host}:{companion_port}: {err:#}");
            fetch_companion_displays(host, companion_port, timeout)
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
        "requestId": request_id,
        "accessPermit": permit,
    }))?;

    // 3. POST /v1/displays/select over Companion mTLS (48011)
    let mut tcp = connect_with_timeout(host, companion_port, timeout)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let tls_cfg = identity.rustls_config(None)?;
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
