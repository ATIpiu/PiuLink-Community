use crate::d3d_video::{D3dVideo, GpuFrame};
use std::{marker::PhantomData, mem::ManuallyDrop, ptr, slice};
use windows::{
    core::{Error, Interface, Result, GUID},
    Win32::{
        Foundation::{E_INVALIDARG, E_UNEXPECTED},
        Graphics::Dxgi::Common::{
            DXGI_FORMAT, DXGI_FORMAT_AYUV, DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_FORMAT_Y410,
        },
        Media::MediaFoundation::*,
        System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_MULTITHREADED},
    },
};

const MAX_DIMENSION: u32 = 8_192;
const MAX_ACCESS_UNIT: usize = 32 * 1024 * 1024;
const MAX_OUTPUT_FRAMES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    fn subtype(self) -> GUID {
        match self {
            Self::H264 => MFVideoFormat_H264,
            Self::Hevc => MFVideoFormat_HEVC,
            Self::Av1 => MFVideoFormat_AV1,
        }
    }
}

#[derive(Debug)]
pub enum Nv12 {}

#[derive(Debug)]
pub enum P010 {}

#[derive(Clone)]
pub struct DecodedFrame<Pixel> {
    pub width: u32,
    pub height: u32,
    pub timestamp: Option<i64>,
    pub bytes: Vec<u8>,
    pub gpu_frame: Option<GpuFrame>,
    _pixel: PhantomData<Pixel>,
}

pub type Nv12Frame = DecodedFrame<Nv12>;
pub type P010Frame = DecodedFrame<P010>;

mod chroma444;
mod d3d11va_hevc;
mod h264_sps;
pub use chroma444::{Decoder444, Packed444Format, Packed444Frame};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PixelFormat {
    Nv12,
    P010,
    Ayuv,
    Y410,
}

impl PixelFormat {
    fn subtype(self) -> GUID {
        match self {
            Self::Nv12 => MFVideoFormat_NV12,
            Self::P010 => MFVideoFormat_P010,
            Self::Ayuv => MFVideoFormat_AYUV,
            Self::Y410 => MFVideoFormat_Y410,
        }
    }

    pub(crate) fn dxgi(self) -> DXGI_FORMAT {
        match self {
            Self::Nv12 => DXGI_FORMAT_NV12,
            Self::P010 => DXGI_FORMAT_P010,
            Self::Ayuv => DXGI_FORMAT_AYUV,
            Self::Y410 => DXGI_FORMAT_Y410,
        }
    }

    pub(crate) fn bytes_per_sample(self) -> u32 {
        match self {
            Self::Nv12 => 1,
            Self::P010 => 2,
            Self::Ayuv | Self::Y410 => 4,
        }
    }

    fn packed444(self) -> bool {
        matches!(self, Self::Ayuv | Self::Y410)
    }

    pub(crate) fn rows(self, height: u32) -> u32 {
        if self.packed444() {
            height
        } else {
            height * 3 / 2
        }
    }

    pub(crate) fn copy_pixels(
        self,
        aperture: Aperture,
        data: &[u8],
        pitch: usize,
        height: u32,
    ) -> Vec<u8> {
        if !self.packed444() {
            return aperture.copy_420(
                data,
                pitch,
                height as usize,
                self.bytes_per_sample() as usize,
            );
        }
        let x = aperture.x as usize * 4;
        let y = aperture.y as usize;
        let width = aperture.width as usize * 4;
        let height = aperture.height as usize;
        let mut pixels = Vec::with_capacity(width * height);
        for row in data[pitch * y..pitch * (y + height)].chunks_exact(pitch) {
            pixels.extend_from_slice(&row[x..x + width]);
        }
        pixels
    }

