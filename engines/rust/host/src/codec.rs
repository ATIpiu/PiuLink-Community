use std::os::windows::process::CommandExt;
use std::{
    process::{Command, Stdio},
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Avc,
    Hevc,
}

impl Codec {
    pub fn format(self) -> &'static str {
        match self {
            Self::Avc => "h264",
            Self::Hevc => "hevc",
        }
    }
    pub fn encoder(self, hardware: bool) -> &'static str {
        match (self, hardware) {
            (Self::Avc, true) => "h264_nvenc",
            (Self::Avc, false) => "libx264",
            (Self::Hevc, true) => "hevc_nvenc",
            (Self::Hevc, false) => "libx265",
        }
    }
    pub fn delimiter(self, header: u8) -> bool {
        crate::annexb::header_kind(header, self == Self::Hevc) == crate::annexb::Kind::Aud
    }
    pub fn random_access(self, frame: &[u8]) -> bool {
        frame.windows(4).any(|p| {
            p[..3] == [0, 0, 1]
                && crate::annexb::header_kind(p[3], self == Self::Hevc)
                    == crate::annexb::Kind::Reference
        })
    }
}

// Advertise HEVC only when the shipped codec runtime can actually create a
// Main-profile SDR stream. Software availability also covers a later GPU failure.
pub fn capabilities() -> crate::codec_support::CodecSupport {
    crate::codec_support::CodecSupport {
        hevc: if hevc_available() { 2 } else { 1 },
        av1: 1,
        yuv444: [false; 3],
        invalidate: false,
    }
}

pub fn hevc_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let Ok(path) = crate::media::encoder_path() else {
            return false;
        };
        let Ok(mut probe) = Command::new(path)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=size=64x64:rate=1",
                "-frames:v",
                "1",
                "-c:v",
                "libx265",
                "-x265-params",
                "pools=1:frame-threads=1",
                "-f",
                "null",
                "-",
            ])
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match probe.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = probe.kill();
                    let _ = probe.wait();
                    return false;
                }
            }
        }
    })
}
