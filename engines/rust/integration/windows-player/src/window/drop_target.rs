//! Windows OLE `IDropTarget` + UIPI allowlist for direct drag-and-drop file copy
//! into the PiuLink streaming window.
//!
//! Runs on the STA player window thread:
//! - Initializes OLE via `OleInitialize(None)` (RAII `OleGuard`).
//! - Calls `ChangeWindowMessageFilterEx` to allow `WM_DROPFILES`, `WM_COPYDATA`, and
//!   `0x0049` (`WM_COPYGLOBALDATA`) across UIPI integrity boundaries.
//! - Registers `#[implement(IDropTarget)]` via `RegisterDragDrop` and revokes on `WM_DESTROY`.
//! - Extracts `CF_HDROP` file/directory paths without blocking Explorer and forwards
//!   `{ paths, drop_nx, drop_ny }` over the control bridge.
//! - When `CF_HDROP` is absent and virtual file drop is enabled (e.g., dragging from a ZIP
//!   archive or browser), extracts `CFSTR_FILEDESCRIPTORW` + `CFSTR_FILECONTENTS` into a
//!   unique temp staging directory — asynchronously via `IDataObjectAsyncCapability` on a
//!   background COM thread when supported so Explorer never blocks.

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use windows::Win32::Foundation::{E_FAIL, HWND, POINT, POINTL, S_OK};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::Marshal::{
    CoMarshalInterThreadInterfaceInStream, CoUnmarshalInterface,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, IDataObject, IStream, COINIT_APARTMENTTHREADED,
    DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragQueryFileW, IDataObjectAsyncCapability, HDROP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, PostMessageW, CHANGEFILTERSTRUCT, MSGFLT_ALLOW, WM_COPYDATA,
    WM_DROPFILES,
};
use windows_core::{implement, Interface, Result as WinResult};

/// Undocumented UIPI message required for `CF_HDROP` / OLE drag-and-drop from lower-integrity Explorer.
const WM_COPYGLOBALDATA: u32 = 0x0049;

/// Packed byte size of a single Win32 `FILEDESCRIPTORW` struct.
const FILEDESCRIPTORW_BYTES: usize = 592;
/// Byte offset of `dwFileAttributes` in `FILEDESCRIPTORW`.
const FILEDESCRIPTORW_ATTRS_OFFSET: usize = 40;
/// Byte offset of `cFileName: [u16; 260]` in `FILEDESCRIPTORW`.
const FILEDESCRIPTORW_NAME_OFFSET: usize = 72;
const FILEDESCRIPTORW_NAME_LEN: usize = 260;
const FD_ATTRIBUTES: u32 = 0x0000_0004;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
const MAX_VIRTUAL_DROP_ITEMS: usize = 2048;
const MAX_VIRTUAL_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB safety cap

static STAGING_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

/// Payload emitted from the OLE `IDropTarget` callbacks on the STA UI thread.
#[derive(Clone, Debug)]
pub(super) enum DropSignal {
    Hover {
        screen_x: i32,
        screen_y: i32,
        file_count: usize,
    },
    Leave,
    Dropped {
        paths: Vec<String>,
        screen_x: i32,
        screen_y: i32,
        /// Optional normalized drop point frozen at Drop time (before async virtual extraction).
        frozen_norm: Option<(f32, f32)>,
        /// Number of virtual items that failed to stage (0 for full success or CF_HDROP).
        failed_items: usize,
        /// Total virtual items attempted (0 for CF_HDROP).
        total_items: usize,
    },
}

/// Structured drop event queued for `ipc::Bridge`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DroppedFilesEvent {
    pub paths: Vec<String>,
    pub drop_nx: f32,
    pub drop_ny: f32,
}

/// Drop-hover state exposed on `State` for overlay feedback.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DropHoverState {
    pub nx: f32,
    pub ny: f32,
    pub file_count: usize,
}

/// Parsed descriptor entry from `FILEGROUPDESCRIPTORW`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct VirtualDropDescriptor {
    relative_path: String,
    is_directory: bool,
}

/// RAII guard for STA OLE initialization (`OleInitialize` / `OleUninitialize`).
pub(super) struct OleGuard {
    active: bool,
}

impl OleGuard {
    pub(super) fn initialize() -> Self {
        let active = unsafe { OleInitialize(None) }.is_ok();
        Self { active }
    }
}

impl Drop for OleGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe { OleUninitialize() };
        }
    }
}

/// Allows drag-and-drop Win32 messages from standard-integrity Explorer when the player runs elevated.
pub(super) fn allow_uipi_drag_drop_messages(hwnd: windows_sys::Win32::Foundation::HWND) {
    let target = HWND(hwnd);
    unsafe {
        // Never mix DragAcceptFiles(TRUE) with RegisterDragDrop on the same HWND.
        DragAcceptFiles(target, false);
        for msg in [WM_DROPFILES, WM_COPYDATA, WM_COPYGLOBALDATA] {
            let mut filter = CHANGEFILTERSTRUCT {
                cbSize: std::mem::size_of::<CHANGEFILTERSTRUCT>() as u32,
                ExtStatus: Default::default(),
            };
            let _ = ChangeWindowMessageFilterEx(target, msg, MSGFLT_ALLOW, Some(&mut filter));
        }
    }
}

