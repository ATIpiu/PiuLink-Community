#![cfg(windows)]

use std::{
    ffi::c_void,
    marker::PhantomData,
    mem::size_of,
    ptr,
    sync::{
        atomic::{fence, AtomicBool, AtomicU32, AtomicUsize, Ordering},
        mpsc, Arc, Mutex, Weak,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows_sys::{
    core::{BOOL, GUID, HRESULT},
    Win32::{
        Foundation::{
            DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP,
            DRAGDROP_S_USEDEFAULTCURSORS, DV_E_DVASPECT, DV_E_FORMATETC, DV_E_LINDEX, DV_E_TYMED,
            E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, FILETIME, GlobalFree,
            OLE_E_ADVISENOTSUPPORTED, STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION,
            STG_E_INVALIDPOINTER, S_FALSE, S_OK,
        },
        System::{
            Com::{
                CoTaskMemAlloc, DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STATFLAG_NONAME, STATSTG,
                STGMEDIUM, STGMEDIUM_0, STGM_READ, STGTY_STREAM, STREAM_SEEK_CUR, STREAM_SEEK_END,
                STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
            },
            DataExchange::{
                GetClipboardSequenceNumber, IsClipboardFormatAvailable, RegisterClipboardFormatW,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND},
            Ole::{
                DoDragDrop, OleInitialize, OleIsCurrentClipboard, OleSetClipboard, OleUninitialize,
                ReleaseStgMedium, DROPEFFECT_COPY, DROPEFFECT_NONE,
            },
            SystemServices::{MK_LBUTTON, MK_RBUTTON},
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::Shell::{CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW},
    },
};

use super::{
    build_origin_marker_bytes, map_virtual_file_error_to_hresult_code,
    record_virtual_clipboard_sequence, serialize_file_group_descriptor_w,
    unix_secs_to_win32_filetime, validate_virtual_file_descriptors, RangeReader,
    VirtualClipboardWriteGuard, VirtualFileCancelSignal, VirtualFileDescriptor,
    VirtualFileDragOutcome, VirtualFileError, VirtualFileStream, VirtualSeekOrigin,
    DEFAULT_CHUNK_BYTES, DEFAULT_PREFETCH_WINDOW_BYTES, WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT,
};

// Standard COM interface GUIDs.
const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const PM_REMOVE: u32 = 0x0001;
const QS_ALLINPUT: u32 = 0x04FF;
const ASYNC_DROP_PUMP_TIMEOUT: Duration = Duration::from_secs(300);

#[repr(C)]
struct Win32Point {
    x: i32,
    y: i32,
}

#[repr(C)]
struct Win32Msg {
    hwnd: *mut c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Win32Point,
    lprivate: u32,
}

#[link(name = "user32")]
extern "system" {
    fn MsgWaitForMultipleObjects(
        ncount: u32,
        phandles: *const *mut c_void,
        fwaitall: BOOL,
        dwmilliseconds: u32,
        dwwakemask: u32,
    ) -> u32;
    fn PeekMessageW(
        lpmsg: *mut Win32Msg,
        hwnd: *mut c_void,
        wmsgfiltermin: u32,
        wmsgfiltermax: u32,
        wremovemsg: u32,
    ) -> BOOL;
    fn TranslateMessage(lpmsg: *const Win32Msg) -> BOOL;
    fn DispatchMessageW(lpmsg: *const Win32Msg) -> isize;
}
const IID_ISEQUENTIALSTREAM: GUID = GUID::from_u128(0x0c733a30_2a1c_11ce_ade5_00aa0044773d);
const IID_ISTREAM: GUID = GUID::from_u128(0x0000000c_0000_0000_c000_000000000046);
const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);
const IID_IENUMFORMATETC: GUID = GUID::from_u128(0x00000103_0000_0000_c000_000000000046);
const IID_IDROPSOURCE: GUID = GUID::from_u128(0x00000121_0000_0000_c000_000000000046);
const IID_IDATAOBJECT_ASYNC_CAPABILITY: GUID =
    GUID::from_u128(0x3d8b0590_f691_11d2_8ea9_006097df5bd4);

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

// ============================================================================
// Clipboard format registration & origin marker
// ============================================================================

static CF_FILE_DESCRIPTOR_W: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
static CF_FILE_CONTENTS: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
static CF_VIRTUAL_ORIGIN: std::sync::OnceLock<u16> = std::sync::OnceLock::new();

fn cache_registered_format(
    id: u32,
    slot: &'static std::sync::OnceLock<u16>,
    label: &str,
) -> Result<u16, VirtualFileError> {
    if id == 0 || id > u32::from(u16::MAX) {
        return Err(VirtualFileError::Platform {
            reason: format!("RegisterClipboardFormatW failed for {label} (returned {id})"),
        });
    }
    let fmt = id as u16;
    let _ = slot.set(fmt);
    Ok(fmt)
}

pub fn clipboard_format_file_descriptor_w() -> Result<u16, VirtualFileError> {
    if let Some(&cached) = CF_FILE_DESCRIPTOR_W.get() {
        return Ok(cached);
    }
    let id = unsafe { RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) };
    cache_registered_format(id, &CF_FILE_DESCRIPTOR_W, "CFSTR_FILEDESCRIPTORW")
}

pub fn clipboard_format_file_contents() -> Result<u16, VirtualFileError> {
    if let Some(&cached) = CF_FILE_CONTENTS.get() {
        return Ok(cached);
    }
    let id = unsafe { RegisterClipboardFormatW(CFSTR_FILECONTENTS) };
    cache_registered_format(id, &CF_FILE_CONTENTS, "CFSTR_FILECONTENTS")
}

/// Registers and returns the Win32 clipboard format ID for `PiuLinkVirtualClipboardOrigin`.
pub fn clipboard_format_virtual_origin() -> Result<u16, VirtualFileError> {
    if let Some(&cached) = CF_VIRTUAL_ORIGIN.get() {
        return Ok(cached);
    }
    let wide: Vec<u16> = WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let id = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
    cache_registered_format(id, &CF_VIRTUAL_ORIGIN, WIN_VIRTUAL_CLIPBOARD_ORIGIN_FORMAT)
}

/// Lock-free check whether the Windows clipboard currently advertises `PiuLinkVirtualClipboardOrigin`.
pub fn system_clipboard_has_win_virtual_origin() -> bool {
    let Ok(cf) = clipboard_format_virtual_origin() else {
        return false;
    };
    unsafe { IsClipboardFormatAvailable(u32::from(cf)) != 0 }
}

/// Returns the current Windows clipboard change sequence number.
pub fn system_clipboard_sequence_number() -> Option<u64> {
    let seq = unsafe { GetClipboardSequenceNumber() };
    (seq != 0).then_some(u64::from(seq))
}

/// Allocates a moveable zero-initialized `HGLOBAL` `STGMEDIUM` from raw bytes.
fn build_hglobal_medium_from_bytes(bytes: &[u8]) -> Result<STGMEDIUM, HRESULT> {
    let hglobal = unsafe { GlobalAlloc(GHND, bytes.len()) };
    if hglobal.is_null() {
        return Err(E_OUTOFMEMORY);
    }
    let locked = unsafe { GlobalLock(hglobal) }.cast::<u8>();
    if locked.is_null() {
        unsafe {
            let _ = GlobalFree(hglobal);
        }
        return Err(E_OUTOFMEMORY);
    }
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), locked, bytes.len());
        GlobalUnlock(hglobal);
    }
    Ok(STGMEDIUM {
        tymed: TYMED_HGLOBAL as u32,
        u: STGMEDIUM_0 { hGlobal: hglobal },
        pUnkForRelease: ptr::null_mut(),
    })
}

