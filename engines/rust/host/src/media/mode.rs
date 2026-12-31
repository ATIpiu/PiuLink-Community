use crate::{
    codec::Codec,
    encoder_policy::{Backend, Selection},
};
use anyhow::{ensure, Context, Result};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnnounceFailure {
    BadRequest,
    Forbidden,
}

impl std::fmt::Display for AnnounceFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::BadRequest => "invalid RTSP announcement",
            Self::Forbidden => "mandatory stream encryption missing",
        })
    }
}

impl std::error::Error for AnnounceFailure {}

pub(crate) fn announce_failure_code(error: &anyhow::Error) -> u16 {
    match error.downcast_ref::<AnnounceFailure>() {
        Some(AnnounceFailure::BadRequest) => 400,
        Some(AnnounceFailure::Forbidden) => 403,
        None => 461,
    }
}

pub(crate) fn announce_failure_reason(error: &anyhow::Error) -> &'static str {
    if let Some(failure) = error.downcast_ref::<AnnounceFailure>() {
        return match failure {
            AnnounceFailure::BadRequest => "bad_request",
            AnnounceFailure::Forbidden => "encryption_required",
        };
    }
    let msg = format!("{error:#}");
    if msg.contains("announced mode differs from launch") {
        "launch_mode_mismatch"
    } else if msg.contains("unsupported video frame rate") {
        "unsupported_fps"
    } else if msg.contains("unsupported video codec") {
        "unsupported_codec"
    } else if msg.contains("unsupported 10-bit video mode") {
        "unsupported_hdr_10bit"
    } else if msg.contains("unsupported chroma sampling mode") {
        "unsupported_chroma_444"
    } else if msg.contains("invalid FEC percentage") {
        "invalid_fec"
    } else if msg.contains("unsupported audio channel count") {
        "unsupported_audio_channels"
    } else if msg.contains("unsupported video dimensions or packet size") {
        "unsupported_dimensions_or_packet"
    } else if msg.contains("packet duration") || msg.contains("audio packet") {
        "unsupported_audio_duration"
    } else {
        "unsupported_stream_config"
    }
}

#[derive(Clone, Copy)]
pub struct Mode {
    pub(super) control_v13: bool,
    pub(super) adaptive: bool,
    pub(super) codec: Codec,
    pub(super) encoder: Backend,
    pub(super) encoder_options: crate::engine_config::EncoderOptions,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: u32,
    pub(super) rate: crate::frame_rate::FrameRate,
    pub(super) packet: usize,
    pub(super) min_fec: u32,
    pub(super) fec_percentage: u32,
    pub(super) reference_limit: u32,
    pub(super) csc: u32,
    pub(super) main10: bool,
    pub(super) chroma444: bool,
    pub(super) bitrate_kbps: u32,
    pub(super) link_kbps: u32,
    pub(super) audio_ms: u32,
    pub(super) audio_bps: i32,
    pub(super) audio_layout: crate::stream_budget::AudioLayout,
    pub(super) video_qos: bool,
    pub(super) audio_qos: bool,
    pub(super) idr_storm_pacing: bool,
}
impl Mode {
    pub fn with_encoder_options(mut self, options: crate::engine_config::EncoderOptions) -> Self {
        self.encoder_options = options;
        self
    }

