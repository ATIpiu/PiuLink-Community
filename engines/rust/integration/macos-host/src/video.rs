//! Frame packetization for a negotiated GameStream video session.
use std::io;

use crate::{
    annexb::pl_nal_idr, video_block::Block, video_cipher::VideoCipher, video_fec::FrameLayout,
    video_header::pl_write_header,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Avc,
    Hevc,
    HevcMain10,
    Hevc444,
    Hevc444Main10,
}

impl Codec {
    pub fn capture_arg(self) -> &'static str {
        match self {
            Self::Avc => "h264",
            Self::Hevc => "hevc",
            Self::HevcMain10 => "hevc-main10",
            Self::Hevc444 => "hevc-444",
            Self::Hevc444Main10 => "hevc-444-main10",
        }
    }

    pub fn is_hevc(self) -> bool {
        !matches!(self, Self::Avc)
    }

    pub fn is_hdr(self) -> bool {
        matches!(self, Self::HevcMain10 | Self::Hevc444Main10)
    }
}

pub struct Packetizer {
    codec: Codec,
    cipher: VideoCipher,
    payload_capacity: usize,
    fec_percent: u32,
    min_fec: u32,
    sequence: u32,
    frame: u32,
}

impl Packetizer {
    /// Creates a stream with the remote client's negotiated packet size and FEC
    /// settings. The video key belongs to this stream and must not be reused by
    /// another packetizer, because the packet nonce starts at zero.
    pub fn new(
        video_key: &[u8; 16],
        packet_size: usize,
        fec_percent: u32,
        min_fec: u32,
    ) -> io::Result<Self> {
        Self::with_codec(video_key, packet_size, fec_percent, min_fec, Codec::Avc)
    }

    pub fn with_codec(
        video_key: &[u8; 16],
        packet_size: usize,
        fec_percent: u32,
        min_fec: u32,
        codec: Codec,
    ) -> io::Result<Self> {
        // GameStream's negotiated size excludes part of the 64-byte wire header.
        let payload_capacity = packet_size
            .checked_sub(16)
            .filter(|capacity| (1..=65507 - 64).contains(capacity))
            .ok_or_else(|| invalid("invalid negotiated video packet size"))?;
        if fec_percent > 255 {
            return Err(invalid("invalid negotiated FEC percentage"));
        }
        let cipher = VideoCipher::new(video_key).ok_or_else(|| invalid("invalid video key"))?;
        Ok(Self {
            codec,
            cipher,
            payload_capacity,
            fec_percent,
            min_fec,
            sequence: 0,
            frame: 1,
        })
    }

