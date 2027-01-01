use crate::{audio_sender, media_crypto, recovery};
use opus_decoder::OpusDecoder;
use std::{
    array,
    collections::VecDeque,
    io, ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    core::GUID,
    Win32::{
        Foundation::{E_FAIL, E_POINTER, RPC_E_CHANGED_MODE},
        Media::Audio::*,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
    },
};
use zeroize::Zeroizing;

const RATE: u32 = 48000;
const FRAMES_PER_MS: usize = (RATE / 1000) as usize;
const MAX_PACKET: usize = 2048;
const SOURCE: usize = 4;
const REPAIRS: usize = 2;
const WINDOW_BLOCKS: usize = 4;
const HOLDOFF_BLOCKS: usize = 2;
const HOLDOFF_DURATION: Duration = Duration::from_millis(30);
const MAX_GAP_PLC_FRAMES: usize = 4;

const TARGET_PREFILL_MS: usize = 30;
const RING_CAPACITY_MS: usize = 120;
const MICRO_FADE_FRAMES: usize = 16;
const TARGET_PREFILL_FRAMES: usize = TARGET_PREFILL_MS * FRAMES_PER_MS;
const RING_CAPACITY_FRAMES: usize = RING_CAPACITY_MS * FRAMES_PER_MS;
const DRIFT_DEADBAND_FRAMES: f64 = 2.5 * FRAMES_PER_MS as f64;
const DRIFT_HIGH_FULL_SCALE_FRAMES: f64 = 40.0 * FRAMES_PER_MS as f64;
const DRIFT_LOW_FULL_SCALE_FRAMES: f64 = 16.0 * FRAMES_PER_MS as f64;
const MAX_DRIFT_RATIO: f64 = 0.008;
const RATE_SMOOTH_ALPHA: f64 = 0.08;

const WASAPI_BUFFER_100NS: i64 = 800_000; // 80 ms shared buffer
const WASAPI_TARGET_PADDING_FRAMES: u32 = (15 * FRAMES_PER_MS) as u32;
const RENDER_POLL_INTERVAL: Duration = Duration::from_millis(4);
const WASAPI_WRITE_FAILURE_BACKOFFS: [Duration; 5] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
];
const AUDIO_REOPEN_BACKOFFS: [Duration; 6] = [
    Duration::from_millis(150),
    Duration::from_millis(300),
    Duration::from_millis(600),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
];
const AUDIO_DROP_JOIN_TIMEOUT: Duration = Duration::from_millis(800);
const AUDIO_OPEN_NOTICE_COOLDOWN: Duration = Duration::from_secs(10);
const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const DEFAULT_DEVICE_CHECK_INTERVAL: Duration = Duration::from_millis(500);

static PENDING_AUDIO_NOTICES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

fn push_audio_notice(message: impl Into<String>) {
    let mut queue = PENDING_AUDIO_NOTICES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if queue.len() >= 8 {
        queue.pop_front();
    }
    queue.push_back(message.into());
}

pub(crate) fn take_pending_notices() -> Vec<String> {
    let mut queue = PENDING_AUDIO_NOTICES
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    queue.drain(..).collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DecodedAudio {
    Empty,
    Frames(usize),
}

fn format_panic_payload(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_string()
    }
}

