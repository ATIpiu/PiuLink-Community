//! Native D3D11VA HEVC Range Extension (4:4:4 `AYUV`) hardware decoder.
//!
//! Drives `ID3D11VideoDevice` / `ID3D11VideoContext` directly with DXVA2/D3D11VA
//! short-slice buffers (`DXVA_PicParams_HEVC_Rext`, `DXVA_Qmatrix_HEVC`,
//! `DXVA_Slice_HEVC_Short`) so Windows clients can hardware-decode 8-bit 4:4:4
//! HEVC without requiring the paid Microsoft Store HEVC Video Extension.

pub mod dpb;
pub mod dxva;
pub mod pool;
pub mod syntax;

use std::{
    mem::ManuallyDrop,
    slice,
    sync::Arc,
    time::{Duration, Instant},
};
use windows::{
    core::{Error, Interface, Result, HRESULT},
    Win32::{
        Foundation::{E_INVALIDARG, E_UNEXPECTED, RECT},
        Graphics::{
            Direct3D11::*,
            Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_RATIONAL, DXGI_SAMPLE_DESC},
        },
        Media::MediaFoundation::MF_E_UNSUPPORTED_FORMAT,
    },
};

use super::{Aperture, Packed444Format, Packed444Frame, PixelFormat, MAX_ACCESS_UNIT, MAX_DIMENSION};
use crate::GpuFrame;
use dpb::{HevcDpb, HevcParamSetStore, HevcPictureRefs, HevcRefSlot, HevcSliceHeader};
use dxva::{
    build_dxva_pic_params_main, build_dxva_pic_params_rext, build_dxva_qmatrix, dxva_struct_bytes,
};
use pool::{
    copy_stand_in_texture_slices, create_hevc_444_video_device, ensure_ayuv_staging,
    is_dxgi_device_lost_hresult, submit_dxva_frame_buffers, DecoderSurfacePool,
};
use syntax::{
    hevc_nal_type, is_hevc_idr, is_hevc_vcl_slice, split_hevc_annex_b_nals, syntax_err,
    HevcScalingList, HevcSps, NAL_EOS, NAL_PPS, NAL_SPS, NAL_VPS,
};

struct PendingPicture<'a> {
    sh: HevcSliceHeader,
    slices: Vec<&'a [u8]>,
}

struct DecodedSurface {
    surface_idx: usize,
    aperture: Aperture,
}

const MAX_DEVICE_LOST_REBUILDS: u32 = 3;
const DEVICE_LOST_REBUILD_COOLDOWN: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
struct DeviceLostBudget {
    rebuilds: u32,
    last_rebuild: Option<Instant>,
}

impl DeviceLostBudget {
    fn try_consume(&mut self, now: Instant) -> bool {
        if self.rebuilds >= MAX_DEVICE_LOST_REBUILDS {
            return false;
        }
        if let Some(last) = self.last_rebuild {
            if now.saturating_duration_since(last) < DEVICE_LOST_REBUILD_COOLDOWN {
                return false;
            }
        }
        self.rebuilds += 1;
        self.last_rebuild = Some(now);
        true
    }
}

struct AyuvGpuPoolSlot {
    texture: ID3D11Texture2D,
    output_view: ID3D11VideoProcessorOutputView,
    width: u32,
    height: u32,
    token: Arc<()>,
}

struct AyuvZeroCopy {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input_key: usize,
    input_views: Vec<ID3D11VideoProcessorInputView>,
    pool: Vec<AyuvGpuPoolSlot>,
    size: (u32, u32),
}

const AYUV_GPU_POOL_CAP: usize = 12;

pub(crate) const fn vp_color_space_for_range(full_color_range: bool) -> D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
    let nominal_range = if full_color_range {
        D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255.0 as u32
    } else {
        D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235.0 as u32
    };
    D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
        _bitfield: (1 << 2) | (nominal_range << 4),
    }
}

/// Native D3D11VA HEVC RExt 4:4:4 (`AYUV`) hardware video decoder.
pub(crate) struct D3d11vaHevcDecoder {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    device_epoch: u64,
    zero_copy: bool,
    full_color_range: bool,
    gpu_blitter: Option<AyuvZeroCopy>,
    ayuv_staging: Option<(u32, u32, ID3D11Texture2D)>,
    params: HevcParamSetStore,
    dpb: HevcDpb,
    pool: Option<DecoderSurfacePool>,
    feedback_seq: u32,
    initial_width: u32,
    initial_height: u32,
    device_lost_budget: DeviceLostBudget,
}

impl D3d11vaHevcDecoder {
    /// Open a native D3D11VA HEVC Main 4:4:4 (`AYUV`) hardware decoder if the active
    /// graphics adapter supports `DXVA_ModeHEVC_VLD_Main_444` short-slice decoding.
    pub(crate) fn open(width: u32, height: u32, fps: u16) -> Result<Self> {
        if width == 0
            || height == 0
            || width % 2 != 0
            || height % 2 != 0
            || width > MAX_DIMENSION
            || height > MAX_DIMENSION
            || fps == 0
        {
            return Err(Error::from(E_INVALIDARG));
        }
        let (device, context, video_device, video_context) =
            create_hevc_444_video_device(width, height)?;
        let device_epoch = crate::d3d_video::shared_device_epoch();
        Ok(Self {
            device,
            context,
            video_device,
            video_context,
            device_epoch,
            zero_copy: false,
            full_color_range: false,
            gpu_blitter: None,
            ayuv_staging: None,
            params: HevcParamSetStore::default(),
            dpb: HevcDpb::new(),
            pool: None,
            feedback_seq: 0,
            initial_width: width,
            initial_height: height,
            device_lost_budget: DeviceLostBudget::default(),
        })
    }

