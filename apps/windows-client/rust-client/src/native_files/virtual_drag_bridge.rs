//! Wires `piulink_file_transfer::virtual_drag::win_ole` lazy OLE virtual drag-out and
//! bidirectional virtual file clipboard placement into `rust-client` when
//! `StreamExtras::virtual_file_drag` is enabled.

use crate::native_session::PairedHost;
use piulink_file_transfer::virtual_drag::{
    place_virtual_files_on_clipboard, spawn_virtual_file_drag_out, RangeReader,
    VirtualFileClipboardSession, VirtualFileDescriptor, VirtualFileDragHandle, VirtualFileError,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Remote file-clipboard entry received from `/v1/displays/clipboard` metadata.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteClipboardFileSpec {
    pub(crate) path: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) size: u64,
    #[serde(default)]
    pub(crate) modified_unix_secs: Option<u64>,
    #[serde(default)]
    pub(crate) mime_type: Option<String>,
}

/// On-demand range reader fetching remote files over the authenticated companion TLS channel
/// when `virtualFileDrag` is enabled.
pub(crate) struct RemoteFileRangeReader {
    files: Vec<String>,
    fetcher: Arc<dyn Fn(&str, u64, usize, &AtomicBool) -> Result<Vec<u8>, String> + Send + Sync>,
    cancelled: Mutex<HashMap<usize, Arc<AtomicBool>>>,
}

impl RemoteFileRangeReader {
    pub(crate) fn new(
        files: Vec<String>,
        fetcher: Arc<
            dyn Fn(&str, u64, usize, &AtomicBool) -> Result<Vec<u8>, String> + Send + Sync,
        >,
    ) -> Self {
        Self {
            files,
            fetcher,
            cancelled: Mutex::new(HashMap::new()),
        }
    }

    fn cancel_flag(&self, file_index: usize) -> Arc<AtomicBool> {
        let mut map = self.cancelled.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(file_index)
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }
}

impl RangeReader for RemoteFileRangeReader {
    fn read_range(
        &self,
        file_index: usize,
        offset: u64,
        length: usize,
    ) -> Result<Vec<u8>, VirtualFileError> {
        let remote_path = self
            .files
            .get(file_index)
            .ok_or(VirtualFileError::InvalidFileIndex {
                file_index,
                total_files: self.files.len(),
            })?;
        let flag = self.cancel_flag(file_index);
        if flag.load(Ordering::Acquire) {
            return Err(VirtualFileError::Cancelled { file_index });
        }
        (self.fetcher)(remote_path, offset, length, &flag).map_err(|reason| {
            if flag.load(Ordering::Acquire) {
                VirtualFileError::Cancelled { file_index }
            } else {
                VirtualFileError::RemoteIo { file_index, reason }
            }
        })
    }

    fn cancel(&self, file_index: usize) {
        self.cancel_flag(file_index).store(true, Ordering::Release);
    }
}

/// Fetches a byte slice of a remote file via `/v1/transfer/download` (using HTTP `Range` when supported).
pub(crate) fn fetch_remote_file_range(
    host: &PairedHost,
    companion_port: u16,
    remote_path: &str,
    offset: u64,
    length: usize,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, String> {
    if length == 0 {
        return Ok(Vec::new());
    }
    let payload = serde_json::to_vec(&serde_json::json!({ "path": remote_path }))
        .map_err(|e| e.to_string())?;
    let end = offset.saturating_add(length as u64).saturating_sub(1);
    let range_header = format!("bytes={offset}-{end}");
    let response = host.request_cancellable(
        companion_port,
        "POST",
        "/v1/transfer/download",
        &[
            ("Content-Type", "application/json"),
            ("Range", &range_header),
        ],
        &payload,
        length.saturating_add(64 * 1024).min(16 * 1024 * 1024),
        Instant::now() + Duration::from_secs(30),
        Some(cancelled),
    )?;
    match response.status {
        206 => Ok(response.body),
        200 => {
            let start = (offset as usize).min(response.body.len());
            let stop = start.saturating_add(length).min(response.body.len());
            Ok(response.body[start..stop].to_vec())
        }
        status => Err(format!("远程文件按需读取失败（HTTP {status}）。")),
    }
}

/// Queries the remote Host Companion `POST /v1/displays/drag-out` endpoint to capture
/// the currently dragged/selected file(s) from the remote desktop for virtual drag-out.
pub(crate) fn request_remote_drag_out(
    host: &PairedHost,
    companion_port: u16,
    cancelled: &AtomicBool,
) -> Result<Vec<RemoteClipboardFileSpec>, String> {
    if companion_port == 0 {
        return Ok(Vec::new());
    }
    let response = host.request_cancellable(
        companion_port,
        "POST",
        "/v1/displays/drag-out",
        &[("Content-Type", "application/json")],
        b"{}",
        128 * 1024,
        Instant::now() + Duration::from_secs(3),
        Some(cancelled),
    )?;
    if !matches!(response.status, 200..=299) {
        return Err(format!("远端主机不支持拖出文件（HTTP {}）。", response.status));
    }
    #[derive(Deserialize)]
    struct DragOutResponse {
        #[serde(default)]
        files: Vec<RemoteClipboardFileSpec>,
    }
    let parsed: DragOutResponse = serde_json::from_slice(&response.body)
        .map_err(|_| "远端主机返回了无效的拖出文件响应。".to_string())?;
    Ok(parsed.files)
}

#[cfg(windows)]
fn foreground_owner_thread_id() -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() {
            return None;
        }
        let tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        (tid != 0).then_some(tid)
    }
}

