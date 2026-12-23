use super::context::CompanionContext;
use super::http::write_json_response;
use super::types::{TerminalHttpStream, MAX_HTTP_BODY_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAX_LIST_ENTRIES: usize = 1000;
const MAX_DOWNLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB
const MAX_UPLOAD_BYTES: u64 = 256 * 1024 * 1024; // 256 MiB
const MAX_UPLOAD_FILENAME_UTF16: usize = 240;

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

fn strip_windows_verbatim_prefix(path: &Path) -> String {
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

fn collect_roots(ctx: &CompanionContext) -> Vec<RemoteRootEntry> {
    let mut roots = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut push_root = |label: &str, path: PathBuf, kind: &str| {
        if !path.is_dir() {
            return;
        }
        let display = strip_windows_verbatim_prefix(&path);
        let key = display.to_ascii_lowercase();
        if seen.insert(key) {
            roots.push(RemoteRootEntry {
                label: label.to_string(),
                path: display,
                kind: kind.to_string(),
            });
        }
    };

    if let Some(ft) = &ctx.file_transfer {
        if let Ok(cfg) = ft.load_or_create() {
            let inbox = PathBuf::from(&cfg.inbox_dir);
            if inbox.is_dir() {
                push_root("PiuLink 接收目录", inbox, "inbox");
            }
        }
    }

    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        push_root("桌面", home.join("Desktop"), "desktop");
        push_root("下载", home.join("Downloads"), "downloads");
        push_root("文档", home.join("Documents"), "documents");
        push_root("图片", home.join("Pictures"), "pictures");
        push_root("视频", home.join("Videos"), "videos");
        push_root("用户目录", home, "home");
    }

    #[cfg(windows)]
    {
        for letter in b'C'..=b'Z' {
            let drive = format!("{}:\\", letter as char);
            let p = PathBuf::from(&drive);
            if p.is_dir() {
                push_root(&format!("本地磁盘 ({}:)", letter as char), p, "drive");
            }
        }
    }

    #[cfg(not(windows))]
    {
        push_root("根目录 (/)", PathBuf::from("/"), "drive");
    }

    roots
}

#[allow(dead_code)]
fn has_windows_ads_colon(raw: &str) -> bool {
    let normalized = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\"))
        .or_else(|| raw.strip_prefix(r"\\.\"))
        .unwrap_or(raw);
    let bytes = normalized.as_bytes();
    let rest = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &normalized[2..]
    } else {
        normalized
    };
    rest.contains(':')
}

fn normalize_path_for_policy(path: &Path) -> String {
    let display = strip_windows_verbatim_prefix(path);
    let mut normalized = display.replace('\\', "/").to_ascii_lowercase();
    while normalized.len() > 1 && normalized.ends_with('/') {
        normalized.pop();
    }
    normalized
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
    let normalized = normalize_path_for_policy(path);

    const SENSITIVE_SEGMENTS: &[&str] = &[
        "/.ssh",
        "/.gnupg",
        "/.aws",
        "/.kube",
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

    let file_name = normalized.rsplit('/').next().unwrap_or("");
    if file_name == ".env" || file_name.starts_with(".env.") {
        return true;
    }
    const SENSITIVE_FILE_NAMES: &[&str] = &[
        "login data",
        "login data-journal",
        "cookies",
        "cookies-journal",
        "host-tls-key.pem",
        "device-access.json",
        "file-transfer.json",
        "authorized_keys",
        "administrators_authorized_keys",
    ];
    if SENSITIVE_FILE_NAMES.contains(&file_name) {
        return true;
    }

    const SENSITIVE_ROOTS: &[&str] = &["/etc/shadow", "/etc/gshadow", "/etc/sudoers", "/proc", "/sys"];
    SENSITIVE_ROOTS.iter().any(|root| {
        normalized == *root
            || (normalized.starts_with(root)
                && normalized.as_bytes().get(root.len()) == Some(&b'/'))
    })
}

pub(super) fn is_permanently_trusted_peer(ctx: &CompanionContext, peer_fp: Option<&str>) -> bool {
    let Some(fingerprint) = peer_fp.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if let Some(auth) = &ctx.authority {
        let mut guard = auth.lock().unwrap_or_else(|e| e.into_inner());
        guard.reload_from_disk();
        if let Some(existing) = guard
            .devices()
            .iter()
            .find(|d| d.fingerprint.eq_ignore_ascii_case(fingerprint))
        {
            return existing.trusted;
        }
    }
    ctx.is_paired_in_state_json(fingerprint)
}

fn resolve_validated_path(raw: &str) -> Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid_path");
    }
    #[cfg(windows)]
    if has_windows_ads_colon(trimmed) {
        return Err("invalid_path");
    }
    let candidate = PathBuf::from(trimmed);
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = candidate.components().next() {
            match prefix.kind() {
                Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
                _ => return Err("invalid_path"),
            }
        }
    }
    if !candidate.is_absolute() {
        return Err("invalid_path");
    }
    if is_sensitive_path(&candidate) {
        return Err("access_denied");
    }
    let canonical = fs::canonicalize(&candidate).map_err(|_| "not_found")?;
    #[cfg(windows)]
    if has_windows_ads_colon(&canonical.to_string_lossy()) {
        return Err("invalid_path");
    }
    if is_sensitive_path(&canonical) {
        return Err("access_denied");
    }
    Ok(canonical)
}

