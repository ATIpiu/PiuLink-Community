use crate::{audio_sender, media_crypto, recovery};
use opus_decoder::OpusDecoder;
use std::{array, io, ptr};
use windows::{
    core::GUID,
    Win32::{
        Foundation::{E_FAIL, RPC_E_CHANGED_MODE},
        Media::Audio::*,
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
    },
};
use zeroize::Zeroizing;

const RATE: u32 = 48000;
const MAX_PACKET: usize = 2048;
const SOURCE: usize = 4;
const REPAIRS: usize = 2;
const IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const DEFAULT_DEVICE_CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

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

    fn decode_float(&mut self, packet: &[u8], pcm_out: &mut [f32]) -> Result<usize, ()> {
        let streams = self.decoders.len();
        let fast_passthrough = streams == 1
            && ((self.channels == 2 && self.coupled == 1 && self.mapping == [0, 1])
                || (self.channels == 1 && self.coupled == 0 && self.mapping == [0]));
        if fast_passthrough {
            return self.decoders[0]
                .decode_float(packet, pcm_out, false)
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
                .decode_float(sub_packet, &mut self.scratch, false)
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

pub(crate) struct Audio {
    pending: Option<Block>,
    codec: Rfc6716MultistreamDecoder,
    output: Option<Output>,
    next_output_attempt: std::time::Instant,
    next_device_check: std::time::Instant,
    key: Option<(Zeroizing<[u8; 16]>, u32)>,
    samples: Vec<f32>,
    channels: usize,
    started: bool,
}

impl Audio {
    pub(crate) fn open(
        channels: u8,
        description: &str,
        key: Option<(&[u8; 16], u32)>,
    ) -> io::Result<Self> {
        let (streams, coupled, mapping) = audio_format(channels, description)?;
        let codec = Rfc6716MultistreamDecoder::new(RATE, usize::from(channels), streams, coupled, &mapping)?;
        let channels = usize::from(channels);
        // Headless sessions and machines with no default render device can still display video.
        let output = Output::open(channels as u16).ok();
        let now = std::time::Instant::now();
        Ok(Self {
            next_output_attempt: now + std::time::Duration::from_secs(1),
            next_device_check: now + DEFAULT_DEVICE_CHECK_INTERVAL,
            pending: None, codec, output, key: key.map(|(key, id)| (Zeroizing::new(*key), id)),
            samples: vec![0.0; 5760 * channels], channels, started: false,
        })
    }

    pub(crate) fn push(&mut self, packet: &[u8], muted: bool) {
        let Some(shard) = Shard::parse(packet) else { return };
        if let Some(frame) = &self.pending {
            let distance = shard.base.wrapping_sub(frame.base);
            if distance >= (1 << 15) { return; }
            if distance != 0 {
                let mut old = self.pending.take().unwrap();
                old.recover();
                self.emit(&mut old, true, muted);
            }
        }
        let frame = self.pending.get_or_insert_with(|| Block::new(shard.base));
        if frame.slots[shard.index].is_none() {
            frame.slots[shard.index] = Some(shard.bytes.to_owned());
        }
        let mut current = self.pending.take().unwrap();
        current.recover();
        self.emit(&mut current, false, muted);
        self.pending = Some(current);
    }

    fn emit(&mut self, block: &mut Block, allow_plc: bool, muted: bool) {
        while block.next < SOURCE {
            let index = block.next;
            let packet = block.slots[index].as_deref();
            if packet.is_none() && !allow_plc { break; }
            block.next += 1;
            let seq = block.base.wrapping_add(index as u16);
            let mut clear_buffer = [0; MAX_PACKET];
            let clear = match (packet, &self.key) {
                (Some(encrypted), Some((key, id))) => {
                    let mut iv = [0; 16];
                    audio_sender::pl_audio_iv(&mut iv, *id, seq);
                    let decrypted = unsafe { media_crypto::pl_opus_crypt(
                        key.as_ptr(), key.len(), iv.as_ptr(), false, encrypted.as_ptr(),
                        encrypted.len(), clear_buffer.as_mut_ptr(), clear_buffer.len(),
                    ) };
                    if decrypted > 0 { &clear_buffer[..decrypted as usize] } else { &[] }
                }
                (Some(clear), None) => clear,
                _ => &[],
            };
            if clear.is_empty() && !self.started { continue; }
            let Ok(frames) = self.codec.decode_float(clear, &mut self.samples) else { continue };
            self.started |= !clear.is_empty();
            if muted { continue; }
            let now = std::time::Instant::now();
            if let Some(output) = &self.output {
                if should_reopen_for_default_change(
                    now,
                    &mut self.next_device_check,
                    &output.device_id,
                    || output.current_default_device_id(),
                ) {
                    self.output = None;
                    self.next_output_attempt = now;
                }
            }
            if self.output.is_none() && now >= self.next_output_attempt {
                self.output = Output::open(self.channels as u16).ok();
                self.next_output_attempt = now + std::time::Duration::from_secs(1);
                self.next_device_check = now + DEFAULT_DEVICE_CHECK_INTERVAL;
            }
            if let Some(output) = &self.output {
                if output.write(&self.samples[..frames * self.channels]).is_err() {
                    self.output = None;
                }
            }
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

struct Block { base: u16, next: usize, slots: [Option<Vec<u8>>; SOURCE + REPAIRS] }

impl Block {
    fn new(base: u16) -> Self { Self { base, next: 0, slots: array::from_fn(|_| None) } }

    fn recover(&mut self) {
        if self.next >= SOURCE || self.slots[..SOURCE].iter().all(Option::is_some)
            || self.slots.iter().flatten().count() < SOURCE
        { return; }
        let Some(sample) = self.slots.iter().flatten().next() else { return };
        let size = sample.len();
        if self.slots.iter().flatten().any(|slot| slot.len() != size) { return; }
        let marks = self.slots.each_ref().map(|slot| u8::from(slot.is_none()));
        let mut storage = self.slots.each_ref().map(|slot| slot.clone().unwrap_or_else(|| vec![0; size]));
        let pointers = storage.each_mut().map(Vec::as_mut_ptr);
        // All six buffers are distinct and at least size bytes long.
        if unsafe { recovery::pl_audio_recover(pointers.as_ptr(), marks.as_ptr(), size as u32) } < 0 { return; }
        for (slot, recovered) in self.slots[..SOURCE].iter_mut().zip(storage) {
            if slot.is_none() { *slot = Some(recovered); }
        }
    }
}

struct ComGuard(bool);

impl ComGuard {
    fn init() -> windows::core::Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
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
    enumerator: IMMDeviceEnumerator,
    device_id: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    capacity: u32,
    channels: u16,
}

impl Output {
    fn open(channels: u16) -> windows::core::Result<Self> {
        let mask = match channels { 6 => 0x3f, 8 => 0x63f, _ => 3 };
        let block_align = channels * 4;
        let format = WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX {
                wFormatTag: 0xfffe, nChannels: channels, nSamplesPerSec: RATE,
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
                300_000, 0, ptr::addr_of!(format.Format), None)?;
            let capacity = client.GetBufferSize()?;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            Ok(Self { _com: com, enumerator, device_id, client, render, capacity, channels })
        }
    }

    fn current_default_device_id(&self) -> Option<String> {
        unsafe {
            let endpoint = self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            endpoint_id(&endpoint).ok()
        }
    }

    fn write(&self, pcm: &[f32]) -> windows::core::Result<()> {
        let channels = usize::from(self.channels);
        unsafe {
            let frames = ((pcm.len() / channels) as u32)
                .min(self.capacity.saturating_sub(self.client.GetCurrentPadding()?));
            if frames == 0 { return Ok(()); }
            let output = self.render.GetBuffer(frames)?;
            ptr::copy_nonoverlapping(pcm.as_ptr().cast::<u8>(), output, frames as usize * channels * std::mem::size_of::<f32>());
            self.render.ReleaseBuffer(frames, 0)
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
}
