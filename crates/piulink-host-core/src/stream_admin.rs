//! Pure-Rust client for `piulink-stream-host` local admin HTTPS API (`127.0.0.1:48990`).
//!
//! Enrolls authorized client certificates (`action: "enroll"`) and arms
//! launch permits (`action: "arm"`) via `/api/piulink/device-access` using
//! the credential stored in Windows Credential Manager (`ATIPiu Labs/PiuLink Host/Sunshine control`).

use crate::tls_identity::compute_spki_sha256_upper;
use anyhow::{bail, Result};
use base64::Engine;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;

const CREDENTIAL_TARGET: &str = "ATIPiu Labs/PiuLink Host/Sunshine control";
pub const STREAM_ADMIN_PORT: u16 = 48990;

fn configured_admin_port() -> u16 {
    crate::config::HostConfig::default().derived_ports().admin
}

pub fn der_to_pem_certificate(der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = std::str::from_utf8(chunk) {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

#[derive(Debug)]
struct LoopbackSpkiVerifier {
    allowed_spkis_upper: Vec<String>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

fn read_stream_host_cert_spki_upper() -> Option<String> {
    let base = std::env::var_os("PIULINK_PROFILE_LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
        })?;
    let pem_path = base.join("PiuLink").join("RustHost").join("host.pem");
    let pem_bytes = std::fs::read(&pem_path).ok()?;
    let mut reader = std::io::BufReader::new(pem_bytes.as_slice());
    let cert = rustls_pemfile::certs(&mut reader).next()?.ok()?;
    compute_spki_sha256_upper(&cert).ok()
}

impl ServerCertVerifier for LoopbackSpkiVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if self.allowed_spkis_upper.is_empty() {
            return Err(rustls::Error::General(
                "stream admin TLS verification requires at least one pinned SPKI".into(),
            ));
        }
        let actual = compute_spki_sha256_upper(end_entity)
            .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        let matched = self.allowed_spkis_upper.iter().any(|expected| {
            actual.as_bytes().len() == expected.as_bytes().len()
                && actual.as_bytes().ct_eq(expected.as_bytes()).unwrap_u8() == 1
        });
        if !matched {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadSignature,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(windows)]
fn read_stream_admin_credentials() -> Option<(String, String)> {
    use windows_sys::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
    };

    let target: Vec<u16> = CREDENTIAL_TARGET
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut cred_ptr: *mut CREDENTIALW = std::ptr::null_mut();
    unsafe {
        if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) == 0
            || cred_ptr.is_null()
        {
            return None;
        }
        let entry = &*cred_ptr;
        let user = if !entry.UserName.is_null() {
            let mut len = 0usize;
            while len < 512 && *entry.UserName.add(len) != 0 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(entry.UserName, len))
        } else {
            String::new()
        };
        let blob_len = entry.CredentialBlobSize as usize;
        let pass = if !entry.CredentialBlob.is_null() && blob_len >= 2 && blob_len % 2 == 0 {
            let bytes = std::slice::from_raw_parts(entry.CredentialBlob, blob_len);
            let u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            String::from_utf16_lossy(&u16s)
        } else {
            String::new()
        };
        CredFree(cred_ptr as *const _);
        if user.is_empty() || pass.is_empty() {
            None
        } else {
            Some((user, pass))
        }
    }
}

#[cfg(not(windows))]
fn read_stream_admin_credentials() -> Option<(String, String)> {
    None
}

fn prelogin_admin_credentials() -> Option<(String, String)> {
    if std::env::var_os("PIULINK_PROFILE_LOCALAPPDATA").is_none() {
        return None;
    }
    let token = std::env::var("PIULINK_PRELOGIN_ADMIN_TOKEN").ok()?;
    if token.len() < 32 {
        return None;
    }
    Some(("piulink-prelogin".to_string(), token))
}

fn encode_basic_auth(user: &str, pass: &str) -> String {
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    format!("Basic {basic}")
}

fn managed_auth_header() -> Option<String> {
    if cfg!(test) {
        return None;
    }
    read_stream_admin_credentials().map(|(user, pass)| encode_basic_auth(&user, &pass))
}

fn auth_header_from_credentials() -> Result<String> {
    // Loopback tests use explicit mock credentials via the *_at helpers. Never
    // send a test session's display actions to the user's running Host.
    if cfg!(test) {
        anyhow::bail!("Live stream admin is unavailable in unit tests");
    }
    let Some((user, pass)) = prelogin_admin_credentials().or_else(read_stream_admin_credentials) else {
        anyhow::bail!("Stream host admin credentials not found in Windows Credential Manager.");
    };
    Ok(encode_basic_auth(&user, &pass))
}

