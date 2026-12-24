use crate::decode::{Aperture, Codec, PixelFormat};
use std::{
    ptr, slice,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
};
use windows::{
    core::{Error, Interface, Result, HRESULT},
    Win32::{
        Foundation::{E_UNEXPECTED, HMODULE, HWND, LUID},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN},
            Direct3D11::*,
            Dxgi::{
                Common::DXGI_FORMAT, CreateDXGIFactory1, IDXGIAdapter, IDXGIAdapter1, IDXGIDevice,
                IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_DEVICE_HUNG,
                DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
                DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_ERROR_WAS_STILL_DRAWING,
            },
        },
        Media::MediaFoundation::{
            IMFDXGIBuffer, IMFDXGIDeviceManager, IMFTransform, MFCreateDXGIDeviceManager,
            D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN10_444, D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN_444,
            MFT_MESSAGE_SET_D3D_MANAGER, MF_E_UNSUPPORTED_D3D_TYPE, MF_SA_D3D11_AWARE,
        },
    },
};

const GPU_POOL_MAX_SLOTS: usize = 8;
const GPU_POOL_HARD_CAP: usize = 16;

static SHARED_DEVICE_EPOCH: AtomicU64 = AtomicU64::new(1);
static PREFERRED_ADAPTER_LUID: Mutex<Option<(i32, u32)>> = Mutex::new(None);

pub(crate) fn shared_device_epoch() -> u64 {
    SHARED_DEVICE_EPOCH.load(Ordering::Acquire)
}

pub(crate) fn is_device_lost_error(hr: HRESULT) -> bool {
    matches!(
        hr,
        DXGI_ERROR_DEVICE_REMOVED
            | DXGI_ERROR_DEVICE_RESET
            | DXGI_ERROR_DEVICE_HUNG
            | DXGI_ERROR_DRIVER_INTERNAL_ERROR
    )
}

pub(crate) fn is_gpu_pool_busy_error(hr: HRESULT) -> bool {
    hr == DXGI_ERROR_WAS_STILL_DRAWING
}

pub(crate) fn set_preferred_monitor_for_window(window: HWND) {
    if window.0.is_null() {
        return;
    }
    let monitor = unsafe {
        windows_sys::Win32::Graphics::Gdi::MonitorFromWindow(
            window.0 as _,
            windows_sys::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
        )
    };
    if monitor.is_null() {
        return;
    }
    if let Some(luid) = find_adapter_luid_for_monitor(monitor as usize) {
        let mut slot = PREFERRED_ADAPTER_LUID
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let changed = *slot != Some(luid);
        *slot = Some(luid);
        drop(slot);
        if changed {
            if let Ok(mut shared) = shared_device_slot().lock() {
                let cached_luid = shared.as_ref().and_then(|e| adapter_luid_of_device(&e.device));
                if cached_luid != Some(luid) {
                    *shared = None;
                    SHARED_DEVICE_EPOCH.fetch_add(1, Ordering::AcqRel);
                }
            }
        }
    }
}

fn find_adapter_luid_for_monitor(target_monitor: usize) -> Option<(i32, u32)> {
    unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory1>().ok()?;
        let mut index = 0;
        while let Ok(adapter1) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(desc) = adapter1.GetDesc1() else {
                continue;
            };
            if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
                continue;
            }
            let mut out_idx = 0;
            while let Ok(output) = adapter1.EnumOutputs(out_idx) {
                out_idx += 1;
                if let Ok(out_desc) = output.GetDesc() {
                    if out_desc.Monitor.0 as usize == target_monitor {
                        return Some((desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart));
                    }
                }
            }
        }
    }
    None
}

fn adapter_luid_of_device(device: &ID3D11Device) -> Option<(i32, u32)> {
    unsafe {
        let dxgi: IDXGIDevice = device.cast().ok()?;
        let adapter: IDXGIAdapter = dxgi.GetAdapter().ok()?;
        let adapter1: IDXGIAdapter1 = adapter.cast().ok()?;
        let desc = adapter1.GetDesc1().ok()?;
        Some((desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart))
    }
}

fn luid_key(luid: LUID) -> (i32, u32) {
    (luid.HighPart, luid.LowPart)
}

