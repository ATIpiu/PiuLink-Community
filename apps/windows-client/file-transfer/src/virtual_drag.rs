//! Cross-platform lazy virtual file drag-and-drop and clipboard support.
//!
//! - Platform-neutral core: `VirtualFileDescriptor`, `RangeReader`, `VirtualFileStream`
//!   (8 MiB sliding-window prefetch/streaming with lock-free cancellation), and strict path
//!   sanitization matching `crate::safe_name` while blocking `..` and absolute paths.
//! - Windows (`#[cfg(windows)]`): OLE `FILEGROUPDESCRIPTORW` / `FILEDESCRIPTORW` serialization,
//!   `PiuLinkVirtualClipboardOrigin` self-loopback marker, RAII STA thread guard, dual-vtable
//!   `IDataObject` + `IDataObjectAsyncCapability`, `IStream` adapter, and dedicated STA `DoDragDrop`.
//! - macOS (`#[cfg(target_os = "macos")]`): `NSPasteboardItemDataProvider` +
//!   `org.nspasteboard.TransientType` + `PiuLinkVirtualClipboardOrigin` promise bridge and
//!   staging cache.
//! - C ABI (`pl_file_transfer_virtual_*`): direct entry points for the C#/.NET client.

pub mod ffi;
pub mod mac_pasteboard;
pub mod sanitize;
pub mod stream;
#[cfg(windows)]
pub mod win_ole;

#[cfg(test)]
mod tests;

use std::fmt;

pub use mac_pasteboard::{
    read_mac_pasteboard_local_files, MacPasteboardPromiseManager, PasteboardPromiseStageCache,
    PasteboardPromiseTreeEntry, MAC_PASTEBOARD_FILE_URL_UTI, MAC_PASTEBOARD_ORIGIN_UTI,
    MAC_PASTEBOARD_TRANSIENT_UTI,
};
pub use sanitize::{
    build_origin_marker_bytes, is_own_virtual_clipboard_sequence, is_placing_virtual_clipboard,
    is_virtual_clipboard_origin_format, record_virtual_clipboard_sequence,
    sanitize_virtual_file_name, sanitize_virtual_relative_path, validate_virtual_file_descriptors,
    VirtualClipboardWriteGuard, DIRECTORY_MIME_MARKER, MAX_VIRTUAL_FILE_NAME_UTF16_UNITS,
    ORIGIN_MARKER_MAGIC, WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT,
};
pub use stream::{
    VirtualFileCancelSignal, VirtualFileStream, DEFAULT_CHUNK_BYTES, DEFAULT_PREFETCH_WINDOW_BYTES,
};
#[cfg(windows)]
pub use win_ole::{
    begin_virtual_file_drag_out, clipboard_format_file_contents,
    clipboard_format_file_descriptor_w, clipboard_format_virtual_origin,
    create_com_virtual_file_stream, create_virtual_file_data_object, current_os_thread_id,
    place_virtual_files_on_clipboard, spawn_virtual_file_drag_out,
    system_clipboard_has_win_virtual_origin, system_clipboard_sequence_number, ComDataObjectHandle,
    OleStaGuard, VirtualFileClipboardSession, VirtualFileDragHandle,
};

const WINDOWS_TO_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
const FILETIME_TICKS_PER_SEC: u64 = 10_000_000;

/// Win32 `FILEDESCRIPTORW::cFileName` fixed UTF-16 buffer length (including trailing NUL).
pub const WIN32_FILE_DESCRIPTOR_NAME_LEN: usize = 260;

/// Packed byte size of a single Win32 `FILEDESCRIPTORW` struct.
pub const WIN32_FILE_DESCRIPTOR_W_BYTES: usize = 592;

