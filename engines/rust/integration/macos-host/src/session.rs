use crate::{
    announce,
    applications::{Application, DESKTOP},
    audio::Audio,
    codec_support::CodecSupport,
    control::Control,
    device_access::Channel,
    enrollment::Query,
    listener::HostAddress,
    media_udp::{Endpoint, MediaUdp},
    rtsp_record,
    rtsp_setup_target::SetupChannel,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use piulink_macos_capture::{
    input::Input,
    read_access_unit,
    video::{Codec, Packetizer},
};
use rand::{rngs::OsRng, RngCore};
use serde::Serialize;
use sha2::{Digest, Sha256};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::HashSet,
    io::{self, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const NEGOTIATION_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_RTSP_PAYLOAD: u32 = 65_536;

pub(crate) struct Sessions {
    capture: PathBuf,
    base_port: u16,
    codecs: CodecSupport,
    display: Option<u32>,
    media: MediaUdp,
    registry: Mutex<Registry>,
}

#[derive(Default)]
struct Registry {
    active: Option<Active>,
    last_launch: Option<RetainedLaunch>,
    used_keys: HashSet<[u8; 32]>,
    stopping: bool,
}

struct RetainedLaunch {
    owner: Vec<u8>,
    application: i32,
    resumable: Arc<AtomicBool>,
}

pub(crate) enum LaunchApplication {
    Open(Application),
    Resume(i32),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Preparation {
    pub request: Uuid,
    pub channel: Channel,
    pub display: u32,
}

struct Active {
    id: Uuid,
    owner: Vec<u8>,
    address: IpAddr,
    application: i32,
    mode: Mode,
    preparation: Option<Preparation>,
    streaming: Arc<Mutex<bool>>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

#[derive(Serialize)]
pub(crate) struct SessionInfo {
    id: String,
    address: String,
    width: u32,
    height: u32,
    fps: u32,
    phase: &'static str,
}

impl Active {
    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.worker.join();
    }
}

impl Registry {
    fn reap(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.worker.is_finished())
        {
            if let Some(active) = self.active.take() {
                let _ = active.worker.join();
            }
        }
    }
}

impl Sessions {
    pub(crate) fn new(
        capture: PathBuf,
        base_port: u16,
        codecs: CodecSupport,
        display: Option<u32>,
    ) -> Self {
        Self {
            capture,
            base_port,
            codecs,
            display,
            media: MediaUdp::default(),
            registry: Mutex::default(),
        }
    }

    pub(crate) fn capture_path(&self) -> &Path {
        &self.capture
    }

    pub(crate) fn configured_display(&self) -> Option<u32> {
        self.display
    }

    pub(crate) fn codecs(&self) -> CodecSupport {
        self.codecs
    }

    pub(crate) fn busy(&self) -> bool {
        self.current_application().is_some()
    }

    pub(crate) fn current_application(&self) -> Option<i32> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        registry.active.as_ref().map(|active| active.application)
    }

    pub(crate) fn resume_application(&self, owner: &[u8]) -> Option<i32> {
        self.registry
            .lock()
            .unwrap()
            .last_launch
            .as_ref()
            .filter(|launch| launch.owner == owner && launch.resumable.load(Ordering::Acquire))
            .map(|launch| launch.application)
    }

    pub(crate) fn overview(&self) -> Option<SessionInfo> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        registry.active.as_ref().map(|active| SessionInfo {
            id: active.id.to_string(),
            address: active.address.to_string(),
            width: active.mode.width,
            height: active.mode.height,
            fps: active.mode.fps,
            phase: if *active.streaming.lock().unwrap() {
                "streaming"
            } else {
                "starting"
            },
        })
    }

    pub(crate) fn with_prepared_session<T>(
        &self,
        owner: &[u8],
        channel: Channel,
        request: Uuid,
        operation: impl FnOnce(u32, &AtomicBool) -> T,
    ) -> Option<T> {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        let active = registry
            .active
            .as_ref()
            .filter(|active| active.owner == owner)?;
        let prepared = active
            .preparation
            .filter(|prepared| prepared.request == request && prepared.channel == channel)?;
        // Serialize against session teardown and discard a result if the
        // control channel signals a disconnect while the operation runs.
        let streaming = active.streaming.lock().unwrap();
        if !*streaming || active.stop.load(Ordering::Acquire) {
            return None;
        }
        let result = operation(prepared.display, &active.stop);
        (!active.stop.load(Ordering::Acquire)).then_some(result)
    }

    pub(crate) fn disconnect(&self, id: Uuid) -> bool {
        let active = {
            let mut registry = self.registry.lock().unwrap();
            registry.reap();
            if !registry
                .active
                .as_ref()
                .is_some_and(|active| active.id == id)
            {
                return false;
            }
            registry.last_launch = None;
            registry.active.take().unwrap()
        };
        active.stop();
        true
    }

    pub(crate) fn launch(
        &self,
        owner: &[u8],
        local: SocketAddr,
        remote: IpAddr,
        query: Query,
        application: LaunchApplication,
        preparation: Option<Preparation>,
    ) -> Result<u16> {
        let display = preparation.map(|lease| lease.display).or(self.display);
        if let Some(display) = display {
            ensure!(
                Input::display_active(display),
                "Selected display is unavailable"
            );
        }
        let mode = Mode::parse(query.get("mode").context("missing video mode")?)?;
        let key = Zeroizing::new(parse_key(&query)?);
        let key_id: i64 = query
            .get("rikeyid")
            .context("missing session key ID")?
            .parse()?;
        ensure!(
            (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&key_id),
            "invalid key ID"
        );
        let key_id = key_id as u32;
        ensure!(
            query
                .get("corever")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(0)
                >= 1,
            "encrypted RTSP required"
        );
        let fingerprint: [u8; 32] = Sha256::digest(&key[..]).into();
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        ensure!(
            !registry.stopping && registry.active.is_none(),
            "Host is already streaming"
        );
        let (application_id, application) = match application {
            LaunchApplication::Open(application) => (application.id, Some(application)),
            LaunchApplication::Resume(id) => {
                ensure!(
                    registry.last_launch.as_ref().is_some_and(|launch| {
                        launch.owner == owner
                            && launch.application == id
                            && launch.resumable.load(Ordering::Acquire)
                    }),
                    "no session to resume"
                );
                (id, None)
            }
        };
        ensure!(
            registry.used_keys.len() < 65_536 && registry.used_keys.insert(fingerprint),
            "session requires a fresh key"
        );
        let stop = Arc::new(AtomicBool::new(false));
        let local_address = |offset| SocketAddr::new(local.ip(), self.base_port + offset);
        let rtsp = listen(local_address(21)).context("RTSP listener")?;
        rtsp.set_nonblocking(true)?;
        let rtsp_port = rtsp.local_addr()?.port();
        let token = OsRng.next_u32();
        let ping = format!("{:016X}", OsRng.next_u64());
        let cookie: [u8; 16] = ping.as_bytes().try_into()?;
        let client = HostAddress::from(SocketAddr::new(remote, 0));
        let video = self
            .media
            .subscribe(local_address(9), client, cookie, true)?;
        let audio = self
            .media
            .subscribe(local_address(11), client, cookie, false)?;
        let control = Control::start(
            local_address(10),
            remote,
            token,
            *key,
            display,
            [mode.width, mode.height],
            stop.clone(),
        )?;
        let id = Uuid::new_v4();
        let resumable = Arc::new(AtomicBool::new(
            application.is_none() || application_id == DESKTOP,
        ));
        let streaming = Arc::new(Mutex::new(false));
        let session = Session {
            rtsp,
            audio: Some(audio),
            video,
            control,
            application,
            resumable: resumable.clone(),
            mode,
            codecs: self.codecs,
            display,
            key,
            key_id,
            remote,
            token,
            ping,
            id: id.simple().to_string(),
            streaming: streaming.clone(),
            stop: stop.clone(),
            capture: self.capture.clone(),
        };
        let worker = thread::Builder::new()
            .name("piulink-session".into())
            .spawn(move || {
                if let Err(error) = session.run() {
                    eprintln!("Streaming ended: {error:#}");
                }
            })?;
        registry.last_launch = Some(RetainedLaunch {
            owner: owner.to_vec(),
            application: application_id,
            resumable,
        });
        registry.active = Some(Active {
            id,
            owner: owner.to_vec(),
            address: remote,
            application: application_id,
            mode,
            preparation,
            streaming,
            stop,
            worker,
        });
        Ok(rtsp_port)
    }

    pub(crate) fn cancel(&self, owner: &[u8]) -> bool {
        let mut registry = self.registry.lock().unwrap();
        registry.reap();
        if let Some(active) = &registry.active {
            if active.owner != owner {
                return false;
            }
            active.stop.store(true, Ordering::Release);
        } else if registry
            .last_launch
            .as_ref()
            .is_some_and(|previous| previous.owner != owner)
        {
            return false;
        }
        registry.last_launch = None;
        true
    }

    pub(crate) fn stop_clients(&self, revoked: impl Fn(&[u8]) -> bool) {
        let active = {
            let mut registry = self.registry.lock().unwrap();
            if registry
                .last_launch
                .as_ref()
                .is_some_and(|launch| revoked(&launch.owner))
            {
                registry.last_launch = None;
            }
            if registry
                .active
                .as_ref()
                .is_some_and(|session| revoked(&session.owner))
            {
                registry.active.take()
            } else {
                None
            }
        };
        if let Some(active) = active {
            active.stop();
        }
    }

    pub(crate) fn shutdown(&self) {
        let active = {
            let mut registry = self.registry.lock().unwrap();
            registry.stopping = true;
            registry.active.take()
        };
        if let Some(active) = active {
            active.stop();
        }
    }
}