pub(crate) fn build_origin_marker_medium() -> Result<STGMEDIUM, HRESULT> {
    let magic = build_origin_marker_bytes();
    build_hglobal_medium_from_bytes(&magic)
}

pub(crate) fn build_file_group_descriptor_medium(
    files: &[VirtualFileDescriptor],
) -> Result<STGMEDIUM, HRESULT> {
    let bytes = serialize_file_group_descriptor_w(files);
    build_hglobal_medium_from_bytes(&bytes)
}

// ============================================================================
// STA Thread Guard & ThreadInputAttachGuard
// ============================================================================

/// RAII guard for Windows OLE Single-Threaded Apartment (STA).
/// Must be created and dropped on the same interactive STA thread (`!Send`).
pub struct OleStaGuard {
    _not_send: PhantomData<*const ()>,
}

impl OleStaGuard {
    pub fn enter() -> Result<Self, VirtualFileError> {
        let hr = unsafe { OleInitialize(ptr::null()) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                _not_send: PhantomData,
            })
        } else {
            Err(VirtualFileError::Platform {
                reason: format!(
                    "OleInitialize failed (HRESULT=0x{:08X}); must run on an interactive STA thread",
                    hr as u32
                ),
            })
        }
    }
}

impl Drop for OleStaGuard {
    fn drop(&mut self) {
        unsafe {
            OleUninitialize();
        }
    }
}

/// Returns the current Win32 thread ID.
pub fn current_os_thread_id() -> Option<u32> {
    let tid = unsafe { GetCurrentThreadId() };
    (tid != 0).then_some(tid)
}

struct ThreadInputAttachGuard {
    sta_tid: u32,
    owner_tid: u32,
    attached: bool,
}

impl ThreadInputAttachGuard {
    fn try_attach(owner_thread_id: Option<u32>) -> Self {
        let sta_tid = unsafe { GetCurrentThreadId() };
        let Some(owner_tid) = owner_thread_id.filter(|&tid| tid != 0 && tid != sta_tid) else {
            return Self {
                sta_tid,
                owner_tid: 0,
                attached: false,
            };
        };
        let attached = unsafe { AttachThreadInput(sta_tid, owner_tid, 1) } != 0;
        Self {
            sta_tid,
            owner_tid,
            attached,
        }
    }
}

impl Drop for ThreadInputAttachGuard {
    fn drop(&mut self) {
        if self.attached {
            unsafe {
                let _ = AttachThreadInput(self.sta_tid, self.owner_tid, 0);
            }
        }
    }
}

// ============================================================================
// Raw COM IStream wrapper over VirtualFileStream (8 MiB sliding window)
// ============================================================================

#[repr(C)]
struct IStreamVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    read: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> HRESULT,
    write: unsafe extern "system" fn(*mut c_void, *const c_void, u32, *mut u32) -> HRESULT,
    seek: unsafe extern "system" fn(*mut c_void, i64, u32, *mut u64) -> HRESULT,
    set_size: unsafe extern "system" fn(*mut c_void, u64) -> HRESULT,
    copy_to:
        unsafe extern "system" fn(*mut c_void, *mut c_void, u64, *mut u64, *mut u64) -> HRESULT,
    commit: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    revert: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    lock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> HRESULT,
    unlock_region: unsafe extern "system" fn(*mut c_void, u64, u64, u32) -> HRESULT,
    stat: unsafe extern "system" fn(*mut c_void, *mut STATSTG, u32) -> HRESULT,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct ComStreamObj {
    vtable: *const IStreamVtbl,
    ref_count: AtomicU32,
    stream: VirtualFileStream,
}

static COM_STREAM_VTBL: IStreamVtbl = IStreamVtbl {
    query_interface: stream_qi,
    add_ref: stream_add_ref,
    release: stream_release,
    read: stream_read,
    write: stream_write,
    seek: stream_seek,
    set_size: stream_set_size,
    copy_to: stream_copy_to,
    commit: stream_commit,
    revert: stream_revert,
    lock_region: stream_lock_region,
    unlock_region: stream_unlock_region,
    stat: stream_stat,
    clone: stream_clone,
};

/// Creates a raw COM `IStream` pointer (initial refcount = 1) and its lock-free cancel signal.
pub fn create_com_virtual_file_stream(
    file_index: usize,
    descriptor: VirtualFileDescriptor,
    reader: Arc<dyn RangeReader>,
) -> (*mut c_void, Arc<VirtualFileCancelSignal>) {
    let stream = VirtualFileStream::with_window(
        file_index,
        descriptor,
        reader,
        DEFAULT_PREFETCH_WINDOW_BYTES,
        DEFAULT_CHUNK_BYTES,
    );
    let cancel_signal = stream.cancel_signal();
    let obj = Box::new(ComStreamObj {
        vtable: &COM_STREAM_VTBL,
        ref_count: AtomicU32::new(1),
        stream,
    });
    (Box::into_raw(obj).cast::<c_void>(), cancel_signal)
}

unsafe extern "system" fn stream_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if iid.is_null() {
        ptr::write(out, ptr::null_mut());
        return E_POINTER;
    }
    let requested = ptr::read(iid);
    if guid_eq(&requested, &IID_IUNKNOWN)
        || guid_eq(&requested, &IID_ISEQUENTIALSTREAM)
        || guid_eq(&requested, &IID_ISTREAM)
    {
        stream_add_ref(this);
        ptr::write(out, this);
        S_OK
    } else {
        ptr::write(out, ptr::null_mut());
        E_NOINTERFACE
    }
}

