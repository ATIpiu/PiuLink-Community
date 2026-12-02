use crate::d3d_video::hardware_device;
use std::mem::ManuallyDrop;
use windows::{
    core::{Error, Interface, Result},
    Win32::{
        Foundation::{E_INVALIDARG, E_UNEXPECTED, HWND, RECT},
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum VideoColor {
    Bt709Limited,
    Bt709Full,
    Hdr10,
}

impl VideoColor {
    fn format(
        self,
    ) -> (
        DXGI_FORMAT,
        DXGI_COLOR_SPACE_TYPE,
        DXGI_FORMAT,
        DXGI_COLOR_SPACE_TYPE,
    ) {
        match self {
            Self::Bt709Limited => (
                DXGI_FORMAT_NV12,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            ),
            Self::Bt709Full => (
                DXGI_FORMAT_NV12,
                DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            ),
            Self::Hdr10 => (
                DXGI_FORMAT_P010,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020,
                DXGI_FORMAT_R10G10B10A2_UNORM,
                DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
            ),
        }
    }

    fn bytes_per_sample(self) -> u32 {
        if self == Self::Hdr10 {
            2
        } else {
            1
        }
    }
}

pub struct D3dPresenter {
    chain: IDXGISwapChain3,
    renderer: VideoProcessor,
    size: (u32, u32),
}

impl D3dPresenter {
    /// Create a flip-model swap chain for a dedicated video viewport.
    ///
    /// # Safety
    /// `window` must remain a valid HWND until the presenter is dropped. Do not
    /// paint GDI or attach another swap chain to the video viewport while in use.
    pub unsafe fn new(window: HWND, size: (u32, u32), color: VideoColor) -> Result<Self> {
        validate_size(size)?;
        if window.0.is_null() {
            return Err(Error::from(E_INVALIDARG));
        }
        let renderer = VideoProcessor::new(color)?;
        let adapter = renderer.device.cast::<IDXGIDevice>()?.GetAdapter()?;
        let factory: IDXGIFactory2 = adapter.GetParent()?;
        let (_, _, format, _) = color.format();
        let chain: IDXGISwapChain3 = factory
            .CreateSwapChainForHwnd(
                &renderer.device,
                window,
                &DXGI_SWAP_CHAIN_DESC1 {
                    Width: size.0,
                    Height: size.1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                    BufferCount: 2,
                    Scaling: DXGI_SCALING_STRETCH,
                    SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                    AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                    ..Default::default()
                },
                None,
                None::<&IDXGIOutput>,
            )?
            .cast()?;
        factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER)?;
        let presenter = Self {
            chain,
            renderer,
            size,
        };
        presenter.configure_color_space()?;
        Ok(presenter)
    }

    /// Display packed two-plane NV12 for SDR or packed P010 for HDR10.
    pub fn present(&mut self, data: &[u8], source: (u32, u32), target: (u32, u32)) -> Result<()> {
        self.present_with_vsync(data, source, target, true)
    }

    pub fn present_with_vsync(
        &mut self,
        data: &[u8],
        source: (u32, u32),
        target: (u32, u32),
        vsync: bool,
    ) -> Result<()> {
        validate_size(target)?;
        unsafe {
            if target != self.size {
                self.chain.ResizeBuffers(
                    0,
                    target.0,
                    target.1,
                    DXGI_FORMAT_UNKNOWN,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )?;
                self.size = target;
                self.configure_color_space()?;
            }
            let back_buffer: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            self.renderer.blit(data, source, target, &back_buffer)?;
            self.chain.Present(u32::from(vsync), DXGI_PRESENT(0)).ok()
        }
    }

    /// Recheck after the viewport changes monitors or Windows toggles HDR.
    pub fn configure_color_space(&self) -> Result<()> {
        let (_, _, _, space) = self.renderer.color.format();
        unsafe {
            if self.renderer.color == VideoColor::Hdr10 {
                let output = self.chain.GetContainingOutput()?.cast::<IDXGIOutput6>()?;
                if output.GetDesc1()?.ColorSpace != space {
                    return Err(Error::new(
                        DXGI_ERROR_UNSUPPORTED,
                        "HDR is inactive on the video viewport's display",
                    ));
                }
            }
            if self.chain.CheckColorSpaceSupport(space)?
                & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32
                == 0
            {
                return Err(Error::from(DXGI_ERROR_UNSUPPORTED));
            }
            self.chain.SetColorSpace1(space)
        }
    }
}

struct VideoProcessor {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    color: VideoColor,
    processor: Option<ProcessorResources>,
}

struct ProcessorResources {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    input_view: ID3D11VideoProcessorInputView,
    input: ID3D11Texture2D,
    source: (u32, u32),
    target: (u32, u32),
}

impl VideoProcessor {
    unsafe fn new(color: VideoColor) -> Result<Self> {
        let (device, context) = hardware_device(D3D11_CREATE_DEVICE_BGRA_SUPPORT)?;
        Ok(Self {
            video: device.cast()?,
            video_context: context.cast()?,
            device,
            context,
            color,
            processor: None,
        })
    }

    unsafe fn blit(
        &mut self,
        data: &[u8],
        source: (u32, u32),
        target: (u32, u32),
        destination: &ID3D11Texture2D,
    ) -> Result<()> {
        validate_size(source)?;
        let stride = source.0 * self.color.bytes_per_sample();
        let size = stride * (source.1 + source.1 / 2);
        if source.0 % 2 != 0 || source.1 % 2 != 0 || data.len() != size as usize {
            return Err(Error::from(E_INVALIDARG));
        }
        if self
            .processor
            .as_ref()
            .is_none_or(|cached| (cached.source, cached.target) != (source, target))
        {
            self.processor = Some(self.resources(source, target)?);
        }
        let active = self
            .processor
            .as_ref()
            .ok_or_else(|| Error::from(E_UNEXPECTED))?;
        self.context
            .UpdateSubresource(&active.input, 0, None, data.as_ptr().cast(), stride, size);
        let mut output = None;
        self.video.CreateVideoProcessorOutputView(
            destination,
            &active.enumerator,
            &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                ..Default::default()
            },
            Some(&mut output),
        )?;
        let output = output.ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(Some(active.input_view.clone())),
            ..Default::default()
        };
        let blit = self.video_context.VideoProcessorBlt(
            &active.processor,
            &output,
            0,
            std::slice::from_ref(&stream),
        );
        ManuallyDrop::drop(&mut stream.pInputSurface);
        blit
    }

    unsafe fn resources(
        &self,
        source: (u32, u32),
        target: (u32, u32),
    ) -> Result<ProcessorResources> {
        let (input_format, input_space, output_format, output_space) = self.color.format();
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let enumerator =
            self.video
                .CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: source.0,
                    InputHeight: source.1,
                    OutputFrameRate: rate,
                    OutputWidth: target.0,
                    OutputHeight: target.1,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
        if !enumerator
            .cast::<ID3D11VideoProcessorEnumerator1>()?
            .CheckVideoProcessorFormatConversion(
                input_format,
                input_space,
                output_format,
                output_space,
            )?
            .as_bool()
        {
            return Err(Error::from(DXGI_ERROR_UNSUPPORTED));
        }
        let processor = self.video.CreateVideoProcessor(&enumerator, 0)?;
        let mut input = None;
        self.device
            .CreateTexture2D(&texture_desc(source, input_format), None, Some(&mut input))?;
        let input = input.ok_or_else(|| Error::from(E_UNEXPECTED))?;
        let mut input_view = None;
        self.video.CreateVideoProcessorInputView(
            &input,
            &enumerator,
            &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            },
            Some(&mut input_view),
        )?;
        let input_view = input_view.ok_or_else(|| Error::from(E_UNEXPECTED))?;
        self.video_context
            .VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
        self.video_context.VideoProcessorSetStreamFrameFormat(
            &processor,
            0,
            D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        );
        self.video_context
            .VideoProcessorSetStreamColorSpace1(&processor, 0, input_space);
        self.video_context
            .VideoProcessorSetOutputColorSpace1(&processor, output_space);
        self.video_context.VideoProcessorSetStreamSourceRect(
            &processor,
            0,
            true,
            Some(&rect(source)),
        );
        self.video_context.VideoProcessorSetStreamDestRect(
            &processor,
            0,
            true,
            Some(&rect(target)),
        );
        self.video_context
            .VideoProcessorSetOutputTargetRect(&processor, true, Some(&rect(target)));
        Ok(ProcessorResources {
            enumerator,
            processor,
            input_view,
            input,
            source,
            target,
        })
    }
}

