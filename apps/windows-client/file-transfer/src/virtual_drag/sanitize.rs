use std::sync::{
    atomic::{AtomicU32, AtomicUsize, Ordering},
    Mutex,
};

use super::{VirtualFileDescriptor, VirtualFileError};

/// Maximum UTF-16 code units allowed in Win32 `FILEDESCRIPTORW::cFileName` (260 minus NUL).
pub const MAX_VIRTUAL_FILE_NAME_UTF16_UNITS: usize = 259;

/// Standard MIME marker identifying a directory descriptor (including empty directories).
pub const DIRECTORY_MIME_MARKER: &str = "inode/directory";

/// Private Windows clipboard format name used to detect and suppress self-loopback.
pub const WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT: &str = "PiuLinkVirtualClipboardOrigin";

/// 8-byte magic payload stored inside the `PiuLinkVirtualClipboardOrigin` HGLOBAL medium.
pub const ORIGIN_MARKER_MAGIC: &[u8; 8] = b"PIULVCLP";

const OWN_SEQ_RING_LEN: usize = 16;
static VIRTUAL_CLIP_WRITING_DEPTH: AtomicU32 = AtomicU32::new(0);
static OWN_VIRTUAL_CLIP_SEQS: Mutex<[u64; OWN_SEQ_RING_LEN]> = Mutex::new([0; OWN_SEQ_RING_LEN]);
static OWN_VIRTUAL_CLIP_SEQ_CURSOR: AtomicUsize = AtomicUsize::new(0);

/// RAII guard marking an active virtual clipboard write/clear window so polling loops skip it.
pub struct VirtualClipboardWriteGuard {
    _priv: (),
}

impl VirtualClipboardWriteGuard {
    pub fn enter() -> Self {
        VIRTUAL_CLIP_WRITING_DEPTH.fetch_add(1, Ordering::SeqCst);
        Self { _priv: () }
    }
}

