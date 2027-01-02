use std::{
    collections::{HashMap, HashSet, VecDeque},
    env,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use rustls::{ServerConnection, StreamOwned};

use crate::{
    app_id,
    codec_support::CodecSupport,
    identity::Identity,
    media_udp::MediaUdp,
    peer_limit::PeerLimiter,
    platform::{self, HostPlatformBackend},
    portable_control::Control,
    portable_stream::PortableStream,
    rtsp_record, ConnectionGuard, DeadlineStream, Query,
};

#[cfg(target_os = "linux")]
#[path = "platform/linux_apps.rs"]
mod linux_apps;

const UDP_VIDEO_BATCH_SIZE: usize = 24;
const UDP_VIDEO_BATCH_SLEEP: Duration = Duration::from_micros(100);
const UDP_VIDEO_WOULD_BLOCK_RETRIES: usize = 32;
const UDP_VIDEO_WOULD_BLOCK_SLEEP: Duration = Duration::from_micros(150);
const UDP_INTERRUPTED_RETRIES: usize = 64;

pub(super) fn is_transient_udp_send_error(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
    ) {
        return true;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if matches!(
        error.raw_os_error(),
        Some(
            libc::ECONNREFUSED
                | libc::ECONNRESET
                | libc::ENOBUFS
                | libc::ENETUNREACH
                | libc::EHOSTUNREACH
                | libc::ENETDOWN
                | libc::EHOSTDOWN
                | libc::EMSGSIZE
        )
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        error.raw_os_error(),
        Some(10040 | 10050 | 10051 | 10052 | 10053 | 10054 | 10055 | 10061 | 10065)
    ) {
        return true;
    }
    false
}

#[derive(Default)]
pub(super) struct UdpVideoPacer {
    packets_in_batch: usize,
}

impl UdpVideoPacer {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn send_packet(
        &mut self,
        packet: &[u8],
        stopped: &AtomicBool,
        send: impl FnMut(&[u8]) -> io::Result<usize>,
    ) -> io::Result<bool> {
        self.send_packet_with_sleep(packet, stopped, send, thread::sleep)
    }

    fn send_packet_with_sleep(
        &mut self,
        packet: &[u8],
        stopped: &AtomicBool,
        mut send: impl FnMut(&[u8]) -> io::Result<usize>,
        mut sleep: impl FnMut(Duration),
    ) -> io::Result<bool> {
        if stopped.load(Ordering::Acquire) {
            return Ok(false);
        }
        if self.packets_in_batch >= UDP_VIDEO_BATCH_SIZE {
            sleep(UDP_VIDEO_BATCH_SLEEP);
            self.packets_in_batch = 0;
            if stopped.load(Ordering::Acquire) {
                return Ok(false);
            }
        }
        let mut attempts = 0usize;
        let mut interrupted = 0usize;
        loop {
            if stopped.load(Ordering::Acquire) {
                return Ok(false);
            }
            match send(packet) {
                Ok(bytes) if bytes == packet.len() => {
                    self.packets_in_batch += 1;
                    return Ok(true);
                }
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "partial video datagram",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                    interrupted += 1;
                    if interrupted >= UDP_INTERRUPTED_RETRIES {
                        return Ok(false);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    attempts += 1;
                    if attempts >= UDP_VIDEO_WOULD_BLOCK_RETRIES || stopped.load(Ordering::Acquire)
                    {
                        return Ok(false);
                    }
                    sleep(UDP_VIDEO_WOULD_BLOCK_SLEEP);
                }
                Err(error) if is_transient_udp_send_error(&error) => {
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
    }
}

struct PortableSession {
    #[cfg(target_os = "linux")]
    app: linux_apps::App,
    #[cfg(target_os = "linux")]
    launch_app: bool,
    owner: Vec<u8>,
    key: [u8; 16],
    stopped: Arc<AtomicBool>,
    control: Arc<Control>,
    rtsp_sockets: Arc<Mutex<Vec<std::sync::Weak<TcpStream>>>>,
    stream: Arc<Mutex<PortableStream>>,
}

impl PortableSession {
    fn new(owner: Vec<u8>, stream_obj: PortableStream) -> Self {
        let key = stream_obj.key;
        let stopped = stream_obj.stopped.clone();
        let control = stream_obj.control();
        Self {
            #[cfg(target_os = "linux")]
            app: linux_apps::App::desktop(),
            #[cfg(target_os = "linux")]
            launch_app: false,
            owner,
            key,
            stopped,
            control,
            rtsp_sockets: Arc::new(Mutex::new(Vec::new())),
            stream: Arc::new(Mutex::new(stream_obj)),
        }
    }

    fn shutdown(&self) {
        self.stopped.store(true, Ordering::Release);
        for sock in self
            .rtsp_sockets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            if let Some(sock) = sock.upgrade() {
                let _ = sock.shutdown(std::net::Shutdown::Both);
            }
        }
        // Synchronously stop the ENet control thread and close UDP base+10 even if an
        // RTSP client thread has not yet dropped its Arc<Mutex<PortableStream>> clone.
        self.control.stop();
        if let Ok(mut guard) = self.stream.lock() {
            guard.shutdown();
        }
    }
}

impl Drop for PortableSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

const PORTABLE_MAX_CONNECTIONS: usize = 32;
const PORTABLE_MAX_CONNECTIONS_PER_PEER: usize = 8;

const MAX_RECENT_SESSION_KEYS: usize = 4096;

#[derive(Default)]
struct BoundedKeySet {
    set: HashSet<[u8; 32]>,
    order: VecDeque<[u8; 32]>,
}

impl BoundedKeySet {
    fn insert(&mut self, fingerprint: [u8; 32]) -> bool {
        if !self.set.insert(fingerprint) {
            return false;
        }
        self.order.push_back(fingerprint);
        while self.order.len() > MAX_RECENT_SESSION_KEYS {
            if let Some(evicted) = self.order.pop_front() {
                self.set.remove(&evicted);
            }
        }
        true
    }
}

struct PortableHost {
    #[cfg(target_os = "linux")]
    profile: PathBuf,
    identity: Identity,
    platform: Box<dyn HostPlatformBackend>,
    name: String,
    port: u16,
    connections: Arc<AtomicUsize>,
    peers: PeerLimiter,
    network: MediaUdp,
    used_keys: Mutex<BoundedKeySet>,
    pending_session: Mutex<Option<PortableSession>>,
}

fn canonical_local_ip(local: SocketAddr) -> IpAddr {
    crate::listener::HostAddress::from(local).ip()
}

fn format_rtsp_authority(local: SocketAddr, rtsp_port: u16) -> String {
    match canonical_local_ip(local) {
        IpAddr::V4(v4) => format!("{v4}:{rtsp_port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{rtsp_port}"),
    }
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn write_portable_http_xml<W: Write + ?Sized>(stream: &mut W, code: u16, xml: &str) -> Result<()> {
    let status_text = match code {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        409 => "Conflict",
        _ => "Not Found",
    };
    let response = format!(
        "HTTP/1.1 {code} {status_text}\r\nContent-Type: application/xml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        xml.len(),
        xml
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn parse_query(uri: &str) -> (&str, Query) {
    let (path, raw_q) = uri.split_once('?').unwrap_or((uri, ""));
    let q = form_urlencoded::parse(raw_q.as_bytes())
        .into_owned()
        .collect::<HashMap<_, _>>();
    (path, q)
}

fn session_key(q: &Query) -> Option<([u8; 16], u32)> {
    let mut key = [0; 16];
    hex::decode_to_slice(q.get("rikey")?, &mut key).ok()?;
    let id = q.get("rikeyid")?.parse::<i64>().ok()?;
    (i64::from(i32::MIN)..=i64::from(u32::MAX))
        .contains(&id)
        .then_some((key, id as u32))
}

#[cfg(target_os = "linux")]
fn linux_companion_tag(port: Option<&str>) -> String {
    port.and_then(|p| p.parse::<std::num::NonZeroU16>().ok())
        .map(|p| format!("<PiuLinkCompanionPort>{p}</PiuLinkCompanionPort>"))
        .unwrap_or_default()
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn linux_advertises_the_supervised_companion_port_only() {
    assert_eq!(linux_companion_tag(Some("49011")), "<PiuLinkCompanionPort>49011</PiuLinkCompanionPort>");
    for invalid in [None, Some("0"), Some("65536"), Some("bad")] {
        assert_eq!(linux_companion_tag(invalid), "");
    }
}

impl PortableHost {
    fn reserve_session_key(&self, key: &[u8; 16]) -> bool {
        use sha2::{Digest, Sha256};
        let fingerprint: [u8; 32] = Sha256::digest(key).into();
        let mut used = self.used_keys.lock().unwrap_or_else(|e| e.into_inner());
        used.insert(fingerprint)
    }

    fn desktop_id() -> i32 {
        app_id::application_ids(b"Desktop", 0)[0]
    }

    fn server_info(&self, local_ip: IpAddr, authenticated: bool) -> String {
        let current = self
            .pending_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|s| !s.stopped.load(Ordering::Acquire))
            .map_or(0, |_s| {
                #[cfg(target_os = "linux")]
                { _s.app.id }
                #[cfg(not(target_os = "linux"))]
                { Self::desktop_id() }
            });
        let busy = current != 0;
        let state = if busy {
            "SUNSHINE_SERVER_BUSY"
        } else {
            "SUNSHINE_SERVER_FREE"
        };
        let pair_status = i32::from(authenticated);
        let https_port = self.port.saturating_sub(5);
        let codecs = CodecSupport {
            hevc: 2,
            av1: 1,
            yuv444: [false; 3],
            yuv444_10: [false; 3],
            invalidate: false,
        };
        let displays = self.platform.enumerate_displays();
        let (dw, dh) = displays
            .first()
            .map_or((1920, 1080), |d| (d.width, d.height));
        let locked_tag = if authenticated {
            format!(
                "<PiuLinkLocked>{}</PiuLinkLocked>",
                u8::from(self.platform.is_screen_locked())
            )
        } else {
            String::new()
        };
        #[cfg(target_os = "linux")]
        let locked_tag = format!("{}{}", locked_tag,
            linux_companion_tag(env::var("PIULINK_COMPANION_PORT").ok().as_deref()));
        let mac = authenticated
            .then(|| self.platform.wake_mac(local_ip))
            .flatten()
            .unwrap_or_else(|| "00:00:00:00:00:00".into());
        format!(
            concat!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>",
                "<root status_code=\"200\">",
                "<hostname>{}</hostname>",
                "<appversion>7.1.431.-1</appversion>",
                "<GfeVersion>3.23.0.74</GfeVersion>",
                "<uniqueid>{}</uniqueid>",
                "<HttpsPort>{}</HttpsPort>",
                "<ExternalPort>{}</ExternalPort>",
                "<MaxLumaPixelsHEVC>{}</MaxLumaPixelsHEVC>",
                "<mac>{}</mac>",
                "<LocalIP>{}</LocalIP>",
                "<PiuLinkDeviceAccess>1</PiuLinkDeviceAccess>",
                "<piulink_control>1</piulink_control>",
                "<ServerCodecModeSupport>{}</ServerCodecModeSupport>",
                "<PairStatus>{}</PairStatus>",
                "<currentgame>{}</currentgame>",
                "<state>{}</state>",
                "<SupportedDisplayMode><DisplayMode><Width>{}</Width><Height>{}</Height><RefreshRate>60</RefreshRate></DisplayMode></SupportedDisplayMode>",
                "{}",
                "</root>"
            ),
            escape_xml(&self.name),
            escape_xml(&self.identity.id),
            https_port,
            self.port,
            codecs.max_hevc_luma(),
            mac,
            local_ip,
            codecs.flags(),
            pair_status,
            current,
            state,
            dw,
            dh,
            locked_tag,
        )
    }

    fn serve_http_request(
        &self,
        stream: &mut dyn ReadWrite,
        peer: SocketAddr,
        local: SocketAddr,
        owner_der: Option<&[u8]>,
    ) -> Result<()> {
        let mut buf = [0u8; 16384];
        let mut used = 0usize;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let header_end = loop {
            ensure!(
                std::time::Instant::now() < deadline,
                "HTTP header read timed out"
            );
            let n = stream.read(&mut buf[used..])?;
            if n == 0 {
                return Ok(());
            }
            used += n;
            if let Some(pos) = buf[..used].windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            ensure!(used < buf.len(), "HTTP header too large");
        };

        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut req = httparse::Request::new(&mut headers);
        let httparse::Status::Complete(_) = req.parse(&buf[..header_end])? else {
            buf.fill(0);
            let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"400\"/>";
            let response = format!(
                "HTTP/1.1 400 Bad Request\r\nContent-Type: application/xml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                xml.len(),
                xml
            );
            stream.write_all(response.as_bytes())?;
            stream.flush()?;
            return Ok(());
        };
        let method = req.method.unwrap_or("GET");
        let uri = req.path.unwrap_or("/");
        let (path, q) = parse_query(uri);
        let content_length = match crate::parse_http_content_length(req.headers) {
            Ok(len) => len,
            Err(_) => {
                buf.fill(0);
                let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"400\"/>";
                let response = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/xml; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    xml.len(),
                    xml
                );
                stream.write_all(response.as_bytes())?;
                stream.flush()?;
                return Ok(());
            }
        };
        let authenticated = match owner_der {
            Some(der) => self.identity.authorized(der).unwrap_or(false),
            None => false,
        };

        let (code, xml) = match path {
            "/piulink/auto-unlock" if method == "POST" => {
                if !authenticated {
                    buf.fill(0);
                    (
                        403,
                        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"403\"/>"
                            .into(),
                    )
                } else {
                    const MAX_UNLOCK_BODY: usize = 1024;
                    let total_len = content_length.unwrap_or(0);
                    if total_len == 0 || total_len > MAX_UNLOCK_BODY {
                        buf.fill(0);
                        (
                            400,
                            "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"400\"><auto_unlock>invalid</auto_unlock></root>"
                                .into(),
                        )
                    } else {
                        let mut raw_body =
                            zeroize::Zeroizing::new(Vec::with_capacity(total_len));
                        let already = &buf[header_end..used];
                        let take_now = already.len().min(total_len);
                        raw_body.extend_from_slice(&already[..take_now]);
                        if raw_body.len() < total_len {
                            let start = raw_body.len();
                            raw_body.resize(total_len, 0);
                            stream.read_exact(&mut raw_body[start..])?;
                        }
                        buf.fill(0);
                        #[derive(serde::Deserialize)]
                        struct AutoUnlockBody {
                            credential: String,
                        }
                        match serde_json::from_slice::<AutoUnlockBody>(&raw_body) {
                            Ok(payload)
                                if !payload.credential.is_empty()
                                    && payload.credential.encode_utf16().count() <= 128
                                    && !payload.credential.contains('\0') =>
                            {
                                let outcome = self.platform.trigger_auto_unlock(
                                    zeroize::Zeroizing::new(payload.credential),
                                );
                                (
                                    200,
                                    format!(
                                        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><auto_unlock>{outcome}</auto_unlock></root>"
                                    ),
                                )
                            }
                            _ => (
                                400,
                                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"400\"><auto_unlock>invalid</auto_unlock></root>"
                                    .into(),
                            ),
                        }
                    }
                }
            }
            "/serverinfo" => (200, self.server_info(canonical_local_ip(local), authenticated)),
            "/pair" if authenticated && q.get("phrase").map(String::as_str) == Some("pairchallenge") => {
                (200, "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><paired>1</paired></root>".into())
            }
            "/pair" => (
                403,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"403\"><paired>0</paired></root>".into(),
            ),
            "/unpair" if authenticated => (
                200,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"/>".into(),
            ),
            "/unpair" => (
                403,
                "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"403\" status_message=\"Client certificate is not authenticated\"><error>unauthenticated</error></root>".into(),
            ),
            #[cfg(target_os = "linux")]
            "/applist" if authenticated => (200, linux_apps::xml(&self.profile)),
            #[cfg(not(target_os = "linux"))]
            "/applist" if authenticated => {
                let id = Self::desktop_id();
                (
                    200,
                    format!(
                        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><App><IsHdrSupported>0</IsHdrSupported><AppTitle>Desktop</AppTitle><ID>{id}</ID></App></root>"
                    ),
                )
            }
            "/launch" | "/resume" if authenticated && session_key(&q).is_none() => (
                400,
                "<root status_code=\"400\" status_message=\"invalid session key\"/>".into(),
            ),
            "/launch" | "/resume" if authenticated => {
                let (ri_key, ri_key_id) = session_key(&q).context("invalid session key")?;
                let owner = owner_der.context("missing authenticated owner")?;
                #[cfg(target_os = "linux")]
                let allow_takeover = linux_apps::takeover_allowed(&self.profile, &q);
                #[cfg(not(target_os = "linux"))]
                let allow_takeover = false;
                // Serialize owner checks, cancellation and port rebinding. A second
                // launcher must not observe an empty slot mid-replacement.
                let mut pending = self.pending_session.lock().unwrap_or_else(|e| e.into_inner());
                #[cfg(target_os = "linux")]
                let app = {
                    let current = pending.as_ref().filter(|s| !s.stopped.load(Ordering::Acquire));
                    let fallback = if path == "/resume" {
                        current.map_or(Self::desktop_id(), |s| s.app.id)
                    } else {
                        Self::desktop_id()
                    };
                    let id = q.get("appid").map_or(Some(fallback), |s| s.parse::<i32>().ok());
                    let selected = linux_apps::apps(&self.profile).into_iter().find(|app| {
                        Some(app.id) == id || (matches!(id, Some(0 | 1)) && app.id == Self::desktop_id())
                    });
                    let Some(app) = selected else {
                        return write_portable_http_xml(stream, 400, "<root status_code=\"400\" status_message=\"invalid application\"/>");
                    };
                    app
                };
                let prev_session = {
                    if !allow_takeover && pending
                        .as_ref()
                        .is_some_and(|p| !p.stopped.load(Ordering::Acquire) && p.owner != owner)
                    {
                        return write_portable_http_xml(
                            stream,
                            409,
                            "<root status_code=\"409\" status_message=\"session busy\"/>",
                        );
                    }
                    if !self.reserve_session_key(&ri_key) {
                        return write_portable_http_xml(
                            stream,
                            400,
                            "<root status_code=\"400\" status_message=\"new session key required\"/>",
                        );
                    }
                    pending.take()
                };
                if let Some(prev) = prev_session {
                    prev.shutdown();
                }
                let stream_obj =
                    PortableStream::new(&self.network, local, peer, self.port, ri_key, ri_key_id)?;
                let new_session = PortableSession::new(owner.to_vec(), stream_obj);
                #[cfg(target_os = "linux")]
                let new_session = {
                    let mut session = new_session;
                    session.app = app;
                    session.launch_app = path == "/launch";
                    session
                };
                *pending = Some(new_session);
                drop(pending);
                let rtsp_port = self.port + 21;
                let field = if path == "/resume" { "resume" } else { "gamesession" };
                let host_fmt = format_rtsp_authority(local, rtsp_port);
                (
                    200,
                    format!(
                        "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><sessionUrl0>rtspenc://{host_fmt}</sessionUrl0><{field}>1</{field}></root>"
                    ),
                )
            }
            "/cancel" if authenticated => {
                let cancelled = {
                    let mut pending = self.pending_session.lock().unwrap_or_else(|e| e.into_inner());
                    if pending.as_ref().is_some_and(|p| {
                        p.owner.as_slice() != owner_der.unwrap_or_default()
                            && !p.stopped.load(Ordering::Acquire)
                    }) {
                        return write_portable_http_xml(stream, 403, "");
                    }
                    pending.take()
                };
                if let Some(prev) = cancelled {
                    prev.shutdown();
                }
                (200, "<root status_code=\"200\"><cancel>1</cancel></root>".into())
            }
            "/applist" | "/launch" | "/resume" | "/cancel" => (403, String::new()),
            _ => (404, String::new()),
        };

        write_portable_http_xml(stream, code, &xml)
    }

    fn serve_socket(self: &Arc<Self>, socket: TcpStream, secure: bool) -> Result<()> {
        let _ = socket.set_nodelay(true);
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        let peer = socket.peer_addr()?;
        let local = socket.local_addr()?;
        let mut deadline_sock = DeadlineStream::new(
            socket,
            Instant::now() + Duration::from_secs(10),
            Some(Duration::from_secs(2)),
        );
        if !secure {
            let res = self.serve_http_request(&mut deadline_sock, peer, local, None);
            let _ = deadline_sock.get_ref().shutdown(std::net::Shutdown::Write);
            let _ = deadline_sock
                .get_ref()
                .set_read_timeout(Some(Duration::from_secs(2)));
            let _ = deadline_sock.get_mut().read(&mut [0u8; 64]);
            return res;
        }
        let (tls_cfg, paired) = self.identity.tls()?;
        let mut conn = ServerConnection::new(tls_cfg)?;
        while conn.is_handshaking() {
            let (rd, wr) = conn.complete_io(&mut deadline_sock)?;
            if rd == 0 && wr == 0 && conn.is_handshaking() {
                anyhow::bail!("TLS handshake EOF");
            }
        }
        let certificate = conn
            .peer_certificates()
            .and_then(|c| c.first())
            .context("missing client certificate")?;
        ensure!(paired.contains(certificate), "client certificate is not paired");
        let peer_cert = certificate.as_ref().to_vec();
        deadline_sock.set_deadline(Instant::now() + Duration::from_secs(10));
        let mut tls_stream = StreamOwned::new(conn, deadline_sock);
        self.serve_http_request(&mut tls_stream, peer, local, Some(&peer_cert))?;
        tls_stream.conn.send_close_notify();
        tls_stream.flush()?;
        let _ = tls_stream.sock.get_ref().shutdown(std::net::Shutdown::Write);
        let _ = tls_stream
            .sock
            .get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)));
        let _ = tls_stream.sock.get_mut().read(&mut [0u8; 64]);
        Ok(())
    }

    fn serve_rtsp_loop(self: Arc<Self>, listener: TcpListener) {
        for incoming in listener.incoming().flatten() {
            let Ok(peer) = incoming.peer_addr() else {
                continue;
            };
            let Some(peer_slot) = self.peers.try_acquire(peer.ip()) else {
                continue;
            };
            let Some(conn_guard) =
                ConnectionGuard::try_acquire(&self.connections, PORTABLE_MAX_CONNECTIONS)
            else {
                continue;
            };
            let host = Arc::clone(&self);
            thread::spawn(move || {
                let _peer_slot = peer_slot;
                let _conn_guard = conn_guard;
                let _ = host.handle_rtsp_client(incoming);
            });
        }
    }

    fn handle_rtsp_client(&self, stream: TcpStream) -> Result<()> {
        stream.set_write_timeout(Some(Duration::from_secs(10)))?;
        let peer = stream.peer_addr()?;
        let cloned_sock = Arc::new(stream.try_clone()?);
        // Winsock shutdown on a duplicated socket may leave an outstanding recv blocked.
        // Poll cancellation without losing partially received headers or payloads.
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut stream = DeadlineStream::new(stream, deadline, Some(Duration::from_millis(250)));
        let (key, session_stopped, session_stream) = {
            let pending = self.pending_session.lock().unwrap_or_else(|e| e.into_inner());
            let p = pending.as_ref().context("no pending RTSP session")?;
            if p.stopped.load(Ordering::Acquire) {
                anyhow::bail!("no pending RTSP session");
            }
            let mut sockets = p.rtsp_sockets.lock().unwrap_or_else(|e| e.into_inner());
            sockets.retain(|s| s.strong_count() != 0);
            sockets.push(Arc::downgrade(&cloned_sock));
            (p.key, Arc::clone(&p.stopped), Arc::clone(&p.stream))
        };
        // Linux clients may use a different CGNAT exit for RTSP. No state
        // changes occur until decode authenticates the record and request()
        // checks its sequence against the current session.
        if !cfg!(target_os = "linux") && !session_stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .permits(peer)
        {
            anyhow::bail!("no pending RTSP session");
        }
        loop {
            if session_stopped.load(Ordering::Acquire) {
                return Ok(());
            }
            let mut read_record = |mut dst: &mut [u8]| -> io::Result<()> {
                while !dst.is_empty() {
                    if session_stopped.load(Ordering::Acquire) {
                        return Err(io::ErrorKind::ConnectionReset.into());
                    }
                    match stream.read(dst) {
                        Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                        Ok(n) => dst = &mut dst[n..],
                        Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
                            && Instant::now() < deadline => continue,
                        Err(e) => return Err(e),
                    }
                }
                Ok(())
            };
            let mut hdr = [0; rtsp_record::HEADER];
            match read_record(&mut hdr) {
                Ok(()) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset
                    ) =>
                {
                    return Ok(());
                }
                Err(err) => return Err(err.into()),
            }
            let (seq, request) = crate::rtsp_request::decode(hdr, &key, |dst| {
                read_record(dst)?;
                Ok(())
            })?;
            let request_line = request.lines().next().unwrap_or_default();
            let method = request_line.split_whitespace().next().unwrap_or_default();
            let is_play = method == "PLAY";
            let client_close = request.lines().skip(1).any(|line| {
                let Some((name, val)) = line.split_once(':') else {
                    return false;
                };
                name.trim().eq_ignore_ascii_case("Connection")
                    && val.trim().eq_ignore_ascii_case("close")
            });
            let still_active = self
                .pending_session
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(&p.stream, &session_stream));
            ensure!(still_active, "session closed");
            let (outgoing, reply) = {
                let mut stream_guard = session_stream.lock().unwrap_or_else(|e| e.into_inner());
                ensure!(
                    stream_guard.key == key && !session_stopped.load(Ordering::Acquire)
                        && (cfg!(target_os = "linux") || stream_guard.permits(peer)),
                    "session closed"
                );
                stream_guard.request(seq, &request, self.platform.as_ref())?
            };
            #[cfg(target_os = "linux")]
            if is_play && reply.starts_with("RTSP/1.0 200 ") {
                let mut pending = self.pending_session.lock().unwrap_or_else(|e| e.into_inner());
                let session = pending.as_mut()
                    .filter(|s| Arc::ptr_eq(&s.stream, &session_stream) && !s.stopped.load(Ordering::Acquire))
                    .context("session closed")?;
                if std::mem::take(&mut session.launch_app) {
                    if let Err(err) = session.app.start() {
                        session.shutdown();
                        return Err(err).context("launch configured streaming application");
                    }
                }
            }
            let mut record = vec![0; rtsp_record::HEADER];
            record.extend_from_slice(reply.as_bytes());
            ensure!(
                rtsp_record::seal(&key, true, outgoing, &mut record),
                "RTSP seal failed"
            );
            stream.write_all(&record)?;
            stream.flush()?;
            if is_play || client_close || reply.starts_with("RTSP/1.0 500 ") {
                break;
            }
        }
        let _ = stream.get_ref().shutdown(std::net::Shutdown::Write);
        Ok(())
    }
}

trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

fn bind_portable_tcp(bind_ip: Option<IpAddr>, port: u16) -> io::Result<TcpListener> {
    if let Some(ip) = bind_ip {
        if ip != IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED) {
            return TcpListener::bind((ip, port));
        }
    }
    let v6_addr = SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), port);
    let try_dual_stack = || -> io::Result<TcpListener> {
        let socket = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::STREAM,
            Some(socket2::Protocol::TCP),
        )?;
        socket.set_reuse_address(true)?;
        socket.set_only_v6(false)?;
        socket.bind(&v6_addr.into())?;
        socket.listen(4096)?;
        Ok(socket.into())
    };
    match try_dual_stack() {
        Ok(listener) => Ok(listener),
        Err(err) if bind_ip.is_none() => {
            eprintln!("Dual-stack bind on [::]:{port} unavailable ({err}); falling back to 0.0.0.0:{port}");
            TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        }
        Err(err) => Err(err),
    }
}

pub fn run() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    #[cfg(target_os = "linux")]
    if args.get(1).is_some_and(|s| s == platform::linux_gst::MODE) {
        return platform::linux_gst::run(&args[2..]);
    }
    ensure!(
        args.len() >= 4,
        "usage: piulink-stream-host PROFILE HTTP_PORT HOST_NAME"
    );
    let profile = PathBuf::from(&args[1]);
    let port: u16 = args[2].parse()?;
    ensure!(port > 5 && port <= u16::MAX - 21, "invalid base port");
    let name = args[3].clone();

    let bind_ip: Option<IpAddr> = env::var("PIULINK_BIND_ADDRESS")
        .ok()
        .and_then(|v| v.parse().ok());

    #[cfg(target_os = "linux")]
    platform::linux::configure_encoder(
        linux_apps::setting(&profile, "encoder").unwrap_or_default().to_ascii_lowercase(),
        linux_apps::setting(&profile, "max_bitrate")
            .or_else(|| linux_apps::setting(&profile, "bitrate"))
            .and_then(|value| value.parse().ok()),
    );
    let identity = Identity::open_or_create(&profile)?;
    let platform = platform::active_backend();
    println!(
        "PiuLink Unified Host ({}) initialized profile {}",
        platform.os_name(),
        profile.display()
    );

    let http = bind_portable_tcp(bind_ip, port)?;
    let https = bind_portable_tcp(bind_ip, port - 5)?;
    let rtsp = bind_portable_tcp(bind_ip, port + 21)?;

    let host = Arc::new(PortableHost {
        #[cfg(target_os = "linux")]
        profile,
        identity,
        platform,
        name,
        port,
        connections: Arc::new(AtomicUsize::new(0)),
        peers: PeerLimiter::new(PORTABLE_MAX_CONNECTIONS_PER_PEER),
        network: MediaUdp::default(),
        used_keys: Mutex::default(),
        pending_session: Mutex::new(None),
    });

    let rtsp_host = Arc::clone(&host);
    thread::spawn(move || rtsp_host.serve_rtsp_loop(rtsp));

    let https_host = Arc::clone(&host);
    thread::spawn(move || {
        for sock in https.incoming().flatten() {
            let Ok(peer) = sock.peer_addr() else {
                continue;
            };
            let Some(peer_slot) = https_host.peers.try_acquire(peer.ip()) else {
                continue;
            };
            let Some(conn_guard) =
                ConnectionGuard::try_acquire(&https_host.connections, PORTABLE_MAX_CONNECTIONS)
            else {
                continue;
            };
            let h = Arc::clone(&https_host);
            thread::spawn(move || {
                let _peer_slot = peer_slot;
                let _conn_guard = conn_guard;
                let _ = h.serve_socket(sock, true);
            });
        }
    });

    let listening_addr = http.local_addr().ok();
    let listening_ip = listening_addr
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|| "::".into());
    #[cfg(target_os = "linux")]
    let _mdns_publisher = listening_addr.and_then(|addr| {
        linux_mdns::LinuxMdnsPublisher::start(host.name.clone(), addr, port)
    });
    println!("PiuLink Rust Host listening on {listening_ip} port {port}");
    for sock in http.incoming().flatten() {
        let Ok(peer) = sock.peer_addr() else {
            continue;
        };
        let Some(peer_slot) = host.peers.try_acquire(peer.ip()) else {
            continue;
        };
        let Some(conn_guard) =
            ConnectionGuard::try_acquire(&host.connections, PORTABLE_MAX_CONNECTIONS)
        else {
            continue;
        };
        let h = Arc::clone(&host);
        thread::spawn(move || {
            let _peer_slot = peer_slot;
            let _conn_guard = conn_guard;
            let _ = h.serve_socket(sock, false);
        });
    }
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
mod linux_mdns {
    use super::canonical_local_ip;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    #[cfg(target_os = "linux")]
    use std::{
        ffi::{c_char, c_int, c_void, CStr, CString},
        mem::transmute,
        process::{Command, Stdio},
        ptr::{null, null_mut},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, OnceLock,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };

    pub(super) const SERVICE_TYPE: &str = "_nvstream._tcp";
    const SERVICE_FQDN: &str = "_nvstream._tcp.local";
    const SERVICES_ENUM_FQDN: &str = "_services._dns-sd._udp.local";

    pub(super) fn sanitize_instance_name(name: &str) -> String {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return "PiuLink Linux".to_string();
        }
        let mut out = String::new();
        for ch in trimmed.chars() {
            if ch.is_control() || ch == '.' {
                continue;
            }
            if out.len() + ch.len_utf8() > 63 {
                break;
            }
            out.push(ch);
        }
        let clean = out.trim().to_string();
        if clean.is_empty() {
            "PiuLink Linux".to_string()
        } else {
            clean
        }
    }

    pub(super) fn sanitize_host_label(raw: &str) -> String {
        let base = raw.trim().split('.').next().unwrap_or("").trim();
        let mut out = String::new();
        for b in base.bytes().take(63) {
            match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' => out.push(b as char),
                b'_' | b' ' => out.push('-'),
                _ => {}
            }
        }
        let trimmed = out.trim_matches('-').to_string();
        if trimmed.is_empty() {
            "piulink-linux".to_string()
        } else {
            trimmed
        }
    }

    pub(super) fn encode_dns_name(fqdn: &str, out: &mut Vec<u8>) -> Option<()> {
        for label in fqdn.trim_end_matches('.').split('.') {
            if label.is_empty() || label.len() > 63 {
                return None;
            }
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        Some(())
    }

    pub(super) fn decode_dns_name(pkt: &[u8], mut pos: usize) -> Option<(String, usize)> {
        let mut labels = Vec::new();
        let mut jumped = false;
        let mut end_pos = pos;
        let mut hops = 0usize;
        loop {
            hops += 1;
            if hops > 64 || pos >= pkt.len() {
                return None;
            }
            let len = pkt[pos];
            if len == 0 {
                if !jumped {
                    end_pos = pos + 1;
                }
                break;
            }
            if (len & 0xC0) == 0xC0 {
                if pos + 1 >= pkt.len() {
                    return None;
                }
                let ptr = (((len as usize) & 0x3F) << 8) | (pkt[pos + 1] as usize);
                if !jumped {
                    end_pos = pos + 2;
                    jumped = true;
                }
                pos = ptr;
                continue;
            }
            if (len & 0xC0) != 0 {
                return None;
            }
            let l = len as usize;
            if pos + 1 + l > pkt.len() {
                return None;
            }
            let label = std::str::from_utf8(&pkt[pos + 1..pos + 1 + l]).ok()?;
            labels.push(label.to_string());
            pos += 1 + l;
            if !jumped {
                end_pos = pos;
            }
        }
        Some((labels.join("."), end_pos))
    }

    pub(super) fn query_matches_service(pkt: &[u8], instance_fqdn: &str, host_fqdn: &str) -> bool {
        if pkt.len() < 12 {
            return false;
        }
        let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
        if (flags & 0x8000) != 0 {
            // Ignore responses.
            return false;
        }
        let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]) as usize;
        let mut pos = 12usize;
        for _ in 0..qdcount.min(32) {
            let Some((qname, next_pos)) = decode_dns_name(pkt, pos) else {
                break;
            };
            if next_pos + 4 > pkt.len() {
                break;
            }
            let qtype = u16::from_be_bytes([pkt[next_pos], pkt[next_pos + 1]]);
            pos = next_pos + 4;
            // PTR=12, SRV=33, TXT=16, A=1, ANY=255
            if qname.eq_ignore_ascii_case(SERVICE_FQDN) && matches!(qtype, 12 | 255) {
                return true;
            }
            if qname.eq_ignore_ascii_case(SERVICES_ENUM_FQDN) && matches!(qtype, 12 | 255) {
                return true;
            }
            if qname.eq_ignore_ascii_case(instance_fqdn) && matches!(qtype, 33 | 16 | 255) {
                return true;
            }
            if qname.eq_ignore_ascii_case(host_fqdn) && matches!(qtype, 1 | 255) {
                return true;
            }
        }
        false
    }

    pub(super) fn build_mdns_announcement(
        instance_name: &str,
        host_label: &str,
        port: u16,
        ipv4s: &[Ipv4Addr],
        ttl_secs: u32,
    ) -> Option<Vec<u8>> {
        if ipv4s.is_empty() {
            return None;
        }
        let clean_inst = sanitize_instance_name(instance_name);
        let clean_host = sanitize_host_label(host_label);
        let instance_fqdn = format!("{clean_inst}.{SERVICE_FQDN}");
        let host_fqdn = format!("{clean_host}.local");

        let mut pkt = Vec::with_capacity(256);
        let ancount = (3 + ipv4s.len()) as u16;
        pkt.extend_from_slice(&0u16.to_be_bytes()); // ID = 0
        pkt.extend_from_slice(&0x8400u16.to_be_bytes()); // QR=1, AA=1
        pkt.extend_from_slice(&0u16.to_be_bytes()); // QDCOUNT
        pkt.extend_from_slice(&ancount.to_be_bytes()); // ANCOUNT
        pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
        pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT

        // 1. PTR: _nvstream._tcp.local -> <instance>._nvstream._tcp.local
        encode_dns_name(SERVICE_FQDN, &mut pkt)?;
        pkt.extend_from_slice(&12u16.to_be_bytes()); // PTR
        pkt.extend_from_slice(&0x0001u16.to_be_bytes()); // IN (shared PTR, no cache-flush)
        pkt.extend_from_slice(&ttl_secs.to_be_bytes());
        let mut ptr_rdata = Vec::new();
        encode_dns_name(&instance_fqdn, &mut ptr_rdata)?;
        pkt.extend_from_slice(&(ptr_rdata.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&ptr_rdata);

        // 2. SRV: <instance>._nvstream._tcp.local -> 0 0 <port> <host>.local
        encode_dns_name(&instance_fqdn, &mut pkt)?;
        pkt.extend_from_slice(&33u16.to_be_bytes()); // SRV
        pkt.extend_from_slice(&0x8001u16.to_be_bytes()); // IN + cache-flush
        pkt.extend_from_slice(&ttl_secs.min(120).to_be_bytes());
        let mut srv_rdata = Vec::new();
        srv_rdata.extend_from_slice(&0u16.to_be_bytes()); // priority
        srv_rdata.extend_from_slice(&0u16.to_be_bytes()); // weight
        srv_rdata.extend_from_slice(&port.to_be_bytes());
        encode_dns_name(&host_fqdn, &mut srv_rdata)?;
        pkt.extend_from_slice(&(srv_rdata.len() as u16).to_be_bytes());
        pkt.extend_from_slice(&srv_rdata);

        // 3. TXT: <instance>._nvstream._tcp.local -> single empty TXT string (0x00)
        encode_dns_name(&instance_fqdn, &mut pkt)?;
        pkt.extend_from_slice(&16u16.to_be_bytes()); // TXT
        pkt.extend_from_slice(&0x8001u16.to_be_bytes()); // IN + cache-flush
        pkt.extend_from_slice(&ttl_secs.to_be_bytes());
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.push(0);

        // 4. A records: <host>.local -> each LAN IPv4
        for ip in ipv4s {
            encode_dns_name(&host_fqdn, &mut pkt)?;
            pkt.extend_from_slice(&1u16.to_be_bytes()); // A
            pkt.extend_from_slice(&0x8001u16.to_be_bytes()); // IN + cache-flush
            pkt.extend_from_slice(&ttl_secs.min(120).to_be_bytes());
            pkt.extend_from_slice(&4u16.to_be_bytes());
            pkt.extend_from_slice(&ip.octets());
        }

        Some(pkt)
    }

    #[cfg(target_os = "linux")]
    #[allow(non_snake_case)]
    struct LibSdBusAvahi {
        sd_bus_open_system: unsafe extern "C" fn(*mut *mut c_void) -> c_int,
        sd_bus_flush_close_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        sd_bus_set_method_call_timeout: unsafe extern "C" fn(*mut c_void, u64) -> c_int,
        sd_bus_message_new_method_call: unsafe extern "C" fn(
            *mut c_void,
            *mut *mut c_void,
            *const c_char,
            *const c_char,
            *const c_char,
            *const c_char,
        ) -> c_int,
        sd_bus_message_append_basic:
            unsafe extern "C" fn(*mut c_void, c_char, *const c_void) -> c_int,
        sd_bus_message_open_container:
            unsafe extern "C" fn(*mut c_void, c_char, *const c_char) -> c_int,
        sd_bus_message_close_container: unsafe extern "C" fn(*mut c_void) -> c_int,
        sd_bus_message_read_basic:
            unsafe extern "C" fn(*mut c_void, c_char, *mut c_void) -> c_int,
        sd_bus_message_unref: unsafe extern "C" fn(*mut c_void) -> *mut c_void,
        sd_bus_call: unsafe extern "C" fn(
            *mut c_void,
            *mut c_void,
            u64,
            *mut c_void,
            *mut *mut c_void,
        ) -> c_int,
        sd_bus_process: unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> c_int,
        sd_bus_wait: unsafe extern "C" fn(*mut c_void, u64) -> c_int,
    }

    #[cfg(target_os = "linux")]
    unsafe impl Send for LibSdBusAvahi {}
    #[cfg(target_os = "linux")]
    unsafe impl Sync for LibSdBusAvahi {}

    #[cfg(target_os = "linux")]
    fn load_sdbus_avahi() -> Option<&'static LibSdBusAvahi> {
        static LIB: OnceLock<Option<LibSdBusAvahi>> = OnceLock::new();
        LIB.get_or_init(|| unsafe {
            let raw = libc::dlopen(c"libsystemd.so.0".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
            if raw.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:literal) => {{
                    let p = libc::dlsym(raw, $name.as_ptr());
                    if p.is_null() {
                        let _ = libc::dlclose(raw);
                        return None;
                    }
                    transmute(p)
                }};
            }
            Some(LibSdBusAvahi {
                sd_bus_open_system: sym!(c"sd_bus_open_system"),
                sd_bus_flush_close_unref: sym!(c"sd_bus_flush_close_unref"),
                sd_bus_set_method_call_timeout: sym!(c"sd_bus_set_method_call_timeout"),
                sd_bus_message_new_method_call: sym!(c"sd_bus_message_new_method_call"),
                sd_bus_message_append_basic: sym!(c"sd_bus_message_append_basic"),
                sd_bus_message_open_container: sym!(c"sd_bus_message_open_container"),
                sd_bus_message_close_container: sym!(c"sd_bus_message_close_container"),
                sd_bus_message_read_basic: sym!(c"sd_bus_message_read_basic"),
                sd_bus_message_unref: sym!(c"sd_bus_message_unref"),
                sd_bus_call: sym!(c"sd_bus_call"),
                sd_bus_process: sym!(c"sd_bus_process"),
                sd_bus_wait: sym!(c"sd_bus_wait"),
            })
        })
        .as_ref()
    }

    #[cfg(target_os = "linux")]
    const AVAHI_DEST: &CStr = c"org.freedesktop.Avahi";
    #[cfg(target_os = "linux")]
    const AVAHI_SERVER_PATH: &CStr = c"/";
    #[cfg(target_os = "linux")]
    const AVAHI_SERVER_IFACE: &CStr = c"org.freedesktop.Avahi.Server";
    #[cfg(target_os = "linux")]
    const AVAHI_GROUP_IFACE: &CStr = c"org.freedesktop.Avahi.EntryGroup";
    #[cfg(target_os = "linux")]
    const AVAHI_CALL_TIMEOUT_USEC: u64 = 3_000_000;

    #[cfg(target_os = "linux")]
    struct AvahiBusGuard {
        raw: *mut c_void,
        lib: &'static LibSdBusAvahi,
    }

    #[cfg(target_os = "linux")]
    unsafe impl Send for AvahiBusGuard {}

    #[cfg(target_os = "linux")]
    impl Drop for AvahiBusGuard {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe {
                    (self.lib.sd_bus_flush_close_unref)(self.raw);
                }
                self.raw = null_mut();
            }
        }
    }

    #[cfg(target_os = "linux")]
    struct AvahiMsgGuard {
        raw: *mut c_void,
        lib: &'static LibSdBusAvahi,
    }

    #[cfg(target_os = "linux")]
    impl Drop for AvahiMsgGuard {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe {
                    (self.lib.sd_bus_message_unref)(self.raw);
                }
                self.raw = null_mut();
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn avahi_alternative_name(
        lib: &'static LibSdBusAvahi,
        bus: *mut c_void,
        current: &str,
    ) -> Option<String> {
        let cur_c = CString::new(current).ok()?;
        unsafe {
            let mut msg_raw = null_mut();
            if (lib.sd_bus_message_new_method_call)(
                bus,
                &mut msg_raw,
                AVAHI_DEST.as_ptr(),
                AVAHI_SERVER_PATH.as_ptr(),
                AVAHI_SERVER_IFACE.as_ptr(),
                c"GetAlternativeServiceName".as_ptr(),
            ) < 0
            {
                return None;
            }
            let msg = AvahiMsgGuard { raw: msg_raw, lib };
            if (lib.sd_bus_message_append_basic)(msg.raw, b's' as c_char, cur_c.as_ptr().cast()) < 0
            {
                return None;
            }
            let mut reply_raw = null_mut();
            if (lib.sd_bus_call)(bus, msg.raw, AVAHI_CALL_TIMEOUT_USEC, null_mut(), &mut reply_raw)
                < 0
                || reply_raw.is_null()
            {
                return None;
            }
            let reply = AvahiMsgGuard {
                raw: reply_raw,
                lib,
            };
            let mut out_ptr: *const c_char = null();
            if (lib.sd_bus_message_read_basic)(
                reply.raw,
                b's' as c_char,
                (&raw mut out_ptr).cast(),
            ) <= 0
                || out_ptr.is_null()
            {
                return None;
            }
            Some(CStr::from_ptr(out_ptr).to_string_lossy().into_owned())
        }
    }

    #[cfg(target_os = "linux")]
    fn avahi_group_simple_call(
        lib: &'static LibSdBusAvahi,
        bus: *mut c_void,
        group_path: &CStr,
        method: &CStr,
    ) -> bool {
        unsafe {
            let mut msg_raw = null_mut();
            if (lib.sd_bus_message_new_method_call)(
                bus,
                &mut msg_raw,
                AVAHI_DEST.as_ptr(),
                group_path.as_ptr(),
                AVAHI_GROUP_IFACE.as_ptr(),
                method.as_ptr(),
            ) < 0
            {
                return false;
            }
            let msg = AvahiMsgGuard { raw: msg_raw, lib };
            let mut reply_raw = null_mut();
            let rc = (lib.sd_bus_call)(
                bus,
                msg.raw,
                AVAHI_CALL_TIMEOUT_USEC,
                null_mut(),
                &mut reply_raw,
            );
            if !reply_raw.is_null() {
                drop(AvahiMsgGuard {
                    raw: reply_raw,
                    lib,
                });
            }
            rc >= 0
        }
    }

    #[cfg(target_os = "linux")]
    fn avahi_add_service(
        lib: &'static LibSdBusAvahi,
        bus: *mut c_void,
        group_path: &CStr,
        service_name: &str,
        service_type: &str,
        port: u16,
    ) -> bool {
        let Ok(name_c) = CString::new(service_name) else {
            return false;
        };
        let Ok(type_c) = CString::new(service_type) else {
            return false;
        };
        let empty = c"";
        let iface: i32 = -1; // AVAHI_IF_UNSPEC
        let proto: i32 = -1; // AVAHI_PROTO_UNSPEC
        let flags: u32 = 0;
        unsafe {
            let mut msg_raw = null_mut();
            if (lib.sd_bus_message_new_method_call)(
                bus,
                &mut msg_raw,
                AVAHI_DEST.as_ptr(),
                group_path.as_ptr(),
                AVAHI_GROUP_IFACE.as_ptr(),
                c"AddService".as_ptr(),
            ) < 0
            {
                return false;
            }
            let msg = AvahiMsgGuard { raw: msg_raw, lib };
            let ok = (lib.sd_bus_message_append_basic)(
                msg.raw,
                b'i' as c_char,
                (&raw const iface).cast(),
            ) >= 0
                && (lib.sd_bus_message_append_basic)(
                    msg.raw,
                    b'i' as c_char,
                    (&raw const proto).cast(),
                ) >= 0
                && (lib.sd_bus_message_append_basic)(
                    msg.raw,
                    b'u' as c_char,
                    (&raw const flags).cast(),
                ) >= 0
                && (lib.sd_bus_message_append_basic)(
                    msg.raw,
                    b's' as c_char,
                    name_c.as_ptr().cast(),
                ) >= 0
                && (lib.sd_bus_message_append_basic)(
                    msg.raw,
                    b's' as c_char,
                    type_c.as_ptr().cast(),
                ) >= 0
                && (lib.sd_bus_message_append_basic)(
                    msg.raw,
                    b's' as c_char,
                    empty.as_ptr().cast(),
                ) >= 0
                && (lib.sd_bus_message_append_basic)(
                    msg.raw,
                    b's' as c_char,
                    empty.as_ptr().cast(),
                ) >= 0
                && (lib.sd_bus_message_append_basic)(
                    msg.raw,
                    b'q' as c_char,
                    (&raw const port).cast(),
                ) >= 0
                && (lib.sd_bus_message_open_container)(msg.raw, b'a' as c_char, c"ay".as_ptr())
                    >= 0
                && (lib.sd_bus_message_close_container)(msg.raw) >= 0;
            if !ok {
                return false;
            }
            let mut reply_raw = null_mut();
            let rc = (lib.sd_bus_call)(
                bus,
                msg.raw,
                AVAHI_CALL_TIMEOUT_USEC,
                null_mut(),
                &mut reply_raw,
            );
            if !reply_raw.is_null() {
                drop(AvahiMsgGuard {
                    raw: reply_raw,
                    lib,
                });
            }
            rc >= 0
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) fn try_start_avahi_dbus(
        name: &str,
        service_type: &str,
        port: u16,
    ) -> Option<(Arc<AtomicBool>, JoinHandle<()>)> {
        let lib = load_sdbus_avahi()?;
        let mut bus_raw = null_mut();
        if unsafe { (lib.sd_bus_open_system)(&mut bus_raw) } < 0 || bus_raw.is_null() {
            return None;
        }
        unsafe {
            (lib.sd_bus_set_method_call_timeout)(bus_raw, AVAHI_CALL_TIMEOUT_USEC);
        }
        let bus = AvahiBusGuard { raw: bus_raw, lib };

        let group_path_c = unsafe {
            let mut msg_raw = null_mut();
            if (lib.sd_bus_message_new_method_call)(
                bus.raw,
                &mut msg_raw,
                AVAHI_DEST.as_ptr(),
                AVAHI_SERVER_PATH.as_ptr(),
                AVAHI_SERVER_IFACE.as_ptr(),
                c"EntryGroupNew".as_ptr(),
            ) < 0
            {
                return None;
            }
            let msg = AvahiMsgGuard { raw: msg_raw, lib };
            let mut reply_raw = null_mut();
            if (lib.sd_bus_call)(
                bus.raw,
                msg.raw,
                AVAHI_CALL_TIMEOUT_USEC,
                null_mut(),
                &mut reply_raw,
            ) < 0
                || reply_raw.is_null()
            {
                return None;
            }
            let reply = AvahiMsgGuard {
                raw: reply_raw,
                lib,
            };
            let mut path_ptr: *const c_char = null();
            if (lib.sd_bus_message_read_basic)(
                reply.raw,
                b'o' as c_char,
                (&raw mut path_ptr).cast(),
            ) <= 0
                || path_ptr.is_null()
            {
                return None;
            }
            CString::new(CStr::from_ptr(path_ptr).to_bytes()).ok()?
        };

        let mut candidate_name = sanitize_instance_name(name);
        let mut added = false;
        for _ in 0..4 {
            if avahi_add_service(
                lib,
                bus.raw,
                group_path_c.as_c_str(),
                &candidate_name,
                service_type,
                port,
            ) && avahi_group_simple_call(lib, bus.raw, group_path_c.as_c_str(), c"Commit")
            {
                added = true;
                break;
            }
            let _ = avahi_group_simple_call(lib, bus.raw, group_path_c.as_c_str(), c"Reset");
            candidate_name = avahi_alternative_name(lib, bus.raw, &candidate_name)
                .unwrap_or_else(|| format!("{candidate_name} (2)"));
        }
        if !added {
            let _ = avahi_group_simple_call(lib, bus.raw, group_path_c.as_c_str(), c"Free");
            return None;
        }

        eprintln!(
            "[piulink-mdns] registered '{candidate_name}.{service_type}.local' on port {port} via Avahi D-Bus"
        );
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("piulink-avahi-mdns".into())
            .spawn(move || {
                let bus = bus;
                while !stop_bg.load(Ordering::Acquire) {
                    unsafe {
                        loop {
                            let mut msg_raw = null_mut();
                            let rc = (lib.sd_bus_process)(bus.raw, &mut msg_raw);
                            if !msg_raw.is_null() {
                                drop(AvahiMsgGuard { raw: msg_raw, lib });
                            }
                            if rc <= 0 {
                                break;
                            }
                        }
                        let _ = (lib.sd_bus_wait)(bus.raw, 200_000);
                    }
                }
                let _ = avahi_group_simple_call(lib, bus.raw, group_path_c.as_c_str(), c"Free");
            })
            .ok()?;
        Some((stop, worker))
    }

    #[cfg(target_os = "linux")]
    fn enumerate_lan_ipv4s() -> Vec<Ipv4Addr> {
        let mut out = Vec::new();
        unsafe {
            let mut ifap: *mut libc::ifaddrs = null_mut();
            if libc::getifaddrs(&mut ifap) != 0 || ifap.is_null() {
                return out;
            }
            let mut cur = ifap;
            while !cur.is_null() {
                let ifa = &*cur;
                let flags = ifa.ifa_flags as i32;
                if (flags & libc::IFF_UP) != 0
                    && (flags & libc::IFF_LOOPBACK) == 0
                    && (flags & libc::IFF_MULTICAST) != 0
                    && !ifa.ifa_addr.is_null()
                {
                    let sa = std::ptr::read_unaligned(ifa.ifa_addr);
                    if sa.sa_family as i32 == libc::AF_INET {
                        let sin =
                            std::ptr::read_unaligned(ifa.ifa_addr as *const libc::sockaddr_in);
                        let ip = Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes());
                        if !ip.is_loopback() && !ip.is_unspecified() && !out.contains(&ip) {
                            out.push(ip);
                        }
                    }
                }
                cur = ifa.ifa_next;
            }
            libc::freeifaddrs(ifap);
        }
        out
    }

    #[cfg(target_os = "linux")]
    fn read_linux_hostname() -> String {
        for path in ["/proc/sys/kernel/hostname", "/etc/hostname"] {
            if let Ok(raw) = std::fs::read_to_string(path) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    return sanitize_host_label(trimmed);
                }
            }
        }
        "piulink-linux".to_string()
    }

    #[cfg(target_os = "linux")]
    fn try_start_udp_mdns_responder(
        name: &str,
        port: u16,
    ) -> Option<(Arc<AtomicBool>, JoinHandle<()>)> {
        let mcast_v4 = Ipv4Addr::new(224, 0, 0, 251);
        let sock = socket2::Socket::new(
            socket2::Domain::IPV4,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )
        .ok()?;
        let _ = sock.set_reuse_address(true);
        unsafe {
            use std::os::fd::AsRawFd;
            let one: libc::c_int = 1;
            let _ = libc::setsockopt(
                sock.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_REUSEPORT,
                (&raw const one).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        sock.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 5353).into())
            .ok()?;
        let udp: std::net::UdpSocket = sock.into();
        let _ = udp.set_multicast_ttl_v4(255);
        let _ = udp.set_read_timeout(Some(Duration::from_millis(250)));

        let lan_ips = enumerate_lan_ipv4s();
        if lan_ips.is_empty() {
            let _ = udp.join_multicast_v4(&mcast_v4, &Ipv4Addr::UNSPECIFIED);
        } else {
            for ip in &lan_ips {
                let _ = udp.join_multicast_v4(&mcast_v4, ip);
            }
        }

        let clean_inst = sanitize_instance_name(name);
        let log_inst = clean_inst.clone();
        let host_label = read_linux_hostname();
        let instance_fqdn = format!("{clean_inst}.{SERVICE_FQDN}");
        let host_fqdn = format!("{host_label}.local");
        let mcast_dest = SocketAddr::new(IpAddr::V4(mcast_v4), 5353);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let worker = thread::Builder::new()
            .name("piulink-udp-mdns".into())
            .spawn(move || {
                let ips = enumerate_lan_ipv4s();
                if let Some(pkt) =
                    build_mdns_announcement(&clean_inst, &host_label, port, &ips, 120)
                {
                    let _ = udp.send_to(&pkt, mcast_dest);
                }
                let mut buf = [0u8; 1500];
                while !stop_bg.load(Ordering::Acquire) {
                    if let Ok((n, peer)) = udp.recv_from(&mut buf) {
                        if query_matches_service(&buf[..n], &instance_fqdn, &host_fqdn) {
                            let cur_ips = enumerate_lan_ipv4s();
                            if let Some(pkt) = build_mdns_announcement(
                                &clean_inst,
                                &host_label,
                                port,
                                &cur_ips,
                                120,
                            ) {
                                let dest = if peer.port() == 5353 { mcast_dest } else { peer };
                                let _ = udp.send_to(&pkt, dest);
                            }
                        }
                    }
                }
                // Goodbye packet (TTL = 0)
                let cur_ips = enumerate_lan_ipv4s();
                if let Some(pkt) =
                    build_mdns_announcement(&clean_inst, &host_label, port, &cur_ips, 0)
                {
                    let _ = udp.send_to(&pkt, mcast_dest);
                }
            })
            .ok()?;
        eprintln!(
            "[piulink-mdns] started fallback UDP :5353 mDNS responder for '{log_inst}.{SERVICE_FQDN}' port {port}"
        );
        Some((stop, worker))
    }

    #[cfg(target_os = "linux")]
    pub(super) struct LinuxMdnsPublisher {
        stop: Option<Arc<AtomicBool>>,
        worker: Option<JoinHandle<()>>,
        cli_child: Option<std::process::Child>,
    }

    #[cfg(target_os = "linux")]
    impl LinuxMdnsPublisher {
        pub(super) fn start(name: String, local_addr: SocketAddr, port: u16) -> Option<Self> {
            let ip = canonical_local_ip(local_addr);
            if ip.is_loopback() {
                return None;
            }
            if let Some((stop, worker)) = try_start_avahi_dbus(&name, SERVICE_TYPE, port) {
                return Some(Self {
                    stop: Some(stop),
                    worker: Some(worker),
                    cli_child: None,
                });
            }
            let clean_name = sanitize_instance_name(&name);
            if let Ok(child) = Command::new("avahi-publish-service")
                .args([&clean_name, SERVICE_TYPE, &port.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                eprintln!(
                    "[piulink-mdns] registered '{clean_name}.{SERVICE_TYPE}.local' on port {port} via avahi-publish-service"
                );
                return Some(Self {
                    stop: None,
                    worker: None,
                    cli_child: Some(child),
                });
            }
            if let Some((stop, worker)) = try_start_udp_mdns_responder(&clean_name, port) {
                return Some(Self {
                    stop: Some(stop),
                    worker: Some(worker),
                    cli_child: None,
                });
            }
            None
        }
    }

    #[cfg(target_os = "linux")]
    impl Drop for LinuxMdnsPublisher {
        fn drop(&mut self) {
            if let Some(stop) = self.stop.take() {
                stop.store(true, Ordering::Release);
            }
            if let Some(mut child) = self.cli_child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            if let Some(worker) = self.worker.take() {
                let _ = worker.join();
            }
        }
    }

    #[cfg(test)]
    mod mdns_tests {
        use super::*;

        #[test]
        fn mdns_wire_announcement_and_query_matching_work() {
            let ips = [Ipv4Addr::new(192, 168, 1, 30)];
            let pkt = build_mdns_announcement(
                "PiuLink Linux atipiu-home",
                "atipiu-home",
                48989,
                &ips,
                120,
            )
            .expect("build mDNS announcement");
            assert_eq!(u16::from_be_bytes([pkt[2], pkt[3]]), 0x8400);
            assert_eq!(u16::from_be_bytes([pkt[6], pkt[7]]), 4); // PTR + SRV + TXT + 1 A

            // Build a DNS PTR query for _nvstream._tcp.local
            let mut query = vec![
                0x00, 0x00, // ID
                0x00, 0x00, // standard query
                0x00, 0x01, // QDCOUNT=1
                0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            ];
            encode_dns_name("_nvstream._tcp.local", &mut query).unwrap();
            query.extend_from_slice(&12u16.to_be_bytes()); // PTR
            query.extend_from_slice(&1u16.to_be_bytes()); // IN

            assert!(query_matches_service(
                &query,
                "PiuLink Linux atipiu-home._nvstream._tcp.local",
                "atipiu-home.local"
            ));
            // Response packet (QR=1) must never trigger responder loop
            assert!(!query_matches_service(
                &pkt,
                "PiuLink Linux atipiu-home._nvstream._tcp.local",
                "atipiu-home.local"
            ));
        }

        #[cfg(target_os = "linux")]
        #[test]
        fn avahi_dbus_registers_and_cleanly_withdraws_ephemeral_test_service() {
            // Uses an isolated test service type `_piulink-ut._tcp` on port 59999 so
            // any live `_nvstream._tcp` host on 192.168.1.30 is completely untouched.
            if let Some((stop, worker)) =
                try_start_avahi_dbus("PiuLink Unit Test", "_piulink-ut._tcp", 59999)
            {
                stop.store(true, Ordering::Release);
                worker.join().unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn udp_pacer_sleeps_between_batches() {
        let mut pacer = UdpVideoPacer::new();
        let stopped = AtomicBool::new(false);
        let pkt = [0xABu8; 64];
        let mut sleeps = Vec::new();
        let mut sent = 0usize;
        let total = UDP_VIDEO_BATCH_SIZE * 2 + 1;

        for _ in 0..total {
            let ok = pacer
                .send_packet_with_sleep(
                    &pkt,
                    &stopped,
                    |buf| {
                        sent += 1;
                        Ok(buf.len())
                    },
                    |d| sleeps.push(d),
                )
                .unwrap();
            assert!(ok);
        }

        assert_eq!(sent, total);
        assert_eq!(sleeps, vec![UDP_VIDEO_BATCH_SLEEP, UDP_VIDEO_BATCH_SLEEP]);
    }

    #[test]
    fn udp_pacer_retries_would_block_until_success() {
        let mut pacer = UdpVideoPacer::new();
        let stopped = AtomicBool::new(false);
        let pkt = [0xCDu8; 32];
        let mut attempts = 0usize;
        let mut sleeps = Vec::new();

        let ok = pacer
            .send_packet_with_sleep(
                &pkt,
                &stopped,
                |buf| {
                    attempts += 1;
                    if attempts <= 3 {
                        Err(io::Error::from(io::ErrorKind::WouldBlock))
                    } else {
                        Ok(buf.len())
                    }
                },
                |d| sleeps.push(d),
            )
            .unwrap();

        assert!(ok);
        assert_eq!(attempts, 4);
        assert_eq!(sleeps, vec![UDP_VIDEO_WOULD_BLOCK_SLEEP; 3]);
    }

    #[test]
    fn udp_pacer_caps_would_block_retries_at_limit() {
        let mut pacer = UdpVideoPacer::new();
        let stopped = AtomicBool::new(false);
        let pkt = [0xEFu8; 32];
        let mut attempts = 0usize;
        let mut sleeps = Vec::new();

        let ok = pacer
            .send_packet_with_sleep(
                &pkt,
                &stopped,
                |_| {
                    attempts += 1;
                    Err(io::Error::from(io::ErrorKind::WouldBlock))
                },
                |d| sleeps.push(d),
            )
            .unwrap();

        assert!(!ok);
        assert_eq!(attempts, UDP_VIDEO_WOULD_BLOCK_RETRIES);
        assert_eq!(sleeps.len(), UDP_VIDEO_WOULD_BLOCK_RETRIES - 1);
        assert!(sleeps.iter().all(|&d| d == UDP_VIDEO_WOULD_BLOCK_SLEEP));
    }

    #[test]
    fn udp_pacer_aborts_immediately_when_stopped() {
        let mut pacer = UdpVideoPacer::new();
        let stopped = AtomicBool::new(true);
        let pkt = [0x11u8; 16];
        let mut calls = 0usize;
        let mut sleeps = 0usize;

        let ok = pacer
            .send_packet_with_sleep(
                &pkt,
                &stopped,
                |buf| {
                    calls += 1;
                    Ok(buf.len())
                },
                |_| sleeps += 1,
            )
            .unwrap();
        assert!(!ok);
        assert_eq!(calls, 0);
        assert_eq!(sleeps, 0);

        // Stop triggered mid-retry aborts before further retries.
        stopped.store(false, Ordering::Release);
        let ok = pacer
            .send_packet_with_sleep(
                &pkt,
                &stopped,
                |_| {
                    calls += 1;
                    if calls == 2 {
                        stopped.store(true, Ordering::Release);
                    }
                    Err(io::Error::from(io::ErrorKind::WouldBlock))
                },
                |_| sleeps += 1,
            )
            .unwrap();
        assert!(!ok);
        assert_eq!(calls, 2);
        assert_eq!(sleeps, 1);

        // Stop triggered during inter-batch sleep aborts before sending packet 7.
        let mut batch_pacer = UdpVideoPacer::new();
        stopped.store(false, Ordering::Release);
        for _ in 0..UDP_VIDEO_BATCH_SIZE {
            assert!(batch_pacer
                .send_packet_with_sleep(&pkt, &stopped, |buf| Ok(buf.len()), |_| {})
                .unwrap());
        }
        let mut post_sleep_calls = 0usize;
        let ok = batch_pacer
            .send_packet_with_sleep(
                &pkt,
                &stopped,
                |buf| {
                    post_sleep_calls += 1;
                    Ok(buf.len())
                },
                |_| stopped.store(true, Ordering::Release),
            )
            .unwrap();
        assert!(!ok);
        assert_eq!(post_sleep_calls, 0);
    }

    #[test]
    fn udp_pacer_propagates_partial_and_fatal_errors() {
        let mut pacer = UdpVideoPacer::new();
        let stopped = AtomicBool::new(false);
        let pkt = [0x22u8; 16];

        let partial = pacer
            .send_packet_with_sleep(&pkt, &stopped, |buf| Ok(buf.len() - 1), |_| {})
            .unwrap_err();
        assert_eq!(partial.kind(), io::ErrorKind::WriteZero);

        let mut attempts = 0usize;
        let fatal = pacer
            .send_packet_with_sleep(
                &pkt,
                &stopped,
                |_| {
                    attempts += 1;
                    Err(io::Error::from(io::ErrorKind::BrokenPipe))
                },
                |_| {},
            )
            .unwrap_err();
        assert_eq!(fatal.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(attempts, 1);
    }

    #[test]
    fn udp_pacer_retries_interrupted_and_drops_transient_udp_errors() {
        let mut pacer = UdpVideoPacer::new();
        let stopped = AtomicBool::new(false);
        let pkt = [0x33u8; 16];
        let mut attempts = 0usize;
        let mut sleeps = 0usize;

        let ok = pacer
            .send_packet_with_sleep(
                &pkt,
                &stopped,
                |buf| {
                    attempts += 1;
                    if attempts == 1 {
                        Err(io::Error::from(io::ErrorKind::Interrupted))
                    } else {
                        Ok(buf.len())
                    }
                },
                |_| sleeps += 1,
            )
            .unwrap();
        assert!(ok);
        assert_eq!(attempts, 2);
        assert_eq!(sleeps, 0);

        for kind in [
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
            io::ErrorKind::NetworkDown,
        ] {
            let sent = pacer
                .send_packet_with_sleep(&pkt, &stopped, |_| Err(io::Error::from(kind)), |_| {})
                .unwrap();
            assert!(!sent, "{kind:?} must drop packet instead of crashing session");
        }
    }

    #[test]
    fn portable_rtsp_keeps_connection_alive_for_multiple_requests() {
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::open_or_create(dir.path()).unwrap();
        let host = PortableHost {
            #[cfg(target_os = "linux")]
            profile: dir.path().to_owned(),
            identity,
            platform: platform::active_backend(),
            name: "PortableTest".into(),
            port: 48989,
            connections: Arc::new(AtomicUsize::new(0)),
            peers: PeerLimiter::new(PORTABLE_MAX_CONNECTIONS_PER_PEER),
            network: MediaUdp::default(),
            used_keys: Mutex::default(),
            pending_session: Mutex::new(None),
        };
        let key = [0x42u8; 16];
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let local = addr;
        let stream =
            PortableStream::new(&host.network, local, local, host.port, key, 1).unwrap();
        *host.pending_session.lock().unwrap() =
            Some(PortableSession::new(b"owner".to_vec(), stream));

        let client = thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut send_req = |seq: u32, raw: &str| -> String {
                let mut rec = vec![0u8; rtsp_record::HEADER];
                rec.extend_from_slice(raw.as_bytes());
                assert!(rtsp_record::seal(&key, false, seq, &mut rec));
                s.write_all(&rec).unwrap();
                let mut hdr = [0u8; rtsp_record::HEADER];
                s.read_exact(&mut hdr).unwrap();
                let payload_len =
                    rtsp_record::encrypted_payload_length(hdr[..4].try_into().unwrap()).unwrap()
                        as usize;
                let mut rec = vec![0u8; rtsp_record::HEADER + payload_len];
                rec[..rtsp_record::HEADER].copy_from_slice(&hdr);
                s.read_exact(&mut rec[rtsp_record::HEADER..]).unwrap();
                assert!(rtsp_record::open(&key, true, &mut rec));
                String::from_utf8(rec.split_off(rtsp_record::HEADER)).unwrap()
            };
            let r1 = send_req(1, "OPTIONS rtsp://127.0.0.1:49010 RTSP/1.0\r\nCSeq: 1\r\n\r\n");
            assert!(r1.starts_with("RTSP/1.0 200 OK\r\n"), "r1={r1}");
            let r2 = send_req(2, "DESCRIBE rtsp://127.0.0.1:49010 RTSP/1.0\r\nCSeq: 2\r\n\r\n");
            assert!(r2.starts_with("RTSP/1.0 200 OK\r\n"), "r2={r2}");
        });

        let (server_sock, _) = listener.accept().unwrap();
        host.handle_rtsp_client(server_sock).unwrap();
        client.join().unwrap();
    }

    #[test]
    fn canonicalizes_ipv4_mapped_ipv6_for_local_ip_and_session_url() {
        let mapped: SocketAddr = "[::ffff:192.168.1.5]:48989".parse().unwrap();
        assert_eq!(canonical_local_ip(mapped), IpAddr::V4(Ipv4Addr::new(192, 168, 1, 5)));
        assert_eq!(format_rtsp_authority(mapped, 49010), "192.168.1.5:49010");

        let native_v6: SocketAddr = "[2001:db8::1]:48989".parse().unwrap();
        assert_eq!(canonical_local_ip(native_v6), "2001:db8::1".parse::<IpAddr>().unwrap());
        assert_eq!(format_rtsp_authority(native_v6, 49010), "[2001:db8::1]:49010");
    }

    #[test]
    fn fast_reconnect_and_cancel_release_udp_control_port_while_rtsp_socket_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let identity = Identity::open_or_create(dir.path()).unwrap();
        // Pick an ephemeral base port range where base+9, base+10, base+11 are free.
        let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let probe_port = probe.local_addr().unwrap().port();
        drop(probe);
        let base_port = probe_port.clamp(20000, 60000);

        let host = Arc::new(PortableHost {
            #[cfg(target_os = "linux")]
            profile: dir.path().to_owned(),
            identity,
            platform: platform::active_backend(),
            name: "PortableReconnectTest".into(),
            port: base_port,
            connections: Arc::new(AtomicUsize::new(0)),
            peers: PeerLimiter::new(PORTABLE_MAX_CONNECTIONS_PER_PEER),
            network: MediaUdp::default(),
            used_keys: Mutex::default(),
            pending_session: Mutex::new(None),
        });

        let rtsp_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let rtsp_addr = rtsp_listener.local_addr().unwrap();

        let key1 = [0x51u8; 16];
        let stream1 =
            PortableStream::new(&host.network, rtsp_addr, rtsp_addr, host.port, key1, 1).unwrap();
        *host.pending_session.lock().unwrap() =
            Some(PortableSession::new(b"same-owner".to_vec(), stream1));

        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let mut client1 = TcpStream::connect(rtsp_addr).unwrap();
        client1.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let (server_sock, _) = rtsp_listener.accept().unwrap();
        let host_bg = Arc::clone(&host);
        let rtsp_worker = thread::spawn(move || {
            let _ = host_bg.handle_rtsp_client(server_sock);
        });

        // Send OPTIONS so handle_rtsp_client enters its persistent loop and blocks on read_exact.
        let mut rec = vec![0u8; rtsp_record::HEADER];
        rec.extend_from_slice(b"OPTIONS rtsp://127.0.0.1:49010 RTSP/1.0\r\nCSeq: 1\r\n\r\n");
        assert!(rtsp_record::seal(&key1, false, 1, &mut rec));
        // A partial header spanning an idle tick must still decode intact.
        client1.write_all(&rec[..3]).unwrap();
        thread::sleep(Duration::from_millis(350));
        client1.write_all(&rec[3..]).unwrap();
        let mut resp_hdr = [0u8; rtsp_record::HEADER];
        client1.read_exact(&mut resp_hdr).unwrap();
        let plen = rtsp_record::encrypted_payload_length(resp_hdr[..4].try_into().unwrap()).unwrap()
            as usize;
        let mut resp_body = vec![0u8; plen];
        client1.read_exact(&mut resp_body).unwrap();
        ready_tx.send(()).unwrap();
        ready_rx.recv().unwrap();
        // Give handle_rtsp_client a moment to enter the next blocking read_exact.
        thread::sleep(Duration::from_millis(40));

        // Simulate same-owner /launch replacing the pending session while client1 TCP is still open!
        let prev = host.pending_session.lock().unwrap().take();
        if let Some(p) = prev {
            p.shutdown();
        }
        let key2 = [0x52u8; 16];
        let stream2 = PortableStream::new(&host.network, rtsp_addr, rtsp_addr, host.port, key2, 2)
            .expect("second session must bind UDP base+10 without EADDRINUSE");
        *host.pending_session.lock().unwrap() =
            Some(PortableSession::new(b"same-owner".to_vec(), stream2));

        // RTSP worker for session 1 must unblock promptly without waiting 15s read_timeout.
        let join_start = Instant::now();
        rtsp_worker.join().unwrap();
        assert!(
            join_start.elapsed() < Duration::from_secs(2),
            "old RTSP client thread did not exit promptly: {:?}",
            join_start.elapsed()
        );

        // And /cancel must also release UDP base+10 immediately for a third /launch.
        let cancelled = host.pending_session.lock().unwrap().take();
        if let Some(c) = cancelled {
            c.shutdown();
        }
        let key3 = [0x53u8; 16];
        let stream3 = PortableStream::new(&host.network, rtsp_addr, rtsp_addr, host.port, key3, 3)
            .expect("third session after cancel must bind UDP base+10 without EADDRINUSE");
        drop(stream3);
    }
}
