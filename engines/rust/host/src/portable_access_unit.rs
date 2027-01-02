use std::io::{self, Read};

use crate::{platform::VideoCodec, portable_video::MAX_ACCESS_UNIT_BYTES};

/// Splits a continuous Annex B H.264 or HEVC byte stream into complete picture
/// access units, supporting both AUD-delimited streams and AUD-less hardware /
/// HEVC streams (using SPS/PPS/VPS/SEI prefix boundaries and VCL first-slice
/// header flags). OS pipe reads may divide start codes and may contain many pictures.
pub(super) struct AccessUnits<R> {
    input: R,
    pending: Vec<u8>,
    codec: VideoCodec,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NalAction {
    NeedMoreBytes,
    Aud,
    PrefixNonVcl,
    Vcl { first_slice_of_pic: bool },
    Other,
}

fn classify_nal(codec: VideoCodec, pending: &[u8], start: usize) -> NalAction {
    // `pending[start..start + 3]` is `[0, 0, 1]` and `start + 3 < pending.len()`.
    let header = pending[start + 3];
    match codec {
        VideoCodec::H264 => {
            let nal_type = header & 0x1f;
            match nal_type {
                9 => NalAction::Aud,
                6..=8 | 14..=18 => NalAction::PrefixNonVcl,
                1..=5 => {
                    let Some(&slice_byte0) = pending.get(start + 4) else {
                        return NalAction::NeedMoreBytes;
                    };
                    // Rec. ITU-T H.264 §7.3.3: `first_mb_in_slice` is the very first
                    // field of `slice_header()`, encoded as Exp-Golomb `ue(v)`.
                    // `ue(v) == 0` has MSB `1` (`0b1xxxxxxx`); any `> 0` has MSB `0`.
                    NalAction::Vcl {
                        first_slice_of_pic: (slice_byte0 & 0x80) != 0,
                    }
                }
                _ => NalAction::Other,
            }
        }
        VideoCodec::Hevc => {
            let nal_type = (header >> 1) & 0x3f;
            match nal_type {
                35 => NalAction::Aud,
                32..=34 | 39 | 41..=44 => NalAction::PrefixNonVcl,
                0..=31 => {
                    // Rec. ITU-T H.265 §7.3.1.2 & §7.3.6.1: 2-byte NAL header followed
                    // immediately by `first_slice_segment_in_pic_flag` (`u(1)`) at MSB.
                    let Some(&slice_byte0) = pending.get(start + 5) else {
                        return NalAction::NeedMoreBytes;
                    };
                    NalAction::Vcl {
                        first_slice_of_pic: (slice_byte0 & 0x80) != 0,
                    }
                }
                _ => NalAction::Other,
            }
        }
    }
}

impl<R: Read> AccessUnits<R> {
    pub(super) fn new(input: R, codec: VideoCodec) -> Self {
        Self {
            input,
            pending: Vec::new(),
            codec,
        }
    }

    pub(super) fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut seen_aud = false;
        let mut seen_vcl = false;
        let mut scan = 0usize;
        loop {
            let mut need_more = false;
            while scan + 3 < self.pending.len() {
                let start = scan;
                if self.pending[start..start + 3] != [0, 0, 1] {
                    scan += 1;
                    continue;
                }
                let boundary = start - usize::from(start > 0 && self.pending[start - 1] == 0);
                match classify_nal(self.codec, &self.pending, start) {
                    NalAction::NeedMoreBytes => {
                        need_more = true;
                        break;
                    }
                    NalAction::Aud => {
                        scan += 1;
                        if (seen_aud || seen_vcl) && boundary > 0 {
                            let remainder = self.pending.split_off(boundary);
                            return Ok(Some(std::mem::replace(&mut self.pending, remainder)));
                        }
                        seen_aud = true;
                    }
                    NalAction::PrefixNonVcl => {
                        scan += 1;
                        if seen_vcl && boundary > 0 {
                            let remainder = self.pending.split_off(boundary);
                            return Ok(Some(std::mem::replace(&mut self.pending, remainder)));
                        }
                    }
                    NalAction::Vcl { first_slice_of_pic } => {
                        scan += 1;
                        if seen_vcl && first_slice_of_pic && boundary > 0 {
                            let remainder = self.pending.split_off(boundary);
                            return Ok(Some(std::mem::replace(&mut self.pending, remainder)));
                        }
                        seen_vcl = true;
                    }
                    NalAction::Other => {
                        scan += 1;
                    }
                }
            }
            if self.pending.len() > MAX_ACCESS_UNIT_BYTES as usize {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "oversized encoder access unit",
                ));
            }
            let mut buf = [0u8; 32 * 1024];
            let count = self.input.read(&mut buf)?;
            if count == 0 {
                if need_more && (seen_aud || seen_vcl) {
                    let boundary = scan - usize::from(scan > 0 && self.pending[scan - 1] == 0);
                    if boundary > 0 {
                        let remainder = self.pending.split_off(boundary);
                        return Ok(Some(std::mem::replace(&mut self.pending, remainder)));
                    }
                }
                return Ok(
                    (!self.pending.is_empty() && (seen_aud || seen_vcl))
                        .then(|| std::mem::take(&mut self.pending)),
                );
            }
            self.pending.extend_from_slice(&buf[..count]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Small<'a> {
        data: &'a [u8],
        step: usize,
    }