/// A decoded NV12/P010 video frame resident in GPU VRAM.
///
/// The backing texture is owned by the shared `ID3D11Device` with
/// `D3D11_BIND_SHADER_RESOURCE` and no CPU readback staging copy.
/// Holding `token` prevents the decoder ring buffer from overwriting this
/// texture while the present thread is still sampling it.
#[derive(Clone)]
pub struct GpuFrame {
    device: ID3D11Device,
    texture: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    _token: Arc<()>,
}

// Safety: ID3D11Device/ID3D11Texture2D are COM thread-safe when the shared
// device has ID3D11Multithread::SetMultithreadProtected(true) enabled.
unsafe impl Send for GpuFrame {}
unsafe impl Sync for GpuFrame {}

impl GpuFrame {
    pub(crate) fn device_raw(&self) -> usize {
        self.device.as_raw() as usize
    }

    pub(crate) fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    pub(crate) fn format(&self) -> windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT {
        self.format
    }
}

struct GpuPoolSlot {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    token: Arc<()>,
}

struct SharedDeviceEntry {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    context_lock: Option<Arc<Mutex<()>>>,
    epoch: u64,
}

unsafe impl Send for SharedDeviceEntry {}

static SHARED_DEVICE: OnceLock<Mutex<Option<SharedDeviceEntry>>> = OnceLock::new();

fn shared_device_slot() -> &'static Mutex<Option<SharedDeviceEntry>> {
    SHARED_DEVICE.get_or_init(|| Mutex::new(None))
}

pub(crate) fn clear_shared_device_if(device: &ID3D11Device) {
    let mut guard = shared_device_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if guard
        .as_ref()
        .is_some_and(|entry| entry.device.as_raw() == device.as_raw())
    {
        *guard = None;
        SHARED_DEVICE_EPOCH.fetch_add(1, Ordering::AcqRel);
    }
}

pub(crate) fn check_and_clear_device_lost(device: &ID3D11Device, hr: HRESULT) -> bool {
    let removed = unsafe { device.GetDeviceRemovedReason().is_err() };
    if removed || is_device_lost_error(hr) {
        clear_shared_device_if(device);
        true
    } else {
        false
    }
}

fn get_cached_shared_device_entry() -> Option<(ID3D11Device, ID3D11DeviceContext, Option<Arc<Mutex<()>>>, u64)> {
    let mut guard = shared_device_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let healthy = guard
        .as_ref()
        .is_some_and(|e| unsafe { e.device.GetDeviceRemovedReason().is_ok() });
    if !healthy {
        if guard.is_some() {
            *guard = None;
            SHARED_DEVICE_EPOCH.fetch_add(1, Ordering::AcqRel);
        }
        return None;
    }
    guard.as_ref().map(|e| {
        (
            e.device.clone(),
            e.context.clone(),
            e.context_lock.clone(),
            e.epoch,
        )
    })
}

fn cache_shared_device(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    context_lock: Option<Arc<Mutex<()>>>,
) -> u64 {
    let mut guard = shared_device_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.as_ref() {
        if existing.device.as_raw() == device.as_raw() {
            return existing.epoch;
        }
    }
    let epoch = SHARED_DEVICE_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    *guard = Some(SharedDeviceEntry {
        device: device.clone(),
        context: context.clone(),
        context_lock,
        epoch,
    });
    epoch
}

pub(crate) fn wrap_direct_gpu_frame(
    device: ID3D11Device,
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    token: Arc<()>,
) -> GpuFrame {
    GpuFrame {
        device,
        texture,
        width,
        height,
        format,
        _token: token,
    }
}

pub(crate) struct D3dVideo {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    context_lock: Option<Arc<Mutex<()>>>,
    device_epoch: u64,
    _manager: IMFDXGIDeviceManager,
    readback: Option<Readback>,
    gpu_pool: Vec<GpuPoolSlot>,
    pixel: PixelFormat,
}

struct Readback {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
}

unsafe fn create_d3d11_device(
    adapter: Option<&IDXGIAdapter>,
    driver_type: D3D_DRIVER_TYPE,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext, Option<Arc<Mutex<()>>>)> {
    let mut device = None;
    let mut context = None;
    D3D11CreateDevice(
        adapter,
        driver_type,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT | flags,
        None,
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        Some(&mut context),
    )?;
    let device = device.ok_or_else(|| Error::from(E_UNEXPECTED))?;
    let context = context.ok_or_else(|| Error::from(E_UNEXPECTED))?;
    let multithread_ok = context.cast::<ID3D11Multithread>().is_ok_and(|mt| {
        let _ = mt.SetMultithreadProtected(true);
        mt.GetMultithreadProtected().as_bool()
    });
    let context_lock = if multithread_ok {
        None
    } else {
        eprintln!(
            "[piulink-windows-player] ID3D11Multithread unavailable or disabled; using application mutex fallback"
        );
        Some(Arc::new(Mutex::new(())))
    };
    Ok((device, context, context_lock))
}

