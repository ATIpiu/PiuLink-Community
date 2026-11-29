use std::{ffi::c_void, ptr};
use windows::{
    core::Interface,
    Win32::Graphics::{
        Direct3D11::{ID3D11Device, ID3D11Texture2D},
        Dxgi::{Common::DXGI_FORMAT_R16_UINT, IDXGIDevice},
    },
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, GetLastError, HMODULE},
    System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};

type Handle = *mut c_void;
type Status = Result<(), i32>;
const INVALID: i32 = -1;
const UNUSABLE: i32 = -2;

fn check(code: i32) -> Status {
    if code == 0 {
        Ok(())
    } else {
        Err(code)
    }
}

// CUDA_MEMCPY2D v2, from the same ffnvcodec driver ABI as the NVENC adapter.
// CUDA device pointers are pointer-sized on the Windows targets.
#[repr(C)]
#[derive(Default)]
struct Copy2d {
    src_x: usize,
    src_y: usize,
    src_type: u32,
    src_host: Handle,
    src_device: usize,
    src_array: Handle,
    src_pitch: usize,
    dst_x: usize,
    dst_y: usize,
    dst_type: u32,
    dst_host: Handle,
    dst_device: usize,
    dst_array: Handle,
    dst_pitch: usize,
    width_bytes: usize,
    rows: usize,
}

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

