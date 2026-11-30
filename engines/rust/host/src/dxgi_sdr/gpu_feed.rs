//! Same-adapter desktop snapshots shared by independent D3D11 devices.

use anyhow::{bail, ensure, Context, Result};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows::{
    core::{Error, Interface, PCWSTR},
    Win32::{
        Foundation::{
            DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, S_OK, WAIT_ABANDONED, WAIT_OBJECT_0,
            WAIT_TIMEOUT,
        },
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11CreateDevice, ID3D11Device1, ID3D11DeviceContext, ID3D11Texture2D,
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
                D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION,
            },
            Dxgi::{
                Common::{
                    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM,
                    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                IDXGIAdapter1, IDXGIKeyedMutex, IDXGIResource1, DXGI_SHARED_RESOURCE_READ,
            },
        },
        System::Threading::{
            GetCurrentProcess, OpenProcess, WaitForSingleObject, PROCESS_DUP_HANDLE,
            PROCESS_SYNCHRONIZE,
        },
    },
};

const SHARED_FLAGS: u32 =
    (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0) as u32;
const SHARED_BINDINGS: u32 = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;

fn description(texture: &ID3D11Texture2D) -> Result<D3D11_TEXTURE2D_DESC> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    ensure!(
        (1..=D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION).contains(&desc.Width)
            && (1..=D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION).contains(&desc.Height)
            && desc.ArraySize > 0
            && desc.MipLevels > 0
            && desc.SampleDesc.Count == 1
            && desc.SampleDesc.Quality == 0
            && matches!(
                desc.Format,
                DXGI_FORMAT_B8G8R8A8_UNORM
                    | DXGI_FORMAT_B8G8R8X8_UNORM
                    | DXGI_FORMAT_R8G8B8A8_UNORM
                    | DXGI_FORMAT_R16G16B16A16_FLOAT
            ),
        "unsupported shared capture texture"
    );
    Ok(desc)
}

struct Release<'a>(Option<&'a IDXGIKeyedMutex>);

impl Release<'_> {
    fn finish(mut self) -> windows::core::Result<()> {
        unsafe { self.0.take().unwrap().ReleaseSync(0) }
    }
}

impl Drop for Release<'_> {
    fn drop(&mut self) {
        if let Some(mutex) = self.0.take() {
            let _ = unsafe { mutex.ReleaseSync(0) };
        }
    }
}

fn access<T>(
    mutex: &IDXGIKeyedMutex,
    wait_ms: u32,
    operation: impl FnOnce() -> Result<T>,
) -> Result<Option<T>> {
    // The generated Result<()> erases WAIT_TIMEOUT and WAIT_ABANDONED.
    let status = unsafe { (mutex.vtable().AcquireSync)(mutex.as_raw(), 0, wait_ms) };
    if status.0 == WAIT_TIMEOUT.0 as i32 {
        return Ok(None);
    }
    if status.0 == WAIT_ABANDONED.0 as i32 {
        bail!("shared capture texture was abandoned");
    }
    if status != S_OK {
        return Err(Error::from_hresult(status)).context("acquiring shared capture texture");
    }
    let guard = Release(Some(mutex));
    let result = operation();
    let released = guard.finish().context("releasing shared capture texture");
    let value = result?;
    released?;
    Ok(Some(value))
}

pub(crate) struct Published {
    handle: OwnedHandle,
    texture: ID3D11Texture2D,
    context: ID3D11DeviceContext,
    mutex: IDXGIKeyedMutex,
    desc: D3D11_TEXTURE2D_DESC,
}