unsafe extern "system" fn stream_add_ref(this: *mut c_void) -> u32 {
    let obj = &*(this.cast::<ComStreamObj>());
    obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn stream_release(this: *mut c_void) -> u32 {
    let obj = this.cast::<ComStreamObj>();
    let prev = (*obj).ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        fence(Ordering::Acquire);
        drop(Box::from_raw(obj));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn stream_read(
    this: *mut c_void,
    pv: *mut c_void,
    cb: u32,
    pcb_read: *mut u32,
) -> HRESULT {
    if cb > 0 && pv.is_null() {
        if !pcb_read.is_null() {
            ptr::write(pcb_read, 0);
        }
        return STG_E_INVALIDPOINTER;
    }
    let obj = &*(this.cast::<ComStreamObj>());
    let result = if cb == 0 {
        obj.stream.read_into(&mut [])
    } else {
        let dst = std::slice::from_raw_parts_mut(pv.cast::<u8>(), cb as usize);
        obj.stream.read_into(dst)
    };
    match result {
        Ok(n) => {
            if !pcb_read.is_null() {
                ptr::write(pcb_read, n as u32);
            }
            if n < cb as usize {
                S_FALSE
            } else {
                S_OK
            }
        }
        Err(err) => {
            if !pcb_read.is_null() {
                ptr::write(pcb_read, 0);
            }
            map_virtual_file_error_to_hresult_code(&err)
        }
    }
}

unsafe extern "system" fn stream_write(
    _this: *mut c_void,
    _pv: *const c_void,
    _cb: u32,
    pcb_written: *mut u32,
) -> HRESULT {
    if !pcb_written.is_null() {
        ptr::write(pcb_written, 0);
    }
    STG_E_ACCESSDENIED
}

unsafe extern "system" fn stream_seek(
    this: *mut c_void,
    dlib_move: i64,
    dw_origin: u32,
    plib_new_pos: *mut u64,
) -> HRESULT {
    let origin = if dw_origin == STREAM_SEEK_SET {
        VirtualSeekOrigin::Start
    } else if dw_origin == STREAM_SEEK_CUR {
        VirtualSeekOrigin::Current
    } else if dw_origin == STREAM_SEEK_END {
        VirtualSeekOrigin::End
    } else {
        return STG_E_INVALIDFUNCTION;
    };
    let obj = &*(this.cast::<ComStreamObj>());
    match obj.stream.seek(dlib_move, origin) {
        Ok(pos) => {
            if !plib_new_pos.is_null() {
                ptr::write(plib_new_pos, pos);
            }
            S_OK
        }
        Err(err) => map_virtual_file_error_to_hresult_code(&err),
    }
}

unsafe extern "system" fn stream_set_size(_this: *mut c_void, _lib_new_size: u64) -> HRESULT {
    STG_E_INVALIDFUNCTION
}

unsafe extern "system" fn stream_copy_to(
    this: *mut c_void,
    pstm: *mut c_void,
    cb: u64,
    pcb_read: *mut u64,
    pcb_written: *mut u64,
) -> HRESULT {
    if pstm.is_null() {
        return E_POINTER;
    }
    let obj = &*(this.cast::<ComStreamObj>());
    let target_vtbl = *(pstm.cast::<*const IStreamVtbl>());
    let mut total_read = 0u64;
    let mut total_written = 0u64;
    let mut remaining = cb;
    let mut buf = vec![0u8; DEFAULT_CHUNK_BYTES];

    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let read_len = match obj.stream.read_into(&mut buf[..want]) {
            Ok(n) => n,
            Err(err) => {
                if !pcb_read.is_null() {
                    ptr::write(pcb_read, total_read);
                }
                if !pcb_written.is_null() {
                    ptr::write(pcb_written, total_written);
                }
                return map_virtual_file_error_to_hresult_code(&err);
            }
        };
        if read_len == 0 {
            break;
        }
        total_read = total_read.saturating_add(read_len as u64);
        remaining = remaining.saturating_sub(read_len as u64);

        let mut written_chunk = 0u32;
        let hr = ((*target_vtbl).write)(
            pstm,
            buf.as_ptr().cast::<c_void>(),
            read_len as u32,
            &mut written_chunk,
        );
        total_written = total_written.saturating_add(u64::from(written_chunk));
        if hr < 0 {
            if !pcb_read.is_null() {
                ptr::write(pcb_read, total_read);
            }
            if !pcb_written.is_null() {
                ptr::write(pcb_written, total_written);
            }
            return hr;
        }
    }

    if !pcb_read.is_null() {
        ptr::write(pcb_read, total_read);
    }
    if !pcb_written.is_null() {
        ptr::write(pcb_written, total_written);
    }
    S_OK
}

unsafe extern "system" fn stream_commit(_this: *mut c_void, _grf_commit_flags: u32) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn stream_revert(_this: *mut c_void) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn stream_lock_region(
    _this: *mut c_void,
    _offset: u64,
    _cb: u64,
    _lock_type: u32,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn stream_unlock_region(
    _this: *mut c_void,
    _offset: u64,
    _cb: u64,
    _lock_type: u32,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn stream_stat(
    this: *mut c_void,
    pstatstg: *mut STATSTG,
    grf_stat_flag: u32,
) -> HRESULT {
    if pstatstg.is_null() {
        return E_POINTER;
    }
    let obj = &*(this.cast::<ComStreamObj>());
    let desc = obj.stream.descriptor();
    let mut stat: STATSTG = std::mem::zeroed();
    stat.r#type = STGTY_STREAM as u32;
    stat.cbSize = desc.size;
    stat.grfMode = STGM_READ;
    if let Some(secs) = desc.modified_unix_secs {
        let (low, high) = unix_secs_to_win32_filetime(secs);
        stat.mtime = FILETIME {
            dwLowDateTime: low,
            dwHighDateTime: high,
        };
    }
    if grf_stat_flag != STATFLAG_NONAME as u32 {
        let leaf = desc.name.rsplit(['\\', '/']).next().unwrap_or(&desc.name);
        let utf16: Vec<u16> = leaf.encode_utf16().chain(std::iter::once(0)).collect();
        let byte_len = utf16.len().saturating_mul(size_of::<u16>());
        let raw_mem = CoTaskMemAlloc(byte_len).cast::<u16>();
        if raw_mem.is_null() {
            return E_OUTOFMEMORY;
        }
        ptr::copy_nonoverlapping(utf16.as_ptr(), raw_mem, utf16.len());
        stat.pwcsName = raw_mem;
    }
    ptr::write(pstatstg, stat);
    S_OK
}

unsafe extern "system" fn stream_clone(_this: *mut c_void, ppstm: *mut *mut c_void) -> HRESULT {
    if !ppstm.is_null() {
        ptr::write(ppstm, ptr::null_mut());
    }
    E_NOTIMPL
}

// ============================================================================
// Raw COM IEnumFORMATETC
// ============================================================================

#[repr(C)]
struct IEnumFormatEtcVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut FORMATETC, *mut u32) -> HRESULT,
    skip: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    reset: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct ComEnumFormatEtcObj {
    vtable: *const IEnumFormatEtcVtbl,
    ref_count: AtomicU32,
    formats: Vec<FORMATETC>,
    cursor: AtomicUsize,
}

static COM_ENUM_FORMATETC_VTBL: IEnumFormatEtcVtbl = IEnumFormatEtcVtbl {
    query_interface: enum_qi,
    add_ref: enum_add_ref,
    release: enum_release,
    next: enum_next,
    skip: enum_skip,
    reset: enum_reset,
    clone: enum_clone,
};

fn create_com_enum_format_etc(formats: Vec<FORMATETC>, cursor: usize) -> *mut c_void {
    let obj = Box::new(ComEnumFormatEtcObj {
        vtable: &COM_ENUM_FORMATETC_VTBL,
        ref_count: AtomicU32::new(1),
        formats,
        cursor: AtomicUsize::new(cursor),
    });
    Box::into_raw(obj).cast::<c_void>()
}

unsafe extern "system" fn enum_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if iid.is_null() {
        ptr::write(out, ptr::null_mut());
        return E_POINTER;
    }
    let requested = ptr::read(iid);
    if guid_eq(&requested, &IID_IUNKNOWN) || guid_eq(&requested, &IID_IENUMFORMATETC) {
        enum_add_ref(this);
        ptr::write(out, this);
        S_OK
    } else {
        ptr::write(out, ptr::null_mut());
        E_NOINTERFACE
    }
}

unsafe extern "system" fn enum_add_ref(this: *mut c_void) -> u32 {
    let obj = &*(this.cast::<ComEnumFormatEtcObj>());
    obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn enum_release(this: *mut c_void) -> u32 {
    let obj = this.cast::<ComEnumFormatEtcObj>();
    let prev = (*obj).ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        fence(Ordering::Acquire);
        drop(Box::from_raw(obj));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn enum_next(
    this: *mut c_void,
    celt: u32,
    rgelt: *mut FORMATETC,
    pcelt_fetched: *mut u32,
) -> HRESULT {
    if celt > 0 && rgelt.is_null() {
        return E_INVALIDARG;
    }
    if celt > 1 && pcelt_fetched.is_null() {
        return E_INVALIDARG;
    }
    let obj = &*(this.cast::<ComEnumFormatEtcObj>());
    let (start, to_copy) = loop {
        let cur = obj.cursor.load(Ordering::Acquire);
        let available = obj.formats.len().saturating_sub(cur);
        let step = available.min(celt as usize);
        if obj
            .cursor
            .compare_exchange(cur, cur + step, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            break (cur, step);
        }
    };
    for idx in 0..to_copy {
        ptr::write(rgelt.add(idx), obj.formats[start + idx]);
    }
    if !pcelt_fetched.is_null() {
        ptr::write(pcelt_fetched, to_copy as u32);
    }
    if to_copy == celt as usize {
        S_OK
    } else {
        S_FALSE
    }
}

unsafe extern "system" fn enum_skip(this: *mut c_void, celt: u32) -> HRESULT {
    let obj = &*(this.cast::<ComEnumFormatEtcObj>());
    let overflow = loop {
        let cur = obj.cursor.load(Ordering::Acquire);
        let target = cur.saturating_add(celt as usize);
        let (next, over) = if target > obj.formats.len() {
            (obj.formats.len(), true)
        } else {
            (target, false)
        };
        if obj
            .cursor
            .compare_exchange(cur, next, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            break over;
        }
    };
    if overflow {
        S_FALSE
    } else {
        S_OK
    }
}

unsafe extern "system" fn enum_reset(this: *mut c_void) -> HRESULT {
    let obj = &*(this.cast::<ComEnumFormatEtcObj>());
    obj.cursor.store(0, Ordering::Release);
    S_OK
}

unsafe extern "system" fn enum_clone(this: *mut c_void, ppenum: *mut *mut c_void) -> HRESULT {
    if ppenum.is_null() {
        return E_POINTER;
    }
    let obj = &*(this.cast::<ComEnumFormatEtcObj>());
    let cur = obj.cursor.load(Ordering::Acquire);
    ptr::write(ppenum, create_com_enum_format_etc(obj.formats.clone(), cur));
    S_OK
}

// ============================================================================
// Raw COM Dual-Vtable IDataObject + IDataObjectAsyncCapability
// ============================================================================

#[repr(C)]
struct IDataObjectVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    get_data_here:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    query_get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC) -> HRESULT,
    get_canonical_format_etc:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut FORMATETC) -> HRESULT,
    set_data:
        unsafe extern "system" fn(*mut c_void, *const FORMATETC, *const STGMEDIUM, BOOL) -> HRESULT,
    enum_format_etc: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
    d_advise: unsafe extern "system" fn(
        *mut c_void,
        *const FORMATETC,
        u32,
        *mut c_void,
        *mut u32,
    ) -> HRESULT,
    d_unadvise: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    enum_d_advise: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IDataObjectAsyncCapVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    set_async_mode: unsafe extern "system" fn(*mut c_void, BOOL) -> HRESULT,
    get_async_mode: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    start_operation: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    in_operation: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    end_operation: unsafe extern "system" fn(*mut c_void, HRESULT, *mut c_void, u32) -> HRESULT,
}