    pub(super) fn set_bitrate(&mut self, kbps: u32) {
        self.bitrate_kbps = kbps;
        let with_fec = (u64::from(kbps) * u64::from(100 + self.fec_percentage)) / 100;
        self.link_kbps = u32::try_from(with_fec)
            .unwrap_or(u32::MAX)
            .saturating_add((self.audio_bps as u32).div_ceil(1000));
    }
    pub fn check_launch(self, requested: Option<&str>) -> Result<Self> {
        if let Some(mode) = requested {
            let exact = format!("{}x{}x{}", self.width, self.height, self.fps);
            let aligned_matches = {
                let mut parts = mode.split('x');
                match (parts.next(), parts.next(), parts.next(), parts.next()) {
                    (Some(w), Some(h), Some(f), None) => match (w.parse::<u32>(), h.parse::<u32>(), f.parse::<u32>()) {
                        (Ok(w), Ok(h), Ok(f)) => {
                            let fps_matches = self.fps > 0
                                && self.fps <= f
                                && f.saturating_sub(self.fps) <= 1;
                            (w & !1) == self.width && (h & !1) == self.height && fps_matches
                        }
                        _ => false,
                    },
                    _ => false,
                }
            };
            ensure!(
                mode == exact || aligned_matches,
                "announced mode differs from launch (announced={exact}, requested={mode})"
            );
        }
        Ok(self)
    }
    pub fn negotiate(
        s: &str,
        host: Option<&str>,
        custom: Option<crate::stream_budget::AudioLayout>,
        encoder: Selection,
        fec_percentage: u32,
    ) -> Result<Self> {
        let offer = crate::announce::parse(s.as_bytes())
            .context(AnnounceFailure::BadRequest)?;
        ensure!(
            (1..=480).contains(&offer.fps),
            "unsupported video frame rate (fps={})",
            offer.fps
        );
        let codec = match offer.codec {
            0 => Codec::Avc,
            1 if encoder.support.hevc >= 2 => Codec::Hevc,
            2 if encoder.support.av1 >= 2 => Codec::Av1,
            _ => anyhow::bail!(
                "unsupported video codec (offer={}, hevc_support={}, av1_support={})",
                offer.codec,
                encoder.support.hevc,
                encoder.support.av1
            ),
        };
        let main10 = match codec {
            Codec::Avc => false,
            Codec::Hevc => encoder.support.hevc >= 3,
            Codec::Av1 => encoder.support.av1 >= 3,
        };
        ensure!(
            offer.hdr == 0 || (offer.hdr == 1 && offer.control == 13 && main10),
            "unsupported 10-bit video mode (hdr={}, control={}, codec={}, main10_support={main10})",
            offer.hdr,
            offer.control,
            codec.format()
        );
        let yuv444 = if offer.hdr == 1 {
            encoder.support.yuv444_10[codec.index()]
        } else {
            encoder.support.yuv444[codec.index()]
        };
        ensure!(
            offer.chroma == 0 || (offer.chroma == 1 && yuv444),
            "unsupported chroma sampling mode (chroma={}, hdr={}, codec={}, yuv444_support={yuv444})",
            offer.chroma,
            offer.hdr,
            codec.format()
        );
        let encryption = offer.encryption | if offer.nv_flags & 0x20 != 0 { 4 } else { 0 };
        if encryption & 7 != 7 {
            return Err(anyhow::Error::new(AnnounceFailure::Forbidden)
                .context("encrypted control, video and audio required"));
        }
        ensure!(
            (1..=255).contains(&fec_percentage),
            "invalid FEC percentage (fec={fec_percentage})"
        );
        let budget = crate::stream_budget::StreamBudget::from_offer(
            &offer,
            host,
            custom,
            fec_percentage,
        )
        .with_context(|| format!("unsupported audio channel count (channels={})", offer.channels))?;
        let m = Self {
            control_v13: offer.control == 13,
            adaptive: false,
            codec,
            encoder: encoder.backend,
            encoder_options: Default::default(),
            width: offer.width.try_into()?,
            height: offer.height.try_into()?,
            fps: offer.fps.try_into()?,
            rate: crate::frame_rate::FrameRate::negotiated(
                offer.fps.try_into()?,
                offer.refresh.try_into()?,
            ),
            audio_ms: offer.packet_duration.try_into()?,
            bitrate_kbps: budget.video_kbps.try_into()?,
            link_kbps: if offer.configured > 0 {
                offer.configured.try_into()?
            } else {
                u32::try_from(
                    u64::try_from(budget.video_kbps)? * u64::from(100 + fec_percentage) / 100,
                )?
            },
            audio_bps: budget.audio_bps,
            audio_layout: budget.layout,
            video_qos: offer.video_qos != 0,
            audio_qos: offer.audio_qos != 0,
            idr_storm_pacing: false,
            csc: offer.colorspace.try_into()?,
            main10: offer.hdr == 1,
            chroma444: offer.chroma == 1,
            packet: offer.packet_size.try_into()?,
            min_fec: offer.fec_min.try_into()?,
            fec_percentage,
            reference_limit: offer.refs.try_into()?,
        };
        crate::audio::packet_duration_samples(m.audio_ms)?;
        ensure!(
            (64..=8192).contains(&m.width)
                && (64..=8192).contains(&m.height)
                && (100..=500_000).contains(&m.bitrate_kbps)
                && m.csc <= if m.main10 { 5 } else { 3 }
                && m.width % 2 == 0
                && m.height % 2 == 0
                && (256..=1472).contains(&m.packet),
            "unsupported video dimensions or packet size (w={}, h={}, bitrate_kbps={}, csc={}, main10={}, packet={})",
            m.width,
            m.height,
            m.bitrate_kbps,
            m.csc,
            m.main10,
            m.packet
        );
        Ok(m)
    }

    #[cfg(test)]
    pub(super) fn from_sdp(
        s: &str,
        host: Option<&str>,
        custom: Option<crate::stream_budget::AudioLayout>,
    ) -> Result<Self> {
        Self::negotiate(
            s,
            host,
            custom,
            Selection {
                backend: Backend::Nvenc,
                support: crate::codec_support::CodecSupport {
                    hevc: 3,
                    av1: 3,
                    yuv444: [true; 3],
                    yuv444_10: [true; 3],
                    invalidate: true,
                },
            },
            crate::stream_budget::DEFAULT_FEC_PERCENT,
        )
    }
}

pub fn encoder_path() -> Result<PathBuf> {
    let path = match std::env::var_os("PIULINK_FFMPEG").filter(|_| {
        std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new("--installed"))
    }) {
        Some(path) => PathBuf::from(path),
        None => std::env::current_exe()?
            .with_file_name("codecs")
            .join("ffmpeg.exe"),
    };
    ensure!(
        path.is_absolute() && path.is_file(),
        "missing Windows FFmpeg executable in codecs"
    );
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_launch_accepts_odd_width_and_height_aligned_to_even_announce() {
        let mode = Mode::from_sdp(super::super::TEST_STEREO_SDP, None, None).unwrap();
        assert!(mode.check_launch(Some("1280x720x30")).is_ok());
        assert!(mode.check_launch(Some("1281x720x30")).is_ok());
        assert!(mode.check_launch(Some("1280x721x30")).is_ok());
        assert!(mode.check_launch(Some("1281x721x30")).is_ok());
        assert!(mode.check_launch(Some("1282x720x30")).is_err());
        assert!(mode.check_launch(Some("1279x720x30")).is_err());
    }
}