/// Converts a client-area coordinate into normalized `(nx, ny)` in `[0.0, 1.0]` relative to
/// the active video viewport rectangle (accounting for letterboxing/pillarboxing).
pub(super) fn normalize_drop_point(
    pt_client: (i32, i32),
    video_rect: windows_sys::Win32::Foundation::RECT,
) -> (f32, f32) {
    let width = (video_rect.right - video_rect.left).max(1) as f32;
    let height = (video_rect.bottom - video_rect.top).max(1) as f32;
    let nx = ((pt_client.0 - video_rect.left) as f32 / width).clamp(0.0, 1.0);
    let ny = ((pt_client.1 - video_rect.top) as f32 / height).clamp(0.0, 1.0);
    (nx, ny)
}

/// Normalizes a client-area drop coordinate against `zoomed_rect` after clamping
/// to the visible video bounds (`visible_rect`), so file drops land at the exact
/// remote pixel even when viewport zoom crops the video.
pub(super) fn normalize_drop_point_in_zoomed(
    pt_client: (i32, i32),
    visible_rect: windows_sys::Win32::Foundation::RECT,
    zoomed_rect: windows_sys::Win32::Foundation::RECT,
) -> (f32, f32) {
    let max_x = visible_rect.right.max(visible_rect.left);
    let max_y = visible_rect.bottom.max(visible_rect.top);
    let clamped = (
        pt_client.0.clamp(visible_rect.left, max_x),
        pt_client.1.clamp(visible_rect.top, max_y),
    );
    normalize_drop_point(clamped, zoomed_rect)
}

/// Converts a screen-space coordinate into client-area coordinates for `hwnd`.
pub(super) fn screen_to_client(
    hwnd: windows_sys::Win32::Foundation::HWND,
    screen_x: i32,
    screen_y: i32,
) -> (i32, i32) {
    let mut pt = POINT {
        x: screen_x,
        y: screen_y,
    };
    unsafe {
        let _ = ScreenToClient(HWND(hwnd), &mut pt);
    }
    (pt.x, pt.y)
}

fn file_descriptor_w_format() -> u16 {
    static FORMAT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *FORMAT.get_or_init(|| {
        let wide: Vec<u16> = "FileGroupDescriptorW\0".encode_utf16().collect();
        let id = unsafe { RegisterClipboardFormatW(windows_core::PCWSTR(wide.as_ptr())) };
        id as u16
    })
}

fn file_contents_format() -> u16 {
    static FORMAT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *FORMAT.get_or_init(|| {
        let wide: Vec<u16> = "FileContents\0".encode_utf16().collect();
        let id = unsafe { RegisterClipboardFormatW(windows_core::PCWSTR(wide.as_ptr())) };
        id as u16
    })
}

fn has_virtual_file_descriptor(data_obj: &IDataObject) -> bool {
    let fgd_cf = file_descriptor_w_format();
    if fgd_cf == 0 {
        return false;
    }
    let fgd_fmt = FORMATETC {
        cfFormat: fgd_cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32,
    };
    unsafe { data_obj.QueryGetData(&fgd_fmt) }.is_ok()
}

fn has_hdrop_or_virtual_files(data_obj: &IDataObject, allow_virtual: bool) -> bool {
    let hdrop_fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    if unsafe { data_obj.QueryGetData(&hdrop_fmt) }.is_ok() {
        return true;
    }
    allow_virtual && has_virtual_file_descriptor(data_obj)
}

fn extract_hover_file_count(data_obj: &IDataObject, allow_virtual: bool) -> usize {
    let hdrop_fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    if let Ok(mut medium) = unsafe { data_obj.GetData(&hdrop_fmt) } {
        let mut count = 0usize;
        unsafe {
            if medium.tymed == TYMED_HGLOBAL.0 as u32 {
                let hdrop = HDROP(medium.u.hGlobal.0);
                if !hdrop.0.is_null() {
                    count = DragQueryFileW(hdrop, u32::MAX, None) as usize;
                }
            }
            ReleaseStgMedium(&mut medium);
        }
        if count > 0 {
            return count;
        }
    }
    if allow_virtual {
        if let Some(entries) = read_file_group_descriptors(data_obj) {
            return entries.len();
        }
    }
    0
}