fn listen(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    socket.set_reuse_address(true)?;
    socket.bind(&address.into())?;
    socket.listen(16)?;
    Ok(socket.into())
}

fn parse_key(args: &Query) -> Result<[u8; 16]> {
    let mut key = [0; 16];
    hex::decode_to_slice(args.get("rikey").context("missing session key")?, &mut key)?;
    Ok(key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    width: u32,
    height: u32,
    fps: u32,
}

impl Mode {
    fn parse(value: &str) -> Result<Self> {
        let [width, height, fps]: [&str; 3] = value
            .split('x')
            .collect::<Vec<_>>()
            .try_into()
            .map_err(|_| anyhow!("invalid video mode"))?;
        let mode = Self {
            width: width.parse()?,
            height: height.parse()?,
            fps: fps.parse()?,
        };
        ensure!(
            (64..=3840).contains(&mode.width)
                && mode.width % 2 == 0
                && (64..=2160).contains(&mode.height)
                && mode.height % 2 == 0
                && (1..=120).contains(&mode.fps),
            "unsupported video mode"
        );
        Ok(mode)
    }

    fn negotiate(self, body: &str, codecs: CodecSupport) -> Result<Offer, u16> {
        let offer = announce::parse(body.as_bytes()).ok_or(400u16)?;
        let encryption = offer.encryption | if offer.nv_flags & 0x20 != 0 { 4 } else { 0 };
        if encryption & 7 != 7 {
            return Err(403);
        }
        let codec = match offer.codec {
            0 => Codec::Avc,
            1 if codecs.hevc >= 2 => Codec::Hevc,
            _ => return Err(461),
        };
        if offer.hdr != 0
            || offer.chroma != 0
            || offer.width != i64::from(self.width)
            || offer.height != i64::from(self.height)
            || offer.fps != i64::from(self.fps)
            || !(256..=1472).contains(&offer.packet_size)
            || !(0..=255).contains(&offer.fec_min)
            || offer.control != 13
            || !matches!(offer.packet_duration, 5 | 10 | 20)
            || offer.channels != 2
        {
            return Err(461);
        }
        Ok(Offer {
            codec,
            packet_size: offer.packet_size as usize,
            min_fec: offer.fec_min as u32,
            audio_ms: offer.packet_duration as u32,
        })
    }
}

#[derive(Clone, Copy)]
struct Offer {
    codec: Codec,
    packet_size: usize,
    min_fec: u32,
    audio_ms: u32,
}

struct Session {
    rtsp: TcpListener,
    audio: Option<Endpoint>,
    video: Endpoint,
    control: Control,
    application: Option<Application>,
    resumable: Arc<AtomicBool>,
    mode: Mode,
    codecs: CodecSupport,
    display: Option<u32>,
    key: Zeroizing<[u8; 16]>,
    key_id: u32,
    remote: IpAddr,
    token: u32,
    ping: String,
    id: String,
    streaming: Arc<Mutex<bool>>,
    stop: Arc<AtomicBool>,
    capture: PathBuf,
}

impl Session {
    fn run(mut self) -> Result<()> {
        let Some(offer) = self.negotiate()? else {
            return Ok(());
        };
        if let Some(application) = &self.application {
            application.open(&self.stop)?;
            self.resumable.store(true, Ordering::Release);
        }
        let helper = self.capture.with_file_name("PiuLinkAudioCapture");
        let _audio = match Audio::start(
            &helper,
            self.audio.take().expect("audio endpoint"),
            *self.key,
            self.key_id,
            offer.audio_ms,
            self.stop.clone(),
        ) {
            Ok(audio) => Some(audio),
            Err(error) => {
                eprintln!("System audio unavailable: {error}");
                None
            }
        };
        self.stream(offer)
    }

    fn negotiate(&self) -> Result<Option<Offer>> {
        let deadline = Instant::now() + NEGOTIATION_TIMEOUT;
        let mut described = false;
        let mut setup = 0;
        let mut offer = None;
        let mut incoming = 0;
        let mut outgoing = 0;
        while Instant::now() < deadline && !self.stop.load(Ordering::Acquire) {
            let (mut socket, peer) = match self.rtsp.accept() {
                Ok(result) => result,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if peer.ip() != self.remote {
                continue;
            }
            socket.set_nonblocking(false)?;
            socket.set_write_timeout(Some(REQUEST_TIMEOUT))?;
            let until = (Instant::now() + REQUEST_TIMEOUT).min(deadline);
            let (sequence, message) = match read_request(&mut socket, &self.key, until, &self.stop)
            {
                Ok(record) => record,
                Err(_) => continue,
            };
            if sequence <= incoming {
                continue;
            }
            incoming = sequence;
            let request = match Request::parse(&message, &self.id) {
                Ok(request) => request,
                Err(_) => {
                    send_record(
                        &mut socket,
                        &self.key,
                        &mut outgoing,
                        "RTSP/1.0 400 BAD REQUEST\r\n\r\n",
                    )?;
                    continue;
                }
            };
            let mut extra = String::new();
            let mut payload = String::new();
            let mut play = false;
            let code = match request.method {
                "OPTIONS" => 200,
                "DESCRIBE" => {
                    described = true;
                    payload.push_str("a=x-ss-general.featureFlags:0\na=x-ss-general.encryptionSupported:7\na=x-ss-general.encryptionRequested:7\n");
                    self.codecs.describe(&mut payload);
                    200
                }
                "SETUP" if described => {
                    let channel = match SetupChannel::from_target(request.target.as_bytes()) {
                        Some(SetupChannel::Audio) => Some((
                            1,
                            self.audio
                                .as_ref()
                                .expect("audio endpoint")
                                .socket()
                                .local_addr()?
                                .port(),
                            format!("X-SS-Ping-Payload: {}", self.ping),
                        )),
                        Some(SetupChannel::Video) => Some((
                            2,
                            self.video.socket().local_addr()?.port(),
                            format!("X-SS-Ping-Payload: {}", self.ping),
                        )),
                        Some(SetupChannel::Control) => Some((
                            4,
                            self.control.local_addr().port(),
                            format!("X-SS-Connect-Data: {}", self.token),
                        )),
                        None => None,
                    };
                    if let Some((bit, port, header)) = channel {
                        setup |= bit;
                        extra = format!("Session: {};timeout = 90\r\nTransport: server_port={port}\r\n{header}\r\n", self.id);
                        200
                    } else {
                        404
                    }
                }
                "ANNOUNCE" if setup == 7 => match self.mode.negotiate(request.body, self.codecs) {
                    Ok(mode) => {
                        offer = Some(mode);
                        200
                    }
                    Err(status) => {
                        offer = None;
                        status
                    }
                },
                "PLAY" if offer.is_some() => {
                    play = true;
                    200
                }
                "SETUP" | "ANNOUNCE" | "PLAY" => 455,
                _ => 404,
            };
            let reason = match code {
                200 => "OK",
                400 => "BAD REQUEST",
                403 => "Forbidden",
                404 => "NOT FOUND",
                _ => "Unsupported stream configuration",
            };
            let response = format!("RTSP/1.0 {code} {reason}\r\nCSeq: {}\r\n{extra}Content-Length: {}\r\n\r\n{payload}", request.cseq, payload.len());
            if send_record(&mut socket, &self.key, &mut outgoing, &response).is_err() {
                continue;
            }
            if play {
                self.control.activate();
                return Ok(offer);
            }
        }
        Ok(None)
    }

    fn stream(&self, offer: Offer) -> Result<()> {
        struct StreamingScope<'a>(&'a Mutex<bool>);
        impl Drop for StreamingScope<'_> {
            fn drop(&mut self) {
                *self.0.lock().unwrap() = false;
            }
        }
        let deadline = Instant::now() + NEGOTIATION_TIMEOUT;
        let target = loop {
            if self.stop.load(Ordering::Acquire) {
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "client did not open the video channel"
            );
            if let Some(target) = self.video.wait(Duration::from_millis(30))? {
                break target;
            }
        };
        let capture = CaptureWorker::start(&self.capture, self.mode, offer.codec, self.display)?;
        let mut packetizer =
            Packetizer::with_codec(&self.key, offer.packet_size, 20, offer.min_fec, offer.codec)?;
        let _streaming_scope = StreamingScope(&self.streaming);
        let epoch = Instant::now();
        let mut first_frame = true;
        while !self.stop.load(Ordering::Acquire) {
            if self.control.take_keyframe_request() && !first_frame {
                capture.request_keyframe();
            }
            match capture.frames.recv_timeout(Duration::from_millis(30)) {
                Ok(frame) => {
                    let frame = frame?;
                    let timestamp = (epoch.elapsed().as_nanos() * 90_000 / 1_000_000_000) as u32;
                    let packets = packetizer.packetize(&frame, timestamp)?;
                    let mut sent = false;
                    for batch in packets.chunks(32) {
                        if self.stop.load(Ordering::Acquire) {
                            return Ok(());
                        }
                        for packet in batch {
                            match self.video.socket().send_to(packet, target) {
                                Ok(_) => sent = true,
                                Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                                Err(error) => return Err(error.into()),
                            }
                        }
                        if packets.len() > 32 {
                            thread::sleep(Duration::from_micros(150));
                        }
                    }
                    if first_frame && sent {
                        *self.streaming.lock().unwrap() = true;
                        println!("Streaming to {target}");
                        if !self.control.connected() {
                            eprintln!("Waiting for authenticated control.");
                        }
                        first_frame = false;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    ensure!(
                        !first_frame || epoch.elapsed() < CAPTURE_TIMEOUT,
                        "screen capture did not return a frame"
                    );
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("screen capture stopped"),
            }
        }
        Ok(())
    }
}

struct Request<'a> {
    method: &'a str,
    target: &'a str,
    body: &'a str,
    cseq: u32,
}

impl<'a> Request<'a> {
    fn parse(message: &'a str, session: &str) -> Result<Self> {
        let (header, body) = message
            .split_once("\r\n\r\n")
            .context("missing RTSP header")?;
        let (line, fields) = header.split_once("\r\n").context("missing RTSP fields")?;
        let mut request = line.split_ascii_whitespace();
        let method = request.next().context("missing RTSP method")?;
        let target = request.next().context("missing RTSP target")?;
        ensure!(
            request.next() == Some("RTSP/1.0") && request.next().is_none(),
            "invalid RTSP version"
        );
        let field = |name: &str| {
            fields
                .split("\r\n")
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
        };
        ensure!(
            field("Content-Length").unwrap_or("0").parse::<usize>()? == body.len(),
            "invalid SDP length"
        );
        if let Some(id) = field("Session") {
            ensure!(id == session, "wrong RTSP session");
        }
        Ok(Self {
            method,
            target,
            body,
            cseq: field("CSeq").context("missing CSeq")?.parse()?,
        })
    }
}

fn read_request(
    socket: &mut TcpStream,
    key: &[u8; 16],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<(u32, String)> {
    let mut header = [0; rtsp_record::HEADER];
    read_before(socket, &mut header, deadline, stop)?;
    let length = rtsp_record::encrypted_payload_length(header[..4].try_into()?)
        .context("encrypted RTSP required")?;
    ensure!(
        (1..=MAX_RTSP_PAYLOAD).contains(&length),
        "invalid RTSP payload length"
    );
    let seq = u32::from_be_bytes(header[4..8].try_into()?);
    let mut bytes = header.to_vec();
    bytes.resize(rtsp_record::HEADER + length as usize, 0);
    read_before(socket, &mut bytes[rtsp_record::HEADER..], deadline, stop)?;
    ensure!(
        rtsp_record::open(key, false, &mut bytes),
        "RTSP authentication failed"
    );
    Ok((
        seq,
        String::from_utf8(bytes.split_off(rtsp_record::HEADER))?,
    ))
}

fn read_before(
    socket: &mut TcpStream,
    mut target: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<()> {
    while !target.is_empty() {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(50));
        ensure!(
            !timeout.is_zero() && !stop.load(Ordering::Acquire),
            "RTSP read interrupted"
        );
        socket.set_read_timeout(Some(timeout))?;
        match socket.read(target) {
            Ok(0) => bail!("RTSP peer closed"),
            Ok(size) => target = &mut target[size..],
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                ()
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn send_record(
    socket: &mut TcpStream,
    key: &[u8; 16],
    seq: &mut u32,
    response: &str,
) -> Result<()> {
    *seq = seq.checked_add(1).context("RTSP sequence exhausted")?;
    let mut record = vec![0; rtsp_record::HEADER];
    record.extend_from_slice(response.as_bytes());
    ensure!(
        rtsp_record::seal(key, true, *seq, &mut record),
        "cannot seal RTSP reply"
    );
    socket.write_all(&record)?;
    Ok(())
}

struct CaptureWorker {
    child: Child,
    frames: mpsc::Receiver<io::Result<Vec<u8>>>,
}

impl CaptureWorker {
    fn start(executable: &Path, mode: Mode, codec: Codec, display: Option<u32>) -> Result<Self> {
        let mut command = Command::new(executable);
        if codec != Codec::Avc {
            command.args(["--codec", codec.capture_arg()]);
        }
        if let Some(display) = display {
            command.arg("--display-id").arg(display.to_string());
        }
        let mut child = command
            .args([
                "--framed",
                "--width",
                &mode.width.to_string(),
                "--height",
                &mode.height.to_string(),
                "--fps",
                &mode.fps.to_string(),
                "--request-access",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut output = BufReader::new(child.stdout.take().context("missing capture output")?);
        let (send, frames) = mpsc::sync_channel(2);
        thread::spawn(move || loop {
            match read_access_unit(&mut output) {
                Ok(Some(frame)) => {
                    if send.send(Ok(frame)).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = send.send(Err(error));
                    break;
                }
            }
        });
        Ok(Self { child, frames })
    }

    fn request_keyframe(&self) {
        // The helper catches SIGUSR1 and requests an IDR from VideoToolbox.
        // The child is not reaped until this worker is dropped.
        let _ = unsafe { libc::kill(self.child.id() as i32, libc::SIGUSR1) };
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_selected_display_rejects_launch_before_opening_session() {
        let sessions = Sessions::new(
            PathBuf::new(),
            47989,
            CodecSupport::AVC_ONLY,
            Some(u32::MAX),
        );
        let local = "127.0.0.1:47989".parse::<SocketAddr>().unwrap();
        let result = sessions.launch(
            b"paired",
            local,
            local.ip(),
            Query::new(),
            LaunchApplication::Open(Application::desktop()),
            None,
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "Selected display is unavailable"
        );
        assert!(!sessions.busy());
    }

    #[test]
    fn negotiation_accepts_only_probed_sdr_codecs() {
        let mode = Mode::parse("1280x720x30").unwrap();
        let offer = concat!(
            "a=x-nv-audio.surround.numChannels:2\n",
            "a=x-nv-audio.surround.channelMask:3\n",
            "a=x-nv-audio.surround.AudioQuality:0\n",
            "a=x-nv-general.useReliableUdp:13\n",
            "a=x-nv-video[0].packetSize:1024\n",
            "a=x-ss-general.encryptionEnabled:7\n",
            "a=x-nv-video[0].clientViewportWd:1280\n",
            "a=x-nv-video[0].clientViewportHt:720\n",
            "a=x-nv-video[0].maxFPS:30\n",
            "a=x-nv-vqos[0].bw.maximumBitrateKbps:10000\n",
            "a=x-nv-video[0].videoEncoderSlicesPerFrame:1\n",
            "a=x-nv-video[0].maxNumReferenceFrames:1\n",
        );
        let hevc_offer = format!("{offer}a=x-nv-vqos[0].bitStreamFormat:1\n");
        let hevc = CodecSupport {
            hevc: 2,
            ..CodecSupport::AVC_ONLY
        };
        assert_eq!(mode.negotiate(offer, hevc).unwrap().codec, Codec::Avc);
        assert_eq!(
            mode.negotiate(&hevc_offer, CodecSupport::AVC_ONLY).err(),
            Some(461)
        );
        assert_eq!(
            mode.negotiate(&hevc_offer, hevc).unwrap().codec,
            Codec::Hevc
        );
        let hdr_offer = format!("{hevc_offer}a=x-nv-video[0].dynamicRangeMode:1\n");
        assert_eq!(mode.negotiate(&hdr_offer, hevc).err(), Some(461));
        let av1_offer = format!("{offer}a=x-nv-vqos[0].bitStreamFormat:2\n");
        assert_eq!(mode.negotiate(&av1_offer, hevc).err(), Some(461));
    }

    #[test]
    fn disconnect_rejects_stale_ids_and_drains_the_matching_session() {
        let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
        assert!(sessions.overview().is_none());
        let owner = b"device certificate";
        let id = Uuid::new_v4();
        let (active, drained) = test_active(id, owner);
        let streaming = active.streaming.clone();
        {
            let mut registry = sessions.registry.lock().unwrap();
            registry.last_launch = Some(test_launch(owner));
            registry.active = Some(active);
        }

        assert_eq!(
            serde_json::to_value(sessions.overview()).unwrap(),
            serde_json::json!({
                "id": id.to_string(), "address": "127.0.0.1",
                "width": 1280, "height": 720, "fps": 30, "phase": "starting",
            })
        );
        assert!(!sessions.disconnect(Uuid::new_v4()));
        assert!(sessions.busy());
        *streaming.lock().unwrap() = true;
        assert_eq!(sessions.overview().unwrap().phase, "streaming");
        assert!(sessions.disconnect(id));
        assert_eq!(drained.try_recv(), Ok(()));
        assert!(sessions.overview().is_none());
        assert!(sessions.registry.lock().unwrap().last_launch.is_none());
    }

    fn test_active(id: Uuid, owner: &[u8]) -> (Active, mpsc::Receiver<()>) {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (finished, drained) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !worker_stop.load(Ordering::Acquire) {
                assert!(
                    Instant::now() < deadline,
                    "disconnect did not stop the worker"
                );
                thread::sleep(Duration::from_millis(1));
            }
            finished.send(()).unwrap();
        });
        (
            Active {
                id,
                owner: owner.to_vec(),
                address: "127.0.0.1".parse().unwrap(),
                application: DESKTOP,
                mode: Mode::parse("1280x720x30").unwrap(),
                preparation: None,
                streaming: Arc::new(Mutex::new(false)),
                stop,
                worker,
            },
            drained,
        )
    }

    fn test_launch(owner: &[u8]) -> RetainedLaunch {
        RetainedLaunch {
            owner: owner.to_vec(),
            application: DESKTOP,
            resumable: Arc::new(AtomicBool::new(true)),
        }
    }

    #[test]
    fn companion_operation_requires_the_live_owner_and_consumed_preparation_on_the_same_route() {
        use crate::device_access::ChannelRoute;

        let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
        let owner = b"fixture certificate";
        let id = Uuid::new_v4();
        let request = Uuid::new_v4();
        let channel = Channel {
            owner: [41; 32],
            local: "127.0.0.1".parse().unwrap(),
            remote: "127.0.0.1".parse().unwrap(),
            route: ChannelRoute::Lan,
        };
        let rejected = || panic!("companion backend ran without a live authorized request");
        assert_eq!(
            sessions.with_prepared_session(owner, channel, request, |_, _| rejected()),
            None::<()>
        );

        let (active, drained) = test_active(id, owner);
        let streaming = active.streaming.clone();
        sessions.registry.lock().unwrap().active = Some(active);
        *streaming.lock().unwrap() = true;
        // A legacy stream without a consumed display request cannot opt in
        // merely by guessing the current Host session UUID.
        assert_eq!(
            sessions.with_prepared_session(owner, channel, id, |_, _| rejected()),
            None::<()>
        );
        sessions
            .registry
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .preparation = Some(Preparation {
            request,
            channel,
            display: 12,
        });
        *streaming.lock().unwrap() = false;
        assert_eq!(
            sessions.with_prepared_session(owner, channel, request, |_, _| rejected()),
            None::<()>
        );
        *streaming.lock().unwrap() = true;
        let tunnel = Channel {
            route: ChannelRoute::Tunnel,
            ..channel
        };
        let other_remote = Channel {
            remote: "127.0.0.2".parse().unwrap(),
            ..channel
        };
        let other_local = Channel {
            local: "127.0.0.2".parse().unwrap(),
            ..channel
        };
        for (certificate, route, candidate) in [
            (owner.as_slice(), channel, id),
            (b"another fixture certificate".as_slice(), channel, request),
            (owner.as_slice(), tunnel, request),
            (owner.as_slice(), other_remote, request),
            (owner.as_slice(), other_local, request),
        ] {
            assert_eq!(
                sessions.with_prepared_session(certificate, route, candidate, |_, _| rejected()),
                None::<()>
            );
        }
        assert_eq!(
            sessions.with_prepared_session(owner, channel, request, |display, _| display),
            Some(12)
        );
        assert_eq!(
            sessions.with_prepared_session(owner, channel, request, |_, stop| {
                stop.store(true, Ordering::Release);
                "not sent after stop"
            }),
            None
        );
        assert_eq!(drained.recv_timeout(Duration::from_secs(1)), Ok(()));
        sessions.shutdown();
    }

    #[test]
    fn revoked_owner_cannot_resume_and_their_active_worker_is_drained() {
        let sessions = Sessions::new(PathBuf::new(), 47989, CodecSupport::AVC_ONLY, None);
        let owner = b"device certificate".to_vec();
        let (active, drained) = test_active(Uuid::new_v4(), &owner);
        {
            let mut registry = sessions.registry.lock().unwrap();
            registry.last_launch = Some(test_launch(&owner));
            registry.active = Some(active);
        }

        sessions.stop_clients(|certificate| certificate == b"another certificate");
        assert!(sessions.busy());
        assert_eq!(sessions.resume_application(&owner), Some(DESKTOP));
        assert_eq!(sessions.resume_application(b"another certificate"), None);

        sessions.stop_clients(|certificate| certificate == owner);
        assert_eq!(drained.try_recv(), Ok(()));
        assert!(!sessions.busy());
        assert!(sessions.registry.lock().unwrap().last_launch.is_none());
    }

    #[test]
    fn validates_client_mode_and_session_length() {
        assert_eq!(
            Mode::parse("1280x720x60").unwrap(),
            Mode {
                width: 1280,
                height: 720,
                fps: 60
            }
        );
        assert!(Mode::parse("4096x720x60").is_err());
        assert!(Mode::parse("1281x720x60").is_err());
        assert!(Mode::parse("1280x720x60x1").is_err());
        let message = "PLAY rtsp://client/ RTSP/1.0\r\nCSeq: 7\r\nSession: Test\r\nContent-Length: 3\r\n\r\nSDP";
        let request = Request::parse(message, "Test").unwrap();
        assert_eq!(request.cseq, 7);
        assert!(Request::parse(message, "Other").is_err());
        assert!(Request::parse(&message[..message.len() - 1], "Test").is_err());
    }
}
