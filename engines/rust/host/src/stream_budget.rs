use crate::announce::{pl_announced_bitrate, Offer};

pub const FEC_PERCENT: i32 = 20;

pub struct StereoBudget {
    pub video_kbps: i64,
    pub audio_bps: i32,
}

impl StereoBudget {
    pub fn from_offer(offer: &Offer, host: Option<&str>) -> Self {
        // Legacy stereo clients signal low quality with an unspecified Host.
        let high_quality = host.map_or(offer.quality != 0, |h| !h.contains("0.0.0.0"));
        let video_kbps = if offer.configured == 0 {
            offer.bitrate
        } else {
            i64::from(pl_announced_bitrate(
                offer.configured,
                FEC_PERCENT,
                high_quality,
                2,
            ))
        };
        Self {
            video_kbps,
            audio_bps: if high_quality { 512_000 } else { 96_000 },
        }
    }
}
