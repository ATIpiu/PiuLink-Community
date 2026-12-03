use std::{
    env,
    process::{Child, Command, Stdio},
};

use anyhow::{Context, Result};

use super::{DisplayInfo, HostPlatformBackend, InputSink, VideoCaptureRequest, VideoCodec};

#[derive(Default)]
pub struct MacosHostBackend;

struct MacosInputSink;

impl InputSink for MacosInputSink {
    fn mouse_move_rel(&mut self, _dx: i16, _dy: i16) {}
    fn mouse_move_abs(&mut self, _x: i16, _y: i16, _ref_w: i16, _ref_h: i16) {}
    fn mouse_button(&mut self, _down: bool, _button: u8) {}
    fn mouse_scroll(&mut self, _clicks: i16) {}
    fn key_event(&mut self, _vk_code: u16, _down: bool) {}
}

impl HostPlatformBackend for MacosHostBackend {
    fn os_name(&self) -> &'static str {
        "macos"
    }

    fn enumerate_displays(&self) -> Vec<DisplayInfo> {
        vec![DisplayInfo {
            id: "1".into(),
            name: "macOS Built-in / External Display".into(),
            width: 1920,
            height: 1080,
            refresh_hz: 60,
        }]
    }

    fn spawn_ffmpeg_annexb(&self, req: &VideoCaptureRequest) -> Result<Child> {
        let ffmpeg = env::var("PIULINK_FFMPEG").unwrap_or_else(|_| "ffmpeg".into());
        let screen_idx = req.display_id.as_deref().unwrap_or("1");
        let (encoder, muxer) = match req.codec {
            VideoCodec::Hevc => ("hevc_videotoolbox", "hevc"),
            VideoCodec::H264 => ("h264_videotoolbox", "h264"),
        };

        let mut cmd = Command::new(ffmpeg);
        cmd.args([
            "-loglevel",
            "error",
            "-f",
            "avfoundation",
            "-framerate",
            &req.fps.max(1).to_string(),
            "-capture_cursor",
            "1",
            "-i",
            &format!("{screen_idx}:none"),
            "-vf",
            &format!("scale={}:{}", req.width, req.height),
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder,
            "-realtime",
            "1",
            "-b:v",
            &format!("{}k", req.bitrate_kbps.max(500)),
            "-f",
            muxer,
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
        cmd.spawn().context("failed to spawn macOS VideoToolbox FFmpeg capture/encoder")
    }

    fn open_input_sink(&self) -> Box<dyn InputSink> {
        Box::new(MacosInputSink)
    }
}
