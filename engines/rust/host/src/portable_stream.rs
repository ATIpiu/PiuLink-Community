use crate::{
    announce, keyboard,
    listener::HostAddress,
    media_udp::{Endpoint, MediaUdp},
    platform::{HostPlatformBackend, InputSink, VideoCaptureRequest, VideoCodec},
    portable_access_unit::AccessUnits,
    portable_audio_packet,
    portable_control::Control,
    portable_host::{is_transient_udp_send_error, UdpVideoPacer},
    portable_video::{Codec, Packetizer},
    rtsp_setup_target::SetupChannel,
};
use anyhow::{ensure, Context, Result};
use rand::{rngs::OsRng, RngCore};
use std::{
    collections::BTreeSet,
    io::{self, Read},
    net::SocketAddr,
    process::{Child, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

const RTSP_DESCRIBE_SDP: &str = "a=x-ss-general.featureFlags:0\n\
a=x-ss-general.encryptionSupported:7\n\
a=x-ss-general.encryptionRequested:7\n\
a=fmtp:97 surround-params=642014235\n\
a=fmtp:97 surround-params=85301623457\n\
sprop-parameter-sets=AAAAAU\n";

struct Input {
    sink: Box<dyn InputSink>,
    keys: BTreeSet<u16>,
    buttons: BTreeSet<u8>,
    scroll: i32,
    hscroll: i32,
}

impl Drop for Input {
    fn drop(&mut self) {
        for &key in &self.keys {
            self.sink.key_event(key, false);
        }
        for &button in &self.buttons {
            self.sink.mouse_button(false, button);
        }
    }
}

impl Input {
    fn handle(&mut self, body: &[u8]) -> bool {
        let Some(len_bytes) = body.get(..4).and_then(|s| <[u8; 4]>::try_from(s).ok()) else {
            return false;
        };
        let Some(kind_bytes) = body.get(4..8).and_then(|s| <[u8; 4]>::try_from(s).ok()) else {
            return false;
        };
        if u32::from_be_bytes(len_bytes) as usize != body.len() - 4 {
            return false;
        }
        let kind = u32::from_le_bytes(kind_bytes);
        let word = |i: usize| i16::from_be_bytes([body[i], body[i + 1]]);
        match (kind, body.len()) {
            (3 | 4, 14) => {
                let Ok(packet) = <[u8; 14]>::try_from(body) else {
                    return false;
                };
                let mut key = keyboard::Key {
                    code: 0,
                    release: false,
                    flags: 0,
                    modifiers: 0,
                };
                if !keyboard::pl_read_key(&packet, &mut key) {
                    return false;
                }
                let code = u16::from(key.code);
                if key.release {
                    self.keys.remove(&code);
                } else {
                    self.keys.insert(code);
                }
                self.sink.key_event(code, !key.release);
            }
            (5, 18) if word(14) > 0 && word(16) > 0 => {
                self.sink
                    .mouse_move_abs(word(8), word(10), word(14), word(16))
            }
            (7, 12) => self.sink.mouse_move_rel(word(8), word(10)),
            (8 | 9, 9) if (1..=5).contains(&body[8]) => {
                if kind == 8 {
                    self.buttons.insert(body[8]);
                } else {
                    self.buttons.remove(&body[8]);
                }
                self.sink.mouse_button(kind == 8, body[8]);
            }
            (0x17, len) if len > 8 => {
                let Ok(text) = std::str::from_utf8(&body[8..]) else { return false };
                if self.keys.iter().any(|key| matches!(*key, 0x10..=0x12 | 0x5b..=0x5c | 0xa0..=0xa5)) {
                    return false;
                }
                return self.sink.input_text(text);
            }
            (0x5500_0001, 10) => {
                self.hscroll += i32::from(word(8));
                let clicks = self.hscroll / 120;
                self.hscroll %= 120;
                if clicks != 0 {
                    self.sink.mouse_scroll_horizontal(clicks as i16);
                }
            }
            (10, 14) => {
                self.scroll += i32::from(word(8));
                let clicks = self.scroll / 120;
                self.scroll %= 120;
                if clicks != 0 {
                    self.sink.mouse_scroll(clicks as i16);
                }
            }
            _ => return false,
        }
        true
    }
}

pub(super) struct PortableStream {
    pub(super) stopped: Arc<AtomicBool>,
    client: HostAddress,
    pub(super) key: [u8; 16],
    key_id: u32,
    ping: String,
    token: u32,
    session: String,
    described: bool,
    channels: u8,
    offer: Option<announce::Offer>,
    last_request: Option<u32>,
    next_reply: u32,
    video: Option<Endpoint>,
    audio: Option<Endpoint>,
    control: Arc<Control>,
    input_sender: mpsc::Sender<Box<dyn InputSink>>,
    started: bool,
    workers: Vec<thread::JoinHandle<()>>,
}

impl PortableStream {
    pub(super) fn new(
        network: &MediaUdp,
        local: SocketAddr,
        peer: SocketAddr,
        base: u16,
        key: [u8; 16],
        key_id: u32,
    ) -> Result<Self> {
        let stopped = Arc::new(AtomicBool::new(false));
        let local = HostAddress::from(local);
        let client = HostAddress::from(peer);
        let ping = format!("{:016X}", OsRng.next_u64());
        let cookie = ping.as_bytes().try_into()?;
        let token = OsRng.next_u32();
        // Each session advertises these concrete bound endpoints via SETUP.
        let video = network.subscribe(local.with_port(base + 9), client, cookie, true)?;
        let audio = network.subscribe(local.with_port(base + 11), client, cookie, false)?;
        let (input_sender, input_receiver) = mpsc::channel();
        let control = Arc::new(Control::start_with_input(
            local.with_port(base + 10),
            client,
            token,
            key,
            stopped.clone(),
            Default::default(),
            move || {
                let mut input: Option<Input> = None;
                #[cfg(target_os = "linux")]
                let mut gamepad = crate::platform::linux::gamepad_handler();
                Ok(move |_sequence, packet: &[u8]| {
                    #[cfg(target_os = "linux")]
                    if gamepad(_sequence, packet) { return Ok(true); }
                    if input.is_none() {
                        input = input_receiver.try_recv().ok().map(|sink| Input {
                            sink,
                            keys: BTreeSet::new(),
                            buttons: BTreeSet::new(),
                            scroll: 0,
                            hscroll: 0,
                        });
                    }
                    Ok(input.as_mut().is_some_and(|input| input.handle(packet)))
                })
            },
        )?);
        Ok(Self {
            stopped,
            client,
            key,
            key_id,
            ping,
            token,
            session: format!("{:016X}", OsRng.next_u64()),
            described: false,
            channels: 0,
            offer: None,
            last_request: None,
            next_reply: 1,
            video: Some(video),
            audio: Some(audio),
            control,
            input_sender,
            started: false,
            workers: Vec::new(),
        })
    }

    pub(super) fn control(&self) -> Arc<Control> {
        Arc::clone(&self.control)
    }

    pub(super) fn shutdown(&mut self) {
        self.stopped.store(true, Ordering::Release);
        self.control.stop();
        self.video.take();
        self.audio.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }

    pub(super) fn permits(&self, peer: SocketAddr) -> bool {
        self.client == HostAddress::from(peer) && !self.stopped.load(Ordering::Acquire)
    }

    pub(super) fn request(
        &mut self,
        sequence: u32,
        text: &str,
        platform: &dyn HostPlatformBackend,
    ) -> Result<(u32, String)> {
        ensure!(
            self.last_request.is_none_or(|last| sequence > last),
            "stale RTSP request"
        );
        self.last_request = Some(sequence);
        let reply = self.next_reply;
        self.next_reply = reply.checked_add(1).context("RTSP sequence exhausted")?;
        let (headers, body) = text
            .split_once("\r\n\r\n")
            .context("missing RTSP header terminator")?;
        let mut lines = headers.lines();
        let mut line = lines
            .next()
            .context("missing RTSP method")?
            .split_ascii_whitespace();
        let method = line.next().context("missing RTSP method")?;
        let target = line.next().context("missing RTSP target")?;
        ensure!(
            line.next() == Some("RTSP/1.0") && line.next().is_none(),
            "invalid RTSP request line"
        );
        let mut cseq = None;
        for header in lines {
            let (k, v) = header.split_once(':').context("invalid RTSP header")?;
            if k.eq_ignore_ascii_case("CSeq") {
                cseq = Some(v.trim().parse::<u32>()?);
            }
            if k.eq_ignore_ascii_case("Session") {
                ensure!(
                    v.trim().split(';').next() == Some(&self.session),
                    "wrong RTSP session"
                );
            }
        }
        let cseq = cseq.context("missing RTSP CSeq")?;
        let mut extra = String::new();
        let mut response_body = String::new();
        let status = match method {
            "OPTIONS" => 200,
            "DESCRIBE" => {
                self.described = true;
                response_body.push_str(RTSP_DESCRIBE_SDP);
                extra.push_str("Content-Type: application/sdp\r\n");
                200
            }
            "SETUP" if self.described && !self.started => {
                let channel = match SetupChannel::from_target(target.as_bytes()) {
                    Some(SetupChannel::Video) => Some((
                        2,
                        self.video
                            .as_ref()
                            .context("video socket missing")?
                            .socket()
                            .local_addr()?
                            .port(),
                        format!("X-SS-Ping-Payload: {}", self.ping),
                    )),
                    Some(SetupChannel::Audio) => Some((
                        1,
                        self.audio
                            .as_ref()
                            .context("audio socket missing")?
                            .socket()
                            .local_addr()?
                            .port(),
                        format!("X-SS-Ping-Payload: {}", self.ping),
                    )),
                    Some(SetupChannel::Control) => Some((
                        4,
                        self.control.local_addr().port(),
                        format!("X-SS-Connect-Data: {}", self.token),
                    )),
                    None => None,
                };
                if let Some((bit, port, info)) = channel {
                    self.channels |= bit;
                    extra = format!(
                        "Session: {};timeout = 90\r\nTransport: server_port={port}\r\n{info}\r\n",
                        self.session
                    );
                    200
                } else {
                    404
                }
            }
            "ANNOUNCE" if self.channels == 7 && !self.started => {
                self.offer = announce::parse(body.as_bytes()).filter(|o| {
                    let encryption = o.encryption | if o.nv_flags & 0x20 != 0 { 4 } else { 0 };
                    encryption & 7 == 7
                        && o.control == 13
                        && o.hdr == 0
                        && o.chroma == 0
                        && matches!(o.codec, 0 | 1)
                        && matches!(o.channels, 2 | 6 | 8)
                        && matches!(o.packet_duration, 5 | 10 | 20)
                        && (256..=1472).contains(&o.packet_size)
                        && (0..=255).contains(&o.fec_min)
                        && (64..=8192).contains(&o.width)
                        && (64..=8192).contains(&o.height)
                        && o.width % 2 == 0
                        && o.height % 2 == 0
                        && (1..=360).contains(&o.fps)
                        && (1..=500_000).contains(&o.bitrate)
                });
                if self.offer.is_some() {
                    200
                } else {
                    461
                }
            }
            "PLAY" if self.offer.is_some() && !self.started => {
                self.started = true;
                if let Err(error) = self.play(platform) {
                    eprintln!("PiuLink media initialization failed: {error:#}");
                    self.stopped.store(true, Ordering::Release);
                    500
                } else {
                    self.control.activate(false);
                    200
                }
            }
            "SETUP" | "ANNOUNCE" | "PLAY" => 455,
            _ => 404,
        };
        extra.push_str(&format!("Content-Length: {}\r\n", response_body.len()));
        let reason = match status {
            200 => "OK",
            404 => "NOT FOUND",
            455 => "METHOD NOT VALID IN THIS STATE",
            461 => "UNSUPPORTED TRANSPORT",
            _ => "INTERNAL SERVER ERROR",
        };
        Ok((
            reply,
            format!("RTSP/1.0 {status} {reason}\r\nCSeq: {cseq}\r\n{extra}\r\n{response_body}"),
        ))
    }

    fn play(&mut self, platform: &dyn HostPlatformBackend) -> Result<()> {
        let offer = self.offer.context("missing ANNOUNCE")?;
        let codec = if offer.codec == 1 {
            VideoCodec::Hevc
        } else {
            VideoCodec::H264
        };
        let mut video = Packetizer::with_codec(
            &self.key,
            offer.packet_size as usize,
            20,
            offer.fec_min as u32,
            if offer.codec == 1 {
                Codec::Hevc
            } else {
                Codec::Avc
            },
        )?;
        let audio_channels = offer.channels as u8;
        let audio_bitrate_bps = negotiated_audio_bitrate_bps(audio_channels);
        let audio_frame_bytes =
            48u32 * offer.packet_duration as u32 * u32::from(audio_channels) * 2;
        let mut audio = portable_audio_packet::Packetizer::new(
            self.key,
            self.key_id,
            offer.packet_duration as u32,
            audio_bitrate_bps,
        )?;
        let bitrate_kbps = offer.bitrate as u32;
        #[cfg(target_os = "linux")]
        let bitrate_kbps = bitrate_kbps.min(crate::platform::linux::bitrate_limit());
        let request = VideoCaptureRequest {
            width: offer.width as u32,
            height: offer.height as u32,
            fps: offer.fps as u32,
            bitrate_kbps,
            codec,
            display_id: None,
        };
        self.control.set_encoder_bitrate(bitrate_kbps.max(500));
        #[cfg(target_os = "linux")]
        let capture = {
            let mut live = None;
            let child = ChildGuard::new(platform.spawn_live_video(&request, &mut live)?);
            if let Some(encoder) = live {
                self.control.install_live_encoder(encoder);
            }
            child
        };
        #[cfg(not(target_os = "linux"))]
        let capture = ChildGuard::new(platform.spawn_ffmpeg_annexb(&request)?);
        let ffmpeg = platform.media_helper();
        let monitor =
            std::env::var("PIULINK_AUDIO_MONITOR").unwrap_or_else(|_| "@DEFAULT_MONITOR@".into());
        let mut audio_cmd = Command::new(&ffmpeg);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            audio_cmd.process_group(0);
        }
        audio_cmd.args(["-nostdin", "-loglevel", "error"]);
        if monitor == "anullsrc" {
            // Headless fixtures can request paced silence without accessing the desktop sink.
            audio_cmd.args(["-re", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]);
        } else {
            audio_cmd.args(["-f", "pulse", "-fragment_size", &audio_frame_bytes.to_string(), "-i", &monitor]);
        }
        let capture_audio = audio_cmd
            .args([
                "-map",
                "0:a:0",
                "-ar",
                "48000",
                "-ac",
                &audio_channels.to_string(),
                "-c:a",
                "libopus",
                "-application",
                "lowdelay",
                "-vbr",
                "off",
                "-frame_duration",
                &offer.packet_duration.to_string(),
                "-b:a",
                &format!("{}k", audio_bitrate_bps / 1000),
                "-f",
                "data",
                "-flush_packets",
                "1",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .map(ChildGuard::new)
            .map_err(|err| {
                eprintln!(
                    "[piulink-portable] WARN: audio capture unavailable ({ffmpeg}): {err}; continuing video-only"
                );
                err
            })
            .ok();
        let mut pacer = UdpVideoPacer::new();
        let stop = self.stopped.clone();
        let video_control = Arc::clone(&self.control);
        let mut video_epoch: Option<Instant> = None;
        let mut last_rtp_ticks: Option<u64> = None;
        self.workers.push(start_worker(
            "piulink-linux-video",
            capture,
            self.video.take().context("video socket already consumed")?,
            self.stopped.clone(),
            true,
            move |pipe| {
                let mut units = AccessUnits::new(pipe, codec);
                move || units.next()
            },
            move |endpoint, peer, bytes| {
                #[cfg(target_os = "linux")]
                video_control.video_frame(bytes, matches!(codec, VideoCodec::Hevc));
                // FFmpeg supplies an AUD delimiter for pipe framing. GameStream's
                // keyframe header is derived from the parameter set after it.
                let start = unsafe {
                    crate::annexb::pl_nal_leading(
                        bytes.as_ptr(),
                        bytes.len() as u32,
                        matches!(codec, VideoCodec::Hevc),
                    )
                };
                let picture = &bytes[start as usize..];
                if picture.is_empty() {
                    return Ok(());
                }
                let epoch = *video_epoch.get_or_insert_with(Instant::now);
                let timestamp = next_video_rtp_timestamp(epoch.elapsed(), &mut last_rtp_ticks);
                for packet in video.packetize(picture, timestamp)? {
                    if !pacer
                        .send_packet(&packet, &stop, |data| endpoint.socket().send_to(data, peer))?
                    {
                        break;
                    }
                }
                Ok(())
            },
        )?);
        if let Some(capture_audio) = capture_audio {
            let opus_bytes = audio.opus_bytes;
            let audio_stop = self.stopped.clone();
            self.workers.push(start_worker(
                "piulink-linux-audio",
                capture_audio,
                self.audio.take().context("audio socket already consumed")?,
                self.stopped.clone(),
                false,
                move |mut pipe| {
                    move || {
                        let mut packet = vec![0; opus_bytes];
                        pipe.read_exact(&mut packet)?;
                        Ok(Some(packet))
                    }
                },
                move |endpoint, peer, bytes| {
                    for packet in audio.packetize(bytes)? {
                        send_audio_packet_with_retry(&audio_stop, || {
                            endpoint.socket().send_to(&packet, peer)
                        })?;
                    }
                    Ok(())
                },
            )?);
        }
        self.input_sender
            .send(platform.open_input_sink([offer.width as u32, offer.height as u32]))
            .map_err(|_| anyhow::anyhow!("control channel closed before PLAY"))?;
        Ok(())
    }
}

struct ChildGuard {
    child: Child,
    #[cfg(unix)]
    pgid_leader: bool,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        #[cfg(unix)]
        let pgid_leader = {
            let pid = child.id() as libc::pid_t;
            pid > 0 && unsafe { libc::getpgid(pid) == pid && libc::getpgid(0) != pid }
        };
        Self {
            child,
            #[cfg(unix)]
            pgid_leader,
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        let pgid = self.pgid_leader.then(|| self.child.id() as libc::pid_t);

        #[cfg(unix)]
        if let Some(pid) = pgid {
            if pid > 0 {
                unsafe {
                    let _ = libc::kill(-pid, libc::SIGKILL);
                }
            }
        }

        let _ = self.child.kill();
        let _ = self.child.wait();

        #[cfg(unix)]
        if let Some(pid) = pgid {
            if pid > 0 {
                unsafe {
                    let _ = libc::kill(-pid, libc::SIGKILL);
                }
            }
        }
    }
}

fn negotiated_audio_bitrate_bps(channels: u8) -> u32 {
    match channels {
        6 => 256_000,
        8 => 384_000,
        _ => 128_000,
    }
}

fn next_video_rtp_timestamp(elapsed: Duration, last_ticks: &mut Option<u64>) -> u32 {
    let raw_ticks = ((elapsed.as_nanos() * 90_000) / 1_000_000_000) as u64;
    let ticks = match *last_ticks {
        Some(prev) => raw_ticks.max(prev + 1),
        None => raw_ticks,
    };
    *last_ticks = Some(ticks);
    ticks as u32
}

fn send_audio_packet_with_retry(
    stop: &AtomicBool,
    mut send: impl FnMut() -> io::Result<usize>,
) -> io::Result<()> {
    const MAX_WOULD_BLOCK_RETRIES: usize = 32;
    const MAX_INTERRUPTED_RETRIES: usize = 64;
    let mut would_block = 0usize;
    let mut interrupted = 0usize;
    loop {
        if stop.load(Ordering::Acquire) {
            return Ok(());
        }
        match send() {
            Ok(_) => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {
                interrupted += 1;
                if interrupted >= MAX_INTERRUPTED_RETRIES {
                    return Ok(());
                }
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                would_block += 1;
                if would_block >= MAX_WOULD_BLOCK_RETRIES {
                    return Ok(());
                }
                thread::sleep(Duration::from_micros(150));
            }
            Err(err) if is_transient_udp_send_error(&err) => return Ok(()),
            Err(err) => return Err(err),
        }
    }
}

fn start_worker<F, R, S>(
    name: &str,
    mut child: ChildGuard,
    endpoint: Endpoint,
    stop: Arc<AtomicBool>,
    stop_session_on_exit: bool,
    reader: F,
    mut send: S,
) -> Result<thread::JoinHandle<()>>
where
    F: FnOnce(ChildStdout) -> R + Send + 'static,
    R: FnMut() -> io::Result<Option<Vec<u8>>>,
    S: FnMut(&Endpoint, SocketAddr, &[u8]) -> Result<()> + Send + 'static,
{
    let pipe = child.child.stdout.take().context("missing encoder output")?;
    let channel = if stop_session_on_exit { "video" } else { "audio" };
    let worker = thread::Builder::new().name(name.into()).spawn(move || {
        let result = (|| -> Result<()> {
            let deadline = Instant::now() + Duration::from_secs(10);
            let peer = loop {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                if let Some(peer) = endpoint.wait(Duration::from_millis(40))? {
                    break peer;
                }
                ensure!(Instant::now() < deadline, "media endpoint timeout");
            };
            let (tx, rx) = mpsc::sync_channel(1);
            let read_stop = Arc::clone(&stop);
            let read = thread::Builder::new()
                .name("piulink-encoder-read".into())
                .spawn(move || {
                    let mut next = reader(pipe);
                    while !read_stop.load(Ordering::Acquire) {
                        match next() {
                            Ok(Some(packet)) => {
                                if tx.send(packet).is_err() {
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                })?;
            let mut sent_any_frame = false;
            let transfer = (|| -> Result<()> {
                while !stop.load(Ordering::Acquire) {
                    match rx.recv_timeout(Duration::from_millis(40)) {
                        Ok(bytes) => {
                            send(&endpoint, peer, &bytes)?;
                            if !sent_any_frame {
                                eprintln!("PiuLink {channel}: peer ready, submitted first frame ({} bytes)", bytes.len());
                            }
                            sent_any_frame = true;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            let exit_info = child
                                .child
                                .try_wait()
                                .ok()
                                .flatten()
                                .map(|s| format!("exit={s}"))
                                .unwrap_or_else(|| "still running/EOF".into());
                            if !sent_any_frame {
                                anyhow::bail!(
                                    "encoder initialization failed before first frame ({exit_info})"
                                );
                            }
                            anyhow::bail!("encoder output closed mid-stream ({exit_info})")
                        }
                    }
                }
                Ok(())
            })();
            drop(rx);
            drop(child);
            let _ = read.join();
            transfer
        })();
        if let Err(error) = result {
            eprintln!("PiuLink {channel} stopped: {error:#}");
        }
        if stop_session_on_exit {
            stop.store(true, Ordering::Release);
        }
    })?;
    Ok(worker)
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "requires a private Xvfb desktop with a focused test input"]
fn isolated_linux_utf8_and_horizontal_input() {
    assert_eq!(std::env::var("PIULINK_TEST_XVFB").as_deref(), Ok("1"));
    let mut input = Input {
        sink: crate::platform::linux::LinuxHostBackend.open_input_sink([1024, 600]),
        keys: BTreeSet::new(), buttons: BTreeSet::new(), scroll: 0, hscroll: 0,
    };
    let packet = |kind: u32, payload: &[u8]| {
        let mut bytes = (4 + payload.len() as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(&kind.to_le_bytes());
        bytes.extend_from_slice(payload);
        bytes
    };
    assert!(!input.handle(&packet(0x17, &[0xff])));
    assert!(input.handle(&packet(0x17, "中😀文".as_bytes())));
    assert!(input.handle(&packet(0x5500_0001, &60i16.to_be_bytes())));
    assert_eq!(input.hscroll, 60);
    assert!(input.handle(&packet(0x5500_0001, &60i16.to_be_bytes())));
    assert_eq!(input.hscroll, 0);
}

#[cfg(test)]
mod audio_send_tests {
    use super::*;

    #[test]
    fn audio_send_retries_interrupted_and_would_block() {
        let stop = AtomicBool::new(false);
        let mut attempts = 0usize;
        send_audio_packet_with_retry(&stop, || {
            attempts += 1;
            match attempts {
                1 => Err(io::Error::from(io::ErrorKind::Interrupted)),
                2 => Err(io::Error::from(io::ErrorKind::WouldBlock)),
                _ => Ok(120),
            }
        })
        .unwrap();
        assert_eq!(attempts, 3);
    }

    #[test]
    fn audio_send_ignores_transient_udp_errors() {
        let stop = AtomicBool::new(false);
        for kind in [
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
        ] {
            send_audio_packet_with_retry(&stop, || Err(io::Error::from(kind))).unwrap();
        }
    }

    #[test]
    fn negotiated_audio_bitrate_scales_with_channel_layout() {
        assert_eq!(negotiated_audio_bitrate_bps(2), 128_000);
        assert_eq!(negotiated_audio_bitrate_bps(6), 256_000);
        assert_eq!(negotiated_audio_bitrate_bps(8), 384_000);
    }

    #[test]
    fn rtsp_describe_sdp_uses_gamestream_surround_channel_order() {
        assert!(RTSP_DESCRIBE_SDP.contains("a=fmtp:97 surround-params=642014235\n"));
        assert!(RTSP_DESCRIBE_SDP.contains("a=fmtp:97 surround-params=85301623457\n"));
    }

    #[test]
    fn video_rtp_timestamp_uses_90khz_wall_clock_and_advances_monotonically() {
        let mut last = None;
        assert_eq!(next_video_rtp_timestamp(Duration::ZERO, &mut last), 0);
        // Sub-tick arrival (< 11.1us) still strictly advances RTP timestamp by 1.
        assert_eq!(next_video_rtp_timestamp(Duration::from_micros(2), &mut last), 1);
        // 16.666ms -> 1500 ticks at 90 kHz.
        assert_eq!(
            next_video_rtp_timestamp(Duration::from_nanos(16_666_667), &mut last),
            1500
        );
        // Wraparound across u32::MAX stays strictly monotonic in 32-bit RTP space.
        let mut wrap_last = Some(u64::from(u32::MAX) - 1);
        assert_eq!(next_video_rtp_timestamp(Duration::ZERO, &mut wrap_last), u32::MAX);
        assert_eq!(next_video_rtp_timestamp(Duration::ZERO, &mut wrap_last), 0);
    }
    #[cfg(unix)]
    #[test]
    fn child_guard_kills_process_group_grandchildren_holding_stdout() {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new("/bin/sh");
        cmd.process_group(0)
            .args(["-c", "sleep 60 & sleep 60"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut guard = ChildGuard::new(cmd.spawn().unwrap());
        assert!(guard.pgid_leader);
        let mut stdout = guard.child.stdout.take().unwrap();
        let reader = thread::spawn(move || {
            let mut buf = [0u8; 16];
            stdout.read(&mut buf)
        });
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        drop(guard);
        let read_res = reader.join().unwrap();
        assert_eq!(read_res.unwrap(), 0, "pipe must close on group kill");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "ChildGuard drop + stdout EOF took too long: {:?}",
            started.elapsed()
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
#[path = "tests/portable_session.rs"]
mod tests;

impl Drop for PortableStream {
    fn drop(&mut self) {
        self.shutdown();
    }
}