struct DataObjectInner {
    files: Arc<[VirtualFileDescriptor]>,
    reader: Arc<dyn RangeReader>,
    cf_descriptor: u16,
    cf_contents: u16,
    cf_origin: u16,
    include_origin_in_enum: bool,
    async_mode: AtomicBool,
    in_operation: AtomicBool,
    active_cancels: Mutex<Vec<Weak<VirtualFileCancelSignal>>>,
}

impl DataObjectInner {
    fn cancel_all_active_streams(&self) {
        let signals: Vec<Arc<VirtualFileCancelSignal>> = {
            let mut guard = self
                .active_cancels
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let upgraded = guard.iter().filter_map(Weak::upgrade).collect();
            guard.clear();
            upgraded
        };
        for sig in signals {
            sig.trigger();
        }
    }

    fn register_stream_cancel(&self, signal: &Arc<VirtualFileCancelSignal>) {
        let mut guard = self
            .active_cancels
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.retain(|w| w.strong_count() > 0);
        guard.push(Arc::downgrade(signal));
    }

    fn supported_formats(&self) -> Vec<FORMATETC> {
        let mut list = vec![
            FORMATETC {
                cfFormat: self.cf_descriptor,
                ptd: ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT,
                lindex: -1,
                tymed: TYMED_HGLOBAL as u32,
            },
            FORMATETC {
                cfFormat: self.cf_contents,
                ptd: ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT,
                lindex: -1,
                tymed: TYMED_ISTREAM as u32,
            },
        ];
        if self.include_origin_in_enum {
            list.push(FORMATETC {
                cfFormat: self.cf_origin,
                ptd: ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT,
                lindex: -1,
                tymed: TYMED_HGLOBAL as u32,
            });
        }
        list
    }
}

#[repr(C)]
struct ComDataObjectObj {
    vtable_data_object: *const IDataObjectVtbl,
    vtable_async_cap: *const IDataObjectAsyncCapVtbl,
    ref_count: AtomicU32,
    inner: DataObjectInner,
}