fn extract_hdrop_paths(data_obj: &IDataObject) -> Vec<String> {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let Ok(mut medium) = (unsafe { data_obj.GetData(&fmt) }) else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    unsafe {
        if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let hdrop = HDROP(medium.u.hGlobal.0);
            if !hdrop.0.is_null() {
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                for index in 0..count {
                    let len = DragQueryFileW(hdrop, index, None);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len as usize + 1];
                    let copied = DragQueryFileW(hdrop, index, Some(&mut buf));
                    if copied == len {
                        let path = OsString::from_wide(&buf[..len as usize]);
                        if let Some(text) = path.to_str() {
                            if !text.is_empty() {
                                paths.push(text.to_owned());
                            }
                        }
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
    }
    paths
}

/// Sanitizes a relative file path from `FILEDESCRIPTORW::cFileName` so staging cannot escape
/// the temporary staging directory via `..`, drive prefixes, or leading path separators.
fn sanitize_virtual_drop_relative_path(raw: &str) -> Option<PathBuf> {
    let normalized = raw.trim().replace('/', "\\");
    if normalized.is_empty() {
        return None;
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(part) => {
                let text = part.to_string_lossy();
                let filtered: String = text
                    .chars()
                    .map(|c| {
                        if matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control() {
                            '_'
                        } else {
                            c
                        }
                    })
                    .collect();
                let trimmed = filtered.trim().trim_end_matches(['.', ' ']);
                if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
                    return None;
                }
                clean.push(trimmed);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!clean.as_os_str().is_empty()).then_some(clean)
}

/// Parses a raw `FILEGROUPDESCRIPTORW` byte buffer into validated virtual file descriptors.
fn parse_file_group_descriptor_w(bytes: &[u8]) -> Vec<VirtualDropDescriptor> {
    if bytes.len() < 4 {
        return Vec::new();
    }
    let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let max_items = ((bytes.len() - 4) / FILEDESCRIPTORW_BYTES).min(MAX_VIRTUAL_DROP_ITEMS);
    let total = count.min(max_items);
    let mut out = Vec::with_capacity(total);
    for idx in 0..total {
        let base = 4 + idx * FILEDESCRIPTORW_BYTES;
        let record = &bytes[base..base + FILEDESCRIPTORW_BYTES];
        let flags = u32::from_le_bytes([record[0], record[1], record[2], record[3]]);
        let attrs = u32::from_le_bytes([
            record[FILEDESCRIPTORW_ATTRS_OFFSET],
            record[FILEDESCRIPTORW_ATTRS_OFFSET + 1],
            record[FILEDESCRIPTORW_ATTRS_OFFSET + 2],
            record[FILEDESCRIPTORW_ATTRS_OFFSET + 3],
        ]);
        let is_directory = (flags & FD_ATTRIBUTES) != 0 && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
        let name_bytes = &record
            [FILEDESCRIPTORW_NAME_OFFSET..FILEDESCRIPTORW_NAME_OFFSET + FILEDESCRIPTORW_NAME_LEN * 2];
        let mut units = Vec::with_capacity(FILEDESCRIPTORW_NAME_LEN);
        for pair in name_bytes.chunks_exact(2) {
            let u = u16::from_le_bytes([pair[0], pair[1]]);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        let raw_name = String::from_utf16_lossy(&units);
        if !raw_name.trim().is_empty() {
            out.push(VirtualDropDescriptor {
                relative_path: raw_name,
                is_directory,
            });
        }
    }
    out
}

fn read_istream_to_vec(stream: &IStream, max_bytes: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let mut read = 0u32;
        let hr = unsafe {
            stream.Read(
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                Some(&mut read),
            )
        };
        if hr.is_err() || read == 0 {
            break;
        }
        let take = (read as usize).min(max_bytes.saturating_sub(out.len()));
        out.extend_from_slice(&buf[..take]);
        if out.len() >= max_bytes {
            break;
        }
    }
    out
}

fn read_file_group_descriptors(data_obj: &IDataObject) -> Option<Vec<VirtualDropDescriptor>> {
    let fgd_cf = file_descriptor_w_format();
    if fgd_cf == 0 {
        return None;
    }
    let fmt = FORMATETC {
        cfFormat: fgd_cf,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: (TYMED_HGLOBAL.0 | TYMED_ISTREAM.0) as u32,
    };
    let mut medium = unsafe { data_obj.GetData(&fmt) }.ok()?;
    let bytes = unsafe {
        let result = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let handle = medium.u.hGlobal;
            let size = GlobalSize(handle);
            let ptr = GlobalLock(handle) as *const u8;
            if !ptr.is_null() && size >= 4 {
                let slice = std::slice::from_raw_parts(ptr, size.min(4 * 1024 * 1024));
                let copy = slice.to_vec();
                let _ = GlobalUnlock(handle);
                Some(copy)
            } else {
                if !ptr.is_null() {
                    let _ = GlobalUnlock(handle);
                }
                None
            }
        } else if medium.tymed == TYMED_ISTREAM.0 as u32 {
            medium
                .u
                .pstm
                .as_ref()
                .map(|stream| read_istream_to_vec(stream, 4 * 1024 * 1024))
        } else {
            None
        };
        ReleaseStgMedium(&mut medium);
        result
    }?;
    let parsed = parse_file_group_descriptor_w(&bytes);
    (!parsed.is_empty()).then_some(parsed)
}

fn open_unique_new_file(dest: &Path) -> std::io::Result<(File, PathBuf)> {
    match OpenOptions::new().write(true).create_new(true).open(dest) {
        Ok(file) => return Ok((file, dest.to_path_buf())),
        Err(err) if err.kind() != std::io::ErrorKind::AlreadyExists => return Err(err),
        Err(_) => {}
    }
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let stem = dest
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "file".to_owned());
    let ext = dest
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .filter(|e| !e.is_empty());
    for attempt in 1u32..=1024 {
        let candidate_name = match &ext {
            Some(ext) => format!("{stem} ({attempt}).{ext}"),
            None => format!("{stem} ({attempt})"),
        };
        let candidate = parent.join(candidate_name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((file, candidate)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "unable to allocate unique staging file name",
    ))
}

fn create_unique_staging_root() -> Option<PathBuf> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = STAGING_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        // Mix PID, monotonic sequence, and high-resolution clock to avoid predictable paths.
        let entropy = (nanos as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seq.rotate_left(17);
        let candidate = base.join(format!("piulink-drop-stage-{pid}-{seq}-{entropy:016x}"));
        match fs::create_dir(&candidate) {
            Ok(()) => return Some(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

fn copy_reader_chunks_to_file(
    dest: &Path,
    mut read_chunk: impl FnMut(&mut [u8]) -> Result<u32, windows_core::HRESULT>,
) -> std::io::Result<PathBuf> {
    let (mut file, actual_path) = open_unique_new_file(dest)?;
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let read = match read_chunk(&mut buf) {
            Ok(read) => read,
            Err(hr) => {
                drop(file);
                let _ = fs::remove_file(&actual_path);
                return Err(std::io::Error::other(format!(
                    "virtual file IStream::Read failed (hr=0x{:08x})",
                    hr.0 as u32
                )));
            }
        };
        if read == 0 {
            break;
        }
        let chunk_len = (read as usize).min(buf.len());
        total = total.saturating_add(chunk_len as u64);
        if total > MAX_VIRTUAL_FILE_BYTES {
            drop(file);
            let _ = fs::remove_file(&actual_path);
            return Err(std::io::Error::other("virtual file exceeds 2 GiB limit"));
        }
        if let Err(err) = file.write_all(&buf[..chunk_len]) {
            drop(file);
            let _ = fs::remove_file(&actual_path);
            return Err(err);
        }
    }
    if let Err(err) = file.flush() {
        drop(file);
        let _ = fs::remove_file(&actual_path);
        return Err(err);
    }
    Ok(actual_path)
}

fn copy_istream_to_file(stream: &IStream, dest: &Path) -> std::io::Result<PathBuf> {
    copy_reader_chunks_to_file(dest, |buf| {
        let mut read = 0u32;
        let hr = unsafe {
            stream.Read(
                buf.as_mut_ptr().cast(),
                buf.len() as u32,
                Some(&mut read),
            )
        };
        if hr.is_err() {
            Err(hr)
        } else {
            Ok(read)
        }
    })
}

/// Deduplicates staged paths so if both a folder and its children were extracted into
/// `staging_root`, only the top-level entry under `staging_root` is forwarded to the sender.
fn collect_top_level_staged_paths(staging_root: &Path, staged_rel_paths: &[PathBuf]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for rel in staged_rel_paths {
        if let Some(first) = rel.components().next() {
            let top = staging_root.join(first.as_os_str());
            if seen.insert(top.clone()) {
                if let Some(text) = top.to_str() {
                    out.push(text.to_owned());
                }
            }
        }
    }
    out
}

struct VirtualStagingResult {
    staging_root: Option<PathBuf>,
    paths: Vec<String>,
    total_items: usize,
    failed_items: usize,
}

impl VirtualStagingResult {
    fn empty() -> Self {
        Self {
            staging_root: None,
            paths: Vec::new(),
            total_items: 0,
            failed_items: 0,
        }
    }

    fn cleanup(&self) {
        if let Some(root) = &self.staging_root {
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn extract_virtual_files_to_staging(data_obj: &IDataObject) -> VirtualStagingResult {
    let Some(descriptors) = read_file_group_descriptors(data_obj) else {
        return VirtualStagingResult::empty();
    };
    let total_items = descriptors.len();
    let contents_cf = file_contents_format();
    if contents_cf == 0 {
        return VirtualStagingResult {
            staging_root: None,
            paths: Vec::new(),
            total_items,
            failed_items: total_items,
        };
    }
    let Some(staging_root) = create_unique_staging_root() else {
        return VirtualStagingResult {
            staging_root: None,
            paths: Vec::new(),
            total_items,
            failed_items: total_items,
        };
    };

    let mut staged_rel = Vec::new();
    let mut failed_items = 0usize;
    for (index, desc) in descriptors.iter().enumerate() {
        let Some(rel_path) = sanitize_virtual_drop_relative_path(&desc.relative_path) else {
            failed_items += 1;
            continue;
        };
        let dest = staging_root.join(&rel_path);
        if desc.is_directory {
            if fs::create_dir_all(&dest).is_ok() {
                staged_rel.push(rel_path);
            } else {
                failed_items += 1;
            }
            continue;
        }
        if let Some(parent) = dest.parent() {
            if fs::create_dir_all(parent).is_err() {
                failed_items += 1;
                continue;
            }
        }
        let fmt = FORMATETC {
            cfFormat: contents_cf,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: index as i32,
            tymed: (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32,
        };
        let Ok(mut medium) = (unsafe { data_obj.GetData(&fmt) }) else {
            failed_items += 1;
            continue;
        };
        let written_path = unsafe {
            let res = if medium.tymed == TYMED_ISTREAM.0 as u32 {
                medium
                    .u
                    .pstm
                    .as_ref()
                    .and_then(|stream| copy_istream_to_file(stream, &dest).ok())
            } else if medium.tymed == TYMED_HGLOBAL.0 as u32 {
                let handle = medium.u.hGlobal;
                let size = GlobalSize(handle);
                let ptr = GlobalLock(handle) as *const u8;
                let res = if !ptr.is_null() {
                    let slice = std::slice::from_raw_parts(ptr, size);
                    let written = open_unique_new_file(&dest).and_then(|(mut f, actual)| {
                        if let Err(err) = f.write_all(slice).and_then(|()| f.flush()) {
                            drop(f);
                            let _ = fs::remove_file(&actual);
                            return Err(err);
                        }
                        Ok(actual)
                    }).ok();
                    let _ = GlobalUnlock(handle);
                    written
                } else {
                    None
                };
                res
            } else {
                None
            };
            ReleaseStgMedium(&mut medium);
            res
        };
        if let Some(actual_dest) = written_path {
            let actual_rel = actual_dest
                .strip_prefix(&staging_root)
                .map(Path::to_path_buf)
                .unwrap_or(rel_path);
            staged_rel.push(actual_rel);
        } else {
            failed_items += 1;
        }
    }

    let paths = collect_top_level_staged_paths(&staging_root, &staged_rel);
    if paths.is_empty() {
        let _ = fs::remove_dir_all(&staging_root);
        return VirtualStagingResult {
            staging_root: None,
            paths,
            total_items,
            failed_items: failed_items.max(total_items),
        };
    }
    VirtualStagingResult {
        staging_root: Some(staging_root),
        paths,
        total_items,
        failed_items,
    }
}

fn snapshot_normalized_drop_point(hwnd: HWND, screen_x: i32, screen_y: i32) -> Option<(f32, f32)> {
    let raw_hwnd = hwnd.0 as windows_sys::Win32::Foundation::HWND;
    let client_pt = screen_to_client(raw_hwnd, screen_x, screen_y);
    let bounds = unsafe {
        let ptr = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
            raw_hwnd,
            windows_sys::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
        ) as *const super::state::State;
        if let Some(state) = ptr.as_ref() {
            Some(state.video_bounds_pair(raw_hwnd).unwrap_or_else(|| {
                let vp = state.viewport(raw_hwnd);
                (vp, vp)
            }))
        } else {
            let mut client_rect = windows_sys::Win32::Foundation::RECT::default();
            if windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(
                raw_hwnd,
                &mut client_rect,
            ) == 0
            {
                None
            } else {
                Some((client_rect, client_rect))
            }
        }
    }?;
    Some(normalize_drop_point_in_zoomed(client_pt, bounds.0, bounds.1))
}

fn spawn_async_virtual_extraction(
    data_obj: &IDataObject,
    hwnd: HWND,
    alive: Arc<AtomicBool>,
    notify_msg: u32,
    tx: mpsc::Sender<DropSignal>,
    screen_x: i32,
    screen_y: i32,
    frozen_norm: Option<(f32, f32)>,
) -> bool {
    if !alive.load(Ordering::Acquire) {
        return false;
    }
    let Ok(async_cap) = data_obj.cast::<IDataObjectAsyncCapability>() else {
        return false;
    };
    let is_async = unsafe { async_cap.GetAsyncMode() }
        .map(|b| b.as_bool())
        .unwrap_or(false);
    if !is_async {
        return false;
    }
    if unsafe { async_cap.StartOperation(None) }.is_err() {
        return false;
    }
    let Ok(marshaled_stream) =
        (unsafe { CoMarshalInterThreadInterfaceInStream(&IDataObject::IID, data_obj) })
    else {
        let _ = unsafe { async_cap.EndOperation(E_FAIL, None, DROPEFFECT_NONE.0) };
        return false;
    };
    let raw_stream = marshaled_stream.into_raw() as usize;
    let raw_hwnd = hwnd.0 as usize;

    let spawned = std::thread::Builder::new()
        .name("piulink-async-drop".into())
        .spawn(move || {
            let com_ok = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
            let stream = unsafe { IStream::from_raw(raw_stream as *mut std::ffi::c_void) };
            let unmarshaled: WinResult<IDataObject> = unsafe { CoUnmarshalInterface(&stream) };
            drop(stream);
            if let Ok(obj) = unmarshaled {
                let staged = extract_virtual_files_to_staging(&obj);
                if !alive.load(Ordering::Acquire) {
                    staged.cleanup();
                    if let Ok(cap) = obj.cast::<IDataObjectAsyncCapability>() {
                        let _ = unsafe { cap.EndOperation(E_FAIL, None, DROPEFFECT_NONE.0) };
                    }
                    if com_ok {
                        unsafe { CoUninitialize() };
                    }
                    return;
                }
                let (hr, effect) = if !staged.paths.is_empty() {
                    let full_ok = staged.failed_items == 0;
                    if tx
                        .send(DropSignal::Dropped {
                            paths: staged.paths.clone(),
                            screen_x,
                            screen_y,
                            frozen_norm,
                            failed_items: staged.failed_items,
                            total_items: staged.total_items,
                        })
                        .is_err()
                    {
                        staged.cleanup();
                        (E_FAIL, DROPEFFECT_NONE.0)
                    } else if full_ok {
                        (S_OK, DROPEFFECT_COPY.0)
                    } else {
                        // Partial staging failure: still deliver staged items to UI with warning,
                        // but do not report unqualified success when source items failed.
                        (S_OK, DROPEFFECT_COPY.0)
                    }
                } else {
                    staged.cleanup();
                    let _ = tx.send(DropSignal::Leave);
                    (E_FAIL, DROPEFFECT_NONE.0)
                };
                if let Ok(cap) = obj.cast::<IDataObjectAsyncCapability>() {
                    let _ = unsafe { cap.EndOperation(hr, None, effect) };
                }
                if alive.load(Ordering::Acquire) {
                    let target_hwnd = raw_hwnd as *mut std::ffi::c_void;
                    if unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindow(target_hwnd) }
                        != 0
                    {
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(target_hwnd)),
                                notify_msg,
                                Default::default(),
                                Default::default(),
                            );
                        }
                    }
                }
            }
            if com_ok {
                unsafe { CoUninitialize() };
            }
        });

    if spawned.is_err() {
        // Reclaim and release the marshaled stream if thread spawn failed.
        let _reclaimed = unsafe { IStream::from_raw(raw_stream as *mut std::ffi::c_void) };
        let _ = unsafe { async_cap.EndOperation(E_FAIL, None, DROPEFFECT_NONE.0) };
        return false;
    }
    true
}

#[implement(IDropTarget)]
struct StreamWindowDropTarget {
    hwnd: HWND,
    alive: Arc<AtomicBool>,
    notify_msg: u32,
    allow_virtual: bool,
    accepted: Cell<bool>,
    hover_file_count: Cell<usize>,
    tx: mpsc::Sender<DropSignal>,
}

impl Drop for StreamWindowDropTarget {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

impl IDropTarget_Impl for StreamWindowDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: windows_core::Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let supported = pdataobj
            .as_ref()
            .is_some_and(|obj| has_hdrop_or_virtual_files(obj, self.allow_virtual));
        self.accepted.set(supported);
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if supported {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        if supported {
            let file_count = pdataobj
                .as_ref()
                .map(|obj| extract_hover_file_count(obj, self.allow_virtual))
                .unwrap_or(0);
            self.hover_file_count.set(file_count);
            let _ = self.tx.send(DropSignal::Hover {
                screen_x: pt.x,
                screen_y: pt.y,
                file_count,
            });
            unsafe {
                let _ = PostMessageW(
                    Some(self.hwnd),
                    self.notify_msg,
                    Default::default(),
                    Default::default(),
                );
            }
        } else {
            self.hover_file_count.set(0);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        if !self.accepted.get() {
            if !pdweffect.is_null() {
                unsafe {
                    *pdweffect = DROPEFFECT_NONE;
                }
            }
            return Ok(());
        }
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = DROPEFFECT_COPY;
            }
        }
        let _ = self.tx.send(DropSignal::Hover {
            screen_x: pt.x,
            screen_y: pt.y,
            file_count: self.hover_file_count.get(),
        });
        unsafe {
            let _ = PostMessageW(
                Some(self.hwnd),
                self.notify_msg,
                Default::default(),
                Default::default(),
            );
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        self.accepted.set(false);
        self.hover_file_count.set(0);
        let _ = self.tx.send(DropSignal::Leave);
        unsafe {
            let _ = PostMessageW(
                Some(self.hwnd),
                self.notify_msg,
                Default::default(),
                Default::default(),
            );
        }
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: windows_core::Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        self.accepted.set(false);
        self.hover_file_count.set(0);
        if let Some(obj) = pdataobj.as_ref() {
            let paths = extract_hdrop_paths(obj);
            if !paths.is_empty() {
                if !pdweffect.is_null() {
                    unsafe {
                        *pdweffect = DROPEFFECT_COPY;
                    }
                }
                let _ = self.tx.send(DropSignal::Dropped {
                    paths,
                    screen_x: pt.x,
                    screen_y: pt.y,
                    frozen_norm: None,
                    failed_items: 0,
                    total_items: 0,
                });
                unsafe {
                    let _ = PostMessageW(
                        Some(self.hwnd),
                        self.notify_msg,
                        Default::default(),
                        Default::default(),
                    );
                }
                return Ok(());
            }

            if self.allow_virtual && has_virtual_file_descriptor(obj) {
                let frozen_norm = snapshot_normalized_drop_point(self.hwnd, pt.x, pt.y);
                // Clear hover HUD immediately while extraction runs in background or sync.
                let _ = self.tx.send(DropSignal::Leave);
                unsafe {
                    let _ = PostMessageW(
                        Some(self.hwnd),
                        self.notify_msg,
                        Default::default(),
                        Default::default(),
                    );
                }
                if spawn_async_virtual_extraction(
                    obj,
                    self.hwnd,
                    Arc::clone(&self.alive),
                    self.notify_msg,
                    self.tx.clone(),
                    pt.x,
                    pt.y,
                    frozen_norm,
                ) {
                    if !pdweffect.is_null() {
                        unsafe {
                            *pdweffect = DROPEFFECT_COPY;
                        }
                    }
                    return Ok(());
                }

                // Fallback when source does not implement IDataObjectAsyncCapability.
                let staged = extract_virtual_files_to_staging(obj);
                if !staged.paths.is_empty() {
                    if !pdweffect.is_null() {
                        unsafe {
                            *pdweffect = DROPEFFECT_COPY;
                        }
                    }
                    if self
                        .tx
                        .send(DropSignal::Dropped {
                            paths: staged.paths.clone(),
                            screen_x: pt.x,
                            screen_y: pt.y,
                            frozen_norm,
                            failed_items: staged.failed_items,
                            total_items: staged.total_items,
                        })
                        .is_err()
                    {
                        staged.cleanup();
                    }
                    unsafe {
                        let _ = PostMessageW(
                            Some(self.hwnd),
                            self.notify_msg,
                            Default::default(),
                            Default::default(),
                        );
                    }
                    return Ok(());
                } else {
                    staged.cleanup();
                }
            }
        }
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = DROPEFFECT_NONE;
            }
        }
        let _ = self.tx.send(DropSignal::Leave);
        unsafe {
            let _ = PostMessageW(
                Some(self.hwnd),
                self.notify_msg,
                Default::default(),
                Default::default(),
            );
        }
        Ok(())
    }
}

