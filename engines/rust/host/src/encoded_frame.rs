use anyhow::{ensure, Context, Result};
use std::io::{BufRead, Read};

pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub key: bool,
    pub skipped_before: u32,
}

impl EncodedFrame {
    // FFmpeg emits stats_mux_pre for the final AVPacket, after bitstream
    // filters and before the data muxer writes this packet to stdout.
    pub fn read(
        meta: &mut impl BufRead,
        payload: &mut impl Read,
        max: usize,
    ) -> Result<Option<Self>> {
        let mut line = String::new();
        let mut skipped = 0u32;
        loop {
            line.clear();
            if meta.read_line(&mut line)? == 0 {
                return Ok(None);
            }
            let Some(fields) = line.trim_end().strip_prefix("PLFRAME ") else {
                continue;
            };
            let (size, flag) = fields.split_once(' ').context("missing frame flag")?;
            let size: usize = size.parse()?;
            ensure!(size != 0, "empty encoder packet");
            let key = match flag {
                "K" => true,
                "N" => false,
                _ => anyhow::bail!("unknown encoded packet flag"),
            };
            if size > max {
                let bytes = std::io::copy(&mut payload.take(size as u64), &mut std::io::sink())?;
                ensure!(bytes == size as u64, "truncated oversized encoder packet");
                skipped = skipped
                    .checked_add(1)
                    .context("too many oversized packets")?;
                continue;
            }
            let mut data = vec![0; size];
            payload
                .read_exact(&mut data)
                .context("incomplete encoded packet")?;
            return Ok(Some(Self {
                data,
                key,
                skipped_before: skipped,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discards_oversized_packets_and_preserves_the_next_frame_number() {
        let mut meta = &b"PLFRAME 9 K\nPLFRAME 7 N\nPLFRAME 2 K\n"[..];
        let mut data = &b"123456789abcdefgOK"[..];
        let next = EncodedFrame::read(&mut meta, &mut data, 6)
            .unwrap()
            .unwrap();
        assert_eq!(next.skipped_before, 2);
        assert!(next.key);
        assert_eq!(next.data, b"OK");
    }

    #[test]
    fn emits_the_final_packet_without_a_following_delimiter() {
        let mut meta = &b"Library diagnostic\nPLFRAME 3 K\nPLFRAME 2 N\n"[..];
        let mut data = &b"abcde"[..];
        let first = EncodedFrame::read(&mut meta, &mut data, 3)
            .unwrap()
            .unwrap();
        assert!(first.key);
        assert_eq!(first.data, b"abc");
        let last = EncodedFrame::read(&mut meta, &mut data, 3)
            .unwrap()
            .unwrap();
        assert!(!last.key);
        assert_eq!(last.data, b"de");
        assert!(EncodedFrame::read(&mut meta, &mut data, 3)
            .unwrap()
            .is_none());
        for bad in ["PLFRAME 0 K", "PLFRAME 5 K", "PLFRAME 2 X", "PLFRAME 1 N"] {
            assert!(EncodedFrame::read(&mut bad.as_bytes(), &mut &b""[..], 4).is_err());
        }
    }
}
