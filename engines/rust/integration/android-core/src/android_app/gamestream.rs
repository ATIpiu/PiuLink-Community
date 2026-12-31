//! Pure-Rust GameStream & PiuLink Companion HTTP/mTLS client for Android.
//!
//! Replaces Java `NvHTTP`, `PairingManager`, `DeviceAccessClient`, `DisplayInventoryClient`,
//! `PairedSocketTls`, and OkHttp with pure Rust `rustls` + `roxmltree`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use roxmltree::Document;
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};

use crate::android_app::identity::AndroidIdentity;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_HTTP_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub unique_id: String,
    pub hostname: String,
    pub mac: Option<String>,
    pub local_ip: Option<String>,
    pub external_ip: Option<String>,
    pub app_version: Option<String>,
    pub gfe_version: Option<String>,
    pub https_port: u16,
    pub companion_port: u16,
    pub paired: bool,
    pub current_game: u32,
    pub server_codec_modes: u32,
    pub server_cert_der: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteApp {
    pub id: u32,
    pub title: String,
    pub is_hdr_supported: bool,
    pub is_desktop: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessStatus {
    pub approved: bool,
    pub pending: bool,
    pub rejected: bool,
    pub host_name: Option<String>,
    pub fingerprint: Option<String>,
    pub server_cert_der_b64: Option<String>,
    pub error: Option<String>,
}

fn connect_tcp(host: &str, port: u16, timeout: Duration, io_timeout: Duration) -> Result<TcpStream> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .with_context(|| format!("resolve {host}:{port}"))?
        .collect();
    if addrs.is_empty() {
        bail!("no address resolved for {host}:{port}");
    }
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(io_timeout));
                let _ = stream.set_write_timeout(Some(io_timeout));
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("connect failed to {host}:{port}")))
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>)> {
    if raw.is_empty() {
        bail!("connection closed before HTTP response (EOF)");
    }
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("malformed HTTP response (no header terminator)"))?;
    let header_str = std::str::from_utf8(&raw[..header_end]).unwrap_or("");
    let status_line = header_str.lines().next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let body_slice = &raw[header_end + 4..];

    let is_chunked = header_str.lines().any(|l| {
        let lower = l.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });

    let body = if is_chunked {
        decode_chunked(body_slice)
    } else {
        body_slice.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(pos) = data.windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let size_str = std::str::from_utf8(&data[..pos]).unwrap_or("").trim();
        let size_hex = size_str.split(';').next().unwrap_or("").trim();
        let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        data = &data[pos + 2..];
        if chunk_len == 0 || data.len() < chunk_len {
            break;
        }
        out.extend_from_slice(&data[..chunk_len]);
        data = &data[chunk_len..];
        if data.starts_with(b"\r\n") {
            data = &data[2..];
        }
    }
    out
}

fn read_all_bounded<R: Read>(reader: &mut R) -> Result<Vec<u8>> {
    let mut buf = Vec::with_capacity(8192);
    let mut tmp = [0u8; 4096];
    loop {
        match reader.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                let take = n.min(MAX_HTTP_BYTES.saturating_sub(buf.len()));
                buf.extend_from_slice(&tmp[..take]);
                if buf.len() >= MAX_HTTP_BYTES {
                    break;
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                if buf.is_empty() {
                    bail!("HTTP response read timed out");
                }
                break;
            }
            Err(_) => break,
        }
    }
    Ok(buf)
}

pub fn http_get(host: &str, port: u16, path: &str) -> Result<(u16, Vec<u8>)> {
    http_get_with_timeout(host, port, path, IO_TIMEOUT)
}

pub fn http_get_with_timeout(
    host: &str,
    port: u16,
    path: &str,
    io_timeout: Duration,
) -> Result<(u16, Vec<u8>)> {
    let mut stream = connect_tcp(host, port, CONNECT_TIMEOUT, io_timeout)?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nUser-Agent: PiuLink-Android-Rust\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    let raw = read_all_bounded(&mut stream)?;
    parse_http_response(&raw)
}

