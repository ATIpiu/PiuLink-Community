use std::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::{
        atomic::{fence, AtomicU32, Ordering},
        Arc,
    },
};

use windows_sys::{
    core::{GUID, HRESULT},
    Win32::{
        Foundation::{
            E_FAIL, E_NOINTERFACE, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER, FILETIME,
            STG_E_ACCESSDENIED, STG_E_INVALIDFUNCTION, STG_E_INVALIDPOINTER, S_FALSE, S_OK,
        },
        System::Com::{
            CoTaskMemAlloc, STATFLAG_NONAME, STATSTG, STGM_READ, STGTY_STREAM, STREAM_SEEK_CUR,
            STREAM_SEEK_END, STREAM_SEEK_SET,
        },
    },
};

use super::super::{
    map_virtual_file_error_to_hresult_code, unix_secs_to_win32_filetime, RangeReader,
    VirtualFileCancelSignal, VirtualFileDescriptor, VirtualFileStream, VirtualSeekOrigin,
    DEFAULT_CHUNK_BYTES, DEFAULT_PREFETCH_WINDOW_BYTES,
};
use super::{guid_eq, IID_ISEQUENTIALSTREAM, IID_ISTREAM, IID_IUNKNOWN};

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

        let mut offset = 0usize;
        while offset < read_len {
            let chunk_remaining = read_len - offset;
            let mut written_chunk = 0u32;
            let hr = ((*target_vtbl).write)(
                pstm,
                buf.as_ptr().add(offset).cast::<c_void>(),
                chunk_remaining as u32,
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
            if written_chunk == 0 {
                if !pcb_read.is_null() {
                    ptr::write(pcb_read, total_read);
                }
                if !pcb_written.is_null() {
                    ptr::write(pcb_written, total_written);
                }
                return E_FAIL;
            }
            offset = offset.saturating_add(written_chunk as usize);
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