#[cfg(not(windows))]
fn foreground_owner_thread_id() -> Option<u32> {
    None
}

/// Starts a background STA OLE `DoDragDrop` virtual file drag-out session when `virtualFileDrag` is enabled.
pub(crate) fn start_virtual_drag_out(
    enabled: bool,
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
) -> Result<VirtualFileDragHandle, VirtualFileError> {
    if !enabled {
        return Err(VirtualFileError::Unsupported {
            feature: "virtualFileDrag disabled in profile settings",
        });
    }
    spawn_virtual_file_drag_out(files, reader, foreground_owner_thread_id())
}

/// Starts a remote-to-local OLE virtual file drag-out session for the given remote files.
pub(crate) fn start_remote_drag_out(
    enabled: bool,
    host: PairedHost,
    companion_port: u16,
    files: &[RemoteClipboardFileSpec],
) -> Result<VirtualFileDragHandle, VirtualFileError> {
    let (remote_paths, descriptors) = build_remote_clipboard_descriptors(files);
    if descriptors.is_empty() || companion_port == 0 {
        return Err(VirtualFileError::InvalidFileName {
            raw: String::new(),
            reason: "empty remote drag-out metadata or invalid companion port".into(),
        });
    }
    let reader = Arc::new(RemoteFileRangeReader::new(
        remote_paths,
        Arc::new(move |remote_path, offset, length, cancel| {
            fetch_remote_file_range(&host, companion_port, remote_path, offset, length, cancel)
        }),
    ));
    start_virtual_drag_out(enabled, descriptors, reader)
}

/// Places lazy virtual file descriptors onto the Windows OLE clipboard when `virtualFileDrag` is enabled.
pub(crate) fn place_remote_files_on_clipboard(
    enabled: bool,
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
) -> Result<VirtualFileClipboardSession, VirtualFileError> {
    if !enabled {
        return Err(VirtualFileError::Unsupported {
            feature: "virtualFileDrag disabled in profile settings",
        });
    }
    place_virtual_files_on_clipboard(files, reader)
}

/// Converts remote file-clipboard metadata entries into `(remote_paths, VirtualFileDescriptor)` pairs.
pub(crate) fn build_remote_clipboard_descriptors(
    files: &[RemoteClipboardFileSpec],
) -> (Vec<String>, Vec<VirtualFileDescriptor>) {
    let mut remote_paths = Vec::with_capacity(files.len());
    let mut descriptors = Vec::with_capacity(files.len());
    for entry in files {
        let path = entry.path.trim();
        let name = entry.name.trim();
        if path.is_empty() || name.is_empty() {
            continue;
        }
        remote_paths.push(path.to_owned());
        descriptors.push(VirtualFileDescriptor {
            name: name.to_owned(),
            size: entry.size,
            modified_unix_secs: entry.modified_unix_secs,
            mime_type: entry.mime_type.clone(),
        });
    }
    (remote_paths, descriptors)
}

/// Places remote file-clipboard metadata onto the local Windows OLE clipboard using on-demand
/// companion `/v1/transfer/download` range reads when `virtualFileDrag` is enabled.
pub(crate) fn place_remote_clipboard_files(
    enabled: bool,
    host: PairedHost,
    companion_port: u16,
    files: &[RemoteClipboardFileSpec],
) -> Result<VirtualFileClipboardSession, VirtualFileError> {
    if !enabled {
        return Err(VirtualFileError::Unsupported {
            feature: "virtualFileDrag disabled in profile settings",
        });
    }
    let (remote_paths, descriptors) = build_remote_clipboard_descriptors(files);
    if descriptors.is_empty() || companion_port == 0 {
        return Err(VirtualFileError::InvalidFileName {
            raw: String::new(),
            reason: "empty remote file-clipboard metadata or invalid companion port".into(),
        });
    }
    let reader = Arc::new(RemoteFileRangeReader::new(
        remote_paths,
        Arc::new(move |remote_path, offset, length, cancel| {
            fetch_remote_file_range(&host, companion_port, remote_path, offset, length, cancel)
        }),
    ));
    place_remote_files_on_clipboard(enabled, descriptors, reader)
}

