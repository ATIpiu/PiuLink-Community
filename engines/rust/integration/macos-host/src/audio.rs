//! Session-owned Opus audio over the encrypted GameStream wire.
use crate::{media_udp::Endpoint, portable_audio_packet::Packetizer};
#[cfg(test)]
use crate::{audio_sender, media_crypto, portable_audio_packet::{CIPHER_BYTES, DATAGRAM_BYTES, REPAIR_BYTES, RTP_BYTES}};
use anyhow::{ensure, Context, Result};
use std::{
    borrow::Cow,
    io::{BufReader, Read},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

mod headless_tone;
mod opus;

const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(10);
const SILENCE_FADE_FRAMES: usize = 16;

fn silence_timeout(packet_ms: u32) -> Duration {
    let period = Duration::from_millis(u64::from(packet_ms.max(5)));
    // CoreAudio IO callbacks arrive every 10.67-21.33 ms; keep a 60 ms floor so 5 ms LAN
    // packets never inject premature silence frames into live audio.
    (period + period / 2).max(Duration::from_millis(60))
}

/// Generates a silence frame whose first `min(16, frames)` frames linearly fade
/// out from the last residual sample per channel, then fills the remainder with zeros.
fn fill_fade_out_silence(pcm: &mut [f32], channels: usize, last_sample: &[f32]) {
    pcm.fill(0.0);
    if channels == 0 || last_sample.len() < channels {
        return;
    }
    let total_frames = pcm.len() / channels;
    let fade_frames = total_frames.min(SILENCE_FADE_FRAMES);
    if fade_frames == 0 {
        return;
    }
    let denom = fade_frames as f32;
    for frame in 0..fade_frames {
        let gain = 1.0 - (frame as f32 + 1.0) / denom;
        let base = frame * channels;
        for ch in 0..channels {
            pcm[base + ch] = last_sample[ch] * gain;
        }
    }
}

pub(crate) struct Audio {
    cancelled: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub(crate) enum AudioInput {
    SystemCapture(PathBuf),
    HeadlessTone,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Layout {
    Stereo,
    Surround51,
    Surround71,
}

impl Layout {
    pub(crate) fn channels(self) -> usize {
        match self {
            Self::Stereo => 2,
            Self::Surround51 => 6,
            Self::Surround71 => 8,
        }
    }

    fn streams(self) -> (i32, i32) {
        match self {
            Self::Stereo => (1, 1),
            Self::Surround51 => (4, 2),
            Self::Surround71 => (5, 3),
        }
    }

    fn bitrate(self) -> u32 {
        // Whole bytes per millisecond keep the encrypted FEC shards uniform.
        match self {
            Self::Stereo => 128_000,
            Self::Surround51 => 256_000,
            Self::Surround71 => 448_000,
        }
    }

    pub(crate) fn negotiate(channels: i64, mask: i64, supported: usize) -> Option<Self> {
        match (channels, mask) {
            (2, _) => Some(Self::Stereo),
            (6, 0x003f) if supported >= 6 => Some(Self::Surround51),
            (8, 0x063f) if supported >= 8 => Some(Self::Surround71),
            _ => None,
        }
    }

    pub(crate) fn describe(supported: usize, sdp: &mut String) {
        // The normal-quality Moonlight decoder moves the last mapping to its LFE slot.
        if supported >= 6 {
            sdp.push_str("a=fmtp:97 surround-params=642012453\n");
        }
        if supported >= 8 {
            sdp.push_str("a=fmtp:97 surround-params=85301245673\n");
        }
    }
}

fn opus_library() -> Option<PathBuf> {
    let path = std::env::current_exe()
        .ok()?
        .with_file_name("libPiuLinkOpus.dylib");
    path.is_file().then_some(path)
}

pub(crate) fn supported_channels(capture: &Path, headless: bool) -> usize {
    if opus_library().is_none() {
        return 2;
    }
    if headless {
        return 8;
    }
    let mut child = match Command::new(capture.with_file_name("PiuLinkAudioCapture"))
        .arg("--surround-capabilities")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!("Surround capability probe unavailable (falling back to stereo): {error}");
            return 2;
        }
    };
    let deadline = Instant::now() + Duration::from_millis(800);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => {
                return child
                    .wait_with_output()
                    .ok()
                    .and_then(|output| {
                        std::str::from_utf8(&output.stdout)
                            .ok()?
                            .trim()
                            .parse()
                            .ok()
                    })
                    .filter(|value| matches!(value, 6 | 8))
                    .unwrap_or(2)
            }
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    2
}

impl Audio {
    pub(crate) fn start(
        input: AudioInput,
        endpoint: Endpoint,
        key: [u8; 16],
        key_id: u32,
        packet_ms: u32,
        layout: Layout,
        mute_local: bool,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        if let AudioInput::SystemCapture(helper) = &input {
            ensure!(
                helper.is_file(),
                "macOS system audio capture helper is missing"
            );
        }
        let mut packetizer = Packetizer::new(key, key_id, packet_ms, layout.bitrate())?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let running = cancelled.clone();
        let worker = thread::Builder::new()
            .name("piulink-macos-audio".into())
            .spawn(move || {
                let active = || !running.load(Ordering::Acquire) && !stop.load(Ordering::Acquire);
                let result = (|| -> Result<()> {
                    let deadline = Instant::now() + ENDPOINT_TIMEOUT;
                    let mut target = None;
                    while active() {
                        if let Some(found) = endpoint.wait(Duration::from_millis(40))? {
                            target = Some(found);
                            break;
                        }
                        ensure!(Instant::now() < deadline, "no authenticated audio endpoint");
                    }
                    let Some(target) = target else {
                        return Ok(());
                    };
                    let mut backoff = Duration::from_millis(250);
                    let mut surround_failures = 0u32;
                    let mut consecutive_failures = 0u32;
                    let mut surround_fallback_silence = false;
                    while active() {
                        let started = Instant::now();
                        match transmit(
                            input.clone(),
                            &endpoint,
                            target,
                            &mut packetizer,
                            layout,
                            mute_local,
                            surround_fallback_silence,
                            &active,
                        ) {
                            Ok(()) => return Ok(()),
                            Err(error) => {
                                if !active() {
                                    return Ok(());
                                }
                                if layout != Layout::Stereo && !surround_fallback_silence {
                                    surround_failures = surround_failures.saturating_add(1);
                                    if surround_failures >= 2 {
                                        eprintln!(
                                            "Surround audio tap failed repeatedly ({error:#}); falling back to continuous silence frames to avoid restart loop"
                                        );
                                        surround_fallback_silence = true;
                                        continue;
                                    }
                                }
                                if started.elapsed() >= Duration::from_secs(5) {
                                    backoff = Duration::from_millis(250);
                                    surround_failures = 0;
                                    consecutive_failures = 0;
                                }
                                consecutive_failures = consecutive_failures.saturating_add(1);
                                if consecutive_failures <= 3 {
                                    eprintln!("Stream audio capture interrupted (retrying): {error:#}");
                                } else if consecutive_failures == 4 {
                                    eprintln!(
                                        "Stream audio capture repeatedly unavailable ({error:#}); suppressing further retry logs until recovery"
                                    );
                                }
                                let wake_at = Instant::now() + backoff;
                                while active() && Instant::now() < wake_at {
                                    thread::sleep(Duration::from_millis(40));
                                }
                                backoff = (backoff * 2).min(Duration::from_secs(10));
                            }
                        }
                    }
                    Ok(())
                })();
                if let Err(error) = result {
                    eprintln!("Stream audio stopped: {error:#}");
                }
            })?;
        Ok(Self {
            cancelled,
            worker: Some(worker),
        })
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

fn transmit(
    input: AudioInput,
    endpoint: &Endpoint,
    target: SocketAddr,
    packetizer: &mut Packetizer,
    layout: Layout,
    mute_local: bool,
    surround_fallback_silence: bool,
    active: &impl Fn() -> bool,
) -> Result<()> {
    let mut source = if layout == Layout::Stereo {
        match input {
            AudioInput::SystemCapture(helper) => {
                let ms = packetizer.milliseconds.to_string();
                let mut args: Vec<&str> = vec!["--packet-ms", &ms];
                if mute_local {
                    args.push("--mute-local");
                }
                Source::Capture(Capture::start(
                    &helper,
                    &args,
                    packetizer.opus_bytes,
                    true,
                )?)
            }
            AudioInput::HeadlessTone => Source::Tone(headless_tone::Tone::new(
                packetizer.milliseconds,
                packetizer.opus_bytes,
            )?),
        }
    } else {
        let path = opus_library().context("packaged libopus is missing")?;
        let encoder = opus::Encoder::open(
            &path,
            layout,
            packetizer.milliseconds,
            packetizer.opus_bytes,
        )?;
        let samples = packetizer.milliseconds as usize * 48 * layout.channels();
        let (capture, silent) = if surround_fallback_silence {
            (None, true)
        } else {
            match input {
                AudioInput::SystemCapture(helper) => {
                    let ch = layout.channels().to_string();
                    let mut args: Vec<&str> = vec!["--surround-pcm", &ch];
                    if mute_local {
                        args.push("--mute-local");
                    }
                    match Capture::start(
                        &helper,
                        &args,
                        samples * 4,
                        false,
                    ) {
                        Ok(cap) => (Some(cap), false),
                        Err(error) => {
                            eprintln!(
                                "Surround tap capture unavailable ({error:#}); falling back to continuous silence frames"
                            );
                            (None, true)
                        }
                    }
                }
                AudioInput::HeadlessTone => (None, false),
            }
        };
        let channels = layout.channels();
        Source::Surround {
            capture,
            encoder,
            pcm: vec![0.0; samples],
            last_sample: vec![0.0; channels],
            layout,
            phase: 0,
            silent,
            faded_to_silence: true,
        }
    };
    crate::promote_realtime_thread();
    let paced = matches!(
        source,
        Source::Tone(_) | Source::Surround { capture: None, .. }
    );
    let period = Duration::from_millis(u64::from(packetizer.milliseconds.max(5)));
    let keepalive_threshold = silence_timeout(packetizer.milliseconds);
    let mut last_packet_at = Instant::now();
    let mut next = Instant::now();
    while active() {
        let wait_timeout = if paced {
            period
        } else {
            period.min(keepalive_threshold)
        };
        let elapsed_since_packet = last_packet_at.elapsed();
        let force_silence = !paced && elapsed_since_packet >= keepalive_threshold;
        let maybe_packet = if force_silence {
            match source.silence_packet()? {
                Some(silence) => Some(silence),
                None => source.packet(wait_timeout)?,
            }
        } else {
            source.packet(wait_timeout)?
        };
        let Some(packet) = maybe_packet else {
            if !paced && last_packet_at.elapsed() >= keepalive_threshold {
                if let Some(silence) = source.silence_packet()? {
                    for datagram in packetizer.packetize(&silence)? {
                        match endpoint.socket().send_to(&datagram, target) {
                            Ok(_) => {}
                            Err(error) if crate::control::is_transient_udp_error(&error) => {}
                            Err(error) => return Err(error.into()),
                        }
                    }
                    last_packet_at = Instant::now()
                        .checked_sub(keepalive_threshold.saturating_sub(period))
                        .unwrap_or_else(Instant::now);
                }
            }
            continue;
        };
        if !force_silence {
            last_packet_at = Instant::now();
        } else {
            last_packet_at = Instant::now()
                .checked_sub(keepalive_threshold.saturating_sub(period))
                .unwrap_or_else(Instant::now);
        }
        if paced {
            while active() {
                let delay = next.saturating_duration_since(Instant::now());
                if delay.is_zero() {
                    break;
                }
                thread::park_timeout(delay);
            }
        }
        if !active() {
            break;
        }
        for datagram in packetizer.packetize(&packet)? {
            match endpoint.socket().send_to(&datagram, target) {
                Ok(_) => {}
                Err(error) if crate::control::is_transient_udp_error(&error) => {}
                Err(error) => return Err(error.into()),
            }
        }
        if paced {
            let now = Instant::now();
            next += period;
            if next <= now {
                next = now + period;
            }
        }
    }
    Ok(())
}

enum Source {
    Capture(Capture),
    Tone(headless_tone::Tone),
    Surround {
        capture: Option<Capture>,
        encoder: opus::Encoder,
        pcm: Vec<f32>,
        last_sample: Vec<f32>,
        layout: Layout,
        phase: u32,
        silent: bool,
        faded_to_silence: bool,
    },
}

impl Source {
    fn packet(&mut self, timeout: Duration) -> Result<Option<Cow<'_, [u8]>>> {
        match self {
            Self::Capture(capture) => capture
                .packet(timeout)
                .map(|packet| packet.map(Cow::Owned)),
            Self::Tone(tone) => Ok(Some(Cow::Borrowed(tone.packet()))),
            Self::Surround {
                capture,
                encoder,
                pcm,
                last_sample,
                layout,
                phase,
                silent,
                faded_to_silence,
            } => {
                if let Some(capture) = capture {
                    let Some(bytes) = capture.packet(timeout)? else {
                        return Ok(None);
                    };
                    for (sample, value) in pcm.iter_mut().zip(bytes.chunks_exact(4)) {
                        *sample = f32::from_le_bytes(value.try_into().unwrap());
                        if !sample.is_finite() {
                            *sample = 0.0;
                        }
                    }
                    let ch = layout.channels();
                    if pcm.len() >= ch {
                        last_sample.copy_from_slice(&pcm[pcm.len() - ch..]);
                    }
                    *faded_to_silence = false;
                } else if *silent {
                    pcm.fill(0.0);
                    *faded_to_silence = true;
                } else {
                    headless_tone::surround_pcm(pcm, layout.channels(), phase);
                    *faded_to_silence = false;
                }
                Ok(Some(Cow::Borrowed(encoder.encode(pcm)?)))
            }
        }
    }

    fn silence_packet(&mut self) -> Result<Option<Cow<'_, [u8]>>> {
        match self {
            // Stereo SCStream silence keepalive with 16-frame fade-out is generated
            // inside AudioCapture.swift where raw Float32 PCM is available.
            Self::Capture(_) | Self::Tone(_) => Ok(None),
            Self::Surround {
                encoder,
                pcm,
                last_sample,
                layout,
                faded_to_silence,
                ..
            } => {
                if !*faded_to_silence {
                    fill_fade_out_silence(pcm, layout.channels(), last_sample);
                    last_sample.fill(0.0);
                    *faded_to_silence = true;
                } else {
                    pcm.fill(0.0);
                }
                Ok(Some(Cow::Borrowed(encoder.encode(pcm)?)))
            }
        }
    }
}

struct Capture {
    child: Child,
    _stdin: Option<std::process::ChildStdin>,
    frames: Option<mpsc::Receiver<Result<Vec<u8>>>>,
    reader: Option<JoinHandle<()>>,
}

fn parse_audio_sink(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn configured_audio_sink() -> Option<String> {
    parse_audio_sink(std::env::var("PIULINK_AUDIO_SINK").ok().as_deref())
}

impl Capture {
    fn start(helper: &Path, arguments: &[&str], bytes: usize, framed: bool) -> Result<Self> {
        let mut command = Command::new(helper);
        command
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(sink) = configured_audio_sink() {
            eprintln!("Stream audio capture using configured PIULINK_AUDIO_SINK={sink}");
            command.env("PIULINK_AUDIO_SINK", sink);
        }
        let mut child = command
            .spawn()
            .context("launch system audio capture")?;
        let _stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("piped audio stdout");
        let (sender, frames) = mpsc::sync_channel(16);
        let reader = thread::Builder::new()
            .name("piulink-macos-opus".into())
            .spawn(move || {
                let mut stdout = BufReader::new(stdout);
                loop {
                    let packet = if framed {
                        read_packet(&mut stdout, bytes)
                    } else {
                        let mut data = vec![0; bytes];
                        stdout
                            .read_exact(&mut data)
                            .context("read multichannel PCM")
                            .map(|()| data)
                    };
                    let failed = packet.is_err();
                    if sender.send(packet).is_err() || failed {
                        break;
                    }
                }
            });
        let reader = match reader {
            Ok(reader) => reader,
            Err(error) => {
                drop(_stdin);
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.into());
            }
        };
        Ok(Self {
            child,
            _stdin,
            frames: Some(frames),
            reader: Some(reader),
        })
    }

    fn packet(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>> {
        match self.frames.as_ref().unwrap().recv_timeout(timeout) {
            Ok(packet) => packet.map(Some),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let status = self.child.try_wait()?;
                anyhow::bail!(
                    "audio capture ended{}",
                    status
                        .map(|status| format!(" with {status}"))
                        .unwrap_or_default()
                );
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Close both sides before joining, whether capture waits for the next
        // PCM buffer or its reader is blocked by a full queue.
        drop(self.frames.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn read_packet(input: &mut impl Read, bytes: usize) -> Result<Vec<u8>> {
    let mut prefix = [0; 4];
    input
        .read_exact(&mut prefix)
        .context("read Opus packet length")?;
    ensure!(
        u32::from_be_bytes(prefix) as usize == bytes,
        "unexpected Opus packet size"
    );
    let mut packet = vec![0; bytes];
    input.read_exact(&mut packet).context("read Opus packet")?;
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surround_requires_the_advertised_speaker_mask_and_equal_size_fec_shards() {
        let mut sdp = String::new();
        Layout::describe(2, &mut sdp);
        assert!(sdp.is_empty());
        Layout::describe(8, &mut sdp);
        assert_eq!(sdp, "a=fmtp:97 surround-params=642012453\na=fmtp:97 surround-params=85301245673\n");
        assert_eq!(Layout::negotiate(8, 0x3f, 8), None);
        assert_eq!(Layout::negotiate(8, 0x63f, 6), None);
        assert_eq!(Layout::negotiate(6, 0x3f, 8), Some(Layout::Surround51));
        let surround = Packetizer::new([0; 16], 1, 20, Layout::Surround71.bitrate()).unwrap();
        assert_eq!(surround.opus_bytes, 1120);
        assert!(surround.opus_bytes < CIPHER_BYTES);
    }

    #[test]
    fn headless_tone_uses_the_same_authenticated_udp_audio_path() -> Result<()> {
        use crate::media_udp::MediaUdp;
        use std::net::UdpSocket;

        let bind: SocketAddr = "127.0.0.1:0".parse()?;
        let receiver = UdpSocket::bind(bind)?;
        receiver.set_read_timeout(Some(Duration::from_secs(2)))?;
        let cookie = b"audio-fixture-01";
        let endpoint = MediaUdp::default().subscribe(bind, bind.into(), *cookie, false)?;
        let host = endpoint.socket().local_addr()?;
        let key = [7; 16];
        let key_id = 13;
        let duration = 5;
        let _audio = Audio::start(
            AudioInput::HeadlessTone,
            endpoint,
            key,
            key_id,
            duration,
            Layout::Stereo,
            false,
            Arc::new(AtomicBool::new(false)),
        )?;
        let mut ping = [0; 20];
        ping[..cookie.len()].copy_from_slice(cookie);
        receiver.send_to(&ping, host)?;
        let mut fixture = headless_tone::Tone::new(duration, 80)?;
        let mut buffer = [0; DATAGRAM_BYTES];
        for sequence in 0..4u16 {
            let (size, from) = receiver.recv_from(&mut buffer)?;
            assert_eq!(from, host);
            assert_eq!(&buffer[..2], &[0x80, 97]);
            assert_eq!(&buffer[2..4], &sequence.to_be_bytes());
            assert_eq!(
                &buffer[4..8],
                &(u32::from(sequence) * duration).to_be_bytes()
            );
            let encrypted = &buffer[RTP_BYTES..size];
            let mut iv = [0; 16];
            audio_sender::pl_audio_iv(&mut iv, key_id, sequence);
            let mut clear = [0; CIPHER_BYTES];
            let bytes = unsafe {
                media_crypto::pl_opus_crypt(
                    key.as_ptr(),
                    key.len(),
                    iv.as_ptr(),
                    false,
                    encrypted.as_ptr(),
                    encrypted.len(),
                    clear.as_mut_ptr(),
                    clear.len(),
                )
            };
            assert_eq!(bytes, 80);
            assert_eq!(&clear[..bytes as usize], fixture.packet());
        }
        for repair in 0..2 {
            let (size, from) = receiver.recv_from(&mut buffer)?;
            assert_eq!(from, host);
            assert_eq!(&buffer[..2], &[0x80, 127]);
            assert_eq!(&buffer[12..16], &[repair, 97, 0, 0]);
            assert_eq!(size, REPAIR_BYTES + 96);
        }
        Ok(())
    }

    #[test]
    fn encrypted_opus_data_and_repair_use_matching_shard_sizes() {
        let key = [8; 16];
        let mut packetizer = Packetizer::new(key, 99, 5, Layout::Stereo.bitrate()).unwrap();
        for sequence in 0..4u16 {
            let opus = vec![sequence as u8; 80];
            let datagrams = packetizer.packetize(&opus).unwrap();
            assert_eq!(datagrams.len(), if sequence == 3 { 3 } else { 1 });
            let encrypted = &datagrams[0][RTP_BYTES..];
            let mut iv = [0; 16];
            audio_sender::pl_audio_iv(&mut iv, 99, sequence);
            let mut clear = [0; CIPHER_BYTES];
            let bytes = unsafe {
                media_crypto::pl_opus_crypt(
                    key.as_ptr(),
                    key.len(),
                    iv.as_ptr(),
                    false,
                    encrypted.as_ptr(),
                    encrypted.len(),
                    clear.as_mut_ptr(),
                    clear.len(),
                )
            };
            assert_eq!(&clear[..bytes as usize], opus);
            assert_eq!(&datagrams[0][..4], &[128, 97, 0, sequence as u8]);
            for (index, repair) in datagrams[1..].iter().enumerate() {
                assert_eq!(repair.len(), REPAIR_BYTES + encrypted.len());
                assert_eq!(&repair[12..16], &[index as u8, 97, 0, 0]);
            }
        }
    }

    #[test]
    fn framed_opus_reader_rejects_bad_lengths_and_short_payloads() {
        assert_eq!(read_packet(&mut &b"\0\0\0\x02ab"[..], 2).unwrap(), b"ab");
        assert!(read_packet(&mut &b"\0\0\0\x03ab"[..], 2).is_err());
        assert!(read_packet(&mut &b"\0\0\0\x02a"[..], 2).is_err());
    }

    #[test]
    fn parse_audio_sink_ignores_empty_and_default() {
        assert_eq!(parse_audio_sink(None), None);
        assert_eq!(parse_audio_sink(Some("")), None);
        assert_eq!(parse_audio_sink(Some("   ")), None);
        assert_eq!(parse_audio_sink(Some("default")), None);
        assert_eq!(parse_audio_sink(Some("DEFAULT")), None);
        assert_eq!(
            parse_audio_sink(Some("  BlackHole 2ch  ")),
            Some("BlackHole 2ch".to_owned())
        );
    }

    #[test]
    fn silence_fade_out_ramps_16_frames_then_zeros() {
        let mut pcm = vec![1.0f32; 2 * 40];
        let last = [0.8f32, -0.4f32];
        fill_fade_out_silence(&mut pcm, 2, &last);
        assert!(pcm[0] < 0.8 && pcm[0] > 0.7);
        assert!(pcm[1] > -0.4 && pcm[1] < -0.35);
        // Frame 15 (16th frame) reaches 0.0
        assert_eq!(pcm[15 * 2], 0.0);
        assert_eq!(pcm[15 * 2 + 1], 0.0);
        // Remaining frames are strictly 0.0
        assert!(pcm[16 * 2..].iter().all(|&s| s == 0.0));
        assert_eq!(silence_timeout(5), Duration::from_millis(60));
        assert_eq!(silence_timeout(20), Duration::from_millis(60));
        assert_eq!(silence_timeout(60), Duration::from_millis(90));
    }

    #[test]
    fn silent_capture_blocks_instead_of_busy_spinning() -> Result<()> {
        let root = tempfile::tempdir()?;
        let helper = root.path().join("silent-helper");
        std::fs::write(&helper, "#!/bin/sh\nIFS= read -r ignored\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700))?;
        }
        let mut source = Source::Capture(Capture::start(&helper, &["--packet-ms", "20"], 80, true)?);
        let period = Duration::from_millis(20);
        // Stereo capture delegates fade-out silence to AudioCapture.swift, so silence_packet() is None;
        // fallback must still wait in source.packet(period) rather than busy-spinning.
        assert!(source.silence_packet()?.is_none());
        let started = Instant::now();
        assert!(source.packet(period)?.is_none());
        assert!(
            started.elapsed() >= Duration::from_millis(12),
            "expected blocking wait on silent capture, elapsed={:?}",
            started.elapsed()
        );
        Ok(())
    }
}
