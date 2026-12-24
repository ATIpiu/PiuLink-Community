mod bitstream;

use super::{
    d3d11va_hevc::D3d11vaHevcDecoder, Codec, DecodedFrame, Decoder, PixelFormat, MAX_ACCESS_UNIT,
};
use crate::GpuFrame;
use windows::{
    core::{Error, Result},
    Win32::{Foundation::E_INVALIDARG, Media::MediaFoundation::MF_E_UNSUPPORTED_FORMAT},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Packed444Format {
    /// One byte each for V, U, Y and alpha at every pixel.
    Ayuv,
    /// Little-endian U:10, Y:10, V:10 and alpha:2 in each 32-bit pixel.
    Y410,
}

impl Packed444Format {
    fn pixel(self) -> PixelFormat {
        match self {
            Self::Ayuv => PixelFormat::Ayuv,
            Self::Y410 => PixelFormat::Y410,
        }
    }
}

pub struct Packed444Frame {
    pub width: u32,
    pub height: u32,
    pub timestamp: Option<i64>,
    pub bytes: Vec<u8>,
    pub gpu_frame: Option<GpuFrame>,
    pub format: Packed444Format,
}

enum Decoder444Backend {
    MediaFoundation(Decoder),
    NativeD3d11vaHevc(D3d11vaHevcDecoder),
}

pub struct Decoder444 {
    backend: Decoder444Backend,
    codec: Codec,
    format: Packed444Format,
    verified: bool,
}

impl Decoder444 {
    pub fn open(
        codec: Codec,
        format: Packed444Format,
        width: u32,
        height: u32,
        fps: u16,
    ) -> Result<Self> {
        select_444_backend(
            codec,
            format,
            || Self::new(codec, format, width, height, fps, true),
            || Self::open_native_d3d11va_hevc(width, height, fps),
            || Self::open_software(codec, format, width, height, fps),
        )
    }

    pub(crate) fn open_native_d3d11va_hevc(width: u32, height: u32, fps: u16) -> Result<Self> {
        Ok(Self {
            backend: Decoder444Backend::NativeD3d11vaHevc(D3d11vaHevcDecoder::open(
                width, height, fps,
            )?),
            codec: Codec::Hevc,
            format: Packed444Format::Ayuv,
            verified: false,
        })
    }

    pub(crate) fn open_software(
        codec: Codec,
        format: Packed444Format,
        width: u32,
        height: u32,
        fps: u16,
    ) -> Result<Self> {
        Self::new(codec, format, width, height, fps, false)
    }

    fn new(
        codec: Codec,
        format: Packed444Format,
        width: u32,
        height: u32,
        fps: u16,
        hardware: bool,
    ) -> Result<Self> {
        Ok(Self {
            backend: Decoder444Backend::MediaFoundation(Decoder::open_mode(
                codec,
                width,
                height,
                fps,
                format.pixel(),
                hardware,
            )?),
            codec,
            format,
            verified: false,
        })
    }

    pub fn push(&mut self, unit: &[u8], timestamp: i64) -> Result<Vec<Packed444Frame>> {
        if unit.is_empty() || unit.len() > MAX_ACCESS_UNIT {
            return Err(Error::from(E_INVALIDARG));
        }
        self.verified = bitstream::validate(self.codec, self.format, unit, self.verified)
            .filter(|&verified| verified)
            .ok_or_else(|| {
                Error::new(
                    MF_E_UNSUPPORTED_FORMAT,
                    "The source does not confirm the negotiated 4:4:4 format and bit depth",
                )
            })?;
        match &mut self.backend {
            Decoder444Backend::MediaFoundation(decoder) => {
                let frames = decoder.push_as::<()>(unit, timestamp)?;
                Ok(self.pack(frames))
            }
            Decoder444Backend::NativeD3d11vaHevc(decoder) => decoder.push(unit, timestamp),
        }
    }

    pub fn uses_d3d11(&self) -> bool {
        match &self.backend {
            Decoder444Backend::MediaFoundation(decoder) => decoder.uses_d3d11(),
            Decoder444Backend::NativeD3d11vaHevc(_) => true,
        }
    }

    pub(crate) fn shared_device_epoch_mismatch(&self) -> bool {
        match &self.backend {
            Decoder444Backend::MediaFoundation(decoder) => decoder.shared_device_epoch_mismatch(),
            Decoder444Backend::NativeD3d11vaHevc(decoder) => {
                decoder.shared_device_epoch_mismatch()
            }
        }
    }

    pub(crate) fn set_zero_copy(&mut self, enabled: bool) {
        match &mut self.backend {
            Decoder444Backend::MediaFoundation(decoder) => decoder.set_zero_copy(enabled),
            Decoder444Backend::NativeD3d11vaHevc(decoder) => decoder.set_zero_copy(enabled),
        }
    }

    pub(crate) fn set_full_color_range(&mut self, full: bool) {
        if let Decoder444Backend::NativeD3d11vaHevc(decoder) = &mut self.backend {
            decoder.set_full_color_range(full);
        }
    }

    pub fn backend_name(&self) -> &'static str {
        if self.uses_d3d11() {
            "d3d11va"
        } else {
            "software"
        }
    }

    pub(crate) fn is_native_d3d11va(&self) -> bool {
        matches!(self.backend, Decoder444Backend::NativeD3d11vaHevc(_))
    }

    pub fn finish(&mut self) -> Result<Vec<Packed444Frame>> {
        match &mut self.backend {
            Decoder444Backend::MediaFoundation(decoder) => {
                let frames = decoder.finish_as::<()>()?;
                Ok(self.pack(frames))
            }
            Decoder444Backend::NativeD3d11vaHevc(decoder) => decoder.finish(),
        }
    }

    fn pack(&self, frames: Vec<DecodedFrame<()>>) -> Vec<Packed444Frame> {
        frames
            .into_iter()
            .map(|frame| Packed444Frame {
                width: frame.width,
                height: frame.height,
                timestamp: frame.timestamp,
                bytes: frame.bytes,
                gpu_frame: frame.gpu_frame,
                format: self.format,
            })
            .collect()
    }
}