    fn profile(self, codec: Codec) -> Result<Option<u32>> {
        let profile = match (codec, self) {
            (_, Self::Nv12) => return Ok(None),
            (Codec::Hevc, Self::P010) => eAVEncH265VProfile_Main_420_10.0,
            (Codec::Av1, Self::P010) => eAVEncAV1VProfile_Main_420_10.0,
            (Codec::Hevc, Self::Ayuv) => eAVEncH265VProfile_Main_444_8.0,
            (Codec::Hevc, Self::Y410) => eAVEncH265VProfile_Main_444_10.0,
            (Codec::Av1, Self::Ayuv) => eAVEncAV1VProfile_High_444_8.0,
            (Codec::Av1, Self::Y410) => eAVEncAV1VProfile_High_444_10.0,
            (Codec::H264, _) => return Err(Error::from(MF_E_INVALIDMEDIATYPE)),
        };
        Ok(Some(profile as u32))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Aperture {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Aperture {
    fn full(width: u32, height: u32) -> Self {
        Self {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    pub(crate) fn fits(self, width: u32, height: u32) -> bool {
        self.width > 0
            && self.height > 0
            && (self.x | self.y | self.width | self.height) % 2 == 0
            && self
                .x
                .checked_add(self.width)
                .is_some_and(|right| right <= width)
            && self
                .y
                .checked_add(self.height)
                .is_some_and(|bottom| bottom <= height)
    }

    pub(crate) fn copy_420(
        self,
        data: &[u8],
        pitch: usize,
        storage_height: usize,
        bytes_per_sample: usize,
    ) -> Vec<u8> {
        let Self {
            x,
            y,
            width,
            height,
        } = self;
        let (x, y, width, height) = (
            x as usize * bytes_per_sample,
            y as usize,
            width as usize * bytes_per_sample,
            height as usize,
        );
        let mut packed = Vec::with_capacity(width * (height + height / 2));
        let planes = [
            &data[pitch * y..pitch * (y + height)],
            &data[pitch * (storage_height + y / 2)..][..pitch * (height / 2)],
        ];
        for plane in planes {
            for row in plane.chunks_exact(pitch) {
                packed.extend_from_slice(&row[x..x + width]);
            }
        }
        packed
    }
}

pub struct Decoder {
    transform: IMFTransform,
    codec: Codec,
    width: u32,
    height: u32,
    stride: u32,
    aperture: Aperture,
    last_surface_size: (u32, u32),
    output: MFT_OUTPUT_STREAM_INFO,
    pixel: PixelFormat,
    gpu: Option<D3dVideo>,
    zero_copy: bool,
    copy_scratch: Vec<u8>,
    #[cfg(test)]
    hardware_frame: bool,
    _runtime: Runtime,
}

fn validate_output_stride(width: u32, pixel: PixelFormat, raw_stride: Option<u32>) -> Option<u32> {
    let row_bytes = width.checked_mul(pixel.bytes_per_sample())?;
    let stride = raw_stride.unwrap_or(row_bytes);
    let effective = if pixel.packed444() {
        stride.max(row_bytes)
    } else {
        stride
    };
    let max_stride = MAX_DIMENSION * 2 * pixel.bytes_per_sample();
    (effective >= row_bytes && effective <= max_stride).then_some(effective)
}

impl Decoder {
    pub fn open(codec: Codec, width: u32, height: u32, fps: u16) -> Result<Self> {
        Self::open_mode(codec, width, height, fps, PixelFormat::Nv12, true)
            .or_else(|_| Self::open_software(codec, width, height, fps))
    }

    pub fn supports_hardware(codec: Codec, width: u32, height: u32, fps: u16) -> bool {
        Self::open_mode(codec, width, height, fps, PixelFormat::Nv12, true).is_ok()
    }

    pub fn open_software(codec: Codec, width: u32, height: u32, fps: u16) -> Result<Self> {
        Self::open_mode(codec, width, height, fps, PixelFormat::Nv12, false)
    }

    pub fn uses_d3d11(&self) -> bool {
        self.gpu.is_some()
    }

    pub(crate) fn shared_device_epoch_mismatch(&self) -> bool {
        self.gpu
            .as_ref()
            .is_some_and(D3dVideo::shared_device_epoch_mismatch)
    }

    pub fn set_zero_copy(&mut self, enabled: bool) {
        self.zero_copy = enabled;
    }

    pub fn backend_name(&self) -> &'static str {
        if self.uses_d3d11() {
            "d3d11va"
        } else {
            "software"
        }
    }

    fn open_mode(
        codec: Codec,
        width: u32,
        height: u32,
        fps: u16,
        pixel: PixelFormat,
        hardware: bool,
    ) -> Result<Self> {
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

        let profile = pixel.profile(codec)?;
        let runtime = Runtime::start()?;
        let format = codec.subtype();
        // The decoder and all its samples stay on this thread, along with the COM apartment.
        unsafe {
            let transform = find_decoder(format, Some(pixel.subtype())).or_else(|error| {
                if pixel.packed444() && error.code() == MF_E_TOPO_CODEC_NOT_FOUND {
                    find_decoder(format, None)
                } else {
                    Err(error)
                }
            })?;
            let gpu = if hardware {
                Some(D3dVideo::attach(&transform, codec, pixel, width, height)?)
            } else {
                None
            };
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &format)?;
            input.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
            input.SetUINT64(&MF_MT_FRAME_RATE, pair(u32::from(fps), 1))?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            if let Some(profile) = profile {
                input.SetUINT32(&MF_MT_MPEG2_PROFILE, profile)?;
            }
            if let Ok(attributes) = transform.GetAttributes() {
                let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
                let _ = attributes.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
            }
            transform.SetInputType(0, &input, 0)?;
            let mut decoder = Self {
                transform,
                codec,
                width,
                height,
                stride: width * pixel.bytes_per_sample(),
                aperture: Aperture::full(width, height),
                last_surface_size: (0, 0),
                output: MFT_OUTPUT_STREAM_INFO::default(),
                pixel,
                gpu,
                zero_copy: false,
                copy_scratch: Vec::new(),
                #[cfg(test)]
                hardware_frame: false,
                _runtime: runtime,
            };
            decoder.configure_output()?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            decoder
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(decoder)
        }
    }

    /// Decode a complete encoded access unit. Sample time is expressed in 100 ns intervals.
    pub fn push(&mut self, access_unit: &[u8], timestamp: i64) -> Result<Vec<Nv12Frame>> {
        self.push_as(access_unit, timestamp)
    }

    fn push_as<Pixel>(
        &mut self,
        access_unit: &[u8],
        timestamp: i64,
    ) -> Result<Vec<DecodedFrame<Pixel>>> {
        if access_unit.is_empty() || access_unit.len() > MAX_ACCESS_UNIT {
            return Err(Error::from(E_INVALIDARG));
        }
        let prepared = if self.codec == Codec::H264 {
            h264_sps::ensure_low_latency_sps(access_unit)
        } else {
            std::borrow::Cow::Borrowed(access_unit)
        };
        let access_unit = prepared.as_ref();
        unsafe {
            let sample = sample_with_capacity(access_unit.len() as u32, 0)?;
            let buffer = sample.GetBufferByIndex(0)?;
            let mut pointer = ptr::null_mut();
            buffer.Lock(&mut pointer, None, None)?;
            ptr::copy_nonoverlapping(access_unit.as_ptr(), pointer, access_unit.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(access_unit.len() as u32)?;
            sample.SetSampleTime(timestamp)?;

            let mut frames = Vec::new();
            match self.transform.ProcessInput(0, &sample, 0) {
                Err(error) if error.code() == MF_E_NOTACCEPTING => {
                    self.collect(&mut frames)?;
                    self.transform.ProcessInput(0, &sample, 0)?;
                }
                result => result?,
            }
            self.collect(&mut frames)?;
            Ok(frames)
        }
    }

    pub fn finish(&mut self) -> Result<Vec<Nv12Frame>> {
        self.finish_as()
    }

    fn finish_as<Pixel>(&mut self) -> Result<Vec<DecodedFrame<Pixel>>> {
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            let mut frames = Vec::new();
            self.collect(&mut frames)?;
            Ok(frames)
        }
    }

    unsafe fn configure_output(&mut self) -> Result<()> {
        let subtype = self.pixel.subtype();
        let mut output_type = None;
        for index in 0..64 {
            let output = match self.transform.GetOutputAvailableType(0, index) {
                Ok(output) => output,
                Err(error) if error.code() == MF_E_NO_MORE_TYPES => break,
                Err(error) => return Err(error),
            };
            if output.GetGUID(&MF_MT_SUBTYPE)? == subtype {
                output_type = Some(output);
                break;
            }
        }
        let output = match output_type {
            Some(output) => output,
            None if self.pixel.packed444() => {
                // Some MFTs accept an exact packed output before announcing it
                // in the available types for the first sequence header.
                let output = self.transform.GetOutputAvailableType(0, 0)?;
                output.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
                output
            }
            None => return Err(Error::from(MF_E_INVALIDMEDIATYPE)),
        };
        self.transform.SetOutputType(0, &output, 0)?;
        if let Ok(size) = output.GetUINT64(&MF_MT_FRAME_SIZE) {
            self.width = (size >> 32) as u32;
            self.height = size as u32;
        }
        if self.width == 0
            || self.height == 0
            || self.width % 2 != 0
            || self.height % 2 != 0
            || self.width > MAX_DIMENSION
            || self.height > MAX_DIMENSION
        {
            return Err(Error::from(E_INVALIDARG));
        }
        let raw_stride = output.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok();
        // DXVA returns the physical pitch when the packed texture is mapped.
        // A provisional media type may still contain the corresponding planar pitch.
        self.stride = validate_output_stride(self.width, self.pixel, raw_stride)
            .ok_or_else(|| Error::from(E_INVALIDARG))?;
        let prev_aperture = self.aperture;
        self.aperture = display_aperture(&output, self.width, self.height);
        if (prev_aperture.width, prev_aperture.height) != (self.aperture.width, self.aperture.height) {
            crate::playback::trace_playback_event(
                "decode.resolution_change",
                &format!(
                    "{}x{} -> {}x{} (coded={}x{})",
                    prev_aperture.width,
                    prev_aperture.height,
                    self.aperture.width,
                    self.aperture.height,
                    self.width,
                    self.height
                ),
            );
        }
        self.output = self.transform.GetOutputStreamInfo(0)?;
        Ok(())
    }

    unsafe fn sync_output_geometry_from_current(&mut self) {
        let Ok(output) = self.transform.GetOutputCurrentType(0) else {
            return;
        };
        let Ok(size) = output.GetUINT64(&MF_MT_FRAME_SIZE) else {
            return;
        };
        let width = (size >> 32) as u32;
        let height = size as u32;
        if width == 0
            || height == 0
            || width % 2 != 0
            || height % 2 != 0
            || width > MAX_DIMENSION
            || height > MAX_DIMENSION
        {
            return;
        }
        let raw_stride = output.GetUINT32(&MF_MT_DEFAULT_STRIDE).ok();
        let Some(next_stride) = validate_output_stride(width, self.pixel, raw_stride) else {
            return;
        };
        let next_aperture = display_aperture(&output, width, height);
        if width != self.width
            || height != self.height
            || next_stride != self.stride
            || next_aperture != self.aperture
        {
            let prev = self.aperture;
            self.width = width;
            self.height = height;
            self.stride = next_stride;
            self.aperture = next_aperture;
            if let Ok(info) = self.transform.GetOutputStreamInfo(0) {
                self.output = info;
            }
            crate::playback::trace_playback_event(
                "decode.resolution_change",
                &format!(
                    "current_type {}x{} -> {}x{} (coded={}x{})",
                    prev.width,
                    prev.height,
                    self.aperture.width,
                    self.aperture.height,
                    self.width,
                    self.height
                ),
            );
        }
    }

    unsafe fn collect<Pixel>(&mut self, frames: &mut Vec<DecodedFrame<Pixel>>) -> Result<()> {
        let mut produced = 0usize;
        let mut stream_changes = 0usize;
        while produced < MAX_OUTPUT_FRAMES && stream_changes < 4 {
            let size = (self.stride * self.pixel.rows(self.height)).max(self.output.cbSize);
            let sample = if self.output.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32) != 0
                || (self.gpu.is_some()
                    && self.pixel.packed444()
                    && self.output.dwFlags & MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32 != 0)
            {
                None
            } else {
                Some(sample_with_capacity(size, self.output.cbAlignment)?)
            };
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(sample),
                ..Default::default()
            }];
            let result = self.transform.ProcessOutput(0, &mut buffers, &mut 0);
            let format_changed =
                (buffers[0].dwStatus & (MFT_OUTPUT_DATA_BUFFER_FORMAT_CHANGE.0 as u32)) != 0;
            // Media Foundation transfers these references to the caller on both success and failure.
            let sample = ManuallyDrop::take(&mut buffers[0].pSample);
            drop(ManuallyDrop::take(&mut buffers[0].pEvents));
            match result {
                Ok(()) => {
                    if let Some(sample) = sample {
                        frames.push(self.copy_frame(&sample)?);
                        produced += 1;
                    } else if !format_changed {
                        return Err(Error::from(E_UNEXPECTED));
                    }
                    if format_changed {
                        stream_changes += 1;
                        self.configure_output()?;
                    }
                }
                Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    stream_changes += 1;
                    self.configure_output()?;
                }
                Err(error) => return Err(error),
            }
        }
        collect_exhausted_result(produced.max(frames.len()))
    }

    unsafe fn copy_frame<Pixel>(&mut self, sample: &IMFSample) -> Result<DecodedFrame<Pixel>> {
        if self.gpu.is_some() {
            if let Ok(surface) = sample.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>() {
                if let Some(surf_size) = D3dVideo::surface_dimensions(&surface) {
                    if surf_size != self.last_surface_size {
                        self.last_surface_size = surf_size;
                        self.sync_output_geometry_from_current();
                    }
                }
            }
        }
        let area = self.aperture;
        if let Some(gpu) = &mut self.gpu {
            if let Ok(surface) = sample.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>() {
                let mut fallback_reason: Option<String> = None;
                if self.zero_copy && !self.pixel.packed444() {
                    match gpu.copy_gpu_frame(&surface, area) {
                        Ok(gpu_frame) => {
                            #[cfg(test)]
                            {
                                self.hardware_frame = true;
                            }
                            return Ok(DecodedFrame {
                                width: area.width,
                                height: area.height,
                                timestamp: sample.GetSampleTime().ok(),
                                bytes: Vec::new(),
                                gpu_frame: Some(gpu_frame),
                                _pixel: PhantomData,
                            });
                        }
                        Err(err) if crate::d3d_video::is_gpu_pool_busy_error(err.code()) => {
                            // Pool saturated during a high-refresh burst: fall back to CPU readback
                            // for this frame instead of reporting hardware decode unsupported.
                            fallback_reason = Some("gpu_pool_busy".to_string());
                        }
                        Err(err) if crate::d3d_video::is_device_lost_error(err.code()) => {
                            return Err(err);
                        }
                        Err(err) => {
                            fallback_reason = Some(format!("copy_gpu_frame_err hr=0x{:08x}", err.code().0 as u32));
                        }
                    }
                } else if !self.zero_copy {
                    fallback_reason = Some("zero_copy_disabled".to_string());
                }
                let readback_started = std::time::Instant::now();
                let bytes = gpu.read_frame(&surface, area)?;
                if let Some(reason) = fallback_reason {
                    let readback_ms = readback_started.elapsed().as_secs_f32() * 1000.0;
                    static LAST_LOG_MS: std::sync::atomic::AtomicU64 =
                        std::sync::atomic::AtomicU64::new(0);
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let prev = LAST_LOG_MS.load(std::sync::atomic::Ordering::Relaxed);
                    if now_ms.saturating_sub(prev) >= 1000 {
                        LAST_LOG_MS.store(now_ms, std::sync::atomic::Ordering::Relaxed);
                        crate::playback::trace_playback_event(
                            "decode.zero_copy_fallback",
                            &format!("{reason} readbackMs={readback_ms:.2}"),
                        );
                    }
                }
                #[cfg(test)]
                {
                    self.hardware_frame = true;
                }
                return Ok(DecodedFrame {
                    width: area.width,
                    height: area.height,
                    timestamp: sample.GetSampleTime().ok(),
                    bytes,
                    gpu_frame: None,
                    _pixel: PhantomData,
                });
            }
        }
        let buffer = sample.ConvertToContiguousBuffer()?;
        let bytes_per_sample = self.pixel.bytes_per_sample() as usize;
        let row_bytes = self.width as usize * bytes_per_sample;
        let rows = self.pixel.rows(self.height) as usize;
        let bytes = if let Ok(surface) = buffer.cast::<IMF2DBuffer>() {
            let len = row_bytes * rows;
            if self.copy_scratch.len() != len {
                self.copy_scratch.resize(len, 0);
            }
            surface.ContiguousCopyTo(&mut self.copy_scratch)?;
            if area == Aperture::full(self.width, self.height) {
                self.copy_scratch.clone()
            } else {
                self.pixel
                    .copy_pixels(area, &self.copy_scratch, row_bytes, self.height)
            }
        } else {
            let mut pointer = ptr::null_mut();
            let mut length = 0;
            buffer.Lock(&mut pointer, None, Some(&mut length))?;
            let stride = self.stride as usize;
            let copied = if (length as usize) < stride * rows || pointer.is_null() {
                Err(Error::from(E_UNEXPECTED))
            } else {
                let source = slice::from_raw_parts(pointer, stride * rows);
                Ok(self.pixel.copy_pixels(area, source, stride, self.height))
            };
            buffer.Unlock()?;
            copied?
        };
        Ok(DecodedFrame {
            width: area.width,
            height: area.height,
            timestamp: sample.GetSampleTime().ok(),
            bytes,
            gpu_frame: None,
            _pixel: PhantomData,
        })
    }
}

