use std::{array, collections::VecDeque};

use piulink_wire::{recovery, video_cipher::VideoCipher, video_header};

use crate::Codec;

const RTP: usize = 12;
const NV: usize = 16;
const EXTENSION: usize = 4;
const PREFIX: usize = RTP + NV + EXTENSION;
const ENCRYPTION: usize = 32;
const MAX_DATAGRAM: usize = 4096;
const MAX_BLOCKS: usize = 4;
const MAX_REASSEMBLY_FRAMES: usize = 4;
const MAX_REASSEMBLY_FRAMES_RECOVERY: usize = 24;
const END: u8 = 2;
const START: u8 = 4;

pub const BUFFER_TYPE_PICDATA: i32 = 0;
pub const BUFFER_TYPE_SPS: i32 = 1;
pub const BUFFER_TYPE_PPS: i32 = 2;
pub const BUFFER_TYPE_VPS: i32 = 3;

pub const FRAME_TYPE_PFRAME: i32 = 0;
pub const FRAME_TYPE_IDR: i32 = 1;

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

pub struct VideoReceiver {
    cipher: Option<VideoCipher>,
    version: [i32; 4],
    shard_size: usize,
    frames: VecDeque<Frame>,
    completed: Option<u32>,
    assembled: Option<u32>,
    needs_keyframe: bool,
    legacy_codec: Option<Codec>,
}

impl VideoReceiver {
    pub fn for_codec(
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
            cipher: key.and_then(|k| VideoCipher::new(k)),
            version,
            shard_size,
            frames: VecDeque::with_capacity(MAX_REASSEMBLY_FRAMES),
            completed: None,
            assembled: None,
            needs_keyframe: true,
            legacy_codec,
        })
    }

    pub fn latest_seen_frame(&self) -> Option<u32> {
        self.frames
            .back()
            .map(|f| f.number)
            .or(self.completed)
    }

    pub(crate) fn last_assembled(&self) -> Option<u32> {
        self.assembled
    }

    pub fn require_keyframe(&mut self) {
        self.needs_keyframe = true;
    }

    /// Drains the head frame if it became ready while waiting behind a previous frame.
    pub fn pop_ready(&mut self) -> Option<ReceiveEvent> {
        if self
            .frames
            .front_mut()
            .is_some_and(|f| f.ready(self.shard_size))
        {
            Some(self.emit_head_frame())
        } else {
            None
        }
    }

    fn emit_head_frame(&mut self) -> ReceiveEvent {
        let frame = self.frames.pop_front().expect("frame");
        if let Some(prev) = self.completed {
            if frame.number != prev.wrapping_add(1) {
                self.needs_keyframe = true;
            }
        }
        self.completed = Some(frame.number);
        let Some(unit) = frame.finish(&self.version, self.legacy_codec) else {
            self.needs_keyframe = true;
            return ReceiveEvent::NeedKeyframe;
        };
        self.assembled = Some(unit.number);
        if unit.keyframe {
            self.needs_keyframe = false;
        }
        if self.needs_keyframe {
            ReceiveEvent::NeedKeyframe
        } else {
            ReceiveEvent::Frame(unit)
        }
    }

    pub fn pending_frame_number(&self) -> Option<u32> {
        self.frames.front().map(|f| f.number)
    }

    pub fn expire_pending(&mut self) -> bool {
        if self.frames.pop_front().is_some() {
            self.needs_keyframe = true;
            true
        } else {
            false
        }
    }

    pub fn push(&mut self, datagram: &mut [u8]) -> ReceiveEvent {
        if datagram.len() > MAX_DATAGRAM {
            return ReceiveEvent::Discarded;
        }
        let clear = match &self.cipher {
            Some(c) if c.open(datagram) => &datagram[ENCRYPTION..],
            Some(_) => return ReceiveEvent::Discarded,
            None => &datagram[..],
        };
        let Some(packet) = Shard::parse(clear, self.shard_size, self.legacy_codec.is_some()) else {
            return ReceiveEvent::Discarded;
        };
        if self.completed.is_some_and(|n| !ahead(packet.number, n)) {
            return ReceiveEvent::Discarded;
        }

        let frame_limit = if self.needs_keyframe {
            MAX_REASSEMBLY_FRAMES_RECOVERY
        } else {
            MAX_REASSEMBLY_FRAMES
        };
        let mut loss = false;
        let inserted = if let Some(existing) = self
            .frames
            .iter_mut()
            .find(|f| f.number == packet.number)
        {
            existing.insert(packet, clear)
        } else {
            if self.frames.len() >= frame_limit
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
                    if let Some(prev) = self.completed {
                        let gap = packet_number.wrapping_sub(prev);
                        if gap > MAX_REASSEMBLY_FRAMES as u32 {
                            self.needs_keyframe = true;
                            loss = true;
                        }
                    }
                } else if self.frames.len() >= frame_limit {
                    let _ = self.frames.pop_front();
                    self.needs_keyframe = true;
                    loss = true;
                }
                let idx = self
                    .frames
                    .iter()
                    .position(|f| ahead(f.number, packet_number))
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
            .is_some_and(|f| f.ready(self.shard_size))
        {
            return self.emit_head_frame();
        }
        if self.needs_keyframe {
            // While waiting for a recovery IDR, a completed IDR may sit behind
            // an older incomplete P-frame. Keep successors of a partial IDR in
            // the bounded reorder queue, but allow a newer IDR to bypass them.
            if let Some(ready_idx) = self
                .frames
                .iter_mut()
                .enumerate()
                .skip(1)
                .find_map(|(i, f)| (f.cached.is_none() && f.ready(self.shard_size)).then_some(i))
            {
                let frame = self.frames.remove(ready_idx).expect("ready frame");
                if let Some(unit) = frame.finish(&self.version, self.legacy_codec) {
                    if unit.keyframe {
                        for _ in 0..ready_idx {
                            let _ = self.frames.pop_front();
                        }
                        self.completed = Some(unit.number);
                        self.assembled = Some(unit.number);
                        self.needs_keyframe = false;
                        return ReceiveEvent::Frame(unit);
                    }
                    self.frames.insert(ready_idx, Frame {
                        number: unit.number,
                        timestamp: 0,
                        last: 0,
                        payload_at: 0,
                        blocks: array::from_fn(|_| None),
                        cached: Some(unit),
                    });
                    return if loss { ReceiveEvent::NeedKeyframe } else { ReceiveEvent::Pending };
                }
                return ReceiveEvent::NeedKeyframe;
            }
        }
        if loss {
            ReceiveEvent::NeedKeyframe
        } else {
            ReceiveEvent::Pending
        }
    }
}