fn select_444_backend<T, E, F1, F2, F3>(
    codec: Codec,
    format: Packed444Format,
    try_mf_hw: F1,
    try_native_d3d11va: F2,
    try_mf_sw: F3,
) -> std::result::Result<T, E>
where
    F1: FnOnce() -> std::result::Result<T, E>,
    F2: FnOnce() -> std::result::Result<T, E>,
    F3: FnOnce() -> std::result::Result<T, E>,
{
    try_mf_hw()
        .or_else(|err| {
            if codec == Codec::Hevc && format == Packed444Format::Ayuv {
                try_native_d3d11va()
            } else {
                Err(err)
            }
        })
        .or_else(|_| try_mf_sw())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn hevc_ayuv_fallback_order_tries_mf_hw_then_native_d3d11va_then_mf_sw() {
        let tried = RefCell::new(Vec::new());
        let chosen = select_444_backend(
            Codec::Hevc,
            Packed444Format::Ayuv,
            || {
                tried.borrow_mut().push("mf-hw");
                Err("no hevc mft")
            },
            || {
                tried.borrow_mut().push("native-d3d11va");
                Ok("native-d3d11va")
            },
            || {
                tried.borrow_mut().push("mf-sw");
                Ok("mf-sw")
            },
        );
        assert_eq!(chosen, Ok("native-d3d11va"));
        assert_eq!(*tried.borrow(), vec!["mf-hw", "native-d3d11va"]);

        let tried_all = RefCell::new(Vec::new());
        let sw_fallback = select_444_backend(
            Codec::Hevc,
            Packed444Format::Ayuv,
            || {
                tried_all.borrow_mut().push("mf-hw");
                Err("no mf-hw")
            },
            || {
                tried_all.borrow_mut().push("native-d3d11va");
                Err("no native")
            },
            || {
                tried_all.borrow_mut().push("mf-sw");
                Ok("mf-sw")
            },
        );
        assert_eq!(sw_fallback, Ok("mf-sw"));
        assert_eq!(*tried_all.borrow(), vec!["mf-hw", "native-d3d11va", "mf-sw"]);

        // Non-AYUV or non-HEVC must skip native D3D11VA HEVC RExt.
        for (codec, format) in [
            (Codec::Hevc, Packed444Format::Y410),
            (Codec::Av1, Packed444Format::Ayuv),
            (Codec::Av1, Packed444Format::Y410),
        ] {
            let order = RefCell::new(Vec::new());
            let selected = select_444_backend(
                codec,
                format,
                || {
                    order.borrow_mut().push("mf-hw");
                    Err("no mf-hw")
                },
                || {
                    order.borrow_mut().push("native-d3d11va");
                    Ok("native-d3d11va")
                },
                || {
                    order.borrow_mut().push("mf-sw");
                    Ok("mf-sw")
                },
            );
            assert_eq!(selected, Ok("mf-sw"));
            assert_eq!(*order.borrow(), vec!["mf-hw", "mf-sw"]);
        }
    }

    #[test]
    #[ignore = "requires a GPU supporting DXVA_ModeHEVC_VLD_Main_444 (AYUV) short-slice decoding"]
    fn native_d3d11va_hevc_retains_individual_chroma_values_via_decoder444() {
        let clip = include_bytes!("../../test-data/chroma444-8.hevc");
        let mut decoder = Decoder444::open_native_d3d11va_hevc(640, 360, 30)
            .expect("native D3D11VA HEVC 4:4:4 open failed");
        assert!(decoder.uses_d3d11());
        let mut frames = decoder.push(clip, 1234).unwrap();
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
    #[ignore = "requires Windows HEVC RExt and D3D11 4:4:4 decoder surfaces"]
    fn hevc_retains_individual_chroma_values_in_real_d3d11_textures() {
        verify(
            Codec::Hevc,
            Packed444Format::Ayuv,
            include_bytes!("../../test-data/chroma444-8.hevc"),
            true,
        );
        verify(
            Codec::Hevc,
            Packed444Format::Y410,
            include_bytes!("../../test-data/chroma444-10.hevc"),
            true,
        );
    }

    #[test]
    #[ignore = "requires the Windows AV1 High 4:4:4 decoder"]
    fn av1_high_preserves_chroma_values_with_software_fallback() {
        verify(
            Codec::Av1,
            Packed444Format::Ayuv,
            include_bytes!("../../test-data/chroma444-8.obu"),
            false,
        );
        verify(
            Codec::Av1,
            Packed444Format::Y410,
            include_bytes!("../../test-data/chroma444-10.obu"),
            false,
        );
    }

    fn verify(codec: Codec, format: Packed444Format, clip: &[u8], hardware: bool) {
        let mut decoder = Decoder444::new(codec, format, 640, 360, 30, hardware)
            .unwrap_or_else(|error| panic!("{codec:?} {format:?} open failed: {error}"));
        let mut frames = decoder.push(clip, 1234).unwrap();
        frames.extend(decoder.finish().unwrap());
        assert_eq!(frames.len(), 1);
        let frame = &frames[0];
        assert_eq!(
            (frame.width, frame.height, frame.timestamp, frame.format),
            (640, 360, Some(1234), format)
        );
        assert_eq!(frame.bytes.len(), 640 * 360 * 4);
        let is_hw_frame = match &decoder.backend {
            Decoder444Backend::MediaFoundation(mf) => mf.hardware_frame,
            Decoder444Backend::NativeD3d11vaHevc(_) => true,
        };
        assert_eq!(is_hw_frame, hardware);
        let uv = |x: usize, y: usize| {
            let at = (y * 640 + x) * 4;
            let pixel = &frame.bytes[at..at + 4];
            match format {
                Packed444Format::Ayuv => (u16::from(pixel[1]), u16::from(pixel[0])),
                Packed444Format::Y410 => {
                    let word = u32::from_le_bytes(pixel.try_into().unwrap());
                    ((word & 1023) as u16, ((word >> 20) & 1023) as u16)
                }
            }
        };
        let factor = if format == Packed444Format::Y410 {
            4
        } else {
            1
        };
        assert_eq!(uv(32, 32), (32 * factor, 48 * factor));
        assert_eq!(uv(33, 32), (224 * factor, 48 * factor));
        assert_eq!(uv(32, 33), (32 * factor, 208 * factor));
        assert_eq!(uv(33, 33), (224 * factor, 208 * factor));
    }
}
