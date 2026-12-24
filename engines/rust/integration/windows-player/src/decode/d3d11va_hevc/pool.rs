//! D3D11 video device creation, HEVC RExt 4:4:4 profile/config probing,
//! 128-aligned AYUV decoder surface pool, and DXVA short-slice buffer submission.

use std::{ptr, time::Duration};
use windows::{
    core::{Error, Interface, Result, GUID, HRESULT},
    Win32::{
        Foundation::{E_UNEXPECTED, HMODULE},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::{
                D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
                ID3D11Resource, ID3D11Texture2D, ID3D11VideoContext, ID3D11VideoDecoder,
                ID3D11VideoDecoderOutputView, ID3D11VideoDevice, D3D11_BIND_DECODER,
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11_TEX2D_VDOV,
                D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
                D3D11_VDOV_DIMENSION_TEXTURE2D, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
                D3D11_VIDEO_DECODER_BUFFER_DESC,
                D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
                D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS,
                D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, D3D11_VIDEO_DECODER_BUFFER_TYPE,
                D3D11_VIDEO_DECODER_CONFIG, D3D11_VIDEO_DECODER_DESC,
                D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC, D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0,
            },
            Dxgi::{
                Common::{DXGI_FORMAT, DXGI_FORMAT_AYUV, DXGI_SAMPLE_DESC},
                CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
            },
        },
        Media::MediaFoundation::{DXVA2_NoEncrypt, MF_E_UNSUPPORTED_D3D_TYPE},
    },
};

use super::{
    dxva::{
        dxva_struct_bytes, pack_dxva_hevc_bitstream_and_slices, DxvaQmatrixHevc,
        DxvaSliceHevcShort,
    },
    syntax::HevcSps,
};

/// `DXVA_ModeHEVC_VLD_Main_444` GUID (`{4008018f-f537-4b36-98cf-61af8a2c1a33}`).
pub const PROFILE_HEVC_VLD_MAIN_444: GUID =
    GUID::from_u128(0x4008018f_f537_4b36_98cf_61af8a2c1a33);

const HR_E_PENDING: HRESULT = HRESULT(0x8000_000Au32 as i32);
const HR_DXGI_WAS_STILL_DRAWING: HRESULT = HRESULT(0x887A_000Au32 as i32);

/// Returns `true` when `hr` indicates a recoverable DXGI device removal/reset.
pub const fn is_dxgi_device_lost_hresult(hr: HRESULT) -> bool {
    matches!(
        hr.0 as u32,
        0x887A_0005 | 0x887A_0006 | 0x887A_0007 | 0x887A_0020
    )
}

pub(crate) struct DecoderSurfacePool {
    pub key: (u32, u32, usize),
    pub aligned_width: u32,
    pub aligned_height: u32,
    pub decoder: ID3D11VideoDecoder,
    pub texture: ID3D11Texture2D,
    pub views: Vec<ID3D11VideoDecoderOutputView>,
    pub next_cursor: usize,
}

impl DecoderSurfacePool {
    /// Create a 128-aligned `DXGI_FORMAT_AYUV` decoder surface array and output views.
    pub fn create(
        device: &ID3D11Device,
        vdev: &ID3D11VideoDevice,
        sps: &HevcSps,
        count: usize,
        key: (u32, u32, usize),
    ) -> Result<Self> {
        let (desc, config) = check_decoder_profile_and_config(
            vdev,
            PROFILE_HEVC_VLD_MAIN_444,
            DXGI_FORMAT_AYUV,
            sps.coded_width,
            sps.coded_height,
        )?;
        let aligned_w = (sps.coded_width + 127) & !127;
        let aligned_h = (sps.coded_height + 127) & !127;
        unsafe {
            let decoder = vdev.CreateVideoDecoder(&desc, &config)?;
            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: aligned_w,
                Height: aligned_h,
                MipLevels: 1,
                ArraySize: count as u32,
                Format: DXGI_FORMAT_AYUV,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_DECODER.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            device.CreateTexture2D(&tex_desc, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(|| Error::from(E_UNEXPECTED))?;
            let tex_res: ID3D11Resource = texture.cast()?;
            let mut views = Vec::with_capacity(count);
            for slice in 0..count as u32 {
                let vd = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC {
                    DecodeProfile: PROFILE_HEVC_VLD_MAIN_444,
                    ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VDOV { ArraySlice: slice },
                    },
                };
                let mut view = None;
                vdev.CreateVideoDecoderOutputView(&tex_res, &vd, Some(&mut view))?;
                views.push(view.ok_or_else(|| Error::from(E_UNEXPECTED))?);
            }
            Ok(Self {
                key,
                aligned_width: aligned_w,
                aligned_height: aligned_h,
                decoder,
                texture,
                views,
                next_cursor: 0,
            })
        }
    }
}