pub fn https_request(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    content_type: Option<&str>,
    identity: &AndroidIdentity,
    expected_server_cert_der: Option<&[u8]>,
) -> Result<(u16, Vec<u8>, Option<Vec<u8>>)> {
    https_request_with_timeout(
        host,
        port,
        method,
        path,
        body,
        content_type,
        identity,
        expected_server_cert_der,
        IO_TIMEOUT,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn https_request_with_timeout(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    content_type: Option<&str>,
    identity: &AndroidIdentity,
    expected_server_cert_der: Option<&[u8]>,
    io_timeout: Duration,
) -> Result<(u16, Vec<u8>, Option<Vec<u8>>)> {
    let tls_cfg = identity.build_tls_config(expected_server_cert_der)?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("piulink.local".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;

    let tcp = connect_tcp(host, port, CONNECT_TIMEOUT, io_timeout)?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)
        .context("create rustls client connection")?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nUser-Agent: PiuLink-Android-Rust\r\n"
    );
    if let Some(ct) = content_type {
        req.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!("Content-Length: {}\r\n", b.len()));
    }
    req.push_str("\r\n");

    tls.write_all(req.as_bytes())?;
    if let Some(b) = body {
        tls.write_all(b)?;
    }
    tls.flush()?;

    let peer_cert_der = tls
        .conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(|c| c.as_ref().to_vec());

    let raw = read_all_bounded(&mut tls)?;
    let (status, resp_body) = parse_http_response(&raw)?;
    Ok((status, resp_body, peer_cert_der))
}

fn xml_text<'a>(doc: &'a Document<'a>, tag: &str) -> Option<String> {
    doc.descendants()
        .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(tag))
        .and_then(|n| n.text())
        .map(|t| t.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn fetch_server_info(
    host: &str,
    http_port: u16,
    https_port: u16,
    identity: &AndroidIdentity,
    expected_server_cert_der: Option<&[u8]>,
) -> Result<ServerInfo> {
    let query = format!("/serverinfo?uniqueid={}&uuid={}", identity.unique_id, uuid::Uuid::new_v4());

    // Try mTLS HTTPS first when we have a cert or https_port > 0, fallback to HTTP
    let (body, peer_cert) = if https_port > 0 {
        match https_request(
            host,
            https_port,
            "GET",
            &query,
            None,
            None,
            identity,
            expected_server_cert_der,
        ) {
            Ok((200, b, cert)) if !b.is_empty() => (b, cert),
            _ => {
                let (st, b) = http_get(host, http_port, &query)?;
                if st != 200 {
                    bail!("HTTP /serverinfo returned status {st}");
                }
                (b, None)
            }
        }
    } else {
        let (st, b) = http_get(host, http_port, &query)?;
        if st != 200 {
            bail!("HTTP /serverinfo returned status {st}");
        }
        (b, None)
    };

    let xml_str = std::str::from_utf8(&body).context("serverinfo not UTF-8")?;
    let doc = Document::parse(xml_str).map_err(|e| anyhow::anyhow!("parse serverinfo XML: {e}"))?;

    let unique_id = xml_text(&doc, "uniqueid")
        .ok_or_else(|| anyhow::anyhow!("serverinfo missing <uniqueid>"))?;
    let hostname = xml_text(&doc, "hostname").unwrap_or_else(|| host.to_string());
    let parsed_https = xml_text(&doc, "HttpsPort")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(if https_port > 0 { https_port } else { http_port.saturating_sub(5) });
    let companion_port = xml_text(&doc, "PiuLinkCompanionPort")
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(48011);
    let paired = xml_text(&doc, "PairStatus")
        .map(|s| s == "1" || s.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let current_game = xml_text(&doc, "currentgame")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let server_codec_modes = xml_text(&doc, "ServerCodecModeSupport")
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);

    Ok(ServerInfo {
        unique_id,
        hostname,
        mac: xml_text(&doc, "mac"),
        local_ip: xml_text(&doc, "LocalIP"),
        external_ip: xml_text(&doc, "ExternalIP"),
        app_version: xml_text(&doc, "appversion"),
        gfe_version: xml_text(&doc, "GfeVersion"),
        https_port: parsed_https,
        companion_port,
        paired,
        current_game,
        server_codec_modes,
        server_cert_der: peer_cert,
    })
}

pub fn fetch_app_list(
    host: &str,
    https_port: u16,
    identity: &AndroidIdentity,
    expected_server_cert_der: Option<&[u8]>,
) -> Result<Vec<RemoteApp>> {
    let path = format!("/applist?uniqueid={}&uuid={}", identity.unique_id, uuid::Uuid::new_v4());
    let (status, body, _) = https_request(
        host,
        https_port,
        "GET",
        &path,
        None,
        None,
        identity,
        expected_server_cert_der,
    )?;
    if status != 200 {
        bail!("/applist returned HTTP {status}");
    }
    let xml_str = std::str::from_utf8(&body).context("applist not UTF-8")?;
    let doc = Document::parse(xml_str).map_err(|e| anyhow::anyhow!("parse applist XML: {e}"))?;

    let mut apps = Vec::new();
    for node in doc.descendants().filter(|n| n.is_element() && n.tag_name().name() == "App") {
        let id = node
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "ID")
            .and_then(|c| c.text())
            .and_then(|t| t.trim().parse::<u32>().ok());
        let title = node
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "AppTitle")
            .and_then(|c| c.text())
            .map(|t| t.trim().to_string())
            .unwrap_or_default();
        let hdr = node
            .children()
            .find(|c| c.is_element() && c.tag_name().name() == "IsHdrSupported")
            .and_then(|c| c.text())
            .map(|t| t.trim() == "1")
            .unwrap_or(false);

        if let Some(app_id) = id {
            let is_desktop = title.eq_ignore_ascii_case("Desktop")
                || title.contains("桌面")
                || title.eq_ignore_ascii_case("Full Desktop");
            apps.push(RemoteApp {
                id: app_id,
                title,
                is_hdr_supported: hdr,
                is_desktop,
            });
        }
    }
    Ok(apps)
}

