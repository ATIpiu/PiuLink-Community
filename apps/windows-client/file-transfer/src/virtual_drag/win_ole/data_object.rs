use std::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::{
        atomic::{fence, AtomicBool, AtomicU32, Ordering},
        Arc, Mutex, Weak,
    },
};

use windows_sys::{
    core::{BOOL, GUID, HRESULT},
    Win32::{
        Foundation::{
            DATA_S_SAMEFORMATETC, DV_E_DVASPECT, DV_E_FORMATETC, DV_E_LINDEX, DV_E_TYMED,
            E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, OLE_E_ADVISENOTSUPPORTED, S_OK,
        },
        System::{
            Com::{
                DATADIR_GET, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
                TYMED_ISTREAM,
            },
            Ole::ReleaseStgMedium,
        },
    },
};

use super::super::{
    validate_virtual_file_descriptors, RangeReader, VirtualFileCancelSignal, VirtualFileDescriptor,
    VirtualFileError,
};
use super::{
    clipboard_formats::{
        build_file_group_descriptor_medium, build_origin_marker_medium,
        clipboard_format_file_contents, clipboard_format_file_descriptor_w,
        clipboard_format_virtual_origin,
    },
    enum_format_etc::create_com_enum_format_etc,
    guid_eq,
    stream::create_com_virtual_file_stream,
    IID_IDATAOBJECT, IID_IDATAOBJECT_ASYNC_CAPABILITY, IID_IUNKNOWN,
};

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

pub(super) struct DataObjectInner {
    files: Arc<[VirtualFileDescriptor]>,
    reader: Arc<dyn RangeReader>,
    cf_descriptor: u16,
    cf_contents: u16,
    cf_origin: u16,
    include_origin_in_enum: bool,
    async_mode: AtomicBool,
    pub(super) in_operation: AtomicBool,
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
pub(super) struct ComDataObjectObj {
    vtable_data_object: *const IDataObjectVtbl,
    vtable_async_cap: *const IDataObjectAsyncCapVtbl,
    ref_count: AtomicU32,
    pub(super) inner: DataObjectInner,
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