/// RFC 6716 Appendix B compliant multistream Opus decoder built atop elementary
/// `OpusDecoder` instances. (`opus-decoder 0.1.1`'s `OpusMultistreamDecoder`
/// expects a non-standard outer length prefix before each sub-packet TOC byte,
/// which rejects real `libopus` 5.1/7.1 multistream packets.)
struct Rfc6716MultistreamDecoder {
    decoders: Vec<OpusDecoder>,
    coupled: usize,
    channels: usize,
    mapping: Vec<u8>,
    scratch: Vec<f32>,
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
            scratch: vec![0.0; 5760 * 2],
            sub_buf: Vec::with_capacity(MAX_PACKET),
        })
    }

    #[cfg(test)]
    fn decode_float(&mut self, packet: &[u8], pcm_out: &mut [f32]) -> Result<usize, ()> {
        self.decode_float_with_fec(packet, pcm_out, false)
            .map(|decoded| match decoded {
                DecodedAudio::Empty => 0,
                DecodedAudio::Frames(frames) => frames,
            })
    }

    fn decode_float_with_fec(
        &mut self,
        packet: &[u8],
        pcm_out: &mut [f32],
        fec: bool,
    ) -> Result<DecodedAudio, ()> {
        let streams = self.decoders.len();
        if streams == 0 {
            return Ok(DecodedAudio::Empty);
        }
        let fast_passthrough = streams == 1
            && ((self.channels == 2 && self.coupled == 1 && self.mapping == [0, 1])
                || (self.channels == 1 && self.coupled == 0 && self.mapping == [0]));
        if fast_passthrough {
            let decoded = self.decoders[0]
                .decode_float(packet, pcm_out, fec)
                .map_err(|_| ())?;
            return Ok(if decoded == 0 {
                DecodedAudio::Empty
            } else {
                DecodedAudio::Frames(decoded)
            });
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
                .decode_float(sub_packet, &mut self.scratch, fec)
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
                    pcm_out[..decoded * self.channels].fill(0.0);
                    out_cleared = true;
                }
            }
            let frames = decoded;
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
        match frame_size {
            Some(0) | None => Ok(DecodedAudio::Empty),
            Some(frames) => Ok(DecodedAudio::Frames(frames)),
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PullResult {
    Audio,
    Silent,
}

/// Decoupled PCM jitter ring buffer with prefill gating and gentle adaptive
/// linear resampling to absorb virtual-driver vs. hardware DAC clock drift.
struct JitterRingBuffer {
    channels: usize,
    capacity_frames: usize,
    target_prefill_frames: usize,
    buf: Vec<f32>,
    read_pos: usize,
    len_frames: usize,
    primed: bool,
    fade_in_pos: usize,
    last_out: Vec<f32>,
    frac: f64,
    rate: f64,
}

impl JitterRingBuffer {
    fn new(channels: usize, capacity_frames: usize, target_prefill_frames: usize) -> Self {
        let channels = channels.max(1);
        let capacity_frames = capacity_frames.max(1);
        let target_prefill_frames = target_prefill_frames.min(capacity_frames);
        Self {
            channels,
            capacity_frames,
            target_prefill_frames,
            buf: vec![0.0; capacity_frames * channels],
            read_pos: 0,
            len_frames: 0,
            primed: false,
            fade_in_pos: MICRO_FADE_FRAMES,
            last_out: vec![0.0; channels],
            frac: 0.0,
            rate: 1.0,
        }
    }

    fn clear(&mut self) {
        self.read_pos = 0;
        self.len_frames = 0;
        self.primed = false;
        self.fade_in_pos = MICRO_FADE_FRAMES;
        self.last_out.fill(0.0);
        self.frac = 0.0;
        self.rate = 1.0;
    }

    #[cfg(test)]
    fn available_frames(&self) -> usize {
        self.len_frames
    }

    #[cfg(test)]
    fn is_primed(&self) -> bool {
        self.primed
    }

    #[cfg(test)]
    fn current_rate(&self) -> f64 {
        self.rate
    }

    fn push_interleaved(&mut self, pcm: &[f32]) {
        let ch = self.channels;
        let frames = pcm.len() / ch;
        if frames == 0 {
            return;
        }
        if frames >= self.capacity_frames {
            let skip = (frames - self.capacity_frames) * ch;
            self.buf.copy_from_slice(&pcm[skip..skip + self.capacity_frames * ch]);
            self.read_pos = 0;
            self.len_frames = self.capacity_frames;
            self.frac = 0.0;
        } else {
            if self.len_frames + frames > self.capacity_frames {
                let overflow = self.len_frames + frames - self.capacity_frames;
                self.read_pos = (self.read_pos + overflow) % self.capacity_frames;
                self.len_frames -= overflow;
            }
            let write_pos = (self.read_pos + self.len_frames) % self.capacity_frames;
            let first = frames.min(self.capacity_frames - write_pos);
            self.buf[write_pos * ch..(write_pos + first) * ch]
                .copy_from_slice(&pcm[..first * ch]);
            if first < frames {
                let rem = frames - first;
                self.buf[..rem * ch].copy_from_slice(&pcm[first * ch..frames * ch]);
            }
            self.len_frames += frames;
        }
        if !self.primed && self.len_frames >= self.target_prefill_frames {
            self.primed = true;
            self.fade_in_pos = 0;
        }
    }

    fn update_rate(&mut self) {
        let error = self.len_frames as f64 - self.target_prefill_frames as f64;
        let target_rate = if error.abs() <= DRIFT_DEADBAND_FRAMES {
            1.0
        } else {
            let adjusted = error - error.signum() * DRIFT_DEADBAND_FRAMES;
            let full_scale = if error > 0.0 {
                DRIFT_HIGH_FULL_SCALE_FRAMES
            } else {
                DRIFT_LOW_FULL_SCALE_FRAMES
            };
            let nudge = (adjusted / full_scale).clamp(-1.0, 1.0) * MAX_DRIFT_RATIO;
            1.0 + nudge
        };
        self.rate += (target_rate - self.rate) * RATE_SMOOTH_ALPHA;
    }

    fn pull_resampled(&mut self, out: &mut [f32]) -> PullResult {
        let ch = self.channels;
        let out_frames = out.len() / ch;
        if out_frames == 0 {
            return PullResult::Silent;
        }
        if !self.primed {
            out[..out_frames * ch].fill(0.0);
            return PullResult::Silent;
        }
        self.update_rate();

        let fast_passthrough = (self.rate - 1.0).abs() < 1e-7 && self.frac < 1e-7;
        for i in 0..out_frames {
            if self.len_frames == 0 {
                let rem = out_frames - i;
                let fade = rem.min(MICRO_FADE_FRAMES);
                if fade > 0 {
                    let denom = fade as f32;
                    for f in 0..fade {
                        let gain = 1.0 - (f as f32 + 1.0) / denom;
                        let dst = (i + f) * ch;
                        for c in 0..ch {
                            out[dst + c] = self.last_out[c] * gain;
                        }
                    }
                }
                if i + fade < out_frames {
                    out[(i + fade) * ch..out_frames * ch].fill(0.0);
                }
                self.last_out.fill(0.0);
                self.primed = false;
                self.fade_in_pos = MICRO_FADE_FRAMES;
                self.frac = 0.0;
                self.rate = 1.0;
                return if i == 0 { PullResult::Silent } else { PullResult::Audio };
            }
            let gain = if self.fade_in_pos < MICRO_FADE_FRAMES {
                self.fade_in_pos += 1;
                self.fade_in_pos as f32 / MICRO_FADE_FRAMES as f32
            } else {
                1.0
            };
            if fast_passthrough {
                let src = self.read_pos * ch;
                for c in 0..ch {
                    let s = sanitize_pcm_sample(self.buf[src + c]) * gain;
                    out[i * ch + c] = s;
                    self.last_out[c] = s;
                }
                self.read_pos = (self.read_pos + 1) % self.capacity_frames;
                self.len_frames -= 1;
                continue;
            }
            let idx0 = self.read_pos * ch;
            let idx1 = if self.len_frames > 1 {
                ((self.read_pos + 1) % self.capacity_frames) * ch
            } else {
                idx0
            };
            let t = self.frac as f32;
            let inv_t = 1.0 - t;
            let dst = i * ch;
            for c in 0..ch {
                let s = sanitize_pcm_sample(self.buf[idx0 + c] * inv_t + self.buf[idx1 + c] * t) * gain;
                out[dst + c] = s;
                self.last_out[c] = s;
            }
            self.frac += self.rate;
            let advance = self.frac.floor() as usize;
            if advance > 0 {
                self.frac -= advance as f64;
                let consume = advance.min(self.len_frames);
                self.read_pos = (self.read_pos + consume) % self.capacity_frames;
                self.len_frames -= consume;
            }
        }
        PullResult::Audio
    }
}

#[inline]
fn sanitize_pcm_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

struct AudioDecoder {
    blocks: VecDeque<Block>,
    next_emit_base: Option<u16>,
    codec: Rfc6716MultistreamDecoder,
    key: Option<(Zeroizing<[u8; 16]>, u32)>,
    samples: Vec<f32>,
    channels: usize,
    started: bool,
}

impl AudioDecoder {
    fn open(channels: u8, description: &str, key: Option<(&[u8; 16], u32)>) -> io::Result<Self> {
        let (streams, coupled, mapping) = audio_format(channels, description)?;
        let channels = usize::from(channels);
        let codec =
            Rfc6716MultistreamDecoder::new(RATE, channels, streams, coupled, &mapping)?;
        Ok(Self {
            blocks: VecDeque::with_capacity(WINDOW_BLOCKS),
            next_emit_base: None,
            codec,
            key: key.map(|(k, id)| (Zeroizing::new(*k), id)),
            samples: vec![0.0; 5760 * channels],
            channels,
            started: false,
        })
    }

    fn push_at(&mut self, packet: &[u8], now: Instant, mut on_pcm: impl FnMut(&[f32])) {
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
            return;
        }
        let block_offset = usize::from(dist / SOURCE as u16);
        if block_offset >= WINDOW_BLOCKS {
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

    fn drain_window(&mut self, now: Instant, on_pcm: &mut impl FnMut(&[f32])) {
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
            let holdoff_expired = blocks_ahead >= HOLDOFF_BLOCKS || head_age >= HOLDOFF_DURATION;

            if head_base != anchor {
                if !holdoff_expired {
                    break;
                }
                let gap_frames = usize::from(head_base.wrapping_sub(anchor));
                self.emit_plc_frames(gap_frames.min(MAX_GAP_PLC_FRAMES), on_pcm);
                self.next_emit_base = Some(head_base);
                continue;
            }

            let mut head = self.blocks.pop_front().unwrap();
            head.recover();
            self.emit_block(&mut head, false, None, on_pcm);

            if head.next >= SOURCE {
                self.next_emit_base = Some(anchor.wrapping_add(SOURCE as u16));
                continue;
            }

            if holdoff_expired {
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

            self.blocks.push_front(head);
            break;
        }
    }

    fn decrypt_shard<'a>(
        &self,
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
                    &clear_buffer[..decrypted as usize]
                } else {
                    &[]
                }
            }
            (Some(clear), None) => clear,
            _ => &[],
        }
    }

    fn emit_plc_frames(&mut self, count: usize, on_pcm: &mut impl FnMut(&[f32])) {
        if !self.started {
            return;
        }
        for _ in 0..count {
            if let Ok(DecodedAudio::Frames(frames)) =
                self.codec.decode_float_with_fec(&[], &mut self.samples, false)
            {
                on_pcm(&self.samples[..frames * self.channels]);
            }
        }
    }

    fn emit_block(
        &mut self,
        block: &mut Block,
        allow_plc: bool,
        next_block_first: Option<&[u8]>,
        on_pcm: &mut impl FnMut(&[f32]),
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
                        .decode_float_with_fec(next_clear, &mut self.samples, true)
                        .or_else(|_| {
                            self.codec
                                .decode_float_with_fec(&[], &mut self.samples, false)
                        })
                } else {
                    self.codec
                        .decode_float_with_fec(&[], &mut self.samples, false)
                }
            } else {
                self.codec
                    .decode_float_with_fec(clear, &mut self.samples, false)
            };

            let Ok(decoded_audio) = decoded else {
                continue;
            };
            self.started |= !clear.is_empty();
            if let DecodedAudio::Frames(frames) = decoded_audio {
                on_pcm(&self.samples[..frames * self.channels]);
            }
        }
    }
}

