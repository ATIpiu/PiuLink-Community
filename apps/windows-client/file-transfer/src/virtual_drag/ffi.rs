use std::{
    ffi::c_void,
    ptr, slice,
    sync::Arc,
};

#[cfg(windows)]
use super::VirtualFileDragOutcome;
use super::{
    sanitize_virtual_file_name, sanitize_virtual_relative_path, serialize_file_group_descriptor_w,
    system_clipboard_has_virtual_origin_marker, RangeReader, VirtualFileDescriptor,
    VirtualFileError, VirtualFileStream, VirtualSeekOrigin, DEFAULT_CHUNK_BYTES,
    DEFAULT_PREFETCH_WINDOW_BYTES,
};

/// C ABI callback to fetch `[offset, offset + max_len)` bytes for `file_index`.
///
/// Return codes:
/// - `0`: success (`*out_read` set to bytes written; `0` means EOF)
/// - `-1`: cancelled
/// - `-2`: timed out
/// - `-3`: disconnected
/// - any other negative value: remote I/O error
pub type VirtualRangeReadCallback = unsafe extern "C" fn(
    user_ctx: *mut c_void,
    file_index: usize,
    offset: u64,
    dst: *mut u8,
    max_len: usize,
    out_read: *mut usize,
) -> i32;

/// Optional C ABI callback invoked when a virtual file stream is cancelled.
pub type VirtualCancelCallback = unsafe extern "C" fn(user_ctx: *mut c_void, file_index: usize);

/// Adapter bridging C ABI function pointers into the Rust `RangeReader` trait.
struct CallbackRangeReader {
    read_cb: VirtualRangeReadCallback,
    cancel_cb: Option<VirtualCancelCallback>,
    user_ctx: usize,
}

unsafe impl Send for CallbackRangeReader {}
unsafe impl Sync for CallbackRangeReader {}

impl RangeReader for CallbackRangeReader {
    fn read_range(
        &self,
        file_index: usize,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>, VirtualFileError> {
        let mut buf = vec![0u8; len];
        let mut out_read: usize = 0;
        let rc = unsafe {
            (self.read_cb)(
                self.user_ctx as *mut c_void,
                file_index,
                offset,
                buf.as_mut_ptr(),
                len,
                &mut out_read,
            )
        };
        match rc {
            0 => {
                if out_read > len {
                    return Err(VirtualFileError::SizeOverflow {
                        file_index,
                        declared: len as u64,
                        actual: out_read as u64,
                    });
                }
                buf.truncate(out_read);
                Ok(buf)
            }
            -1 => Err(VirtualFileError::Cancelled { file_index }),
            -2 => Err(VirtualFileError::TimedOut {
                file_index,
                reason: "range read callback timed out".to_string(),
            }),
            -3 => Err(VirtualFileError::Disconnected {
                file_index,
                reason: "range read callback disconnected".to_string(),
            }),
            code => Err(VirtualFileError::RemoteIo {
                file_index,
                reason: format!("range read callback failed with code {code}"),
            }),
        }
    }

    fn cancel(&self, file_index: usize) {
        if let Some(cb) = self.cancel_cb {
            unsafe {
                cb(self.user_ctx as *mut c_void, file_index);
            }
        }
    }
}

/// Opaque builder list of `VirtualFileDescriptor` entries for C ABI callers.
pub struct VirtualDescriptorList {
    pub(crate) items: Vec<VirtualFileDescriptor>,
}

/// Opaque handle to an active platform virtual clipboard session.
pub struct VirtualClipboardHandle {
    #[cfg(windows)]
    session: super::win_ole::VirtualFileClipboardSession,
    #[cfg(not(windows))]
    _unused: (),
}

/// Opaque handle to a background OLE STA virtual file drag-out operation.
pub struct VirtualDragHandleFfi {
    #[cfg(windows)]
    handle: super::win_ole::VirtualFileDragHandle,
    #[cfg(not(windows))]
    _unused: (),
}

fn error_to_ffi_code(err: &VirtualFileError) -> i32 {
    match err {
        VirtualFileError::Cancelled { .. } => -1,
        VirtualFileError::TimedOut { .. } => -2,
        VirtualFileError::Disconnected { .. } => -3,
        VirtualFileError::InvalidFileName { .. } | VirtualFileError::InvalidFileIndex { .. } => -4,
        VirtualFileError::UnsupportedSeek { .. } => -5,
        VirtualFileError::SizeOverflow { .. } | VirtualFileError::UnexpectedEof { .. } => -6,
        VirtualFileError::Unsupported { .. } => -7,
        VirtualFileError::RemoteIo { .. }
        | VirtualFileError::LocalIo { .. }
        | VirtualFileError::Platform { .. } => -8,
    }
}

/// Sanitizes a single-segment virtual file name into `output`.
/// Returns written UTF-8 byte length, or `0` on invalid input / insufficient capacity.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_sanitize_name(
    input: *const u8,
    input_len: usize,
    output: *mut u8,
    output_cap: usize,
) -> usize {
    if input.is_null() || output.is_null() || input_len == 0 || output_cap == 0 {
        return 0;
    }
    let Ok(raw) = std::str::from_utf8(slice::from_raw_parts(input, input_len)) else {
        return 0;
    };
    let Ok(clean) = sanitize_virtual_file_name(raw) else {
        return 0;
    };
    let bytes = clean.as_bytes();
    if bytes.len() > output_cap {
        return 0;
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len());
    bytes.len()
}