unsafe fn hardware_devices(
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<Vec<(ID3D11Device, ID3D11DeviceContext, Option<Arc<Mutex<()>>>)>> {
    let preferred_luid = *PREFERRED_ADAPTER_LUID
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut preferred_devices = Vec::new();
    let mut other_devices = Vec::new();
    let mut last_err = None;
    if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
        let mut index = 0;
        while let Ok(adapter1) = factory.EnumAdapters1(index) {
            index += 1;
            let Ok(desc) = adapter1.GetDesc1() else {
                continue;
            };
            if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let Ok(adapter) = adapter1.cast::<IDXGIAdapter>() else {
                continue;
            };
            match create_d3d11_device(Some(&adapter), D3D_DRIVER_TYPE_UNKNOWN, flags) {
                Ok(triple) => {
                    if preferred_luid == Some(luid_key(desc.AdapterLuid)) {
                        preferred_devices.push(triple);
                    } else {
                        other_devices.push(triple);
                    }
                }
                Err(err) => last_err = Some(err),
            }
        }
    }
    preferred_devices.extend(other_devices);
    if preferred_devices.is_empty() {
        match create_d3d11_device(None, D3D_DRIVER_TYPE_HARDWARE, flags) {
            Ok(triple) => preferred_devices.push(triple),
            Err(err) => return Err(last_err.unwrap_or(err)),
        }
    }
    Ok(preferred_devices)
}

pub(crate) unsafe fn hardware_device_with_lock(
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext, Option<Arc<Mutex<()>>>)> {
    if flags.0 == 0 || flags == D3D11_CREATE_DEVICE_BGRA_SUPPORT {
        if let Some((device, context, lock, _)) = get_cached_shared_device_entry() {
            return Ok((device, context, lock));
        }
    }
    let triple = hardware_devices(flags)?
        .into_iter()
        .next()
        .ok_or_else(|| Error::from(E_UNEXPECTED))?;
    if flags.0 == 0 || flags == D3D11_CREATE_DEVICE_BGRA_SUPPORT {
        cache_shared_device(&triple.0, &triple.1, triple.2.clone());
    }
    Ok(triple)
}

pub(crate) unsafe fn hardware_device(
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (device, context, _) = hardware_device_with_lock(flags)?;
    Ok((device, context))
}

impl D3dVideo {
    pub(crate) unsafe fn attach(
        transform: &IMFTransform,
        codec: Codec,
        pixel: PixelFormat,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let attributes = transform.GetAttributes()?;
        if attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or_default() == 0 {
            return Err(Error::new(
                MF_E_UNSUPPORTED_D3D_TYPE,
                "Media Foundation decoder does not advertise D3D11 support",
            ));
        }

        let supported_profiles = match (codec, pixel) {
            (Codec::H264, PixelFormat::Nv12) => &[
                D3D11_DECODER_PROFILE_H264_VLD_NOFGT,
                D3D11_DECODER_PROFILE_H264_VLD_FGT,
            ][..],
            (Codec::Hevc, PixelFormat::Nv12) => &[D3D11_DECODER_PROFILE_HEVC_VLD_MAIN][..],
            (Codec::Hevc, PixelFormat::P010) => &[D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10][..],
            (Codec::Hevc, PixelFormat::Ayuv) => &[D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN_444][..],
            (Codec::Hevc, PixelFormat::Y410) => &[D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN10_444][..],
            (Codec::Av1, PixelFormat::Ayuv | PixelFormat::Y410) => {
                &[D3D11_DECODER_PROFILE_AV1_VLD_PROFILE1][..]
            }
            (Codec::Av1, PixelFormat::Nv12 | PixelFormat::P010) => {
                &[D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0][..]
            }
            (Codec::H264, _) => &[],
        };
        let format = pixel.dxgi();
        let supports_profile = |device: &ID3D11Device| {
            let Ok(video) = device.cast::<ID3D11VideoDevice>() else {
                return false;
            };
            (0..video.GetVideoDecoderProfileCount()).any(|index| {
                let Ok(profile) = video.GetVideoDecoderProfile(index) else {
                    return false;
                };
                supported_profiles.contains(&profile)
                    && video
                        .CheckVideoDecoderFormat(&profile, format)
                        .is_ok_and(|supported| supported.as_bool())
                    && video
                        .GetVideoDecoderConfigCount(&D3D11_VIDEO_DECODER_DESC {
                            Guid: profile,
                            SampleWidth: width,
                            SampleHeight: height,
                            OutputFormat: format,
                        })
                        .is_ok_and(|count| count > 0)
            })
        };
        let selected = get_cached_shared_device_entry()
            .filter(|(device, _, _, _)| supports_profile(device))
            .map(|(d, c, lock, _)| (d, c, lock))
            .or_else(|| {
                hardware_devices(D3D11_CREATE_DEVICE_FLAG(0))
                    .ok()?
                    .into_iter()
                    .find(|(device, _, _)| supports_profile(device))
            });
        let Some((device, context, context_lock)) = selected else {
            return Err(Error::new(
                MF_E_UNSUPPORTED_D3D_TYPE,
                "Active graphics adapter has no compatible D3D11 decoder profile",
            ));
        };
        let device_epoch = cache_shared_device(&device, &context, context_lock.clone());

        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(|| Error::from(E_UNEXPECTED))?;
        manager.ResetDevice(&device, token)?;
        transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
        Ok(Self {
            device,
            context,
            context_lock,
            device_epoch,
            _manager: manager,
            readback: None,
            gpu_pool: Vec::new(),
            pixel,
        })
    }

