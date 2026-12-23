//! Wires `piulink_file_transfer::virtual_drag::win_ole` lazy OLE virtual drag-out and
//! clipboard placement into `rust-client` when `StreamExtras::virtual_file_drag` is enabled.

use crate::native_session::PairedHost;
use piulink_file_transfer::virtual_drag::{
    place_virtual_files_on_clipboard, spawn_virtual_file_drag_out, RangeReader,
    VirtualFileClipboardSession, VirtualFileDescriptor, VirtualFileDragHandle, VirtualFileError,
};
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// On-demand range reader fetching remote files over the authenticated companion TLS channel
/// when `virtualFileDrag` is enabled.
#[allow(dead_code)]
pub(crate) struct RemoteFileRangeReader {
    files: Vec<String>,
    fetcher: Arc<dyn Fn(&str, u64, usize, &AtomicBool) -> Result<Vec<u8>, String> + Send + Sync>,
    cancelled: Mutex<HashMap<usize, Arc<AtomicBool>>>,
}

#[allow(dead_code)]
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
#[allow(dead_code)]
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

/// Starts a background STA OLE `DoDragDrop` virtual file drag-out session when `virtualFileDrag` is enabled.
#[allow(dead_code)]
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
    spawn_virtual_file_drag_out(files, reader, None)
}

/// Places lazy virtual file descriptors onto the Windows OLE clipboard when `virtualFileDrag` is enabled.
#[allow(dead_code)]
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
}