/// Splits a completed H.264 / HEVC / AV1 access unit into the exact buffer slices expected
/// by `MediaCodecDecoderRenderer.submitDecodeUnit`:
/// - AV1: single `BUFFER_TYPE_PICDATA`
/// - H.264 / HEVC P-frame: single `BUFFER_TYPE_PICDATA` (with leading AUD stripped)
/// - H.264 / HEVC IDR: individual `VPS` / `SPS` / `PPS` Annex-B NALs followed by merged `PICDATA`
pub fn split_for_mediacodec(
    codec: Codec,
    keyframe: bool,
    bytes: &[u8],
    preserve_hevc_sei: bool,
) -> Vec<(i32, Vec<u8>)> {
    if codec == Codec::Av1 {
        return vec![(BUFFER_TYPE_PICDATA, bytes.to_vec())];
    }
    let hevc = codec == Codec::Hevc;
    if !keyframe {
        let Ok(byte_len) = u32::try_from(bytes.len()) else {
            return Vec::new();
        };
        let skip = unsafe {
            piulink_wire::annexb::pl_nal_leading_policy(
                bytes.as_ptr(),
                byte_len,
                hevc,
                preserve_hevc_sei,
            ) as usize
        };
        let slice = bytes.get(skip..).unwrap_or(&[]);
        if slice.is_empty() {
            return Vec::new();
        }
        return vec![(BUFFER_TYPE_PICDATA, slice.to_vec())];
    }

    let mut units = Vec::new();
    let mut pic_data = Vec::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let rem = &bytes[cursor..];
        let pfx = annexb_prefix(rem);
        let next_rel = annexb_next(rem);
        if pfx == 0 {
            cursor += next_rel;
            continue;
        }
        let nal = &rem[..next_rel];
        let Some(&hdr) = nal.get(pfx) else {
            cursor += next_rel;
            continue;
        };
        if hevc {
            match (hdr >> 1) & 63 {
                32 => units.push((BUFFER_TYPE_VPS, nal.to_vec())),
                33 => units.push((BUFFER_TYPE_SPS, nal.to_vec())),
                34 => units.push((BUFFER_TYPE_PPS, nal.to_vec())),
                35 => {} // strip AUD
                39 if !preserve_hevc_sei => {}
                _ => pic_data.extend_from_slice(nal),
            }
        } else {
            match hdr & 31 {
                7 => units.push((BUFFER_TYPE_SPS, nal.to_vec())),
                8 => units.push((BUFFER_TYPE_PPS, nal.to_vec())),
                6 | 9 => {} // strip SEI and AUD for H.264 CSD/IDR
                _ => pic_data.extend_from_slice(nal),
            }
        }
        cursor += next_rel;
    }
    if !pic_data.is_empty() {
        units.push((BUFFER_TYPE_PICDATA, pic_data));
    }
    units
}

