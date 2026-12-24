use std::{
    array,
    collections::VecDeque,
    io,
    time::{Duration, Instant},
};

use opus_decoder::OpusDecoder;
use piulink_wire::{audio_sender, media_crypto, recovery};
use zeroize::Zeroizing;

use crate::rtsp::NegotiatedOpus;

const MAX_PACKET: usize = 2048;
const SOURCE: usize = 4;
const REPAIRS: usize = 2;
const WINDOW_BLOCKS: usize = 8;
const BASE_HOLDOFF_BLOCKS: usize = 2;
const MAX_HOLDOFF_BLOCKS: usize = 4;
const BASE_HOLDOFF_DURATION: Duration = Duration::from_millis(30);
const MAX_HOLDOFF_DURATION: Duration = Duration::from_millis(60);
const HOLDOFF_RECOVERY_CLEAN_BLOCKS: u32 = 64;
const MAX_GAP_PLC_FRAMES: usize = 4;
const DECRYPT_FAILURE_WARN_THRESHOLD: u32 = 20;

/// RFC 6716 Appendix B compliant multistream Opus decoder built atop elementary
/// `OpusDecoder` instances. (`opus-decoder 0.1.1`'s `OpusMultistreamDecoder`
/// expects a non-standard outer length prefix before each sub-packet TOC byte,
/// which rejects real `libopus` 5.1/7.1 multistream packets.)
struct Rfc6716MultistreamDecoder {
    decoders: Vec<OpusDecoder>,
    coupled: usize,
    channels: usize,
    mapping: Vec<u8>,
    scratch: Vec<i16>,
    sub_buf: Vec<u8>,
}

impl Rfc6716MultistreamDecoder {
    fn new(
        sample_rate: u32,
        channels: usize,
        streams: usize,
        coupled: usize,
        mapping: &[u8],
    ) -> io::Result<Self> {
        if channels == 0 || channels > mapping.len() || streams == 0 || coupled > streams {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Opus multistream layout",
            ));
        }
        let decoded_slots = coupled
            .checked_mul(2)
            .and_then(|c| c.checked_add(streams - coupled))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Opus channel overflow"))?;
        if mapping[..channels]
            .iter()
            .any(|&slot| slot != 255 && usize::from(slot) >= decoded_slots)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Opus channel mapping out of bounds",
            ));
        }
        let mut decoders = Vec::with_capacity(streams);
        for idx in 0..streams {
            let stream_ch = if idx < coupled { 2 } else { 1 };
            decoders.push(OpusDecoder::new(sample_rate, stream_ch).map_err(io::Error::other)?);
        }
        Ok(Self {
            decoders,
            coupled,
            channels,
            mapping: mapping[..channels].to_vec(),
            scratch: vec![0i16; 5760 * 2],
            sub_buf: Vec::with_capacity(MAX_PACKET),
        })
    }

    #[cfg(test)]
    fn decode(&mut self, packet: &[u8], pcm_out: &mut [i16]) -> Result<usize, ()> {
        self.decode_with_fec(packet, pcm_out, false)
    }

    fn decode_with_fec(
        &mut self,
        packet: &[u8],
        pcm_out: &mut [i16],
        fec: bool,
    ) -> Result<usize, ()> {
        let streams = self.decoders.len();
        let fast_passthrough = streams == 1
            && ((self.channels == 2 && self.coupled == 1 && self.mapping == [0, 1])
                || (self.channels == 1 && self.coupled == 0 && self.mapping == [0]));
        if fast_passthrough {
            return self.decoders[0]
                .decode(packet, pcm_out, fec)
                .map_err(|_| ());
        }

        let mut offset = 0usize;
        let mut frame_size = None;
        let mut out_cleared = false;
        for stream_idx in 0..streams {
            let stream_ch = if stream_idx < self.coupled { 2 } else { 1 };
            let sub_packet: &[u8] = if packet.is_empty() {
                &[]
            } else if stream_idx + 1 < streams {
                let consumed =
                    parse_self_delimiting_subpacket(&packet[offset..], &mut self.sub_buf)
                        .ok_or(())?;
                offset += consumed;
                &self.sub_buf
            } else {
                if offset >= packet.len() {
                    return Err(());
                }
                &packet[offset..]
            };
            let decoded = self.decoders[stream_idx]
                .decode(sub_packet, &mut self.scratch, fec)
                .map_err(|_| ())?;
            if let Some(expected) = frame_size {
                if decoded != expected {
                    return Err(());
                }
            } else {
                if decoded.checked_mul(self.channels).is_none_or(|n| n > pcm_out.len()) {
                    return Err(());
                }
                frame_size = Some(decoded);
                if !out_cleared {
                    pcm_out[..decoded * self.channels].fill(0);
                    out_cleared = true;
                }
            }
            let frames = frame_size.unwrap();
            let base_slot = if stream_idx < self.coupled {
                stream_idx * 2
            } else {
                self.coupled * 2 + (stream_idx - self.coupled)
            };
            for (dst_ch, &slot) in self.mapping.iter().enumerate() {
                if slot == 255 {
                    continue;
                }
                let slot = usize::from(slot);
                if slot >= base_slot && slot < base_slot + stream_ch {
                    let src_ch = slot - base_slot;
                    for sample in 0..frames {
                        pcm_out[sample * self.channels + dst_ch] =
                            self.scratch[sample * stream_ch + src_ch];
                    }
                }
            }
        }
        Ok(frame_size.unwrap_or(0))
    }
}