pub(super) fn handle_transfer_roots_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    reader: BufReader<&mut S>,
    paired_tls: bool,
) -> std::io::Result<()> {
    if !paired_tls {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }
    let roots = collect_roots(ctx);
    write_json_response(
        reader.into_inner(),
        200,
        &serde_json::json!({ "roots": roots }),
    )
}

pub(super) fn handle_transfer_list_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
    if !paired_tls {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }
    if !is_permanently_trusted_peer(ctx, peer_fp) {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "permanent_trust_required"}),
        );
    }
    if content_length == 0 || content_length > MAX_HTTP_BODY_BYTES {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_request"}),
        );
    }
    let mut buf = vec![0u8; content_length];
    reader.read_exact(&mut buf)?;
    let Ok(req) = serde_json::from_slice::<PathRequest>(&buf) else {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_request"}),
        );
    };

    let canonical = match resolve_validated_path(&req.path) {
        Ok(p) => p,
        Err(code) => {
            let status = match code {
                "not_found" => 404,
                "access_denied" => 403,
                _ => 400,
            };
            return write_json_response(
                reader.into_inner(),
                status,
                &serde_json::json!({"error": code}),
            );
        }
    };
    if !canonical.is_dir() {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "not_a_directory"}),
        );
    }

    let read_dir = match fs::read_dir(&canonical) {
        Ok(rd) => rd,
        Err(_) => {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "access_denied"}),
            );
        }
    };

    let mut entries = Vec::new();
    let mut truncated = false;
    for entry_res in read_dir {
        let Ok(entry) = entry_res else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if name.is_empty() {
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
        let entry_fs_path = entry.path();
        if is_sensitive_path(&entry_fs_path) {
            continue;
        }
        if let Ok(canon_entry) = fs::canonicalize(&entry_fs_path) {
            if is_sensitive_path(&canon_entry) {
                continue;
            }
        }
        let entry_path = strip_windows_verbatim_prefix(&entry_fs_path);
        entries.push(RemoteFileEntry {
            name,
            path: entry_path,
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
    if entries.len() > MAX_LIST_ENTRIES {
        entries.truncate(MAX_LIST_ENTRIES);
        truncated = true;
    }

    let display_path = strip_windows_verbatim_prefix(&canonical);
    let parent = canonical
        .parent()
        .map(strip_windows_verbatim_prefix)
        .filter(|p| !p.is_empty() && p != &display_path);

    write_json_response(
        reader.into_inner(),
        200,
        &serde_json::json!({
            "path": display_path,
            "parent": parent,
            "entries": entries,
            "truncated": truncated,
        }),
    )
}

pub(super) fn handle_transfer_download_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
    if !paired_tls {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }
    if !is_permanently_trusted_peer(ctx, peer_fp) {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "permanent_trust_required"}),
        );
    }
    if content_length == 0 || content_length > MAX_HTTP_BODY_BYTES {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_request"}),
        );
    }
    let mut buf = vec![0u8; content_length];
    reader.read_exact(&mut buf)?;
    let Ok(req) = serde_json::from_slice::<PathRequest>(&buf) else {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_request"}),
        );
    };

    let canonical = match resolve_validated_path(&req.path) {
        Ok(p) => p,
        Err(code) => {
            let status = match code {
                "not_found" => 404,
                "access_denied" => 403,
                _ => 400,
            };
            return write_json_response(
                reader.into_inner(),
                status,
                &serde_json::json!({"error": code}),
            );
        }
    };
    let meta = match fs::metadata(&canonical) {
        Ok(m) if m.is_file() => m,
        Ok(_) => {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "not_a_file"}),
            );
        }
        Err(_) => {
            return write_json_response(
                reader.into_inner(),
                404,
                &serde_json::json!({"error": "not_found"}),
            );
        }
    };
    let size = meta.len();
    if size > MAX_DOWNLOAD_BYTES {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "file_too_large"}),
        );
    }
    let mut file = match File::open(&canonical) {
        Ok(f) => f,
        Err(_) => {
            return write_json_response(
                reader.into_inner(),
                403,
                &serde_json::json!({"error": "access_denied"}),
            );
        }
    };

    let file_name = canonical
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download.bin");
    let encoded_name = percent_encode_header(file_name);

    let stream = reader.into_inner();
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {size}\r\nX-File-Name: {encoded_name}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(header.as_bytes())?;

    let mut chunk = [0u8; 65536];
    let mut remaining = size;
    while remaining > 0 {
        let to_read = (remaining as usize).min(chunk.len());
        let n = file.read(&mut chunk[..to_read])?;
        if n == 0 {
            break;
        }
        stream.write_all(&chunk[..n])?;
        remaining -= n as u64;
    }
    stream.flush()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_utf8(input: &str) -> Result<String, &'static str> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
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

