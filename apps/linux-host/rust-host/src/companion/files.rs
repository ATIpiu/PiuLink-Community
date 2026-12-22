//! Remote file browsing & streaming download routes for Linux Companion.
//!
//! Contract matches `crates/piulink-host-core/src/companion/http_files.rs`:
//! - `GET  /v1/transfer/roots`
//! - `POST /v1/transfer/list`
//! - `POST /v1/transfer/download`

use super::transport::CompanionIo;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_LIST_ENTRIES: usize = 1000;
const MAX_DOWNLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteRootEntry {
    label: String,
    path: String,
    kind: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoteFileEntry {
    name: String,
    path: String,
    is_dir: bool,
    size: u64,
    modified_ms: u64,
}

#[derive(Debug, Deserialize)]
struct PathRequest {
    path: String,
}

fn percent_encode_header(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.as_bytes() {
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn collect_roots() -> Vec<RemoteRootEntry> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();

    let mut push_root = |label: &str, path: PathBuf, kind: &str| {
        if !path.is_dir() {
            return;
        }
        let display = path.to_string_lossy().to_string();
        if seen.insert(display.clone()) {
            roots.push(RemoteRootEntry {
                label: label.to_string(),
                path: display,
                kind: kind.to_string(),
            });
        }
    };

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        push_root("PiuLink 接收目录", home.join("Downloads").join("PiuLink"), "inbox");
        push_root("桌面", home.join("Desktop"), "desktop");
        push_root("下载", home.join("Downloads"), "downloads");
        push_root("文档", home.join("Documents"), "documents");
        push_root("图片", home.join("Pictures"), "pictures");
        push_root("视频", home.join("Videos"), "videos");
        push_root("用户目录", home, "home");
    }

    #[cfg(not(windows))]
    {
        push_root("根目录 (/)", PathBuf::from("/"), "drive");
    }

    roots
}

fn resolve_validated_path(raw: &str) -> Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid_path");
    }
    let candidate = PathBuf::from(trimmed);
    if !candidate.is_absolute() {
        return Err("invalid_path");
    }
    fs::canonicalize(&candidate).map_err(|_| "not_found")
}

pub(super) fn write_json<S: CompanionIo>(
    stream: &mut S,
    status: u16,
    reason: &str,
    body: &serde_json::Value,
) -> io::Result<()> {
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&payload)?;
    stream.flush()
}

pub(super) fn handle_roots<S: CompanionIo>(stream: &mut S) -> io::Result<()> {
    let roots = collect_roots();
    write_json(stream, 200, "OK", &serde_json::json!({ "roots": roots }))
}

pub(super) fn handle_list<S: CompanionIo>(stream: &mut S, body: &[u8]) -> io::Result<()> {
    let Ok(req) = serde_json::from_slice::<PathRequest>(body) else {
        return write_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "invalid_request" }),
        );
    };
    let canonical = match resolve_validated_path(&req.path) {
        Ok(p) => p,
        Err(code) => {
            let (status, reason) = if code == "not_found" {
                (404, "Not Found")
            } else {
                (400, "Bad Request")
            };
            return write_json(stream, status, reason, &serde_json::json!({ "error": code }));
        }
    };
    if !canonical.is_dir() {
        return write_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "not_a_directory" }),
        );
    }
    let read_dir = match fs::read_dir(&canonical) {
        Ok(rd) => rd,
        Err(_) => {
            return write_json(
                stream,
                403,
                "Forbidden",
                &serde_json::json!({ "error": "access_denied" }),
            );
        }
    };

    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in read_dir.flatten() {
        if entries.len() >= MAX_LIST_ENTRIES {
            truncated = true;
            break;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let path = entry.path();
        entries.push(RemoteFileEntry {
            name: entry.file_name().to_string_lossy().to_string(),
            path: path.to_string_lossy().to_string(),
            is_dir,
            size,
            modified_ms,
        });
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    let parent = canonical
        .parent()
        .map(Path::to_string_lossy)
        .map(|s| s.to_string());
    write_json(
        stream,
        200,
        "OK",
        &serde_json::json!({
            "path": canonical.to_string_lossy().to_string(),
            "parent": parent,
            "entries": entries,
            "truncated": truncated,
        }),
    )
}

pub(super) fn handle_download<S: CompanionIo>(stream: &mut S, body: &[u8]) -> io::Result<()> {
    let Ok(req) = serde_json::from_slice::<PathRequest>(body) else {
        return write_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "invalid_request" }),
        );
    };
    let canonical = match resolve_validated_path(&req.path) {
        Ok(p) => p,
        Err(code) => {
            let (status, reason) = if code == "not_found" {
                (404, "Not Found")
            } else {
                (400, "Bad Request")
            };
            return write_json(stream, status, reason, &serde_json::json!({ "error": code }));
        }
    };
    if !canonical.is_file() {
        return write_json(
            stream,
            400,
            "Bad Request",
            &serde_json::json!({ "error": "not_a_file" }),
        );
    }
    let mut file = match File::open(&canonical) {
        Ok(f) => f,
        Err(_) => {
            return write_json(
                stream,
                403,
                "Forbidden",
                &serde_json::json!({ "error": "access_denied" }),
            );
        }
    };
    let file_len = match file.metadata() {
        Ok(m) => m.len(),
        Err(_) => {
            return write_json(
                stream,
                500,
                "Internal Server Error",
                &serde_json::json!({ "error": "stat_failed" }),
            );
        }
    };
    if file_len > MAX_DOWNLOAD_BYTES {
        return write_json(
            stream,
            413,
            "Payload Too Large",
            &serde_json::json!({ "error": "file_too_large" }),
        );
    }

    let file_name = canonical
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "download.bin".to_string());
    let encoded_name = percent_encode_header(&file_name);
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {file_len}\r\nX-File-Name: {encoded_name}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(header.as_bytes())?;

    let mut remaining = file_len;
    let mut chunk = [0u8; 65536];
    while remaining > 0 {
        let to_read = remaining.min(chunk.len() as u64) as usize;
        match file.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => {
                stream.write_all(&chunk[..n])?;
                remaining -= n as u64;
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    stream.flush()
}