const _: () = {
    assert!(std::mem::offset_of!(ComDataObjectObj, vtable_data_object) == 0);
    assert!(std::mem::offset_of!(ComDataObjectObj, vtable_async_cap) == size_of::<usize>());
};

static COM_DATA_OBJECT_VTBL: IDataObjectVtbl = IDataObjectVtbl {
    query_interface: data_obj_qi,
    add_ref: data_obj_add_ref,
    release: data_obj_release,
    get_data: data_obj_get_data,
    get_data_here: data_obj_get_data_here,
    query_get_data: data_obj_query_get_data,
    get_canonical_format_etc: data_obj_get_canonical_format_etc,
    set_data: data_obj_set_data,
    enum_format_etc: data_obj_enum_format_etc,
    d_advise: data_obj_d_advise,
    d_unadvise: data_obj_d_unadvise,
    enum_d_advise: data_obj_enum_d_advise,
};

static COM_ASYNC_CAP_VTBL: IDataObjectAsyncCapVtbl = IDataObjectAsyncCapVtbl {
    query_interface: async_cap_qi,
    add_ref: async_cap_add_ref,
    release: async_cap_release,
    set_async_mode: async_cap_set_async_mode,
    get_async_mode: async_cap_get_async_mode,
    start_operation: async_cap_start_operation,
    in_operation: async_cap_in_operation,
    end_operation: async_cap_end_operation,
};

/// Owned RAII handle to a raw COM `IDataObject` pointer (calls `IUnknown::Release` on `Drop`).
pub struct ComDataObjectHandle {
    raw: *mut c_void,
}

impl ComDataObjectHandle {
    pub fn as_raw(&self) -> *mut c_void {
        self.raw
    }

    pub fn is_in_async_operation(&self) -> bool {
        if self.raw.is_null() {
            return false;
        }
        unsafe {
            let obj = &*(self.raw.cast::<ComDataObjectObj>());
            obj.inner.in_operation.load(Ordering::Acquire)
        }
    }
}

impl Drop for ComDataObjectHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                let vtbl = *(self.raw.cast::<*const IDataObjectVtbl>());
                ((*vtbl).release)(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

/// Creates a dual-vtable (`IDataObject` + `IDataObjectAsyncCapability`) COM object for virtual files.
pub fn create_virtual_file_data_object(
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
    include_origin_in_enum: bool,
) -> Result<ComDataObjectHandle, VirtualFileError> {
    let validated = validate_virtual_file_descriptors(&files)?;
    if validated.len() > i32::MAX as usize {
        return Err(VirtualFileError::InvalidFileName {
            raw: String::new(),
            reason: "virtual file count exceeds Win32 lindex limit".to_string(),
        });
    }
    let inner = DataObjectInner {
        files: Arc::from(validated),
        reader,
        cf_descriptor: clipboard_format_file_descriptor_w()?,
        cf_contents: clipboard_format_file_contents()?,
        cf_origin: clipboard_format_virtual_origin()?,
        include_origin_in_enum,
        async_mode: AtomicBool::new(true),
        in_operation: AtomicBool::new(false),
        active_cancels: Mutex::new(Vec::new()),
    };
    let obj = Box::new(ComDataObjectObj {
        vtable_data_object: &COM_DATA_OBJECT_VTBL,
        vtable_async_cap: &COM_ASYNC_CAP_VTBL,
        ref_count: AtomicU32::new(1),
        inner,
    });
    Ok(ComDataObjectHandle {
        raw: Box::into_raw(obj).cast::<c_void>(),
    })
}

#[inline]
unsafe fn async_cap_to_base(this: *mut c_void) -> *mut ComDataObjectObj {
    (this.cast::<usize>()).sub(1).cast::<ComDataObjectObj>()
}

unsafe extern "system" fn data_obj_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if iid.is_null() {
        ptr::write(out, ptr::null_mut());
        return E_POINTER;
    }
    let obj = &*(this.cast::<ComDataObjectObj>());
    let requested = ptr::read(iid);
    if guid_eq(&requested, &IID_IUNKNOWN) || guid_eq(&requested, &IID_IDATAOBJECT) {
        obj.ref_count.fetch_add(1, Ordering::Relaxed);
        ptr::write(out, this);
        S_OK
    } else if guid_eq(&requested, &IID_IDATAOBJECT_ASYNC_CAPABILITY) {
        obj.ref_count.fetch_add(1, Ordering::Relaxed);
        ptr::write(
            out,
            ptr::addr_of!(obj.vtable_async_cap)
                .cast_mut()
                .cast::<c_void>(),
        );
        S_OK
    } else {
        ptr::write(out, ptr::null_mut());
        E_NOINTERFACE
    }
}