    impl Read for Small<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let n = self.data.len().min(out.len()).min(self.step);
            out[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    #[test]
    fn boundaries_survive_small_pipe_reads_and_mixed_start_codes() {
        for (codec, delimiter) in [(VideoCodec::H264, 9), (VideoCodec::Hevc, 70)] {
            let a = [0, 0, 0, 1, delimiter, 240, 0, 0, 1, 0x65, 8];
            let b = [0, 0, 1, delimiter, 240, 0, 0, 0, 1, 0x41, 17];
            let c = [0, 0, 0, 1, delimiter, 240, 0, 0, 1, 0x41, 22];
            let stream = [a.as_slice(), &b, &c].concat();
            let mut reader = AccessUnits::new(
                Small {
                    data: &stream,
                    step: 2,
                },
                codec,
            );
            assert_eq!(reader.next().unwrap().unwrap(), a);
            assert_eq!(reader.next().unwrap().unwrap(), b);
            assert_eq!(reader.next().unwrap().unwrap(), c);
            assert!(reader.next().unwrap().is_none());
        }
    }

    #[test]
    fn splits_aud_less_h264_multi_slice_and_p_frames_across_1_byte_reads() {
        // Frame 1 (IDR with SPS + PPS + 2 slices: slice0 first_mb=0 -> 0x88, slice1 first_mb>0 -> 0x24)
        let f1 = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, // SPS (type 7)
            0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, // PPS (type 8)
            0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, // IDR slice 0 (type 5, first_mb=0)
            0, 0, 1, 0x65, 0x24, 0x11, 0x22, // IDR slice 1 (type 5, first_mb>0)
        ];
        // Frame 2 (P-frame without SPS/PPS, 2 slices: slice0 first_mb=0 -> 0x9a, slice1 first_mb>0 -> 0x40)
        let f2 = [
            0, 0, 0, 1, 0x41, 0x9a, 0x33, 0x44, // Non-IDR slice 0 (type 1, first_mb=0)
            0, 0, 1, 0x41, 0x40, 0x55, // Non-IDR slice 1 (type 1, first_mb>0)
        ];
        // Frame 3 (IDR preceded by SPS/PPS)
        let f3 = [
            0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1f, // SPS
            0, 0, 0, 1, 0x68, 0xce, 0x3c, 0x80, // PPS
            0, 0, 0, 1, 0x65, 0x88, 0x99, // IDR slice 0
        ];
        let stream = [f1.as_slice(), &f2, &f3].concat();
        for step in [1, 2, 7, 4096] {
            let mut reader = AccessUnits::new(
                Small {
                    data: &stream,
                    step,
                },
                VideoCodec::H264,
            );
            assert_eq!(reader.next().unwrap().unwrap(), f1, "step={step}");
            assert_eq!(reader.next().unwrap().unwrap(), f2, "step={step}");
            assert_eq!(reader.next().unwrap().unwrap(), f3, "step={step}");
            assert!(reader.next().unwrap().is_none(), "step={step}");
        }
    }

    #[test]
    fn splits_aud_less_hevc_multi_slice_and_p_frames_across_1_byte_reads() {
        // HEVC NAL header is 2 bytes: [(nal_type << 1), 0x01].
        // VPS=32 -> 0x40, SPS=33 -> 0x42, PPS=34 -> 0x44, IDR_W_RADL=19 -> 0x26, TRAIL_R=1 -> 0x02.
        let f1 = [
            0, 0, 0, 1, 0x40, 0x01, 0xaa, // VPS (32)
            0, 0, 0, 1, 0x42, 0x01, 0xbb, // SPS (33)
            0, 0, 0, 1, 0x44, 0x01, 0xcc, // PPS (34)
            0, 0, 0, 1, 0x26, 0x01, 0x80, 0x11, // IDR slice seg 0 (first_slice=1)
            0, 0, 1, 0x26, 0x01, 0x20, 0x22, // IDR slice seg 1 (first_slice=0)
        ];
        let f2 = [
            0, 0, 0, 1, 0x02, 0x01, 0xc0, 0x33, // TRAIL_R slice seg 0 (first_slice=1)
            0, 0, 1, 0x02, 0x01, 0x10, 0x44, // TRAIL_R slice seg 1 (first_slice=0)
        ];
        let f3 = [
            0, 0, 1, 0x02, 0x01, 0x90, 0x55, // TRAIL_R slice seg 0 (first_slice=1)
        ];
        let stream = [f1.as_slice(), &f2, &f3].concat();
        for step in [1, 2, 5, 4096] {
            let mut reader = AccessUnits::new(
                Small {
                    data: &stream,
                    step,
                },
                VideoCodec::Hevc,
            );
            assert_eq!(reader.next().unwrap().unwrap(), f1, "step={step}");
            assert_eq!(reader.next().unwrap().unwrap(), f2, "step={step}");
            assert_eq!(reader.next().unwrap().unwrap(), f3, "step={step}");
            assert!(reader.next().unwrap().is_none(), "step={step}");
        }
    }
}