impl Drop for VirtualClipboardWriteGuard {
    fn drop(&mut self) {
        VIRTUAL_CLIP_WRITING_DEPTH.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Returns true while this process is actively mounting or clearing a virtual clipboard payload.
pub fn is_placing_virtual_clipboard() -> bool {
    VIRTUAL_CLIP_WRITING_DEPTH.load(Ordering::SeqCst) > 0
}

/// Records a clipboard sequence number (`GetClipboardSequenceNumber` / `changeCount`) produced by us.
pub fn record_virtual_clipboard_sequence(seq: u64) {
    if seq == 0 {
        return;
    }
    let idx = OWN_VIRTUAL_CLIP_SEQ_CURSOR.fetch_add(1, Ordering::Relaxed) % OWN_SEQ_RING_LEN;
    if let Ok(mut ring) = OWN_VIRTUAL_CLIP_SEQS.lock() {
        ring[idx] = seq;
    }
}

/// Checks whether a clipboard sequence number was produced by our own virtual clipboard mount/clear.
pub fn is_own_virtual_clipboard_sequence(seq: u64) -> bool {
    if seq == 0 {
        return false;
    }
    OWN_VIRTUAL_CLIP_SEQS
        .lock()
        .map(|ring| ring.contains(&seq))
        .unwrap_or(false)
}

/// Returns true if `name` matches `PiuLinkVirtualClipboardOrigin` (case-insensitive).
pub fn is_virtual_clipboard_origin_format(name: &str) -> bool {
    name.trim()
        .eq_ignore_ascii_case(WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT)
}

/// Returns the 8-byte origin marker magic payload.
pub fn build_origin_marker_bytes() -> [u8; 8] {
    *ORIGIN_MARKER_MAGIC
}

/// Checks whether a raw path string starts with an absolute prefix (Unix root, UNC, or Windows drive).
fn has_absolute_or_drive_prefix(raw: &str) -> bool {
    if raw.starts_with('/') || raw.starts_with('\\') {
        return true;
    }
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Sanitizes a single-level virtual file name, blocking NUL, `/`, `\`, `.`, `..`, and drive prefixes.
/// Matches `crate::safe_name` illegal-character and Windows reserved-device-name rules while
/// preserving the file extension within Win32's 259 UTF-16 code-unit limit.
pub fn sanitize_virtual_file_name(raw: &str) -> Result<String, VirtualFileError> {
    if raw.contains('\0') || raw.contains('/') || raw.contains('\\') {
        return Err(VirtualFileError::InvalidFileName {
            raw: raw.to_string(),
            reason: "file name must not contain NUL or path separators".to_string(),
        });
    }
    if has_absolute_or_drive_prefix(raw) {
        return Err(VirtualFileError::InvalidFileName {
            raw: raw.to_string(),
            reason: "file name must not contain a drive prefix".to_string(),
        });
    }
    sanitize_single_segment(raw, raw, MAX_VIRTUAL_FILE_NAME_UTF16_UNITS)
}

/// Validates and sanitizes a multi-segment relative descriptor path (e.g. `project/src/main.rs`),
/// joining clean segments with `sep`. Blocks empty paths, absolute paths, drive prefixes,
/// leading/trailing separators, empty segments, `.` and `..`, and paths exceeding 259 UTF-16 units.
pub fn sanitize_virtual_relative_path(raw: &str, sep: char) -> Result<String, VirtualFileError> {
    if raw.is_empty()
        || raw.contains('\0')
        || has_absolute_or_drive_prefix(raw)
        || raw.ends_with('/')
        || raw.ends_with('\\')
    {
        return Err(VirtualFileError::InvalidFileName {
            raw: raw.to_string(),
            reason: "relative path must not be empty, absolute, contain NUL, or end with separator"
                .to_string(),
        });
    }

    let raw_segments: Vec<&str> = raw.split(['/', '\\']).collect();
    if let Some(first) = raw_segments.first() {
        if first.contains(':') && raw_segments.len() > 1 {
            return Err(VirtualFileError::InvalidFileName {
                raw: raw.to_string(),
                reason: "relative path must not contain a Windows drive prefix".to_string(),
            });
        }
    }

    let mut clean_segments = Vec::with_capacity(raw_segments.len());
    for seg in raw_segments {
        let trimmed = seg.trim();
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            return Err(VirtualFileError::InvalidFileName {
                raw: raw.to_string(),
                reason: "relative path must not contain empty, '.' or '..' segments".to_string(),
            });
        }
        clean_segments.push(sanitize_single_segment(
            seg,
            raw,
            MAX_VIRTUAL_FILE_NAME_UTF16_UNITS,
        )?);
    }

    let mut sep_buf = [0u8; 4];
    let joined = clean_segments.join(sep.encode_utf8(&mut sep_buf));
    if joined.encode_utf16().count() > MAX_VIRTUAL_FILE_NAME_UTF16_UNITS {
        return Err(VirtualFileError::InvalidFileName {
            raw: raw.to_string(),
            reason: "relative path exceeds Win32 FILEDESCRIPTORW 259 UTF-16 code-unit limit"
                .to_string(),
        });
    }
    Ok(joined)
}

/// Validates and sanitizes a non-empty batch of virtual file/directory descriptors.
pub fn validate_virtual_file_descriptors(
    descriptors: &[VirtualFileDescriptor],
) -> Result<Vec<VirtualFileDescriptor>, VirtualFileError> {
    if descriptors.is_empty() {
        return Err(VirtualFileError::InvalidFileName {
            raw: String::new(),
            reason: "virtual file descriptor list must not be empty".to_string(),
        });
    }

    descriptors
        .iter()
        .map(|desc| {
            let clean_name = if desc.name.contains('/') || desc.name.contains('\\') {
                sanitize_virtual_relative_path(&desc.name, '\\')?
            } else {
                sanitize_virtual_file_name(&desc.name)?
            };
            Ok(VirtualFileDescriptor {
                name: clean_name,
                size: if desc.is_directory() { 0 } else { desc.size },
                modified_unix_secs: desc.modified_unix_secs,
                mime_type: desc.mime_type.clone(),
            })
        })
        .collect()
}

fn sanitize_single_segment(
    segment: &str,
    full_raw: &str,
    max_units: usize,
) -> Result<String, VirtualFileError> {
    let trimmed = segment.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err(VirtualFileError::InvalidFileName {
            raw: full_raw.to_string(),
            reason: "name segment must not be empty, '.' or '..'".to_string(),
        });
    }

    // Match `crate::safe_name` illegal character replacement (control chars + <>:"/\|?*).
    let replaced: String = trimmed
        .chars()
        .map(|ch| {
            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();

    let stripped = replaced.trim().trim_end_matches(['.', ' ']);
    if stripped.is_empty() || stripped == "." || stripped == ".." {
        return Err(VirtualFileError::InvalidFileName {
            raw: full_raw.to_string(),
            reason: "sanitized file name is empty or dots-only".to_string(),
        });
    }

    let neutralized = if is_windows_reserved_device_name(stripped) {
        format!("_{stripped}")
    } else {
        stripped.to_string()
    };

    let truncated = truncate_utf16_preserving_extension(&neutralized, max_units);
    let candidate = truncated.trim_end_matches(['.', ' ']).to_string();
    if candidate.is_empty() || candidate == "." || candidate == ".." {
        return Err(VirtualFileError::InvalidFileName {
            raw: full_raw.to_string(),
            reason: "truncated file name is empty or invalid".to_string(),
        });
    }
    Ok(candidate)
}

/// Matches `crate::safe_name` Windows reserved device name checks (including superscript COM/LPT).
fn is_windows_reserved_device_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let suffix = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || matches!(
        suffix,
        Some("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    )
}

fn truncate_utf16_preserving_extension(name: &str, max_units: usize) -> String {
    if name.encode_utf16().count() <= max_units {
        return name.to_string();
    }
    if let Some(dot_idx) = name.rfind('.') {
        if dot_idx > 0 && dot_idx < name.len() - 1 {
            let ext = &name[dot_idx..];
            let ext_units = ext.encode_utf16().count();
            if ext_units < max_units {
                let stem = truncate_utf16_prefix(&name[..dot_idx], max_units - ext_units);
                if !stem.is_empty() {
                    return format!("{stem}{ext}");
                }
            }
        }
    }
    truncate_utf16_prefix(name, max_units)
}

fn truncate_utf16_prefix(input: &str, max_units: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in input.chars() {
        let len = ch.len_utf16();
        if used + len > max_units {
            break;
        }
        out.push(ch);
        used += len;
    }
    out
}
