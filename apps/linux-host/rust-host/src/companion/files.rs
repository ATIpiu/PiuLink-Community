//! Remote file browsing & streaming download routes for Linux Companion.
//!
//! Contract matches `crates/piulink-host-core/src/companion/http_files.rs`:
//! - `GET  /v1/transfer/roots`
//! - `POST /v1/transfer/list`
//! - `POST /v1/transfer/download`

use super::sessions::{ActiveSessionGuard, SessionKind};
use super::transport::CompanionIo;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClipboardFileEntry {
    pub(super) path: String,
    pub(super) name: String,
    pub(super) size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) modified_unix_secs: Option<u64>,
}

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

fn collect_roots_from_home(home: Option<&Path>) -> Vec<RemoteRootEntry> {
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

    if let Some(home) = home {
        push_root("PiuLink 接收目录", home.join("Downloads").join("PiuLink"), "inbox");
        push_root("桌面", home.join("Desktop"), "desktop");
        push_root("下载", home.join("Downloads"), "downloads");
        push_root("文档", home.join("Documents"), "documents");
        push_root("图片", home.join("Pictures"), "pictures");
        push_root("视频", home.join("Videos"), "videos");
    }

    roots
}

fn collect_roots() -> Vec<RemoteRootEntry> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    collect_roots_from_home(home.as_deref())
}

fn contains_path_segment_prefix(normalized: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(rel_idx) = normalized[start..].find(needle) {
        let end = start + rel_idx + needle.len();
        if end == normalized.len() || normalized.as_bytes()[end] == b'/' {
            return true;
        }
        start = start + rel_idx + 1;
    }
    false
}

fn is_sensitive_path(path: &Path) -> bool {
    // Reject any hidden dotfile or dot-directory segment (.ssh, .gnupg, .kube, .env, .git-credentials, etc.).
    if path.components().any(|comp| match comp {
        std::path::Component::Normal(seg) => seg.to_string_lossy().starts_with('.'),
        _ => false,
    }) {
        return true;
    }

    let mut normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }

    const SENSITIVE_SEGMENTS: &[&str] = &[
        "/.ssh",
        "/.gnupg",
        "/.aws",
        "/.kube",
        "/.docker",
        "/.netrc",
        "/.npmrc",
        "/.pypirc",
        "/.git-credentials",
        "/.config",
        "/.local/share/keyrings",
        "/.local/share/piulink",
        "/.config/piulink",
        "/programdata/piulink",
        "/windows/system32/config",
    ];
    if SENSITIVE_SEGMENTS
        .iter()
        .any(|needle| contains_path_segment_prefix(&normalized, needle))
    {
        return true;
    }

    const SENSITIVE_ROOTS: &[&str] = &[
        "/etc/passwd",
        "/etc/shadow",
        "/etc/gshadow",
        "/etc/sudoers",
        "/proc",
        "/sys",
        "/dev",
    ];
    SENSITIVE_ROOTS.iter().any(|root| {
        normalized == *root
            || (normalized.starts_with(root)
                && normalized.as_bytes().get(root.len()) == Some(&b'/'))
    })
}

fn is_path_within_roots(canonical: &Path, allowed_roots: &[PathBuf]) -> bool {
    allowed_roots.iter().any(|root| canonical.starts_with(root))
}

fn resolve_validated_path_with_roots(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid_path");
    }
    let candidate = PathBuf::from(trimmed);
    if !candidate.is_absolute() {
        return Err("invalid_path");
    }
    if is_sensitive_path(&candidate) {
        return Err("access_denied");
    }
    let canonical = fs::canonicalize(&candidate).map_err(|_| "not_found")?;
    if is_sensitive_path(&canonical) {
        return Err("access_denied");
    }
    let canonical_roots: Vec<PathBuf> = allowed_roots
        .iter()
        .filter_map(|r| fs::canonicalize(r).ok())
        .collect();
    if !is_path_within_roots(&canonical, &canonical_roots) {
        return Err("access_denied");
    }
    Ok(canonical)
}