/// Resolves the `Decoder::collect` loop exit when max output or stream-change
/// iterations are reached: preserves already-decoded frames instead of discarding
/// them with `E_UNEXPECTED`, returning an error only when zero frames were collected.
fn collect_exhausted_result(collected_frames: usize) -> Result<()> {
    if collected_frames > 0 {
        Ok(())
    } else {
        Err(Error::from(E_UNEXPECTED))
    }
}

/// Decode a ten-bit HEVC Main 10 or AV1 Main stream as packed P010.
pub struct P010Decoder(Decoder);

impl P010Decoder {
    pub fn open(codec: Codec, width: u32, height: u32, fps: u16) -> Result<Self> {
        if codec == Codec::H264 {
            return Err(Error::from(MF_E_INVALIDMEDIATYPE));
        }
        Decoder::open_mode(codec, width, height, fps, PixelFormat::P010, true)
            .map(Self)
            .or_else(|_| Self::open_software(codec, width, height, fps))
    }

    pub(crate) fn open_software(codec: Codec, width: u32, height: u32, fps: u16) -> Result<Self> {
        Decoder::open_mode(codec, width, height, fps, PixelFormat::P010, false).map(Self)
    }

    pub fn uses_d3d11(&self) -> bool {
        self.0.uses_d3d11()
    }