fn send_admin_request(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
    csrf_token: Option<&str>,
) -> Result<(u16, serde_json::Value, String)> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut allowed_spkis_upper = Vec::new();
    if let Some(expected) = expected_spki_upper {
        let up = expected.to_ascii_uppercase();
        if !up.is_empty() {
            allowed_spkis_upper.push(up);
        }
    }
    if let Some(stream_spki) = read_stream_host_cert_spki_upper() {
        if !allowed_spkis_upper.iter().any(|s| s == &stream_spki) {
            allowed_spkis_upper.push(stream_spki);
        }
    }
    let verifier = Arc::new(LoopbackSpkiVerifier {
        allowed_spkis_upper,
        provider: provider.clone(),
    });
    let cfg = Arc::new(
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth(),
    );
    let server_name = ServerName::try_from("127.0.0.1")?;
    let conn = ClientConnection::new(cfg, server_name)?;
    let addr: SocketAddr = ([127, 0, 0, 1], port).into();
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    // Allow enough time for live_capture::replace (lock_change 4s + current_within 3s + replace 10s).
    tcp.set_read_timeout(Some(Duration::from_secs(20)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut tls = StreamOwned::new(conn, tcp);

    let payload = match body {
        Some(v) => Some(serde_json::to_vec(v)?),
        None => None,
    };
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {auth_header}\r\nConnection: close\r\n"
    );
    if let Some(token) = csrf_token.filter(|s| !s.is_empty()) {
        req.push_str(&format!("X-CSRF-Token: {token}\r\n"));
    }
    if let Some(ref bytes) = payload {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            bytes.len()
        ));
    }
    req.push_str("\r\n");
    tls.write_all(req.as_bytes())?;
    if let Some(ref bytes) = payload {
        tls.write_all(bytes)?;
    }
    tls.flush()?;

    let mut resp = String::new();
    let _ = tls.read_to_string(&mut resp);
    let status_line = resp.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body_str = resp
        .split_once("\r\n\r\n")
        .or_else(|| resp.split_once("\n\n"))
        .map(|(_, b)| b)
        .unwrap_or("");
    let val: serde_json::Value = serde_json::from_str(body_str).unwrap_or(serde_json::Value::Null);
    Ok((status_code, val, body_str.trim().to_string()))
}

