mod capture;
mod cursor;
mod hdr;
mod live_capture;
mod mode;
mod rate_control;
mod sender;
mod source;
mod stream;

use capture::Capture;
use crate::video_control::RateRequest;

pub(crate) use live_capture::{Change, LiveCapture};
pub use mode::{encoder_path, Mode};
pub(crate) use mode::{announce_failure_code, announce_failure_reason, AnnounceFailure};
pub(crate) use cursor::{is_cursor_hidden_for_game, note_hidden_cursor_motion};
pub(crate) use source::{secure_desktop_active, session_locked};
pub use stream::stream;

#[cfg(test)]
pub(crate) const TEST_STEREO_SDP: &str = "a=x-nv-audio.surround.channelMask:3\r\na=x-nv-audio.surround.AudioQuality:0\r\na=x-nv-video[0].maxNumReferenceFrames:1\r\na=x-nv-video[0].videoEncoderSlicesPerFrame:1\r\na=x-nv-vqos[0].bw.maximumBitrateKbps:8000\r\na=x-nv-vqos[0].bitStreamFormat:0\r\na=x-ss-general.encryptionEnabled:7\r\na=x-nv-aqos.packetDuration:5\r\na=x-nv-audio.surround.numChannels:2\r\na=x-nv-video[0].clientViewportWd:1280\r\na=x-nv-video[0].clientViewportHt:720\r\na=x-nv-video[0].maxFPS:30\r\na=x-nv-video[0].encoderCscMode:3\r\na=x-nv-video[0].packetSize:1024\r\n";

#[cfg(test)]
mod tests;