    pub(crate) fn shared_device_epoch_mismatch(&self) -> bool {
        self.0.shared_device_epoch_mismatch()
    }

    pub fn set_zero_copy(&mut self, enabled: bool) {
        self.0.set_zero_copy(enabled);
    }

    pub fn backend_name(&self) -> &'static str {
        self.0.backend_name()
    }

    pub fn push(&mut self, access_unit: &[u8], timestamp: i64) -> Result<Vec<P010Frame>> {
        self.0.push_as(access_unit, timestamp)
    }

    pub fn finish(&mut self) -> Result<Vec<P010Frame>> {
        self.0.finish_as()
    }
}

unsafe fn display_aperture(output: &IMFMediaType, width: u32, height: u32) -> Aperture {
    for attribute in [MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_GEOMETRIC_APERTURE] {
        let mut area = MFVideoArea::default();
        let size = std::mem::size_of::<MFVideoArea>();
        let bytes = slice::from_raw_parts_mut(ptr::from_mut(&mut area).cast::<u8>(), size);
        let mut written = 0;
        if output
            .GetBlob(&attribute, bytes, Some(&mut written))
            .is_ok()
            && written as usize == size
            && area.OffsetX.fract == 0
            && area.OffsetY.fract == 0
        {
            let aperture = Aperture {
                x: area.OffsetX.value as u32,
                y: area.OffsetY.value as u32,
                width: area.Area.cx as u32,
                height: area.Area.cy as u32,
            };
            if aperture.fits(width, height) {
                return aperture;
            }
        }
    }
    Aperture::full(width, height)
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
        }
    }
}

