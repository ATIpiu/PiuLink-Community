use crate::identity::cert_sha256_hex;
use crate::HostState;
use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use rand::RngCore;
use rustls::{ServerConfig, ServerConnection, SignatureScheme};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, UNIX_EPOCH};
use x509_parser::parse_x509_certificate;

const MAX_COMPANION_WORKERS: usize = 32;
const MAX_JSON_BODY_BYTES: usize = 16 * 1024;
const MAX_TRANSFER_LIST_ENTRIES: usize = 1000;
const MAX_TRANSFER_UPLOAD_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TRANSFER_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024 * 1024;

struct WorkerSlot(Arc<AtomicUsize>);

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_worker(counter: &Arc<AtomicUsize>, limit: usize) -> Option<WorkerSlot> {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= limit {
            return None;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(WorkerSlot(Arc::clone(counter))),
            Err(next) => cur = next,
        }
    }
}

pub const CMD_DEVICE_ACCESS: u8 = 0x01;
pub const CMD_FINGERPRINT: u8 = 0x02;
pub const CMD_DISPLAY_MANIFEST: u8 = 0x03;
pub const CMD_TLS_CLIENT_HELLO: u8 = 0x16;

struct PrefixedStream {
    prefix: Option<u8>,
    inner: TcpStream,
}

impl Read for PrefixedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(b) = self.prefix.take() {
            buf[0] = b;
            return Ok(1);
        }
        self.inner.read(buf)
    }
}

impl Write for PrefixedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub fn spawn_companion_server(
    listener: TcpListener,
    state: Arc<HostState>,
) -> Result<JoinHandle<()>> {
    let candidate_tls = state.identity.build_candidate_tls_server_config()?;
    let active_workers = Arc::new(AtomicUsize::new(0));
    listener.set_nonblocking(true)?;
    let handle = thread::Builder::new()
        .name("piulink-android-companion".into())
        .spawn(move || {
            while !state.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let Some(slot) = try_acquire_worker(&active_workers, MAX_COMPANION_WORKERS)
                        else {
                            drop(stream);
                            continue;
                        };
                        let st = Arc::clone(&state);
                        let tls = Arc::clone(&candidate_tls);
                        let _ = thread::Builder::new()
                            .name("piulink-android-companion-conn".into())
                            .spawn(move || {
                                let _slot = slot;
                                let _ = handle_companion_client(stream, &st, &tls);
                            });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        if state.stop.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        })?;
    Ok(handle)
}

fn build_display_inventory(state: &HostState) -> serde_json::Value {
    let (width, height, refresh_hz) = *state.screen.read().unwrap_or_else(|e| e.into_inner());
    json!({
        "os": "android",
        "hostId": state.identity.unique_id,
        "deviceName": state.config.device_name,
        "exclusiveDisplay": false,
        "supportsSessionDisplays": false,
        "supportsSessionOutputKeys": false,
        "supportsVirtualDesktopResize": false,
        "supportsWindowGathering": false,
        "supportsDisplayScaling": false,
        "virtualResolutions": [],
        "virtualRefreshRates": [],
        "displays": [
            {
                "captureIndex": 0,
                "deviceId": "android:0",
                "id": "android:0",
                "name": state.config.device_name,
                "windowsName": "ANDROID_DISPLAY_0",
                "sessionOutputKey": null,
                "bounds": { "x": 0, "y": 0, "width": width, "height": height },
                "isPrimary": true,
                "primary": true,
                "isVirtual": false,
                "width": width,
                "height": height,
                "refreshRate": refresh_hz,
                "refreshHz": refresh_hz,
                "scalePercent": null,
                "scaleOptions": [],
                "modes": [],
                "isSelected": true
            }
        ]
    })
}

fn handle_companion_client(
    mut stream: TcpStream,
    state: &HostState,
    candidate_tls: &Arc<ServerConfig>,
) -> Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut cmd = [0u8; 1];
    stream.read_exact(&mut cmd)?;

    match cmd[0] {
        CMD_DEVICE_ACCESS => {
            handle_device_access_v1(stream, state, candidate_tls)?;
            return Ok(());
        }
        CMD_FINGERPRINT => {
            stream.write_all(state.identity.fingerprint.as_bytes())?;
            stream.flush()?;
        }
        CMD_DISPLAY_MANIFEST => {
            let body = serde_json::to_vec(&build_display_inventory(state))?;
            stream.write_all(&body)?;
            stream.flush()?;
        }
        CMD_TLS_CLIENT_HELLO => {
            handle_tls_companion(stream, cmd[0], state, candidate_tls)?;
            return Ok(());
        }
        _ => {}
    }

    let _ = stream.shutdown(Shutdown::Write);
    Ok(())
}