fn resolve_validated_path(raw: &str) -> Result<PathBuf, &'static str> {
    let allowed_roots: Vec<PathBuf> = collect_roots()
        .into_iter()
        .map(|entry| PathBuf::from(entry.path))
        .collect();
    resolve_validated_path_with_roots(raw, &allowed_roots)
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
            let (status, reason) = match code {
                "not_found" => (404, "Not Found"),
                "access_denied" => (403, "Forbidden"),
                _ => (400, "Bad Request"),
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
    let allowed_roots: Vec<PathBuf> = collect_roots()
        .into_iter()
        .filter_map(|entry| fs::canonicalize(entry.path).ok())
        .collect();
    for entry in read_dir.flatten() {
        if entries.len() >= MAX_LIST_ENTRIES {
            truncated = true;
            break;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        if is_sensitive_path(&path) {
            continue;
        }
        let Ok(canon_entry) = fs::canonicalize(&path) else {
            continue;
        };
        if is_sensitive_path(&canon_entry) || !is_path_within_roots(&canon_entry, &allowed_roots) {
            continue;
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
        entries.push(RemoteFileEntry {
            name,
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

pub(super) fn parse_single_byte_range(raw: &str, total_size: u64) -> Option<(u64, u64)> {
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
        let start = total_size.saturating_sub(suffix);
        return Some((start, total_size - 1));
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
    if end < start {
        return None;
    }
    Some((start, end))
}

pub(super) fn authorize_clipboard_files(raw_paths: &[PathBuf]) -> Vec<ClipboardFileEntry> {
    let mut out = Vec::new();
    for raw in raw_paths.iter().take(64) {
        let Some(raw_str) = raw.to_str() else {
            continue;
        };
        let Ok(canonical) = resolve_validated_path(raw_str) else {
            continue;
        };
        let Ok(meta) = fs::metadata(&canonical) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_DOWNLOAD_BYTES {
            continue;
        }
        let Some(name) = canonical.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let modified_unix_secs = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs());
        out.push(ClipboardFileEntry {
            path: canonical.to_string_lossy().to_string(),
            name: name.to_string(),
            size: meta.len(),
            modified_unix_secs,
        });
    }
    out
}

pub(super) fn handle_download<S: CompanionIo>(
    stream: &mut S,
    headers: &HashMap<String, String>,
    body: &[u8],
    owner: Option<&str>,
) -> io::Result<()> {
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
            let (status, reason) = match code {
                "not_found" => (404, "Not Found"),
                "access_denied" => (403, "Forbidden"),
                _ => (400, "Bad Request"),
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
    let range_bounds = headers
        .get("range")
        .and_then(|raw| parse_single_byte_range(raw, file_len));
    let (start_offset, bytes_to_send, header) = if let Some((start, end)) = range_bounds {
        let len = end - start + 1;
        let hdr = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {start}-{end}/{file_len}\r\nContent-Length: {len}\r\nX-File-Name: {encoded_name}\r\nConnection: close\r\n\r\n"
        );
        (start, len, hdr)
    } else {
        let hdr = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nAccept-Ranges: bytes\r\nContent-Length: {file_len}\r\nX-File-Name: {encoded_name}\r\nConnection: close\r\n\r\n"
        );
        (0, file_len, hdr)
    };
    if start_offset > 0 {
        file.seek(SeekFrom::Start(start_offset))?;
    }
    stream.write_all(header.as_bytes())?;

    let _session_guard = ActiveSessionGuard::register(SessionKind::FileTransfer, owner);
    let mut remaining = bytes_to_send;
    let mut chunk = [0u8; 65536];
    while remaining > 0 {
        if _session_guard.is_cancelled() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "file transfer session revoked",
            ));
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "piulink_files_test_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn allows_file_inside_allowed_root() {
        let root = make_temp_dir("allow_inside");
        let file = root.join("hello.txt");
        fs::write(&file, b"ok").expect("write test file");

        let resolved = resolve_validated_path_with_roots(
            &file.to_string_lossy(),
            std::slice::from_ref(&root),
        )
        .expect("file inside allowed root should succeed");
        assert_eq!(resolved, fs::canonicalize(&file).unwrap());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_sibling_prefix_and_outside_paths() {
        let root = make_temp_dir("root");
        let sibling = PathBuf::from(format!("{}2", root.to_string_lossy()));
        let _ = fs::remove_dir_all(&sibling);
        fs::create_dir_all(&sibling).expect("create sibling dir");
        let sibling_file = sibling.join("secret.txt");
        fs::write(&sibling_file, b"nope").expect("write sibling file");

        let res = resolve_validated_path_with_roots(
            &sibling_file.to_string_lossy(),
            std::slice::from_ref(&root),
        );
        assert_eq!(res, Err("access_denied"));

        // Explicit Unix-style sensitive paths must be denied even before canonicalization.
        assert!(is_sensitive_path(Path::new("/etc/shadow")));
        assert!(is_sensitive_path(Path::new("/home/alice/.ssh/id_ed25519")));
        #[cfg(not(windows))]
        {
            assert_eq!(
                resolve_validated_path_with_roots("/etc/shadow", std::slice::from_ref(&root)),
                Err("access_denied")
            );
            assert_eq!(
                resolve_validated_path_with_roots(
                    "/home/alice/.ssh/id_ed25519",
                    std::slice::from_ref(&root)
                ),
                Err("access_denied")
            );
        }

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&sibling);
    }

    #[test]
    fn rejects_ssh_key_even_inside_allowed_home_root() {
        let fake_home = make_temp_dir("fake_home");
        let ssh_dir = fake_home.join(".ssh");
        fs::create_dir_all(&ssh_dir).expect("create .ssh");
        let key_file = ssh_dir.join("id_ed25519");
        fs::write(&key_file, b"private").expect("write key");

        let res = resolve_validated_path_with_roots(
            &key_file.to_string_lossy(),
            std::slice::from_ref(&fake_home),
        );
        assert_eq!(res, Err("access_denied"));

        let _ = fs::remove_dir_all(&fake_home);
    }

    #[test]
    fn rejects_system_file_outside_allowed_roots() {
        let root = make_temp_dir("outside_sys");
        #[cfg(not(windows))]
        {
            assert_eq!(
                resolve_validated_path_with_roots("/etc/passwd", std::slice::from_ref(&root)),
                Err("access_denied")
            );
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collect_roots_excludes_bare_home_and_blocks_credential_paths() {
        let fake_home = make_temp_dir("roots_no_home");
        fs::create_dir_all(fake_home.join("Downloads").join("PiuLink")).unwrap();
        fs::create_dir_all(fake_home.join("Desktop")).unwrap();
        fs::create_dir_all(fake_home.join(".ssh")).unwrap();

        let roots = collect_roots_from_home(Some(&fake_home));
        assert!(roots.iter().all(|r| r.kind != "home"));
        assert!(roots
            .iter()
            .all(|r| PathBuf::from(&r.path) != fake_home));
        assert!(roots.iter().any(|r| r.kind == "downloads"));
        assert!(roots.iter().any(|r| r.kind == "inbox"));

        assert!(is_sensitive_path(Path::new("/home/alice/.kube/config")));
        assert!(is_sensitive_path(Path::new("/home/alice/.netrc")));
        assert!(is_sensitive_path(Path::new("/home/alice/.docker/config.json")));
        assert!(is_sensitive_path(Path::new("/home/alice/Downloads/.env")));

        let _ = fs::remove_dir_all(&fake_home);
    }
}