    /// Packetizes a complete H.264 or HEVC access unit from the capture backend.
    /// Timestamp is in 90 kHz RTP clock units.
    pub fn packetize(&mut self, access_unit: &[u8], timestamp: u32) -> io::Result<Vec<Vec<u8>>> {
        if access_unit.len() > crate::MAX_ACCESS_UNIT_BYTES as usize || !crate::has_nal(access_unit)
        {
            return Err(invalid("invalid Annex-B access unit"));
        }
        let next_frame = self
            .frame
            .checked_add(1)
            .ok_or_else(|| invalid("frame counter exhausted"))?;
        // The capture helper prefixes random-access frames with the parameter
        // sets expected by the same Rust NAL parser on the receiver.
        let keyframe = unsafe {
            pl_nal_idr(
                access_unit.as_ptr(),
                access_unit.len() as u32,
                self.codec.is_hevc(),
                false,
            )
        };
        let capacity = self.payload_capacity;
        let mut header = [0; 8];
        if !pl_write_header(
            &mut header,
            access_unit.len(),
            capacity as u32,
            keyframe,
            false,
            0,
        ) {
            return Err(invalid("invalid video frame header"));
        }
        let frame_bytes = header.len() + access_unit.len();
        let packet_count = frame_bytes.div_ceil(capacity);
        let layout = FrameLayout::new(
            frame_bytes + 32 * packet_count,
            capacity + 32,
            self.fec_percent,
        )
        .ok_or_else(|| invalid("encoded frame exceeds GameStream limit"))?;
        let block_capacity = layout.source_per_block * capacity;
        let mut result = Vec::new();
        for (index, offset) in (0..frame_bytes).step_by(block_capacity).enumerate() {
            let source_count = (frame_bytes - offset)
                .min(block_capacity)
                .div_ceil(capacity) as u32;
            let (repair_count, repair_percent) = layout.repair(source_count, self.min_fec);
            let block = Block {
                sequence: self.sequence,
                timestamp,
                frame: self.frame,
                index: index as u8,
                last_index: (layout.blocks - 1) as u8,
                source_count,
                repair_count,
                repair_percent,
                payload_capacity: capacity,
                payload_offset: offset,
            };
            result.extend(block.encode(&header, access_unit, &mut self.cipher)?);
            self.sequence = self.sequence.wrapping_add(source_count + repair_count);
        }
        self.frame = next_frame;
        Ok(result)
    }
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hevc_vps_marks_the_frame_as_random_access() {
        let key = [0x84; 16];
        let mut packetizer = Packetizer::with_codec(&key, 1024, 0, 0, Codec::Hevc).unwrap();
        let receiver = VideoCipher::new(&key).unwrap();
        let access_unit = [0, 0, 0, 1, 0x40, 1, 0x12, 0, 0, 0, 1, 0x26, 1, 0x32];
        let mut packet = packetizer.packetize(&access_unit, 0).unwrap().remove(0);
        assert!(receiver.open(&mut packet));
        assert_eq!(packet[67], 2);

        let predicted = [0, 0, 0, 1, 0x02, 1, 0x42];
        let mut packet = packetizer.packetize(&predicted, 3000).unwrap().remove(0);
        assert!(receiver.open(&mut packet));
        assert_eq!(packet[67], 1);
    }

    #[test]
    fn encrypted_shards_reconstruct_a_capture_access_unit() {
        let mut access_unit = vec![
            0, 0, 0, 1, 0x67, 0xAA, 0, 0, 0, 1, 0x68, 0xAB, 0, 0, 0, 1, 0x65,
        ];
        access_unit.extend_from_slice(&[0x55; 2400]);
        let key = [0x42; 16];
        let mut sender = Packetizer::new(&key, 1024, 20, 1).unwrap();
        let mut packets = sender.packetize(&access_unit, 9000).unwrap();
        assert_eq!(packets.len(), 4);

        let receiver = VideoCipher::new(&key).unwrap();
        for (sequence, packet) in packets.iter_mut().enumerate() {
            assert!(receiver.open(packet));
            assert_eq!(&packet[34..36], &(sequence as u16).to_be_bytes());
            assert_eq!(&packet[36..40], &9000u32.to_be_bytes());
        }
        assert_eq!(packets[0][67], 2, "the receiver sees an IDR frame");
        assert_eq!(packets[0][56], 5, "first packet starts the frame");
        assert_eq!(packets[2][56], 3, "third packet ends the frame");
        // Drop the middle encrypted datagram and recover its payload from the
        // other two source shards and the repair shard. Final RTP fields are
        // outside this payload range and do not participate in its recovery.
        packets[1][64..].fill(0);
        let buffers: Vec<_> = packets
            .iter_mut()
            .map(|packet| packet[64..].as_mut_ptr())
            .collect();
        let marks = [0, 1, 0, 0];
        // All four buffer pointers cover separate equal 1008-byte slices.
        assert_eq!(
            unsafe {
                crate::recovery::pl_video_recover(buffers.as_ptr(), marks.as_ptr(), 3, 1, 1008)
            },
            1
        );
        let payload: Vec<u8> = packets[..3]
            .iter()
            .flat_map(|packet| packet[64..].iter().copied())
            .collect();
        assert_eq!(&payload[8..access_unit.len() + 8], access_unit);

        let later = [0, 0, 0, 1, 0x41, 0x42];
        let mut packet = sender.packetize(&later, 18000).unwrap().remove(0);
        assert!(receiver.open(&mut packet));
        assert_eq!(&packet[34..36], &4u16.to_be_bytes());
        assert_eq!(&packet[52..56], &2u32.to_le_bytes());
        assert_eq!(packet[67], 1, "the second access unit is an interframe");
    }
}
