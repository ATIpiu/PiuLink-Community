use super::{
    desktop::DesktopLease,
    platform::WindowsSessionSettings,
    rtsp::{await_first_byte, parse_cseq, read_request_after_first_byte, reject_request, Request},
};
use crate::{
    audio_route::Route,
    diagnostics::{Diagnostics, Event},
    encoder_policy::Selection,
    listener::HostAddress,
    media, rtsp_record,
    teardown_watchdog::SessionStop,
};
use anyhow::{ensure, Context, Result};
use rand::{rngs::OsRng, RngCore};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Weak,
    },
    thread,
    time::Duration,
};

pub(super) struct Transport {
    pub(super) live: Arc<media::LiveCapture>,
    pub(super) encoder: Selection,
    pub(super) changes: std::sync::mpsc::Receiver<media::Change>,
    pub(super) capture: Option<String>,
    pub(super) capture_adapter: Option<String>,
    pub(super) encoder_options: crate::engine_config::EncoderOptions,
    pub(super) input: crate::input::Settings,
    pub(super) audio_route: Option<Route>,
    pub(super) surround: Option<crate::stream_budget::AudioLayout>,
    pub(super) fec_percentage: u32,
    pub(super) ping_timeout: Duration,
    pub(super) requested_mode: Option<String>,
    pub(super) output: Option<String>,
    pub(super) prepared_display: bool,
    pub(super) desktop: Option<DesktopLease>,
    pub(super) windows: Option<Arc<WindowsSessionSettings>>,
    pub(super) audio: crate::media_udp::Endpoint,
    pub(super) video: crate::media_udp::Endpoint,
    pub(super) control: crate::control_transport::Endpoint,
    pub(super) ping: String,
    pub(super) connect: u32,
    pub(super) id: String,
}