/// Sanitizes a multi-segment relative descriptor path using `sep` (`/` or `\`) into `output`.
/// Returns written UTF-8 byte length, or `0` on invalid input / insufficient capacity.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_sanitize_relative_path(
    input: *const u8,
    input_len: usize,
    sep: u8,
    output: *mut u8,
    output_cap: usize,
) -> usize {
    if input.is_null() || output.is_null() || input_len == 0 || output_cap == 0 {
        return 0;
    }
    let sep_char = match sep {
        b'/' => '/',
        b'\\' => '\\',
        _ => return 0,
    };
    let Ok(raw) = std::str::from_utf8(slice::from_raw_parts(input, input_len)) else {
        return 0;
    };
    let Ok(clean) = sanitize_virtual_relative_path(raw, sep_char) else {
        return 0;
    };
    let bytes = clean.as_bytes();
    if bytes.len() > output_cap {
        return 0;
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), output, bytes.len());
    bytes.len()
}

#[no_mangle]
pub extern "C" fn pl_file_transfer_virtual_descriptor_list_new() -> *mut VirtualDescriptorList {
    Box::into_raw(Box::new(VirtualDescriptorList { items: Vec::new() }))
}

/// Appends a file or directory descriptor to the list. Returns `1` on success, `0` on invalid input.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_descriptor_list_push(
    list: *mut VirtualDescriptorList,
    name_utf8: *const u8,
    name_len: usize,
    size: u64,
    modified_unix_secs: u64,
    has_modified: i32,
    is_directory: i32,
) -> i32 {
    let Some(list) = list.as_mut() else {
        return 0;
    };
    if name_utf8.is_null() || name_len == 0 {
        return 0;
    }
    let Ok(raw_name) = std::str::from_utf8(slice::from_raw_parts(name_utf8, name_len)) else {
        return 0;
    };
    let desc_res = if is_directory != 0 {
        VirtualFileDescriptor::new_directory(raw_name)
    } else if raw_name.contains('/') || raw_name.contains('\\') {
        VirtualFileDescriptor::new_relative_file(raw_name, size)
    } else {
        VirtualFileDescriptor::new(raw_name, size)
    };
    let Ok(mut desc) = desc_res else {
        return 0;
    };
    if has_modified != 0 {
        desc = desc.with_modified_unix_secs(modified_unix_secs);
    }
    list.items.push(desc);
    1
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_descriptor_list_len(
    list: *const VirtualDescriptorList,
) -> usize {
    list.as_ref().map_or(0, |l| l.items.len())
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_descriptor_list_free(
    list: *mut VirtualDescriptorList,
) {
    if !list.is_null() {
        drop(Box::from_raw(list));
    }
}

/// Serializes the descriptor list into Win32 `FILEGROUPDESCRIPTORW` bytes.
/// If `output` is null or `output_cap` is 0, returns the required byte count.
/// Otherwise writes into `output` (if `output_cap >= required`) and returns bytes written, or `0` on error.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_encode_file_group_descriptor_w(
    list: *const VirtualDescriptorList,
    output: *mut u8,
    output_cap: usize,
) -> usize {
    let Some(list) = list.as_ref() else {
        return 0;
    };
    let encoded = serialize_file_group_descriptor_w(&list.items);
    if output.is_null() || output_cap == 0 {
        return encoded.len();
    }
    if output_cap < encoded.len() {
        return 0;
    }
    ptr::copy_nonoverlapping(encoded.as_ptr(), output, encoded.len());
    encoded.len()
}

/// Opens a sliding-window `VirtualFileStream` backed by C ABI range callbacks.
/// Pass `window_bytes == 0` to use the default 8 MiB prefetch window.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_stream_open(
    file_index: usize,
    name_utf8: *const u8,
    name_len: usize,
    size: u64,
    modified_unix_secs: u64,
    has_modified: i32,
    window_bytes: usize,
    read_cb: Option<VirtualRangeReadCallback>,
    cancel_cb: Option<VirtualCancelCallback>,
    user_ctx: *mut c_void,
) -> *mut VirtualFileStream {
    let Some(read_cb) = read_cb else {
        return ptr::null_mut();
    };
    if name_utf8.is_null() || name_len == 0 {
        return ptr::null_mut();
    }
    let Ok(raw_name) = std::str::from_utf8(slice::from_raw_parts(name_utf8, name_len)) else {
        return ptr::null_mut();
    };
    let desc_res = if raw_name.contains('/') || raw_name.contains('\\') {
        VirtualFileDescriptor::new_relative_file(raw_name, size)
    } else {
        VirtualFileDescriptor::new(raw_name, size)
    };
    let Ok(mut desc) = desc_res else {
        return ptr::null_mut();
    };
    if has_modified != 0 {
        desc = desc.with_modified_unix_secs(modified_unix_secs);
    }

    let reader = Arc::new(CallbackRangeReader {
        read_cb,
        cancel_cb,
        user_ctx: user_ctx as usize,
    });
    let effective_window = if window_bytes == 0 {
        DEFAULT_PREFETCH_WINDOW_BYTES
    } else {
        window_bytes
    };
    let stream = VirtualFileStream::with_window(
        file_index,
        desc,
        reader,
        effective_window,
        DEFAULT_CHUNK_BYTES.min(effective_window),
    );
    Box::into_raw(Box::new(stream))
}