fn handle_tls_companion(
    stream: TcpStream,
    first_byte: u8,
    state: &HostState,
    candidate_tls: &Arc<ServerConfig>,
) -> Result<()> {
    let prefixed = PrefixedStream {
        prefix: Some(first_byte),
        inner: stream,
    };
    let server_conn = ServerConnection::new(Arc::clone(candidate_tls))?;
    let mut tls = rustls::StreamOwned::new(server_conn, prefixed);
    while tls.conn.is_handshaking() {
        if let Err(err) = tls.conn.complete_io(&mut tls.sock) {
            if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
    }

    let paired_tls = tls
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .is_some_and(|der| state.identity.is_cert_paired(der.as_ref()));

    let mut inner_first = [0u8; 1];
    if tls.read_exact(&mut inner_first).is_err() {
        return Ok(());
    }
    match inner_first[0] {
        CMD_FINGERPRINT => {
            tls.write_all(state.identity.fingerprint.as_bytes())?;
            tls.flush()?;
        }
        CMD_DISPLAY_MANIFEST => {
            let body = serde_json::to_vec(&build_display_inventory(state))?;
            tls.write_all(&body)?;
            tls.flush()?;
        }
        _ => {
            handle_tls_http_request(&mut tls, inner_first[0], state, paired_tls)?;
        }
    }
    Ok(())
}

fn write_http_json(tls: &mut impl Write, status: u16, value: &serde_json::Value) -> Result<()> {
    let reason = match status {
        200 => "OK",
        206 => "Partial Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        416 => "Range Not Satisfiable",
        _ => "Internal Server Error",
    };
    let body = serde_json::to_vec(value)?;
    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    tls.write_all(resp.as_bytes())?;
    tls.write_all(&body)?;
    tls.flush()?;
    Ok(())
}

fn handle_tls_http_request(
    tls: &mut rustls::StreamOwned<ServerConnection, PrefixedStream>,
    first_byte: u8,
    state: &HostState,
    paired_tls: bool,
) -> Result<()> {
    let mut buf = vec![first_byte];
    let mut tmp = [0u8; 2048];
    let _ = tls.sock.inner.set_read_timeout(Some(Duration::from_secs(5)));
    let mut header_end = None;
    while buf.len() < 16384 {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = Some(pos + 4);
            break;
        }
        match tls.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => break,
            Err(_) => break,
        }
    }
    let Some(hend) = header_end else {
        return write_http_json(tls, 400, &json!({ "error": "invalid_http_headers" }));
    };

    let headers_str = String::from_utf8_lossy(&buf[..hend]).into_owned();
    let mut lines = headers_str.lines();
    let request_line = lines.next().unwrap_or("").trim();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let content_length: u64 = headers
        .get("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);

    let requires_pairing = path.starts_with("/v1/displays")
        || path.starts_with("/v1/clipboard")
        || path.starts_with("/v1/transfer");
    if requires_pairing && !paired_tls {
        return write_http_json(tls, 403, &json!({ "error": "paired_tls_required" }));
    }

    if method == "POST" && path == "/v1/transfer/upload" {
        let prefetched = &buf[hend..];
        return handle_transfer_upload(tls, state, &headers, query, content_length, prefetched);
    }

    let want_len = (content_length as usize).min(MAX_JSON_BODY_BYTES);
    while buf.len() < hend + want_len {
        match tls.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    let req_body = &buf[hend..(hend + want_len).min(buf.len())];

    if path == "/v1/displays/clipboard" || path == "/v1/clipboard" {
        if method == "POST" {
            let text = if let Ok(v) = serde_json::from_slice::<serde_json::Value>(req_body) {
                v.get("text")
                    .and_then(|t| t.as_str())
                    .unwrap_or_default()
                    .to_owned()
            } else {
                String::from_utf8_lossy(req_body).to_string()
            };
            let seq = {
                let mut clip = state.clipboard.lock().unwrap_or_else(|e| e.into_inner());
                clip.0 = text.clone();
                clip.1 = clip.1.wrapping_add(1);
                clip.1
            };
            state.push_event(crate::types::HostEvent::ClipboardText { text });
            return write_http_json(tls, 200, &json!({ "ok": true, "sequence": seq }));
        } else {
            let (text, seq) = state
                .clipboard
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            return write_http_json(tls, 200, &json!({ "text": text, "sequence": seq }));
        }
    }

    if path == "/v1/displays/input-status" {
        let action = serde_json::from_slice::<serde_json::Value>(req_body)
            .ok()
            .and_then(|v| v.get("action").and_then(|a| a.as_str()).map(str::to_owned))
            .unwrap_or_default();
        return match action.as_str() {
            "textFocus" => {
                let active = state.text_focus.load(Ordering::Acquire);
                write_http_json(tls, 200, &json!({ "active": active }))
            }
            "virtualMicrophoneUse" => {
                write_http_json(tls, 200, &json!({ "available": false, "inUse": false }))
            }
            _ => {
                let active = state.text_focus.load(Ordering::Acquire);
                write_http_json(tls, 200, &json!({ "active": active, "status": "accepted" }))
            }
        };
    }

    if method == "GET" && path == "/v1/transfer/roots" {
        return handle_transfer_roots(tls, state);
    }
    if method == "POST" && path == "/v1/transfer/list" {
        return handle_transfer_list(tls, state, req_body);
    }
    if method == "POST" && path == "/v1/transfer/download" {
        return handle_transfer_download(tls, state, &headers, req_body);
    }

    if path.contains("/lock") {
        return write_http_json(tls, 200, &json!({ "locked": false, "supported": false }));
    }
    if path.contains("/displays/select")
        || path.contains("/displays/renew")
        || path.contains("/displays/release")
        || path.contains("/displays/lease")
        || path.contains("/displays/session")
        || method == "POST"
    {
        return write_http_json(
            tls,
            200,
            &json!({
                "status": "ready",
                "selectedDisplayId": "android:0",
                "deviceId": "android:0",
                "exclusive": false,
                "ok": true
            }),
        );
    }

    write_http_json(tls, 200, &build_display_inventory(state))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferRootEntry {
    label: String,
    path: String,
    kind: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TransferFileEntry {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    modified_ms: u64,
}

#[derive(Deserialize)]
struct TransferPathRequest {
    path: String,
}

fn clean_display_path(path: &Path) -> String {
    let raw = path.to_string_lossy().to_string();
    #[cfg(windows)]
    {
        if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    raw
}

fn is_symlink_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn ensure_transfer_roots(state: &HostState) -> io::Result<(PathBuf, PathBuf)> {
    let shared_root = state.config.data_dir.join("shared-files");
    let inbox_dir = shared_root.join("inbox");
    fs::create_dir_all(&inbox_dir)?;
    if is_symlink_path(&shared_root) || is_symlink_path(&inbox_dir) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "symlink transfer root rejected",
        ));
    }
    let canon_shared = fs::canonicalize(&shared_root)?;
    let canon_inbox = fs::canonicalize(&inbox_dir)?;
    Ok((canon_shared, canon_inbox))
}

fn resolve_authorized_transfer_path(
    state: &HostState,
    raw: &str,
) -> std::result::Result<(PathBuf, PathBuf), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid_path");
    }
    let candidate = PathBuf::from(trimmed);
    if !candidate.is_absolute() {
        return Err("invalid_path");
    }
    let (canon_shared, _) = ensure_transfer_roots(state).map_err(|_| "access_denied")?;
    if !candidate.exists() {
        return Err("not_found");
    }
    if is_symlink_path(&candidate) {
        return Err("access_denied");
    }
    let canon = fs::canonicalize(&candidate).map_err(|_| "not_found")?;
    if is_symlink_path(&canon) || !canon.starts_with(&canon_shared) {
        return Err("access_denied");
    }
    Ok((canon, canon_shared))
}

