use crate::{recovery, video_cipher::VideoCipher, video_header, BitrateSample, Codec};
use std::{array, collections::VecDeque, time::Duration};

const RTP: usize = 12;
const NV: usize = 16;
const EXTENSION: usize = 4;
const PREFIX: usize = RTP + NV + EXTENSION;
const ENCRYPTION: usize = 32;
const MAX_DATAGRAM: usize = 4096;
const MAX_BLOCKS: usize = 4;
const MAX_REASSEMBLY_FRAMES: usize = 4;
const END: u8 = 2;
const START: u8 = 4;

#[derive(Debug, PartialEq, Eq)]
pub struct AccessUnit {
    pub number: u32,
    pub timestamp_90khz: u32,
    pub host_latency_100us: u16,
    pub keyframe: bool,
    pub bytes: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReceiveEvent {
    Pending,
    Discarded,
    NeedKeyframe,
    Frame(AccessUnit),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VideoRateMetrics {
    pub received_bytes: u64,
    pub assembled_units: u64,
    pub expected_frames: u64,
    pub unrecovered_frames: u64,
    pub complete_source_shards: u64,
    pub recovered_source_shards: u64,
    host_processing_100us: u64,
    host_processing_frames: u64,
}

impl VideoRateMetrics {
    pub fn sample(self, elapsed: Duration) -> BitrateSample {
        let seconds = elapsed.as_secs_f64();
        if seconds == 0.0 {
            return BitrateSample::default();
        }
        BitrateSample {
            received_kbps: (self.received_bytes as f64 * 8.0 / (seconds * 1_000.0)).round() as u32,
            received_fps: (self.assembled_units as f64 / seconds) as f32,
            network_loss_percent: percent(self.unrecovered_frames, self.expected_frames),
            host_ms: (self.host_processing_frames > 0).then(|| {
                self.host_processing_100us as f32 / self.host_processing_frames as f32 / 10.0
            }),
            fec_recovered_source_percent: percent(
                self.recovered_source_shards,
                self.complete_source_shards,
            ),
            ..BitrateSample::default()
        }
    }
}

fn percent(part: u64, total: u64) -> Option<f32> {
    (total > 0).then(|| (100.0 * part as f64 / total as f64) as f32)
}

/// Emits access units from the encrypted GameStream RTP stream. The socket must be
/// restricted to the authenticated peer. A four-frame window absorbs cross-frame UDP
/// reordering without triggering spurious IDR stalls.
pub struct VideoReceiver {
    cipher: Option<VideoCipher>,
    version: [i32; 4],
    shard_size: usize,
    frames: VecDeque<Frame>,
    completed: Option<u32>,
    needs_keyframe: bool,
    bitrate: VideoRateMetrics,
    bitrate_frame: Option<u32>,
    legacy_codec: Option<Codec>,
}

impl VideoReceiver {
    pub fn new(key: Option<&[u8; 16]>, packet_size: u32, version: [i32; 4]) -> Option<Self> {
        Self::for_codec(key, packet_size, version, Codec::H264)
    }

    pub(crate) fn for_codec(
        key: Option<&[u8; 16]>,
        packet_size: u32,
        version: [i32; 4],
        codec: Codec,
    ) -> Option<Self> {
        let shard_size = packet_size as usize + RTP + EXTENSION;
        if !(PREFIX + 8..=MAX_DATAGRAM - ENCRYPTION).contains(&shard_size) {
            return None;
        }
        let [major, minor, patch, _] = version;
        let legacy_codec = ((major, minor, patch) < (7, 1, 431)).then_some(codec);
        Some(Self {
            cipher: key.and_then(|key| VideoCipher::new(key)),
            version,
            shard_size,
            frames: VecDeque::with_capacity(MAX_REASSEMBLY_FRAMES),
            completed: None,
            needs_keyframe: true,
            bitrate: VideoRateMetrics::default(),
            bitrate_frame: None,
            legacy_codec,
        })
    }

    pub fn take_bitrate_metrics(&mut self) -> VideoRateMetrics {
        std::mem::take(&mut self.bitrate)
    }

    pub(crate) fn latest_seen_frame(&self) -> Option<u32> {
        self.frames
            .back()
            .map(|frame| frame.number)
            .or(self.completed)
    }

    pub fn pending_frame_number(&self) -> Option<u32> {
        self.frames.front().map(|frame| frame.number)
    }

    /// Drains the head frame if it became ready while waiting behind a previous frame.
    pub fn pop_ready(&mut self) -> Option<ReceiveEvent> {
        if self
            .frames
            .front_mut()
            .is_some_and(|frame| frame.ready(self.shard_size))
        {
            Some(self.emit_head_frame())
        } else {
            None
        }
    }

    pub fn expire_pending(&mut self) -> bool {
        if let Some(dropped) = self.frames.pop_front() {
            self.bitrate_frame(dropped.number, true);
            self.needs_keyframe = true;
            true
        } else {
            false
        }
    }

    fn emit_head_frame(&mut self) -> ReceiveEvent {
        let frame = self
            .frames
            .pop_front()
            .expect("the assembled frame still belongs to the receiver");
        if let Some(previous) = self.completed {
            if frame.number != previous.wrapping_add(1) {
                self.needs_keyframe = true;
            }
        }
        self.completed = Some(frame.number);
        let (source, recovered) = frame.sources_used();
        self.bitrate.complete_source_shards += source;
        self.bitrate.recovered_source_shards += recovered;
        let number = frame.number;
        let Some(unit) = frame.finish(&self.version, self.legacy_codec) else {
            self.bitrate_frame(number, true);
            self.needs_keyframe = true;
            return ReceiveEvent::NeedKeyframe;
        };
        self.bitrate_frame(number, false);
        if unit.host_latency_100us != 0 {
            self.bitrate.host_processing_100us += u64::from(unit.host_latency_100us);
            self.bitrate.host_processing_frames += 1;
        }
        if unit.keyframe {
            self.needs_keyframe = false;
        }
        if self.needs_keyframe {
            ReceiveEvent::NeedKeyframe
        } else {
            self.bitrate.assembled_units += 1;
            ReceiveEvent::Frame(unit)
        }
    }

    fn bitrate_frame(&mut self, number: u32, lost: bool) {
        let gap = match self.bitrate_frame.replace(number) {
            Some(previous) => match number.wrapping_sub(previous) {
                // A large sequence discontinuity establishes a fresh baseline.
                distance @ 1..=2_400 => u64::from(distance - 1),
                _ => 0,
            },
            None => 0,
        };
        self.bitrate.expected_frames += gap + 1;
        self.bitrate.unrecovered_frames += gap + u64::from(lost);
    }

    pub fn push(&mut self, datagram: &mut [u8]) -> ReceiveEvent {
        let received_bytes = datagram.len();
        if received_bytes > MAX_DATAGRAM {
            return ReceiveEvent::Discarded;
        }
        let clear = match &self.cipher {
            Some(cipher) if cipher.open(datagram) => &datagram[ENCRYPTION..],
            Some(_) => return ReceiveEvent::Discarded,
            None => &datagram[..],
        };
        let Some(packet) = Shard::parse(clear, self.shard_size, self.legacy_codec.is_some()) else {
            return ReceiveEvent::Discarded;
        };
        // All validated arrivals occupy the link, including parity that arrives
        // after a frame has already been delivered.
        self.bitrate.received_bytes += received_bytes as u64;

        if self
            .completed
            .is_some_and(|number| !ahead(packet.number, number))
        {
            return ReceiveEvent::Discarded;
        }
        let mut loss = false;
        let inserted = if let Some(existing) = self
            .frames
            .iter_mut()
            .find(|frame| frame.number == packet.number)
        {
            existing.insert(packet, clear)
        } else {
            if self.frames.len() == MAX_REASSEMBLY_FRAMES
                && ahead(self.frames[0].number, packet.number)
            {
                return ReceiveEvent::Discarded;
            }
            let packet_number = packet.number;
            let mut new_frame = Frame::new(&packet);
            if !new_frame.insert(packet, clear) {
                false
            } else {
                if self.frames.is_empty() {
                    if let Some(previous) = self.completed {
                        let gap = packet_number.wrapping_sub(previous);
                        if gap > MAX_REASSEMBLY_FRAMES as u32 {
                            self.needs_keyframe = true;
                            loss = true;
                        }
                    }
                } else if self.frames.len() == MAX_REASSEMBLY_FRAMES {
                    if let Some(dropped) = self.frames.pop_front() {
                        self.bitrate_frame(dropped.number, true);
                    }
                    self.needs_keyframe = true;
                    loss = true;
                }
                let idx = self
                    .frames
                    .iter()
                    .position(|frame| ahead(frame.number, packet_number))
                    .unwrap_or(self.frames.len());
                self.frames.insert(idx, new_frame);
                true
            }
        };
        if !inserted {
            return ReceiveEvent::Discarded;
        }
        if self
            .frames
            .front_mut()
            .is_some_and(|frame| frame.ready(self.shard_size))
        {
            return self.emit_head_frame();
        }
        if loss {
            ReceiveEvent::NeedKeyframe
        } else {
            ReceiveEvent::Pending
        }
    }
}

fn ahead(candidate: u32, reference: u32) -> bool {
    let delta = candidate.wrapping_sub(reference);
    delta != 0 && delta < (1 << 31)
}

struct Shard {
    number: u32,
    timestamp: u32,
    base: u16,
    block: usize,
    last: usize,
    sources: usize,
    repairs: usize,
    index: usize,
    payload_at: usize,
}

impl Shard {
    fn parse(packet: &[u8], max_size: usize, legacy: bool) -> Option<Self> {
        let tag = *packet.first()?;
        if tag >> 6 != 2 || tag & 0x0f != 0 || packet.len() > max_size {
            return None;
        }
        let header = if tag & 0x10 != 0 {
            RTP + EXTENSION
        } else {
            RTP
        };
        let expected_size = max_size - ((RTP + EXTENSION) - header);
        if packet.len() > expected_size {
            return None;
        }
        let nv = packet.get(header..header + NV)?;
        let fec = u32::from_le_bytes(nv[12..16].try_into().ok()?);
        let index = ((fec >> 12) & 0x3ff) as usize;
        let sources = (fec >> 22) as usize;
        let repairs = (sources * ((fec >> 4) & 0xff) as usize).div_ceil(100);
        // Earlier hosts reserve these bytes and send one FEC block per frame.
        let block_flags = if legacy { 0 } else { nv[11] };
        let block = ((block_flags >> 4) & 3) as usize;
        let last = (block_flags >> 6) as usize;
        if sources == 0
            || block > last
            || index >= sources + repairs
            || (repairs != 0 && sources + repairs > 255)
        {
            return None;
        }
        if index < sources {
            let last_source = index + 1 == sources;
            if (nv[8] & START != 0) != (index == 0)
                || (nv[8] & END != 0) != last_source
                || (packet.len() != expected_size && !(block == last && last_source))
            {
                return None;
            }
        }
        let sequence = u16::from_be_bytes(packet[2..4].try_into().ok()?);
        Some(Self {
            number: u32::from_le_bytes(nv[4..8].try_into().ok()?),
            timestamp: u32::from_be_bytes(packet[4..8].try_into().ok()?),
            base: sequence.wrapping_sub(index as u16),
            block,
            last,
            sources,
            repairs,
            index,
            payload_at: header + NV,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::video_header::pl_write_header;
    use crate::video_sender::{pl_video_shard, pl_video_source};

    pub(crate) const VERSION: [i32; 4] = [7, 1, 450, -1];
    pub(crate) const KEY: [u8; 16] = [7; 16];
    const CAPACITY: usize = 64;
    pub(crate) const PACKET_SIZE: u32 = (CAPACITY + NV) as u32;
    const SHARD_SIZE: usize = PREFIX + CAPACITY;

    #[test]
    fn pre_350_avc_uses_annex_b_idr_with_reserved_fec_and_header_fields() {
        const PICTURE: &[u8] = include_bytes!("../test-data/white-640x360.h264");
        let mut receiver =
            VideoReceiver::for_codec(None, 1392, [5, 1, 403, 1], Codec::H264).unwrap();
        let mut unrelated = legacy_packet(1, 8, 2, &[0, 0, 1, 0x41, 0x78]);
        assert_eq!(receiver.push(&mut unrelated), ReceiveEvent::NeedKeyframe);
        assert_eq!(receiver.latest_seen_frame(), Some(1));
        let mut packet = legacy_packet(2, 8, 0, PICTURE);
        let ReceiveEvent::Frame(unit) = receiver.push(&mut packet) else {
            panic!("The legacy decoder never received the IDR")
        };
        assert_eq!(unit.number, 2);
        assert!(unit.keyframe);
        assert_eq!(unit.bytes, PICTURE);
        let mut decoder = crate::Decoder::open_software(Codec::H264, 640, 360, 30).unwrap();
        let mut frames = decoder.push(&unit.bytes, 1_000_000).unwrap();
        frames.extend(decoder.finish().unwrap());
        assert_eq!(frames.len(), 1);
        assert!(frames[0].bytes[..640 * 360].iter().all(|&y| y >= 230));
    }

    #[test]
    fn pre_350_hevc_finds_a_real_random_access_nal_after_vps_and_skips_nonkey_packets() {
        let mut receiver =
            VideoReceiver::for_codec(None, 1392, [7, 1, 349, 0], Codec::Hevc).unwrap();
        let vps_aud_sei = [
            0, 0, 0, 1, 70, 1, 0x80, 0, 0, 1, 78, 1, 0x80, 0, 0, 0, 1, 64, 1, 0x80,
        ];
        let mut dependent = vps_aud_sei.to_vec();
        dependent.extend([0, 0, 1, 2, 1, 0x80]);
        assert_eq!(
            receiver.push(&mut legacy_packet(1, 12, 0, &dependent)),
            ReceiveEvent::NeedKeyframe
        );
        let mut keyframe = vps_aud_sei.to_vec();
        keyframe.extend([0, 0, 1, 42, 1, 0x80]);
        let ReceiveEvent::Frame(unit) = receiver.push(&mut legacy_packet(2, 12, 0, &keyframe))
        else {
            panic!("The legacy HEVC random access picture was dropped")
        };
        assert!(unit.keyframe);
        assert_eq!(unit.bytes, keyframe);
    }

    #[test]
    fn modern_block_validation_and_legacy_frame_type_cutoffs_remain_distinct() {
        let payload = [0, 0, 1, 0x67, 0x80, 0, 0, 1, 0x65, 0x80];
        let mut legacy = VideoReceiver::for_codec(None, 1392, [7, 1, 350, 0], Codec::H264).unwrap();
        assert_eq!(
            legacy.push(&mut legacy_packet(1, 8, 1, &payload)),
            ReceiveEvent::NeedKeyframe
        );
        assert!(
            matches!(legacy.push(&mut legacy_packet(2, 8, 2, &payload)), ReceiveEvent::Frame(unit) if unit.keyframe)
        );
        let mut current =
            VideoReceiver::for_codec(None, 1392, [7, 1, 431, 0], Codec::H264).unwrap();
        assert_eq!(
            current.push(&mut legacy_packet(1, 8, 2, &payload)),
            ReceiveEvent::Discarded
        );
        assert!(current.latest_seen_frame().is_none());
    }

    pub(crate) fn legacy_packet(number: u32, header: usize, kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut packet = vec![0; PREFIX + header];
        packet[0] = 0x90;
        packet[1] = 0xe0;
        packet[2..4].copy_from_slice(&(number as u16).to_be_bytes());
        packet[4..8].copy_from_slice(&(number * 3000).to_be_bytes());
        let nv = RTP + EXTENSION;
        packet[nv + 4..nv + 8].copy_from_slice(&number.to_le_bytes());
        packet[nv + 8] = START | END | 1;
        packet[nv + 10..nv + 12].copy_from_slice(&[0xd7, 0x3f]);
        packet[nv + 12..nv + 16].copy_from_slice(&(1u32 << 22).to_le_bytes());
        packet[PREFIX] = 1;
        packet[PREFIX + 3] = kind;
        packet[PREFIX + 4..PREFIX + 6].copy_from_slice(&u16::MAX.to_le_bytes());
        packet.extend_from_slice(payload);
        packet
    }

    #[test]
    fn authenticates_and_recovers_a_lost_shard_in_a_reordered_multiblock_access_unit() {
        let mut receiver = VideoReceiver::new(Some(&KEY), PACKET_SIZE, VERSION).unwrap();
        let mut cipher = VideoCipher::new(&KEY).unwrap();
        let data: Vec<u8> = (0..337).map(|position| (position % 251) as u8).collect();
        let mut shards = packetize(&data, 10, true, &mut cipher);
        let mut corrupt = shards[0].clone();
        corrupt[16] ^= 1;
        assert_eq!(receiver.push(&mut corrupt), ReceiveEvent::Discarded);
        let mut final_unit = None;
        for index in [4, 0, 3, 2, 6, 5, 7] {
            if let ReceiveEvent::Frame(frame) = receiver.push(&mut shards[index]) {
                assert!(final_unit.replace(frame).is_none());
            }
        }
        assert_eq!(
            final_unit,
            Some(AccessUnit {
                number: 10,
                timestamp_90khz: 20,
                host_latency_100us: 12,
                keyframe: true,
                bytes: data,
            })
        );
        let window = receiver.take_bitrate_metrics();
        assert_eq!(window.assembled_units, 1);
        assert_eq!(window.expected_frames, 1);
        assert_eq!(window.unrecovered_frames, 0);
        assert_eq!(window.complete_source_shards, 6);
        assert_eq!(window.recovered_source_shards, 1);
        assert_eq!(
            window.received_bytes,
            (shards[0].len() + shards[2..].iter().map(Vec::len).sum::<usize>()) as u64
        );
        let sample = window.sample(Duration::from_secs(2));
        assert_eq!(sample.received_fps, 0.5);
        assert_eq!(sample.network_loss_percent, Some(0.0));
        assert_eq!(sample.host_ms, Some(1.2));
        assert!(sample
            .fec_recovered_source_percent
            .is_some_and(|value| (value - 100.0 / 6.0).abs() < 0.01));
        let empty = receiver.take_bitrate_metrics();
        assert_eq!(empty.expected_frames, 0);
        assert_eq!(empty.sample(Duration::from_secs(1)).host_ms, None);
    }

    #[test]
    fn loss_suppresses_dependent_frames_until_a_new_keyframe() {
        let mut receiver = VideoReceiver::new(Some(&KEY), PACKET_SIZE, VERSION).unwrap();
        let mut cipher = VideoCipher::new(&KEY).unwrap();
        let mut key = packetize(b"first", 1, true, &mut cipher);
        assert!(matches!(receiver.push(&mut key[0]), ReceiveEvent::Frame(_)));
        let mut dependent = packetize(b"dropped frame reference", 3, false, &mut cipher);
        assert_eq!(receiver.push(&mut dependent[0]), ReceiveEvent::NeedKeyframe);
        let mut refresh = packetize(b"new keyframe", 4, true, &mut cipher);
        assert!(matches!(
            receiver.push(&mut refresh[0]),
            ReceiveEvent::Frame(_)
        ));
        assert_eq!(receiver.push(&mut key[1]), ReceiveEvent::Discarded);
        let window = receiver.take_bitrate_metrics();
        assert_eq!(
            (
                window.assembled_units,
                window.expected_frames,
                window.unrecovered_frames
            ),
            (2, 4, 1)
        );
        assert_eq!(
            window.sample(Duration::from_secs(1)).network_loss_percent,
            Some(25.0)
        );
    }

    #[test]
    fn four_slot_window_recovers_three_frame_out_of_order_fec_and_evicts_on_fifth_frame() {
        let mut receiver = VideoReceiver::new(Some(&KEY), PACKET_SIZE, VERSION).unwrap();
        let mut cipher = VideoCipher::new(&KEY).unwrap();

        // Frame 1: initial IDR completes cleanly.
        let mut f1 = packetize(b"idr-1", 1, true, &mut cipher);
        assert!(matches!(receiver.push(&mut f1[0]), ReceiveEvent::Frame(u) if u.number == 1 && u.keyframe));

        // Frames 2, 3, 4: three consecutive multi-shard P-frames (90 bytes -> 2 source + 1 parity shard).
        let p2_bytes: Vec<u8> = (0..90u8).map(|i| i.wrapping_add(10)).collect();
        let p3_bytes: Vec<u8> = (0..90u8).map(|i| i.wrapping_add(20)).collect();
        let p4_bytes: Vec<u8> = (0..90u8).map(|i| i.wrapping_add(30)).collect();
        let mut f2 = packetize(&p2_bytes, 2, false, &mut cipher);
        let mut f3 = packetize(&p3_bytes, 3, false, &mut cipher);
        let mut f4 = packetize(&p4_bytes, 4, false, &mut cipher);
        assert_eq!(f2.len(), 3);

        // Interleave packets across N=2, N+1=3, N+2=4 while Frame 2 dropped shard 0
        // and awaits its FEC parity shard f2[2].
        assert_eq!(receiver.push(&mut f2[1]), ReceiveEvent::Pending);
        assert_eq!(receiver.push(&mut f3[0]), ReceiveEvent::Pending);
        assert_eq!(receiver.push(&mut f4[0]), ReceiveEvent::Pending);
        assert_eq!(receiver.push(&mut f3[1]), ReceiveEvent::Pending);
        assert_eq!(receiver.push(&mut f4[1]), ReceiveEvent::Pending);
        assert_eq!(receiver.pending_frame_number(), Some(2));
        assert_eq!(receiver.latest_seen_frame(), Some(4));

        // Late FEC parity shard f2[2] recovers Frame 2 and drains Frames 3 and 4 without NeedKeyframe!
        match receiver.push(&mut f2[2]) {
            ReceiveEvent::Frame(u) => {
                assert_eq!(u.number, 2);
                assert!(!u.keyframe);
                assert_eq!(u.bytes, p2_bytes);
            }
            other => panic!("expected recovered frame 2, got {other:?}"),
        }
        match receiver.pop_ready() {
            Some(ReceiveEvent::Frame(u)) => {
                assert_eq!(u.number, 3);
                assert_eq!(u.bytes, p3_bytes);
            }
            other => panic!("expected drained frame 3, got {other:?}"),
        }
        match receiver.pop_ready() {
            Some(ReceiveEvent::Frame(u)) => {
                assert_eq!(u.number, 4);
                assert_eq!(u.bytes, p4_bytes);
            }
            other => panic!("expected drained frame 4, got {other:?}"),
        }
        assert!(receiver.pop_ready().is_none());

        let metrics_ok = receiver.take_bitrate_metrics();
        assert_eq!(metrics_ok.assembled_units, 4);
        assert_eq!(metrics_ok.expected_frames, 4);
        assert_eq!(metrics_ok.unrecovered_frames, 0);
        assert_eq!(metrics_ok.recovered_source_shards, 1);

        // Now push 4 incomplete frames (Frames 5, 6, 7, 8) filling all 4 window slots -> Pending.
        for num in 5..=8u32 {
            let mut f = packetize(&vec![num as u8; 90], num, false, &mut cipher);
            assert_eq!(receiver.push(&mut f[0]), ReceiveEvent::Pending);
        }
        assert_eq!(receiver.pending_frame_number(), Some(5));
        assert_eq!(receiver.latest_seen_frame(), Some(8));

        // 5th incomplete Frame 9 overflows the 4-frame window, evicts Frame 5, and emits NeedKeyframe.
        let mut f9 = packetize(&[9u8; 90], 9, false, &mut cipher);
        assert_eq!(receiver.push(&mut f9[0]), ReceiveEvent::NeedKeyframe);
        assert_eq!(receiver.pending_frame_number(), Some(6));
        assert_eq!(receiver.latest_seen_frame(), Some(9));
        let metrics_overflow = receiver.take_bitrate_metrics();
        assert_eq!(metrics_overflow.unrecovered_frames, 1);
    }

    pub(crate) fn packetize(data: &[u8], frame: u32, idr: bool, cipher: &mut VideoCipher) -> Vec<Vec<u8>> {
        let mut header = [0; 8];
        assert!(pl_write_header(
            &mut header,
            data.len(),
            CAPACITY as u32,
            idr,
            false,
            1200
        ));
        let frame_payload = [header.as_slice(), data].concat();
        let blocks: Vec<&[u8]> = frame_payload.chunks(3 * CAPACITY).collect();
        let mut packets = Vec::new();
        for (block, payload) in blocks.iter().enumerate() {
            let sources = payload.len().div_ceil(CAPACITY);
            let mut shards = vec![vec![0; SHARD_SIZE]; sources + 1];
            let base = (65534 + packets.len()) as u32;
            for (index, data) in payload.chunks(CAPACITY).enumerate() {
                pl_video_source(
                    (&mut shards[index][..PREFIX]).try_into().unwrap(),
                    base,
                    index as u32,
                    sources as u32,
                    frame,
                    block as u8,
                    (blocks.len() - 1) as u8,
                );
                shards[index][PREFIX..PREFIX + data.len()].copy_from_slice(data);
            }
            let ptrs: Vec<_> = shards.iter_mut().map(Vec::as_mut_ptr).collect();
            assert_eq!(
                unsafe {
                    recovery::pl_video_encode(ptrs.as_ptr(), sources as u32, 1, SHARD_SIZE as u32)
                },
                0
            );
            for (index, mut bytes) in shards.into_iter().enumerate() {
                pl_video_shard(
                    (&mut bytes[..PREFIX]).try_into().unwrap(),
                    base,
                    index as u32,
                    2 * frame,
                    frame,
                    sources as u32,
                    100 / sources as u32,
                    block as u8,
                    (blocks.len() - 1) as u8,
                );
                let mut prefix = [0; ENCRYPTION];
                assert!(cipher.seal(frame, &mut prefix, &mut bytes));
                packets.push([prefix.as_slice(), bytes.as_slice()].concat());
            }
        }
        packets
    }
}

struct Frame {
    number: u32,
    timestamp: u32,
    last: usize,
    payload_at: usize,
    blocks: [Option<Block>; MAX_BLOCKS],
}

impl Frame {
    fn new(packet: &Shard) -> Self {
        Self {
            number: packet.number,
            timestamp: packet.timestamp,
            last: packet.last,
            payload_at: packet.payload_at,
            blocks: array::from_fn(|_| None),
        }
    }

    fn insert(&mut self, shard: Shard, packet: &[u8]) -> bool {
        if shard.last != self.last
            || shard.timestamp != self.timestamp
            || shard.payload_at != self.payload_at
        {
            return false;
        }
        let block = self.blocks[shard.block].get_or_insert_with(|| Block::new(&shard));
        if block.base != shard.base
            || block.sources != shard.sources
            || block.slots.len() != shard.sources + shard.repairs
            || block.slots[shard.index].is_some()
        {
            return false;
        }
        block.slots[shard.index] = Some(packet.to_vec());
        block.received += 1;
        block.received_sources += usize::from(shard.index < block.sources);
        true
    }

    fn ready(&mut self, size: usize) -> bool {
        let wire_size = size.saturating_sub(PREFIX.saturating_sub(self.payload_at));
        self.blocks[..=self.last]
            .iter_mut()
            .all(|block| block.as_mut().is_some_and(|block| block.complete(wire_size)))
    }

    fn sources_used(&self) -> (u64, u64) {
        self.blocks
            .iter()
            .flatten()
            .fold((0, 0), |(source, recovered), block| {
                (
                    source + block.sources as u64,
                    recovered + (block.sources - block.received_sources) as u64,
                )
            })
    }

    fn finish(self, version: &[i32; 4], legacy_codec: Option<Codec>) -> Option<AccessUnit> {
        let mut slots = self
            .blocks
            .into_iter()
            .take(self.last + 1)
            .flatten()
            .flat_map(|block| block.slots.into_iter().take(block.sources))
            .peekable();
        let first = slots.peek()?.as_ref()?;
        let (header, frame_type, latency, final_len) =
            video_header::decode_header(first.get(self.payload_at..)?, version)?;
        let legacy_annex_b = matches!(legacy_codec, Some(Codec::H264 | Codec::Hevc));
        let mut payload = Vec::new();
        let mut prefix = self.payload_at + header;
        while let Some(shard) = slots.next() {
            let shard = shard?;
            let tail = if !legacy_annex_b && slots.peek().is_none() && final_len != 0 {
                self.payload_at + final_len as usize
            } else {
                shard.len()
            };
            payload.extend_from_slice(shard.get(prefix..tail)?);
            prefix = self.payload_at;
        }
        if payload.is_empty() {
            return None;
        }
        let [major, minor, patch, _] = *version;
        let keyframe = if (major, minor, patch) < (7, 1, 350) && legacy_annex_b {
            legacy_codec.is_some_and(|codec| legacy_random_access(&payload, codec))
        } else {
            frame_type == 2
        };
        Some(AccessUnit {
            number: self.number,
            timestamp_90khz: self.timestamp,
            host_latency_100us: latency,
            keyframe,
            bytes: payload,
        })
    }
}

fn legacy_random_access(payload: &[u8], codec: Codec) -> bool {
    let nal_units = payload.windows(4).filter_map(|sequence| {
        (sequence[..3] == [0, 0, 1] && sequence[3] < 0x80).then_some(sequence[3])
    });
    match codec {
        Codec::H264 => {
            let mut types = nal_units
                .map(|header| header & 0x1f)
                .filter(|kind| !matches!(kind, 6 | 9));
            types.next() == Some(7) && types.find(|kind| (1..=5).contains(kind)) == Some(5)
        }
        Codec::Hevc => {
            let mut types = nal_units
                .map(|header| (header & 0x7e) >> 1)
                .filter(|kind| !matches!(kind, 35 | 39));
            types.next() == Some(32)
                && types
                    .find(|kind| *kind <= 31)
                    .is_some_and(|kind| (16..=21).contains(&kind))
        }
        Codec::Av1 => false,
    }
}

struct Block {
    base: u16,
    sources: usize,
    received: usize,
    received_sources: usize,
    slots: Vec<Option<Vec<u8>>>,
}

impl Block {
    fn new(shard: &Shard) -> Self {
        Self {
            base: shard.base,
            sources: shard.sources,
            received: 0,
            received_sources: 0,
            slots: vec![None; shard.sources + shard.repairs],
        }
    }

    fn complete(&mut self, size: usize) -> bool {
        if self.received < self.sources {
            return false;
        }
        if self.slots[..self.sources].iter().all(Option::is_some) {
            return true;
        }
        let marks: Vec<u8> = self
            .slots
            .iter()
            .map(|slot| u8::from(slot.is_none()))
            .collect();
        let mut storage: Vec<Vec<u8>> = self
            .slots
            .iter()
            .map(|slot| {
                let mut padded = slot.clone().unwrap_or_default();
                padded.resize(size, 0);
                padded
            })
            .collect();
        let addresses: Vec<*mut u8> = storage.iter_mut().map(Vec::as_mut_ptr).collect();
        // Each row has a distinct fully initialized allocation of size bytes.
        let status = unsafe {
            recovery::pl_video_recover(
                addresses.as_ptr(),
                marks.as_ptr(),
                self.sources as u32,
                (self.slots.len() - self.sources) as u32,
                size as u32,
            )
        };
        if status < 0 {
            return false;
        }
        for (slot, recovered) in self.slots[..self.sources].iter_mut().zip(storage) {
            if slot.is_none() {
                *slot = Some(recovered);
            }
        }
        true
    }
}