// Win32 FD_* and FILE_ATTRIBUTE_* constants used in `FILEDESCRIPTORW`.
pub const FD_ATTRIBUTES_FLAG: u32 = 0x0000_0004;
pub const FD_WRITESTIME_FLAG: u32 = 0x0000_0020;
pub const FD_FILESIZE_FLAG: u32 = 0x0000_0040;
pub const FD_PROGRESSUI_FLAG: u32 = 0x0000_4000;
pub const FD_UNICODE_FLAG: u32 = 0x8000_0000;
pub const WIN32_FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
pub const WIN32_FILE_ATTRIBUTE_NORMAL: u32 = 0x0000_0080;

/// Standard COM HRESULT codes returned by the Windows `IStream` adapter.
pub const HRESULT_E_ABORT_CODE: i32 = 0x8000_4004_u32 as i32;
pub const HRESULT_STG_E_INVALIDFUNCTION_CODE: i32 = 0x8003_0001_u32 as i32;
pub const HRESULT_STG_E_READFAULT_CODE: i32 = 0x8003_001E_u32 as i32;
pub const HRESULT_E_INVALIDARG_CODE: i32 = 0x8007_0057_u32 as i32;

/// Seek origin for `VirtualFileStream::seek`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualSeekOrigin {
    Start,
    Current,
    End,
}

/// Final outcome of a Windows OLE `DoDragDrop` virtual file drag-out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualFileDragOutcome {
    DroppedCopy,
    Cancelled,
    Rejected,
}

/// Strongly typed error enum for virtual file streaming, sanitization, and platform bridges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VirtualFileError {
    InvalidFileName {
        raw: String,
        reason: String,
    },
    InvalidFileIndex {
        file_index: usize,
        total_files: usize,
    },
    UnsupportedSeek {
        file_index: usize,
        current_offset: u64,
        requested_offset: i64,
    },
    Cancelled {
        file_index: usize,
    },
    TimedOut {
        file_index: usize,
        reason: String,
    },
    Disconnected {
        file_index: usize,
        reason: String,
    },
    RemoteIo {
        file_index: usize,
        reason: String,
    },
    SizeOverflow {
        file_index: usize,
        declared: u64,
        actual: u64,
    },
    UnexpectedEof {
        file_index: usize,
        declared: u64,
        actual: u64,
    },
    LocalIo {
        context: &'static str,
        reason: String,
    },
    Platform {
        reason: String,
    },
    Unsupported {
        feature: &'static str,
    },
}

impl fmt::Display for VirtualFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFileName { raw, reason } => {
                write!(f, "invalid virtual file name ({raw}): {reason}")
            }
            Self::InvalidFileIndex {
                file_index,
                total_files,
            } => write!(
                f,
                "virtual file index out of range: {file_index} (total {total_files})"
            ),
            Self::UnsupportedSeek {
                file_index,
                current_offset,
                requested_offset,
            } => write!(
                f,
                "unsupported seek on virtual file #{file_index} (current {current_offset}, requested {requested_offset})"
            ),
            Self::Cancelled { file_index } => {
                write!(f, "virtual file transfer cancelled (file #{file_index})")
            }
            Self::TimedOut { file_index, reason } => {
                write!(f, "virtual file read timed out (file #{file_index}): {reason}")
            }
            Self::Disconnected { file_index, reason } => {
                write!(f, "virtual file stream disconnected (file #{file_index}): {reason}")
            }
            Self::RemoteIo { file_index, reason } => {
                write!(f, "virtual file remote I/O error (file #{file_index}): {reason}")
            }
            Self::SizeOverflow {
                file_index,
                declared,
                actual,
            } => write!(
                f,
                "virtual file size overflow (file #{file_index}: declared {declared}, actual {actual})"
            ),
            Self::UnexpectedEof {
                file_index,
                declared,
                actual,
            } => write!(
                f,
                "virtual file unexpected EOF (file #{file_index}: declared {declared}, received {actual})"
            ),
            Self::LocalIo { context, reason } => {
                write!(f, "virtual file local I/O error ({context}): {reason}")
            }
            Self::Platform { reason } => write!(f, "virtual file platform error: {reason}"),
            Self::Unsupported { feature } => {
                write!(f, "virtual file feature not supported on this platform: {feature}")
            }
        }
    }
}

impl std::error::Error for VirtualFileError {}