fn is_reserved_windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(
            upper.as_str(),
            "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        )
}

fn validate_upload_filename(raw: &str) -> Result<String, &'static str> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err("invalid_filename");
    }
    if raw.chars().any(|c| c == '\0' || c.is_control()) {
        return Err("invalid_filename");
    }
    if raw
        .chars()
        .any(|c| matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
        return Err("invalid_filename");
    }
    let trimmed = raw.trim();
    if trimmed == "." || trimmed == ".." || trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err("invalid_filename");
    }
    if trimmed != raw {
        return Err("invalid_filename");
    }
    if is_reserved_windows_device_name(trimmed) {
        return Err("invalid_filename");
    }
    if trimmed.encode_utf16().count() > MAX_UPLOAD_FILENAME_UTF16 {
        return Err("invalid_filename");
    }
    Ok(trimmed.to_string())
}

fn extract_query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn resolve_upload_filename(
    headers: &HashMap<String, String>,
    query: Option<&str>,
) -> Result<String, &'static str> {
    let raw = headers
        .get("x-piulink-filename")
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| query.and_then(|q| extract_query_param(q, "name")))
        .ok_or("missing_filename")?;
    let decoded = percent_decode_utf8(raw)?;
    validate_upload_filename(&decoded)
}

fn resolve_upload_inbox_dir() -> PathBuf {
    let configured = crate::config::HostConfig::default()
        .load_preferences()
        .file_inbox;
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return PathBuf::from(trimmed);
    }
    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        return home.join("Downloads").join("PiuLink");
    }
    std::env::temp_dir().join("PiuLink")
}

#[cfg(windows)]
fn move_upload_no_replace(old: &Path, new: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let old_w = wide(old);
    let new_w = wide(new);
    if unsafe { MoveFileExW(old_w.as_ptr(), new_w.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        let error = std::io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(80 | 183)) {
            return Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, error));
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(not(windows))]
fn move_upload_no_replace(old: &Path, new: &Path) -> std::io::Result<()> {
    fs::hard_link(old, new)?;
    fs::remove_file(old)
}

struct TempUploadGuard {
    path: PathBuf,
    committed: bool,
}

