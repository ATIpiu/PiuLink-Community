use super::{
    allocate_surface, av_get_pix_fmt, av_hwframe_get_buffer, default_d3d11_device,
    new_d3d11_device_buffer, new_nv12_pool, new_nv12_pool_with_size, readback, require_guest,
    solid_nv12_texture, Buffer, Frame, FramePrefix, HEIGHT, WIDTH,
};
use crate::encoder::abi;
use anyhow::{ensure, Result};
use std::ffi::{c_int, c_void};
use windows::{
    core::{Error as WinError, IUnknown, Interface},
    Win32::Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_NV12},
};

#[link(name = "avutil")]
extern "C" {
    fn av_hwframe_map(dst: *mut FramePrefix, src: *const FramePrefix, flags: c_int) -> c_int;
    fn av_frame_ref(dst: *mut FramePrefix, src: *const FramePrefix) -> c_int;
}

#[derive(Clone, Copy)]
pub(super) enum FrameKind {
    D3d11,
    Qsv,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SurfaceRole {
    Input,
    Output,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum HandoffError {
    UnsupportedShape {
        role: SurfaceRole,
        width: u32,
        height: u32,
        format: i32,
    },
    WrongDevice(SurfaceRole),
    BadArraySlice(SurfaceRole),
    MissingTexture,
    AliasedTexture,
    FrameAllocation,
    PoolAcquire(c_int),
    QsvMap(c_int),
    Windows(i32),
}

impl std::fmt::Display for HandoffError {
    fn fmt(&self, text: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(text, "{self:?}")
    }
}

impl std::error::Error for HandoffError {}

impl From<WinError> for HandoffError {
    fn from(error: WinError) -> Self {
        Self::Windows(error.code().0)
    }
}

pub(super) struct TextureHandoff {
    device: ID3D11Device,
    device_identity: IUnknown,
    context: ID3D11DeviceContext,
    dimensions: (u32, u32),
}

// The mapped frame, when present, releases its view before the frame sent to the codec.
pub(super) struct PreparedFrame {
    pub(super) mapped: Option<Frame>,
    pub(super) frame: Frame,
    slot: u32,
}

fn validate_surface(
    desc: &D3D11_TEXTURE2D_DESC,
    dimensions: (u32, u32),
    slice: u32,
    role: SurfaceRole,
) -> Result<(), HandoffError> {
    if desc.Format != DXGI_FORMAT_NV12
        || (desc.Width, desc.Height) != dimensions
        || desc.Width % 2 != 0
        || desc.Height % 2 != 0
        || desc.MipLevels != 1
        || desc.SampleDesc.Count != 1
        || desc.SampleDesc.Quality != 0
    {
        return Err(HandoffError::UnsupportedShape {
            role,
            width: desc.Width,
            height: desc.Height,
            format: desc.Format.0,
        });
    }
    if slice >= desc.ArraySize {
        return Err(HandoffError::BadArraySlice(role));
    }
    Ok(())
}

impl TextureHandoff {
    pub(super) fn from_texture(
        input: &ID3D11Texture2D,
        dimensions: (u32, u32),
    ) -> Result<Self, HandoffError> {
        let device = unsafe { input.GetDevice()? };
        let handoff = Self {
            device_identity: device.cast()?,
            context: unsafe { device.GetImmediateContext()? },
            device,
            dimensions,
        };
        handoff.validate(input, 0, SurfaceRole::Input)?;
        Ok(handoff)
    }

    fn validate(
        &self,
        texture: &ID3D11Texture2D,
        slice: u32,
        role: SurfaceRole,
    ) -> Result<(), HandoffError> {
        let owner: IUnknown = unsafe { texture.GetDevice()? }.cast()?;
        if owner.as_raw() != self.device_identity.as_raw() {
            return Err(HandoffError::WrongDevice(role));
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        validate_surface(&desc, self.dimensions, slice, role)
    }

    pub(super) fn prepare(
        &self,
        pool: &Buffer,
        input: &ID3D11Texture2D,
        input_slice: u32,
        kind: FrameKind,
    ) -> Result<PreparedFrame, HandoffError> {
        // Validate the caller's surface before claiming an encoder slot.
        self.validate(input, input_slice, SurfaceRole::Input)?;
        let frame = Frame::alloc().map_err(|_| HandoffError::FrameAllocation)?;
        let status = unsafe { av_hwframe_get_buffer(pool.0.as_ptr(), frame.0.as_ptr(), 0) };
        if status < 0 {
            return Err(HandoffError::PoolAcquire(status));
        }
        let mapped = self.map_qsv(&frame, kind)?;
        let view = mapped.as_ref().unwrap_or(&frame);
        // FFmpeg pins the texture in this frame. Borrow it only for submission to D3D11.
        let planes = unsafe { &view.0.as_ref().data };
        let raw = planes[0].cast::<c_void>();
        let output = unsafe { ID3D11Texture2D::from_raw_borrowed(&raw) }
            .ok_or(HandoffError::MissingTexture)?;
        let slot = u32::try_from(planes[1] as usize)
            .map_err(|_| HandoffError::BadArraySlice(SurfaceRole::Output))?;
        self.validate(output, slot, SurfaceRole::Output)?;
        if input.cast::<IUnknown>()?.as_raw() == output.cast::<IUnknown>()?.as_raw() {
            return Err(HandoffError::AliasedTexture);
        }
        unsafe {
            // A single mip and matching dimensions make this a full NV12 subresource copy.
            // The caller may now reuse its source on this same immediate context.
            self.context
                .CopySubresourceRegion(output, slot, 0, 0, 0, input, input_slice, None);
            self.device.GetDeviceRemovedReason()?;
        }
        Ok(PreparedFrame {
            mapped,
            frame,
            slot,
        })
    }

    fn map_qsv(&self, frame: &Frame, kind: FrameKind) -> Result<Option<Frame>, HandoffError> {
        if matches!(kind, FrameKind::D3d11) {
            return Ok(None);
        }
        let mapped = Frame::alloc().map_err(|_| HandoffError::FrameAllocation)?;
        let status = unsafe {
            *mapped
                .0
                .as_ptr()
                .cast::<u8>()
                .add(abi::FRAME_FORMAT)
                .cast::<c_int>() = av_get_pix_fmt(c"d3d11".as_ptr());
            av_hwframe_map(mapped.0.as_ptr(), frame.0.as_ptr(), abi::MAP_WRITE)
        };
        if status < 0 {
            return Err(HandoffError::QsvMap(status));
        }
        Ok(Some(mapped))
    }
}

pub(super) fn proof() -> Result<()> {
    require_guest()?;
    let device = default_d3d11_device()?;
    let device_buffer = new_d3d11_device_buffer(&device)?;
    let format = unsafe { av_get_pix_fmt(c"d3d11".as_ptr()) };
    let frames = new_nv12_pool(&device_buffer, format, 2, true)?;
    let source = solid_nv12_texture(&device, WIDTH, HEIGHT, 32)?;
    let handoff = TextureHandoff::from_texture(&source, (WIDTH, HEIGHT))?;
    {
        let wrong_device = default_d3d11_device()?;
        let wrong_input = solid_nv12_texture(&wrong_device, WIDTH, HEIGHT, 32)?;
        ensure!(
            matches!(
                handoff.prepare(&frames, &wrong_input, 0, FrameKind::D3d11),
                Err(HandoffError::WrongDevice(SurfaceRole::Input))
            ),
            "a texture from a different COM device reached the pool"
        );
        let wrong_shape = solid_nv12_texture(&device, WIDTH, HEIGHT + 16, 32)?;
        ensure!(
            matches!(
                handoff.prepare(&frames, &wrong_shape, 0, FrameKind::D3d11),
                Err(HandoffError::UnsupportedShape {
                    role: SurfaceRole::Input,
                    ..
                })
            ),
            "a mismatched input shape was accepted"
        );
        ensure!(
            matches!(
                handoff.prepare(&frames, &source, 1, FrameKind::D3d11),
                Err(HandoffError::BadArraySlice(SurfaceRole::Input))
            ),
            "an invalid source array slice was accepted"
        );
        let padded = new_nv12_pool_with_size(&device_buffer, format, 1, true, WIDTH, HEIGHT + 16)?;
        ensure!(
            matches!(
                handoff.prepare(&padded, &source, 0, FrameKind::D3d11),
                Err(HandoffError::UnsupportedShape {
                    role: SurfaceRole::Output,
                    ..
                })
            ),
            "a differently sized output was used for an NV12 copy"
        );
        // A failed output validation releases the slot before returning.
        let _ = allocate_surface(&padded)?;
    }

    let first = handoff.prepare(&frames, &source, 0, FrameKind::D3d11)?;
    let occupied_slot = first.slot;
    let retained = Frame::alloc()?;
    super::check(
        unsafe { av_frame_ref(retained.0.as_ptr(), first.frame.0.as_ptr()) },
        "taking a downstream AVFrame reference",
    )?;
    drop(first);
    let overwrite_source = |luma| -> Result<()> {
        let fill = solid_nv12_texture(&device, WIDTH, HEIGHT, luma)?;
        unsafe { handoff.context.CopyResource(&source, &fill) };
        Ok(())
    };
    overwrite_source(208)?;
    let second = handoff.prepare(&frames, &source, 0, FrameKind::D3d11)?;
    ensure!(second.slot != occupied_slot, "pool reused a retained frame");
    ensure!(
        matches!(
            handoff.prepare(&frames, &source, 0, FrameKind::D3d11),
            Err(HandoffError::PoolAcquire(abi::NO_MEMORY))
        ),
        "full pool did not reject the third live frame"
    );
    let first_luma = readback(&retained)?;
    ensure!(
        first_luma == 32,
        "reused source overwrote its retained output"
    );
    drop(retained);
    overwrite_source(112)?;
    let recycled = handoff.prepare(&frames, &source, 0, FrameKind::D3d11)?;
    ensure!(
        recycled.slot == occupied_slot,
        "released encoder slot did not recycle"
    );
    drop((handoff, source, device, frames, device_buffer));
    let (second_luma, recycled_luma) = (readback(&second.frame)?, readback(&recycled.frame)?);
    ensure!(
        (second_luma, recycled_luma) == (208, 112),
        "live AVFrames lost their device or texture after pool owner drop"
    );
    println!("status=passed handover=nv12 retained_luma=32,208 recycled_luma=112 pool_capacity=2 source_rejections=3 destination_rejections=1");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    #[test]
    fn handover_rejects_non_nv12_padding_and_invalid_subresources() {
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: WIDTH,
            Height: HEIGHT,
            MipLevels: 1,
            ArraySize: 2,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        assert!(validate_surface(&desc, (WIDTH, HEIGHT), 1, SurfaceRole::Output).is_ok());
        assert_eq!(
            validate_surface(&desc, (WIDTH, HEIGHT), 2, SurfaceRole::Output),
            Err(HandoffError::BadArraySlice(SurfaceRole::Output)),
        );
        for (height, format) in [
            (HEIGHT + 16, DXGI_FORMAT_NV12),
            (HEIGHT, DXGI_FORMAT_B8G8R8A8_UNORM),
        ] {
            desc.Height = height;
            desc.Format = format;
            assert!(matches!(
                validate_surface(&desc, (WIDTH, HEIGHT), 0, SurfaceRole::Input),
                Err(HandoffError::UnsupportedShape {
                    role: SurfaceRole::Input,
                    ..
                }),
            ));
        }
    }
}