fn validate_size((width, height): (u32, u32)) -> Result<()> {
    if (1..=8192).contains(&width) && (1..=8192).contains(&height) {
        Ok(())
    } else {
        Err(Error::from(E_INVALIDARG))
    }
}

fn rect(size: (u32, u32)) -> RECT {
    RECT {
        left: 0,
        top: 0,
        right: size.0 as i32,
        bottom: size.1 as i32,
    }
}

fn texture_desc(size: (u32, u32), format: DXGI_FORMAT) -> D3D11_TEXTURE2D_DESC {
    D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires D3D11 video processing on the active graphics adapter"]
    fn hardware_scaling_preserves_sdr_full_and_limited_range() {
        let limited = gpu_colors(VideoColor::Bt709Limited, 16, 235, 128);
        let full = gpu_colors(VideoColor::Bt709Full, 16, 235, 128);
        for channel in [0, 8, 16] {
            let byte = |pixel: u32| (pixel >> channel) & 255;
            assert!(
                byte(limited.0) <= 2 && byte(limited.1) >= 253,
                "{limited:08x?}"
            );
            assert!(
                byte(full.0).abs_diff(16) <= 2 && byte(full.1).abs_diff(235) <= 2,
                "{full:08x?}"
            );
        }
    }

    #[test]
    #[ignore = "requires D3D11 HDR10 video processing on the active graphics adapter"]
    fn hardware_p010_conversion_produces_ten_bit_rgb() {
        let pixels = gpu_colors(VideoColor::Hdr10, 64, 940, 512);
        for channel in [0, 10, 20] {
            let component = |pixel: u32| (pixel >> channel) & 1023;
            assert!(
                component(pixels.0) <= 8 && component(pixels.1) >= 1015,
                "{pixels:08x?}"
            );
        }
    }

    fn gpu_colors(color: VideoColor, dark: u16, light: u16, neutral: u16) -> (u32, u32) {
        const SOURCE: (u32, u32) = (128, 72);
        const TARGET: (u32, u32) = (192, 108);
        let pixels = SOURCE.0 * SOURCE.1;
        let mut data = Vec::new();
        for index in 0..(pixels + pixels / 2) {
            let value = if index >= pixels {
                neutral
            } else if index % SOURCE.0 < SOURCE.0 / 2 {
                dark
            } else {
                light
            };
            if color == VideoColor::Hdr10 {
                data.extend_from_slice(&(value << 6).to_le_bytes());
            } else {
                data.push(value as u8);
            }
        }
        unsafe {
            let mut gpu = VideoProcessor::new(color).unwrap();
            let (_, _, format, _) = color.format();
            let mut texture = None;
            gpu.device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                        ..texture_desc(TARGET, format)
                    },
                    None,
                    Some(&mut texture),
                )
                .unwrap();
            let texture = texture.unwrap();
            gpu.blit(&data, SOURCE, TARGET, &texture).unwrap();

            let mut staging = None;
            gpu.device
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        Usage: D3D11_USAGE_STAGING,
                        ..texture_desc(TARGET, format)
                    },
                    None,
                    Some(&mut staging),
                )
                .unwrap();
            let staging = staging.unwrap();
            gpu.context.CopyResource(&staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .unwrap();
            let pixel = |x: u32| {
                let address = mapped
                    .pData
                    .cast::<u8>()
                    .add((mapped.RowPitch * (TARGET.1 / 2) + x * 4) as usize);
                u32::from_le(address.cast::<u32>().read_unaligned())
            };
            let result = (pixel(TARGET.0 / 4), pixel(TARGET.0 / 4 * 3));
            gpu.context.Unmap(&staging, 0);
            result
        }
    }
}