    pub(crate) fn set_zero_copy(&mut self, enabled: bool) {
        self.zero_copy = enabled;
    }

    pub(crate) fn set_full_color_range(&mut self, full: bool) {
        self.full_color_range = full;
    }

    pub(crate) fn shared_device_epoch_mismatch(&self) -> bool {
        self.device_epoch != crate::d3d_video::shared_device_epoch()
    }

    pub(crate) fn push(&mut self, access_unit: &[u8], timestamp: i64) -> Result<Vec<Packed444Frame>> {
        if access_unit.is_empty() || access_unit.len() > MAX_ACCESS_UNIT {
            return Err(Error::from(E_INVALIDARG));
        }
        match self.decode_access_unit(access_unit, timestamp) {
            Ok(frames) => Ok(frames),
            Err(err) => {
                let hr = if is_dxgi_device_lost_hresult(err.code()) {
                    err.code()
                } else {
                    self.device_removed_hresult()
                };
                if self.handle_device_lost_hresult(hr)? {
                    let has_idr = split_hevc_annex_b_nals(access_unit)
                        .into_iter()
                        .filter_map(hevc_nal_type)
                        .any(is_hevc_idr);
                    if has_idr {
                        if let Ok(recovered) = self.decode_access_unit(access_unit, timestamp) {
                            return Ok(recovered);
                        }
                    }
                    return Err(Error::from(hr));
                }
                Err(err)
            }
        }
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<Packed444Frame>> {
        self.dpb.clear();
        Ok(Vec::new())
    }

    fn device_removed_hresult(&self) -> HRESULT {
        unsafe { self.device.GetDeviceRemovedReason() }
            .err()
            .map_or(HRESULT(0), |e| e.code())
    }

    fn handle_device_lost_hresult(&mut self, hr: HRESULT) -> Result<bool> {
        if !is_dxgi_device_lost_hresult(hr) {
            return Ok(false);
        }
        crate::d3d_video::clear_shared_device_if(&self.device);
        if !self.device_lost_budget.try_consume(Instant::now()) {
            return Err(Error::from(hr));
        }
        self.pool = None;
        self.gpu_blitter = None;
        self.ayuv_staging = None;
        self.dpb.clear();
        let (device, context, video_device, video_context) =
            create_hevc_444_video_device(self.initial_width, self.initial_height)?;
        self.device = device;
        self.context = context;
        self.video_device = video_device;
        self.video_context = video_context;
        self.device_epoch = crate::d3d_video::shared_device_epoch();
        Ok(true)
    }

    fn decode_access_unit(
        &mut self,
        access_unit: &[u8],
        timestamp: i64,
    ) -> Result<Vec<Packed444Frame>> {
        let mut frames = Vec::new();
        let mut pending: Option<PendingPicture<'_>> = None;
        for nal in split_hevc_annex_b_nals(access_unit) {
            let Some(t) = hevc_nal_type(nal) else {
                continue;
            };
            if is_hevc_vcl_slice(t) {
                if nal.len() < 3 {
                    continue;
                }
                if (nal[2] & 0x80) != 0 {
                    if let Some(pic) = pending.take() {
                        if let Some(decoded) = self.decode_one_picture(pic)? {
                            frames.push(self.export_frame(decoded, timestamp)?);
                        }
                    }
                    let sh = HevcSliceHeader::parse(nal, &self.params)?;
                    pending = Some(PendingPicture {
                        sh,
                        slices: vec![nal],
                    });
                } else if let Some(pic) = pending.as_mut() {
                    pic.slices.push(nal);
                } else {
                    return Err(syntax_err(
                        "received HEVC slice without first_slice_segment_in_pic_flag",
                    ));
                }
            } else if matches!(t, NAL_VPS | NAL_SPS | NAL_PPS) {
                self.params.insert_nal(nal)?;
            } else if t == NAL_EOS {
                if let Some(pic) = pending.take() {
                    if let Some(decoded) = self.decode_one_picture(pic)? {
                        frames.push(self.export_frame(decoded, timestamp)?);
                    }
                }
                self.dpb.mark_end_of_sequence();
            }
        }
        if let Some(pic) = pending.take() {
            if let Some(decoded) = self.decode_one_picture(pic)? {
                frames.push(self.export_frame(decoded, timestamp)?);
            }
        }
        Ok(frames)
    }

    fn decode_one_picture(&mut self, pic: PendingPicture<'_>) -> Result<Option<DecodedSurface>> {
        let pps = self.params.pps(pic.sh.pps_id)?;
        let sps = self.params.sps(pps.sps_id)?;
        if sps.chroma_format_idc != 3 || sps.bit_depth_luma != 8 || sps.bit_depth_chroma != 8 {
            return Err(Error::new(
                MF_E_UNSUPPORTED_FORMAT,
                "D3D11VA HEVC RExt decoder only supports 8-bit 4:4:4 (AYUV) streams",
            ));
        }
        if sps.display_width == 0
            || sps.display_height == 0
            || sps.display_width > MAX_DIMENSION
            || sps.display_height > MAX_DIMENSION
        {
            return Err(Error::from(E_INVALIDARG));
        }
        self.ensure_pool(&sps)?;
        let pool_len = self.pool.as_ref().expect("pool ensured").views.len();
        let mut alloc_stand_in = |refs: &[HevcRefSlot]| {
            (0..pool_len).find(|&idx| !refs.iter().any(|r| r.surface_idx == idx))
        };
        let Some(pic_refs) = self.dpb.begin_picture(&pic.sh, &sps, &mut alloc_stand_in)? else {
            return Ok(None);
        };
        if !pic_refs.stand_in_indices.is_empty() {
            self.populate_stand_in_surfaces(&pic_refs);
        }
        let surface_idx = self.acquire_free_surface()?;
        self.feedback_seq = self.feedback_seq.wrapping_add(1).max(1);
        let base_pp = build_dxva_pic_params_main(
            &sps,
            &pps,
            &pic.sh,
            self.dpb.refs(),
            &pic_refs,
            surface_idx,
            self.feedback_seq,
        );
        let rext_pp = build_dxva_pic_params_rext(base_pp, &sps, &pps);
        let qm = sps.scaling_list_enabled().then(|| {
            let sl = pps.scaling_list.as_ref().or(sps.scaling_list.as_ref());
            build_dxva_qmatrix(&sl.cloned().unwrap_or_else(HevcScalingList::defaults))
        });
        let pool_ref = self.pool.as_ref().expect("pool ensured");
        submit_dxva_frame_buffers(
            &self.video_context,
            pool_ref,
            surface_idx,
            dxva_struct_bytes(&rext_pp),
            qm.as_ref(),
            &pic.slices,
        )?;
        self.dpb.commit_decoded_picture(surface_idx, pic_refs.poc)?;
        Ok(pic.sh.pic_output.then_some(DecodedSurface {
            surface_idx,
            aperture: Aperture {
                x: sps.conf_win_left,
                y: sps.conf_win_top,
                width: sps.display_width,
                height: sps.display_height,
            },
        }))
    }

    fn ensure_pool(&mut self, sps: &HevcSps) -> Result<()> {
        let count = usize::from(sps.max_dec_pic_buffering) + 4;
        let key = (sps.coded_width, sps.coded_height, count);
        if self.pool.as_ref().is_some_and(|p| p.key == key) {
            return Ok(());
        }
        self.pool = None;
        self.dpb.clear_refs();
        self.pool = Some(DecoderSurfacePool::create(
            &self.device,
            &self.video_device,
            sps,
            count,
            key,
        )?);
        Ok(())
    }

    fn populate_stand_in_surfaces(&mut self, pic_refs: &HevcPictureRefs) {
        if let Some(pool) = self.pool.as_ref() {
            if let Some((_, src_slot)) = self
                .dpb
                .refs()
                .iter()
                .enumerate()
                .filter(|(i, _)| !pic_refs.stand_in_indices.contains(i))
                .max_by_key(|(_, r)| r.poc)
            {
                let refs = self.dpb.refs();
                let dst_slices = pic_refs
                    .stand_in_indices
                    .iter()
                    .map(|&idx| refs[idx].surface_idx as u32);
                copy_stand_in_texture_slices(
                    &self.context,
                    &pool.texture,
                    src_slot.surface_idx as u32,
                    dst_slices,
                );
            }
        }
    }

    fn acquire_free_surface(&mut self) -> Result<usize> {
        let pool = self
            .pool
            .as_mut()
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let n = pool.views.len();
        for offset in 0..n {
            let idx = (pool.next_cursor + offset) % n;
            if !self.dpb.is_surface_referenced(idx) {
                pool.next_cursor = (idx + 1) % n;
                return Ok(idx);
            }
        }
        Err(Error::from(E_UNEXPECTED))
    }

    fn export_frame(&mut self, decoded: DecodedSurface, timestamp: i64) -> Result<Packed444Frame> {
        if self.zero_copy {
            if let Ok(gpu_frame) = self.blit_zero_copy_gpu_frame(&decoded) {
                return Ok(Packed444Frame {
                    width: decoded.aperture.width,
                    height: decoded.aperture.height,
                    timestamp: Some(timestamp),
                    bytes: Vec::new(),
                    gpu_frame: Some(gpu_frame),
                    format: Packed444Format::Ayuv,
                });
            }
        }
        self.readback_frame(decoded, timestamp)
    }

    fn blit_zero_copy_gpu_frame(&mut self, decoded: &DecodedSurface) -> Result<GpuFrame> {
        let (tex, tex_views_len, aligned_w, aligned_h) = {
            let p = self.pool.as_ref().ok_or_else(|| Error::from(E_UNEXPECTED))?;
            (
                p.texture.clone(),
                p.views.len(),
                p.aligned_width,
                p.aligned_height,
            )
        };
        let area = decoded.aperture;
        if !area.fits(aligned_w, aligned_h) || decoded.surface_idx >= tex_views_len {
            return Err(Error::from(E_UNEXPECTED));
        }
        let tex_key = tex.as_raw() as usize;
        let out_size = (area.width, area.height);
        let needs_rebuild = self
            .gpu_blitter
            .as_ref()
            .is_none_or(|b| b.input_key != tex_key || b.size != out_size);
        if needs_rebuild {
            let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                InputWidth: aligned_w,
                InputHeight: aligned_h,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                OutputWidth: area.width,
                OutputHeight: area.height,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };
            unsafe {
                let enumerator = self.video_device.CreateVideoProcessorEnumerator(&content)?;
                let processor = self.video_device.CreateVideoProcessor(&enumerator, 0)?;
                let tex_res: ID3D11Resource = tex.cast()?;
                let mut input_views = Vec::with_capacity(tex_views_len);
                for slice in 0..tex_views_len as u32 {
                    let iv_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                        FourCC: 0,
                        ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                            Texture2D: D3D11_TEX2D_VPIV {
                                MipSlice: 0,
                                ArraySlice: slice,
                            },
                        },
                    };
                    let mut view = None;
                    self.video_device.CreateVideoProcessorInputView(
                        &tex_res,
                        &enumerator,
                        &iv_desc,
                        Some(&mut view),
                    )?;
                    input_views.push(view.ok_or_else(|| Error::from(E_UNEXPECTED))?);
                }
                self.gpu_blitter = Some(AyuvZeroCopy {
                    enumerator,
                    processor,
                    input_key: tex_key,
                    input_views,
                    pool: Vec::new(),
                    size: out_size,
                });
            }
        }
        let blitter = self
            .gpu_blitter
            .as_mut()
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let slot_idx = if let Some(idx) = blitter
            .pool
            .iter()
            .position(|slot| Arc::strong_count(&slot.token) == 1)
        {
            idx
        } else if blitter.pool.len() < AYUV_GPU_POOL_CAP {
            let tex_desc = D3D11_TEXTURE2D_DESC {
                Width: area.width,
                Height: area.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            unsafe {
                let mut out_tex = None;
                self.device
                    .CreateTexture2D(&tex_desc, None, Some(&mut out_tex))?;
                let out_tex = out_tex.ok_or_else(|| Error::from(E_UNEXPECTED))?;
                let out_res: ID3D11Resource = out_tex.cast()?;
                let ov_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                    },
                };
                let mut out_view = None;
                self.video_device.CreateVideoProcessorOutputView(
                    &out_res,
                    &blitter.enumerator,
                    &ov_desc,
                    Some(&mut out_view),
                )?;
                let out_view = out_view.ok_or_else(|| Error::from(E_UNEXPECTED))?;
                blitter.pool.push(AyuvGpuPoolSlot {
                    texture: out_tex,
                    output_view: out_view,
                    width: area.width,
                    height: area.height,
                    token: Arc::new(()),
                });
            }
            blitter.pool.len() - 1
        } else {
            return Err(Error::from(E_UNEXPECTED));
        };

        let slot = &blitter.pool[slot_idx];
        let input_view = blitter.input_views[decoded.surface_idx].clone();
        let src_rect = RECT {
            left: area.x as i32,
            top: area.y as i32,
            right: (area.x + area.width) as i32,
            bottom: (area.y + area.height) as i32,
        };
        let dst_rect = RECT {
            left: 0,
            top: 0,
            right: area.width as i32,
            bottom: area.height as i32,
        };
        let color_space = vp_color_space_for_range(self.full_color_range);
        unsafe {
            self.video_context.VideoProcessorSetStreamFrameFormat(
                &blitter.processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            self.video_context.VideoProcessorSetStreamColorSpace(
                &blitter.processor,
                0,
                &color_space,
            );
            self.video_context.VideoProcessorSetStreamSourceRect(
                &blitter.processor,
                0,
                true,
                Some(&src_rect),
            );
            self.video_context.VideoProcessorSetStreamDestRect(
                &blitter.processor,
                0,
                true,
                Some(&dst_rect),
            );
            let mut stream = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(input_view)),
                ..Default::default()
            }];
            let blt_res = self.video_context.VideoProcessorBlt(
                &blitter.processor,
                &slot.output_view,
                0,
                &stream,
            );
            ManuallyDrop::drop(&mut stream[0].pInputSurface);
            blt_res?;
            self.context.Flush();
        }
        Ok(crate::d3d_video::wrap_direct_gpu_frame(
            self.device.clone(),
            slot.texture.clone(),
            area.width,
            area.height,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            Arc::clone(&slot.token),
        ))
    }

    fn readback_frame(&mut self, decoded: DecodedSurface, timestamp: i64) -> Result<Packed444Frame> {
        let (tex, aligned_w, aligned_h) = {
            let p = self.pool.as_ref().expect("pool ensured");
            (p.texture.clone(), p.aligned_width, p.aligned_height)
        };
        let area = decoded.aperture;
        if !area.fits(aligned_w, aligned_h) {
            return Err(Error::from(E_UNEXPECTED));
        }
        let staging = ensure_ayuv_staging(
            &self.device,
            &mut self.ayuv_staging,
            aligned_w,
            aligned_h,
        )?;
        let bytes = unsafe {
            let src_res: ID3D11Resource = tex.cast()?;
            let dst_res: ID3D11Resource = staging.cast()?;
            self.context.CopySubresourceRegion(
                &dst_res,
                0,
                0,
                0,
                0,
                &src_res,
                decoded.surface_idx as u32,
                None,
            );
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&dst_res, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let min_pitch = (area.x + area.width) * PixelFormat::Ayuv.bytes_per_sample();
            let result = if mapped.pData.is_null() || mapped.RowPitch < min_pitch {
                Err(Error::from(E_UNEXPECTED))
            } else {
                let pitch = mapped.RowPitch as usize;
                let data = slice::from_raw_parts(
                    mapped.pData.cast::<u8>(),
                    pitch * (area.y + area.height) as usize,
                );
                Ok(PixelFormat::Ayuv.copy_pixels(area, data, pitch, aligned_h))
            };
            self.context.Unmap(&dst_res, 0);
            result?
        };
        Ok(Packed444Frame {
            width: area.width,
            height: area.height,
            timestamp: Some(timestamp),
            bytes,
            gpu_frame: None,
            format: Packed444Format::Ayuv,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dxva::{
        DxvaPicParamsHevc, DxvaPicParamsHevcRext, DxvaQmatrixHevc, DxvaSliceHevcShort,
        pack_dxva_hevc_bitstream_and_slices,
    };
    use pool::PROFILE_HEVC_VLD_MAIN_444;
    use syntax::{
        HevcPps, HevcPpsRangeExt, HevcSps, HevcSpsRangeExt, HevcVps, unescape_rbsp,
        NAL_IDR_W_RADL,
    };
    use windows::Win32::Media::MediaFoundation::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN_444;

    /// Helper bit writer for constructing synthetic HEVC NAL payloads in tests.
    struct BitWriter {
        bytes: Vec<u8>,
        cur: u8,
        bits_used: u8,
    }

    impl BitWriter {
        fn new() -> Self {
            Self {
                bytes: Vec::new(),
                cur: 0,
                bits_used: 0,
            }
        }

        fn bit(&mut self, v: bool) {
            self.cur = (self.cur << 1) | u8::from(v);
            self.bits_used += 1;
            if self.bits_used == 8 {
                self.bytes.push(self.cur);
                self.cur = 0;
                self.bits_used = 0;
            }
        }

        fn bits(&mut self, val: u32, n: u32) {
            for i in (0..n).rev() {
                self.bit(((val >> i) & 1) != 0);
            }
        }

        fn ue(&mut self, val: u32) {
            let code = u64::from(val) + 1;
            let len = 64 - code.leading_zeros();
            for _ in 0..(len - 1) {
                self.bit(false);
            }
            for i in (0..len).rev() {
                self.bit(((code >> i) & 1) != 0);
            }
        }

        fn se(&mut self, val: i32) {
            let k = if val <= 0 {
                (-val * 2) as u32
            } else {
                (val * 2 - 1) as u32
            };
            self.ue(k);
        }

        fn finish(mut self) -> Vec<u8> {
            self.bit(true); // rbsp_stop_one_bit
            if self.bits_used > 0 {
                self.cur <<= 8 - self.bits_used;
                self.bytes.push(self.cur);
            }
            self.bytes
        }
    }

    fn nal_with_header(nal_type: u8, rbsp: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(2 + rbsp.len());
        out.push((nal_type & 0x3F) << 1);
        out.push(0x01); // temporal_id_plus1 = 1
        let mut zeros = 0u32;
        for &b in rbsp {
            if zeros >= 2 && b <= 3 {
                out.push(0x03);
                zeros = 0;
            }
            out.push(b);
            zeros = if b == 0 { zeros + 1 } else { 0 };
        }
        out
    }

    #[test]
    fn dxva_struct_sizes_and_alignment_match_dxva_h() {
        assert_eq!(std::mem::size_of::<DxvaPicParamsHevc>(), 232);
        assert_eq!(std::mem::align_of::<DxvaPicParamsHevc>(), 1);
        assert_eq!(std::mem::size_of::<DxvaPicParamsHevcRext>(), 253);
        assert_eq!(std::mem::align_of::<DxvaPicParamsHevcRext>(), 1);
        assert_eq!(std::mem::size_of::<DxvaQmatrixHevc>(), 1000);
        assert_eq!(std::mem::align_of::<DxvaQmatrixHevc>(), 1);
        assert_eq!(std::mem::size_of::<DxvaSliceHevcShort>(), 10);
        assert_eq!(std::mem::align_of::<DxvaSliceHevcShort>(), 1);
        assert_eq!(
            PROFILE_HEVC_VLD_MAIN_444,
            D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN_444
        );
    }

    #[test]
    fn rext_flags_swap_bit6_and_bit7_per_dxva_spec() {
        // bit 6 in H.265 syntax = high_precision_offsets_enabled_flag -> bit 7 in DXVA
        let high_prec = HevcSpsRangeExt { sps_flags: 1 << 6 };
        assert!(high_prec.bit(6));
        assert!(!high_prec.bit(7));
        assert_eq!(high_prec.to_dxva_low9_flags(), 1 << 7);

        // bit 7 in H.265 syntax = persistent_rice_adaptation_enabled_flag -> bit 6 in DXVA
        let rice = HevcSpsRangeExt { sps_flags: 1 << 7 };
        assert_eq!(rice.to_dxva_low9_flags(), 1 << 6);

        // Other bits (0..=5 and 8) stay in place.
        let others = HevcSpsRangeExt {
            sps_flags: 0b1_0010_1011,
        };
        assert_eq!(others.to_dxva_low9_flags(), 0b1_0010_1011);
    }

    #[test]
    fn parses_real_chroma444_8_hevc_vps_sps_pps_and_idr_slice() {
        let clip = include_bytes!("../../test-data/chroma444-8.hevc");
        let nals = split_hevc_annex_b_nals(clip);
        assert!(nals.len() >= 4, "expected VPS/SPS/PPS/IDR NALs");

        let mut store = HevcParamSetStore::default();
        let mut saw_vps = false;
        let mut saw_sps = false;
        let mut saw_pps = false;
        let mut slices = Vec::new();
        for nal in &nals {
            match hevc_nal_type(nal) {
                Some(NAL_VPS) => {
                    let vps = HevcVps::parse(nal).expect("VPS parse");
                    assert_eq!(vps.id, 0);
                    store.insert_nal(nal).unwrap();
                    saw_vps = true;
                }
                Some(NAL_SPS) => {
                    let sps = HevcSps::parse(nal).expect("SPS parse");
                    assert_eq!(sps.chroma_format_idc, 3);
                    assert_eq!(sps.bit_depth_luma, 8);
                    assert_eq!(sps.bit_depth_chroma, 8);
                    assert_eq!((sps.display_width, sps.display_height), (640, 360));
                    store.insert_nal(nal).unwrap();
                    saw_sps = true;
                }
                Some(NAL_PPS) => {
                    let pps = HevcPps::parse(nal).expect("PPS parse");
                    assert_eq!(pps.sps_id, 0);
                    store.insert_nal(nal).unwrap();
                    saw_pps = true;
                }
                Some(t) if is_hevc_vcl_slice(t) => slices.push(*nal),
                _ => {}
            }
        }
        assert!(saw_vps && saw_sps && saw_pps);
        assert!(!slices.is_empty());

        let sh = HevcSliceHeader::parse(slices[0], &store).expect("slice header parse");
        assert!(sh.first_slice_in_pic);
        assert!(is_hevc_idr(sh.nal_type));
        assert!(sh.pic_output);

        let pps = store.pps(sh.pps_id).unwrap();
        let sps = store.sps(pps.sps_id).unwrap();
        let mut dpb = HevcDpb::new();
        let pic_refs = dpb
            .begin_picture(&sh, &sps, &mut |_| Some(0))
            .unwrap()
            .expect("IDR produces pic refs");
        assert_eq!(pic_refs.poc, 0);

        let base = build_dxva_pic_params_main(&sps, &pps, &sh, dpb.refs(), &pic_refs, 0, 1);
        let rext = build_dxva_pic_params_rext(base, &sps, &pps);
        assert_eq!(dxva_struct_bytes(&rext).len(), 253);
        let fmt_flags = { rext.base.format_and_sequence_info_flags };
        assert_eq!(fmt_flags & 0b11, 3, "chroma_format_idc must be 3 (4:4:4)");
        let pic_props = { rext.base.dw_coding_setting_picture_properties_flags };
        assert_ne!(pic_props & (1 << 16), 0, "IrapPicFlag must be set");
        assert_ne!(pic_props & (1 << 17), 0, "IdrPicFlag must be set");
    }

    #[test]
    fn parses_synthetic_rext_sps_pps_and_packs_dxva_rext_and_bitstream() {
        // Synthetic SPS with 4:4:4, conformance crop, RExt flags (bit 6 set, bit 7 clear)
        let mut w = BitWriter::new();
        w.bits(0, 4); // vps_id
        w.bits(0, 3); // max_sub_layers_minus1
        w.bit(true); // temporal_id_nesting
        w.bits(0, 3); // profile_space + tier
        w.bits(4, 5); // general_profile_idc = 4 (RExt)
        w.bits(0, 32);
        w.bits(0, 32);
        w.bits(0, 24); // rest of 88-bit PTL
        w.ue(0); // sps_id
        w.ue(3); // chroma_format_idc = 3 (4:4:4)
        w.bit(false); // separate_colour_plane_flag
        w.ue(128); // coded_width
        w.ue(72); // coded_height
        w.bit(true); // conformance_window_flag
        w.ue(2); // left = 2
        w.ue(2); // right = 2
        w.ue(4); // top = 4
        w.ue(4); // bottom = 4
        w.ue(0); // bit_depth_luma_minus8
        w.ue(0); // bit_depth_chroma_minus8
        w.ue(4); // log2_max_pic_order_cnt_lsb_minus4 -> 8
        w.bit(false); // sub_layer_ordering_info_present
        w.ue(3); // max_dec_pic_buffering_minus1 -> 4
        w.ue(0); // max_num_reorder_pics
        w.ue(0); // max_latency_increase_plus1
        w.ue(0); // log2_min_luma_cb_size_minus3 -> 3 (8x8)
        w.ue(3); // log2_diff_max_min_luma_cb_size -> 6 (64x64)
        w.ue(0); // log2_min_tb_size_minus2 -> 2
        w.ue(3); // log2_diff_max_min_tb_size
        w.ue(1); // max_transform_hierarchy_depth_inter
        w.ue(1); // max_transform_hierarchy_depth_intra
        w.bit(false); // scaling_list_enabled
        w.bit(true); // amp_enabled
        w.bit(true); // sao_enabled
        w.bit(false); // pcm_enabled
        w.ue(1); // num_short_term_ref_pic_sets = 1
        // ST-RPS #0: 1 negative ref (-1, used=true), 0 positive
        w.ue(1);
        w.ue(0);
        w.ue(0); // delta_poc_s0_minus1 = 0 -> -1
        w.bit(true);
        w.bit(false); // long_term_ref_pics_present
        w.bit(true); // sps_temporal_mvp_enabled
        w.bit(true); // strong_intra_smoothing_enabled
        w.bit(false); // vui_parameters_present
        w.bit(true); // sps_extension_present_flag
        w.bit(true); // sps_range_extension_flag
        w.bits(0, 7); // remaining extension flags
        // sps_range_extension: 9 flags, set bit 0 and bit 6 (high_precision_offsets)
        w.bit(true); // 0: transform_skip_rotation
        w.bit(false); // 1
        w.bit(false); // 2
        w.bit(false); // 3
        w.bit(false); // 4
        w.bit(false); // 5
        w.bit(true); // 6: high_precision_offsets -> DXVA bit 7
        w.bit(false); // 7: persistent_rice_adaptation -> DXVA bit 6
        w.bit(false); // 8
        let sps_nal = nal_with_header(NAL_SPS, &w.finish());
        let sps = HevcSps::parse(&sps_nal).expect("synthetic SPS parse");
        assert_eq!(sps.profile_idc, 4);
        assert_eq!(sps.chroma_format_idc, 3);
        assert_eq!((sps.conf_win_left, sps.conf_win_top), (2, 4));
        assert_eq!((sps.display_width, sps.display_height), (124, 64));
        assert_eq!(sps.st_rps.len(), 1);
        assert_eq!(sps.st_rps[0].neg, vec![(-1, true)]);

        // Synthetic PPS with RExt cross_component_prediction + chroma_qp_offset_list
        let mut pw = BitWriter::new();
        pw.ue(0); // pps_id
        pw.ue(0); // sps_id
        pw.bit(false); // dependent_slice_segments_enabled
        pw.bit(false); // output_flag_present
        pw.bits(0, 3); // num_extra_slice_header_bits
        pw.bit(false); // sign_data_hiding
        pw.bit(false); // cabac_init_present
        pw.ue(0); // num_ref_idx_l0_default_active_minus1
        pw.ue(0); // num_ref_idx_l1_default_active_minus1
        pw.se(0); // init_qp_minus26
        pw.bit(false); // constrained_intra_pred
        pw.bit(true); // transform_skip_enabled
        pw.bit(false); // cu_qp_delta_enabled
        pw.se(-2); // cb_qp_offset
        pw.se(3); // cr_qp_offset
        pw.bit(false); // slice_chroma_qp_offsets_present
        pw.bit(false); // weighted_pred
        pw.bit(false); // weighted_bipred
        pw.bit(false); // transquant_bypass
        pw.bit(false); // tiles_enabled
        pw.bit(false); // entropy_coding_sync_enabled
        pw.bit(true); // loop_filter_across_slices
        pw.bit(false); // deblocking_filter_control_present
        pw.bit(false); // pps_scaling_list_data_present
        pw.bit(false); // lists_modification_present
        pw.ue(0); // log2_parallel_merge_level_minus2
        pw.bit(false); // slice_segment_header_extension_present
        pw.bit(true); // pps_extension_present
        pw.bit(true); // pps_range_extension_flag
        pw.bits(0, 7);
        // pps_range_extension (tskip = true)
        pw.ue(1); // log2_max_transform_skip_block_size_minus2 = 1
        pw.bit(true); // cross_component_prediction_enabled -> bit 9
        pw.bit(true); // chroma_qp_offset_list_enabled -> bit 10
        pw.ue(2); // diff_cu_chroma_qp_offset_depth = 2
        pw.ue(1); // chroma_qp_offset_list_len_minus1 = 1 (2 entries)
        pw.se(-4);
        pw.se(4);
        pw.se(-1);
        pw.se(2);
        pw.ue(1); // log2_sao_offset_scale_luma
        pw.ue(2); // log2_sao_offset_scale_chroma
        let pps_nal = nal_with_header(NAL_PPS, &pw.finish());
        let pps = HevcPps::parse(&pps_nal).expect("synthetic PPS parse");
        assert_eq!(
            pps.range_ext,
            Some(HevcPpsRangeExt {
                log2_max_transform_skip_block_size_minus2: 1,
                cross_component_prediction_enabled: true,
                chroma_qp_offset_list_enabled: true,
                diff_cu_chroma_qp_offset_depth: 2,
                chroma_qp_offset_list_len_minus1: 1,
                cb_qp_offset_list: [-4, -1, 0, 0, 0, 0],
                cr_qp_offset_list: [4, 2, 0, 0, 0, 0],
                log2_sao_offset_scales: [1, 2],
            })
        );

        let sh = HevcSliceHeader {
            nal_type: NAL_IDR_W_RADL,
            first_slice_in_pic: true,
            pps_id: 0,
            slice_type: 2,
            pic_output: true,
            ..Default::default()
        };
        let pic_refs = HevcPictureRefs::default();
        let base = build_dxva_pic_params_main(&sps, &pps, &sh, &[], &pic_refs, 2, 7);
        let rext = build_dxva_pic_params_rext(base, &sps, &pps);
        let rext_flags = { rext.dw_range_extension_flags };
        assert_eq!(rext_flags, (1 << 0) | (1 << 7) | (1 << 9) | (1 << 10));
        assert_eq!(rext.diff_cu_chroma_qp_offset_depth, 2);
        assert_eq!(rext.log2_sao_offset_scale_luma, 1);
        assert_eq!(rext.log2_sao_offset_scale_chroma, 2);
        assert_eq!(rext.log2_max_transform_skip_block_size_minus2, 1);
        assert_eq!(rext.chroma_qp_offset_list_len_minus1, 1);
        assert_eq!(rext.cb_qp_offset_list[0], -4);
        assert_eq!(rext.cr_qp_offset_list[1], 2);

        // Verify 128-byte aligned short-slice bitstream packing
        let s1 = [0x26u8, 0x01, 0xAF, 0x01, 0x02];
        let s2 = [0x26u8, 0x01, 0x20, 0x03];
        let mut buf = [0xAAu8; 256];
        let (aligned_len, ctls) =
            pack_dxva_hevc_bitstream_and_slices(&[&s1, &s2], &mut buf).unwrap();
        assert_eq!(aligned_len, 128);
        assert_eq!(ctls.len(), 2);
        assert_eq!({ ctls[0].bs_nal_unit_data_location }, 0);
        assert_eq!({ ctls[0].slice_bytes_in_buffer }, (s1.len() + 3) as u32);
        assert_eq!({ ctls[1].bs_nal_unit_data_location }, (s1.len() + 3) as u32);
        assert_eq!(
            { ctls[1].slice_bytes_in_buffer },
            (128 - (s1.len() + 3)) as u32
        );
        assert_eq!(&buf[0..3], &[0, 0, 1]);
        assert_eq!(&buf[3..8], &s1);
        assert_eq!(&buf[8..11], &[0, 0, 1]);
        assert_eq!(&buf[11..15], &s2);
        assert!(buf[15..128].iter().all(|&b| b == 0));
    }

    #[test]
    fn rbsp_unescape_and_qmatrix_and_dpb_poc_wraparound() {
        assert_eq!(
            unescape_rbsp(&[0x00, 0x00, 0x03, 0x01, 0x00, 0x00, 0x03, 0x00], 64),
            vec![0x00, 0x00, 0x01, 0x00, 0x00, 0x00]
        );

        let qm = build_dxva_qmatrix(&HevcScalingList::defaults());
        assert_eq!(qm.lists_4x4[0], [16u8; 16]);
        assert_eq!(qm.dc_coefs_16x16, [16u8; 6]);
        assert_eq!(qm.dc_coefs_32x32, [16u8; 2]);
        assert_eq!(qm.lists_8x8[0][63], 115);
        assert_eq!(qm.lists_8x8[3][63], 91);

        // DPB POC wraparound with log2_max_poc_lsb = 4 (max_lsb = 16)
        let sps = HevcSps {
            log2_max_poc_lsb: 4,
            ..Default::default()
        };
        let mut dpb = HevcDpb::new();
        let idr = HevcSliceHeader {
            nal_type: NAL_IDR_W_RADL,
            first_slice_in_pic: true,
            poc_lsb: 0,
            ..Default::default()
        };
        let r0 = dpb.begin_picture(&idr, &sps, &mut |_| Some(0)).unwrap().unwrap();
        assert_eq!(r0.poc, 0);
        dpb.commit_decoded_picture(0, r0.poc).unwrap();

        let p1 = HevcSliceHeader {
            nal_type: 1, // TRAIL_R
            first_slice_in_pic: true,
            poc_lsb: 14,
            st_rps: dpb::HevcShortTermRps {
                neg: vec![(-14, true)],
                pos: vec![],
            },
            ..Default::default()
        };
        // Wait: 14 - 0 > 8 -> wraps backwards to -2 unless we step through 7 first.
        // Step through POC 7 -> 14 -> 1 (wraps to 17).
        let p_mid = HevcSliceHeader {
            nal_type: 1,
            first_slice_in_pic: true,
            poc_lsb: 7,
            st_rps: dpb::HevcShortTermRps {
                neg: vec![(-7, true)],
                pos: vec![],
            },
            ..Default::default()
        };
        let r1 = dpb.begin_picture(&p_mid, &sps, &mut |_| Some(1)).unwrap().unwrap();
        assert_eq!(r1.poc, 7);
        dpb.commit_decoded_picture(1, r1.poc).unwrap();

        let p2 = HevcSliceHeader {
            nal_type: 1,
            first_slice_in_pic: true,
            poc_lsb: 14,
            st_rps: dpb::HevcShortTermRps {
                neg: vec![(-7, true)],
                pos: vec![],
            },
            ..Default::default()
        };
        let r2 = dpb.begin_picture(&p2, &sps, &mut |_| Some(2)).unwrap().unwrap();
        assert_eq!(r2.poc, 14);
        dpb.commit_decoded_picture(2, r2.poc).unwrap();

        let p3 = HevcSliceHeader {
            nal_type: 1,
            first_slice_in_pic: true,
            poc_lsb: 1,
            st_rps: dpb::HevcShortTermRps {
                neg: vec![(-3, true)],
                pos: vec![],
            },
            ..Default::default()
        };
        let r3 = dpb.begin_picture(&p3, &sps, &mut |_| Some(3)).unwrap().unwrap();
        assert_eq!(r3.poc, 17);
        assert_eq!(r3.st_curr_before, vec![0]);
        assert!(dpb.is_surface_referenced(2));
        assert!(!dpb.is_surface_referenced(0));
        let _ = p1;

        assert!(is_dxgi_device_lost_hresult(HRESULT(0x887A_0005u32 as i32)));
        assert!(is_dxgi_device_lost_hresult(HRESULT(0x887A_0007u32 as i32)));
        assert!(!is_dxgi_device_lost_hresult(HRESULT(0)));
    }

    #[test]
    fn device_lost_budget_enforces_cooldown_and_session_rebuild_cap() {
        let mut budget = DeviceLostBudget::default();
        let t0 = Instant::now();

        // 1st rebuild succeeds, immediate retry within cooldown is rejected.
        assert!(budget.try_consume(t0));
        assert!(!budget.try_consume(t0 + Duration::from_millis(500)));
        assert!(!budget.try_consume(t0 + DEVICE_LOST_REBUILD_COOLDOWN - Duration::from_millis(1)));

        // 2nd and 3rd rebuilds succeed once cooldown elapses.
        let t1 = t0 + DEVICE_LOST_REBUILD_COOLDOWN;
        assert!(budget.try_consume(t1));
        let t2 = t1 + DEVICE_LOST_REBUILD_COOLDOWN;
        assert!(budget.try_consume(t2));
        assert_eq!(budget.rebuilds, MAX_DEVICE_LOST_REBUILDS);

        // 4th rebuild is permanently denied even after cooldown elapses.
        let t3 = t2 + DEVICE_LOST_REBUILD_COOLDOWN * 10;
        assert!(!budget.try_consume(t3));
        assert_eq!(budget.rebuilds, MAX_DEVICE_LOST_REBUILDS);
    }

    #[test]
    #[ignore = "requires a GPU supporting DXVA_ModeHEVC_VLD_Main_444 (AYUV) short-slice decoding"]
    fn native_d3d11va_decodes_real_chroma444_8_hevc_to_ayuv() {
        let clip = include_bytes!("../../test-data/chroma444-8.hevc");
        let mut decoder = D3d11vaHevcDecoder::open(640, 360, 30)
            .expect("native D3D11VA HEVC 4:4:4 open failed");
        let mut frames = decoder.push(clip, 1234).expect("native D3D11VA push failed");
        frames.extend(decoder.finish().unwrap());
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(
            (frame.width, frame.height, frame.timestamp, frame.format),
            (640, 360, Some(1234), Packed444Format::Ayuv)
        );
        assert_eq!(frame.bytes.len(), 640 * 360 * 4);
        let uv = |x: usize, y: usize| {
            let at = (y * 640 + x) * 4;
            let pixel = &frame.bytes[at..at + 4];
            (u16::from(pixel[1]), u16::from(pixel[0]))
        };
        assert_eq!(uv(32, 32), (32, 48));
        assert_eq!(uv(33, 32), (224, 48));
        assert_eq!(uv(32, 33), (32, 208));
        assert_eq!(uv(33, 33), (224, 208));
    }

    #[test]
    fn vp_color_space_maps_limited_to_1_and_full_to_2() {
        assert_eq!(D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235.0, 1);
        assert_eq!(D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255.0, 2);

        let limited = vp_color_space_for_range(false);
        assert_eq!((limited._bitfield >> 2) & 0x1, 1);
        assert_eq!((limited._bitfield >> 4) & 0x3, 1);

        let full = vp_color_space_for_range(true);
        assert_eq!((full._bitfield >> 2) & 0x1, 1);
        assert_eq!((full._bitfield >> 4) & 0x3, 2);
    }
}