/// Metadata descriptor for a single virtual file or directory (including empty directories).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualFileDescriptor {
    /// Sanitized single-level name or relative descriptor path.
    pub name: String,
    /// Exact byte size for regular files; always `0` for directories.
    pub size: u64,
    /// Optional last-modified timestamp in Unix epoch seconds.
    pub modified_unix_secs: Option<u64>,
    /// Optional MIME hint (`DIRECTORY_MIME_MARKER` for directories).
    pub mime_type: Option<String>,
}

impl VirtualFileDescriptor {
    /// Creates a top-level single-segment virtual file descriptor, sanitizing its name immediately.
    pub fn new(raw_name: impl AsRef<str>, size: u64) -> Result<Self, VirtualFileError> {
        Ok(Self {
            name: sanitize_virtual_file_name(raw_name.as_ref())?,
            size,
            modified_unix_secs: None,
            mime_type: None,
        })
    }

    /// Creates a multi-segment relative virtual file descriptor (e.g. `project/src/main.rs`).
    pub fn new_relative_file(
        raw_relative_path: impl AsRef<str>,
        size: u64,
    ) -> Result<Self, VirtualFileError> {
        Ok(Self {
            name: sanitize_virtual_relative_path(raw_relative_path.as_ref(), '\\')?,
            size,
            modified_unix_secs: None,
            mime_type: None,
        })
    }

    /// Creates a virtual directory descriptor (supports empty directories).
    pub fn new_directory(raw_relative_path: impl AsRef<str>) -> Result<Self, VirtualFileError> {
        Ok(Self {
            name: sanitize_virtual_relative_path(raw_relative_path.as_ref(), '\\')?,
            size: 0,
            modified_unix_secs: None,
            mime_type: Some(DIRECTORY_MIME_MARKER.to_string()),
        })
    }

    pub fn is_directory(&self) -> bool {
        self.mime_type
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case(DIRECTORY_MIME_MARKER))
    }

    pub fn with_modified_unix_secs(mut self, unix_secs: u64) -> Self {
        self.modified_unix_secs = Some(unix_secs);
        self
    }

    pub fn with_mime_type(mut self, mime_type: impl Into<String>) -> Self {
        let trimmed = mime_type.into().trim().to_string();
        if !trimmed.is_empty() {
            self.mime_type = Some(trimmed);
        }
        self
    }
}

/// On-demand range data source implemented by the transport/protocol layer or C ABI bridge.
pub trait RangeReader: Send + Sync {
    /// Synchronously fetches up to `len` bytes starting at `offset` for `file_index`.
    /// Returning an empty `Vec` signals premature EOF.
    fn read_range(
        &self,
        file_index: usize,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, VirtualFileError>;

    /// Idempotently notifies the upstream producer to abort fetching `file_index`.
    fn cancel(&self, file_index: usize);
}

/// Encodes a virtual file name into a 260-unit NUL-terminated UTF-16 buffer for `FILEDESCRIPTORW`.
pub fn encode_file_descriptor_utf16(name: &str) -> [u16; WIN32_FILE_DESCRIPTOR_NAME_LEN] {
    let mut buf = [0u16; WIN32_FILE_DESCRIPTOR_NAME_LEN];
    for (slot, unit) in buf
        .iter_mut()
        .take(MAX_VIRTUAL_FILE_NAME_UTF16_UNITS)
        .zip(name.encode_utf16())
    {
        *slot = unit;
    }
    buf
}

/// Converts Unix epoch seconds into Win32 `FILETIME` `(dwLowDateTime, dwHighDateTime)`.
pub fn unix_secs_to_win32_filetime(unix_secs: u64) -> (u32, u32) {
    let ticks = unix_secs
        .saturating_add(WINDOWS_TO_UNIX_EPOCH_SECS)
        .saturating_mul(FILETIME_TICKS_PER_SEC);
    (ticks as u32, (ticks >> 32) as u32)
}

/// Maps `VirtualFileError` into a standard Win32 COM `HRESULT` code.
pub fn map_virtual_file_error_to_hresult_code(error: &VirtualFileError) -> i32 {
    match error {
        VirtualFileError::Cancelled { .. } => HRESULT_E_ABORT_CODE,
        VirtualFileError::UnsupportedSeek { .. } => HRESULT_STG_E_INVALIDFUNCTION_CODE,
        VirtualFileError::InvalidFileName { .. } | VirtualFileError::InvalidFileIndex { .. } => {
            HRESULT_E_INVALIDARG_CODE
        }
        VirtualFileError::TimedOut { .. }
        | VirtualFileError::Disconnected { .. }
        | VirtualFileError::RemoteIo { .. }
        | VirtualFileError::SizeOverflow { .. }
        | VirtualFileError::UnexpectedEof { .. }
        | VirtualFileError::LocalIo { .. }
        | VirtualFileError::Platform { .. }
        | VirtualFileError::Unsupported { .. } => HRESULT_STG_E_READFAULT_CODE,
    }
}

/// Serializes a slice of `VirtualFileDescriptor`s into exact packed Win32 `FILEGROUPDESCRIPTORW` bytes
/// (`u32 cItems` followed by `cItems * 592`-byte `FILEDESCRIPTORW` records).
pub fn serialize_file_group_descriptor_w(files: &[VirtualFileDescriptor]) -> Vec<u8> {
    let total_bytes = 4 + files.len().saturating_mul(WIN32_FILE_DESCRIPTOR_W_BYTES);
    let mut out = Vec::with_capacity(total_bytes);
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());

