use crate::{
    announce,
    audio::Layout as AudioLayout,
    codec_support::CodecSupport,
    video::Codec,
};
use anyhow::{anyhow, ensure, Result};

use super::types::{SessionDisplay, MAX_VIDEO_KBPS, MIN_VIDEO_KBPS, VIDEO_FEC_PERCENTAGE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Mode {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: u32,
}

impl From<SessionDisplay> for Mode {
    fn from(output: SessionDisplay) -> Self {
        Self {
            width: output.width,
            height: output.height,
            fps: output.fps,
        }
    }
}

impl Mode {
    pub(super) fn session_display(&self, display: u32) -> SessionDisplay {
        SessionDisplay {
            display,
            width: self.width,
            height: self.height,
            fps: self.fps,
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self> {
        let [width, height, fps]: [&str; 3] = value
            .split('x')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| anyhow!("invalid video mode ({value})"))?;
        let raw_width: u32 = width.parse()?;
        let raw_height: u32 = height.parse()?;
        let fps: u32 = fps.parse()?;
        let mode = Self {
            width: if raw_width > 1 { raw_width & !1 } else { raw_width },
            height: if raw_height > 1 { raw_height & !1 } else { raw_height },
            fps,
        };
        ensure!(
            mode.supported(),
            "unsupported video mode ({raw_width}x{raw_height}@{fps}fps; allowed: 64..=8192 dimensions, 1..=480 fps)"
        );
        Ok(mode)
    }

    pub(super) fn supported(self) -> bool {
        let within_8k = (64..=8192).contains(&self.width) && (64..=8192).contains(&self.height);
        within_8k && self.width % 2 == 0 && self.height % 2 == 0 && (1..=480).contains(&self.fps)
    }

    pub(crate) fn av1_dimensions_supported(width: u32, height: u32) -> bool {
        let even = width % 2 == 0 && height % 2 == 0;
        let landscape = (64..=3840).contains(&width) && (64..=2160).contains(&height);
        let portrait = (64..=2160).contains(&width) && (64..=3840).contains(&height);
        even && (landscape || portrait)
    }

    pub(crate) fn av1_supported(self) -> bool {
        Self::av1_dimensions_supported(self.width, self.height) && (1..=120).contains(&self.fps)
    }

    pub(crate) fn clamp_for_av1(width: u32, height: u32, fps: u32) -> (u32, u32, u32) {
        let clamped_fps = fps.clamp(1, 120);
        let mut w = (width & !1).max(64);
        let mut h = (height & !1).max(64);
        let (max_w, max_h) = if h > w {
            (2160u32, 3840u32)
        } else {
            (3840u32, 2160u32)
        };
        if w > max_w || h > max_h {
            let scale = (f64::from(max_w) / f64::from(w)).min(f64::from(max_h) / f64::from(h));
            w = (((f64::from(w) * scale).floor() as u32) & !1).clamp(64, max_w);
            h = (((f64::from(h) * scale).floor() as u32) & !1).clamp(64, max_h);
        }
        (w, h, clamped_fps)
    }

    pub(super) fn negotiate(self, body: &str, codecs: CodecSupport) -> Result<Offer, u16> {
        self.negotiate_with_audio_channels(body, codecs, 8)
    }

    pub(super) fn negotiate_with_audio_channels(
        self,
        body: &str,
        codecs: CodecSupport,
        audio_channels: usize,
    ) -> Result<Offer, u16> {
        let offer = announce::parse(body.as_bytes()).ok_or(400u16)?;
        let encryption = offer.encryption | if offer.nv_flags & 0x20 != 0 { 4 } else { 0 };
        if encryption & 7 != 7 {
            return Err(403);
        }
        if !self.supported() {
            return Err(461);
        }
        let codec = match (offer.codec, offer.hdr, offer.chroma) {
            (0, 0, 0) => Codec::Avc,
            (1, 0, 0) if codecs.hevc >= 2 => Codec::Hevc,
            (2, 0, 0) if codecs.av1 >= 2 && self.av1_supported() => Codec::Av1,
            (1, 1, 0) if codecs.hevc >= 3 => Codec::HevcMain10,
            (1, 0, 1) if codecs.hevc >= 2 && codecs.yuv444[1] => Codec::Hevc444,
            (1, 1, 1) if codecs.hevc >= 3 && codecs.yuv444_10[1] => Codec::Hevc444Main10,
            _ => return Err(461),
        };
        let audio =
            AudioLayout::negotiate(offer.channels, offer.mask, audio_channels).ok_or(461u16)?;
        let offer_width = if offer.width > 1 {
            offer.width & !1
        } else {
            offer.width
        };
        let offer_height = if offer.height > 1 {
            offer.height & !1
        } else {
            offer.height
        };
        if offer_width != i64::from(self.width)
            || offer_height != i64::from(self.height)
            || offer.fps != i64::from(self.fps)
            || !(256..=1472).contains(&offer.packet_size)
            || !(0..=255).contains(&offer.fec_min)
            || offer.control != 13
            || !matches!(offer.packet_duration, 5 | 10 | 20 | 40 | 60)
            || (audio != AudioLayout::Stereo && offer.quality != 0)
        {
            return Err(461);
        }
        let video_kbps = if offer.configured == 0 {
            offer.bitrate
        } else {
            // The macOS Host always streams the standard audio quality.
            i64::from(announce::pl_announced_bitrate(
                offer.configured,
                VIDEO_FEC_PERCENTAGE as i32,
                false,
                audio.channels() as i32,
            ))
        };
        if video_kbps < MIN_VIDEO_KBPS {
            return Err(461);
        }
        Ok(Offer {
            codec,
            bitrate_kbps: video_kbps.min(MAX_VIDEO_KBPS) as u32,
            packet_size: offer.packet_size as usize,
            min_fec: offer.fec_min as u32,
            audio_ms: offer.packet_duration as u32,
            audio,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Offer {
    pub(super) codec: Codec,
    pub(super) bitrate_kbps: u32,
    pub(super) packet_size: usize,
    pub(super) min_fec: u32,
    pub(super) audio_ms: u32,
    pub(super) audio: AudioLayout,
}
