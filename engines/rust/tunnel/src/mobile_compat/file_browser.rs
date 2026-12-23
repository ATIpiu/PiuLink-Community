use super::{connect_tcp, pinned_http_call, pinned_tls_config};
use rustls::{pki_types::ServerName, ClientConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_HEADER_BYTES: usize = 8192;
const MAX_DOWNLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
static PART_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_part_path(dest_path: &Path) -> PathBuf {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = PART_COUNTER.fetch_add(1, Ordering::Relaxed);
    let ext = dest_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("dl");
    dest_path.with_extension(format!("{ext}.part.{pid}-{nanos}-{seq}"))
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileRoot {
    pub label: String,
    pub path: String,
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteFileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDirListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<RemoteFileEntry>,
    #[serde(default)]
    pub truncated: bool,
}

fn format_host_header(host: &str, port: u16) -> String {
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if bare.contains(':') {
        let ip_only = bare.split('%').next().unwrap_or(bare);
        format!("[{ip_only}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

fn validate_host_and_port(host: &str, companion_port: u16) -> Result<(), String> {
    if host.is_empty()
        || !host.is_ascii()
        || host.bytes().any(|b| b.is_ascii_control() || b == b' ')
        || companion_port == 0
    {
        return Err("invalid Host route".into());
    }
    Ok(())
}

fn extract_error_code(body: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct ErrBody {
        error: Option<String>,
    }
    serde_json::from_slice::<ErrBody>(body)
        .ok()
        .and_then(|v| v.error)
        .filter(|s| !s.trim().is_empty())
}

pub fn list_remote_roots(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
) -> Result<Vec<RemoteFileRoot>, String> {
    validate_host_and_port(host, companion_port)?;
    let (status, body) = pinned_http_call(
        host,
        companion_port,
        pin,
        cert,
        key,
        "/v1/transfer/roots",
        "application/json",
        None,
        Duration::from_secs(8),
        128 * 1024,
    )?;
    if status != 200 {
        if let Some(code) = extract_error_code(&body) {
            return Err(format!("Host file roots rejected ({status}: {code})"));
        }
        return Err(format!("Host file roots request rejected ({status})"));
    }
    #[derive(Deserialize)]
    struct RootsReply {
        roots: Vec<RemoteFileRoot>,
    }
    let parsed: RootsReply = serde_json::from_slice(&body)
        .map_err(|_| "invalid Host file roots response".to_string())?;
    Ok(parsed.roots)
}

pub fn list_remote_dir(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    remote_path: &str,
) -> Result<RemoteDirListing, String> {
    validate_host_and_port(host, companion_port)?;
    let trimmed = remote_path.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid remote directory path".into());
    }
    let payload = serde_json::to_vec(&serde_json::json!({ "path": trimmed }))
        .map_err(|e| e.to_string())?;
    let (status, body) = pinned_http_call(
        host,
        companion_port,
        pin,
        cert,
        key,
        "/v1/transfer/list",
        "application/json",
        Some(&payload),
        Duration::from_secs(12),
        2 * 1024 * 1024,
    )?;
    if status != 200 {
        if let Some(code) = extract_error_code(&body) {
            return Err(format!("Host directory listing rejected ({status}: {code})"));
        }
        return Err(format!("Host directory listing rejected ({status})"));
    }
    serde_json::from_slice::<RemoteDirListing>(&body)
        .map_err(|_| "invalid Host directory listing response".to_string())
}

#[allow(clippy::too_many_arguments)]
pub fn download_remote_file(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    remote_path: &str,
    dest_path: &Path,
    active: impl Fn() -> bool,
    mut progress: impl FnMut(u64, u64),
) -> Result<u64, String> {
    if !active() {
        return Err("File download cancelled.".into());
    }
    validate_host_and_port(host, companion_port)?;
    let trimmed = remote_path.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid remote file path".into());
    }
    if dest_path.as_os_str().is_empty() {
        return Err("invalid destination path".into());
    }

    let (config, _) = pinned_tls_config(pin, cert, key)?;
    let sock = connect_tcp(host, companion_port, Duration::from_secs(8))?;
    sock.set_read_timeout(Some(Duration::from_millis(500)))
        .and_then(|()| sock.set_write_timeout(Some(Duration::from_secs(15))))
        .map_err(|e| e.to_string())?;
    let conn = ClientConnection::new(config, ServerName::try_from("piulink").unwrap())
        .map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(conn, sock);

    let payload = serde_json::to_vec(&serde_json::json!({ "path": trimmed }))
        .map_err(|e| e.to_string())?;
    let host_hdr = format_host_header(host, companion_port);
    let req_head = format!(
        "POST /v1/transfer/download HTTP/1.1\r\nHost: {host_hdr}\r\nAccept: application/octet-stream\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    tls.write_all(req_head.as_bytes()).map_err(|e| e.to_string())?;
    tls.write_all(&payload).map_err(|e| e.to_string())?;
    tls.flush().map_err(|e| e.to_string())?;

    let mut head_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 4096];
    let header_end;
    let header_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if !active() {
            return Err("File download cancelled.".into());
        }
        if Instant::now() >= header_deadline {
            return Err("Timed out waiting for Host file download response.".into());
        }
        match tls.read(&mut tmp) {
            Ok(0) => return Err("Host closed the connection before sending file headers.".into()),
            Ok(n) => {
                head_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = head_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
                if head_buf.len() > MAX_HEADER_BYTES {
                    return Err("Host returned oversized HTTP headers.".into());
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e.to_string()),
        }
    }

    let (status, content_length) = {
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut response = httparse::Response::new(&mut headers);
        let parsed = response
            .parse(&head_buf[..header_end])
            .map_err(|_| "invalid Host download response".to_string())?;
        if !matches!(parsed, httparse::Status::Complete(_)) {
            return Err("invalid Host download response".into());
        }
        let status = response
            .code
            .ok_or_else(|| "invalid Host download response".to_string())?;
        let mut content_length = None;
        for header in response.headers {
            if header.name.eq_ignore_ascii_case("Content-Length") {
                let len = std::str::from_utf8(header.value)
                    .ok()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .ok_or_else(|| "invalid Content-Length header".to_string())?;
                content_length = Some(len);
            } else if header.name.eq_ignore_ascii_case("Transfer-Encoding") {
                return Err("unsupported Transfer-Encoding in download response".into());
            }
        }
        (status, content_length)
    };

    let leftover = &head_buf[header_end..];
    if status != 200 {
        let mut err_body = leftover.to_vec();
        while err_body.len() < 4096 {
            match tls.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => {
                    let take = (4096 - err_body.len()).min(n);
                    err_body.extend_from_slice(&tmp[..take]);
                }
                Err(_) => break,
            }
        }
        if let Some(code) = extract_error_code(&err_body) {
            return Err(format!("Host file download rejected ({status}: {code})"));
        }
        return Err(format!("Host file download rejected ({status})"));
    }

    let expected_len = content_length.ok_or_else(|| "missing Content-Length in download response".to_string())?;
    if expected_len > MAX_DOWNLOAD_BYTES {
        return Err("Remote file exceeds 4 GiB download limit.".into());
    }

    if let Some(parent) = dest_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| format!("Could not create download directory: {e}"))?;
        }
    }

    let part_path = unique_part_path(dest_path);
    let mut out = File::create(&part_path)
        .map_err(|e| format!("Could not create local download file: {e}"))?;

    let write_result = (|| -> Result<u64, String> {
        let mut received: u64 = 0;
        let mut last_report = Instant::now();
        progress(0, expected_len);

        if !leftover.is_empty() {
            let to_write = (expected_len - received).min(leftover.len() as u64) as usize;
            out.write_all(&leftover[..to_write])
                .map_err(|e| format!("Failed writing downloaded file: {e}"))?;
            received += to_write as u64;
        }

        let mut chunk = [0u8; 65536];
        let mut last_io = Instant::now();
        while received < expected_len {
            if !active() {
                return Err("File download cancelled.".into());
            }
            if last_io.elapsed() >= Duration::from_secs(120) {
                return Err("Timed out while receiving file data.".into());
            }
            let remaining = (expected_len - received).min(chunk.len() as u64) as usize;
            match tls.read(&mut chunk[..remaining]) {
                Ok(0) => {
                    return Err("Host closed connection before the file finished downloading.".into());
                }
                Ok(n) => {
                    last_io = Instant::now();
                    out.write_all(&chunk[..n])
                        .map_err(|e| format!("Failed writing downloaded file: {e}"))?;
                    received += n as u64;
                    if received < expected_len && last_report.elapsed() >= PROGRESS_INTERVAL {
                        progress(received, expected_len);
                        last_report = Instant::now();
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && received == expected_len => {
                    break;
                }
                Err(e) => return Err(format!("Download interrupted: {e}")),
            }
        }
        out.flush()
            .map_err(|e| format!("Failed flushing downloaded file: {e}"))?;
        Ok(received)
    })();

    drop(out);
    match write_result {
        Ok(received) => {
            fs::rename(&part_path, dest_path)
                .map_err(|e| {
                    let _ = fs::remove_file(&part_path);
                    format!("Could not finalize downloaded file: {e}")
                })?;
            progress(received, expected_len);
            Ok(received)
        }
        Err(err) => {
            let _ = fs::remove_file(&part_path);
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_part_path_avoids_collisions_in_same_dir() {
        let dest = Path::new("downloads/archive.tar.gz");
        let first = unique_part_path(dest);
        let second = unique_part_path(dest);

        assert_ne!(first, second);
        assert_eq!(first.parent(), dest.parent());
        assert_eq!(second.parent(), dest.parent());
        assert!(first.to_string_lossy().contains(".part."));
        assert!(second.to_string_lossy().contains(".part."));
    }
}