/// Create a multithread-protected hardware D3D11 video device that supports
/// `PROFILE_HEVC_VLD_MAIN_444` + `DXGI_FORMAT_AYUV` with `ConfigBitstreamRaw == 1`.
pub(crate) fn create_hevc_444_video_device(
    width: u32,
    height: u32,
) -> Result<(
    ID3D11Device,
    ID3D11DeviceContext,
    ID3D11VideoDevice,
    ID3D11VideoContext,
)> {
    unsafe {
        if let Ok((device, context)) =
            crate::d3d_video::hardware_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT)
        {
            if let (Ok(vdev), Ok(vctx)) = (
                device.cast::<ID3D11VideoDevice>(),
                context.cast::<ID3D11VideoContext>(),
            ) {
                if check_decoder_profile_and_config(
                    &vdev,
                    PROFILE_HEVC_VLD_MAIN_444,
                    DXGI_FORMAT_AYUV,
                    width,
                    height,
                )
                .is_ok()
                {
                    return Ok((device, context, vdev, vctx));
                }
            }
        }

        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut index = 0u32;
            while let Ok(adapter1) = factory.EnumAdapters1(index) {
                index += 1;
                if let Ok(desc) = adapter1.GetDesc1() {
                    if (desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32)) != 0 {
                        continue;
                    }
                }
                let Ok(adapter) = adapter1.cast::<IDXGIAdapter>() else {
                    continue;
                };
                let Ok(bundle) = create_video_device_on_adapter(&adapter) else {
                    continue;
                };
                if check_decoder_profile_and_config(
                    &bundle.2,
                    PROFILE_HEVC_VLD_MAIN_444,
                    DXGI_FORMAT_AYUV,
                    width,
                    height,
                )
                .is_ok()
                {
                    return Ok(bundle);
                }
            }
        }

        Err(Error::new(
            MF_E_UNSUPPORTED_D3D_TYPE,
            "No graphics adapter supports HEVC Main 4:4:4 AYUV D3D11VA decoding",
        ))
    }
}

unsafe fn create_video_device_on_adapter(
    adapter: &IDXGIAdapter,
) -> Result<(
    ID3D11Device,
    ID3D11DeviceContext,
    ID3D11VideoDevice,
    ID3D11VideoContext,
)> {
    let mut device = None;
    let mut context = None;
    D3D11CreateDevice(
        adapter,
        D3D_DRIVER_TYPE_UNKNOWN,
        HMODULE::default(),
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
        None,
        D3D11_SDK_VERSION,
        Some(&mut device),
        None,
        Some(&mut context),
    )?;
    let device = device.ok_or_else(|| Error::from(E_UNEXPECTED))?;
    let context = context.ok_or_else(|| Error::from(E_UNEXPECTED))?;
    if let Ok(mt) = device.cast::<ID3D11Multithread>() {
        let _ = mt.SetMultithreadProtected(true);
    }
    let vdev = device.cast::<ID3D11VideoDevice>()?;
    let vctx = context.cast::<ID3D11VideoContext>()?;
    Ok((device, context, vdev, vctx))
}