fn handle_transfer_roots(tls: &mut impl Write, state: &HostState) -> Result<()> {
    let Ok((canon_shared, canon_inbox)) = ensure_transfer_roots(state) else {
        return write_http_json(tls, 500, &json!({ "error": "transfer_root_unavailable" }));
    };
    let roots = vec![
        TransferRootEntry {
            label: "PiuLink 接收目录".to_owned(),
            path: clean_display_path(&canon_inbox),
            kind: "inbox".to_owned(),
        },
        TransferRootEntry {
            label: "PiuLink 共享目录".to_owned(),
            path: clean_display_path(&canon_shared),
            kind: "shared".to_owned(),
        },
    ];
    write_http_json(tls, 200, &json!({ "roots": roots }))
}

fn handle_transfer_list(tls: &mut impl Write, state: &HostState, req_body: &[u8]) -> Result<()> {
    let Ok(req) = serde_json::from_slice::<TransferPathRequest>(req_body) else {
        return write_http_json(tls, 400, &json!({ "error": "invalid_request" }));
    };
    let (canon, canon_root) = match resolve_authorized_transfer_path(state, &req.path) {
        Ok(v) => v,
        Err(code) => {
            let status = match code {
                "not_found" => 404,
                "access_denied" => 403,
                _ => 400,
            };
            return write_http_json(tls, status, &json!({ "error": code }));
        }
    };
    if !canon.is_dir() {
        return write_http_json(tls, 400, &json!({ "error": "not_a_directory" }));
    }
    let Ok(rd) = fs::read_dir(&canon) else {
        return write_http_json(tls, 403, &json!({ "error": "access_denied" }));
    };

    let mut entries = Vec::new();
    for entry_res in rd {
        let Ok(entry) = entry_res else { continue };
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        if is_symlink_path(&path) {
            continue;
        }
        let Ok(canon_entry) = fs::canonicalize(&path) else {
            continue;
        };
        if !canon_entry.starts_with(&canon_root) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() || name.starts_with(".piulink-upload-") {
            continue;
        }
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        entries.push(TransferFileEntry {
            name,
            path: clean_display_path(&canon_entry),
            is_dir,
            size,
            modified_ms,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    let truncated = entries.len() > MAX_TRANSFER_LIST_ENTRIES;
    if truncated {
        entries.truncate(MAX_TRANSFER_LIST_ENTRIES);
    }

    let display_path = clean_display_path(&canon);
    let parent = canon
        .parent()
        .filter(|p| p.starts_with(&canon_root) && *p != canon)
        .map(clean_display_path);

    write_http_json(
        tls,
        200,
        &json!({
            "path": display_path,
            "parent": parent,
            "entries": entries,
            "truncated": truncated,
        }),
    )
}

fn percent_encode_header(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn parse_single_byte_range(raw: &str, total_size: u64) -> Option<(u64, u64)> {
    if total_size == 0 {
        return None;
    }
    let spec = raw.trim().strip_prefix("bytes=")?.trim();
    if spec.contains(',') {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;
    let start_str = start_str.trim();
    let end_str = end_str.trim();
    if start_str.is_empty() {
        let suffix: u64 = end_str.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        return Some((total_size.saturating_sub(suffix), total_size - 1));
    }
    let start: u64 = start_str.parse().ok()?;
    if start >= total_size {
        return None;
    }
    let end = if end_str.is_empty() {
        total_size - 1
    } else {
        end_str.parse::<u64>().ok()?.min(total_size - 1)
    };
    (end >= start).then_some((start, end))
}

fn handle_transfer_download(
    tls: &mut impl Write,
    state: &HostState,
    headers: &HashMap<String, String>,
    req_body: &[u8],
) -> Result<()> {
    let Ok(req) = serde_json::from_slice::<TransferPathRequest>(req_body) else {
        return write_http_json(tls, 400, &json!({ "error": "invalid_request" }));
    };
    let (canon, _) = match resolve_authorized_transfer_path(state, &req.path) {
        Ok(v) => v,
        Err(code) => {
            let status = match code {
                "not_found" => 404,
                "access_denied" => 403,
                _ => 400,
            };
            return write_http_json(tls, status, &json!({ "error": code }));
        }
    };
    let meta = match fs::metadata(&canon) {
        Ok(m) if m.is_file() => m,
        Ok(_) => return write_http_json(tls, 400, &json!({ "error": "not_a_file" })),
        Err(_) => return write_http_json(tls, 404, &json!({ "error": "not_found" })),
    };
    let size = meta.len();
    if size > MAX_TRANSFER_DOWNLOAD_BYTES {
        return write_http_json(tls, 400, &json!({ "error": "file_too_large" }));
    }
    let Ok(mut file) = File::open(&canon) else {
        return write_http_json(tls, 403, &json!({ "error": "access_denied" }));
    };
    let file_name = canon
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download.bin");
    let encoded_name = percent_encode_header(file_name);

    let (start_offset, bytes_to_send, header) = if let Some(raw_range) = headers.get("range") {
        let Some((start, end)) = parse_single_byte_range(raw_range, size) else {
            let body = serde_json::to_vec(&json!({ "error": "range_not_satisfiable" }))?;
            let hdr = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Type: application/json\r\nContent-Range: bytes */{size}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            tls.write_all(hdr.as_bytes())?;
            tls.write_all(&body)?;
            tls.flush()?;
            return Ok(());
        };
        let len = end - start + 1;
        let hdr = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{size}\r\nContent-Length: {len}\r\nX-File-Name: {encoded_name}\r\nConnection: close\r\n\r\n"
        );
        (start, len, hdr)
    } else {
        let hdr = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Length: {size}\r\nX-File-Name: {encoded_name}\r\nConnection: close\r\n\r\n"
        );
        (0, size, hdr)
    };
    if start_offset > 0 {
        file.seek(SeekFrom::Start(start_offset))?;
    }
    tls.write_all(header.as_bytes())?;
    let mut chunk = [0u8; 65536];
    let mut remaining = bytes_to_send;
    while remaining > 0 {
        let to_read = (remaining as usize).min(chunk.len());
        let n = file.read(&mut chunk[..to_read])?;
        if n == 0 {
            break;
        }
        tls.write_all(&chunk[..n])?;
        remaining -= n as u64;
    }
    tls.flush()?;
    Ok(())
}

fn percent_decode_utf8(input: &str) -> std::result::Result<String, &'static str> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let hex_val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("invalid_filename");
            }
            let hi = hex_val(bytes[i + 1]).ok_or("invalid_filename")?;
            let lo = hex_val(bytes[i + 2]).ok_or("invalid_filename")?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "invalid_filename")
}