impl Drop for TempUploadGuard {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct UploadSavedFile {
    file_name: String,
    size: u64,
    saved_path: PathBuf,
}

#[derive(Debug)]
enum UploadError {
    PayloadTooLarge,
    Io(std::io::Error),
    CollisionExhausted,
}

fn commit_upload_unique(
    temp_path: &Path,
    inbox_dir: &Path,
    file_name: &str,
) -> Result<(String, PathBuf), UploadError> {
    let candidate = inbox_dir.join(file_name);
    match move_upload_no_replace(temp_path, &candidate) {
        Ok(()) => return Ok((file_name.to_string(), candidate)),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(UploadError::Io(err)),
    }

    let (stem, ext) = match file_name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (file_name, None),
    };
    for idx in 1..=10_000u32 {
        let next_name = match ext {
            Some(e) => format!("{stem} ({idx}).{e}"),
            None => format!("{stem} ({idx})"),
        };
        let next_path = inbox_dir.join(&next_name);
        match move_upload_no_replace(temp_path, &next_path) {
            Ok(()) => return Ok((next_name, next_path)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(UploadError::Io(err)),
        }
    }
    Err(UploadError::CollisionExhausted)
}

fn save_upload_to_dir<R: Read>(
    inbox_dir: &Path,
    file_name: &str,
    reader: &mut R,
    content_length: u64,
    max_bytes: u64,
) -> Result<UploadSavedFile, UploadError> {
    if content_length > max_bytes {
        return Err(UploadError::PayloadTooLarge);
    }
    fs::create_dir_all(inbox_dir).map_err(UploadError::Io)?;

    let temp_name = format!(".piulink-upload-{}.tmp", uuid::Uuid::new_v4());
    let temp_path = inbox_dir.join(temp_name);
    let mut temp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)
        .map_err(UploadError::Io)?;
    let mut guard = TempUploadGuard {
        path: temp_path,
        committed: false,
    };

    let mut remaining = content_length;
    let mut written: u64 = 0;
    let mut chunk = [0u8; 65536];
    while remaining > 0 {
        let to_read = (remaining as usize).min(chunk.len());
        let n = reader.read(&mut chunk[..to_read]).map_err(UploadError::Io)?;
        if n == 0 {
            return Err(UploadError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading upload body",
            )));
        }
        let next_written = written + n as u64;
        if next_written > max_bytes {
            return Err(UploadError::PayloadTooLarge);
        }
        temp_file
            .write_all(&chunk[..n])
            .map_err(UploadError::Io)?;
        written = next_written;
        remaining -= n as u64;
    }
    temp_file.flush().map_err(UploadError::Io)?;
    temp_file.sync_all().map_err(UploadError::Io)?;
    drop(temp_file);

    let (saved_name, saved_path) = commit_upload_unique(&guard.path, inbox_dir, file_name)?;
    guard.committed = true;
    Ok(UploadSavedFile {
        file_name: saved_name,
        size: written,
        saved_path,
    })
}