/// Verify that `vdev` supports `profile`, `format`, and at least one short-slice (`ConfigBitstreamRaw == 1`) config.
pub fn check_decoder_profile_and_config(
    vdev: &ID3D11VideoDevice,
    profile: GUID,
    format: DXGI_FORMAT,
    width: u32,
    height: u32,
) -> Result<(D3D11_VIDEO_DECODER_DESC, D3D11_VIDEO_DECODER_CONFIG)> {
    unsafe {
        let has_profile = (0..vdev.GetVideoDecoderProfileCount())
            .any(|i| vdev.GetVideoDecoderProfile(i).is_ok_and(|g| g == profile));
        let fmt_ok = has_profile
            && vdev
                .CheckVideoDecoderFormat(&profile, format)
                .is_ok_and(|b| b.as_bool());
        if !fmt_ok {
            return Err(Error::new(
                MF_E_UNSUPPORTED_D3D_TYPE,
                "Active graphics adapter does not support HEVC Main 4:4:4 AYUV D3D11VA profile",
            ));
        }
        let desc = D3D11_VIDEO_DECODER_DESC {
            Guid: profile,
            SampleWidth: width,
            SampleHeight: height,
            OutputFormat: format,
        };
        let count = vdev.GetVideoDecoderConfigCount(&desc)?;
        let mut best = None;
        for idx in 0..count {
            let mut cfg = D3D11_VIDEO_DECODER_CONFIG::default();
            if vdev.GetVideoDecoderConfig(&desc, idx, &mut cfg).is_err()
                || cfg.ConfigBitstreamRaw != 1
            {
                continue;
            }
            let plain = cfg.guidConfigBitstreamEncryption == DXVA2_NoEncrypt;
            if best.is_none() || plain {
                best = Some(cfg);
                if plain {
                    break;
                }
            }
        }
        best.map(|cfg| (desc, cfg)).ok_or_else(|| {
            Error::new(
                MF_E_UNSUPPORTED_D3D_TYPE,
                "Active graphics adapter has no short-slice HEVC 4:4:4 D3D11VA decoder config",
            )
        })
    }
}

/// Submit DXVA picture parameters, optional qmatrix, 128B-aligned bitstream, and short-slice control buffers.
pub(crate) fn submit_dxva_frame_buffers(
    vctx: &ID3D11VideoContext,
    pool: &DecoderSurfacePool,
    surface_idx: usize,
    pic_params_bytes: &[u8],
    qmatrix: Option<&DxvaQmatrixHevc>,
    slices: &[&[u8]],
) -> Result<()> {
    unsafe {
        let mut tries = 0u32;
        loop {
            match vctx.DecoderBeginFrame(&pool.decoder, &pool.views[surface_idx], 0, None) {
                Ok(()) => break,
                Err(e)
                    if matches!(e.code(), HR_E_PENDING | HR_DXGI_WAS_STILL_DRAWING)
                        && tries < 200 =>
                {
                    tries += 1;
                    std::thread::sleep(Duration::from_micros(500));
                }
                Err(e) => return Err(e),
            }
        }
        let submit_res = upload_all_buffers(vctx, pool, pic_params_bytes, qmatrix, slices);
        let end_res = vctx.DecoderEndFrame(&pool.decoder);
        submit_res?;
        end_res
    }
}

