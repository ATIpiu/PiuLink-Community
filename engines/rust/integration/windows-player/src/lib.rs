#![cfg(windows)]

mod decode;
pub mod decode_probe;
mod bitrate;
mod d3d_video;
mod input;
#[path = "../../wire/gamepad.rs"]
mod gamepad;
mod control;
mod audio;
#[path = "../../wire/audio_sender.rs"]
mod audio_sender;
#[path = "../../wire/media_crypto.rs"]
mod media_crypto;
mod playback;
mod presentation;
mod video_surface;
#[cfg(test)]
#[path = "../../wire/fec.rs"]
mod fec;
mod receive;
#[path = "../../wire/recovery.rs"]
mod recovery;
mod rtsp;
#[path = "../../wire/rtsp_record.rs"]
mod rtsp_record;
#[allow(dead_code)]
#[path = "../../wire/client_sdp_offer.rs"]
mod sdp;
#[path = "../../wire/video_cipher.rs"]
mod video_cipher;
#[path = "../../wire/video_header.rs"]
mod video_header;
#[path = "../../wire/keyboard.rs"]
mod keyboard;
#[path = "../../wire/pointer.rs"]
mod pointer;
#[cfg(test)]
#[path = "../../wire/video_sender.rs"]
mod video_sender;

pub use control::canonical_socket_addr;
pub use d3d_video::GpuFrame;
pub use decode::{
    Codec, Decoder, Decoder444, Nv12Frame, P010Decoder, P010Frame, Packed444Format, Packed444Frame,
};
pub use bitrate::{AutoBitratePreference, BitrateController, BitrateSample, BitrateTelemetry};
pub use input::Input;
pub use playback::{append_stream_trace_line, play, PlaybackHooks, StartupPhase};
pub use presentation::{D3dPresenter, PresentOutcome, VideoColor};
pub use video_surface::{FrameBytes, VideoSurface, VideoSurfaceHandle};
pub use receive::{AccessUnit, ReceiveEvent, VideoRateMetrics, VideoReceiver};
pub use rtsp::{negotiate, Channel, MediaSetup, SetupRequest, VideoProfile};