fn read_opus_len(data: &[u8], pos: &mut usize) -> Option<(usize, usize)> {
    let start = *pos;
    let b0 = usize::from(*data.get(*pos)?);
    *pos += 1;
    let len = if b0 < 252 {
        b0
    } else {
        let b1 = usize::from(*data.get(*pos)?);
        *pos += 1;
        b0 + 4 * b1
    };
    Some((len, start))
}

/// Parses one RFC 6716 Appendix B self-delimiting Opus packet from `data`,
/// writes the equivalent standard (non-self-delimiting) Opus packet into `out`,
/// and returns the exact number of bytes consumed from `data`.
fn parse_self_delimiting_subpacket(data: &[u8], out: &mut Vec<u8>) -> Option<usize> {
    let toc = *data.first()?;
    let mut pos = 1usize;
    out.clear();
    match toc & 0x03 {
        0 => {
            let (frame_len, _) = read_opus_len(data, &mut pos)?;
            let frame = data.get(pos..pos.checked_add(frame_len)?)?;
            pos += frame_len;
            out.push(toc);
            out.extend_from_slice(frame);
            Some(pos)
        }
        1 => {
            let (frame_len, _) = read_opus_len(data, &mut pos)?;
            let total = frame_len.checked_mul(2)?;
            let frames = data.get(pos..pos.checked_add(total)?)?;
            pos += total;
            out.push(toc);
            out.extend_from_slice(frames);
            Some(pos)
        }
        2 => {
            let (len0, len0_start) = read_opus_len(data, &mut pos)?;
            let len0_end = pos;
            let (len1, _) = read_opus_len(data, &mut pos)?;
            let total = len0.checked_add(len1)?;
            let frames = data.get(pos..pos.checked_add(total)?)?;
            pos += total;
            out.push(toc);
            out.extend_from_slice(&data[len0_start..len0_end]);
            out.extend_from_slice(frames);
            Some(pos)
        }
        3 => {
            let fcb = *data.get(pos)?;
            pos += 1;
            let vbr = (fcb & 0x80) != 0;
            let has_pad = (fcb & 0x40) != 0;
            let count = usize::from(fcb & 0x3F);
            if count == 0 || count > 48 {
                return None;
            }
            let pad_hdr_start = pos;
            let mut pad_len = 0usize;
            if has_pad {
                loop {
                    let p = usize::from(*data.get(pos)?);
                    pos += 1;
                    if p == 255 {
                        pad_len = pad_len.checked_add(254)?;
                    } else {
                        pad_len = pad_len.checked_add(p)?;
                        break;
                    }
                }
            }
            let pad_hdr_end = pos;
            if !vbr {
                let (frame_len, _) = read_opus_len(data, &mut pos)?;
                let payload_len = frame_len.checked_mul(count)?;
                let total = payload_len.checked_add(pad_len)?;
                let payload = data.get(pos..pos.checked_add(total)?)?;
                pos += total;
                out.push(toc);
                out.push(fcb);
                out.extend_from_slice(&data[pad_hdr_start..pad_hdr_end]);
                out.extend_from_slice(payload);
                Some(pos)
            } else {
                let lens_start = pos;
                let mut prefix_lens_end = pos;
                let mut payload_len = 0usize;
                for i in 0..count {
                    let (flen, _) = read_opus_len(data, &mut pos)?;
                    payload_len = payload_len.checked_add(flen)?;
                    if i + 1 == count - 1 {
                        prefix_lens_end = pos;
                    }
                }
                let total = payload_len.checked_add(pad_len)?;
                let payload = data.get(pos..pos.checked_add(total)?)?;
                pos += total;
                out.push(toc);
                out.push(fcb);
                out.extend_from_slice(&data[pad_hdr_start..pad_hdr_end]);
                if count > 1 {
                    out.extend_from_slice(&data[lens_start..prefix_lens_end]);
                }
                out.extend_from_slice(payload);
                Some(pos)
            }
        }
        _ => unreachable!(),
    }
}