fn validate_upload_filename(raw: &str) -> std::result::Result<String, &'static str> {
    let trimmed = raw.trim();
    if raw.is_empty()
        || trimmed.is_empty()
        || trimmed != raw
        || trimmed == "."
        || trimmed == ".."
        || trimmed.ends_with('.')
        || trimmed.ends_with(' ')
        || trimmed.encode_utf16().count() > 240
    {
        return Err("invalid_filename");
    }
    if raw.chars().any(|c| {
        c == '\0'
            || c.is_control()
            || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
    }) {
        return Err("invalid_filename");
    }
    Ok(trimmed.to_owned())
}

fn handle_transfer_upload(
    tls: &mut rustls::StreamOwned<ServerConnection, PrefixedStream>,
    state: &HostState,
    headers: &HashMap<String, String>,
    query: Option<&str>,
    content_length: u64,
    prefetched: &[u8],
) -> Result<()> {
    let raw_name = headers
        .get("x-piulink-filename")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            query.and_then(|q| {
                q.split('&').find_map(|pair| {
                    let (k, v) = pair.split_once('=')?;
                    (k == "name").then_some(v)
                })
            })
        });
    let Some(raw_name) = raw_name else {
        return write_http_json(tls, 400, &json!({ "error": "missing_filename" }));
    };
    let file_name = match percent_decode_utf8(raw_name).and_then(|d| validate_upload_filename(&d)) {
        Ok(n) => n,
        Err(code) => return write_http_json(tls, 400, &json!({ "error": code })),
    };

    if content_length > MAX_TRANSFER_UPLOAD_BYTES {
        return write_http_json(
            tls,
            413,
            &json!({
                "error": "payload_too_large",
                "maxBytes": MAX_TRANSFER_UPLOAD_BYTES,
            }),
        );
    }

    let Ok((_, canon_inbox)) = ensure_transfer_roots(state) else {
        return write_http_json(tls, 500, &json!({ "error": "upload_write_failed" }));
    };

    let temp_path = canon_inbox.join(format!(".piulink-upload-{}.tmp", uuid::Uuid::new_v4()));
    let Ok(mut temp_file) = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
    else {
        return write_http_json(tls, 500, &json!({ "error": "upload_write_failed" }));
    };

    let _ = tls.sock.inner.set_read_timeout(Some(Duration::from_secs(30)));
    let take_prefetched = (content_length as usize).min(prefetched.len());
    if take_prefetched > 0 {
        if temp_file.write_all(&prefetched[..take_prefetched]).is_err() {
            let _ = fs::remove_file(&temp_path);
            return write_http_json(tls, 500, &json!({ "error": "upload_write_failed" }));
        }
    }
    let mut remaining = content_length.saturating_sub(take_prefetched as u64);
    let mut chunk = [0u8; 65536];
    while remaining > 0 {
        let to_read = (remaining as usize).min(chunk.len());
        match tls.read(&mut chunk[..to_read]) {
            Ok(0) => {
                let _ = fs::remove_file(&temp_path);
                return write_http_json(tls, 400, &json!({ "error": "unexpected_eof" }));
            }
            Ok(n) => {
                if temp_file.write_all(&chunk[..n]).is_err() {
                    let _ = fs::remove_file(&temp_path);
                    return write_http_json(tls, 500, &json!({ "error": "upload_write_failed" }));
                }
                remaining -= n as u64;
            }
            Err(_) => {
                let _ = fs::remove_file(&temp_path);
                return write_http_json(tls, 500, &json!({ "error": "upload_write_failed" }));
            }
        }
    }
    let _ = temp_file.flush();
    let _ = temp_file.sync_all();
    drop(temp_file);

    let Ok((saved_name, saved_path)) =
        commit_uploaded_temp_file(&temp_path, &canon_inbox, &file_name)
    else {
        let _ = fs::remove_file(&temp_path);
        return write_http_json(tls, 500, &json!({ "error": "upload_write_failed" }));
    };

    write_http_json(
        tls,
        200,
        &json!({
            "ok": true,
            "fileName": saved_name,
            "size": content_length,
            "savedPath": clean_display_path(&saved_path),
        }),
    )
}