pub(super) fn handle_transfer_upload_route<S: TerminalHttpStream>(
    ctx: &CompanionContext,
    mut reader: BufReader<&mut S>,
    headers: &HashMap<String, String>,
    query: Option<&str>,
    content_length: u64,
    paired_tls: bool,
    peer_fp: Option<&str>,
) -> std::io::Result<()> {
    if !paired_tls {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }
    if !is_permanently_trusted_peer(ctx, peer_fp) {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "permanent_trust_required"}),
        );
    }

    let file_name = match resolve_upload_filename(headers, query) {
        Ok(name) => name,
        Err(code) => {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": code}),
            );
        }
    };

    if content_length > MAX_UPLOAD_BYTES {
        return write_json_response(
            reader.into_inner(),
            413,
            &serde_json::json!({
                "error": "payload_too_large",
                "maxBytes": MAX_UPLOAD_BYTES,
            }),
        );
    }

    let inbox_dir = resolve_upload_inbox_dir();
    match save_upload_to_dir(
        &inbox_dir,
        &file_name,
        &mut reader,
        content_length,
        MAX_UPLOAD_BYTES,
    ) {
        Ok(saved) => {
            let saved_path = strip_windows_verbatim_prefix(&saved.saved_path);
            write_json_response(
                reader.into_inner(),
                200,
                &serde_json::json!({
                    "ok": true,
                    "fileName": saved.file_name,
                    "size": saved.size,
                    "savedPath": saved_path,
                }),
            )
        }
        Err(UploadError::PayloadTooLarge) => write_json_response(
            reader.into_inner(),
            413,
            &serde_json::json!({
                "error": "payload_too_large",
                "maxBytes": MAX_UPLOAD_BYTES,
            }),
        ),
        Err(UploadError::CollisionExhausted) | Err(UploadError::Io(_)) => write_json_response(
            reader.into_inner(),
            500,
            &serde_json::json!({"error": "upload_write_failed"}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn percent_encode_preserves_ascii_and_encodes_utf8() {
        assert_eq!(percent_encode_header("report_1.pdf"), "report_1.pdf");
        assert_eq!(percent_encode_header("测试.txt"), "%E6%B5%8B%E8%AF%95.txt");
    }

    #[test]
    fn resolve_rejects_relative_and_nul_paths() {
        assert!(resolve_validated_path("").is_err());
        assert!(resolve_validated_path("relative/file.txt").is_err());
        assert!(resolve_validated_path("C:\\bad\0path").is_err());
    }

    #[test]
    fn list_and_download_work_on_temp_dir() {
        let dir = std::env::temp_dir().join(format!("piulink-http-files-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        let file_path = dir.join("hello.txt");
        fs::write(&file_path, b"hello piulink download").unwrap();

        let canon = resolve_validated_path(dir.to_str().unwrap()).unwrap();
        assert!(canon.is_dir());

        let file_canon = resolve_validated_path(file_path.to_str().unwrap()).unwrap();
        assert!(file_canon.is_file());

        let _ = fs::remove_dir_all(&dir);
        let _ = Cursor::new(Vec::<u8>::new());
    }

    #[test]
    fn sensitive_path_blacklist_enforces_boundaries() {
        // Blocked sensitive paths (both exact directory and nested files, Unix & Windows separators)
        for blocked in [
            "/home/alice/.ssh",
            "/home/alice/.ssh/id_ed25519",
            "/home/alice/.gnupg",
            "/home/alice/.gnupg/private-keys-v1.d/key",
            "/home/alice/.aws",
            "/home/alice/.aws/credentials",
            "/home/alice/.kube",
            "/home/alice/.kube/config",
            "/home/alice/project/.env",
            "/home/alice/project/.env.local",
            "/home/alice/AppData/Local/Google/Chrome/User Data/Default/Login Data",
            "/home/alice/AppData/Local/Google/Chrome/User Data/Default/Network/Cookies",
            "/home/alice/host-tls-key.pem",
            "/home/alice/device-access.json",
            "/home/alice/file-transfer.json",
            "/home/alice/authorized_keys",
            "/home/alice/.config/piulink",
            "/home/alice/.config/piulink/host-key.pem",
            r"C:\Users\Alice\.gnupg\pubring.kbx",
            r"C:\Users\Alice\.aws\config",
            r"C:\Users\Alice\.config\piulink\state.json",
            r"C:\ProgramData\PiuLink\host-key.pem",
            "/etc/shadow",
        ] {
            assert!(
                is_sensitive_path(Path::new(blocked)),
                "expected sensitive path to be blocked: {blocked}"
            );
        }

        // Allowed sibling paths that share a prefix but not a path boundary
        for allowed in [
            "/home/alice/.gnupg-backup/notes.txt",
            "/home/alice/.aws2/readme.txt",
            "/home/alice/.config/piulink-export/report.txt",
            r"C:\Users\Alice\Documents\piulink.txt",
        ] {
            assert!(
                !is_sensitive_path(Path::new(allowed)),
                "expected non-sensitive sibling path to be allowed: {allowed}"
            );
        }
    }

    #[test]
    fn windows_ads_colon_check_rejects_streams_and_allows_drive_prefix() {
        assert!(!has_windows_ads_colon(r"C:\Users\Alice\hello.txt"));
        assert!(!has_windows_ads_colon(r"c:/Users/Alice/hello.txt"));
        assert!(!has_windows_ads_colon(r"\\?\C:\Users\Alice\hello.txt"));
        assert!(!has_windows_ads_colon(r"\\server\share\hello.txt"));

        assert!(has_windows_ads_colon(r"C:\Users\Alice\hello.txt::$DATA"));
        assert!(has_windows_ads_colon(r"C:\Users\Alice\hello.txt:Zone.Identifier"));
        assert!(has_windows_ads_colon(r"C:\Users\Alice\.aws\credentials::$DATA"));
        assert!(has_windows_ads_colon(r"\\?\C:\Users\Alice\hello.txt:stream"));
        assert!(has_windows_ads_colon(r"\\server\share\hello.txt:ads"));
        assert!(has_windows_ads_colon(r"C::\invalid"));

        #[cfg(windows)]
        {
            assert_eq!(
                resolve_validated_path(r"C:\Windows\win.ini::$DATA"),
                Err("invalid_path")
            );
            assert_eq!(
                resolve_validated_path(r"C:\Users\Alice\.gnupg\secring.gpg"),
                Err("access_denied")
            );
            assert_eq!(
                resolve_validated_path(r"C:\Users\Alice\.aws\credentials"),
                Err("access_denied")
            );
            assert_eq!(
                resolve_validated_path(r"C:\Users\Alice\.config\piulink\host.json"),
                Err("access_denied")
            );
        }
    }

    #[test]
    fn upload_filename_validation_and_percent_decode() {
        assert_eq!(percent_decode_utf8("hello%20world.txt").unwrap(), "hello world.txt");
        assert_eq!(
            percent_decode_utf8("%E6%B5%8B%E8%AF%95.txt").unwrap(),
            "测试.txt"
        );
        assert!(percent_decode_utf8("%ZZ").is_err());
        assert!(percent_decode_utf8("%E6%B5").is_err());

        assert_eq!(validate_upload_filename("report_1.pdf").unwrap(), "report_1.pdf");
        assert_eq!(validate_upload_filename("测试文件.txt").unwrap(), "测试文件.txt");

        for bad in [
            "",
            "   ",
            ".",
            "..",
            "../secret.txt",
            "sub/file.txt",
            r"sub\file.txt",
            r"..\secret.txt",
            "file\0.txt",
            "file\n.txt",
            "file:ads.txt",
            "file.txt.",
            "file.txt ",
            "CON",
            "con.txt",
            "PRN",
            "AUX.log",
            "NUL",
            "COM1",
            "com9.bin",
            "LPT1",
            "lpt9.dat",
        ] {
            assert!(
                validate_upload_filename(bad).is_err(),
                "expected invalid upload filename to be rejected: {bad:?}"
            );
        }

        let mut headers = HashMap::new();
        headers.insert(
            "x-piulink-filename".to_string(),
            "%E6%96%87%E4%BB%B6.bin".to_string(),
        );
        assert_eq!(
            resolve_upload_filename(&headers, Some("name=fallback.txt")).unwrap(),
            "文件.bin"
        );
        headers.clear();
        assert_eq!(
            resolve_upload_filename(&headers, Some("foo=1&name=hello%202.txt")).unwrap(),
            "hello 2.txt"
        );
        assert_eq!(
            resolve_upload_filename(&headers, Some("name=..%2Fevil.txt")),
            Err("invalid_filename")
        );
        assert_eq!(
            resolve_upload_filename(&headers, None),
            Err("missing_filename")
        );
    }

    #[test]
    fn upload_save_round_trip_collision_and_size_guard() {
        let dir = std::env::temp_dir().join(format!("piulink-http-upload-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        let data1 = b"first payload";
        let saved1 = save_upload_to_dir(&dir, "note.txt", &mut Cursor::new(data1), data1.len() as u64, 1024).unwrap();
        assert_eq!(saved1.file_name, "note.txt");
        assert_eq!(saved1.size, data1.len() as u64);
        assert_eq!(fs::read(&saved1.saved_path).unwrap(), data1);

        let data2 = b"second payload!";
        let saved2 = save_upload_to_dir(&dir, "note.txt", &mut Cursor::new(data2), data2.len() as u64, 1024).unwrap();
        assert_eq!(saved2.file_name, "note (1).txt");
        assert_eq!(saved2.size, data2.len() as u64);
        assert_eq!(fs::read(&saved2.saved_path).unwrap(), data2);

        let data3 = b"third";
        let saved3 = save_upload_to_dir(&dir, "note.txt", &mut Cursor::new(data3), data3.len() as u64, 1024).unwrap();
        assert_eq!(saved3.file_name, "note (2).txt");
        assert_eq!(fs::read(&saved3.saved_path).unwrap(), data3);

        let oversize = save_upload_to_dir(&dir, "big.bin", &mut Cursor::new(b"abcdef"), 6, 4);
        assert!(matches!(oversize, Err(UploadError::PayloadTooLarge)));

        // No stray temp files should remain.
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(!names.iter().any(|n| n.ends_with(".tmp")));

        let _ = fs::remove_dir_all(&dir);
    }
}