struct StopSignal {
    stopped: Mutex<bool>,
    cv: Condvar,
}

impl StopSignal {
    fn new() -> Self {
        Self {
            stopped: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    fn signal(&self) {
        if let Ok(mut guard) = self.stopped.lock() {
            *guard = true;
            self.cv.notify_all();
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.lock().map_or(true, |g| *g)
    }

    fn wait_timeout(&self, dur: Duration) -> bool {
        let Ok(guard) = self.stopped.lock() else {
            return true;
        };
        if *guard {
            return true;
        }
        let Ok((guard, _)) = self.cv.wait_timeout(guard, dur) else {
            return true;
        };
        *guard
    }
}

pub(crate) struct Audio {
    decoder: AudioDecoder,
    ring: Arc<Mutex<JitterRingBuffer>>,
    muted: Arc<AtomicBool>,
    stop: Arc<StopSignal>,
    render_done: Arc<(Mutex<bool>, Condvar)>,
    watcher_done: Arc<(Mutex<bool>, Condvar)>,
    render_thread: Option<JoinHandle<()>>,
    watcher_thread: Option<JoinHandle<()>>,
}

impl Audio {
    pub(crate) fn open(
        channels: u8,
        description: &str,
        key: Option<(&[u8; 16], u32)>,
    ) -> io::Result<Self> {
        let decoder = AudioDecoder::open(channels, description, key)?;
        let ch = usize::from(channels);
        let ring = Arc::new(Mutex::new(JitterRingBuffer::new(
            ch,
            RING_CAPACITY_FRAMES,
            TARGET_PREFILL_FRAMES,
        )));
        let muted = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(StopSignal::new());
        let device_changed = Arc::new(AtomicBool::new(false));
        let active_device_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let render_done = Arc::new((Mutex::new(false), Condvar::new()));
        let watcher_done = Arc::new((Mutex::new(false), Condvar::new()));

        let render_ring = Arc::clone(&ring);
        let render_muted = Arc::clone(&muted);
        let render_stop = Arc::clone(&stop);
        let render_device_changed = Arc::clone(&device_changed);
        let render_active_id = Arc::clone(&active_device_id);
        let render_done_flag = Arc::clone(&render_done);
        let render_channels = u16::from(channels);
        let render_thread = thread::Builder::new()
            .name("piulink-audio-render".into())
            .spawn(move || {
                struct DoneGuard(Arc<(Mutex<bool>, Condvar)>);
                impl Drop for DoneGuard {
                    fn drop(&mut self) {
                        let (lock, cvar) = &*self.0;
                        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
                        *done = true;
                        cvar.notify_all();
                    }
                }
                let _done_guard = DoneGuard(render_done_flag);
                run_render_loop(
                    render_channels,
                    render_ring,
                    render_muted,
                    render_stop,
                    render_device_changed,
                    render_active_id,
                );
            })?;

        let watcher_stop = Arc::clone(&stop);
        let watcher_device_changed = Arc::clone(&device_changed);
        let watcher_active_id = Arc::clone(&active_device_id);
        let watcher_done_flag = Arc::clone(&watcher_done);
        let watcher_thread = thread::Builder::new()
            .name("piulink-audio-devwatch".into())
            .spawn(move || {
                struct DoneGuard(Arc<(Mutex<bool>, Condvar)>);
                impl Drop for DoneGuard {
                    fn drop(&mut self) {
                        let (lock, cvar) = &*self.0;
                        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
                        *done = true;
                        cvar.notify_all();
                    }
                }
                let _done_guard = DoneGuard(watcher_done_flag);
                run_device_watcher(watcher_stop, watcher_device_changed, watcher_active_id);
            })?;

        Ok(Self {
            decoder,
            ring,
            muted,
            stop,
            render_done,
            watcher_done,
            render_thread: Some(render_thread),
            watcher_thread: Some(watcher_thread),
        })
    }

    pub(crate) fn push(&mut self, packet: &[u8], muted: bool) {
        let was_muted = self.muted.swap(muted, Ordering::Relaxed);
        if muted && !was_muted {
            if let Ok(mut ring) = self.ring.lock() {
                ring.clear();
            }
        }
        let ring = &self.ring;
        self.decoder.push_at(packet, Instant::now(), |pcm| {
            if muted {
                return;
            }
            if let Ok(mut guard) = ring.lock() {
                guard.push_interleaved(pcm);
            }
        });
    }
}

fn join_thread_bounded(
    name: &str,
    handle: Option<JoinHandle<()>>,
    done: &(Mutex<bool>, Condvar),
    deadline: Instant,
) {
    let Some(handle) = handle else {
        return;
    };
    let (lock, cvar) = done;
    let mut finished = lock.lock().unwrap_or_else(|e| e.into_inner());
    while !*finished {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        let (guard, wait_res) = cvar
            .wait_timeout(finished, remaining)
            .unwrap_or_else(|e| e.into_inner());
        finished = guard;
        if wait_res.timed_out() {
            break;
        }
    }
    let exited = *finished;
    drop(finished);
    if exited {
        if let Err(payload) = handle.join() {
            eprintln!(
                "[piulink-windows-player] {name} thread panicked: {}",
                format_panic_payload(&*payload)
            );
        }
    } else {
        eprintln!(
            "[piulink-windows-player] {name} thread did not stop within {}ms; detaching",
            AUDIO_DROP_JOIN_TIMEOUT.as_millis()
        );
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.signal();
        let deadline = Instant::now() + AUDIO_DROP_JOIN_TIMEOUT;
        join_thread_bounded(
            "audio-render",
            self.render_thread.take(),
            &self.render_done,
            deadline,
        );
        join_thread_bounded(
            "audio-devwatch",
            self.watcher_thread.take(),
            &self.watcher_done,
            deadline,
        );
    }
}

#[derive(Debug, Default)]
struct AudioReopenBackoff {
    consecutive_failures: u32,
}

impl AudioReopenBackoff {
    fn current_delay(&self) -> Duration {
        if self.consecutive_failures == 0 {
            return Duration::ZERO;
        }
        let idx = (self.consecutive_failures as usize - 1).min(AUDIO_REOPEN_BACKOFFS.len() - 1);
        AUDIO_REOPEN_BACKOFFS[idx]
    }

    fn record_failure(&mut self, now: Instant) -> Instant {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        now + self.current_delay()
    }

    fn reset(&mut self) {
        self.consecutive_failures = 0;
    }

    #[cfg(test)]
    fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }
}

#[derive(Debug, Default)]
struct WasapiWriteBackoff {
    consecutive_failures: u32,
}

impl WasapiWriteBackoff {
    fn current_delay(&self) -> Duration {
        if self.consecutive_failures == 0 {
            return Duration::ZERO;
        }
        let idx = (self.consecutive_failures as usize - 1)
            .min(WASAPI_WRITE_FAILURE_BACKOFFS.len() - 1);
        WASAPI_WRITE_FAILURE_BACKOFFS[idx]
    }

    fn record_failure(&mut self, now: Instant) -> Instant {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        now + self.current_delay()
    }

    fn record_frame_written(&mut self) {
        self.consecutive_failures = 0;
    }

    #[cfg(test)]
    fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }
}

fn format_wasapi_open_failure(err: &windows::core::Error) -> String {
    let hr = err.code();
    let code = hr.0 as u32;
    let reason = if hr == AUDCLNT_E_DEVICE_IN_USE {
        "音频设备正被其他程序独占占用"
    } else if hr == AUDCLNT_E_UNSUPPORTED_FORMAT {
        "音频设备不支持当前采样率或声道格式"
    } else {
        "未检测到可用音频输出设备或初始化失败"
    };
    format!("{reason}（HRESULT {code:#010x}），正在后台重试恢复")
}

fn open_output_with_notice(
    channels: u16,
    reopen_backoff: &mut AudioReopenBackoff,
    last_open_notice: &mut Option<(windows::core::HRESULT, Instant)>,
    now: Instant,
) -> (Option<Output>, Instant) {
    match Output::open(channels) {
        Ok(out) => {
            if out.downmix_to_stereo {
                eprintln!(
                    "[piulink-windows-player] WASAPI {}-channel init fell back to stereo downmix",
                    out.input_channels
                );
                push_audio_notice("当前音频设备仅支持双声道，已自动下混环绕声为立体声");
            }
            (Some(out), now)
        }
        Err(err) => {
            let hr = err.code();
            let should_log = last_open_notice.is_none_or(|(prev_hr, at)| {
                prev_hr != hr || now.saturating_duration_since(at) >= AUDIO_OPEN_NOTICE_COOLDOWN
            });
            if should_log {
                *last_open_notice = Some((hr, now));
                eprintln!(
                    "[piulink-windows-player] WASAPI Output::open failed: hr={:#010x} ({err})",
                    hr.0 as u32
                );
                push_audio_notice(format_wasapi_open_failure(&err));
            }
            (None, reopen_backoff.record_failure(now))
        }
    }
}

const AUDIO_DEVICE_INVALIDATED_RAPID_WINDOW: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
struct DeviceInvalidatedTracker {
    last_at: Option<Instant>,
}

impl DeviceInvalidatedTracker {
    /// Allows an immediate retry only for the first invalidation outside the rapid window.
    /// Repeat invalidations within `AUDIO_DEVICE_INVALIDATED_RAPID_WINDOW` back off and sleep
    /// so a flapping audio device cannot spin the render thread at 100% CPU.
    fn should_retry_immediately(&mut self, now: Instant) -> bool {
        let is_rapid = self.last_at.is_some_and(|prev| {
            now.saturating_duration_since(prev) <= AUDIO_DEVICE_INVALIDATED_RAPID_WINDOW
        });
        self.last_at = Some(now);
        !is_rapid
    }
}

fn run_render_loop(
    channels: u16,
    ring: Arc<Mutex<JitterRingBuffer>>,
    muted: Arc<AtomicBool>,
    stop: Arc<StopSignal>,
    device_changed: Arc<AtomicBool>,
    active_device_id: Arc<Mutex<Option<String>>>,
) {
    let ch = usize::from(channels);
    let mut reopen_backoff = AudioReopenBackoff::default();
    let mut invalidated_tracker = DeviceInvalidatedTracker::default();
    let mut last_open_notice: Option<(windows::core::HRESULT, Instant)> = None;
    let (mut output, mut next_output_attempt) = open_output_with_notice(
        channels,
        &mut reopen_backoff,
        &mut last_open_notice,
        Instant::now(),
    );
    {
        let mut id_guard = active_device_id.lock().unwrap_or_else(|e| e.into_inner());
        *id_guard = output.as_ref().map(|o| o.device_id.clone());
    }
    let mut write_backoff = WasapiWriteBackoff::default();
    let mut scratch = vec![0.0f32; RING_CAPACITY_FRAMES * ch];
    let mut downmix_buf = Vec::new();

    while !stop.is_stopped() {
        if device_changed.swap(false, Ordering::AcqRel) {
            output = None;
            reopen_backoff.reset();
            next_output_attempt = Instant::now();
            let mut id_guard = active_device_id.lock().unwrap_or_else(|e| e.into_inner());
            *id_guard = None;
        }

        let now = Instant::now();
        if output.is_none() && now >= next_output_attempt {
            let (opened, next_attempt) = open_output_with_notice(
                channels,
                &mut reopen_backoff,
                &mut last_open_notice,
                now,
            );
            output = opened;
            next_output_attempt = next_attempt;
            let mut id_guard = active_device_id.lock().unwrap_or_else(|e| e.into_inner());
            *id_guard = output.as_ref().map(|o| o.device_id.clone());
        }

        if let Some(out) = &output {
            let write_result = (|| -> windows::core::Result<bool> {
                let padding = out.current_padding()?;
                let target = WASAPI_TARGET_PADDING_FRAMES.min(out.capacity);
                let available = out.capacity.saturating_sub(padding);
                let frames_needed = target.saturating_sub(padding).min(available) as usize;
                if frames_needed == 0 {
                    return Ok(false);
                }
                let max_frames = scratch.len() / ch;
                let frames = frames_needed.min(max_frames);
                if muted.load(Ordering::Relaxed) {
                    out.write_silent(frames as u32)?;
                    return Ok(true);
                }
                let pull = match ring.lock() {
                    Ok(mut guard) => guard.pull_resampled(&mut scratch[..frames * ch]),
                    Err(_) => PullResult::Silent,
                };
                match pull {
                    PullResult::Audio => {
                        out.write_with_downmix(&scratch[..frames * ch], &mut downmix_buf)?
                    }
                    PullResult::Silent => out.write_silent(frames as u32)?,
                }
                Ok(true)
            })();

            match write_result {
                Ok(true) => {
                    write_backoff.record_frame_written();
                    reopen_backoff.reset();
                }
                Ok(false) => {}
                Err(err) if err.code() == AUDCLNT_E_DEVICE_INVALIDATED => {
                    let now = Instant::now();
                    output = None;
                    {
                        let mut id_guard = active_device_id.lock().unwrap_or_else(|e| e.into_inner());
                        *id_guard = None;
                    }
                    if invalidated_tracker.should_retry_immediately(now) {
                        reopen_backoff.reset();
                        next_output_attempt = now;
                        continue;
                    }
                    next_output_attempt = reopen_backoff.record_failure(now);
                }
                Err(_) => {
                    output = None;
                    let write_delay = write_backoff.record_failure(Instant::now());
                    let reopen_at = reopen_backoff.record_failure(Instant::now());
                    next_output_attempt = write_delay.max(reopen_at);
                    let mut id_guard = active_device_id.lock().unwrap_or_else(|e| e.into_inner());
                    *id_guard = None;
                }
            }
        }

        if stop.wait_timeout(RENDER_POLL_INTERVAL) {
            break;
        }
    }
}

fn run_device_watcher(
    stop: Arc<StopSignal>,
    device_changed: Arc<AtomicBool>,
    active_device_id: Arc<Mutex<Option<String>>>,
) {
    let Ok(_com) = ComGuard::init() else {
        return;
    };
    let Ok(enumerator): windows::core::Result<IMMDeviceEnumerator> =
        (unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) })
    else {
        return;
    };

    let mut next_check = Instant::now() + DEFAULT_DEVICE_CHECK_INTERVAL;
    while !stop.wait_timeout(DEFAULT_DEVICE_CHECK_INTERVAL) {
        let current_id = {
            let guard = active_device_id.lock().unwrap_or_else(|e| e.into_inner());
            guard.clone()
        };
        let Some(current_id) = current_id else {
            next_check = Instant::now() + DEFAULT_DEVICE_CHECK_INTERVAL;
            continue;
        };
        let now = Instant::now();
        if should_reopen_for_default_change(now, &mut next_check, &current_id, || unsafe {
            let endpoint = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .ok()?;
            endpoint_id(&endpoint).ok()
        }) {
            device_changed.store(true, Ordering::Release);
        }
    }
}

