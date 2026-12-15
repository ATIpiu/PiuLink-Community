use std::{
    ffi::c_void,
    ptr,
    sync::atomic::{fence, AtomicU32, AtomicUsize, Ordering},
};

use windows_sys::{
    core::{GUID, HRESULT},
    Win32::{
        Foundation::{E_INVALIDARG, E_NOINTERFACE, E_POINTER, S_FALSE, S_OK},
        System::Com::FORMATETC,
    },
};

use super::{guid_eq, IID_IENUMFORMATETC, IID_IUNKNOWN};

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

pub(super) fn create_com_enum_format_etc(formats: Vec<FORMATETC>, cursor: usize) -> *mut c_void {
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