/// Anti-loopback gate deciding whether a local `CF_HDROP` clipboard change should be synced to host.
pub(crate) fn should_sync_local_hdrop(
    virtual_file_drag: bool,
    has_own_virtual_origin: bool,
    is_own_virtual_sequence: bool,
) -> bool {
    virtual_file_drag && !has_own_virtual_origin && !is_own_virtual_sequence
}

/// Reads `CF_HDROP` file/folder paths from the local Windows clipboard without disturbing
/// text/image clipboard formats. Returns empty when `CF_HDROP` is not present.
#[cfg(windows)]
pub(crate) fn read_local_clipboard_hdrop_paths() -> Vec<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows_sys::Win32::UI::Shell::{DragQueryFileW, HDROP};

    const CF_HDROP_ID: u32 = 15;

    struct ClipboardCloseGuard;
    impl Drop for ClipboardCloseGuard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }

    if unsafe { IsClipboardFormatAvailable(CF_HDROP_ID) } == 0 {
        return Vec::new();
    }
    unsafe {
        let mut opened = OpenClipboard(std::ptr::null_mut()) != 0;
        if !opened {
            std::thread::yield_now();
            opened = OpenClipboard(std::ptr::null_mut()) != 0;
        }
        if !opened {
            return Vec::new();
        }
        let _guard = ClipboardCloseGuard;
        let handle = GetClipboardData(CF_HDROP_ID);
        if handle.is_null() {
            return Vec::new();
        }
        let hdrop: HDROP = handle as HDROP;
        let count = DragQueryFileW(hdrop, u32::MAX, std::ptr::null_mut(), 0);
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            let len = DragQueryFileW(hdrop, index, std::ptr::null_mut(), 0);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let copied = DragQueryFileW(hdrop, index, buf.as_mut_ptr(), buf.len() as u32);
            if copied == len {
                let text = OsString::from_wide(&buf[..len as usize]);
                if !text.is_empty() {
                    paths.push(PathBuf::from(text));
                }
            }
        }
        paths
    }
}

#[cfg(not(windows))]
pub(crate) fn read_local_clipboard_hdrop_paths() -> Vec<PathBuf> {
    Vec::new()
}

#[allow(dead_code)]
pub(crate) fn read_local_slice(
    path: &std::path::Path,
    offset: u64,
    length: usize,
) -> Result<Vec<u8>, String> {
    use std::io::{Seek, SeekFrom};
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; length];
    let n = file.read(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(n);
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_drag_bridge_respects_profile_setting_gate() {
        let reader = Arc::new(RemoteFileRangeReader::new(
            vec!["C:\\remote\\demo.txt".into()],
            Arc::new(|_, _, _, _| Ok(b"hello".to_vec())),
        ));
        let desc = vec![VirtualFileDescriptor {
            name: "demo.txt".into(),
            size: 5,
            modified_unix_secs: Some(0),
            mime_type: None,
        }];
        let err = start_virtual_drag_out(false, desc.clone(), reader.clone()).err();
        assert!(matches!(err, Some(VirtualFileError::Unsupported { .. })));

        let clip_err = place_remote_files_on_clipboard(false, desc, reader).err();
        assert!(matches!(
            clip_err,
            Some(VirtualFileError::Unsupported { .. })
        ));
    }

    #[test]
    fn build_remote_clipboard_descriptors_filters_invalid_entries() {
        let specs = vec![
            RemoteClipboardFileSpec {
                path: "C:\\Users\\demo\\report.pdf".into(),
                name: "report.pdf".into(),
                size: 1024,
                modified_unix_secs: Some(1_700_000_000),
                mime_type: Some("application/pdf".into()),
            },
            RemoteClipboardFileSpec {
                path: "   ".into(),
                name: "empty-path.txt".into(),
                size: 10,
                modified_unix_secs: None,
                mime_type: None,
            },
        ];
        let (paths, descriptors) = build_remote_clipboard_descriptors(&specs);
        assert_eq!(paths, vec!["C:\\Users\\demo\\report.pdf"]);
        assert_eq!(descriptors.len(), 1);
        assert_eq!(descriptors[0].name, "report.pdf");
        assert_eq!(descriptors[0].size, 1024);
    }

    #[test]
    fn local_hdrop_sync_gate_prevents_self_loopback() {
        assert!(should_sync_local_hdrop(true, false, false));
        assert!(!should_sync_local_hdrop(false, false, false));
        assert!(!should_sync_local_hdrop(true, true, false));
        assert!(!should_sync_local_hdrop(true, false, true));
    }
}