fn audio_format(channels: u8, description: &str) -> io::Result<(usize, usize, Vec<u8>)> {
    if channels == 2 { return Ok((1, 1, vec![0, 1])); }
    if !matches!(channels, 6 | 8) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Invalid channel count"));
    }
    let prefix = format!("a=fmtp:97 surround-params={channels}");
    let counts = usize::from(channels);
    let layout = description.lines().filter_map(|line| line.strip_prefix(&prefix))
        .find_map(|text| {
            let bytes = text.as_bytes().get(..counts + 2)?;
            if !bytes.iter().all(u8::is_ascii_digit) { return None; }
            let streams = usize::from(bytes[0] - b'0');
            let coupled = usize::from(bytes[1] - b'0');
            let mut mapping: Vec<u8> = bytes[2..].iter().map(|byte| byte - b'0').collect();
            if streams == 0 || coupled > streams || streams + coupled != counts
                || mapping.iter().any(|&channel| usize::from(channel) >= counts)
            { return None; }
            // The GameStream SDP uses LFE last, while the Windows speaker mask uses slot 3.
            mapping[3..].rotate_right(1);
            Some((streams, coupled, mapping))
        });
    layout.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Host did not publish the requested Opus layout"))
}

struct Shard<'a> { base: u16, index: usize, bytes: &'a [u8] }

