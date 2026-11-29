use std::{ffi::c_void, mem, ptr};
use windows::{
    core::Interface,
    Win32::Graphics::{
        Direct3D11::{ID3D11Texture2D, D3D11_TEXTURE2D_DESC},
        Dxgi::Common::DXGI_FORMAT,
    },
};

type Handle = *mut c_void;
pub(crate) const INVALID: i32 = -1;

// NVENC SDK 13.0, NV_ENC_REGISTER_RESOURCE v5. Both sides check the ABI in
// nv_input.h and below. All reserved fields must be zero for the driver.
#[repr(C)]
pub struct RegisterResource {
    version: u32,
    resource_type: u32,
    width: u32,
    height: u32,
    pitch: u32,
    subresource: u32,
    source: Handle,
    registered: Handle,
    format: u32,
    usage: u32,
    fence: Handle,
    chroma_out: [u32; 2],
    chroma_in: [u32; 2],
    reserved: [u32; 244],
    reserved_ptrs: [Handle; 61],
}

const _: () = {
    assert!(mem::size_of::<RegisterResource>() == if usize::BITS == 64 { 1536 } else { 1280 });
    assert!(mem::offset_of!(RegisterResource, source) == 24);
    assert!(mem::offset_of!(RegisterResource, registered) == 24 + mem::size_of::<Handle>());
    assert!(mem::offset_of!(RegisterResource, format) == 24 + 2 * mem::size_of::<Handle>());
};

type Register = unsafe extern "system" fn(Handle, *mut RegisterResource) -> i32;
#[repr(C)]
pub struct NvSession {
    encoder: Handle,
    register: Option<Register>,
}

pub(crate) enum Input {
    Texture(Handle),
    Cuda { address: usize, pitch: u32 },
}

impl NvSession {
    pub(crate) unsafe fn bind(
        &self,
        input: Input,
        width: u32,
        height: u32,
        format: u32,
    ) -> Result<Handle, i32> {
        let register = self.register.ok_or(INVALID)?;
        if self.encoder.is_null() || width == 0 || height == 0 {
            return Err(INVALID);
        }
        let (resource_type, source, pitch) = match input {
            Input::Texture(texture) => (0, texture, 0),
            Input::Cuda { address, pitch } => {
                let row = width.checked_mul(2).ok_or(INVALID)?;
                if pitch < row || pitch % 4 != 0 {
                    return Err(INVALID);
                }
                (1, address as Handle, pitch)
            }
        };
        if source.is_null() {
            return Err(INVALID);
        }
        // The SDK structure contains only integer fields, pointers and arrays thereof.
        let mut params: RegisterResource = mem::zeroed();
        params.version = 0x7005000d;
        params.resource_type = resource_type;
        params.width = width;
        params.height = height;
        params.format = format;
        params.source = source;
        params.pitch = pitch;
        let status = register(self.encoder, &mut params);
        if status != 0 {
            return Err(status);
        }
        if params.registered.is_null() {
            return Err(INVALID);
        }
        Ok(params.registered)
    }
}