impl Published {
    pub(crate) fn new(source: &ID3D11Texture2D) -> Result<Self> {
        let desc = description(source)?;
        let device = unsafe { source.GetDevice() }?;
        let texture = super::gpu::texture(
            &device,
            &D3D11_TEXTURE2D_DESC {
                Width: desc.Width,
                Height: desc.Height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: SHARED_BINDINGS,
                MiscFlags: SHARED_FLAGS,
                ..Default::default()
            },
        )
        .context("allocating shared capture texture")?;
        let resource: IDXGIResource1 = texture.cast()?;
        let handle = unsafe {
            resource.CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, PCWSTR::null())
        }
        .context("creating unnamed capture texture handle")?;
        let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
        Ok(Self {
            handle,
            mutex: texture.cast()?,
            texture,
            context: unsafe { device.GetImmediateContext() }?,
            desc,
        })
    }

    pub(crate) fn handle(&self) -> usize {
        self.handle.as_raw_handle() as usize
    }

    pub(crate) fn publish(
        &self,
        source: &ID3D11Texture2D,
        slice: u32,
        wait_ms: u32,
    ) -> Result<bool> {
        let desc = description(source)?;
        ensure!(
            (desc.Width, desc.Height, desc.Format) == (self.desc.Width, self.desc.Height, self.desc.Format)
                && slice < desc.ArraySize,
            "shared capture source changed"
        );
        let subresource = slice.checked_mul(desc.MipLevels).context("invalid capture subresource")?;
        let result = access(&self.mutex, wait_ms, || {
            unsafe {
                self.context
                    .CopySubresourceRegion(&self.texture, 0, 0, 0, 0, source, subresource, None);
            }
            Ok(())
        })?;
        Ok(result.is_some())
    }
}

pub(crate) struct Reader {
    publisher: OwnedHandle,
    texture: ID3D11Texture2D,
    mutex: IDXGIKeyedMutex,
}

impl Reader {
    pub(crate) fn open(adapter: &IDXGIAdapter1, publisher_pid: u32, handle: usize) -> Result<Self> {
        ensure!(publisher_pid != 0 && handle != 0 && handle != usize::MAX, "invalid capture feed");
        let publisher = unsafe {
            OpenProcess(PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE, false, publisher_pid)
        }
        .context("opening capture publisher")?;
        let publisher = unsafe { OwnedHandle::from_raw_handle(publisher.0) };
        let mut duplicate = HANDLE::default();
        unsafe {
            DuplicateHandle(
                HANDLE(publisher.as_raw_handle()),
                HANDLE(handle as _),
                GetCurrentProcess(),
                &mut duplicate,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .context("duplicating capture texture handle")?;
        let duplicate = unsafe { OwnedHandle::from_raw_handle(duplicate.0) };

        let mut device = None;
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        }
        .context("creating encoder device on capture adapter")?;
        let device: ID3D11Device1 = device.context("missing encoder D3D11 device")?.cast()?;
        let texture: ID3D11Texture2D =
            unsafe { device.OpenSharedResource1(HANDLE(duplicate.as_raw_handle())) }
                .context("opening shared capture texture on encoder device")?;
        let desc = description(&texture)?;
        ensure!(
            desc.ArraySize == 1
                && desc.MipLevels == 1
                && desc.MiscFlags & SHARED_FLAGS == SHARED_FLAGS
                && desc.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 != 0,
            "invalid shared capture texture"
        );
        let reader = Self { publisher, mutex: texture.cast()?, texture };
        reader.ensure_publisher()?;
        Ok(reader)
    }

    pub(crate) fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    fn ensure_publisher(&self) -> Result<()> {
        match unsafe { WaitForSingleObject(HANDLE(self.publisher.as_raw_handle()), 0) } {
            WAIT_TIMEOUT => Ok(()),
            WAIT_OBJECT_0 => bail!("capture publisher exited"),
            _ => Err(Error::from_thread()).context("checking capture publisher"),
        }
    }

    pub(crate) fn read<T>(
        &self,
        wait_ms: u32,
        read: impl FnOnce(&ID3D11Texture2D) -> Result<T>,
    ) -> Result<Option<T>> {
        self.ensure_publisher()?;
        access(&self.mutex, wait_ms, || {
            self.ensure_publisher()?;
            read(&self.texture)
        })
    }
}