/// Atomically publish `temp_path` into `canon_inbox` without clobbering any existing file.
/// Uses `hard_link` (atomic `EEXIST` on collision) with a `create_new(true)` copy fallback
/// for filesystems that do not support hard links.
fn commit_uploaded_temp_file(
    temp_path: &Path,
    canon_inbox: &Path,
    file_name: &str,
) -> io::Result<(String, PathBuf)> {
    let (stem, ext) = match file_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (file_name, None),
    };
    for idx in 0..=1000u32 {
        let candidate_name = if idx == 0 {
            file_name.to_owned()
        } else {
            match ext {
                Some(e) => format!("{stem} ({idx}).{e}"),
                None => format!("{stem} ({idx})"),
            }
        };
        let dst_path = canon_inbox.join(&candidate_name);
        match fs::hard_link(temp_path, &dst_path) {
            Ok(()) => {
                let _ = fs::remove_file(temp_path);
                return Ok((candidate_name, dst_path));
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => {
                // Filesystem may not support hard links; fall back to atomic create_new(true).
                match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dst_path)
                {
                    Ok(mut dst_file) => {
                        let copy_res = File::open(temp_path).and_then(|mut src| {
                            io::copy(&mut src, &mut dst_file)?;
                            dst_file.flush()?;
                            dst_file.sync_all()
                        });
                        drop(dst_file);
                        if let Err(err) = copy_res {
                            let _ = fs::remove_file(&dst_path);
                            return Err(err);
                        }
                        let _ = fs::remove_file(temp_path);
                        return Ok((candidate_name, dst_path));
                    }
                    Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                    Err(err) => return Err(err),
                }
            }
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "unable to allocate unique upload filename",
    ))
}