// Existing texture is borrowed. Publish one owned COM reference and one NVENC
// registration only after the driver accepts this exact surface.
#[no_mangle]
pub unsafe extern "C" fn pl_nv_bind_d3d11(
    session: &NvSession,
    device: Handle,
    existing: Handle,
    width: u32,
    height: u32,
    dxgi: DXGI_FORMAT,
    format: u32,
    texture_out: &mut Handle,
    registered_out: &mut Handle,
) -> i32 {
    if !registered_out.is_null() {
        return INVALID;
    }
    *texture_out = ptr::null_mut();
    if device.is_null() || width == 0 || height == 0 {
        return INVALID;
    }
    let reusable = ID3D11Texture2D::from_raw_borrowed(&existing).filter(|t| {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        t.GetDesc(&mut desc);
        desc.Width == width && desc.Height == height && desc.Format == dxgi
    });
    let texture = match reusable {
        Some(texture) => texture.clone(),
        None => {
            let mut raw = ptr::null_mut();
            let status =
                super::windows_video::pl_nv_input_texture(device, width, height, dxgi, &mut raw);
            if status.is_err() {
                return status.0;
            }
            ID3D11Texture2D::from_raw(raw)
        }
    };
    match session.bind(Input::Texture(texture.as_raw()), width, height, format) {
        Ok(handle) => {
            *registered_out = handle;
            *texture_out = texture.into_raw();
            0
        }
        Err(status) => status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    thread_local! {
        static MODE: Cell<i32> = const { Cell::new(0) };
        static CALLS: Cell<u32> = const { Cell::new(0) };
    }
    unsafe extern "system" fn driver(_: Handle, p: *mut RegisterResource) -> i32 {
        CALLS.set(CALLS.get() + 1);
        let p = &mut *p;
        // Report validation errors through normal ABI returns, including in tests.
        if p.version != 0x7005000d
            || p.width != 320
            || p.height != 180
            || p.format != 0x100000
            || p.usage != 0
            || !p.fence.is_null()
            || !p.registered.is_null()
            || p.source.is_null()
            || p.reserved != [0; 244]
            || p.reserved_ptrs.iter().any(|v| !v.is_null())
            || p.pitch < 640
            || p.resource_type != 1
        {
            return 101;
        }
        if MODE.get() != 2 {
            p.registered = 1usize as Handle;
        }
        if MODE.get() == 1 {
            19
        } else {
            0
        }
    }

    #[test]
    fn publishes_only_a_successful_registration() {
        let s = NvSession {
            encoder: 2usize as Handle,
            register: Some(driver),
        };
        let bind = |pitch| unsafe { s.bind(Input::Cuda { address: 1, pitch }, 320, 180, 0x100000) };
        CALLS.set(0);
        for pitch in [0, 636, 641] {
            assert_eq!(bind(pitch), Err(INVALID));
        }
        assert_eq!(CALLS.get(), 0);
        MODE.set(1);
        assert_eq!(bind(768), Err(19)); // driver scribbled a handle before failing
        MODE.set(2);
        assert_eq!(bind(768), Err(INVALID)); // success without an output
        MODE.set(0);
        assert_eq!(bind(768), Ok(1usize as Handle));
    }

    #[test]
    #[ignore = "requires D3D11 and NVIDIA CUDA"]
    fn failed_registration_releases_candidate_and_can_retry() {
        use crate::cuda_interop::{pl_cuda_bind_input, pl_cuda_close, pl_cuda_copy, pl_cuda_open};
        use windows::Win32::Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{D3D11CreateDevice, D3D11_SDK_VERSION},
            Dxgi::Common::DXGI_FORMAT_NV12,
        };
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
            let mut owner = ptr::null_mut();
            let mut ctx = ptr::null_mut();
            assert_eq!(pl_cuda_open(device.as_raw(), &mut owner, &mut ctx), 0);
            let s = NvSession {
                encoder: 2usize as Handle,
                register: Some(driver),
            };
            let (mut texture, mut registered) = (ptr::null_mut(), ptr::null_mut());
            MODE.set(1);
            assert_eq!(
                pl_cuda_bind_input(
                    owner.as_mut(),
                    &s,
                    320,
                    180,
                    0x100000,
                    &mut texture,
                    &mut registered
                ),
                19
            );
            assert!(texture.is_null() && registered.is_null());
            assert_eq!(pl_cuda_copy(owner.as_mut()), INVALID); // allocation rolled back
            MODE.set(0);
            assert_eq!(
                pl_cuda_bind_input(
                    owner.as_mut(),
                    &s,
                    320,
                    180,
                    0x100000,
                    &mut texture,
                    &mut registered
                ),
                0
            );
            assert!(!texture.is_null() && !registered.is_null());
            let calls = CALLS.get();
            let bound_texture = texture;
            assert_eq!(
                pl_cuda_bind_input(
                    owner.as_mut(),
                    &s,
                    854,
                    480,
                    0x100000,
                    &mut texture,
                    &mut registered
                ),
                INVALID
            );
            assert_eq!(CALLS.get(), calls);
            assert_eq!(texture, bound_texture);
            assert_eq!(pl_cuda_close(owner), 0); // fake NVENC registration holds no GPU resources

            unsafe extern "system" fn dx(_: Handle, p: *mut RegisterResource) -> i32 {
                let p = &mut *p;
                if p.resource_type != 0 || p.pitch != 0 || p.format != 1 {
                    return 101;
                }
                p.registered = 1usize as Handle;
                MODE.get()
            }
            let dx_session = NvSession {
                encoder: s.encoder,
                register: Some(dx),
            };
            registered = ptr::null_mut();
            let mut bind = |prev, w, texture: &mut Handle| {
                registered = ptr::null_mut();
                pl_nv_bind_d3d11(
                    &dx_session,
                    device.as_raw(),
                    prev,
                    w,
                    180,
                    DXGI_FORMAT_NV12,
                    1,
                    texture,
                    &mut registered,
                )
            };
            assert_eq!(bind(ptr::null_mut(), 320, &mut texture), 0);
            let original = ID3D11Texture2D::from_raw(texture);
            MODE.set(19);
            assert_eq!(bind(original.as_raw(), 640, &mut texture), 19);
            assert!(texture.is_null());
            MODE.set(0);
            assert_eq!(bind(original.as_raw(), 320, &mut texture), 0);
            assert_eq!(texture, original.as_raw());
            drop(ID3D11Texture2D::from_raw(texture));
        }
    }
}