/// Reads from a `VirtualFileStream`. Returns `0` on success (`*out_read` updated), negative on error.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_stream_read(
    stream: *mut VirtualFileStream,
    out_buf: *mut u8,
    out_len: usize,
    out_read: *mut usize,
) -> i32 {
    let Some(stream) = stream.as_ref() else {
        return -4;
    };
    if out_read.is_null() || (out_len > 0 && out_buf.is_null()) {
        return -4;
    }
    let dst = if out_len == 0 {
        &mut []
    } else {
        slice::from_raw_parts_mut(out_buf, out_len)
    };
    match stream.read_into(dst) {
        Ok(n) => {
            ptr::write(out_read, n);
            0
        }
        Err(err) => {
            ptr::write(out_read, 0);
            error_to_ffi_code(&err)
        }
    }
}

/// Seeks a `VirtualFileStream` (`origin`: 0 = Start, 1 = Current, 2 = End).
/// Returns `0` on success (`*out_pos` updated), negative on error.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_stream_seek(
    stream: *mut VirtualFileStream,
    offset: i64,
    origin: u32,
    out_pos: *mut u64,
) -> i32 {
    let Some(stream) = stream.as_ref() else {
        return -4;
    };
    let seek_origin = match origin {
        0 => VirtualSeekOrigin::Start,
        1 => VirtualSeekOrigin::Current,
        2 => VirtualSeekOrigin::End,
        _ => return -5,
    };
    match stream.seek(offset, seek_origin) {
        Ok(pos) => {
            if !out_pos.is_null() {
                ptr::write(out_pos, pos);
            }
            0
        }
        Err(err) => error_to_ffi_code(&err),
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_stream_cancel(stream: *mut VirtualFileStream) {
    if let Some(stream) = stream.as_ref() {
        stream.cancel();
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_stream_close(stream: *mut VirtualFileStream) {
    if !stream.is_null() {
        drop(Box::from_raw(stream));
    }
}

/// Returns `1` if the system clipboard currently carries PiuLink's virtual clipboard origin marker.
#[no_mangle]
pub extern "C" fn pl_file_transfer_virtual_clipboard_has_origin() -> i32 {
    i32::from(system_clipboard_has_virtual_origin_marker())
}

/// Places a lazy virtual file payload onto the platform clipboard (Windows OLE STA).
/// Returns null on unsupported platform or error.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_clipboard_place(
    list: *const VirtualDescriptorList,
    read_cb: Option<VirtualRangeReadCallback>,
    cancel_cb: Option<VirtualCancelCallback>,
    user_ctx: *mut c_void,
) -> *mut VirtualClipboardHandle {
    let (Some(list), Some(read_cb)) = (list.as_ref(), read_cb) else {
        return ptr::null_mut();
    };
    let reader = Arc::new(CallbackRangeReader {
        read_cb,
        cancel_cb,
        user_ctx: user_ctx as usize,
    });
    #[cfg(windows)]
    {
        match super::win_ole::place_virtual_files_on_clipboard(list.items.clone(), reader) {
            Ok(session) => Box::into_raw(Box::new(VirtualClipboardHandle { session })),
            Err(_) => ptr::null_mut(),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (list, reader);
        ptr::null_mut()
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_clipboard_is_current(
    handle: *const VirtualClipboardHandle,
) -> i32 {
    let Some(handle) = handle.as_ref() else {
        return 0;
    };
    #[cfg(windows)]
    {
        i32::from(handle.session.is_current())
    }
    #[cfg(not(windows))]
    {
        let _ = handle;
        0
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_clipboard_clear(
    handle: *mut VirtualClipboardHandle,
) -> i32 {
    let Some(handle) = handle.as_mut() else {
        return 0;
    };
    #[cfg(windows)]
    {
        i32::from(handle.session.clear().is_ok())
    }
    #[cfg(not(windows))]
    {
        let _ = handle;
        0
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_clipboard_close(
    handle: *mut VirtualClipboardHandle,
) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}

/// Spawns a non-blocking OLE virtual file drag-out on a dedicated Windows STA thread.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_drag_start(
    list: *const VirtualDescriptorList,
    owner_thread_id: u32,
    read_cb: Option<VirtualRangeReadCallback>,
    cancel_cb: Option<VirtualCancelCallback>,
    user_ctx: *mut c_void,
) -> *mut VirtualDragHandleFfi {
    let (Some(list), Some(read_cb)) = (list.as_ref(), read_cb) else {
        return ptr::null_mut();
    };
    let reader = Arc::new(CallbackRangeReader {
        read_cb,
        cancel_cb,
        user_ctx: user_ctx as usize,
    });
    #[cfg(windows)]
    {
        let owner = (owner_thread_id != 0).then_some(owner_thread_id);
        match super::win_ole::spawn_virtual_file_drag_out(list.items.clone(), reader, owner) {
            Ok(handle) => Box::into_raw(Box::new(VirtualDragHandleFfi { handle })),
            Err(_) => ptr::null_mut(),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (list, owner_thread_id, reader);
        ptr::null_mut()
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_drag_cancel(handle: *mut VirtualDragHandleFfi) {
    #[cfg(windows)]
    if let Some(h) = handle.as_ref() {
        h.handle.cancel();
    }
    #[cfg(not(windows))]
    {
        let _ = handle;
    }
}

/// Non-blocking poll for drag completion.
/// Returns `0` while running, `1` on completion (`*out_outcome`: 1 = DroppedCopy, 2 = Cancelled, 3 = Rejected), `-1` on error.
#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_drag_poll(
    handle: *mut VirtualDragHandleFfi,
    out_outcome: *mut i32,
) -> i32 {
    let Some(h) = handle.as_ref() else {
        return -1;
    };
    #[cfg(windows)]
    {
        match h.handle.try_take_outcome() {
            None => 0,
            Some(Ok(outcome)) => {
                if !out_outcome.is_null() {
                    let code = match outcome {
                        VirtualFileDragOutcome::DroppedCopy => 1,
                        VirtualFileDragOutcome::Cancelled => 2,
                        VirtualFileDragOutcome::Rejected => 3,
                    };
                    ptr::write(out_outcome, code);
                }
                1
            }
            Some(Err(_)) => -1,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (h, out_outcome);
        -1
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_file_transfer_virtual_drag_close(handle: *mut VirtualDragHandleFfi) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}
