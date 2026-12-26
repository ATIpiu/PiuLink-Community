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
    portable_stream::PortableStream,
    rtsp_record, ConnectionGuard, DeadlineStream, Query,
};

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
    owner: Vec<u8>,
    key: [u8; 16],
    stopped: Arc<AtomicBool>,
    stream: Arc<Mutex<PortableStream>>,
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
        let busy = self
            .pending_session
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|s| !s.stopped.load(Ordering::Acquire));
        let current = if busy { Self::desktop_id() } else { 0 };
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
                let prev_session = {
                    let mut pending = self.pending_session.lock().unwrap_or_else(|e| e.into_inner());
                    if pending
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
                drop(prev_session);
                let stream_obj =
                    PortableStream::new(&self.network, local, peer, self.port, ri_key, ri_key_id)?;
                let key = stream_obj.key;
                let stopped = stream_obj.stopped.clone();
                let new_session = PortableSession {
                    owner: owner.to_vec(),
                    key,
                    stopped,
                    stream: Arc::new(Mutex::new(stream_obj)),
                };
                let mut pending = self.pending_session.lock().unwrap_or_else(|e| e.into_inner());
                let replaced = pending.replace(new_session);
                drop(pending);
                drop(replaced);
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
                drop(cancelled);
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
        stream.set_read_timeout(Some(Duration::from_secs(15)))?;
        let peer = stream.peer_addr()?;
        let mut stream = DeadlineStream::new(stream, Instant::now() + Duration::from_secs(60), None);
        let (key, session_stream) = {
            let pending = self.pending_session.lock().unwrap_or_else(|e| e.into_inner());
            let p = pending.as_ref().context("no pending RTSP session")?;
            (p.key, Arc::clone(&p.stream))
        };
        if !session_stream
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .permits(peer)
        {
            anyhow::bail!("no pending RTSP session");
        }
        loop {
            let mut hdr = [0; rtsp_record::HEADER];
            match stream.read_exact(&mut hdr) {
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
                stream.read_exact(dst)?;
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
                    stream_guard.key == key && stream_guard.permits(peer),
                    "session closed"
                );
                stream_guard.request(seq, &request, self.platform.as_ref())?
            };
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

    let listening_ip = http
        .local_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "::".into());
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
        let stopped = stream.stopped.clone();
        *host.pending_session.lock().unwrap() = Some(PortableSession {
            owner: b"owner".to_vec(),
            key: stream.key,
            stopped,
            stream: Arc::new(Mutex::new(stream)),
        });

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
}