struct Runtime;

impl Runtime {
    fn start() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(error);
            }
        }
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

fn pair(first: u32, second: u32) -> u64 {
    (u64::from(first) << 32) | u64::from(second)
}

unsafe fn sample_with_capacity(capacity: u32, alignment: u32) -> Result<IMFSample> {
    let buffer = if alignment == 0 {
        MFCreateMemoryBuffer(capacity)?
    } else {
        MFCreateAlignedMemoryBuffer(capacity, alignment - 1)?
    };
    let sample = MFCreateSample()?;
    sample.AddBuffer(&buffer)?;
    Ok(sample)
}

unsafe fn find_decoder(format: GUID, pixel: Option<GUID>) -> Result<IMFTransform> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: format,
    };
    let output = pixel.map(|subtype| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    });
    let mut activations = ptr::null_mut();
    let mut count = 0;
    MFTEnumEx(
        MFT_CATEGORY_VIDEO_DECODER,
        MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
        Some(&input),
        output.as_ref().map(|info| info as *const _),
        &mut activations,
        &mut count,
    )?;
    if activations.is_null() {
        return Err(Error::from(MF_E_TOPO_CODEC_NOT_FOUND));
    }
    let available = slice::from_raw_parts_mut(activations, count as usize);
    let mut found = None;
    for activation in available.iter_mut().filter_map(Option::take) {
        if found.is_none() {
            found = activation.ActivateObject::<IMFTransform>().ok();
        }
    }
    CoTaskMemFree(Some(activations.cast()));
    found.ok_or_else(|| Error::from(MF_E_TOPO_CODEC_NOT_FOUND))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_decoder_produces_nv12_from_an_annex_b_access_unit() {
        let mut decoder = Decoder::open_software(Codec::H264, 64, 32, 30).unwrap();
        decode_white_frame(&mut decoder);
    }

    #[test]
    fn windows_decoder_handles_dynamic_stream_resolution_change_without_stalling() {
        let mut decoder = Decoder::open_software(Codec::H264, 64, 32, 30).unwrap();
        let small = [
            0, 0, 0, 1, 0x09, 0x10, 0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x0a, 0xd9, 0x04, 0x5b, 0x01,
            0x10, 0, 0, 0x03, 0, 0x10, 0, 0, 0x03, 0x03, 0xc8, 0xf1, 0x22, 0x64, 0x80, 0, 0, 0, 1,
            0x68, 0xcb, 0x83, 0xcb, 0x20, 0, 0, 1, 0x65, 0x88, 0x84, 0x04, 0xbc, 0x98, 0xa0, 0,
            0x37, 0x85, 0x27, 0x27, 0x27, 0x5d, 0x75, 0xd7, 0x80,
        ];
        let large = include_bytes!("../test-data/white-640x360.h264");
        let mut frames = decoder.push(&small, 10_000).unwrap();
        frames.extend(decoder.push(large, 20_000).unwrap());
        frames.extend(decoder.finish().unwrap());
        assert!(
            frames.iter().any(|f| (f.width, f.height) == (64, 32)),
            "expected initial 64x32 frame before stream change"
        );
        assert!(
            frames.iter().any(|f| (f.width, f.height) == (640, 360)),
            "expected resized 640x360 frame after MF_E_TRANSFORM_STREAM_CHANGE"
        );
    }

    #[test]
    #[ignore = "requires a working D3D11 H.264 video decoder on the active display adapter"]
    fn d3d11_h264_returns_a_decoded_nv12_texture() {
        let mut decoder =
            Decoder::open_mode(Codec::H264, 640, 360, 30, PixelFormat::Nv12, true).unwrap();
        let unit = include_bytes!("../test-data/white-640x360.h264");
        let mut frames = decoder.push(unit, 12_345).unwrap();
        frames.extend(decoder.finish().unwrap());
        assert_white_frame(&frames, 640, 360);
        assert!(decoder.hardware_frame);
    }

    #[test]
    #[ignore = "requires a D3D11 H.264 decoder on the active graphics adapter"]
    fn d3d11_h264_zero_copy_produces_gpu_frame_on_shared_device() {
        let mut decoder =
            Decoder::open_mode(Codec::H264, 640, 360, 30, PixelFormat::Nv12, true).unwrap();
        decoder.set_zero_copy(true);
        let unit = include_bytes!("../test-data/white-640x360.h264");
        let mut frames = decoder.push(unit, 12_345).unwrap();
        frames.extend(decoder.finish().unwrap());
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!((frame.width, frame.height), (640, 360));
        assert!(frame.bytes.is_empty(), "zero-copy frame must not allocate CPU bytes");
        let gpu = frame.gpu_frame.as_ref().expect("expected GpuFrame");
        assert_eq!((gpu.width, gpu.height), (640, 360));
        assert_eq!(gpu.format(), DXGI_FORMAT_NV12);
        let (shared_dev, _) =
            unsafe { crate::d3d_video::hardware_device(windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_BGRA_SUPPORT) }
                .unwrap();
        assert_eq!(
            gpu.device_raw(),
            shared_dev.as_raw() as usize,
            "decoder and presenter must share the exact same ID3D11Device"
        );
        assert!(decoder.hardware_frame);
    }

    #[test]
    #[ignore = "requires the Windows HEVC extension and a D3D11 HEVC Main 10 decoder"]
    fn d3d11_hevc_main10_returns_a_decoded_p010_texture() {
        decode_p010_fixture(
            Codec::Hevc,
            include_bytes!("../test-data/white-pq-640x360.hevc"),
        );
    }

    #[test]
    #[ignore = "requires the Windows AV1 extension and a D3D11 AV1 Main decoder"]
    fn d3d11_av1_main10_returns_a_decoded_p010_texture() {
        decode_p010_fixture(
            Codec::Av1,
            include_bytes!("../test-data/white-pq-640x360.obu"),
        );
    }

    fn decode_p010_fixture(codec: Codec, unit: &[u8]) {
        let mut decoder =
            P010Decoder(Decoder::open_mode(codec, 640, 360, 30, PixelFormat::P010, true).unwrap());
        let mut frames = decoder.push(unit, 12_345).unwrap();
        frames.extend(decoder.finish().unwrap());
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(
            (frame.width, frame.height, frame.timestamp),
            (640, 360, Some(12_345))
        );
        let y_len = 640 * 360 * 2;
        assert_eq!(frame.bytes.len(), y_len * 3 / 2);
        let read_sample = |bytes: &[u8]| u16::from_le_bytes([bytes[0], bytes[1]]);
        assert!(frame.bytes[..y_len]
            .chunks_exact(2)
            .map(read_sample)
            .all(|luma| luma >> 6 >= 930 && luma & 63 == 0));
        assert!(frame.bytes[y_len..]
            .chunks_exact(2)
            .map(read_sample)
            .all(|chroma| (509..=515).contains(&(chroma >> 6)) && chroma & 63 == 0));
        assert!(decoder.0.hardware_frame);
    }

    fn decode_white_frame(decoder: &mut Decoder) {
        // Baseline H.264 with one 64×32 white frame and no external file dependency.
        let white_frame = [
            0, 0, 0, 1, 0x09, 0x10, 0, 0, 0, 1, 0x67, 0x42, 0xc0, 0x0a, 0xd9, 0x04, 0x5b, 0x01,
            0x10, 0, 0, 0x03, 0, 0x10, 0, 0, 0x03, 0x03, 0xc8, 0xf1, 0x22, 0x64, 0x80, 0, 0, 0, 1,
            0x68, 0xcb, 0x83, 0xcb, 0x20, 0, 0, 1, 0x65, 0x88, 0x84, 0x04, 0xbc, 0x98, 0xa0, 0,
            0x37, 0x85, 0x27, 0x27, 0x27, 0x5d, 0x75, 0xd7, 0x80,
        ];
        let mut frames = decoder.push(&white_frame, 12_345).unwrap();
        frames.extend(decoder.finish().unwrap());
        assert_white_frame(&frames, 64, 32);
    }

    fn assert_white_frame(frames: &[Nv12Frame], width: u32, height: u32) {
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(
            (frame.width, frame.height, frame.timestamp),
            (width, height, Some(12_345))
        );
        let y_len = (width * height) as usize;
        assert_eq!(frame.bytes.len(), y_len * 3 / 2);
        assert!(frame.bytes[..y_len].iter().all(|&luma| luma >= 230));
        assert!(frame.bytes[y_len..]
            .iter()
            .all(|&chroma| (126..=130).contains(&chroma)));
    }

    #[test]
    fn collect_exhausted_preserves_produced_frames_and_errors_on_zero() {
        assert!(collect_exhausted_result(1).is_ok());
        assert!(collect_exhausted_result(3).is_ok());
        let err = collect_exhausted_result(0).unwrap_err();
        assert_eq!(err.code(), E_UNEXPECTED);
    }

    #[test]
    fn validate_output_stride_rejects_underflow_and_negative_dib_pitch() {
        assert_eq!(validate_output_stride(1920, PixelFormat::Nv12, None), Some(1920));
        assert_eq!(
            validate_output_stride(1920, PixelFormat::Nv12, Some(2048)),
            Some(2048)
        );
        assert_eq!(validate_output_stride(1920, PixelFormat::Nv12, Some(1024)), None);
        // Negative INT32 stride cast to UINT32 (bottom-up DIB) exceeds max_stride.
        assert_eq!(
            validate_output_stride(1920, PixelFormat::Nv12, Some((-1920i32) as u32)),
            None
        );
        // Packed 4:4:4 promotes planar pitch up to row_bytes while still rejecting negative/huge stride.
        assert_eq!(
            validate_output_stride(1920, PixelFormat::Ayuv, Some(1920)),
            Some(1920 * 4)
        );
        assert_eq!(
            validate_output_stride(1920, PixelFormat::Ayuv, Some((-7680i32) as u32)),
            None
        );
    }
}