impl<'a> Shard<'a> {
    fn parse(packet: &'a [u8]) -> Option<Self> {
        if packet.len() <= 12 || packet.len() > MAX_PACKET || packet[0] != 0x80 { return None; }
        match packet[1] & 0x7f {
            97 => {
                let sequence = u16::from_be_bytes(packet[2..4].try_into().ok()?);
                Some(Self { base: sequence & !3, index: usize::from(sequence % 4), bytes: &packet[12..] })
            }
            127 if packet.len() > 24 && packet[12] < 2 && packet[13] == 97 => {
                let base = u16::from_be_bytes(packet[14..16].try_into().ok()?);
                (base % 4 == 0).then_some(Self { base, index: SOURCE + usize::from(packet[12]), bytes: &packet[24..] })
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
        let marks = self.slots.each_ref().map(|slot| u8::from(slot.is_none()));
        let mut storage = self.slots.each_ref().map(|slot| {
            let mut buf = slot.clone().unwrap_or_default();
            buf.resize(size, 0);
            buf
        });
        let pointers = storage.each_mut().map(Vec::as_mut_ptr);
        // All six buffers are distinct and at least size bytes long.
        if unsafe { recovery::pl_audio_recover(pointers.as_ptr(), marks.as_ptr(), size as u32) } < 0
        {
            return;
        }
        for (slot, recovered) in self.slots[..SOURCE].iter_mut().zip(storage) {
            if slot.is_none() {
                *slot = Some(recovered);
            }
        }
    }
}

struct ComGuard(bool);

impl ComGuard {
    fn init() -> windows::core::Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            eprintln!(
                "[piulink-windows-player] COM already initialized on audio thread with incompatible apartment mode (RPC_E_CHANGED_MODE)"
            );
            Ok(Self(false))
        } else {
            hr.ok().map(|()| Self(true))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn should_reopen_for_default_change(
    now: std::time::Instant,
    next_check: &mut std::time::Instant,
    current_id: &str,
    query_default_id: impl FnOnce() -> Option<String>,
) -> bool {
    if now < *next_check {
        return false;
    }
    *next_check = now + DEFAULT_DEVICE_CHECK_INTERVAL;
    query_default_id().is_some_and(|id| !id.is_empty() && id != current_id)
}

unsafe fn endpoint_id(endpoint: &IMMDevice) -> windows::core::Result<String> {
    let raw = endpoint.GetId()?;
    let id = raw
        .to_string()
        .map_err(|_| windows::core::Error::from(E_FAIL));
    CoTaskMemFree(Some(raw.0.cast()));
    id
}

struct Output {
    _com: ComGuard,
    device_id: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    capacity: u32,
    input_channels: u16,
    output_channels: u16,
    downmix_to_stereo: bool,
}

fn downmix_surround_to_stereo(src: &[f32], src_channels: usize, dst: &mut Vec<f32>) {
    dst.clear();
    if src_channels == 0 {
        return;
    }
    let frames = src.len() / src_channels;
    if frames == 0 {
        return;
    }
    dst.reserve(frames * 2);
    const CENTER_GAIN: f32 = 0.707_106_77;
    const SURROUND_GAIN: f32 = 0.707_106_77;
    for frame in src.chunks_exact(src_channels) {
        let (l, r) = match src_channels {
            1 => (frame[0], frame[0]),
            2 => (frame[0], frame[1]),
            6 => (
                frame[0] + frame[2] * CENTER_GAIN + frame[4] * SURROUND_GAIN,
                frame[1] + frame[2] * CENTER_GAIN + frame[5] * SURROUND_GAIN,
            ),
            8 => (
                frame[0]
                    + frame[2] * CENTER_GAIN
                    + (frame[4] + frame[6]) * (SURROUND_GAIN * SURROUND_GAIN),
                frame[1]
                    + frame[2] * CENTER_GAIN
                    + (frame[5] + frame[7]) * (SURROUND_GAIN * SURROUND_GAIN),
            ),
            _ => {
                let mut left = frame[0];
                let mut right = frame[1];
                for (idx, &sample) in frame.iter().enumerate().skip(2) {
                    if idx % 2 == 0 {
                        left += sample * 0.5;
                    } else {
                        right += sample * 0.5;
                    }
                }
                (left, right)
            }
        };
        dst.push(sanitize_pcm_sample(l));
        dst.push(sanitize_pcm_sample(r));
    }
}

impl Output {
    fn open(channels: u16) -> windows::core::Result<Self> {
        match Self::open_exact(channels, channels, false) {
            Ok(out) => Ok(out),
            Err(_) if channels > 2 => Self::open_exact(channels, 2, true),
            Err(err) => Err(err),
        }
    }

    fn open_exact(
        input_channels: u16,
        output_channels: u16,
        downmix_to_stereo: bool,
    ) -> windows::core::Result<Self> {
        let mask = match output_channels { 6 => 0x3f, 8 => 0x63f, 1 => 0x4, _ => 3 };
        let block_align = output_channels * 4;
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xfffe, nChannels: output_channels, nSamplesPerSec: RATE,
                nAvgBytesPerSec: RATE * u32::from(block_align),
                nBlockAlign: block_align, wBitsPerSample: 32, cbSize: 22,
            },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
            dwChannelMask: mask,
            SubFormat: IEEE_FLOAT,
        };
        let com = ComGuard::init()?;
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let endpoint = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let device_id = endpoint_id(&endpoint)?;
            let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                WASAPI_BUFFER_100NS, 0, ptr::addr_of!(format.Format), None)?;
            let capacity = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            Ok(Self {
                _com: com,
                device_id,
                client,
                render,
                capacity,
                input_channels,
                output_channels,
                downmix_to_stereo,
            })
        }
    }

    fn current_padding(&self) -> windows::core::Result<u32> {
        unsafe { self.client.GetCurrentPadding() }
    }

    fn write_with_downmix(&self, pcm: &[f32], scratch: &mut Vec<f32>) -> windows::core::Result<()> {
        if self.downmix_to_stereo {
            let in_ch = usize::from(self.input_channels.max(1));
            let max_frames = ((pcm.len() / in_ch) as u32)
                .min(self.capacity.saturating_sub(unsafe { self.client.GetCurrentPadding()? }));
            if max_frames == 0 {
                return Ok(());
            }
            downmix_surround_to_stereo(&pcm[..max_frames as usize * in_ch], in_ch, scratch);
            self.write_interleaved_exact(scratch, 2)
        } else {
            self.write_interleaved_exact(pcm, usize::from(self.output_channels.max(1)))
        }
    }

    fn write_interleaved_exact(&self, pcm: &[f32], channels: usize) -> windows::core::Result<()> {
        unsafe {
            let frames = ((pcm.len() / channels) as u32)
                .min(self.capacity.saturating_sub(self.client.GetCurrentPadding()?));
            if frames == 0 { return Ok(()); }
            let output = self.render.GetBuffer(frames)?;
            if output.is_null() {
                return Err(windows::core::Error::from(E_POINTER));
            }
            let Some(sample_count) = usize::try_from(frames)
                .ok()
                .and_then(|f| f.checked_mul(channels))
            else {
                let _ = self.render.ReleaseBuffer(0, 0);
                return Err(windows::core::Error::from(E_FAIL));
            };
            let Some(byte_len) = sample_count.checked_mul(std::mem::size_of::<f32>()) else {
                let _ = self.render.ReleaseBuffer(0, 0);
                return Err(windows::core::Error::from(E_FAIL));
            };
            let out_bytes = std::slice::from_raw_parts_mut(output, byte_len);
            for (chunk, &s) in out_bytes
                .chunks_exact_mut(std::mem::size_of::<f32>())
                .zip(&pcm[..sample_count])
            {
                chunk.copy_from_slice(&sanitize_pcm_sample(s).to_ne_bytes());
            }
            self.render.ReleaseBuffer(frames, 0)
        }
    }

    fn write_silent(&self, frames: u32) -> windows::core::Result<()> {
        unsafe {
            let frames = frames.min(self.capacity.saturating_sub(self.client.GetCurrentPadding()?));
            if frames == 0 { return Ok(()); }
            let output = self.render.GetBuffer(frames)?;
            if output.is_null() {
                return Err(windows::core::Error::from(E_POINTER));
            }
            self.render.ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        unsafe { let _ = self.client.Stop(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_endpoint_hotswap_triggers_reopen_after_interval() {
        let start = std::time::Instant::now();
        let mut next_check = start + DEFAULT_DEVICE_CHECK_INTERVAL;

        // Before interval elapses, does not query or reopen.
        let mut queried = false;
        assert!(!should_reopen_for_default_change(
            start + std::time::Duration::from_millis(100),
            &mut next_check,
            "endpoint-speakers",
            || {
                queried = true;
                Some("endpoint-headphones".into())
            }
        ));
        assert!(!queried);

        // At interval with same endpoint ID: no reopen, schedules next check.
        assert!(!should_reopen_for_default_change(
            start + DEFAULT_DEVICE_CHECK_INTERVAL,
            &mut next_check,
            "endpoint-speakers",
            || Some("endpoint-speakers".into())
        ));
        assert_eq!(
            next_check,
            start + DEFAULT_DEVICE_CHECK_INTERVAL + DEFAULT_DEVICE_CHECK_INTERVAL
        );

        // At next interval with new default endpoint ID: triggers reopen.
        assert!(should_reopen_for_default_change(
            next_check,
            &mut next_check,
            "endpoint-speakers",
            || Some("endpoint-headphones".into())
        ));
    }

    #[test]
    fn rfc6716_stereo_51_and_71_multistream_packets_decode_cleanly() {
        // Stereo (2ch, 1 coupled stream): standard code-0 CELT 5 ms FB stereo packet (TOC=0xEC).
        let (streams, coupled, mapping) = audio_format(2, "").expect("stereo format");
        let mut stereo = Rfc6716MultistreamDecoder::new(RATE, 2, streams, coupled, &mapping)
            .expect("init stereo");
        let mut pcm_stereo = vec![0.0f32; 5760 * 2];
        let frames = stereo
            .decode_float(&[0xEC, 0xFF, 0xFE], &mut pcm_stereo)
            .expect("decode stereo");
        assert_eq!(frames, 240);

        // 5.1 (6ch, 4 streams: 2 coupled + 2 mono) parsed from GameStream SDP and remapped for Windows.
        let sdp_51 = "a=fmtp:97 surround-params=642014523\n";
        let (streams, coupled, mapping) = audio_format(6, sdp_51).expect("5.1 format");
        assert_eq!((streams, coupled, mapping.as_slice()), (4, 2, &[0, 1, 4, 3, 5, 2][..]));
        let mut pkt_51 = Vec::new();
        pkt_51.extend_from_slice(&[0xEC, 2, 0xFF, 0xFE]); // coupled 0 (FL/FR)
        pkt_51.extend_from_slice(&[0xEC, 2, 0xFF, 0xFE]); // coupled 1 (BL/BR)
        pkt_51.extend_from_slice(&[0xE8, 2, 0xFF, 0xFE]); // mono 2 (FC)
        pkt_51.extend_from_slice(&[0xE8, 0xFF, 0xFE]);    // mono 3 (LFE, final standard packet)
        let mut dec_51 = Rfc6716MultistreamDecoder::new(RATE, 6, streams, coupled, &mapping)
            .expect("init 5.1");
        let mut pcm_51 = vec![0.0f32; 5760 * 6];
        let frames = dec_51
            .decode_float(&pkt_51, &mut pcm_51)
            .expect("decode 5.1 RFC 6716");
        assert_eq!(frames, 240);

        // 7.1 (8ch, 5 streams: 3 coupled + 2 mono) parsed from GameStream SDP and remapped for Windows.
        let sdp_71 = "a=fmtp:97 surround-params=85301672345\n";
        let (streams, coupled, mapping) = audio_format(8, sdp_71).expect("7.1 format");
        assert_eq!(
            (streams, coupled, mapping.as_slice()),
            (5, 3, &[0, 1, 6, 5, 7, 2, 3, 4][..])
        );
        let mut pkt_71 = Vec::new();
        pkt_71.extend_from_slice(&[0xEC, 2, 0xFF, 0xFE]); // coupled 0
        pkt_71.extend_from_slice(&[0xEC, 2, 0xFF, 0xFE]); // coupled 1
        pkt_71.extend_from_slice(&[0xEC, 2, 0xFF, 0xFE]); // coupled 2
        pkt_71.extend_from_slice(&[0xE8, 2, 0xFF, 0xFE]); // mono 3
        pkt_71.extend_from_slice(&[0xE8, 0xFF, 0xFE]);    // mono 4 (final standard packet)
        let mut dec_71 = Rfc6716MultistreamDecoder::new(RATE, 8, streams, coupled, &mapping)
            .expect("init 7.1");
        let mut pcm_71 = vec![0.0f32; 5760 * 8];
        let frames = dec_71
            .decode_float(&pkt_71, &mut pcm_71)
            .expect("decode 7.1 RFC 6716");
        assert_eq!(frames, 240);
    }

    #[test]
    fn rfc6716_self_delimiting_codes_1_2_3_strip_delimiter_lengths() {
        let mut out = Vec::new();
        let c1 = [0xED, 3, 1, 2, 3, 4, 5, 6, 0xAA];
        assert_eq!(parse_self_delimiting_subpacket(&c1, &mut out), Some(8));
        assert_eq!(out, &[0xED, 1, 2, 3, 4, 5, 6]);

        let c2 = [0xEE, 2, 3, 10, 11, 20, 21, 22, 0xBB];
        assert_eq!(parse_self_delimiting_subpacket(&c2, &mut out), Some(8));
        assert_eq!(out, &[0xEE, 2, 10, 11, 20, 21, 22]);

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
        assert_eq!(
            unsafe { recovery::pl_audio_encode(ptrs.as_ptr(), max_len as u32) },
            0
        );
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

    #[test]
    fn sliding_window_recovers_cross_block_reordered_fec() {
        let mut dec = AudioDecoder::open(2, "", None).expect("open stereo decoder");
        let t0 = Instant::now();
        let valid_opus = [0xECu8, 0xFF, 0xFE];
        let b0_parity =
            make_parity_packets(0, &[&valid_opus, &valid_opus, &valid_opus, &valid_opus]);

        let mut emitted_frames = 0usize;
        for seq in 0..3u16 {
            dec.push_at(&make_data_packet(seq, &valid_opus), t0, |pcm| {
                emitted_frames += pcm.len() / 2;
            });
        }
        assert_eq!(emitted_frames, 3 * 240);

        // Cross-block reorder: seq 4 (block 4) arrives before block 0's parity.
        dec.push_at(
            &make_data_packet(4, &valid_opus),
            t0 + Duration::from_millis(2),
            |pcm| emitted_frames += pcm.len() / 2,
        );
        assert_eq!(emitted_frames, 3 * 240);
        assert_eq!(dec.blocks.len(), 2);

        // Late parity 0 for block 0 arrives -> recovers shard 3 and drains shard 3 + shard 4.
        dec.push_at(&b0_parity[0], t0 + Duration::from_millis(3), |pcm| {
            emitted_frames += pcm.len() / 2;
        });
        assert_eq!(emitted_frames, 5 * 240);
        assert_eq!(dec.next_emit_base, Some(4));
        assert_eq!(dec.blocks.len(), 1);
        assert_eq!(dec.blocks[0].base, 4);
        assert_eq!(dec.blocks[0].next, 1);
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
    fn encrypted_rs64_fec_recovers_mixed_size_opus_packet_with_trailing_zero_blocks() {
        let key = [0x5Au8; 16];
        let key_id = 0x1357_2468u32;
        let mut dec =
            AudioDecoder::open(2, "", Some((&key, key_id))).expect("open encrypted stereo decoder");

        let make_celt_opus = |len: usize, fill: u8| -> Vec<u8> {
            let mut v = vec![fill; len];
            v[0] = 0xEC; // 5ms stereo FB CELT code-0 frame
            v
        };
        let encrypt_opus = |seq: u16, plain: &[u8]| -> Vec<u8> {
            let mut iv = [0u8; 16];
            audio_sender::pl_audio_iv(&mut iv, key_id, seq);
            let mut out = [0u8; 128];
            let n = unsafe {
                media_crypto::pl_opus_crypt(
                    key.as_ptr(),
                    key.len(),
                    iv.as_ptr(),
                    true,
                    plain.as_ptr(),
                    plain.len(),
                    out.as_mut_ptr(),
                    out.len(),
                )
            };
            assert!(n > 0);
            out[..n as usize].to_vec()
        };

        // Plaintext sizes 19, 35, 51, 35 -> PKCS#7 encrypted sizes 32, 48, 64, 48 bytes.
        let plain0 = make_celt_opus(19, 0xFE);
        let plain1 = make_celt_opus(35, 0xFD);
        let plain2 = make_celt_opus(51, 0xFC);
        let plain3 = make_celt_opus(35, 0xFB);

        let ct0 = encrypt_opus(0, &plain0);
        let ct1 = encrypt_opus(1, &plain1);
        let ct2 = encrypt_opus(2, &plain2);
        let ct3 = encrypt_opus(3, &plain3);
        assert_eq!(
            [ct0.len(), ct1.len(), ct2.len(), ct3.len()],
            [32, 48, 64, 48]
        );

        let parity = make_parity_packets(0, &[&ct0, &ct1, &ct2, &ct3]);

        // Verify raw RS(6,4) recovery pads the lost 32-byte shard to 64 bytes with two 0x00 blocks,
        // and decrypt_shard strips those trailing zero blocks to recover plain0.
        let mut test_block = Block::new(0, Instant::now());
        test_block.slots[1] = Some(ct1.clone());
        test_block.slots[2] = Some(ct2.clone());
        test_block.slots[3] = Some(ct3.clone());
        test_block.slots[4] = Some(parity[0][24..].to_vec());
        test_block.recover();
        let rec0 = test_block.slots[0].as_deref().expect("recovered slot 0");
        assert_eq!(rec0.len(), 64);
        assert!(rec0[32..].iter().all(|&b| b == 0));
        let mut clear_buf = [0u8; MAX_PACKET];
        assert_eq!(dec.decrypt_shard(Some(rec0), 0, &mut clear_buf), plain0.as_slice());

        // End-to-end: push seq 1, 2, 3 (dropping 32-byte seq 0) + parity[0] -> all 4 frames decode!
        let t0 = Instant::now();
        let mut emitted_frames = 0usize;
        dec.push_at(&make_data_packet(1, &ct1), t0, |pcm| {
            emitted_frames += pcm.len() / 2;
        });
        dec.push_at(&make_data_packet(2, &ct2), t0, |pcm| {
            emitted_frames += pcm.len() / 2;
        });
        dec.push_at(&make_data_packet(3, &ct3), t0, |pcm| {
            emitted_frames += pcm.len() / 2;
        });
        assert_eq!(emitted_frames, 0);
        dec.push_at(&parity[0], t0 + Duration::from_millis(1), |pcm| {
            emitted_frames += pcm.len() / 2;
        });
        assert_eq!(emitted_frames, 4 * 240);
    }

    #[test]
    fn multi_block_gap_emits_bounded_plc_and_resumes() {
        let mut dec = AudioDecoder::open(2, "", None).expect("open stereo decoder");
        let t0 = Instant::now();
        let valid_opus = [0xECu8, 0xFF, 0xFE];

        let mut chunks = 0usize;
        for seq in 0..4u16 {
            dec.push_at(&make_data_packet(seq, &valid_opus), t0, |_| chunks += 1);
        }
        assert_eq!(chunks, 4);

        let mut gap_chunks = 0usize;
        dec.push_at(
            &make_data_packet(24, &valid_opus),
            t0 + Duration::from_millis(100),
            |_| gap_chunks += 1,
        );
        assert_eq!(gap_chunks, MAX_GAP_PLC_FRAMES + 1);
        assert_eq!(dec.next_emit_base, Some(24));
    }

    #[test]
    fn holdoff_expiry_flushes_incomplete_head_with_single_frame_loss() {
        let mut dec = AudioDecoder::open(2, "", None).expect("open stereo decoder");
        let t0 = Instant::now();
        let valid_opus = [0xECu8, 0xFF, 0xFE];

        let mut chunks = 0usize;
        dec.push_at(&make_data_packet(0, &valid_opus), t0, |_| chunks += 1);
        dec.push_at(&make_data_packet(2, &valid_opus), t0, |_| chunks += 1);
        assert_eq!(chunks, 1);

        dec.push_at(
            &make_data_packet(4, &valid_opus),
            t0 + Duration::from_millis(35),
            |_| chunks += 1,
        );
        assert_eq!(chunks, 5);
    }

    #[test]
    fn jitter_ring_buffer_prefill_gating_overflow_and_underrun() {
        let mut ring = JitterRingBuffer::new(2, RING_CAPACITY_FRAMES, TARGET_PREFILL_FRAMES);
        let mut out = vec![1.0f32; 240 * 2];

        // Below target prefill (25ms < 30ms): outputs silence and stays unprimed.
        let chunk_5ms = vec![0.5f32; 240 * 2];
        for _ in 0..5 {
            ring.push_interleaved(&chunk_5ms);
        }
        assert!(!ring.is_primed());
        assert_eq!(ring.pull_resampled(&mut out), PullResult::Silent);
        assert!(out.iter().all(|&s| s == 0.0));

        // 6th 5ms frame reaches 30ms >= 30ms target -> primed with 16-frame fade-in!
        ring.push_interleaved(&chunk_5ms);
        assert!(ring.is_primed());
        assert_eq!(ring.pull_resampled(&mut out), PullResult::Audio);
        assert!(out[0] > 0.0 && out[0] < 0.5);
        assert!(out[MICRO_FADE_FRAMES * 2..].iter().all(|&s| (s - 0.5).abs() < 1e-5));

        // Overflow: push > 120ms with distinct normalized tag value; oldest frames dropped cleanly.
        let total_tagged = RING_CAPACITY_FRAMES + 500;
        let denom = total_tagged as f32;
        let tagged: Vec<f32> = (0..total_tagged * 2)
            .map(|i| (i / 2) as f32 / denom)
            .collect();
        ring.push_interleaved(&tagged);
        assert_eq!(ring.available_frames(), RING_CAPACITY_FRAMES);
        let mut first_out = vec![0.0f32; 2];
        assert_eq!(ring.pull_resampled(&mut first_out), PullResult::Audio);
        let expected_first = 500.0 / denom;
        assert!((first_out[0] - expected_first).abs() < 1e-5);
        assert!((first_out[1] - expected_first).abs() < 1e-5);

        // Drain to underrun -> re-enters unprimed state.
        let mut drain = vec![0.0f32; (RING_CAPACITY_FRAMES + 100) * 2];
        let _ = ring.pull_resampled(&mut drain);
        assert!(!ring.is_primed());
        assert_eq!(ring.available_frames(), 0);
        assert_eq!(ring.pull_resampled(&mut out), PullResult::Silent);
    }

    #[test]
    fn jitter_ring_buffer_adaptive_drift_resampling_converges_smoothly() {
        // Test fast producer (+0.3% clock drift): ring fill rises above target,
        // adaptive rate nudges gently above 1.0 (<= 1.0 + MAX_DRIFT_RATIO) and
        // stabilizes without overflowing.
        let mut ring = JitterRingBuffer::new(2, RING_CAPACITY_FRAMES, TARGET_PREFILL_FRAMES);
        let prefill = vec![0.25f32; TARGET_PREFILL_FRAMES * 2];
        ring.push_interleaved(&prefill);
        assert!(ring.is_primed());

        // Simulate 400 x 5ms ticks where producer produces 241 frames/tick (+0.42%)
        // while consumer pulls 240 frames/tick.
        let mut out = vec![0.0f32; 240 * 2];
        let mut phase = 0u64;
        for _ in 0..400 {
            let mut produced = Vec::with_capacity(241 * 2);
            for _ in 0..241 {
                let s = (phase as f32 * 0.01).sin();
                produced.push(s);
                produced.push(-s);
                phase += 1;
            }
            ring.push_interleaved(&produced);
            assert_eq!(ring.pull_resampled(&mut out), PullResult::Audio);
            assert!(ring.current_rate() >= 1.0 - MAX_DRIFT_RATIO - 1e-6);
            assert!(ring.current_rate() <= 1.0 + MAX_DRIFT_RATIO + 1e-6);
        }
        assert!(ring.current_rate() > 1.001, "expected positive rate nudge");
        assert!(
            ring.available_frames() < RING_CAPACITY_FRAMES - 1000,
            "drift compensation should prevent overflow (fill={})",
            ring.available_frames()
        );

        // Now test slow producer (-0.42% clock drift): producer emits 239 frames/tick,
        // consumer pulls 240 frames/tick -> rate nudges below 1.0 and prevents underrun.
        let mut ring_slow = JitterRingBuffer::new(2, RING_CAPACITY_FRAMES, TARGET_PREFILL_FRAMES);
        ring_slow.push_interleaved(&vec![0.1f32; TARGET_PREFILL_FRAMES * 2]);
        for _ in 0..1200 {
            let produced = vec![0.1f32; 239 * 2];
            ring_slow.push_interleaved(&produced);
            assert_eq!(ring_slow.pull_resampled(&mut out), PullResult::Audio);
        }
        assert!(ring_slow.is_primed(), "drift compensation should prevent underrun");
        assert!(
            ring_slow.current_rate() < 0.997,
            "expected negative rate nudge, got {}",
            ring_slow.current_rate()
        );
        assert!(ring_slow.available_frames() > 0);
    }

    #[test]
    fn wasapi_write_backoff_escalates_to_5s_cap_and_resets_only_after_frame_write() {
        let mut backoff = WasapiWriteBackoff::default();
        let t0 = Instant::now();
        assert_eq!(backoff.consecutive_failures(), 0);
        assert_eq!(backoff.current_delay(), Duration::ZERO);

        let expected = [
            Duration::from_millis(250),
            Duration::from_millis(500),
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_secs(5),
        ];
        for (i, &delay) in expected.iter().enumerate() {
            let next = backoff.record_failure(t0);
            assert_eq!(next.duration_since(t0), delay, "failure #{}", i + 1);
            assert_eq!(backoff.consecutive_failures(), (i + 1) as u32);
            assert_eq!(backoff.current_delay(), delay);
        }

        // Only a successful frame write resets consecutive failure count back to 0.
        backoff.record_frame_written();
        assert_eq!(backoff.consecutive_failures(), 0);
        assert_eq!(backoff.current_delay(), Duration::ZERO);
        assert_eq!(
            backoff.record_failure(t0).duration_since(t0),
            Duration::from_millis(250)
        );
    }

    #[test]
    fn audio_reopen_backoff_starts_at_150ms_and_resets_cleanly() {
        let mut backoff = AudioReopenBackoff::default();
        let t0 = Instant::now();
        assert_eq!(backoff.consecutive_failures(), 0);
        assert_eq!(backoff.current_delay(), Duration::ZERO);
        let expected = [
            Duration::from_millis(150),
            Duration::from_millis(300),
            Duration::from_millis(600),
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(5),
            Duration::from_secs(5),
        ];
        for &delay in &expected {
            assert_eq!(backoff.record_failure(t0).duration_since(t0), delay);
        }
        backoff.reset();
        assert_eq!(backoff.consecutive_failures(), 0);
        assert_eq!(
            backoff.record_failure(t0).duration_since(t0),
            Duration::from_millis(150)
        );
    }

    #[test]
    fn surround_5_1_and_7_1_downmix_to_stereo_preserves_sanitized_channels() {
        let mut out = Vec::new();
        let frame_51 = [0.4f32, 0.2, 0.5, 0.9, 0.3, 0.1];
        downmix_surround_to_stereo(&frame_51, 6, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0] > 0.9 && out[0] <= 1.0);
        assert!(out[1] > 0.6 && out[1] < 0.7);

        let frame_71 = [0.2f32, 0.2, 0.4, 0.0, 0.5, 0.1, 0.5, 0.1];
        downmix_surround_to_stereo(&frame_71, 8, &mut out);
        assert_eq!(out.len(), 2);
        assert!(out[0] > out[1]);
    }

    #[test]
    fn device_invalidated_tracker_retries_immediately_once_then_backs_off() {
        let mut tracker = DeviceInvalidatedTracker::default();
        let t0 = Instant::now();
        assert!(tracker.should_retry_immediately(t0));
        assert!(!tracker.should_retry_immediately(t0 + Duration::from_millis(50)));
        assert!(!tracker.should_retry_immediately(t0 + Duration::from_secs(1)));
        assert!(tracker.should_retry_immediately(t0 + Duration::from_secs(4)));
    }
}
