use std::{
    ffi::c_void,
    ptr,
    sync::{
        atomic::{fence, AtomicBool, AtomicU32, Ordering},
        Arc,
    },
};

use windows_sys::{
    core::{BOOL, GUID, HRESULT},
    Win32::{
        Foundation::{
            DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, E_NOINTERFACE,
            E_POINTER, S_OK,
        },
        System::SystemServices::{MK_LBUTTON, MK_RBUTTON},
    },
};

use super::{guid_eq, IID_IDROPSOURCE, IID_IUNKNOWN};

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

pub(super) struct ComDropSourceHandle {
    pub(super) raw: *mut c_void,
}

impl ComDropSourceHandle {
    pub(super) fn new(cancelled: Arc<AtomicBool>) -> Self {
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