    pub(crate) fn shared_device_epoch_mismatch(&self) -> bool {
        self.device_epoch != shared_device_epoch()
    }

    pub(crate) unsafe fn surface_dimensions(buffer: &IMFDXGIBuffer) -> Option<(u32, u32)> {
        let mut raw = ptr::null_mut();
        buffer.GetResource(&ID3D11Texture2D::IID, &mut raw).ok()?;
        if raw.is_null() {
            return None;
        }
        let texture = ID3D11Texture2D::from_raw(raw);
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        Some((desc.Width, desc.Height))
    }

    pub(crate) unsafe fn copy_gpu_frame(
        &mut self,
        buffer: &IMFDXGIBuffer,
        aperture: Aperture,
    ) -> Result<GpuFrame> {
        let mut raw = ptr::null_mut();
        buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
        if raw.is_null() {
            return Err(Error::from(E_UNEXPECTED));
        }
        let texture = ID3D11Texture2D::from_raw(raw);
        let index = buffer.GetSubresourceIndex()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        if desc.Format != self.pixel.dxgi()
            || !aperture.fits(desc.Width, desc.Height)
            || desc.MipLevels != 1
            || index >= desc.ArraySize
            || desc.SampleDesc.Count != 1
        {
            return Err(Error::from(MF_E_UNSUPPORTED_D3D_TYPE));
        }

        self.gpu_pool.retain(|slot| {
            slot.width == aperture.width
                && slot.height == aperture.height
                && slot.format == desc.Format
        });
        let slot_idx = if let Some(idx) = self
            .gpu_pool
            .iter()
            .position(|slot| Arc::strong_count(&slot.token) == 1)
        {
            idx
        } else if self.gpu_pool.len() < GPU_POOL_MAX_SLOTS
            || self.gpu_pool.len() < GPU_POOL_HARD_CAP
        {
            let mut dst = None;
            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: aperture.width,
                Height: aperture.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: desc.Format,
                SampleDesc: desc.SampleDesc,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            if let Err(err) = self.device.CreateTexture2D(&tex_desc, None, Some(&mut dst)) {
                check_and_clear_device_lost(&self.device, err.code());
                return Err(err);
            }
            let dst = dst.ok_or_else(|| Error::from(E_UNEXPECTED))?;
            self.gpu_pool.push(GpuPoolSlot {
                texture: dst,
                width: aperture.width,
                height: aperture.height,
                format: desc.Format,
                token: Arc::new(()),
            });
            self.gpu_pool.len() - 1
        } else {
            return Err(Error::from(DXGI_ERROR_WAS_STILL_DRAWING));
        };

        let slot = &self.gpu_pool[slot_idx];
        let src_box = D3D11_BOX {
            left: aperture.x,
            top: aperture.y,
            front: 0,
            right: aperture.x + aperture.width,
            bottom: aperture.y + aperture.height,
            back: 1,
        };
        {
            let _ctx_guard = self
                .context_lock
                .as_ref()
                .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
            self.context.CopySubresourceRegion(
                &slot.texture,
                0,
                0,
                0,
                0,
                &texture,
                index,
                Some(&src_box),
            );
        }
        if let Err(err) = self.device.GetDeviceRemovedReason() {
            clear_shared_device_if(&self.device);
            return Err(err);
        }
        Ok(GpuFrame {
            device: self.device.clone(),
            texture: slot.texture.clone(),
            width: aperture.width,
            height: aperture.height,
            format: desc.Format,
            _token: Arc::clone(&slot.token),
        })
    }