macro_rules! cuda_api {
    ($( $field:ident : $symbol:literal ($($arg:ty),*) ),+ $(,)?) => {
        struct Driver {
            _library: Library,
            $( $field: unsafe extern "system" fn($($arg),*) -> i32, )+
        }

        impl Driver {
            unsafe fn load() -> Result<Self, i32> {
                let name: Vec<_> = "nvcuda.dll\0".encode_utf16().collect();
                let module = LoadLibraryExW(name.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
                if module.is_null() { return Err(-(GetLastError() as i32)); }
                let library = Library(module);
                Ok(Self {
                    $( $field: std::mem::transmute::<unsafe extern "system" fn() -> isize,
                        unsafe extern "system" fn($($arg),*) -> i32>(
                        GetProcAddress(module, concat!($symbol, "\0").as_ptr())
                            .ok_or_else(|| -(GetLastError() as i32))?), )+
                    _library: library,
                })
            }
        }
    }
}
cuda_api! {
    init: "cuInit"(u32),
    gpu: "cuD3D11GetDevice"(*mut i32, Handle),
    create: "cuCtxCreate_v2"(*mut Handle, u32, i32),
    destroy: "cuCtxDestroy_v2"(Handle),
    push: "cuCtxPushCurrent_v2"(Handle),
    pop: "cuCtxPopCurrent_v2"(*mut Handle),
    register: "cuGraphicsD3D11RegisterResource"(*mut Handle, Handle, u32),
    unregister: "cuGraphicsUnregisterResource"(Handle),
    alloc: "cuMemAllocPitch_v2"(*mut usize, *mut usize, usize, usize, u32),
    free: "cuMemFree_v2"(usize),
    map: "cuGraphicsMapResources"(u32, *mut Handle, Handle),
    unmap: "cuGraphicsUnmapResources"(u32, *mut Handle, Handle),
    array: "cuGraphicsSubResourceGetMappedArray"(*mut Handle, Handle, u32, u32),
    copy: "cuMemcpy2D_v2"(*const Copy2d),
}

struct Surface {
    texture: ID3D11Texture2D,
    resource: Handle,
    address: usize,
    pitch: u32,
    width: u32,
    rows: u32,
    mapped: bool,
}

pub struct Interop {
    api: Driver,
    ctx: Handle,
    device: ID3D11Device,
    surface: Option<Surface>,
    unusable: bool,
}

impl Interop {
    unsafe fn open(device: &ID3D11Device) -> Result<Self, i32> {
        let dxgi: IDXGIDevice = device.cast().map_err(|e| e.code().0)?;
        let adapter = dxgi.GetAdapter().map_err(|e| e.code().0)?;
        let api = Driver::load()?;
        let mut gpu = 0;
        check((api.init)(0))?;
        check((api.gpu)(&mut gpu, adapter.as_raw()))?;
        let mut ctx = ptr::null_mut();
        check((api.create)(&mut ctx, 4, gpu))?; // CU_CTX_SCHED_BLOCKING_SYNC
        let mut popped = ptr::null_mut();
        if let Err(status) = check((api.pop)(&mut popped)) {
            (api.destroy)(ctx);
            return Err(status);
        }
        Ok(Self {
            api,
            ctx,
            device: device.clone(),
            surface: None,
            unusable: false,
        })
    }

    unsafe fn current(&mut self, action: impl FnOnce(&mut Self) -> Status) -> Status {
        if self.unusable {
            return Err(UNUSABLE);
        }
        check((self.api.push)(self.ctx))?;
        let result = action(self);
        let mut popped = ptr::null_mut();
        let pop = check((self.api.pop)(&mut popped));
        if pop.is_err() || popped != self.ctx {
            self.unusable = true;
            return pop.and(Err(UNUSABLE));
        }
        result
    }

    // NVENC must release its registration before replacing this surface.
    unsafe fn release_surface(&mut self) -> Status {
        if let Some(s) = self.surface.as_mut() {
            if s.mapped {
                check((self.api.unmap)(1, &mut s.resource, ptr::null_mut()))?;
                s.mapped = false;
            }
            if !s.resource.is_null() {
                check((self.api.unregister)(s.resource))?;
                s.resource = ptr::null_mut();
            }
            if s.address != 0 {
                check((self.api.free)(s.address))?;
            }
        }
        self.surface = None;
        Ok(())
    }

    unsafe fn prepare(&mut self, width: u32, height: u32) -> Status {
        let rows = height.checked_mul(3).ok_or(INVALID)?;
        let width_bytes = (width as usize).checked_mul(2).ok_or(INVALID)?;
        if width == 0 || rows == 0 {
            return Err(INVALID);
        }
        if self.surface.as_ref().is_some_and(|s| {
            s.width == width && s.rows == rows && s.address != 0 && !s.resource.is_null()
        }) {
            return Ok(());
        }
        self.release_surface()?;
        let mut raw = ptr::null_mut();
        let status = super::windows_video::pl_nv_input_texture(
            self.device.as_raw(),
            width,
            rows,
            DXGI_FORMAT_R16_UINT,
            &mut raw,
        );
        check(status.0)?;
        let texture = ID3D11Texture2D::from_raw(raw);
        let mut resource = ptr::null_mut();
        check((self.api.register)(&mut resource, texture.as_raw(), 0))?;
        // Retain the COM reference until CUDA unregistration, even on allocation failure.
        self.surface = Some(Surface {
            texture,
            resource,
            address: 0,
            pitch: 0,
            width,
            rows,
            mapped: false,
        });
        let mut address = 0;
        let mut pitch = 0;
        let allocation = check((self.api.alloc)(
            &mut address,
            &mut pitch,
            width_bytes,
            rows as usize,
            16,
        ));
        let s = self.surface.as_mut().unwrap();
        let setup = allocation.and_then(|()| {
            s.address = address;
            s.pitch = u32::try_from(pitch).map_err(|_| INVALID)?;
            Ok(())
        });
        if let Err(status) = setup {
            if self.release_surface().is_err() {
                self.unusable = true;
            }
            return Err(status);
        }
        Ok(())
    }

    unsafe fn transfer(&mut self) -> Status {
        let s = self.surface.as_mut().ok_or(INVALID)?;
        if s.address == 0 || s.resource.is_null() {
            return Err(INVALID);
        }
        check((self.api.map)(1, &mut s.resource, ptr::null_mut()))?;
        s.mapped = true;
        let mut array = ptr::null_mut();
        let copy = check((self.api.array)(&mut array, s.resource, 0, 0)).and_then(|()| {
            check((self.api.copy)(&Copy2d {
                src_type: 3,
                src_array: array, // CU_MEMORYTYPE_ARRAY
                dst_type: 2,
                dst_device: s.address,
                dst_pitch: s.pitch as usize, // CU_MEMORYTYPE_DEVICE
                width_bytes: s.width as usize * 2,
                rows: s.rows as usize,
                ..Default::default()
            }))
        });
        match check((self.api.unmap)(1, &mut s.resource, ptr::null_mut())) {
            Ok(()) => {
                s.mapped = false;
                copy
            }
            Err(status) => {
                self.unusable = true;
                Err(status)
            }
        }
    }

    unsafe fn shutdown(&mut self) -> Status {
        if self.ctx.is_null() {
            return Ok(());
        }
        let mut release = Ok(());
        if self.surface.is_some() {
            release = check((self.api.push)(self.ctx)).and_then(|()| {
                let surface = self.release_surface();
                let mut popped = ptr::null_mut();
                surface.and(check((self.api.pop)(&mut popped)))
            });
        }
        // Destroy also reclaims CUDA resources after an incomplete release.
        // Keep both the driver and the D3D11 texture alive until it returns.
        let destroy = check((self.api.destroy)(self.ctx));
        self.ctx = ptr::null_mut();
        release.and(destroy)
    }
}

impl Drop for Interop {
    fn drop(&mut self) {
        unsafe {
            let _ = self.shutdown();
        }
    }
}

#[repr(C)]
#[derive(Default)]
pub struct View {
    texture: Handle,
    address: usize,
    pitch: u32,
}

#[no_mangle]
pub unsafe extern "C" fn pl_cuda_open(
    device: Handle,
    owner: &mut *mut Interop,
    context: &mut Handle,
) -> i32 {
    *owner = ptr::null_mut();
    *context = ptr::null_mut();
    let Some(device) = ID3D11Device::from_raw_borrowed(&device) else {
        return INVALID;
    };
    match Interop::open(device) {
        Ok(session) => {
            *context = session.ctx;
            *owner = Box::into_raw(Box::new(session));
            0
        }
        Err(status) => status,
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_cuda_prepare(
    owner: Option<&mut Interop>,
    width: u32,
    height: u32,
    view: &mut View,
) -> i32 {
    *view = View::default();
    let Some(owner) = owner else {
        return INVALID;
    };
    if let Err(status) = owner.current(|o| o.prepare(width, height)) {
        return status;
    }
    let s = owner.surface.as_ref().unwrap();
    *view = View {
        texture: s.texture.as_raw(),
        address: s.address,
        pitch: s.pitch,
    };
    0
}

// Returns a borrowed texture; the session cleanup unregisters its NVENC handle
// before Interop releases the CUDA allocation.
#[no_mangle]
pub unsafe extern "C" fn pl_cuda_bind_input(
    owner: Option<&mut Interop>,
    session: &super::nv_input::NvSession,
    width: u32,
    height: u32,
    format: u32,
    texture: &mut Handle,
    registered: &mut Handle,
) -> i32 {
    if !registered.is_null() {
        return INVALID;
    }
    *texture = ptr::null_mut();
    let Some(owner) = owner else {
        return INVALID;
    };
    let mut view = View::default();
    let status = pl_cuda_prepare(Some(owner), width, height, &mut view);
    if status != 0 {
        return status;
    }
    let input = super::nv_input::Input::Cuda {
        address: view.address,
        pitch: view.pitch,
    };
    match session.bind(input, width, height, format) {
        Ok(handle) => {
            *texture = view.texture;
            *registered = handle;
            0
        }
        Err(status) => {
            if owner.current(|o| o.release_surface()).is_err() {
                owner.unusable = true;
            }
            status
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn pl_cuda_copy(owner: Option<&mut Interop>) -> i32 {
    let Some(owner) = owner else {
        return INVALID;
    };
    owner.current(|o| o.transfer()).err().unwrap_or(0)
}

#[no_mangle]
pub unsafe extern "C" fn pl_cuda_close(owner: *mut Interop) -> i32 {
    if owner.is_null() {
        return 0;
    }
    Box::from_raw(owner).shutdown().err().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::{
        Direct3D::D3D_DRIVER_TYPE_HARDWARE,
        Direct3D11::{D3D11CreateDevice, D3D11_SDK_VERSION},
    };

    #[test]
    #[ignore = "requires a D3D11 adapter with NVIDIA CUDA interop"]
    fn gpu_rollback_retry_and_teardown() {
        unsafe extern "system" fn fail_alloc(
            _: *mut usize,
            _: *mut usize,
            _: usize,
            _: usize,
            _: u32,
        ) -> i32 {
            2
        }
        unsafe extern "system" fn fail_copy(_: *const Copy2d) -> i32 {
            11
        }
        unsafe extern "system" fn fail_unmap(_: u32, _: *mut Handle, _: Handle) -> i32 {
            17
        }
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                Default::default(),
                Default::default(),
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
            .unwrap();
            let device = device.unwrap();
            let mut owner = Interop::open(&device).unwrap();
            // Put a different CUDA context on this thread throughout the test.
            let sentinel = Interop::open(&device).unwrap();
            check((sentinel.api.push)(sentinel.ctx)).unwrap();
            let current: unsafe extern "system" fn(*mut Handle) -> i32 = std::mem::transmute(
                GetProcAddress(sentinel.api._library.0, c"cuCtxGetCurrent".as_ptr().cast())
                    .unwrap(),
            );
            let check_stack = || {
                let mut active = ptr::null_mut();
                assert_eq!(current(&mut active), 0);
                assert_eq!(active, sentinel.ctx);
            };
            let mut view = View::default();
            assert_eq!(
                pl_cuda_prepare(Some(&mut owner), 32, u32::MAX, &mut view),
                INVALID
            );
            assert!(view.texture.is_null());
            let alloc = std::mem::replace(&mut owner.api.alloc, fail_alloc);
            assert_eq!(pl_cuda_prepare(Some(&mut owner), 320, 180, &mut view), 2);
            assert!(view.texture.is_null() && owner.surface.is_none());
            check_stack();
            owner.api.alloc = alloc;
            assert_eq!(pl_cuda_prepare(Some(&mut owner), 320, 180, &mut view), 0);
            let previous = view.texture;
            assert_eq!(pl_cuda_prepare(Some(&mut owner), 320, 180, &mut view), 0);
            assert_eq!(view.texture, previous);
            let copy = std::mem::replace(&mut owner.api.copy, fail_copy);
            assert_eq!(pl_cuda_copy(Some(&mut owner)), 11);
            assert!(!owner.surface.as_ref().unwrap().mapped);
            check_stack();
            owner.api.copy = copy;
            assert_eq!(pl_cuda_copy(Some(&mut owner)), 0);
            let unmap = std::mem::replace(&mut owner.api.unmap, fail_unmap);
            assert_eq!(pl_cuda_copy(Some(&mut owner)), 17);
            assert_eq!(pl_cuda_copy(Some(&mut owner)), UNUSABLE);
            assert!(owner.surface.as_ref().unwrap().mapped);
            owner.api.unmap = unmap;
            owner.shutdown().unwrap();
            assert!(owner.surface.is_none());
            check_stack();
            let mut popped = ptr::null_mut();
            check((sentinel.api.pop)(&mut popped)).unwrap();
        }
    }
}