impl Transport {
    pub(super) fn new(
        media_udp: &crate::media_udp::MediaUdp,
        control_host: &crate::control_transport::ControlHost,
        local: HostAddress,
        peer: HostAddress,
        base: Option<u16>,
        encoder: Selection,
        stop: Weak<SessionStop>,
    ) -> Result<Self> {
        // The authenticated local endpoint supplies the UDP family and source address.
        // IPv4 tunnel connections use IPv4 loopback on every channel.
        let address = |offset| local.with_port(base.map_or(0, |p| p + offset));
        let ping = format!("{:016X}", OsRng.next_u64());
        let cookie = ping.as_bytes().try_into()?;
        let connect = OsRng.next_u32();
        let (live, changes) = media::LiveCapture::channel();
        Ok(Self {
            live,
            encoder,
            changes,
            capture: None,
            capture_adapter: None,
            encoder_options: Default::default(),
            input: crate::input::Settings::read(""),
            audio_route: None,
            requested_mode: None,
            surround: None,
            fec_percentage: crate::stream_budget::DEFAULT_FEC_PERCENT,
            ping_timeout: crate::session_timeout::DEFAULT_PING_TIMEOUT,
            output: None,
            prepared_display: false,
            desktop: None,
            windows: None,
            audio: media_udp.subscribe(address(11), peer, cookie, false)?,
            video: media_udp.subscribe(address(9), peer, cookie, true)?,
            control: control_host.register(address(10), peer, connect, stop)?,
            ping,
            connect,
            id: uuid::Uuid::new_v4().simple().to_string(),
        })
    }
    pub(super) fn run(
        self,
        listener: TcpListener,
        peer: HostAddress,
        key: &[u8; 16],
        key_id: u32,
        termination: &SessionStop,
        playing: &AtomicBool,
        diagnostics: &Diagnostics,
    ) -> Result<()> {
        let _teardown = termination.on_teardown();
        let stop = termination.flag();
        listener.set_nonblocking(true)?;
        let deadline = crate::session_timeout::Deadline::new(self.ping_timeout);
        let mut incoming = 0;
        let mut outgoing = 0u32;
        let mut setup = 0;
        let mut described = false;
        let mut mode = None;
        while !deadline.expired() && !stop.load(Ordering::Acquire) {
            let (mut socket, from) = match listener.accept() {
                Ok(p) => p,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::ConnectionAborted
                            | std::io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if HostAddress::from(from) != peer {
                eprintln!("Ignored RTSP connection from unexpected peer {from} (expected {peer:?})");
                continue;
            }
            let _ = socket.set_nodelay(true);
            socket.set_nonblocking(false)?;
            while !deadline.expired() && !stop.load(Ordering::Acquire) {
            let wait_first = deadline.remaining();
            if wait_first.is_zero() {
                break;
            }
            let request_timeout = deadline.remaining().min(Duration::from_secs(8));
            if request_timeout.is_zero() {
                break;
            }
            socket.set_write_timeout(Some(request_timeout))?;
            let Some(first_byte) = await_first_byte(&mut socket, wait_first, stop)? else {
                break;
            };
            let read_timeout = deadline.remaining().min(Duration::from_secs(8));
            if read_timeout.is_zero() {
                break;
            }
            let (seq, msg) = match read_request_after_first_byte(
                &mut socket,
                first_byte,
                key,
                read_timeout,
                stop,
            ) {
                Ok(request) => request,
                Err(_) if stop.load(Ordering::Acquire) => break,
                Err(e) => {
                    reject_request(&mut socket, key, &mut outgoing, None, e);
                    // The pinned Sunshine server closes this TCP connection after
                    // rejecting a malformed, oversized, truncated, or unauthenticated
                    // encrypted record. Keep the total read bounded by both the
                    // session deadline and the existing two-second request limit.
                    break;
                }
            };
            if stop.load(Ordering::Acquire) {
                break;
            }
            if seq <= incoming {
                break;
            }
            incoming = seq;
            let request = match Request::parse(&msg, &self.id) {
                Ok(request) => request,
                Err(e) => {
                    reject_request(&mut socket, key, &mut outgoing, parse_cseq(&msg), e);
                    break;
                }
            };
            let Request { method, target, body, cseq, host, keep_alive, .. } = request;
            let mut extra = String::new();
            let mut payload = String::new();
            let mut play = false;
            let mut announce_reason: Option<&'static str> = None;
            let code = match method {
                "OPTIONS" => 200,
                "DESCRIBE" => {
                    described = true;
                    payload.push_str(&format!("a=x-ss-general.featureFlags:{}\n", self.input.feature_flags()));
                    payload.push_str("a=x-ss-general.encryptionSupported:7\na=x-ss-general.encryptionRequested:7\n");
                    self.encoder.support.describe(&mut payload);
                    crate::stream_budget::AudioLayout::describe_all(self.surround, &mut payload);
                    200
                }
                "SETUP" if described => {
                    use crate::rtsp_setup_target::SetupChannel;
                    let stream = match SetupChannel::from_target(target.as_bytes()) {
                        Some(SetupChannel::Audio) => Some((1, self.audio.socket().local_addr()?.port(), format!("X-SS-Ping-Payload: {}", self.ping))),
                        Some(SetupChannel::Video) => Some((2, self.video.socket().local_addr()?.port(), format!("X-SS-Ping-Payload: {}", self.ping))),
                        Some(SetupChannel::Control) => Some((
                            4,
                            self.control.local_addr().port(),
                            format!("X-SS-Connect-Data: {}", self.connect),
                        )),
                        None => None,
                    };
                    if let Some((bit, port, hdr)) = stream {
                        setup |= bit;
                        extra = format!(
                            "Session: {};timeout = 90\r\nTransport: server_port={}\r\n{hdr}\r\n",
                            self.id,
                            port
                        );
                        200
                    } else {
                        404
                    }
                }
                "ANNOUNCE" if setup == 7 => {
                    match media::Mode::negotiate(
                        body,
                        host,
                        self.surround,
                        self.encoder,
                        self.fec_percentage,
                    )
                        .and_then(|m| m.check_launch(self.requested_mode.as_deref()))
                    {
                        Ok(m) => {
                            mode = Some(m.with_encoder_options(self.encoder_options));
                            200
                        }
                        Err(e) => {
                            mode = None;
                            let code = media::announce_failure_code(&e);
                            let reason_token = media::announce_failure_reason(&e);
                            announce_reason = Some(reason_token);
                            eprintln!("ANNOUNCE rejected (code={code}, reason={reason_token}): {e:#}");
                            code
                        }
                    }
                }
                "PLAY" if mode.is_some() => {
                    play = true;
                    200
                }
                "SETUP" | "ANNOUNCE" | "PLAY" => 455,
                _ => 404,
            };
            if let Some(token) = announce_reason {
                extra.push_str(&format!("X-PiuLink-Reason: {token}\r\n"));
            }
            let persist = keep_alive && !play;
            if persist {
                extra.push_str("Connection: keep-alive\r\n");
            }
            eprintln!("RTSP {method} {code} CSeq={cseq}");
            let reason = match code {
                200 => "OK",
                404 => "NOT FOUND",
                400 => "BAD REQUEST",
                403 => "Forbidden",
                _ => "Unsupported stream configuration",
            };
            let response=format!("RTSP/1.0 {code} {reason}\r\nCSeq: {cseq}\r\n{extra}Content-Length: {}\r\n\r\n{payload}",payload.len());
            outgoing = outgoing.checked_add(1).context("RTSP sequence exhausted")?;
            let mut record = vec![0; 24];
            record.extend_from_slice(response.as_bytes());
            ensure!(
                rtsp_record::seal(key, true, outgoing, &mut record),
                "RTSP reply encryption failed"
            );
            if play {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                termination.start_media();
                // A client may request a display lease immediately after PLAY.
                playing.store(true, Ordering::Release);
            }
            if let Err(error) = socket.write_all(&record).and_then(|_| socket.flush()) {
                if play {
                    playing.store(false, Ordering::Release);
                }
                return Err(error.into());
            }
            if play {
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                self.control.activate()?;
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
            }
            if persist {
                continue;
            }
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(25));
                let _ = socket.shutdown(std::net::Shutdown::Write);
                let _ = socket.set_read_timeout(Some(Duration::from_millis(250)));
                let _ = socket.read(&mut [0u8; 64]);
            });
            if play {
                drop(listener);
                if let Some(desktop) = &self.desktop {
                    desktop.bind_capture();
                }
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
                let _windows = self.windows.as_deref().and_then(WindowsSessionSettings::begin);
                let _teardown = termination.on_teardown();
                diagnostics.record(Event::SessionNegotiated);
                let ping_timeout = self.ping_timeout;
                return media::stream(
                    self.video.socket().local_addr()?.ip(),
                    self.audio,
                    self.audio_route,
                    key_id,
                    self.control,
                    self.video,
                    key,
                    mode.context("missing negotiated stream mode")?,
                    self.output.as_deref(),
                    self.capture.as_deref(),
                    self.capture_adapter.as_deref(),
                    self.input,
                    self.prepared_display,
                    self.desktop.as_ref(),
                    self.live,
                    self.changes,
                    termination,
                    diagnostics,
                    ping_timeout,
                );
            }
            break;
            }
        }
        Ok(())
    }
}
