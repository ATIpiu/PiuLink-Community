use crate::{
    read_access_unit_for_codec,
    video::{av1_random_access, Codec},
};
use anyhow::{Context, Result};
use std::{
    io::{self, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Instant,
};

use super::{
    mode::Mode,
    types::{DisplaySwitchError, SwitchRequest},
};

pub(super) struct CaptureSwitch {
    pub(super) request: SwitchRequest,
    pub(super) capture: CaptureWorker,
}

impl CaptureSwitch {
    pub(super) fn start(
        path: &Path,
        codec: Codec,
        bitrate_kbps: u32,
        shows_cursor: bool,
        request: SwitchRequest,
    ) -> Result<Self, (SwitchRequest, anyhow::Error)> {
        let output = request.target;
        let capture = CaptureWorker::start_with_cursor(
            path,
            Mode::from(output),
            codec,
            bitrate_kbps,
            output.display,
            false,
            shows_cursor,
        );
        match capture {
            Ok(capture) => Ok(Self { request, capture }),
            Err(error) => Err((request, error)),
        }
    }

    pub(super) fn poll(&self, codec: Codec) -> Option<Result<Vec<u8>, DisplaySwitchError>> {
        if Instant::now() >= self.request.deadline {
            return Some(Err(DisplaySwitchError::OutputUnavailable));
        }
        match self.capture.frames.try_recv() {
            Ok(Ok(frame)) if decoder_start(codec, &frame) => Some(Ok(frame)),
            Ok(Ok(_)) | Err(mpsc::TryRecvError::Empty) => None,
            Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(DisplaySwitchError::OutputUnavailable))
            }
        }
    }

    pub(super) fn finish(
        self,
        incumbent: &mut CaptureWorker,
        result: Result<(), DisplaySwitchError>,
    ) {
        let Self { request, capture } = self;
        let target = request.target;
        if result.is_ok() {
            *incumbent = capture;
        }
        request.finish(result.map(|()| target));
    }
}

pub(super) fn decoder_start(codec: Codec, frame: &[u8]) -> bool {
    if codec != Codec::Av1 && !frame.starts_with(&[0, 0, 1]) && !frame.starts_with(&[0, 0, 0, 1]) {
        return false;
    }
    // Keep the same decoder start contract used by the packetizer and by the
    // ScreenCaptureKit helper. An isolated parameter set is not a ready source.
    let mut kinds = frame.windows(3).enumerate().filter_map(|(offset, prefix)| {
        (prefix == [0, 0, 1])
            .then(|| frame.get(offset + 3))
            .flatten()
            .map(|&header| {
                if codec.is_hevc() {
                    (header >> 1) & 63
                } else {
                    header & 31
                }
            })
    });
    match codec {
        Codec::Av1 => av1_random_access(frame).is_ok_and(|random_access| random_access),
        Codec::Avc => {
            kinds.next() == Some(7) && kinds.next() == Some(8) && kinds.any(|kind| kind == 5)
        }
        Codec::Hevc | Codec::HevcMain10 | Codec::Hevc444 | Codec::Hevc444Main10 => {
            kinds.next() == Some(32)
                && kinds.next() == Some(33)
                && kinds.next() == Some(34)
                && kinds.any(|kind| (16..=21).contains(&kind))
        }
    }
}

pub(super) struct CaptureWorker {
    pub(super) child: Child,
    stdin: Option<std::process::ChildStdin>,
    pub(super) frames: mpsc::Receiver<io::Result<Vec<u8>>>,
}

impl CaptureWorker {
    #[cfg(test)]
    pub(super) fn start(
        executable: &Path,
        mode: Mode,
        codec: Codec,
        bitrate_kbps: u32,
        display: u32,
        request_access: bool,
    ) -> Result<Self> {
        Self::start_with_cursor(
            executable,
            mode,
            codec,
            bitrate_kbps,
            display,
            request_access,
            true,
        )
    }

    pub(super) fn start_with_cursor(
        executable: &Path,
        mode: Mode,
        codec: Codec,
        bitrate_kbps: u32,
        display: u32,
        request_access: bool,
        shows_cursor: bool,
    ) -> Result<Self> {
        let mut command = Command::new(executable);
        if codec != Codec::Avc {
            command.args(["--codec", codec.capture_arg()]);
        }
        command.arg("--display-id").arg(display.to_string());
        if request_access {
            command.arg("--request-access");
        }
        if !shows_cursor {
            command.arg("--hide-cursor");
        }
        let mut child = command
            .args([
                "--framed",
                "--width",
                &mode.width.to_string(),
                "--height",
                &mode.height.to_string(),
                "--fps",
                &mode.fps.to_string(),
                "--bitrate-kbps",
                &bitrate_kbps.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let (send, frames) = mpsc::sync_channel(8);
        let stdin = child.stdin.take();
        let mut worker = Self { child, stdin, frames };
        let mut output = BufReader::with_capacity(
            256 * 1024,
            worker.child.stdout.take().context("missing capture output")?,
        );
        thread::Builder::new()
            .name("piulink-macos-capture-rx".into())
            .spawn(move || {
                crate::promote_realtime_thread();
                loop {
                    match read_access_unit_for_codec(&mut output, codec) {
                        Ok(Some(frame)) => {
                            if send.send(Ok(frame)).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(error) => {
                            let _ = send.send(Err(error));
                            break;
                        }
                    }
                }
            })
            .context("spawning macOS capture reader")?;
        Ok(worker)
    }

    pub(super) fn set_cursor_visible(&mut self, visible: bool) {
        if let Some(stdin) = &mut self.stdin {
            let cmd: &[u8] = if visible { b"cursor 1\n" } else { b"cursor 0\n" };
            let _ = stdin.write_all(cmd).and_then(|()| stdin.flush());
        }
    }

    /// Requests an in-place `SCStream.updateConfiguration` + VideoToolbox
    /// encoder reconfigure on the live `PiuLinkCapture` helper without tearing
    /// down `SCStream`.
    pub(super) fn reconfigure(&mut self, width: u32, height: u32, fps: u32) -> bool {
        let Some(stdin) = &mut self.stdin else {
            return false;
        };
        let cmd = format!("resize {width} {height} {fps}\n");
        stdin
            .write_all(cmd.as_bytes())
            .and_then(|()| stdin.flush())
            .is_ok()
    }

    pub(super) fn request_keyframe(&self) {
        // The helper catches SIGUSR1 and requests a random-access picture.
        // The child is not reaped until this worker is dropped.
        let _ = unsafe { libc::kill(self.child.id() as i32, libc::SIGUSR1) };
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