unsafe fn upload_all_buffers(
    vctx: &ID3D11VideoContext,
    pool: &DecoderSurfacePool,
    pic_params_bytes: &[u8],
    qmatrix: Option<&DxvaQmatrixHevc>,
    slices: &[&[u8]],
) -> Result<()> {
    let mut descs = Vec::with_capacity(4);
    descs.push(upload_single_buffer(
        vctx,
        &pool.decoder,
        D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS,
        pic_params_bytes,
    )?);
    if let Some(qm) = qmatrix {
        descs.push(upload_single_buffer(
            vctx,
            &pool.decoder,
            D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX,
            dxva_struct_bytes(qm),
        )?);
    }
    let (mut bs_cap, mut bs_ptr) = (0u32, ptr::null_mut());
    vctx.GetDecoderBuffer(
        &pool.decoder,
        D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
        &mut bs_cap,
        &mut bs_ptr,
    )?;
    if bs_ptr.is_null() || bs_cap == 0 {
        let _ = vctx.ReleaseDecoderBuffer(&pool.decoder, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM);
        return Err(Error::from(E_UNEXPECTED));
    }
    let dst = std::slice::from_raw_parts_mut(bs_ptr.cast::<u8>(), bs_cap as usize);
    let packed = pack_dxva_hevc_bitstream_and_slices(slices, dst);
    let rel = vctx.ReleaseDecoderBuffer(&pool.decoder, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM);
    let (aligned_bytes, slice_ctls) = packed?;
    rel?;
    descs.push(D3D11_VIDEO_DECODER_BUFFER_DESC {
        BufferType: D3D11_VIDEO_DECODER_BUFFER_BITSTREAM,
        DataSize: aligned_bytes as u32,
        ..Default::default()
    });
    let ctl_bytes = std::slice::from_raw_parts(
        slice_ctls.as_ptr().cast::<u8>(),
        slice_ctls.len() * std::mem::size_of::<DxvaSliceHevcShort>(),
    );
    descs.push(upload_single_buffer(
        vctx,
        &pool.decoder,
        D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL,
        ctl_bytes,
    )?);
    vctx.SubmitDecoderBuffers(&pool.decoder, &descs)
}

unsafe fn upload_single_buffer(
    vctx: &ID3D11VideoContext,
    decoder: &ID3D11VideoDecoder,
    kind: D3D11_VIDEO_DECODER_BUFFER_TYPE,
    bytes: &[u8],
) -> Result<D3D11_VIDEO_DECODER_BUFFER_DESC> {
    let (mut cap, mut raw) = (0u32, ptr::null_mut());
    vctx.GetDecoderBuffer(decoder, kind, &mut cap, &mut raw)?;
    if raw.is_null() || (cap as usize) < bytes.len() {
        let _ = vctx.ReleaseDecoderBuffer(decoder, kind);
        return Err(Error::from(E_UNEXPECTED));
    }
    ptr::copy_nonoverlapping(bytes.as_ptr(), raw.cast::<u8>(), bytes.len());
    vctx.ReleaseDecoderBuffer(decoder, kind)?;
    Ok(D3D11_VIDEO_DECODER_BUFFER_DESC {
        BufferType: kind,
        DataSize: bytes.len() as u32,
        ..Default::default()
    })
}

/// Lazily allocate or reuse a single-slice `DXGI_FORMAT_AYUV` CPU-readable staging texture.
pub(crate) fn ensure_ayuv_staging(
    device: &ID3D11Device,
    cache: &mut Option<(u32, u32, ID3D11Texture2D)>,
    aligned_w: u32,
    aligned_h: u32,
) -> Result<ID3D11Texture2D> {
    if let Some((w, h, tex)) = cache.as_ref() {
        if *w == aligned_w && *h == aligned_h {
            return Ok(tex.clone());
        }
    }
    let stg_desc = D3D11_TEXTURE2D_DESC {
        Width: aligned_w,
        Height: aligned_h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_AYUV,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut stg = None;
    unsafe {
        device.CreateTexture2D(&stg_desc, None, Some(&mut stg))?;
    }
    let stg = stg.ok_or_else(|| Error::from(E_UNEXPECTED))?;
    *cache = Some((aligned_w, aligned_h, stg.clone()));
    Ok(stg)
}

/// Copy the most recent valid reference slice into stand-in slots to avoid uninitialized VRAM corruption.
pub(crate) fn copy_stand_in_texture_slices(
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    src_slice: u32,
    dst_slices: impl IntoIterator<Item = u32>,
) {
    if let Ok(tex_res) = texture.cast::<ID3D11Resource>() {
        for dst_slice in dst_slices {
            unsafe {
                context
                    .CopySubresourceRegion(&tex_res, dst_slice, 0, 0, 0, &tex_res, src_slice, None);
            }
        }
    }
}