pub struct AudioReceiver {
    blocks: VecDeque<Block>,
    next_emit_base: Option<u16>,
    codec: Rfc6716MultistreamDecoder,
    key: Option<(Zeroizing<[u8; 16]>, u32)>,
    pcm_buf: Vec<i16>,
    channels: usize,
    started: bool,
    consecutive_decrypt_failures: u32,
    decrypt_failure_warned: bool,
    holdoff_expanded: bool,
    clean_blocks_since_loss: u32,
    base_holdoff_duration: Duration,
    max_holdoff_duration: Duration,
}

impl AudioReceiver {
    pub fn open(opus: &NegotiatedOpus, key: Option<(&[u8; 16], u32)>) -> io::Result<Self> {
        if opus.channels == 0 || opus.channels > opus.mapping.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid Opus channel count",
            ));
        }
        let codec = Rfc6716MultistreamDecoder::new(
            opus.sample_rate,
            opus.channels,
            opus.streams,
            opus.coupled,
            &opus.mapping[..opus.channels],
        )?;
        Ok(Self {
            blocks: VecDeque::with_capacity(WINDOW_BLOCKS),
            next_emit_base: None,
            codec,
            key: key.map(|(k, id)| (Zeroizing::new(*k), id)),
            pcm_buf: vec![0i16; 5760 * opus.channels],
            channels: opus.channels,
            started: false,
            consecutive_decrypt_failures: 0,
            decrypt_failure_warned: false,
            holdoff_expanded: false,
            clean_blocks_since_loss: 0,
            base_holdoff_duration: BASE_HOLDOFF_DURATION,
            max_holdoff_duration: MAX_HOLDOFF_DURATION,
        })
    }

    /// Configures dynamic FEC holdoff bounds (e.g., tighter ~30 ms max on LAN vs ~60 ms on WAN/P2P).
    pub fn set_holdoff_limits(&mut self, base: Duration, max: Duration) {
        self.base_holdoff_duration = base;
        self.max_holdoff_duration = max.max(base);
    }

    /// Returns the currently active FEC holdoff duration.
    #[inline]
    pub fn holdoff_duration(&self) -> Duration {
        if self.holdoff_expanded {
            self.max_holdoff_duration
        } else {
            self.base_holdoff_duration
        }
    }

    pub fn push(&mut self, packet: &[u8], on_pcm: impl FnMut(&[i16])) {
        self.push_at(packet, Instant::now(), on_pcm);
    }

    fn push_at(&mut self, packet: &[u8], now: Instant, mut on_pcm: impl FnMut(&[i16])) {
        let Some(shard) = Shard::parse(packet) else {
            return;
        };
        let anchor = match self.next_emit_base {
            Some(base) => base,
            None => {
                self.next_emit_base = Some(shard.base);
                shard.base
            }
        };
        let dist = shard.base.wrapping_sub(anchor);
        if dist >= (1 << 15) {
            // Belongs to an already-emitted block.
            return;
        }
        let block_offset = usize::from(dist / SOURCE as u16);
        if block_offset >= WINDOW_BLOCKS {
            // Multi-block jump beyond sliding window: flush buffered blocks and emit bounded PLC.
            let mut gap_plc_budget = MAX_GAP_PLC_FRAMES;
            while let Some(mut head) = self.blocks.pop_front() {
                let expected = self.next_emit_base.unwrap_or(head.base);
                let pre_gap = usize::from(head.base.wrapping_sub(expected));
                if pre_gap > 0 && gap_plc_budget > 0 {
                    let count = pre_gap.min(gap_plc_budget);
                    self.emit_plc_frames(count, &mut on_pcm);
                    gap_plc_budget = gap_plc_budget.saturating_sub(count);
                }
                head.recover();
                let next_base = head.base.wrapping_add(SOURCE as u16);
                let next_first = self
                    .blocks
                    .front_mut()
                    .filter(|b| b.base == next_base)
                    .and_then(|b| {
                        b.recover();
                        b.slots[0].clone()
                    });
                self.emit_block(&mut head, true, next_first.as_deref(), &mut on_pcm);
                self.next_emit_base = Some(next_base);
            }
            let expected = self.next_emit_base.unwrap_or(shard.base);
            let remaining_gap = usize::from(shard.base.wrapping_sub(expected));
            if remaining_gap > 0 && gap_plc_budget > 0 {
                self.emit_plc_frames(remaining_gap.min(gap_plc_budget), &mut on_pcm);
            }
            self.next_emit_base = Some(shard.base);
        }

        let anchor = self.next_emit_base.unwrap();
        let insert_idx = self
            .blocks
            .iter()
            .position(|b| b.base.wrapping_sub(anchor) >= shard.base.wrapping_sub(anchor));
        let block = match insert_idx {
            Some(idx) if self.blocks[idx].base == shard.base => &mut self.blocks[idx],
            Some(idx) => {
                self.blocks.insert(idx, Block::new(shard.base, now));
                &mut self.blocks[idx]
            }
            None => {
                self.blocks.push_back(Block::new(shard.base, now));
                self.blocks.back_mut().unwrap()
            }
        };
        if block.slots[shard.index].is_none() {
            block.slots[shard.index] = Some(shard.bytes.to_owned());
        }
        block.recover();

        self.drain_window(now, &mut on_pcm);
    }

    fn drain_window(&mut self, now: Instant, on_pcm: &mut impl FnMut(&[i16])) {
        loop {
            let Some(anchor) = self.next_emit_base else {
                break;
            };
            let Some(newest_base) = self.blocks.back().map(|b| b.base) else {
                break;
            };
            let head_base = self.blocks[0].base;
            let blocks_ahead = usize::from(newest_base.wrapping_sub(anchor) / SOURCE as u16);
            let head_age = now.saturating_duration_since(self.blocks[0].first_seen);
            let holdoff_blocks = if self.holdoff_expanded {
                MAX_HOLDOFF_BLOCKS
            } else {
                BASE_HOLDOFF_BLOCKS
            };
            let holdoff_duration = self.holdoff_duration();
            let holdoff_expired = blocks_ahead >= holdoff_blocks || head_age >= holdoff_duration;

            if head_base != anchor {
                if !holdoff_expired {
                    break;
                }
                self.note_audio_loss();
                let gap_frames = usize::from(head_base.wrapping_sub(anchor));
                self.emit_plc_frames(gap_frames.min(MAX_GAP_PLC_FRAMES), on_pcm);
                self.next_emit_base = Some(head_base);
                continue;
            }

            // Head block matches expected anchor: emit contiguous ready source shards first.
            let mut head = self.blocks.pop_front().unwrap();
            head.recover();
            self.emit_block(&mut head, false, None, on_pcm);

            if head.next >= SOURCE {
                self.note_clean_block();
                self.next_emit_base = Some(anchor.wrapping_add(SOURCE as u16));
                continue;
            }

            if holdoff_expired {
                self.note_audio_loss();
                let next_base = anchor.wrapping_add(SOURCE as u16);
                let next_first = self
                    .blocks
                    .front_mut()
                    .filter(|b| b.base == next_base)
                    .and_then(|b| {
                        b.recover();
                        b.slots[0].clone()
                    });
                self.emit_block(&mut head, true, next_first.as_deref(), on_pcm);
                self.next_emit_base = Some(next_base);
                continue;
            }

            // Still within holdoff window; keep head block buffered for late shards/parity.
            self.blocks.push_front(head);
            break;
        }
    }

    fn note_audio_loss(&mut self) {
        self.holdoff_expanded = true;
        self.clean_blocks_since_loss = 0;
    }

    fn note_clean_block(&mut self) {
        if !self.holdoff_expanded {
            return;
        }
        self.clean_blocks_since_loss = self.clean_blocks_since_loss.saturating_add(1);
        if self.clean_blocks_since_loss >= HOLDOFF_RECOVERY_CLEAN_BLOCKS {
            self.holdoff_expanded = false;
            self.clean_blocks_since_loss = 0;
        }
    }

    fn decrypt_shard<'a>(
        &mut self,
        packet: Option<&'a [u8]>,
        seq: u16,
        clear_buffer: &'a mut [u8; MAX_PACKET],
    ) -> &'a [u8] {
        match (packet, &self.key) {
            (Some(encrypted), Some((key, id))) => {
                let mut iv = [0u8; 16];
                audio_sender::pl_audio_iv(&mut iv, *id, seq);
                let mut try_len = encrypted.len();
                let mut decrypted = unsafe {
                    media_crypto::pl_opus_crypt(
                        key.as_ptr(),
                        key.len(),
                        iv.as_ptr(),
                        false,
                        encrypted.as_ptr(),
                        try_len,
                        clear_buffer.as_mut_ptr(),
                        clear_buffer.len(),
                    )
                };
                // RS(6,4) FEC recovery pads shorter shards with 0x00 to the block's max_len;
                // strip trailing 16-byte all-zero padding blocks and retry AES-CBC PKCS7.
                while decrypted <= 0
                    && try_len > 16
                    && try_len % 16 == 0
                    && encrypted[try_len - 16..try_len].iter().all(|&b| b == 0)
                {
                    try_len -= 16;
                    decrypted = unsafe {
                        media_crypto::pl_opus_crypt(
                            key.as_ptr(),
                            key.len(),
                            iv.as_ptr(),
                            false,
                            encrypted.as_ptr(),
                            try_len,
                            clear_buffer.as_mut_ptr(),
                            clear_buffer.len(),
                        )
                    };
                }
                if decrypted > 0 {
                    self.consecutive_decrypt_failures = 0;
                    let clear_len = (decrypted as usize).min(clear_buffer.len());
                    &clear_buffer[..clear_len]
                } else {
                    self.consecutive_decrypt_failures =
                        self.consecutive_decrypt_failures.saturating_add(1);
                    if self.consecutive_decrypt_failures >= DECRYPT_FAILURE_WARN_THRESHOLD
                        && !self.decrypt_failure_warned
                    {
                        self.decrypt_failure_warned = true;
                        eprintln!(
                            "PiuLink audio receiver: {} consecutive packet decrypt failures (possible audio key mismatch)",
                            self.consecutive_decrypt_failures
                        );
                    }
                    &[]
                }
            }
            (Some(clear), None) => clear,
            _ => &[],
        }
    }

    fn emit_plc_frames(&mut self, count: usize, on_pcm: &mut impl FnMut(&[i16])) {
        if !self.started {
            return;
        }
        for _ in 0..count {
            if let Ok(frames) = self.codec.decode_with_fec(&[], &mut self.pcm_buf, false) {
                if frames > 0 {
                    on_pcm(&self.pcm_buf[..frames * self.channels]);
                }
            }
        }
    }

    fn emit_block(
        &mut self,
        block: &mut Block,
        allow_plc: bool,
        next_block_first: Option<&[u8]>,
        on_pcm: &mut impl FnMut(&[i16]),
    ) {
        while block.next < SOURCE {
            let index = block.next;
            let packet = block.slots[index].as_deref();
            if packet.is_none() && !allow_plc {
                break;
            }
            block.next += 1;
            let seq = block.base.wrapping_add(index as u16);
            let mut clear_buffer = [0u8; MAX_PACKET];
            let clear = self.decrypt_shard(packet, seq, &mut clear_buffer);
            if clear.is_empty() && !self.started {
                continue;
            }

            let decoded = if clear.is_empty() {
                // Single-frame loss: try Opus in-band FEC using the buffered next packet if available.
                let next_packet = if index + 1 < SOURCE {
                    block.slots[index + 1].as_deref()
                } else {
                    next_block_first
                };
                let mut next_clear_buf = [0u8; MAX_PACKET];
                let next_clear =
                    self.decrypt_shard(next_packet, seq.wrapping_add(1), &mut next_clear_buf);
                if !next_clear.is_empty() {
                    self.codec
                        .decode_with_fec(next_clear, &mut self.pcm_buf, true)
                        .or_else(|_| self.codec.decode_with_fec(&[], &mut self.pcm_buf, false))
                } else {
                    self.codec.decode_with_fec(&[], &mut self.pcm_buf, false)
                }
            } else {
                self.codec.decode_with_fec(clear, &mut self.pcm_buf, false)
            };

            let Ok(frames) = decoded else {
                continue;
            };
            self.started |= !clear.is_empty();
            if frames > 0 {
                on_pcm(&self.pcm_buf[..frames * self.channels]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6716_appendix_b_51_multistream_packet_decodes_cleanly() {
        // Real RFC 6716 5.1 layout (4 streams: 2 coupled + 2 mono, 5 ms CELT frames):
        // Streams 0..3 are self-delimiting code-0 packets ([TOC, frame_len, payload...]);
        // Stream 3 is a standard code-0 packet ([TOC, payload...]).
        // CELT 5 ms FB stereo TOC = 0xEC (config=29, s=1, c=0), mono = 0xE8 (config=29, s=0, c=0).
        // 2-byte silence/DTX CELT frames ([0xFF, 0xFE]) are valid Opus packets.
        let mut pkt = Vec::new();
        // Stream 0 (coupled stereo FL/FR): self-delimiting code-0, 2-byte frame
        pkt.extend_from_slice(&[0xEC, 2, 0xFF, 0xFE]);
        // Stream 1 (coupled stereo BL/BR): self-delimiting code-0, 2-byte frame
        pkt.extend_from_slice(&[0xEC, 2, 0xFF, 0xFE]);
        // Stream 2 (mono FC): self-delimiting code-0, 2-byte frame
        pkt.extend_from_slice(&[0xE8, 2, 0xFF, 0xFE]);
        // Stream 3 (mono LFE): final standard code-0 packet, 2-byte frame
        pkt.extend_from_slice(&[0xE8, 0xFF, 0xFE]);

        let mapping = [0, 1, 4, 5, 2, 3];
        let mut decoder =
            Rfc6716MultistreamDecoder::new(48_000, 6, 4, 2, &mapping).expect("init 5.1");
        let mut pcm = vec![0i16; 5760 * 6];
        let frames = decoder.decode(&pkt, &mut pcm).expect("decode 5.1 RFC 6716");
        assert_eq!(frames, 240); // 5 ms at 48 kHz
    }

    #[test]
    fn rfc6716_self_delimiting_codes_1_2_3_strip_delimiter_lengths() {
        let mut out = Vec::new();
        // Code 1 (2 equal CBR frames of length 3)
        let c1 = [0xED, 3, 1, 2, 3, 4, 5, 6, 0xAA];
        assert_eq!(parse_self_delimiting_subpacket(&c1, &mut out), Some(8));
        assert_eq!(out, &[0xED, 1, 2, 3, 4, 5, 6]);

        // Code 2 (2 VBR frames of length 2 and 3)
        let c2 = [0xEE, 2, 3, 10, 11, 20, 21, 22, 0xBB];
        assert_eq!(parse_self_delimiting_subpacket(&c2, &mut out), Some(8));
        assert_eq!(out, &[0xEE, 2, 10, 11, 20, 21, 22]);

        // Code 3 VBR with 2 frames (lengths 2 and 1) and padding=2
        let c3 = [0xEF, 0xC2, 2, 2, 1, 7, 8, 9, 0, 0, 0xCC];
        assert_eq!(parse_self_delimiting_subpacket(&c3, &mut out), Some(10));
        assert_eq!(out, &[0xEF, 0xC2, 2, 2, 7, 8, 9, 0, 0]);
    }

    fn make_data_packet(seq: u16, payload: &[u8]) -> Vec<u8> {
        let mut hdr = [0u8; 12];
        let mut s = seq;
        let mut pts = u32::from(seq) * 5;
        audio_sender::pl_audio_data(&mut hdr, &mut s, &mut pts, 5);
        let mut pkt = Vec::with_capacity(12 + payload.len());
        pkt.extend_from_slice(&hdr);
        pkt.extend_from_slice(payload);
        pkt
    }

    fn make_parity_packets(base: u16, payloads: &[&[u8]; SOURCE]) -> [Vec<u8>; REPAIRS] {
        let max_len = payloads.iter().map(|p| p.len()).max().unwrap_or(0);
        let mut shards: [Vec<u8>; SOURCE + REPAIRS] = array::from_fn(|i| {
            let mut v = if i < SOURCE {
                payloads[i].to_vec()
            } else {
                Vec::new()
            };
            v.resize(max_len, 0);
            v
        });
        let ptrs = shards.each_mut().map(Vec::as_mut_ptr);
        assert_eq!(unsafe { recovery::pl_audio_encode(ptrs.as_ptr(), max_len as u32) }, 0);
        array::from_fn(|j| {
            let mut hdr = [0u8; 24];
            let last = base.wrapping_add(3);
            audio_sender::pl_audio_parity(&mut hdr, last, u32::from(last) * 5, 5, j as u8);
            let mut pkt = Vec::with_capacity(24 + max_len);
            pkt.extend_from_slice(&hdr);
            pkt.extend_from_slice(&shards[SOURCE + j]);
            pkt
        })
    }

    fn test_stereo_opus() -> NegotiatedOpus {
        NegotiatedOpus {
            sample_rate: 48_000,
            channels: 2,
            streams: 1,
            coupled: 1,
            mapping: [0, 1, 0, 0, 0, 0, 0, 0],
            samples_per_frame: 240,
        }
    }

    #[test]
    fn sliding_window_recovers_cross_block_reordered_fec() {
        let mut rx = AudioReceiver::open(&test_stereo_opus(), None).expect("open stereo");
        let t0 = Instant::now();
        let valid_opus = [0xECu8, 0xFF, 0xFE];
        let b0_payloads: [&[u8]; SOURCE] = [&valid_opus, &valid_opus, &valid_opus, &valid_opus];
        let b0_parity = make_parity_packets(0, &b0_payloads);

        let mut emitted_frames = 0usize;
        // Receive block 0 shards 0, 1, 2 (shard 3 is missing/delayed).
        for seq in 0..3u16 {
            let pkt = make_data_packet(seq, &valid_opus);
            rx.push_at(&pkt, t0, |pcm| emitted_frames += pcm.len() / 2);
        }
        assert_eq!(emitted_frames, 3 * 240);

        // Block 4 shard 0 arrives BEFORE block 0's parity (cross-block UDP reorder).
        let b4_s0 = make_data_packet(4, &valid_opus);
        rx.push_at(&b4_s0, t0 + Duration::from_millis(2), |pcm| {
            emitted_frames += pcm.len() / 2
        });
        // Holdoff must NOT have flushed block 0 yet.
        assert_eq!(emitted_frames, 3 * 240);
        assert_eq!(rx.blocks.len(), 2);

        // Late parity 0 for block 0 arrives -> RS(6,4) recovers shard 3 and drains shard 3 + shard 4!
        rx.push_at(&b0_parity[0], t0 + Duration::from_millis(3), |pcm| {
            emitted_frames += pcm.len() / 2
        });
        assert_eq!(emitted_frames, 5 * 240);
        assert_eq!(rx.next_emit_base, Some(4));
        assert_eq!(rx.blocks.len(), 1);
        assert_eq!(rx.blocks[0].base, 4);
        assert_eq!(rx.blocks[0].next, 1);
    }

    #[test]
    fn variable_shard_length_rs64_recovery_pads_to_max() {
        let p0: &[u8] = &[0xEC, 0x11, 0x22];
        let p1: &[u8] = &[0xEC, 0x33, 0x44, 0x55, 0x66];
        let p2: &[u8] = &[0xEC, 0x77];
        let p3: &[u8] = &[0xEC, 0x88, 0x99, 0xAA];
        let parity = make_parity_packets(0, &[p0, p1, p2, p3]);

        let mut block = Block::new(0, Instant::now());
        block.slots[0] = Some(p0.to_vec());
        // Drop shard 1 (longest) and shard 2 (shortest); provide both parity shards.
        block.slots[3] = Some(p3.to_vec());
        block.slots[4] = Some(parity[0][24..].to_vec());
        block.slots[5] = Some(parity[1][24..].to_vec());

        block.recover();
        let rec1 = block.slots[1].as_deref().expect("shard 1 recovered");
        let rec2 = block.slots[2].as_deref().expect("shard 2 recovered");
        assert_eq!(rec1, p1);
        assert_eq!(&rec2[..p2.len()], p2);
        assert!(rec2[p2.len()..].iter().all(|&b| b == 0));
    }

    #[test]
    fn multi_block_gap_emits_bounded_plc_and_resumes() {
        let mut rx = AudioReceiver::open(&test_stereo_opus(), None).expect("open stereo");
        let t0 = Instant::now();
        let valid_opus = [0xECu8, 0xFF, 0xFE];

        let mut chunks = 0usize;
        for seq in 0..4u16 {
            let pkt = make_data_packet(seq, &valid_opus);
            rx.push_at(&pkt, t0, |_| chunks += 1);
        }
        assert_eq!(chunks, 4);

        // Jump ahead by 9 blocks (36 frames missing: seqs 4..39 -> seq 40 arrives).
        let mut gap_chunks = 0usize;
        let jump_pkt = make_data_packet(40, &valid_opus);
        rx.push_at(&jump_pkt, t0 + Duration::from_millis(200), |_| {
            gap_chunks += 1;
        });
        // Bounded PLC (<= MAX_GAP_PLC_FRAMES = 4) + the 1 decoded frame at seq 40 = 5 chunks.
        assert_eq!(gap_chunks, MAX_GAP_PLC_FRAMES + 1);
        assert_eq!(rx.next_emit_base, Some(40));
    }

    #[test]
    fn holdoff_expiry_flushes_incomplete_head_with_single_frame_loss() {
        let mut rx = AudioReceiver::open(&test_stereo_opus(), None).expect("open stereo");
        let t0 = Instant::now();
        let valid_opus = [0xECu8, 0xFF, 0xFE];

        let mut chunks = 0usize;
        // Receive seq 0 and seq 2 (seq 1 is lost, seq 2 is already buffered for in-band FEC / PLC).
        rx.push_at(&make_data_packet(0, &valid_opus), t0, |_| chunks += 1);
        rx.push_at(&make_data_packet(2, &valid_opus), t0, |_| chunks += 1);
        assert_eq!(chunks, 1); // Only seq 0 emitted; waiting for seq 1.

        // At 15ms (within a single 4x5ms block span), holdoff must NOT expire yet so RS(6,4) can arrive.
        rx.push_at(
            &make_data_packet(4, &valid_opus),
            t0 + Duration::from_millis(15),
            |_| chunks += 1,
        );
        assert_eq!(chunks, 1);

        // After holdoff expires (65ms > 60ms), a new packet forces flush of block 0.
        rx.push_at(
            &make_data_packet(5, &valid_opus),
            t0 + Duration::from_millis(65),
            |_| chunks += 1,
        );
        // Emitted: seq 0 (before) + seq 1 (FEC/PLC) + seq 2 (real) + seq 3 (FEC/PLC) + seq 4 (real) + seq 5 (real) = 6.
        assert_eq!(chunks, 6);
    }

    #[test]
    fn decrypt_failure_counter_warns_once_and_resets_on_valid_packet() {
        let wrong_key = [0x22u8; 16];
        let key_id = 0x1234_5678u32;
        let mut rx =
            AudioReceiver::open(&test_stereo_opus(), Some((&wrong_key, key_id))).expect("open");
        let valid_opus = [0xECu8, 0xFF, 0xFE];

        let encrypt_with = |key: &[u8; 16], seq: u16| -> Vec<u8> {
            let mut iv = [0u8; 16];
            audio_sender::pl_audio_iv(&mut iv, key_id, seq);
            let mut out = [0u8; 64];
            let n = unsafe {
                media_crypto::pl_opus_crypt(
                    key.as_ptr(),
                    key.len(),
                    iv.as_ptr(),
                    true,
                    valid_opus.as_ptr(),
                    valid_opus.len(),
                    out.as_mut_ptr(),
                    out.len(),
                )
            };
            assert!(n > 0);
            out[..n as usize].to_vec()
        };

        let mut clear_buf = [0u8; MAX_PACKET];
        let bad_ct = [0xAAu8; 15];
        for seq in 0..DECRYPT_FAILURE_WARN_THRESHOLD {
            assert!(rx
                .decrypt_shard(Some(&bad_ct), seq as u16, &mut clear_buf)
                .is_empty());
        }
        assert_eq!(
            rx.consecutive_decrypt_failures,
            DECRYPT_FAILURE_WARN_THRESHOLD
        );
        assert!(rx.decrypt_failure_warned);

        // A valid packet with the matching key resets the consecutive failure counter.
        let ct_ok = encrypt_with(&wrong_key, 100);
        let clear = rx.decrypt_shard(Some(&ct_ok), 100, &mut clear_buf);
        assert_eq!(clear, &valid_opus);
        assert_eq!(rx.consecutive_decrypt_failures, 0);
    }
}

struct Shard<'a> {
    base: u16,
    index: usize,
    bytes: &'a [u8],
}

impl<'a> Shard<'a> {
    fn parse(packet: &'a [u8]) -> Option<Self> {
        if packet.len() <= 12 || packet.len() > MAX_PACKET || packet[0] != 0x80 {
            return None;
        }
        match packet[1] & 0x7f {
            97 => {
                let seq = u16::from_be_bytes(packet[2..4].try_into().ok()?);
                Some(Self {
                    base: seq & !3,
                    index: usize::from(seq % 4),
                    bytes: &packet[12..],
                })
            }
            127 if packet.len() > 24 && packet[12] < 2 && packet[13] == 97 => {
                let base = u16::from_be_bytes(packet[14..16].try_into().ok()?);
                (base % 4 == 0).then_some(Self {
                    base,
                    index: SOURCE + usize::from(packet[12]),
                    bytes: &packet[24..],
                })
            }
            _ => None,
        }
    }
}

struct Block {
    base: u16,
    next: usize,
    slots: [Option<Vec<u8>>; SOURCE + REPAIRS],
    first_seen: Instant,
}

impl Block {
    fn new(base: u16, first_seen: Instant) -> Self {
        Self {
            base,
            next: 0,
            slots: array::from_fn(|_| None),
            first_seen,
        }
    }

    fn recover(&mut self) {
        if self.next >= SOURCE
            || self.slots[..SOURCE].iter().all(Option::is_some)
            || self.slots.iter().flatten().count() < SOURCE
        {
            return;
        }
        let Some(size) = self.slots.iter().flatten().map(Vec::len).max() else {
            return;
        };
        if size == 0 || size > MAX_PACKET {
            return;
        }
        let marks = self.slots.each_ref().map(|s| u8::from(s.is_none()));
        let mut storage = self.slots.each_ref().map(|s| {
            let mut buf = s.clone().unwrap_or_default();
            buf.resize(size, 0);
            buf
        });
        let ptrs = storage.each_mut().map(Vec::as_mut_ptr);
        if unsafe { recovery::pl_audio_recover(ptrs.as_ptr(), marks.as_ptr(), size as u32) } < 0 {
            return;
        }
        for (slot, recovered) in self.slots[..SOURCE].iter_mut().zip(storage) {
            if slot.is_none() {
                *slot = Some(recovered);
            }
        }
    }
}