    for desc in files {
        let is_dir = desc.is_directory();
        let mut flags = FD_PROGRESSUI_FLAG | FD_ATTRIBUTES_FLAG | FD_UNICODE_FLAG;
        if !is_dir {
            flags |= FD_FILESIZE_FLAG;
        }
        let (write_low, write_high) = if let Some(secs) = desc.modified_unix_secs {
            flags |= FD_WRITESTIME_FLAG;
            unix_secs_to_win32_filetime(secs)
        } else {
            (0, 0)
        };
        let attrs = if is_dir {
            WIN32_FILE_ATTRIBUTE_DIRECTORY
        } else {
            WIN32_FILE_ATTRIBUTE_NORMAL
        };
        let size_high = if is_dir { 0 } else { (desc.size >> 32) as u32 };
        let size_low = if is_dir { 0 } else { desc.size as u32 };
        let utf16_name = encode_file_descriptor_utf16(&desc.name);

        // dwFlags (0..4)
        out.extend_from_slice(&flags.to_le_bytes());
        // clsid (4..20), sizel (20..28), pointl (28..36) -> 32 zero bytes
        out.extend_from_slice(&[0u8; 32]);
        // dwFileAttributes (36..40)
        out.extend_from_slice(&attrs.to_le_bytes());
        // ftCreationTime (40..48), ftLastAccessTime (48..56) -> 16 zero bytes
        out.extend_from_slice(&[0u8; 16]);
        // ftLastWriteTime (56..64)
        out.extend_from_slice(&write_low.to_le_bytes());
        out.extend_from_slice(&write_high.to_le_bytes());
        // nFileSizeHigh (64..68), nFileSizeLow (68..72)
        out.extend_from_slice(&size_high.to_le_bytes());
        out.extend_from_slice(&size_low.to_le_bytes());
        // cFileName (72..592)
        for unit in utf16_name {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }

    debug_assert_eq!(out.len(), total_bytes);
    out
}

/// Non-blocking check whether the system clipboard currently carries PiuLink's virtual origin marker.
pub fn system_clipboard_has_virtual_origin_marker() -> bool {
    if is_placing_virtual_clipboard() {
        return true;
    }
    #[cfg(windows)]
    {
        if let Some(seq) = win_ole::system_clipboard_sequence_number() {
            if is_own_virtual_clipboard_sequence(seq) {
                return true;
            }
        }
        if win_ole::system_clipboard_has_win_virtual_origin() {
            return true;
        }
    }
    false
}
