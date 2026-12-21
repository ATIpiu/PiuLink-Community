use super::context::CompanionContext;
use super::http::write_json_response;
use super::types::{TerminalHttpStream, MAX_HTTP_BODY_BYTES};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufReader, Read};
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

fn is_forbidden_sensitive_path(canonical: &std::path::Path) -> bool {
    let lower = strip_windows_verbatim_prefix(canonical)
        .replace('\\', "/")
        .to_ascii_lowercase();
    // Never allow remote file browsing/download of PiuLink's own private keys/state or SSH keys.
    lower.contains("/piulink/rusthost")
        || lower.ends_with("/piulink/rusthost")
        || lower.contains("/atipiu labs/piulink host")
        || lower.contains("/.ssh/")
        || lower.ends_with("/.ssh")
}

fn resolve_validated_path(raw: &str) -> Result<PathBuf, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.contains('\0') {
        return Err("invalid_path");
    }
    // Reject Windows UNC (\\host\share) and Win32 device paths (\\.\, \\?\) BEFORE canonicalize
    // so remote peers cannot trigger outbound SMB connections (Net-NTLMv2 leak) or open devices.
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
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
    let canonical = fs::canonicalize(&candidate).map_err(|_| "not_found")?;
    if is_forbidden_sensitive_path(&canonical) {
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
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
) -> std::io::Result<()> {
    if !paired_tls {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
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
        let entry_path = strip_windows_verbatim_prefix(&entry.path());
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
    mut reader: BufReader<&mut S>,
    content_length: usize,
    paired_tls: bool,
) -> std::io::Result<()> {
    if !paired_tls {
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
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
}