fn format_admin_http_error(path: &str, status: u16, val: &serde_json::Value, raw_body: &str) -> String {
    let server_detail = val
        .get("detail")
        .or_else(|| val.get("error"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(d) = server_detail {
        return format!("Stream admin {path} failed with HTTP {status}: {d}");
    }
    let compact_raw: String = raw_body
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(256)
        .collect();
    if !compact_raw.is_empty() {
        format!("Stream admin {path} failed with HTTP {status}: {compact_raw}")
    } else {
        format!("Stream admin {path} failed with HTTP {status}")
    }
}

fn fetch_csrf_token(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
) -> Option<String> {
    let (status, val, _) = send_admin_request(
        port,
        expected_spki_upper,
        auth_header,
        "GET",
        "/api/csrf-token",
        None,
        None,
    )
    .ok()?;
    if status != 200 {
        return None;
    }
    val.get("csrf_token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn csrf_token_cache() -> &'static std::sync::Mutex<std::collections::HashMap<u16, String>> {
    static TOKENS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<u16, String>>> =
        std::sync::OnceLock::new();
    TOKENS.get_or_init(Default::default)
}

fn cached_csrf_token(port: u16) -> Option<String> {
    csrf_token_cache().lock().ok()?.get(&port).cloned()
}

fn store_csrf_token(port: u16, token: String) {
    if let Ok(mut map) = csrf_token_cache().lock() {
        map.insert(port, token);
    }
}

fn clear_csrf_token(port: u16) {
    if let Ok(mut map) = csrf_token_cache().lock() {
        map.remove(&port);
    }
}

fn is_csrf_error(status: u16, val: &serde_json::Value) -> bool {
    matches!(status, 400 | 403)
        && val
            .get("error")
            .and_then(|v| v.as_str())
            .is_some_and(|e| e.to_ascii_lowercase().contains("csrf"))
}

fn send_admin_post_with_csrf_once(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<(u16, serde_json::Value, String)> {
    let cached = cached_csrf_token(port);
    let (status, val, raw_body) = send_admin_request(
        port,
        expected_spki_upper,
        auth_header,
        "POST",
        path,
        body,
        cached.as_deref(),
    )?;
    if is_csrf_error(status, &val) {
        if let Some(fresh) = fetch_csrf_token(port, expected_spki_upper, auth_header) {
            store_csrf_token(port, fresh.clone());
            return send_admin_request(
                port,
                expected_spki_upper,
                auth_header,
                "POST",
                path,
                body,
                Some(&fresh),
            );
        }
    }
    Ok((status, val, raw_body))
}

fn send_admin_post_with_csrf_and_fallback<F>(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    path: &str,
    body: Option<&serde_json::Value>,
    fallback_auth: F,
) -> Result<(u16, serde_json::Value, String)>
where
    F: FnOnce() -> Option<String>,
{
    let (status, val, raw_body) =
        send_admin_post_with_csrf_once(port, expected_spki_upper, auth_header, path, body)?;
    if status == 401 {
        clear_csrf_token(port);
        if let Some(fallback_header) = fallback_auth().filter(|h| h != auth_header) {
            return send_admin_post_with_csrf_once(
                port,
                expected_spki_upper,
                &fallback_header,
                path,
                body,
            );
        }
    }
    Ok((status, val, raw_body))
}

fn send_admin_post_with_csrf(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    path: &str,
    body: Option<&serde_json::Value>,
) -> Result<(u16, serde_json::Value, String)> {
    send_admin_post_with_csrf_and_fallback(
        port,
        expected_spki_upper,
        auth_header,
        path,
        body,
        managed_auth_header,
    )
}

fn post_admin_json_response_with_fallback<F>(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    path: &str,
    body: &serde_json::Value,
    fallback_auth: F,
) -> Result<serde_json::Value>
where
    F: FnOnce() -> Option<String>,
{
    let (status, val, raw_body) = send_admin_post_with_csrf_and_fallback(
        port,
        expected_spki_upper,
        auth_header,
        path,
        Some(body),
        fallback_auth,
    )?;
    if status != 200 {
        bail!("{}", format_admin_http_error(path, status, &val, &raw_body));
    }
    Ok(val)
}

fn post_admin_json_response(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    path: &str,
    body: &serde_json::Value,
) -> Result<serde_json::Value> {
    post_admin_json_response_with_fallback(
        port,
        expected_spki_upper,
        auth_header,
        path,
        body,
        managed_auth_header,
    )
}

fn post_admin_json(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    path: &str,
    body: &serde_json::Value,
) -> Result<()> {
    let _ = post_admin_json_response(port, expected_spki_upper, auth_header, path, body)?;
    Ok(())
}

/// Enrolls the authorized client certificate into `piulink-stream-host` (`48990`).
pub fn enroll_stream_client(
    expected_spki_upper: Option<&str>,
    device_name: &str,
    peer_cert_der: &[u8],
    peer_fp_upper: &str,
) -> Result<()> {
    let auth_header = auth_header_from_credentials()?;
    let cert_pem = der_to_pem_certificate(peer_cert_der);
    let owner_lower = peer_fp_upper.to_ascii_lowercase();

    post_admin_json(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/device-access",
        &serde_json::json!({
            "action": "enroll",
            "name": device_name,
            "certificate": cert_pem,
            "owner": owner_lower,
        }),
    )
}

/// Arms a 36-char UUID launch permit (`action: "arm"`) for `(owner, peer_ip)`.
pub fn arm_stream_launch(
    expected_spki_upper: Option<&str>,
    request_id: &str,
    peer_fp_upper: &str,
    peer_ip: IpAddr,
) -> Result<()> {
    let auth_header = auth_header_from_credentials()?;
    post_admin_json(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/device-access",
        &serde_json::json!({
            "action": "arm",
            "requestId": request_id.to_ascii_lowercase(),
            "owner": peer_fp_upper.to_ascii_lowercase(),
            "address": peer_ip.to_string(),
        }),
    )
}

/// Notifies `piulink-stream-host` (`48990`) that display preparation succeeded (`/api/piulink/prepared`).
pub fn notify_stream_prepared(
    expected_spki_upper: Option<&str>,
    request_id: &str,
    peer_fp_upper: &str,
    output_name: Option<&str>,
) -> Result<()> {
    let auth_header = auth_header_from_credentials()?;
    let mut body = serde_json::json!({
        "requestId": request_id.to_ascii_lowercase(),
        "owner": peer_fp_upper.to_ascii_lowercase(),
        "ready": true,
    });
    if let Some(out) = output_name.filter(|s| !s.is_empty()) {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("output".to_string(), serde_json::json!(out));
        }
    }
    post_admin_json(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/prepared",
        &body,
    )
}

/// Aborts a prepared display lease on `piulink-stream-host` (`48990`).
pub fn abort_stream_prepared(
    expected_spki_upper: Option<&str>,
    request_id: &str,
    peer_fp_upper: &str,
) -> Result<()> {
    let auth_header = auth_header_from_credentials()?;
    post_admin_json(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/prepared",
        &serde_json::json!({
            "requestId": request_id.to_ascii_lowercase(),
            "owner": peer_fp_upper.to_ascii_lowercase(),
            "action": "abort",
        }),
    )
}

/// Queries (`desired == None`) or updates (`desired == Some((w, h, fps))`) the live
/// encoder video mode on `piulink-stream-host` (`48990`) via `/api/piulink/prepared`.
pub fn live_video_mode(
    expected_spki_upper: Option<&str>,
    session_id: &str,
    peer_fp_upper: &str,
    desired: Option<(u32, u32, u32)>,
) -> Result<(u32, u32, u32)> {
    let auth_header = auth_header_from_credentials()?;
    let (action, width, height, fps) = match desired {
        Some((w, h, f)) => ("resize-video", w, h, f),
        None => ("video-size", 0, 0, 0),
    };
    let val = post_admin_json_response(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/prepared",
        &serde_json::json!({
            "requestId": session_id.to_ascii_lowercase(),
            "owner": peer_fp_upper.to_ascii_lowercase(),
            "action": action,
            "width": width,
            "height": height,
            "fps": fps,
        }),
    )?;
    let aw = val.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let ah = val.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let af = val.get("fps").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    if aw == 0 || ah == 0 {
        bail!("Encoder did not confirm live video dimensions");
    }
    Ok((aw, ah, af))
}

/// Pauses (or clears when `hold_ms == 0`) automatic capture reopen on `piulink-stream-host`
/// during an intentional display topology transition so DXGI churn does not trigger
/// redundant WGC/NVENC rebuilds or premature session termination.
pub fn live_topology_hold(
    expected_spki_upper: Option<&str>,
    session_id: &str,
    peer_fp_upper: &str,
    hold_ms: u32,
) -> Result<()> {
    let auth_header = auth_header_from_credentials()?;
    let _ = post_admin_json_response(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/prepared",
        &serde_json::json!({
            "requestId": session_id.to_ascii_lowercase(),
            "owner": peer_fp_upper.to_ascii_lowercase(),
            "action": "topology-hold",
            "holdMs": hold_ms,
        }),
    )?;
    Ok(())
}

/// Switches the live capture output on `piulink-stream-host` (`48990`).
pub fn live_switch_capture(
    expected_spki_upper: Option<&str>,
    session_id: &str,
    peer_fp_upper: &str,
    output: &str,
    desired: Option<(u32, u32, u32)>,
) -> Result<(u32, u32, u32)> {
    let auth_header = auth_header_from_credentials()?;
    let (w, h, f) = desired.unwrap_or((0, 0, 0));
    let val = post_admin_json_response(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/prepared",
        &serde_json::json!({
            "requestId": session_id.to_ascii_lowercase(),
            "owner": peer_fp_upper.to_ascii_lowercase(),
            "ready": true,
            "action": "capture",
            "output": output,
            "width": w,
            "height": h,
            "fps": f,
        }),
    )?;
    let aw = val.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let ah = val.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let af = val.get("fps").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    Ok((aw, ah, af))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualDisplayStatus {
    pub available: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamAdminDisplay {
    pub device_id: String,
    pub display_name: String,
    pub friendly_name: String,
    pub is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamHostState {
    pub active_streams: u32,
    pub active_stream_fingerprints: Vec<String>,
    pub current_application_id: u32,
    pub launch_pending: bool,
    pub display_prepared: bool,
    pub busy: bool,
    pub live_video_resize: bool,
    pub live_video_frame_rate: bool,
    pub per_session_capture_output: bool,
    pub live_display_inventory: bool,
    pub displays: Vec<StreamAdminDisplay>,
}

impl StreamHostState {
    pub fn is_busy(&self) -> bool {
        self.active_streams > 0 || self.launch_pending || self.display_prepared || self.busy
    }
}

fn parse_stream_host_state(val: &serde_json::Value) -> StreamHostState {
    let displays = val
        .get("displays")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let device_id = item
                        .get("device_id")
                        .or_else(|| item.get("deviceId"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if device_id.is_empty() {
                        return None;
                    }
                    let display_name = item
                        .get("display_name")
                        .or_else(|| item.get("displayName"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let friendly_name = item
                        .get("friendly_name")
                        .or_else(|| item.get("friendlyName"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let is_primary = item
                        .get("info")
                        .and_then(|i| i.get("primary"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    Some(StreamAdminDisplay {
                        device_id,
                        display_name,
                        friendly_name,
                        is_primary,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let active_streams = val
        .get("activeStreams")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u32;
    let launch_pending = val
        .get("launchPending")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let display_prepared = val
        .get("displayPrepared")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let busy = val
        .get("busy")
        .and_then(|v| v.as_bool())
        .unwrap_or(active_streams > 0 || launch_pending || display_prepared);

    StreamHostState {
        active_streams,
        active_stream_fingerprints: val.get("activeStreamFingerprints")
            .and_then(|v| v.as_array()).into_iter().flatten()
            .filter_map(|v| v.as_str())
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .take(active_streams as usize)
            .map(str::to_ascii_uppercase).collect(),
        current_application_id: val
            .get("currentApplicationId")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32,
        launch_pending,
        display_prepared,
        busy,
        live_video_resize: val
            .get("liveVideoResize")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        live_video_frame_rate: val
            .get("liveVideoFrameRate")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        per_session_capture_output: val
            .get("perSessionCaptureOutput")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        live_display_inventory: val
            .get("liveDisplayInventory")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        displays,
    }
}

fn get_stream_state_at_with_fallback<F>(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    fallback_auth: F,
) -> Result<StreamHostState>
where
    F: FnOnce() -> Option<String>,
{
    let (mut status, mut val, mut raw_body) = send_admin_request(
        port,
        expected_spki_upper,
        auth_header,
        "GET",
        "/api/piulink/state",
        None,
        None,
    )?;
    if status == 401 {
        clear_csrf_token(port);
        if let Some(fallback_header) = fallback_auth().filter(|h| h != auth_header) {
            (status, val, raw_body) = send_admin_request(
                port,
                expected_spki_upper,
                &fallback_header,
                "GET",
                "/api/piulink/state",
                None,
                None,
            )?;
        }
    }
    if status != 200 {
        bail!(
            "{}",
            format_admin_http_error("/api/piulink/state", status, &val, &raw_body)
        );
    }
    Ok(parse_stream_host_state(&val))
}

fn get_stream_state_at(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
) -> Result<StreamHostState> {
    get_stream_state_at_with_fallback(port, expected_spki_upper, auth_header, managed_auth_header)
}

/// Queries live stream count, capabilities, and display inventory from `piulink-stream-host` (`48990`).
pub fn get_stream_state(expected_spki_upper: Option<&str>) -> Result<StreamHostState> {
    get_stream_state_on_port(configured_admin_port(), expected_spki_upper)
}

/// Queries live stream state from a specific local admin port (`config.derived_ports().admin`).
pub fn get_stream_state_on_port(
    port: u16,
    expected_spki_upper: Option<&str>,
) -> Result<StreamHostState> {
    let auth_header = auth_header_from_credentials()?;
    get_stream_state_at(port, expected_spki_upper, &auth_header)
}

fn close_active_app_at(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
) -> Result<bool> {
    let (status, val, raw_body) =
        send_admin_post_with_csrf(port, expected_spki_upper, auth_header, "/api/apps/close", None)?;
    if status != 200 {
        bail!(
            "{}",
            format_admin_http_error("/api/apps/close", status, &val, &raw_body)
        );
    }
    Ok(val.get("status").and_then(|v| v.as_bool()).unwrap_or(true))
}

/// Closes the currently running streaming application / disconnects active session via `POST /api/apps/close`.
pub fn close_active_app(
    port: Option<u16>,
    expected_spki_upper: Option<&str>,
) -> Result<bool> {
    let auth_header = auth_header_from_credentials()?;
    close_active_app_at(
        port.unwrap_or_else(configured_admin_port),
        expected_spki_upper,
        &auth_header,
    )
}

fn reset_display_device_persistence_at(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
) -> Result<bool> {
    let (status, val, raw_body) = send_admin_post_with_csrf(
        port,
        expected_spki_upper,
        auth_header,
        "/api/reset-display-device-persistence",
        None,
    )?;
    if status != 200 {
        bail!(
            "{}",
            format_admin_http_error(
                "/api/reset-display-device-persistence",
                status,
                &val,
                &raw_body
            )
        );
    }
    Ok(val.get("status").and_then(|v| v.as_bool()).unwrap_or(true))
}

/// Resets persisted display device / exclusive topology state via `POST /api/reset-display-device-persistence`.
pub fn reset_display_device_persistence(
    port: Option<u16>,
    expected_spki_upper: Option<&str>,
) -> Result<bool> {
    let auth_header = auth_header_from_credentials()?;
    reset_display_device_persistence_at(
        port.unwrap_or_else(configured_admin_port),
        expected_spki_upper,
        &auth_header,
    )
}

fn virtual_display_action_at(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    body: &serde_json::Value,
) -> Result<VirtualDisplayStatus> {
    let val = post_admin_json_response(
        port,
        expected_spki_upper,
        auth_header,
        "/api/piulink/virtual-display",
        body,
    )?;
    Ok(VirtualDisplayStatus {
        available: val.get("available").and_then(|v| v.as_bool()).unwrap_or(false),
        enabled: val.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

/// Queries managed MttVDD virtual display availability and enabled state via `48990`.
pub fn virtual_display_status(expected_spki_upper: Option<&str>) -> Result<VirtualDisplayStatus> {
    let auth_header = auth_header_from_credentials()?;
    virtual_display_action_at(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        &serde_json::json!({ "action": "status" }),
    )
}

/// Enables the managed MttVDD virtual display via `48990` `/api/piulink/virtual-display`.
pub fn virtual_display_enable(
    expected_spki_upper: Option<&str>,
    request_id: &str,
    peer_fp_upper: &str,
) -> Result<VirtualDisplayStatus> {
    let auth_header = auth_header_from_credentials()?;
    virtual_display_action_at(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        &serde_json::json!({
            "action": "enable",
            "requestId": request_id.to_ascii_lowercase(),
            "owner": peer_fp_upper.to_ascii_lowercase(),
        }),
    )
}

/// Disables the managed MttVDD virtual display via `48990` `/api/piulink/virtual-display`.
pub fn virtual_display_disable(expected_spki_upper: Option<&str>) -> Result<VirtualDisplayStatus> {
    let auth_header = auth_header_from_credentials()?;
    virtual_display_action_at(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        &serde_json::json!({ "action": "disable" }),
    )
}

fn check_live_session_at(
    port: u16,
    expected_spki_upper: Option<&str>,
    auth_header: &str,
    session_id: &str,
    peer_fp_upper: &str,
) -> Result<bool> {
    let (status, val, raw_body) = send_admin_post_with_csrf(
        port,
        expected_spki_upper,
        auth_header,
        "/api/piulink/prepared",
        Some(&serde_json::json!({
            "requestId": session_id.to_ascii_lowercase(),
            "owner": peer_fp_upper.to_ascii_lowercase(),
            "action": "check-live-session",
        })),
    )?;
    if status == 200 {
        return Ok(val.get("status").and_then(|v| v.as_bool()).unwrap_or(true));
    }
    if status == 409 {
        return Ok(false);
    }
    bail!(
        "{}",
        format_admin_http_error("/api/piulink/prepared (check-live-session)", status, &val, &raw_body)
    );
}

/// Checks whether `(session_id, peer_fp_upper)` owns an active live capture session on `48990`.
pub fn check_live_session(
    expected_spki_upper: Option<&str>,
    session_id: &str,
    peer_fp_upper: &str,
) -> Result<bool> {
    let auth_header = auth_header_from_credentials()?;
    check_live_session_at(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        session_id,
        peer_fp_upper,
    )
}

/// Registers or updates a display preparation lease on `piulink-stream-host` (`48990`).
pub fn prepare_display_lease(
    expected_spki_upper: Option<&str>,
    request_id: &str,
    peer_fp_upper: &str,
    ready: bool,
    output_name: Option<&str>,
    mode: Option<&str>,
) -> Result<()> {
    let _ = prepare_display_lease_shared(
        expected_spki_upper,
        request_id,
        peer_fp_upper,
        ready,
        output_name,
        mode,
        false,
    )?;
    Ok(())
}

pub fn prepare_display_lease_shared(
    expected_spki_upper: Option<&str>,
    request_id: &str,
    peer_fp_upper: &str,
    ready: bool,
    output_name: Option<&str>,
    mode: Option<&str>,
    shared: bool,
) -> Result<bool> {
    let auth_header = auth_header_from_credentials()?;
    let mut body = serde_json::json!({
        "requestId": request_id.to_ascii_lowercase(),
        "owner": peer_fp_upper.to_ascii_lowercase(),
        "ready": ready,
    });
    if let Some(obj) = body.as_object_mut() {
        if shared {
            obj.insert("shared".to_string(), serde_json::json!(true));
        }
        if let Some(out) = output_name.filter(|s| !s.is_empty()) {
            obj.insert("output".to_string(), serde_json::json!(out));
        }
        if let Some(m) = mode.filter(|s| !s.is_empty()) {
            obj.insert("mode".to_string(), serde_json::json!(m));
        }
    }
    let val = post_admin_json_response(
        configured_admin_port(),
        expected_spki_upper,
        &auth_header,
        "/api/piulink/prepared",
        &body,
    )?;
    Ok(val
        .get("joinedShared")
        .and_then(|v| v.as_bool())
        .unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tls_identity::HostTlsIdentity;
    use rustls::ServerConnection;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    fn spawn_mock_admin(
        response_status: u16,
        response_json: serde_json::Value,
    ) -> (u16, String, thread::JoinHandle<(String, String)>) {
        let id = HostTlsIdentity::generate().unwrap();
        let spki = id.spki_fingerprint_sha256_upper.clone();
        let cfg = id.build_server_config().unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            let conn = ServerConnection::new(cfg).unwrap();
            let mut tls = StreamOwned::new(conn, tcp);
            let mut reader = BufReader::new(&mut tls);
            let mut req_line = String::new();
            reader.read_line(&mut req_line).unwrap();
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    break;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            let mut body_buf = vec![0u8; content_len];
            if content_len > 0 {
                reader.read_exact(&mut body_buf).unwrap();
            }
            let body_str = String::from_utf8_lossy(&body_buf).to_string();
            let payload = serde_json::to_vec(&response_json).unwrap();
            let resp = format!(
                "HTTP/1.1 {response_status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            let inner = reader.into_inner();
            inner.write_all(resp.as_bytes()).unwrap();
            inner.write_all(&payload).unwrap();
            inner.flush().unwrap();
            (req_line.trim().to_string(), body_str)
        });
        (port, spki, handle)
    }

    #[test]
    fn only_live_well_formed_stream_fingerprints_are_reported() {
        let mut input = serde_json::json!({
            "activeStreams": 1, "activeStreamFingerprints": ["bad", "ab".repeat(32)]
        });
        assert_eq!(parse_stream_host_state(&input).active_stream_fingerprints, vec!["AB".repeat(32)]);
        input["activeStreams"] = 0.into();
        assert!(parse_stream_host_state(&input).active_stream_fingerprints.is_empty());
    }

    #[test]
    fn get_stream_state_parses_live_state_and_displays() {
        let (port, spki, handle) = spawn_mock_admin(
            200,
            serde_json::json!({
                "activeStreams": 1,
                "currentApplicationId": 42,
                "liveVideoResize": true,
                "liveVideoFrameRate": true,
                "perSessionCaptureOutput": true,
                "liveDisplayInventory": true,
                "displays": [{
                    "device_id": "{11111111-1111-1111-1111-111111111111}",
                    "display_name": "\\\\.\\DISPLAY1",
                    "friendly_name": "Primary Monitor",
                    "info": { "primary": true }
                }]
            }),
        );
        let state = get_stream_state_at(port, Some(&spki), "Basic dGVzdDp0ZXN0").unwrap();
        let (req_line, _) = handle.join().unwrap();
        assert_eq!(req_line, "GET /api/piulink/state HTTP/1.1");
        assert_eq!(state.active_streams, 1);
        assert!(state.is_busy());
        assert!(state.live_video_resize);
        assert_eq!(state.displays.len(), 1);
        assert!(state.displays[0].is_primary);
        assert_eq!(state.displays[0].display_name, "\\\\.\\DISPLAY1");

        let (port_pending, spki_pending, handle_pending) = spawn_mock_admin(
            200,
            serde_json::json!({
                "activeStreams": 0,
                "currentApplicationId": 0,
                "launchPending": true,
                "displayPrepared": true,
                "busy": true
            }),
        );
        let pending_state =
            get_stream_state_at(port_pending, Some(&spki_pending), "Basic dGVzdDp0ZXN0").unwrap();
        let _ = handle_pending.join().unwrap();
        assert_eq!(pending_state.active_streams, 0);
        assert!(pending_state.launch_pending);
        assert!(pending_state.display_prepared);
        assert!(pending_state.busy);
        assert!(pending_state.is_busy());
    }

    #[test]
    fn virtual_display_status_and_check_live_session_handle_http_codes() {
        let (port, spki, handle) = spawn_mock_admin(
            200,
            serde_json::json!({ "status": true, "available": true, "enabled": false }),
        );
        let st = virtual_display_action_at(
            port,
            Some(&spki),
            "Basic dGVzdDp0ZXN0",
            &serde_json::json!({ "action": "status" }),
        )
        .unwrap();
        let (req_line, body) = handle.join().unwrap();
        assert_eq!(req_line, "POST /api/piulink/virtual-display HTTP/1.1");
        assert!(body.contains("\"status\""));
        assert!(st.available);
        assert!(!st.enabled);

        let (port2, spki2, handle2) =
            spawn_mock_admin(409, serde_json::json!({ "status": false }));
        let active = check_live_session_at(
            port2,
            Some(&spki2),
            "Basic dGVzdDp0ZXN0",
            "00000000-0000-4000-8000-000000000001",
            "AABBCC",
        )
        .unwrap();
        let (req_line2, _) = handle2.join().unwrap();
        assert_eq!(req_line2, "POST /api/piulink/prepared HTTP/1.1");
        assert!(!active);
    }

    #[test]
    fn close_active_app_posts_to_apps_close_endpoint() {
        let (port, spki, handle) =
            spawn_mock_admin(200, serde_json::json!({ "status": true }));
        let closed = close_active_app_at(port, Some(&spki), "Basic dGVzdDp0ZXN0").unwrap();
        let (req_line, _) = handle.join().unwrap();
        assert_eq!(req_line, "POST /api/apps/close HTTP/1.1");
        assert!(closed);
    }

    #[test]
    fn reset_display_device_persistence_posts_to_reset_endpoint() {
        let (port, spki, handle) =
            spawn_mock_admin(200, serde_json::json!({ "status": true }));
        let reset =
            reset_display_device_persistence_at(port, Some(&spki), "Basic dGVzdDp0ZXN0").unwrap();
        let (req_line, _) = handle.join().unwrap();
        assert_eq!(
            req_line,
            "POST /api/reset-display-device-persistence HTTP/1.1"
        );
        assert!(reset);
    }

    #[test]
    fn post_retries_with_csrf_token_after_403_missing_csrf() {
        let id = HostTlsIdentity::generate().unwrap();
        let tls_cfg = id.build_server_config().unwrap();
        let spki = id.spki_fingerprint_sha256_upper.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut seen_csrf_header = false;
            for step in 0..3 {
                let (tcp, _) = listener.accept().unwrap();
                let conn = rustls::ServerConnection::new(tls_cfg.clone()).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (code, body) = match step {
                    0 => {
                        assert!(raw.starts_with("POST /api/piulink/device-access "));
                        (403, r#"{"status":false,"error":"Missing CSRF token"}"#)
                    }
                    1 => {
                        assert!(raw.starts_with("GET /api/csrf-token "));
                        (200, r#"{"csrf_token":"tok-12345"}"#)
                    }
                    _ => {
                        assert!(raw.starts_with("POST /api/piulink/device-access "));
                        seen_csrf_header = raw.contains("X-CSRF-Token: tok-12345");
                        (200, r#"{"status":true}"#)
                    }
                };
                let resp = format!(
                    "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            seen_csrf_header
        });

        let val = post_admin_json_response(
            port,
            Some(&spki),
            "Basic dGVzdDp0ZXN0",
            "/api/piulink/device-access",
            &serde_json::json!({ "action": "arm" }),
        )
        .unwrap();
        assert_eq!(val["status"], serde_json::json!(true));
        assert!(handle.join().unwrap(), "retry POST must carry X-CSRF-Token");
    }

    #[test]
    fn post_admin_json_surfaces_http_400_detail_and_raw_body_fallback() {
        let (port, spki, handle) = spawn_mock_admin(
            400,
            serde_json::json!({ "status": false, "detail": "selected display is not available for capture" }),
        );
        let err = post_admin_json_response(
            port,
            Some(&spki),
            "Basic dGVzdDp0ZXN0",
            "/api/piulink/prepared",
            &serde_json::json!({ "ready": true }),
        )
        .unwrap_err()
        .to_string();
        let _ = handle.join().unwrap();
        assert!(err.contains("HTTP 400"), "got: {err}");
        assert!(
            err.contains("selected display is not available for capture"),
            "got: {err}"
        );

        // Even when an older stream-host returns bare {"status":false}, raw body is surfaced.
        let (port2, spki2, handle2) =
            spawn_mock_admin(400, serde_json::json!({ "status": false }));
        let err2 = post_admin_json_response(
            port2,
            Some(&spki2),
            "Basic dGVzdDp0ZXN0",
            "/api/piulink/prepared",
            &serde_json::json!({ "ready": true }),
        )
        .unwrap_err()
        .to_string();
        let _ = handle2.join().unwrap();
        assert!(err2.contains("HTTP 400"), "got: {err2}");
        assert!(err2.contains("\"status\":false"), "got: {err2}");
    }

    #[test]
    fn loopback_spki_verifier_fails_closed_when_allowed_list_is_empty() {
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let verifier = LoopbackSpkiVerifier {
            allowed_spkis_upper: Vec::new(),
            provider,
        };
        let id = HostTlsIdentity::generate().unwrap();
        let mut reader = std::io::BufReader::new(id.cert_pem.as_bytes());
        let cert = rustls_pemfile::certs(&mut reader).next().unwrap().unwrap();
        let server_name = ServerName::try_from("127.0.0.1").unwrap();
        let err = verifier
            .verify_server_cert(&cert, &[], &server_name, &[], UnixTime::now())
            .unwrap_err();
        assert!(
            matches!(err, rustls::Error::General(_)),
            "expected rustls::Error::General on empty allowed SPKI list, got {err:?}"
        );
    }

    #[test]
    fn post_falls_back_to_managed_credentials_on_401_and_clears_stale_csrf() {
        let id = HostTlsIdentity::generate().unwrap();
        let tls_cfg = id.build_server_config().unwrap();
        let spki = id.spki_fingerprint_sha256_upper.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let prelogin_auth = encode_basic_auth("piulink-prelogin", "0123456789abcdef0123456789abcdef");
        let managed_auth = encode_basic_auth("piulink", "managed-secret-after-handoff");
        store_csrf_token(port, "stale-prelogin-csrf".to_string());

        let prelogin_expected = prelogin_auth.clone();
        let managed_expected = managed_auth.clone();
        let handle = std::thread::spawn(move || {
            let mut observed_steps = Vec::new();
            for step in 0..4 {
                let (tcp, _) = listener.accept().unwrap();
                let conn = rustls::ServerConnection::new(tls_cfg.clone()).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (code, body) = match step {
                    0 => {
                        assert!(raw.starts_with("POST /api/piulink/device-access "));
                        assert!(raw.contains(&format!("Authorization: {prelogin_expected}")));
                        assert!(raw.contains("X-CSRF-Token: stale-prelogin-csrf"));
                        observed_steps.push("prelogin-401");
                        (401, r#"{"status":false}"#)
                    }
                    1 => {
                        assert!(raw.starts_with("POST /api/piulink/device-access "));
                        assert!(raw.contains(&format!("Authorization: {managed_expected}")));
                        assert!(
                            !raw.contains("X-CSRF-Token: stale-prelogin-csrf"),
                            "stale CSRF token must be cleared before managed fallback retry"
                        );
                        observed_steps.push("managed-403-csrf");
                        (403, r#"{"status":false,"error":"Missing CSRF token"}"#)
                    }
                    2 => {
                        assert!(raw.starts_with("GET /api/csrf-token "));
                        assert!(raw.contains(&format!("Authorization: {managed_expected}")));
                        observed_steps.push("managed-csrf-fetch");
                        (200, r#"{"csrf_token":"fresh-managed-csrf"}"#)
                    }
                    _ => {
                        assert!(raw.starts_with("POST /api/piulink/device-access "));
                        assert!(raw.contains(&format!("Authorization: {managed_expected}")));
                        assert!(raw.contains("X-CSRF-Token: fresh-managed-csrf"));
                        observed_steps.push("managed-200");
                        (200, r#"{"status":true}"#)
                    }
                };
                let resp = format!(
                    "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            observed_steps
        });

        let val = post_admin_json_response_with_fallback(
            port,
            Some(&spki),
            &prelogin_auth,
            "/api/piulink/device-access",
            &serde_json::json!({ "action": "arm" }),
            || Some(managed_auth.clone()),
        )
        .unwrap();
        assert_eq!(val["status"], serde_json::json!(true));
        assert_eq!(
            handle.join().unwrap(),
            vec!["prelogin-401", "managed-403-csrf", "managed-csrf-fetch", "managed-200"]
        );
        assert_eq!(
            cached_csrf_token(port).as_deref(),
            Some("fresh-managed-csrf")
        );
        clear_csrf_token(port);
    }

    #[test]
    fn post_does_not_retry_401_when_fallback_is_absent_or_unchanged() {
        let (port, spki, handle) = spawn_mock_admin(401, serde_json::json!({ "status": false }));
        let err = post_admin_json_response_with_fallback(
            port,
            Some(&spki),
            "Basic dGVzdDp0ZXN0",
            "/api/piulink/device-access",
            &serde_json::json!({ "action": "arm" }),
            || None,
        )
        .unwrap_err()
        .to_string();
        let _ = handle.join().unwrap();
        assert!(err.contains("HTTP 401"), "got: {err}");

        let (port2, spki2, handle2) =
            spawn_mock_admin(401, serde_json::json!({ "status": false }));
        let err2 = post_admin_json_response_with_fallback(
            port2,
            Some(&spki2),
            "Basic dGVzdDp0ZXN0",
            "/api/piulink/device-access",
            &serde_json::json!({ "action": "arm" }),
            || Some("Basic dGVzdDp0ZXN0".to_string()),
        )
        .unwrap_err()
        .to_string();
        let _ = handle2.join().unwrap();
        assert!(err2.contains("HTTP 401"), "got: {err2}");
    }

    #[test]
    fn get_stream_state_falls_back_to_managed_credentials_on_401() {
        let id = HostTlsIdentity::generate().unwrap();
        let tls_cfg = id.build_server_config().unwrap();
        let spki = id.spki_fingerprint_sha256_upper.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let prelogin_auth = encode_basic_auth("piulink-prelogin", "0123456789abcdef0123456789abcdef");
        let managed_auth = encode_basic_auth("piulink", "managed-secret-after-handoff");

        let prelogin_expected = prelogin_auth.clone();
        let managed_expected = managed_auth.clone();
        let handle = std::thread::spawn(move || {
            for step in 0..2 {
                let (tcp, _) = listener.accept().unwrap();
                let conn = rustls::ServerConnection::new(tls_cfg.clone()).unwrap();
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let (code, body) = if step == 0 {
                    assert!(raw.contains(&format!("Authorization: {prelogin_expected}")));
                    (401, r#"{"status":false}"#)
                } else {
                    assert!(raw.contains(&format!("Authorization: {managed_expected}")));
                    (200, r#"{"activeStreams":0,"busy":false}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let state = get_stream_state_at_with_fallback(
            port,
            Some(&spki),
            &prelogin_auth,
            || Some(managed_auth.clone()),
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(state.active_streams, 0);
        assert!(!state.is_busy());
    }
}