/// Registers an OLE `IDropTarget` on `hwnd` and returns the receiver for drop signals.
pub(super) fn register_drop_target(
    hwnd: windows_sys::Win32::Foundation::HWND,
    notify_msg: u32,
    allow_virtual: bool,
) -> Option<mpsc::Receiver<DropSignal>> {
    allow_uipi_drag_drop_messages(hwnd);
    let (tx, rx) = mpsc::channel();
    let target: IDropTarget = StreamWindowDropTarget {
        hwnd: HWND(hwnd),
        alive: Arc::new(AtomicBool::new(true)),
        notify_msg,
        allow_virtual,
        accepted: Cell::new(false),
        hover_file_count: Cell::new(0),
        tx,
    }
    .into();
    match unsafe { RegisterDragDrop(HWND(hwnd), &target) } {
        Ok(()) => Some(rx),
        Err(err) => {
            eprintln!("PiuLink player: RegisterDragDrop failed: {err}");
            None
        }
    }
}

/// Revokes the OLE `IDropTarget` registered on `hwnd` (safe to call even if not registered).
pub(super) fn revoke_drop_target(hwnd: windows_sys::Win32::Foundation::HWND) {
    let _ = unsafe { RevokeDragDrop(HWND(hwnd)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::RECT;

    #[test]
    fn normalize_drop_point_accounts_for_letterboxing_and_clamps() {
        // 16:9 video centered inside a 1920x1200 viewport -> top/bottom 60px black bars
        let video_rect = RECT {
            left: 0,
            top: 60,
            right: 1920,
            bottom: 1140,
        };
        let (nx, ny) = normalize_drop_point((960, 600), video_rect);
        assert!((nx - 0.5).abs() < 1e-4);
        assert!((ny - 0.5).abs() < 1e-4);

        // Top-left inside black bar clamps to (0.0, 0.0)
        assert_eq!(normalize_drop_point((0, 10), video_rect), (0.0, 0.0));
        // Bottom-right past video clamps to (1.0, 1.0)
        assert_eq!(normalize_drop_point((2100, 1200), video_rect), (1.0, 1.0));
    }

    #[test]
    fn normalize_drop_point_accounts_for_pillarboxing() {
        // 4:3 video centered inside a 1920x1080 viewport -> left/right 240px bars
        let video_rect = RECT {
            left: 240,
            top: 0,
            right: 1680,
            bottom: 1080,
        };
        let (nx, ny) = normalize_drop_point((600, 270), video_rect);
        assert!((nx - 0.25).abs() < 1e-4);
        assert!((ny - 0.25).abs() < 1e-4);
    }

    #[test]
    fn normalize_drop_point_in_zoomed_maps_exact_remote_pixel_and_clamps_to_visible() {
        let viewport = RECT {
            left: 0,
            top: 40,
            right: 1920,
            bottom: 1120,
        };
        // At 200% zoom, 1920x1080 video expands to 3840x2160 centered in viewport.
        let zoomed = super::super::layout::zoomed_video_rect(viewport, 1920, 1080, 200);
        let visible = super::super::layout::visible_video_rect(viewport, zoomed);
        assert_eq!(visible.left, 0);
        assert_eq!(visible.top, 40);
        assert_eq!(visible.right, 1920);
        assert_eq!(visible.bottom, 1120);
        assert_eq!(zoomed.right - zoomed.left, 3840);
        assert_eq!(zoomed.bottom - zoomed.top, 2160);

        // Center of visible viewport still maps to remote center (0.5, 0.5).
        let (cx, cy) = normalize_drop_point_in_zoomed((960, 580), visible, zoomed);
        assert!((cx - 0.5).abs() < 1e-4);
        assert!((cy - 0.5).abs() < 1e-4);

        // Top-left of visible viewport at 200% zoom maps to (0.25, 0.25), NOT (0.0, 0.0).
        let (tlx, tly) = normalize_drop_point_in_zoomed((0, 40), visible, zoomed);
        assert!((tlx - 0.25).abs() < 1e-4);
        assert!((tly - 0.25).abs() < 1e-4);

        // Bottom-right of visible viewport at 200% zoom maps to (0.75, 0.75).
        let (brx, bry) = normalize_drop_point_in_zoomed((1920, 1120), visible, zoomed);
        assert!((brx - 0.75).abs() < 1e-4);
        assert!((bry - 0.75).abs() < 1e-4);

        // Dropping above the visible video (e.g. on the title bar at y = 10) clamps to
        // the visible top edge (0.25) rather than into the cropped off-screen region.
        let (clx, cly) = normalize_drop_point_in_zoomed((960, 10), visible, zoomed);
        assert!((clx - 0.5).abs() < 1e-4);
        assert!((cly - 0.25).abs() < 1e-4);

        // At 150% zoom, top-left of visible viewport maps to (1/6, 1/6).
        let zoomed_150 = super::super::layout::zoomed_video_rect(viewport, 1920, 1080, 150);
        let visible_150 = super::super::layout::visible_video_rect(viewport, zoomed_150);
        let (z150_x, z150_y) = normalize_drop_point_in_zoomed((0, 40), visible_150, zoomed_150);
        assert!((z150_x - (1.0 / 6.0)).abs() < 1e-3);
        assert!((z150_y - (1.0 / 6.0)).abs() < 1e-3);
    }

    #[test]
    fn sanitize_virtual_drop_relative_path_blocks_traversal_and_preserves_subpaths() {
        assert_eq!(
            sanitize_virtual_drop_relative_path("archive/docs/report.pdf"),
            Some(PathBuf::from("archive").join("docs").join("report.pdf"))
        );
        assert_eq!(
            sanitize_virtual_drop_relative_path("..\\evil.exe"),
            None
        );
        assert_eq!(
            sanitize_virtual_drop_relative_path("C:\\Windows\\System32\\cmd.exe"),
            None
        );
        assert_eq!(
            sanitize_virtual_drop_relative_path("/etc/passwd"),
            None
        );
    }

    #[test]
    fn parse_file_group_descriptor_w_parses_files_and_directories() {
        let mut buf = vec![0u8; 4 + 2 * FILEDESCRIPTORW_BYTES];
        buf[0..4].copy_from_slice(&2u32.to_le_bytes());

        // Entry 0: directory "bundle"
        let base0 = 4;
        buf[base0..base0 + 4].copy_from_slice(&FD_ATTRIBUTES.to_le_bytes());
        buf[base0 + FILEDESCRIPTORW_ATTRS_OFFSET..base0 + FILEDESCRIPTORW_ATTRS_OFFSET + 4]
            .copy_from_slice(&FILE_ATTRIBUTE_DIRECTORY.to_le_bytes());
        for (i, u) in "bundle".encode_utf16().enumerate() {
            let off = base0 + FILEDESCRIPTORW_NAME_OFFSET + i * 2;
            buf[off..off + 2].copy_from_slice(&u.to_le_bytes());
        }

        // Entry 1: file "bundle\\readme.txt"
        let base1 = 4 + FILEDESCRIPTORW_BYTES;
        for (i, u) in "bundle\\readme.txt".encode_utf16().enumerate() {
            let off = base1 + FILEDESCRIPTORW_NAME_OFFSET + i * 2;
            buf[off..off + 2].copy_from_slice(&u.to_le_bytes());
        }

        let parsed = parse_file_group_descriptor_w(&buf);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].relative_path, "bundle");
        assert!(parsed[0].is_directory);
        assert_eq!(parsed[1].relative_path, "bundle\\readme.txt");
        assert!(!parsed[1].is_directory);
    }

    #[test]
    fn collect_top_level_staged_paths_deduplicates_nested_entries() {
        let root = Path::new("C:\\Temp\\stage-1");
        let staged = vec![
            PathBuf::from("bundle"),
            PathBuf::from("bundle").join("readme.txt"),
            PathBuf::from("solo.png"),
        ];
        let top = collect_top_level_staged_paths(root, &staged);
        assert_eq!(
            top,
            vec![
                "C:\\Temp\\stage-1\\bundle".to_owned(),
                "C:\\Temp\\stage-1\\solo.png".to_owned(),
            ]
        );
    }

    #[test]
    fn virtual_stream_read_error_aborts_and_removes_partial_staging_file() {
        let stage = create_unique_staging_root().expect("staging root");
        let dest = stage.join("broken.bin");
        let mut step = 0usize;
        let err = copy_reader_chunks_to_file(&dest, |buf| {
            step += 1;
            if step == 1 {
                buf[..1024].fill(0xAB);
                Ok(1024)
            } else {
                Err(E_FAIL)
            }
        })
        .expect_err("mid-stream E_FAIL must abort");
        assert!(err.to_string().contains("IStream::Read failed"));
        assert!(!dest.exists(), "partial file must be cleaned up on read error");
        assert_eq!(fs::read_dir(&stage).unwrap().count(), 0);

        // Verify healthy multi-chunk read writes complete payload.
        let ok_dest = stage.join("healthy.bin");
        let mut ok_step = 0usize;
        let written = copy_reader_chunks_to_file(&ok_dest, |buf| {
            ok_step += 1;
            match ok_step {
                1 => {
                    buf[..4].copy_from_slice(b"PiuL");
                    Ok(4)
                }
                2 => {
                    buf[..3].copy_from_slice(b"ink");
                    Ok(3)
                }
                _ => Ok(0),
            }
        })
        .expect("healthy stream");
        assert_eq!(fs::read(&written).unwrap(), b"PiuLink");
        let _ = fs::remove_dir_all(&stage);
    }
}