fn annexb_prefix(bytes: &[u8]) -> usize {
    match bytes {
        [0, 0, 0, 1, _, ..] => 4,
        [0, 0, 1, _, ..] => 3,
        _ => 0,
    }
}

fn annexb_next(bytes: &[u8]) -> usize {
    let start = annexb_prefix(bytes);
    let mut pos = start;
    while pos + 3 < bytes.len() {
        if annexb_prefix(&bytes[pos..]) != 0 {
            return pos;
        }
        pos += 1;
    }
    bytes.len()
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

struct Frame {
    cached: Option<AccessUnit>,
    number: u32,
    timestamp: u32,
    last: usize,
    payload_at: usize,
    blocks: [Option<Block>; MAX_BLOCKS],
}

impl Frame {
    fn new(packet: &Shard) -> Self {
        Self {
            cached: None,
            number: packet.number,
            timestamp: packet.timestamp,
            last: packet.last,
            payload_at: packet.payload_at,
            blocks: array::from_fn(|_| None),
        }
    }

    fn insert(&mut self, shard: Shard, packet: &[u8]) -> bool {
        if self.cached.is_some() || shard.last != self.last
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
        true
    }

    fn ready(&mut self, size: usize) -> bool {
        if self.cached.is_some() { return true; }
        let wire_size = size.saturating_sub(PREFIX.saturating_sub(self.payload_at));
        self.blocks[..=self.last]
            .iter_mut()
            .all(|b| b.as_mut().is_some_and(|b| b.complete(wire_size)))
    }

    fn finish(self, version: &[i32; 4], legacy_codec: Option<Codec>) -> Option<AccessUnit> {
        if let Some(unit) = self.cached { return Some(unit); }
        let total_sources: usize = self.blocks[..=self.last]
            .iter()
            .flatten()
            .map(|b| b.sources)
            .sum();
        let mut slots = self
            .blocks
            .into_iter()
            .take(self.last + 1)
            .flatten()
            .flat_map(|b| b.slots.into_iter().take(b.sources))
            .peekable();
        let first = slots.peek()?.as_ref()?;
        let (header, frame_type, latency, final_len) =
            video_header::decode_header(first.get(self.payload_at..)?, version)?;
        let legacy_annex_b = matches!(legacy_codec, Some(Codec::H264 | Codec::Hevc));
        let shard_body = first.len().saturating_sub(self.payload_at);
        let mut payload = Vec::with_capacity(total_sources.saturating_mul(shard_body));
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
            legacy_codec.is_some_and(|c| legacy_random_access(&payload, c))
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
    let nal_units = payload.windows(4).filter_map(|seq| {
        (seq[..3] == [0, 0, 1] && seq[3] < 0x80).then_some(seq[3])
    });
    match codec {
        Codec::H264 => {
            let mut types = nal_units
                .map(|h| h & 0x1f)
                .filter(|k| !matches!(k, 6 | 9));
            types.next() == Some(7) && types.find(|k| (1..=5).contains(k)) == Some(5)
        }
        Codec::Hevc => {
            let mut types = nal_units
                .map(|h| (h & 0x7e) >> 1)
                .filter(|k| !matches!(k, 35 | 39));
            types.next() == Some(32)
                && types
                    .find(|k| *k <= 31)
                    .is_some_and(|k| (16..=21).contains(&k))
        }
        Codec::Av1 => false,
    }
}

struct Block {
    base: u16,
    sources: usize,
    received: usize,
    slots: Vec<Option<Vec<u8>>>,
}

impl Block {
    fn new(shard: &Shard) -> Self {
        Self {
            base: shard.base,
            sources: shard.sources,
            received: 0,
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
            .map(|s| u8::from(s.is_none()))
            .collect();
        let mut storage: Vec<Vec<u8>> = self
            .slots
            .iter()
            .map(|s| {
                let mut padded = s.clone().unwrap_or_default();
                padded.resize(size, 0);
                padded
            })
            .collect();
        let addresses: Vec<*mut u8> = storage.iter_mut().map(Vec::as_mut_ptr).collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_hevc_and_h264_idr_into_csd_and_picdata() {
        let hevc_idr = [
            0, 0, 0, 1, 0x40, 0x01, 0xaa, // VPS (type 32)
            0, 0, 0, 1, 0x42, 0x01, 0xbb, // SPS (type 33)
            0, 0, 0, 1, 0x44, 0x01, 0xcc, // PPS (type 34)
            0, 0, 0, 1, 0x26, 0x01, 0xdd, // IDR_W_RADL (type 19)
        ];
        let out = split_for_mediacodec(Codec::Hevc, true, &hevc_idr, false);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].0, BUFFER_TYPE_VPS);
        assert_eq!(out[1].0, BUFFER_TYPE_SPS);
        assert_eq!(out[2].0, BUFFER_TYPE_PPS);
        assert_eq!(out[3].0, BUFFER_TYPE_PICDATA);
        assert_eq!(out[3].1, vec![0, 0, 0, 1, 0x26, 0x01, 0xdd]);
    }

    fn make_modern_shard(
        frame_number: u32,
        frame_type: u8,
        shard_index: u8,
        total_shards: u8,
        packet_size: usize,
        payload: &[u8],
    ) -> Vec<u8> {
        let shard_size = packet_size + RTP + EXTENSION;
        let mut buf = vec![0u8; shard_size];
        // RTP header (12 bytes): version 2, extension bit set (0x90)
        buf[0] = 0x90;
        let seq = (frame_number as u16).wrapping_mul(16).wrapping_add(shard_index as u16);
        buf[2..4].copy_from_slice(&seq.to_be_bytes());
        buf[4..8].copy_from_slice(&(frame_number * 3000).to_be_bytes());
        // NV_VIDEO_PACKET at offset 16..32 (after 12B RTP + 4B ext):
        // streamPacketIndex = frame_number, frameIndex = frame_number,
        // flags = START(0x04) on shard 0 | END(0x02) on last shard,
        // multiFecFlags = 0x10 (block 0 of 0), multiFecBlocks = 0x00,
        // fecInfo = (shard_index << 12) | (total_shards << 22) | (0 << 4)
        let mut flags = 0u8;
        if shard_index == 0 {
            flags |= 0x04;
        }
        if shard_index + 1 == total_shards {
            flags |= 0x02;
        }
        let fec_info: u32 = ((shard_index as u32) << 12) | ((total_shards as u32) << 22);
        buf[20..24].copy_from_slice(&frame_number.to_le_bytes());
        buf[24] = flags;
        buf[25] = 0;
        buf[26] = 0x10;
        buf[27] = 0;
        buf[28..32].copy_from_slice(&fec_info.to_le_bytes());
        let mut cursor = PREFIX;
        if shard_index == 0 {
            // Frame header (8 bytes for modern >= 7.1.431): headerType at +0, frameType at +3
            buf[cursor] = 0x01;
            buf[cursor + 3] = frame_type;
            cursor += 8;
        }
        let copy_len = payload.len().min(buf.len() - cursor);
        buf[cursor..cursor + copy_len].copy_from_slice(&payload[..copy_len]);
        buf
    }

    #[test]
    fn ready_p_frame_survives_partial_recovery_idr() {
        let mut rx = VideoReceiver::for_codec(None, 64, [7, 1, 450, -1], Codec::H264).unwrap();
        let mut head = make_modern_shard(1, 2, 0, 2, 64, &[0, 0, 0, 1, 0x65, 1]);
        let mut tail = make_modern_shard(1, 2, 1, 2, 64, &[2, 3, 4, 5]);
        let mut next = make_modern_shard(2, 1, 0, 1, 64, &[0, 0, 0, 1, 0x41, 6]);
        assert!(matches!(rx.push(&mut head), ReceiveEvent::Pending));
        assert!(matches!(rx.push(&mut next), ReceiveEvent::Pending));
        assert!(matches!(rx.push(&mut tail), ReceiveEvent::Frame(u) if u.keyframe));
        assert!(matches!(rx.pop_ready(), Some(ReceiveEvent::Frame(u)) if u.number == 2 && !u.keyframe));
    }

    #[test]
    fn two_slot_window_handles_cross_frame_udp_reordering_without_idr() {
        let packet_size = 64u32;
        let mut rx = VideoReceiver::for_codec(None, packet_size, [7, 1, 450, -1], Codec::H264)
            .expect("receiver");

        // Frame 1: 2-shard IDR (frame_type = 2)
        let mut f1_s0 = make_modern_shard(1, 2, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x65, 1]);
        let mut f1_s1 = make_modern_shard(1, 2, 1, 2, packet_size as usize, &[2, 3, 4, 5]);
        // Frame 2: 2-shard P-frame (frame_type = 1)
        let mut f2_s0 = make_modern_shard(2, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41, 6]);
        let mut f2_s1 = make_modern_shard(2, 1, 1, 2, packet_size as usize, &[7, 8, 9, 10]);

        // Cross-frame reorder: f1_s0 -> f2_s0 -> f1_s1 -> f2_s1
        assert!(matches!(rx.push(&mut f1_s0), ReceiveEvent::Pending));
        assert!(matches!(rx.push(&mut f2_s0), ReceiveEvent::Pending));
        match rx.push(&mut f1_s1) {
            ReceiveEvent::Frame(u) => {
                assert_eq!(u.number, 1);
                assert!(u.keyframe);
            }
            other => panic!("expected frame 1, got {other:?}"),
        }
        match rx.push(&mut f2_s1) {
            ReceiveEvent::Frame(u) => {
                assert_eq!(u.number, 2);
                assert!(!u.keyframe);
            }
            other => panic!("expected frame 2 without IDR, got {other:?}"),
        }
        assert!(rx.pop_ready().is_none());

        // Frame 3 (2 shards) + Frame 4 (1 shard arriving before f3_s1):
        // f3 completes on f3_s1, then f4 drains immediately via pop_ready().
        let mut f3_s0 = make_modern_shard(3, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41, 11]);
        let mut f3_s1 = make_modern_shard(3, 1, 1, 2, packet_size as usize, &[12, 13]);
        let mut f4_s0 = make_modern_shard(4, 1, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x41, 14]);
        assert!(matches!(rx.push(&mut f3_s0), ReceiveEvent::Pending));
        assert!(matches!(rx.push(&mut f4_s0), ReceiveEvent::Pending));
        match rx.push(&mut f3_s1) {
            ReceiveEvent::Frame(u) => {
                assert_eq!(u.number, 3);
                assert!(!u.keyframe);
            }
            other => panic!("expected frame 3, got {other:?}"),
        }
        match rx.pop_ready() {
            Some(ReceiveEvent::Frame(u)) => {
                assert_eq!(u.number, 4);
                assert!(!u.keyframe);
            }
            other => panic!("expected frame 4 via pop_ready(), got {other:?}"),
        }
    }

    #[test]
    fn expire_pending_promotes_next_frame_without_inverting_window() {
        let packet_size = 64u32;
        let mut rx = VideoReceiver::for_codec(None, packet_size, [7, 1, 450, -1], Codec::H264)
            .expect("receiver");

        // Frame 1 completes cleanly as initial IDR.
        let mut f1 = make_modern_shard(1, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65, 1]);
        assert!(matches!(rx.push(&mut f1), ReceiveEvent::Frame(u) if u.number == 1 && u.keyframe));

        // Frame 2 loses shard 1 (stuck in `frame`), while Frame 3 (complete IDR) sits in `next_frame`.
        let mut f2_s0 = make_modern_shard(2, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41, 2]);
        let mut f3_idr = make_modern_shard(3, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65, 3]);
        assert!(matches!(rx.push(&mut f2_s0), ReceiveEvent::Pending));
        assert!(matches!(rx.push(&mut f3_idr), ReceiveEvent::Pending));
        assert_eq!(rx.pending_frame_number(), Some(2));

        // Expiring stalled Frame 2 must promote Frame 3 to `frame` so pop_ready() emits the IDR.
        assert!(rx.expire_pending());
        assert_eq!(rx.pending_frame_number(), Some(3));
        match rx.pop_ready() {
            Some(ReceiveEvent::Frame(u)) => {
                assert_eq!(u.number, 3);
                assert!(u.keyframe);
            }
            other => panic!("expected promoted IDR frame 3 via pop_ready(), got {other:?}"),
        }
        assert_eq!(rx.pending_frame_number(), None);

        // Next: Frame 4 and Frame 5 are both incomplete; expiring Frame 4 promotes Frame 5
        // and enters recovery (`needs_keyframe = true`). When Frame 6 (IDR) completes behind
        // incomplete Frame 5, it is promoted and emitted immediately without waiting behind
        // dead Frame 5, unlocking Frame 7 cleanly.
        let mut f4_s0 = make_modern_shard(4, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41, 4]);
        let mut f5_s0 = make_modern_shard(5, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41, 5]);
        let mut f6_idr = make_modern_shard(6, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65, 6]);
        let mut f7_p = make_modern_shard(7, 1, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x41, 7]);
        assert!(matches!(rx.push(&mut f4_s0), ReceiveEvent::Pending));
        assert!(matches!(rx.push(&mut f5_s0), ReceiveEvent::Pending));
        assert!(rx.expire_pending());
        assert_eq!(rx.pending_frame_number(), Some(5));
        assert!(matches!(rx.push(&mut f6_idr), ReceiveEvent::Frame(u) if u.number == 6 && u.keyframe));
        assert_eq!(rx.pending_frame_number(), None);
        assert!(matches!(rx.push(&mut f7_p), ReceiveEvent::Frame(u) if u.number == 7 && !u.keyframe));
    }

    fn make_modern_fec_frame(
        frame_number: u32,
        idr: bool,
        packet_size: usize,
        payload: &[u8],
    ) -> Vec<Vec<u8>> {
        let capacity = packet_size - NV;
        let shard_size = packet_size + RTP + EXTENSION;
        let mut header = [0u8; 8];
        assert!(video_header::pl_write_header(
            &mut header,
            payload.len(),
            capacity as u32,
            idr,
            false,
            1000,
        ));
        let frame_payload = [header.as_slice(), payload].concat();
        let sources = frame_payload.len().div_ceil(capacity);
        assert!(sources >= 2);
        let fec_percent = 100u32.div_ceil(sources as u32);
        let mut shards = vec![vec![0u8; shard_size]; sources + 1];
        let base = (frame_number as u32).wrapping_mul(16);
        for (i, chunk) in frame_payload.chunks(capacity).enumerate() {
            let s = &mut shards[i];
            s[16..20].copy_from_slice(&base.wrapping_add(i as u32).wrapping_shl(8).to_le_bytes());
            s[20..24].copy_from_slice(&frame_number.to_le_bytes());
            s[24] = 1
                | if i == 0 { START } else { 0 }
                | if i + 1 == sources { END } else { 0 };
            s[26] = 0x10;
            s[27] = 0;
            s[PREFIX..PREFIX + chunk.len()].copy_from_slice(chunk);
        }
        let ptrs: Vec<*mut u8> = shards.iter_mut().map(Vec::as_mut_ptr).collect();
        assert_eq!(
            unsafe {
                recovery::pl_video_encode(ptrs.as_ptr(), sources as u32, 1, shard_size as u32)
            },
            0
        );
        for (i, s) in shards.iter_mut().enumerate() {
            s[0] = 0x90;
            let seq = (base.wrapping_add(i as u32)) as u16;
            s[2..4].copy_from_slice(&seq.to_be_bytes());
            s[4..8].copy_from_slice(&(frame_number * 3000).to_be_bytes());
            s[20..24].copy_from_slice(&frame_number.to_le_bytes());
            s[27] = 0;
            let fec_info: u32 =
                ((i as u32) << 12) | ((sources as u32) << 22) | (fec_percent << 4);
            s[28..32].copy_from_slice(&fec_info.to_le_bytes());
        }
        shards
    }

    #[test]
    fn four_slot_window_recovers_three_frame_out_of_order_fec_and_evicts_on_fifth_frame() {
        let packet_size = 80u32; // capacity = 64
        let mut rx = VideoReceiver::for_codec(None, packet_size, [7, 1, 450, -1], Codec::H264)
            .expect("receiver");

        // Frame 1: initial IDR completes cleanly.
        let mut f1 = make_modern_shard(1, 2, 0, 1, packet_size as usize, &[0, 0, 0, 1, 0x65, 1]);
        assert!(matches!(rx.push(&mut f1), ReceiveEvent::Frame(u) if u.number == 1 && u.keyframe));

        // Frames 2, 3, 4: three consecutive 2-source + 1-parity P-frames (90 bytes each).
        let p2_bytes: Vec<u8> = (0..90u8).map(|i| i.wrapping_add(20)).collect();
        let p3_bytes: Vec<u8> = (0..90u8).map(|i| i.wrapping_add(30)).collect();
        let p4_bytes: Vec<u8> = (0..90u8).map(|i| i.wrapping_add(40)).collect();
        let mut f2 = make_modern_fec_frame(2, false, packet_size as usize, &p2_bytes);
        let mut f3 = make_modern_fec_frame(3, false, packet_size as usize, &p3_bytes);
        let mut f4 = make_modern_fec_frame(4, false, packet_size as usize, &p4_bytes);

        // Interleave packets across N=2, N+1=3, N+2=4 while Frame 2 lost source shard 0
        // and its FEC parity shard (f2[2]) arrives last after shards of Frames 3 and 4!
        assert_eq!(rx.push(&mut f2[1]), ReceiveEvent::Pending);
        assert_eq!(rx.push(&mut f3[0]), ReceiveEvent::Pending);
        assert_eq!(rx.push(&mut f4[0]), ReceiveEvent::Pending);
        assert_eq!(rx.push(&mut f3[1]), ReceiveEvent::Pending);
        assert_eq!(rx.push(&mut f4[1]), ReceiveEvent::Pending);
        assert_eq!(rx.pending_frame_number(), Some(2));
        assert_eq!(rx.latest_seen_frame(), Some(4));

        // Late FEC parity shard for Frame 2 recovers Frame 2 and unlocks Frames 3 and 4 in order.
        match rx.push(&mut f2[2]) {
            ReceiveEvent::Frame(u) => {
                assert_eq!(u.number, 2);
                assert!(!u.keyframe);
                assert_eq!(u.bytes, p2_bytes);
            }
            other => panic!("expected recovered frame 2, got {other:?}"),
        }
        match rx.pop_ready() {
            Some(ReceiveEvent::Frame(u)) => {
                assert_eq!(u.number, 3);
                assert_eq!(u.bytes, p3_bytes);
            }
            other => panic!("expected drained frame 3, got {other:?}"),
        }
        match rx.pop_ready() {
            Some(ReceiveEvent::Frame(u)) => {
                assert_eq!(u.number, 4);
                assert_eq!(u.bytes, p4_bytes);
            }
            other => panic!("expected drained frame 4, got {other:?}"),
        }
        assert!(rx.pop_ready().is_none());

        // Now fill all 4 slots with incomplete Frames 5, 6, 7, 8 -> all remain Pending.
        for num in 5..=8u32 {
            let mut s0 =
                make_modern_shard(num, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41, num as u8]);
            assert_eq!(rx.push(&mut s0), ReceiveEvent::Pending);
        }
        assert_eq!(rx.pending_frame_number(), Some(5));
        assert_eq!(rx.latest_seen_frame(), Some(8));

        // 5th incomplete Frame 9 overflows the 4-frame window, evicts Frame 5, and triggers NeedKeyframe.
        let mut f9_s0 = make_modern_shard(9, 1, 0, 2, packet_size as usize, &[0, 0, 0, 1, 0x41, 9]);
        assert_eq!(rx.push(&mut f9_s0), ReceiveEvent::NeedKeyframe);
        assert_eq!(rx.pending_frame_number(), Some(6));
        assert_eq!(rx.latest_seen_frame(), Some(9));
    }
}