unsafe extern "system" fn data_obj_add_ref(this: *mut c_void) -> u32 {
    let obj = &*(this.cast::<ComDataObjectObj>());
    obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn data_obj_release(this: *mut c_void) -> u32 {
    let obj = this.cast::<ComDataObjectObj>();
    let prev = (*obj).ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        fence(Ordering::Acquire);
        (*obj).inner.cancel_all_active_streams();
        drop(Box::from_raw(obj));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn async_cap_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    data_obj_qi(async_cap_to_base(this).cast::<c_void>(), iid, out)
}

unsafe extern "system" fn async_cap_add_ref(this: *mut c_void) -> u32 {
    data_obj_add_ref(async_cap_to_base(this).cast::<c_void>())
}

unsafe extern "system" fn async_cap_release(this: *mut c_void) -> u32 {
    data_obj_release(async_cap_to_base(this).cast::<c_void>())
}

unsafe extern "system" fn async_cap_set_async_mode(this: *mut c_void, f_do_op_async: BOOL) -> HRESULT {
    let obj = &*async_cap_to_base(this);
    obj.inner
        .async_mode
        .store(f_do_op_async != 0, Ordering::Release);
    S_OK
}

unsafe extern "system" fn async_cap_get_async_mode(
    this: *mut c_void,
    pf_is_op_async: *mut BOOL,
) -> HRESULT {
    if pf_is_op_async.is_null() {
        return E_POINTER;
    }
    let obj = &*async_cap_to_base(this);
    ptr::write(
        pf_is_op_async,
        if obj.inner.async_mode.load(Ordering::Acquire) {
            1
        } else {
            0
        },
    );
    S_OK
}

unsafe extern "system" fn async_cap_start_operation(
    this: *mut c_void,
    _pbc_reserved: *mut c_void,
) -> HRESULT {
    let obj = &*async_cap_to_base(this);
    obj.inner.in_operation.store(true, Ordering::Release);
    S_OK
}

unsafe extern "system" fn async_cap_in_operation(
    this: *mut c_void,
    pf_in_async_op: *mut BOOL,
) -> HRESULT {
    if pf_in_async_op.is_null() {
        return E_POINTER;
    }
    let obj = &*async_cap_to_base(this);
    ptr::write(
        pf_in_async_op,
        if obj.inner.in_operation.load(Ordering::Acquire) {
            1
        } else {
            0
        },
    );
    S_OK
}

unsafe extern "system" fn async_cap_end_operation(
    this: *mut c_void,
    hresult: HRESULT,
    _pbc_reserved: *mut c_void,
    _dw_effects: u32,
) -> HRESULT {
    let obj = &*async_cap_to_base(this);
    obj.inner.in_operation.store(false, Ordering::Release);
    if hresult < 0 {
        obj.inner.cancel_all_active_streams();
    }
    S_OK
}

unsafe extern "system" fn data_obj_get_data(
    this: *mut c_void,
    pformatetc_in: *const FORMATETC,
    pmedium: *mut STGMEDIUM,
) -> HRESULT {
    if pformatetc_in.is_null() || pmedium.is_null() {
        return E_INVALIDARG;
    }
    ptr::write(pmedium, std::mem::zeroed());
    let obj = &*(this.cast::<ComDataObjectObj>());
    let inner = &obj.inner;
    let fmt = ptr::read(pformatetc_in);

    if fmt.dwAspect != DVASPECT_CONTENT {
        return DV_E_DVASPECT;
    }

    if fmt.cfFormat == inner.cf_descriptor {
        if fmt.lindex != -1 {
            return DV_E_LINDEX;
        }
        if (fmt.tymed & (TYMED_HGLOBAL as u32)) == 0 {
            return DV_E_TYMED;
        }
        return match build_file_group_descriptor_medium(&inner.files) {
            Ok(med) => {
                ptr::write(pmedium, med);
                S_OK
            }
            Err(hr) => hr,
        };
    }

    if fmt.cfFormat == inner.cf_origin {
        if fmt.lindex != -1 {
            return DV_E_LINDEX;
        }
        if (fmt.tymed & (TYMED_HGLOBAL as u32)) == 0 {
            return DV_E_TYMED;
        }
        return match build_origin_marker_medium() {
            Ok(med) => {
                ptr::write(pmedium, med);
                S_OK
            }
            Err(hr) => hr,
        };
    }

    if fmt.cfFormat == inner.cf_contents {
        if (fmt.tymed & (TYMED_ISTREAM as u32)) == 0 {
            return DV_E_TYMED;
        }
        if fmt.lindex < 0 || (fmt.lindex as usize) >= inner.files.len() {
            return DV_E_LINDEX;
        }
        let file_index = fmt.lindex as usize;
        if inner.files[file_index].is_directory() {
            return DV_E_LINDEX;
        }
        let (stream_ptr, cancel_sig) = create_com_virtual_file_stream(
            file_index,
            inner.files[file_index].clone(),
            Arc::clone(&inner.reader),
        );
        inner.register_stream_cancel(&cancel_sig);
        ptr::write(
            pmedium,
            STGMEDIUM {
                tymed: TYMED_ISTREAM as u32,
                u: STGMEDIUM_0 { pstm: stream_ptr },
                pUnkForRelease: ptr::null_mut(),
            },
        );
        return S_OK;
    }

    DV_E_FORMATETC
}

unsafe extern "system" fn data_obj_get_data_here(
    _this: *mut c_void,
    _pformatetc: *const FORMATETC,
    _pmedium: *mut STGMEDIUM,
) -> HRESULT {
    E_NOTIMPL
}

unsafe extern "system" fn data_obj_query_get_data(
    this: *mut c_void,
    pformatetc: *const FORMATETC,
) -> HRESULT {
    if pformatetc.is_null() {
        return E_INVALIDARG;
    }
    let obj = &*(this.cast::<ComDataObjectObj>());
    let inner = &obj.inner;
    let fmt = ptr::read(pformatetc);

    if fmt.dwAspect != DVASPECT_CONTENT {
        return DV_E_DVASPECT;
    }
    if fmt.cfFormat == inner.cf_descriptor || fmt.cfFormat == inner.cf_origin {
        if fmt.lindex != -1 {
            return DV_E_LINDEX;
        }
        if (fmt.tymed & (TYMED_HGLOBAL as u32)) == 0 {
            return DV_E_TYMED;
        }
        return S_OK;
    }
    if fmt.cfFormat == inner.cf_contents {
        if (fmt.tymed & (TYMED_ISTREAM as u32)) == 0 {
            return DV_E_TYMED;
        }
        if fmt.lindex == -1 {
            return S_OK;
        }
        if fmt.lindex >= 0 {
            if let Some(desc) = inner.files.get(fmt.lindex as usize) {
                if !desc.is_directory() {
                    return S_OK;
                }
            }
        }
        return DV_E_LINDEX;
    }
    DV_E_FORMATETC
}

unsafe extern "system" fn data_obj_get_canonical_format_etc(
    _this: *mut c_void,
    pformatetc_in: *const FORMATETC,
    pformatetc_out: *mut FORMATETC,
) -> HRESULT {
    if pformatetc_in.is_null() || pformatetc_out.is_null() {
        return E_INVALIDARG;
    }
    let mut canonical = ptr::read(pformatetc_in);
    canonical.ptd = ptr::null_mut();
    ptr::write(pformatetc_out, canonical);
    DATA_S_SAMEFORMATETC
}

unsafe extern "system" fn data_obj_set_data(
    _this: *mut c_void,
    pformatetc: *const FORMATETC,
    pmedium: *const STGMEDIUM,
    f_release: BOOL,
) -> HRESULT {
    if pformatetc.is_null() || pmedium.is_null() {
        return E_INVALIDARG;
    }
    if f_release != 0 {
        ReleaseStgMedium(pmedium.cast_mut());
    }
    S_OK
}

unsafe extern "system" fn data_obj_enum_format_etc(
    this: *mut c_void,
    dw_direction: u32,
    ppenum: *mut *mut c_void,
) -> HRESULT {
    if ppenum.is_null() {
        return E_POINTER;
    }
    if dw_direction != DATADIR_GET as u32 {
        ptr::write(ppenum, ptr::null_mut());
        return E_NOTIMPL;
    }
    let obj = &*(this.cast::<ComDataObjectObj>());
    ptr::write(
        ppenum,
        create_com_enum_format_etc(obj.inner.supported_formats(), 0),
    );
    S_OK
}

unsafe extern "system" fn data_obj_d_advise(
    _this: *mut c_void,
    _pformatetc: *const FORMATETC,
    _advf: u32,
    _padvsink: *mut c_void,
    _pdw_connection: *mut u32,
) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn data_obj_d_unadvise(_this: *mut c_void, _dw_connection: u32) -> HRESULT {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn data_obj_enum_d_advise(
    _this: *mut c_void,
    ppenum: *mut *mut c_void,
) -> HRESULT {
    if !ppenum.is_null() {
        ptr::write(ppenum, ptr::null_mut());
    }
    OLE_E_ADVISENOTSUPPORTED
}

// ============================================================================
// Raw COM IDropSource for DoDragDrop
// ============================================================================

#[repr(C)]
struct IDropSourceVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    query_continue_drag: unsafe extern "system" fn(*mut c_void, BOOL, u32) -> HRESULT,
    give_feedback: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
}

#[repr(C)]
struct ComDropSourceObj {
    vtable: *const IDropSourceVtbl,
    ref_count: AtomicU32,
    cancelled: Arc<AtomicBool>,
}

static COM_DROP_SOURCE_VTBL: IDropSourceVtbl = IDropSourceVtbl {
    query_interface: drop_src_qi,
    add_ref: drop_src_add_ref,
    release: drop_src_release,
    query_continue_drag: drop_src_query_continue_drag,
    give_feedback: drop_src_give_feedback,
};

struct ComDropSourceHandle {
    raw: *mut c_void,
}

impl ComDropSourceHandle {
    fn new(cancelled: Arc<AtomicBool>) -> Self {
        let obj = Box::new(ComDropSourceObj {
            vtable: &COM_DROP_SOURCE_VTBL,
            ref_count: AtomicU32::new(1),
            cancelled,
        });
        Self {
            raw: Box::into_raw(obj).cast::<c_void>(),
        }
    }
}

impl Drop for ComDropSourceHandle {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe {
                let vtbl = *(self.raw.cast::<*const IDropSourceVtbl>());
                ((*vtbl).release)(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

unsafe extern "system" fn drop_src_qi(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    if iid.is_null() {
        ptr::write(out, ptr::null_mut());
        return E_POINTER;
    }
    let requested = ptr::read(iid);
    if guid_eq(&requested, &IID_IUNKNOWN) || guid_eq(&requested, &IID_IDROPSOURCE) {
        drop_src_add_ref(this);
        ptr::write(out, this);
        S_OK
    } else {
        ptr::write(out, ptr::null_mut());
        E_NOINTERFACE
    }
}

unsafe extern "system" fn drop_src_add_ref(this: *mut c_void) -> u32 {
    let obj = &*(this.cast::<ComDropSourceObj>());
    obj.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn drop_src_release(this: *mut c_void) -> u32 {
    let obj = this.cast::<ComDropSourceObj>();
    let prev = (*obj).ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        fence(Ordering::Acquire);
        drop(Box::from_raw(obj));
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn drop_src_query_continue_drag(
    this: *mut c_void,
    f_escape_pressed: BOOL,
    grf_key_state: u32,
) -> HRESULT {
    let obj = &*(this.cast::<ComDropSourceObj>());
    if f_escape_pressed != 0
        || (grf_key_state & MK_RBUTTON) != 0
        || obj.cancelled.load(Ordering::Acquire)
    {
        obj.cancelled.store(true, Ordering::Release);
        return DRAGDROP_S_CANCEL;
    }
    if (grf_key_state & MK_LBUTTON) == 0 {
        return DRAGDROP_S_DROP;
    }
    S_OK
}

unsafe extern "system" fn drop_src_give_feedback(_this: *mut c_void, _dw_effect: u32) -> HRESULT {
    DRAGDROP_S_USEDEFAULTCURSORS
}

// ============================================================================
// VirtualFileClipboardSession & DoDragDrop STA launcher
// ============================================================================

/// Active Windows OLE virtual file clipboard session (`!Send`, bound to its STA thread).
pub struct VirtualFileClipboardSession {
    data_object: ComDataObjectHandle,
    cleared: bool,
    sequence_after_place: Option<u64>,
    _sta_guard: OleStaGuard,
}

impl VirtualFileClipboardSession {
    pub fn clipboard_sequence_after_place(&self) -> Option<u64> {
        self.sequence_after_place
    }

    pub fn is_current(&self) -> bool {
        if self.cleared {
            return false;
        }
        if let (Some(our_seq), Some(cur_seq)) =
            (self.sequence_after_place, system_clipboard_sequence_number())
        {
            if our_seq != cur_seq {
                return false;
            }
        }
        let hr = unsafe { OleIsCurrentClipboard(self.data_object.as_raw()) };
        hr == S_OK && system_clipboard_has_win_virtual_origin()
    }

    pub fn clear(&mut self) -> Result<(), VirtualFileError> {
        if self.cleared {
            return Ok(());
        }
        if self.is_current() {
            let _write_guard = VirtualClipboardWriteGuard::enter();
            let hr = unsafe { OleSetClipboard(ptr::null_mut()) };
            if hr < 0 {
                return Err(VirtualFileError::Platform {
                    reason: format!("OleSetClipboard(NULL) failed (HRESULT=0x{:08X})", hr as u32),
                });
            }
            if let Some(seq) = system_clipboard_sequence_number() {
                record_virtual_clipboard_sequence(seq);
            }
        }
        self.cleared = true;
        Ok(())
    }

    pub fn data_object_raw(&self) -> *mut c_void {
        self.data_object.as_raw()
    }
}

impl Drop for VirtualFileClipboardSession {
    fn drop(&mut self) {
        let _ = self.clear();
    }
}

/// Places a lazy virtual file `IDataObject` onto the Windows OLE clipboard on the current STA thread.
pub fn place_virtual_files_on_clipboard(
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
) -> Result<VirtualFileClipboardSession, VirtualFileError> {
    let sta_guard = OleStaGuard::enter()?;
    let data_object = create_virtual_file_data_object(files, reader, true)?;
    let _write_guard = VirtualClipboardWriteGuard::enter();
    let hr = unsafe { OleSetClipboard(data_object.as_raw()) };
    if hr < 0 {
        return Err(VirtualFileError::Platform {
            reason: format!("OleSetClipboard failed (HRESULT=0x{:08X})", hr as u32),
        });
    }
    let sequence_after_place = system_clipboard_sequence_number();
    if let Some(seq) = sequence_after_place {
        record_virtual_clipboard_sequence(seq);
    }
    Ok(VirtualFileClipboardSession {
        data_object,
        cleared: false,
        sequence_after_place,
        _sta_guard: sta_guard,
    })
}

/// Pumps the current STA message loop until `IDataObjectAsyncCapability::EndOperation`
/// clears `in_operation`, cancellation is requested, or the safety timeout expires.
fn pump_async_operation_until_done(
    data_object: &ComDataObjectHandle,
    cancelled: &AtomicBool,
    timeout: Duration,
) {
    let started = Instant::now();
    while data_object.is_in_async_operation() {
        if cancelled.load(Ordering::Acquire) || started.elapsed() >= timeout {
            break;
        }
        unsafe {
            let mut msg: Win32Msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !data_object.is_in_async_operation()
            || cancelled.load(Ordering::Acquire)
            || started.elapsed() >= timeout
        {
            break;
        }
        let remaining_ms = timeout
            .saturating_sub(started.elapsed())
            .min(Duration::from_millis(25))
            .as_millis() as u32;
        if remaining_ms == 0 {
            break;
        }
        unsafe {
            MsgWaitForMultipleObjects(0, ptr::null(), 0, remaining_ms, QS_ALLINPUT);
        }
    }
}

/// Runs a modal OLE `DoDragDrop` loop on the current STA thread.
pub fn begin_virtual_file_drag_out(
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
    cancel_flag: Option<Arc<AtomicBool>>,
) -> Result<VirtualFileDragOutcome, VirtualFileError> {
    let _sta_guard = OleStaGuard::enter()?;
    let file_count = files.len();
    let data_object = create_virtual_file_data_object(files, Arc::clone(&reader), false)?;
    let cancelled = cancel_flag.unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    let cancelled_for_pump = Arc::clone(&cancelled);
    let drop_source = ComDropSourceHandle::new(cancelled);
    let mut final_effect: u32 = DROPEFFECT_NONE;

    let hr = unsafe {
        DoDragDrop(
            data_object.as_raw(),
            drop_source.raw,
            DROPEFFECT_COPY,
            &mut final_effect,
        )
    };

    if hr == DRAGDROP_S_DROP {
        if data_object.is_in_async_operation() {
            pump_async_operation_until_done(
                &data_object,
                &cancelled_for_pump,
                ASYNC_DROP_PUMP_TIMEOUT,
            );
            if cancelled_for_pump.load(Ordering::Acquire) {
                for idx in 0..file_count {
                    reader.cancel(idx);
                }
            }
        }
        return Ok(if final_effect != DROPEFFECT_NONE {
            VirtualFileDragOutcome::DroppedCopy
        } else {
            VirtualFileDragOutcome::Rejected
        });
    }
    if hr == DRAGDROP_S_CANCEL {
        for idx in 0..file_count {
            reader.cancel(idx);
        }
        return Ok(VirtualFileDragOutcome::Cancelled);
    }

    Err(VirtualFileError::Platform {
        reason: format!("DoDragDrop failed (HRESULT=0x{:08X})", hr as u32),
    })
}

/// Non-blocking handle for an OLE drag-out operation running on a dedicated STA thread.
pub struct VirtualFileDragHandle {
    cancel_flag: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    result_rx: Mutex<Option<mpsc::Receiver<Result<VirtualFileDragOutcome, VirtualFileError>>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl VirtualFileDragHandle {
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
    }

    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }

    pub fn try_take_outcome(&self) -> Option<Result<VirtualFileDragOutcome, VirtualFileError>> {
        let mut rx_guard = self.result_rx.lock().ok()?;
        let rx = rx_guard.as_ref()?;
        match rx.try_recv() {
            Ok(outcome) => {
                *rx_guard = None;
                drop(rx_guard);
                self.join_if_finished();
                Some(outcome)
            }
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                *rx_guard = None;
                Some(Err(VirtualFileError::Platform {
                    reason: "dedicated OLE STA drag thread exited unexpectedly".to_string(),
                }))
            }
        }
    }

    pub fn wait_outcome(self) -> Result<VirtualFileDragOutcome, VirtualFileError> {
        let rx = self
            .result_rx
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .ok_or_else(|| VirtualFileError::Platform {
                reason: "drag outcome already consumed".to_string(),
            })?;
        let outcome = rx.recv().map_err(|_| VirtualFileError::Platform {
            reason: "failed waiting for OLE STA drag thread".to_string(),
        })?;
        if let Ok(mut g) = self.thread.lock() {
            if let Some(handle) = g.take() {
                let _ = handle.join();
            }
        }
        outcome
    }

    fn join_if_finished(&self) {
        if !self.is_finished() {
            return;
        }
        if let Ok(mut g) = self.thread.lock() {
            if let Some(handle) = g.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for VirtualFileDragHandle {
    fn drop(&mut self) {
        self.cancel();
        self.join_if_finished();
    }
}

/// Spawns `DoDragDrop` on a dedicated Windows STA thread so the UI thread never blocks.
pub fn spawn_virtual_file_drag_out(
    files: Vec<VirtualFileDescriptor>,
    reader: Arc<dyn RangeReader>,
    owner_thread_id: Option<u32>,
) -> Result<VirtualFileDragHandle, VirtualFileError> {
    let validated = validate_virtual_file_descriptors(&files)?;
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();

    let thread_cancel = Arc::clone(&cancel_flag);
    let thread_finished = Arc::clone(&finished);
    let handle = thread::Builder::new()
        .name("piulink-ole-drag-sta".to_string())
        .spawn(move || {
            let _attach_guard = ThreadInputAttachGuard::try_attach(owner_thread_id);
            let outcome = begin_virtual_file_drag_out(validated, reader, Some(thread_cancel));
            thread_finished.store(true, Ordering::SeqCst);
            let _ = tx.send(outcome);
        })
        .map_err(|err| VirtualFileError::Platform {
            reason: format!("failed to spawn OLE STA drag thread: {err}"),
        })?;

    Ok(VirtualFileDragHandle {
        cancel_flag,
        finished,
        result_rx: Mutex::new(Some(rx)),
        thread: Mutex::new(Some(handle)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyReader;
    impl RangeReader for DummyReader {
        fn read_range(
            &self,
            _file_index: usize,
            _offset: u64,
            _length: usize,
        ) -> Result<Vec<u8>, VirtualFileError> {
            Ok(vec![])
        }

        fn cancel(&self, _file_index: usize) {}
    }

    #[test]
    fn pump_async_operation_waits_until_end_operation_clears_in_operation() {
        let _sta = OleStaGuard::enter().unwrap();
        let files = vec![VirtualFileDescriptor {
            name: "demo.txt".to_string(),
            size: 16,
            mime_type: None,
            modified_unix_secs: None,
        }];
        let data_object =
            create_virtual_file_data_object(files, Arc::new(DummyReader), false).unwrap();
        let raw_obj = data_object.as_raw() as usize;
        unsafe {
            let obj = &*(raw_obj as *const ComDataObjectObj);
            obj.inner.in_operation.store(true, Ordering::Release);
        }
        assert!(data_object.is_in_async_operation());

        let closer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(40));
            unsafe {
                let obj = &*(raw_obj as *const ComDataObjectObj);
                obj.inner.in_operation.store(false, Ordering::Release);
            }
        });
        let cancelled = AtomicBool::new(false);
        let started = Instant::now();
        pump_async_operation_until_done(&data_object, &cancelled, Duration::from_secs(2));
        let elapsed = started.elapsed();
        closer.join().unwrap();

        assert!(!data_object.is_in_async_operation());
        assert!(elapsed >= Duration::from_millis(30));
        assert!(elapsed < Duration::from_secs(1));
    }
}