pub fn quit_app(
    host: &str,
    https_port: u16,
    identity: &AndroidIdentity,
    expected_server_cert_der: Option<&[u8]>,
) -> Result<()> {
    let path = format!("/cancel?uniqueid={}&uuid={}", identity.unique_id, uuid::Uuid::new_v4());
    let (status, _, _) = https_request(
        host,
        https_port,
        "GET",
        &path,
        None,
        None,
        identity,
        expected_server_cert_der,
    )?;
    if status != 200 {
        bail!("/cancel returned HTTP {status}");
    }
    Ok(())
}

pub fn launch_or_resume(
    host: &str,
    https_port: u16,
    identity: &AndroidIdentity,
    expected_server_cert_der: Option<&[u8]>,
    verb: &str,
    app_id: u32,
    width: u32,
    height: u32,
    fps: u32,
    rikey_hex: &str,
    rikeyid: u32,
    sops: bool,
    play_local_audio: bool,
) -> Result<String> {
    let mode = format!("{width}x{height}x{fps}");
    let path = format!(
        "/{verb}?uniqueid={}&uuid={}&appid={app_id}&mode={mode}&additionalStates=1&sops={}&rikey={rikey_hex}&rikeyid={rikeyid}&localAudioPlayMode={}&surroundAudioInfo=196610&remoteControllersBitmap=0&gcmap=0&gcpersist=0",
        identity.unique_id,
        uuid::Uuid::new_v4(),
        if sops { 1 } else { 0 },
        if play_local_audio { 1 } else { 0 },
    );
    let (status, body, _) = https_request(
        host,
        https_port,
        "GET",
        &path,
        None,
        None,
        identity,
        expected_server_cert_der,
    )?;
    if status != 200 {
        bail!("/{verb} returned HTTP {status}");
    }
    let xml_str = std::str::from_utf8(&body).context("launch response not UTF-8")?;
    let doc = Document::parse(xml_str).map_err(|e| anyhow::anyhow!("parse launch XML: {e}"))?;
    if let Some(session_url) = xml_text(&doc, "sessionUrl0") {
        return Ok(session_url);
    }
    Ok(format!("rtsp://{host}:48010"))
}

pub fn request_device_access(
    host: &str,
    companion_port: u16,
    identity: &AndroidIdentity,
    device_name: &str,
    password: Option<&str>,
    expected_server_cert_der: &[u8],
) -> Result<AccessStatus> {
    let payload = serde_json::json!({
        "clientCertPem": String::from_utf8_lossy(&identity.cert_pem),
        "clientFingerprint": identity.fingerprint_sha256,
        "clientUniqueId": identity.unique_id,
        "deviceName": device_name,
        "platform": "android",
        "password": password.unwrap_or(""),
    });
    let body = serde_json::to_vec(&payload)?;
    let (status, resp_body, peer_cert) = https_request(
        host,
        companion_port,
        "POST",
        "/api/v1/access/request",
        Some(&body),
        Some("application/json"),
        identity,
        Some(expected_server_cert_der),
    )?;

    let cert_b64 = peer_cert
        .as_ref()
        .map(|d| base64::engine::general_purpose::STANDARD.encode(d));
    let parsed: serde_json::Value =
        serde_json::from_slice(&resp_body).unwrap_or_else(|_| serde_json::json!({}));

    let state = parsed
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let approved = status == 200
        && (state.eq_ignore_ascii_case("approved")
            || parsed.get("approved").and_then(|v| v.as_bool()).unwrap_or(false));
    let pending = state.eq_ignore_ascii_case("pending") || status == 202;
    let rejected = state.eq_ignore_ascii_case("rejected") || status == 403;

    Ok(AccessStatus {
        approved,
        pending,
        rejected,
        host_name: parsed.get("hostName").and_then(|v| v.as_str()).map(String::from),
        fingerprint: peer_cert.as_deref().map(crate::android_app::identity::sha256_hex),
        server_cert_der_b64: cert_b64,
        error: parsed.get("error").and_then(|v| v.as_str()).map(String::from),
    })
}
