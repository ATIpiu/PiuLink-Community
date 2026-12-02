//! macOS capture backend for the Rust host. The helper owns the native
//! capture and encoder session. The Rust caller receives complete access units.
use std::{
    io::{self, BufReader, Read},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};

#[path = "../../wire/annexb.rs"]
mod annexb;
#[path = "../../wire/fec.rs"]
mod fec;
#[path = "../../wire/recovery.rs"]
mod recovery;
pub use recovery::pl_audio_encode;
#[path = "../../wire/video_block.rs"]
mod video_block;
#[allow(dead_code, reason = "the common cipher also includes the receiver API")]
#[path = "../../wire/video_cipher.rs"]
mod video_cipher;
#[path = "../../wire/video_fec.rs"]
mod video_fec;
#[path = "../../wire/video_header.rs"]
mod video_header;
#[path = "../../wire/video_sender.rs"]
mod video_sender;

#[cfg(target_os = "macos")]
pub mod input;
pub mod video;

const MAX_ACCESS_UNIT_BYTES: u32 = 32 * 1024 * 1024;

pub struct Capture {
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Capture {
    pub fn start(helper: &Path, options: &[&str]) -> io::Result<Self> {
        let mut child = Command::new(helper)
            .arg("--framed")
            .args(options)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let output = BufReader::new(child.stdout.take().expect("piped stdout"));
        Ok(Self { child, output })
    }

    /// Reads the next complete H.264 or HEVC Annex-B access unit. A clean helper exit
    /// returns `None`. Malformed framing and failed capture return an error.
    pub fn read_frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        if let Some(frame) = read_access_unit(&mut self.output)? {
            return Ok(Some(frame));
        }
        let status = self.child.wait()?;
        if !status.success() {
            return Err(io::Error::other(format!(
                "macOS capture exited with {status}"
            )));
        }
        Ok(None)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Release ScreenCaptureKit and the encoder if the consumer disconnects.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn read_access_unit(reader: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut size = [0; 4];
    match reader.read_exact(&mut size[..1]) {
        Ok(()) => reader.read_exact(&mut size[1..])?,
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let size = u32::from_be_bytes(size);
    if !(4..=MAX_ACCESS_UNIT_BYTES).contains(&size) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid video access unit length",
        ));
    }
    let mut frame = vec![0; size as usize];
    reader.read_exact(&mut frame)?;
    if !has_nal(&frame) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "missing Annex-B start code",
        ));
    }
    Ok(Some(frame))
}

fn has_nal(data: &[u8]) -> bool {
    matches!(data, [0, 0, 1, _, ..] | [0, 0, 0, 1, _, ..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_frame_boundaries() {
        let first = [0, 0, 0, 1, 0x65, 42];
        let second = [0, 0, 1, 0x41, 23];
        let encoded = [[0, 0, 0, 6].as_slice(), &first, &[0, 0, 0, 5], &second].concat();
        let mut reader = encoded.as_slice();
        assert_eq!(read_access_unit(&mut reader).unwrap().unwrap(), first);
        assert_eq!(read_access_unit(&mut reader).unwrap().unwrap(), second);
        assert!(read_access_unit(&mut reader).unwrap().is_none());
    }

    #[test]
    fn rejects_partial_or_invalid_frames() {
        for input in [&[0, 0][..], &[0, 0, 0, 5, 0, 0, 0, 1][..]] {
            assert_eq!(
                read_access_unit(&mut &*input).unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
        }
        for input in [&[255; 4][..], &[0, 0, 0, 4, 1, 2, 3, 4][..]] {
            assert_eq!(
                read_access_unit(&mut &*input).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }
}