fn write_framed_json(tls: &mut impl Write, val: &serde_json::Value) -> Result<()> {
    let bytes = serde_json::to_vec(val)?;
    tls.write_all(&(bytes.len() as u32).to_be_bytes())?;
    tls.write_all(&bytes)?;
    tls.flush()?;
    Ok(())
}

const P256_SPKI_PREFIX: &[u8] = &[
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
    0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

fn verify_device_access_proof(
    signature: Option<&str>,
    key: Option<&str>,
    transcript: &[u8],
    client_der: &[u8],
) -> bool {
    let Some(sig_b64) = signature.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(sig_bytes) = BASE64_STANDARD.decode(sig_b64) else {
        return false;
    };
    if sig_bytes.is_empty() {
        return false;
    }

    #[allow(deprecated)]
    let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;

    if let Some(key_b64) = key.map(str::trim).filter(|s| !s.is_empty()) {
        // Clients sign Device Access v1 transcripts with a dedicated ECDSA P-256
        // DeviceAccessKey (separate from their RSA-2048 mTLS streaming certificate).
        let Ok(pub_spki) = BASE64_STANDARD.decode(key_b64) else {
            return false;
        };
        if pub_spki.len() == P256_SPKI_PREFIX.len() + 65
            && pub_spki.starts_with(P256_SPKI_PREFIX)
            && pub_spki[P256_SPKI_PREFIX.len()] == 0x04
        {
            let point = &pub_spki[P256_SPKI_PREFIX.len()..];
            algorithms
                .mapping
                .iter()
                .find(|(scheme, _)| *scheme == SignatureScheme::ECDSA_NISTP256_SHA256)
                .is_some_and(|(_, p256_algs)| {
                    p256_algs
                        .iter()
                        .any(|alg| alg.verify_signature(point, transcript, &sig_bytes).is_ok())
                })
        } else {
            false
        }
    } else if let Ok((_, client_x509)) = parse_x509_certificate(client_der) {
        let cert_key_bytes = client_x509
            .tbs_certificate
            .subject_pki
            .subject_public_key
            .data
            .as_ref();
        algorithms
            .all
            .iter()
            .any(|alg| alg.verify_signature(cert_key_bytes, transcript, &sig_bytes).is_ok())
    } else {
        false
    }
}

/// PiuLink Device Access v1 (Marker `0x01`), wire-compatible with Windows/Android/macOS/Linux clients.
fn handle_device_access_v1(
    stream: TcpStream,
    state: &HostState,
    candidate_tls: &Arc<ServerConfig>,
) -> Result<()> {
    let server_conn =
        ServerConnection::new(Arc::clone(candidate_tls)).context("create Device Access TLS")?;
    let mut tls = rustls::StreamOwned::new(server_conn, stream);

    while tls.conn.is_handshaking() {
        if let Err(err) = tls.conn.complete_io(&mut tls.sock) {
            if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
    }

    let Some(client_der) = tls
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec())
    else {
        return Ok(());
    };
    let client_fp = cert_sha256_hex(&client_der);

    let mut nonce_bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = hex::encode_upper(nonce_bytes);
    write_framed_json(&mut tls, &json!({ "nonce": nonce }))?;

    let mut len_buf = [0u8; 4];
    tls.read_exact(&mut len_buf)?;
    let body_len = u32::from_be_bytes(len_buf) as usize;
    if body_len == 0 || body_len > 4096 {
        return Ok(());
    }
    let mut body = vec![0u8; body_len];
    tls.read_exact(&mut body)?;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DeviceAccessProof {
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        signature: Option<String>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        request_approval: bool,
    }

    let proof: DeviceAccessProof = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(_) => {
            let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
            return Ok(());
        }
    };

    let transcript = format!(
        "piulink-device-access-v1\n{}\n{nonce}\n{client_fp}",
        state.identity.fingerprint
    );
    let verified = verify_device_access_proof(
        proof.signature.as_deref(),
        proof.key.as_deref(),
        transcript.as_bytes(),
        &client_der,
    );
    if !verified {
        let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
        return Ok(());
    }

    let dev_name = proof
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("PiuLink-Client")
        .to_owned();

    let already_paired = state.identity.is_cert_paired(&client_der);
    let peer_key = tls
        .sock
        .peer_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| client_fp.clone());
    let decision = if already_paired {
        "Authorized"
    } else if let Some(pw) = proof.password.as_deref().filter(|s| !s.is_empty()) {
        if state.identity.verify_access_password(&peer_key, pw) {
            state.approval_gate.cancel();
            "Authorized"
        } else {
            "PasswordRejected"
        }
    } else if proof.request_approval {
        match state
            .approval_gate
            .request_approval(&dev_name, &client_fp, state)
        {
            Some(true) => "Authorized",
            _ => "Declined",
        }
    } else {
        "PasswordRequired"
    };

    let _ = tls.sock.set_write_timeout(Some(Duration::from_secs(5)));
    if decision == "Authorized" {
        if !already_paired {
            let _ = state.identity.add_peer_der(&dev_name, &client_der);
        }
        let mut permit_bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut permit_bytes);
        let permit = hex::encode_upper(permit_bytes);
        write_framed_json(
            &mut tls,
            &json!({
                "status": "Authorized",
                "launchPermit": permit,
            }),
        )?;
    } else {
        write_framed_json(&mut tls, &json!({ "status": decision }))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::HostIdentity;
    use crate::rtsp_stream::RtspStreamManager;
    use crate::types::HostConfig;
    use crate::{ApprovalGate, PinGate};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::{Mutex, RwLock};

    fn make_test_state(data_dir: PathBuf) -> HostState {
        let identity = HostIdentity::open_or_create(&data_dir).expect("create test identity");
        let (rtsp_manager, _sockets) = RtspStreamManager::bind(0).expect("bind test rtsp");
        HostState {
            config: HostConfig {
                data_dir,
                device_name: "TestAndroidHost".to_owned(),
                base_port: 48989,
                screen_width: 1080,
                screen_height: 1920,
                refresh_hz: 60,
            },
            identity,
            companion_port: 48011,
            stop: AtomicBool::new(false),
            text_focus: AtomicBool::new(false),
            hevc_supported: AtomicBool::new(true),
            screen: RwLock::new((1080, 1920, 60)),
            events: Mutex::new(VecDeque::new()),
            clipboard: Mutex::new((String::new(), 0)),
            video_frames_sent: AtomicU64::new(0),
            audio_frames_sent: AtomicU64::new(0),
            input_events_received: AtomicU64::new(0),
            last_error: Mutex::new(None),
            pin_gate: PinGate::default(),
            approval_gate: ApprovalGate::default(),
            rtsp_manager,
        }
    }

    #[test]
    fn device_access_v1_rejects_missing_or_empty_signature() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let identity = HostIdentity::open_or_create(tmp.path()).expect("identity");
        let client_der = &identity.cert_der;
        let transcript = b"piulink-device-access-v1\nFP\nNONCE\nCLIENT";

        assert!(
            !verify_device_access_proof(None, None, transcript, client_der),
            "missing signature must be rejected"
        );
        assert!(
            !verify_device_access_proof(Some(""), None, transcript, client_der),
            "empty signature must be rejected"
        );
        assert!(
            !verify_device_access_proof(Some("   \t\n "), None, transcript, client_der),
            "whitespace-only signature must be rejected"
        );
        assert!(
            !verify_device_access_proof(Some("not-valid-base64!!!"), None, transcript, client_der),
            "invalid base64 signature must be rejected"
        );
        assert!(
            !verify_device_access_proof(
                Some(&BASE64_STANDARD.encode(b"forged-signature")),
                None,
                transcript,
                client_der
            ),
            "forged signature must be rejected"
        );
    }

    #[test]
    fn transfer_download_invalid_range_returns_416() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let state = make_test_state(tmp.path().to_path_buf());
        let (_, inbox) = ensure_transfer_roots(&state).expect("transfer roots");
        let sample_path = inbox.join("sample.txt");
        fs::write(&sample_path, b"hello world").expect("write sample");
        let req_body = serde_json::to_vec(&json!({
            "path": clean_display_path(&sample_path),
        }))
        .unwrap();

        for bad_range in ["bytes=999-1000", "bytes=8-3", "bytes=0-1,2-3", "invalid"] {
            let mut headers = HashMap::new();
            headers.insert("range".to_owned(), bad_range.to_owned());
            let mut out = Vec::new();
            handle_transfer_download(&mut out, &state, &headers, &req_body)
                .expect("download handler");
            let resp = String::from_utf8_lossy(&out);
            assert!(
                resp.starts_with("HTTP/1.1 416 Range Not Satisfiable\r\n"),
                "expected 416 for Range '{bad_range}', got: {resp}"
            );
            assert!(
                resp.contains("Content-Range: bytes */11\r\n"),
                "expected Content-Range: bytes */11 for Range '{bad_range}', got: {resp}"
            );
        }

        // Valid range still returns 206 Partial Content with exact slice.
        let mut valid_headers = HashMap::new();
        valid_headers.insert("range".to_owned(), "bytes=0-4".to_owned());
        let mut out_206 = Vec::new();
        handle_transfer_download(&mut out_206, &state, &valid_headers, &req_body)
            .expect("valid range download");
        let resp_206 = String::from_utf8_lossy(&out_206);
        assert!(resp_206.starts_with("HTTP/1.1 206 Partial Content\r\n"));
        assert!(resp_206.ends_with("\r\n\r\nhello"));

        // Omitted range returns 200 OK with full payload.
        let mut out_200 = Vec::new();
        handle_transfer_download(&mut out_200, &state, &HashMap::new(), &req_body)
            .expect("full download");
        let resp_200 = String::from_utf8_lossy(&out_200);
        assert!(resp_200.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(resp_200.ends_with("\r\n\r\nhello world"));
    }

    #[test]
    fn commit_uploaded_temp_file_does_not_overwrite_existing() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let inbox = tmp.path();
        let existing = inbox.join("report.txt");
        fs::write(&existing, b"original").expect("write original");

        let t1 = inbox.join(".piulink-upload-1.tmp");
        fs::write(&t1, b"upload-1").expect("write t1");
        let (name1, path1) =
            commit_uploaded_temp_file(&t1, inbox, "report.txt").expect("commit 1");
        assert_eq!(name1, "report (1).txt");
        assert_eq!(fs::read(&existing).unwrap(), b"original");
        assert_eq!(fs::read(&path1).unwrap(), b"upload-1");
        assert!(!t1.exists());

        let t2 = inbox.join(".piulink-upload-2.tmp");
        fs::write(&t2, b"upload-2").expect("write t2");
        let (name2, path2) =
            commit_uploaded_temp_file(&t2, inbox, "report.txt").expect("commit 2");
        assert_eq!(name2, "report (2).txt");
        assert_eq!(fs::read(&path2).unwrap(), b"upload-2");
        assert!(!t2.exists());
    }
}
