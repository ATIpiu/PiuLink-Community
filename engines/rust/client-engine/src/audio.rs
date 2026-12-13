use std::{array, io};

use opus_decoder::OpusDecoder;
use piulink_wire::{audio_sender, media_crypto, recovery};
use zeroize::Zeroizing;

use crate::rtsp::NegotiatedOpus;

const MAX_PACKET: usize = 2048;
const SOURCE: usize = 4;
const REPAIRS: usize = 2;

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

    fn decode(&mut self, packet: &[u8], pcm_out: &mut [i16]) -> Result<usize, ()> {
        let streams = self.decoders.len();
        let fast_passthrough = streams == 1
            && ((self.channels == 2 && self.coupled == 1 && self.mapping == [0, 1])
                || (self.channels == 1 && self.coupled == 0 && self.mapping == [0]));
        if fast_passthrough {
            return self.decoders[0]
                .decode(packet, pcm_out, false)
                .map_err(|_| ());
        }

        let mut offset = 0usize;
        let mut frame_size = None;
        let mut stream_slices: Vec<(usize, usize)> = Vec::with_capacity(streams);

        if packet.is_empty() {
            for _ in 0..streams {
                stream_slices.push((0, 0));
            }
        } else {
            for _ in 0..streams - 1 {
                let start = offset;
                let consumed =
                    parse_self_delimiting_subpacket(&packet[offset..], &mut self.sub_buf)
                        .ok_or(())?;
                offset += consumed;
                stream_slices.push((start, consumed));
            }
            if offset >= packet.len() {
                return Err(());
            }
            stream_slices.push((offset, packet.len() - offset));
        }

        // First validate/decode every elementary stream and scatter mapped channels.
        let mut out_cleared = false;
        for (stream_idx, &(start, len)) in stream_slices.iter().enumerate() {
            let stream_ch = if stream_idx < self.coupled { 2 } else { 1 };
            let sub_packet: &[u8] = if packet.is_empty() {
                &[]
            } else if stream_idx + 1 < streams {
                parse_self_delimiting_subpacket(&packet[start..start + len], &mut self.sub_buf)
                    .ok_or(())?;
                &self.sub_buf
            } else {
                &packet[start..start + len]
            };
            let decoded = self.decoders[stream_idx]
                .decode(sub_packet, &mut self.scratch, false)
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
    pending: Option<Block>,
    codec: Rfc6716MultistreamDecoder,
    key: Option<(Zeroizing<[u8; 16]>, u32)>,
    pcm_buf: Vec<i16>,
    channels: usize,
    started: bool,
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
            pending: None,
            codec,
            key: key.map(|(k, id)| (Zeroizing::new(*k), id)),
            pcm_buf: vec![0i16; 5760 * opus.channels],
            channels: opus.channels,
            started: false,
        })
    }

    pub fn push(&mut self, packet: &[u8], mut on_pcm: impl FnMut(&[i16])) {
        let Some(shard) = Shard::parse(packet) else {
            return;
        };
        if let Some(frame) = &self.pending {
            let distance = shard.base.wrapping_sub(frame.base);
            if distance >= (1 << 15) {
                return;
            }
            if distance != 0 {
                let mut old = self.pending.take().unwrap();
                old.recover();
                self.emit(&mut old, true, &mut on_pcm);
            }
        }
        let frame = self.pending.get_or_insert_with(|| Block::new(shard.base));
        if frame.slots[shard.index].is_none() {
            frame.slots[shard.index] = Some(shard.bytes.to_owned());
        }
        let mut current = self.pending.take().unwrap();
        current.recover();
        self.emit(&mut current, false, &mut on_pcm);
        self.pending = Some(current);
    }

    fn emit(&mut self, block: &mut Block, allow_plc: bool, on_pcm: &mut impl FnMut(&[i16])) {
        while block.next < SOURCE {
            let index = block.next;
            let packet = block.slots[index].as_deref();
            if packet.is_none() && !allow_plc {
                break;
            }
            block.next += 1;
            let seq = block.base.wrapping_add(index as u16);
            let mut clear_buffer = [0u8; MAX_PACKET];
            let clear = match (packet, &self.key) {
                (Some(encrypted), Some((key, id))) => {
                    let mut iv = [0u8; 16];
                    audio_sender::pl_audio_iv(&mut iv, *id, seq);
                    let decrypted = unsafe {
                        media_crypto::pl_opus_crypt(
                            key.as_ptr(),
                            key.len(),
                            iv.as_ptr(),
                            false,
                            encrypted.as_ptr(),
                            encrypted.len(),
                            clear_buffer.as_mut_ptr(),
                            clear_buffer.len(),
                        )
                    };
                    if decrypted > 0 {
                        &clear_buffer[..decrypted as usize]
                    } else {
                        &[]
                    }
                }
                (Some(clear), None) => clear,
                _ => &[],
            };
            if clear.is_empty() && !self.started {
                continue;
            }
            let Ok(frames) = self.codec.decode(clear, &mut self.pcm_buf) else {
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
}

impl Block {
    fn new(base: u16) -> Self {
        Self {
            base,
            next: 0,
            slots: array::from_fn(|_| None),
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