    pub(crate) unsafe fn read_frame(
        &mut self,
        buffer: &IMFDXGIBuffer,
        aperture: Aperture,
    ) -> Result<Vec<u8>> {
        let mut raw = ptr::null_mut();
        buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
        if raw.is_null() {
            return Err(Error::from(E_UNEXPECTED));
        }
        let texture = ID3D11Texture2D::from_raw(raw);
        let index = buffer.GetSubresourceIndex()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        if desc.Format != self.pixel.dxgi()
            || !aperture.fits(desc.Width, desc.Height)
            || desc.MipLevels != 1
            || index >= desc.ArraySize
            || desc.SampleDesc.Count != 1
        {
            return Err(Error::from(MF_E_UNSUPPORTED_D3D_TYPE));
        }

        if self
            .readback
            .as_ref()
            .is_none_or(|cached| cached.width != desc.Width || cached.height != desc.Height)
        {
            let mut texture = None;
            let staging = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ArraySize: 1,
                BindFlags: 0,
                MiscFlags: 0,
                ..desc
            };
            self.device
                .CreateTexture2D(&staging, None, Some(&mut texture))?;
            self.readback = Some(Readback {
                texture: texture.ok_or_else(|| Error::from(E_UNEXPECTED))?,
                width: desc.Width,
                height: desc.Height,
            });
        }
        let staging = &self
            .readback
            .as_ref()
            .ok_or_else(|| Error::from(E_UNEXPECTED))?
            .texture;
        let _ctx_guard = self
            .context_lock
            .as_ref()
            .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()));
        self.context
            .CopySubresourceRegion(staging, 0, 0, 0, 0, &texture, index, None);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        if let Err(err) = self
            .context
            .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
        {
            check_and_clear_device_lost(&self.device, err.code());
            return Err(err);
        }
        let bytes_per_sample = self.pixel.bytes_per_sample();
        let min_pitch = desc.Width.checked_mul(bytes_per_sample);
        let pitch = usize::try_from(mapped.RowPitch).ok();
        let total_rows = usize::try_from(self.pixel.rows(desc.Height)).ok();
        let total_bytes = pitch.and_then(|p| total_rows.and_then(|r| p.checked_mul(r)));
        let result = match (min_pitch, pitch, total_bytes) {
            (Some(min_pitch), Some(pitch), Some(total_bytes))
                if !mapped.pData.is_null() && mapped.RowPitch >= min_pitch && total_bytes > 0 =>
            {
                let data = slice::from_raw_parts(mapped.pData.cast::<u8>(), total_bytes);
                Ok(self.pixel.copy_pixels(aperture, data, pitch, desc.Height))
            }
            _ => Err(Error::from(E_UNEXPECTED)),
        };
        self.context.Unmap(staging, 0);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_readback_skips_surface_row_padding_and_uses_the_allocated_chroma_offset() {
        let surface: Vec<u8> = (0..72).collect();
        let visible_area = Aperture {
            x: 2,
            y: 2,
            width: 4,
            height: 2,
        };
        assert_eq!(
            visible_area.copy_420(&surface, 8, 6, 1),
            [18, 19, 20, 21, 26, 27, 28, 29, 58, 59, 60, 61]
        );
    }

    #[test]
    fn gpu_pool_busy_error_is_distinct_from_unsupported_format() {
        assert!(is_gpu_pool_busy_error(DXGI_ERROR_WAS_STILL_DRAWING));
        assert!(!is_gpu_pool_busy_error(MF_E_UNSUPPORTED_D3D_TYPE));
        assert!(is_device_lost_error(DXGI_ERROR_DEVICE_REMOVED));
        assert!(is_device_lost_error(DXGI_ERROR_DEVICE_RESET));
    }
}
