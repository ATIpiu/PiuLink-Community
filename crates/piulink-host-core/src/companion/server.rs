use super::context::CompanionContext;
use super::http::handle_http_request;
use super::tls_access::handle_device_access_tls;
use super::types::*;
use crate::tls_identity::compute_cert_sha256_upper;
use anyhow::Result;
use rustls::{ServerConnection, StreamOwned};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub struct DisplayCompanionServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

pub(crate) fn bind_companion_listener(bind_addr: SocketAddr) -> Result<TcpListener> {
    #[cfg(windows)]
    if bind_addr.is_ipv4() && bind_addr.ip() == IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED) {
        use std::os::windows::io::FromRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            bind, closesocket, listen, setsockopt, socket, AF_INET6, INVALID_SOCKET,
            IPPROTO_IPV6, IPV6_V6ONLY, SOCKADDR_IN6, SOCK_STREAM, SOMAXCONN,
        };
        unsafe {
            // Ensure Winsock is initialized before raw socket() call.
            let _wsa_init = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0));
            let sock = socket(AF_INET6 as i32, SOCK_STREAM, 0);
            if sock != INVALID_SOCKET {
                let off: i32 = 0;
                let opt_rc = setsockopt(
                    sock,
                    IPPROTO_IPV6 as i32,
                    IPV6_V6ONLY as i32,
                    &off as *const i32 as *const u8,
                    std::mem::size_of::<i32>() as i32,
                );
                let mut addr6: SOCKADDR_IN6 = std::mem::zeroed();
                addr6.sin6_family = AF_INET6 as u16;
                addr6.sin6_port = bind_addr.port().to_be();
                if opt_rc == 0
                    && bind(
                        sock,
                        &addr6 as *const SOCKADDR_IN6 as *const _,
                        std::mem::size_of::<SOCKADDR_IN6>() as i32,
                    ) == 0
                    && listen(sock, SOMAXCONN as i32) == 0
                {
                    return Ok(TcpListener::from_raw_socket(sock as _));
                }
                let _ = closesocket(sock);
            }
        }
    }
    Ok(TcpListener::bind(bind_addr)?)
}

impl DisplayCompanionServer {
    pub fn start(bind_addr: SocketAddr, host_fingerprint: String) -> Result<Self> {
        Self::start_with_context(bind_addr, CompanionContext::new(host_fingerprint))
    }

    pub fn start_with_context(bind_addr: SocketAddr, ctx: CompanionContext) -> Result<Self> {
        let listener = bind_companion_listener(bind_addr)?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let active_connections = Arc::new(AtomicUsize::new(0));
        let peer_limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);

        let thread = thread::spawn(move || {
            let mut accept_backoff = Duration::from_millis(50);
            let mut accept_error_streak: u32 = 0;
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        accept_backoff = Duration::from_millis(50);
                        accept_error_streak = 0;
                        let Some(peer_guard) = peer_limiter.try_acquire(peer.ip()) else {
                            drop(stream);
                            continue;
                        };
                        let Some(guard) =
                            ConnectionGuard::try_acquire(&active_connections, MAX_CONCURRENT_CONNECTIONS)
                        else {
                            drop(peer_guard);
                            drop(stream);
                            continue;
                        };
                        let conn_ctx = ctx.clone();
                        let peer_ip = peer.ip();
                        if thread::Builder::new()
                            .name("companion-conn".to_string())
                            .spawn(move || {
                                let _peer_guard = peer_guard;
                                let _guard = guard;
                                if let Err(err) = handle_connection(stream, peer_ip, &conn_ctx) {
                                    eprintln!("[piulink-host] companion connection error from {peer_ip}: {err}");
                                }
                            })
                            .is_err()
                        {
                            // Guards are dropped here on spawn failure.
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(err) if is_transient_accept_error(&err) => {
                        accept_error_streak = accept_error_streak.saturating_add(1);
                        if accept_error_streak == 1 || accept_error_streak % 20 == 0 {
                            eprintln!(
                                "[piulink-host] companion accept error (streak={accept_error_streak}, backoff={}ms): {err}",
                                accept_backoff.as_millis()
                            );
                        }
                        thread::sleep(accept_backoff);
                        accept_backoff = (accept_backoff * 2).min(Duration::from_secs(1));
                    }
                    Err(err) => {
                        eprintln!("[piulink-host] companion listener fatal accept error: {err}");
                        break;
                    }
                }
            }
        });

        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn is_transient_accept_error(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        ErrorKind::WouldBlock
            | ErrorKind::Interrupted
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
            | ErrorKind::TimedOut
            | ErrorKind::InvalidInput
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error() {
        if matches!(code, 12 | 22 | 23 | 24 | 55 | 71 | 100 | 105) {
            return true;
        }
    }
    #[cfg(windows)]
    if let Some(code) = err.raw_os_error() {
        if matches!(
            code,
            10004 | 10022 | 10024 | 10035 | 10053 | 10054 | 10055 | 10060
        ) {
            return true;
        }
    }
    false
}

impl Drop for DisplayCompanionServer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct PrefixedStream {
    prefix: Option<u8>,
    inner: TcpStream,
}

impl Read for PrefixedStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(b) = self.prefix.take() {
            buf[0] = b;
            return Ok(1);
        }
        self.inner.read(buf)
    }
}

impl Write for PrefixedStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl TerminalHttpStream for PrefixedStream {
    fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
        let _ = self.inner.set_nodelay(true);
        self.inner.set_read_timeout(Some(Duration::from_millis(15)))?;
        self.inner.set_write_timeout(Some(Duration::from_secs(10)))?;
        Ok(())
    }

    fn set_microphone_streaming_mode(&mut self) -> std::io::Result<()> {
        let _ = self.inner.set_nodelay(true);
        self.inner.set_read_timeout(Some(Duration::from_secs(5)))?;
        self.inner.set_write_timeout(Some(Duration::from_secs(5)))?;
        Ok(())
    }
}

impl TerminalHttpStream for StreamOwned<ServerConnection, PrefixedStream> {
    fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
        self.sock.set_terminal_streaming_mode()
    }

    fn set_microphone_streaming_mode(&mut self) -> std::io::Result<()> {
        self.sock.set_microphone_streaming_mode()
    }
}

struct PrefixedAppStream<'a, S> {
    prefix: Option<u8>,
    inner: &'a mut S,
}

impl<S: Read> Read for PrefixedAppStream<'_, S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(b) = self.prefix.take() {
            buf[0] = b;
            return Ok(1);
        }
        self.inner.read(buf)
    }
}

impl<S: Write> Write for PrefixedAppStream<'_, S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl<S: TerminalHttpStream> TerminalHttpStream for PrefixedAppStream<'_, S> {
    fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
        self.inner.set_terminal_streaming_mode()
    }

    fn set_microphone_streaming_mode(&mut self) -> std::io::Result<()> {
        self.inner.set_microphone_streaming_mode()
    }
}

fn complete_tls_handshake_with_deadline<S: Read + Write>(
    tls_stream: &mut StreamOwned<ServerConnection, S>,
    set_timeouts: impl Fn(&mut S, Duration) -> std::io::Result<()>,
    total_timeout: Duration,
) -> std::io::Result<()> {
    let deadline = Instant::now() + total_timeout;
    while tls_stream.conn.is_handshaking() {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "companion TLS handshake timed out",
            ));
        };
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "companion TLS handshake timed out",
            ));
        }
        set_timeouts(&mut tls_stream.sock, remaining)?;
        tls_stream.conn.complete_io(&mut tls_stream.sock)?;
    }
    Ok(())
}

fn handle_connection(
    mut stream: TcpStream,
    peer_ip: IpAddr,
    ctx: &CompanionContext,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;

    let mut marker = [0u8; 1];
    stream.read_exact(&mut marker)?;
    match marker[0] {
        1 => {
            let (tls_config, _) = ctx.live_tls_and_fingerprint();
            let Some(tls_config) = tls_config else {
                return Ok(());
            };
            let conn = ServerConnection::new(tls_config)
                .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
            let mut tls_stream = StreamOwned::new(conn, stream);
            complete_tls_handshake_with_deadline(
                &mut tls_stream,
                |sock, rem| {
                    sock.set_read_timeout(Some(rem))?;
                    sock.set_write_timeout(Some(rem))
                },
                Duration::from_secs(10),
            )?;
            tls_stream.sock.set_read_timeout(Some(Duration::from_secs(10)))?;
            tls_stream.sock.set_write_timeout(Some(Duration::from_secs(10)))?;
            let _ = handle_device_access_tls(&mut tls_stream, peer_ip, ctx);
        }
        2 => {
            // Exact 64-byte ASCII fingerprint expected by rust-client `advertised_pin`.
            let (_, live_fp) = ctx.live_tls_and_fingerprint();
            let bytes = live_fp.as_bytes();
            if bytes.len() == 64 {
                stream.write_all(bytes)?;
                stream.flush()?;
            }
        }
        // A tunnel can forward untrusted traffic from a loopback source.
        // Display inventory is only available inside the paired TLS branch below.
        3 => return Ok(()),
        0x16 => {
            let (tls_config, _) = ctx.live_tls_and_fingerprint();
            let Some(tls_config) = tls_config else {
                return Ok(());
            };
            let conn = ServerConnection::new(tls_config)
                .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
            let prefixed = PrefixedStream {
                prefix: Some(0x16),
                inner: stream,
            };
            let mut tls_stream = StreamOwned::new(conn, prefixed);
            complete_tls_handshake_with_deadline(
                &mut tls_stream,
                |sock, rem| {
                    sock.inner.set_read_timeout(Some(rem))?;
                    sock.inner.set_write_timeout(Some(rem))
                },
                Duration::from_secs(10),
            )?;
            tls_stream
                .sock
                .inner
                .set_read_timeout(Some(Duration::from_secs(10)))?;
            tls_stream
                .sock
                .inner
                .set_write_timeout(Some(Duration::from_secs(10)))?;
            let peer_fp = tls_stream
                .conn
                .peer_certificates()
                .and_then(|certs| certs.first())
                .map(compute_cert_sha256_upper);
            let paired = peer_fp.as_deref().is_some_and(|fp| ctx.is_paired_peer(fp));
            let mut first_app_byte = [0u8; 1];
            match tls_stream.read(&mut first_app_byte) {
                Ok(0) => return Ok(()),
                Ok(_) => {}
                Err(err) => return Err(err),
            }
            let res = if first_app_byte[0] == 2 {
                // Match the 64-byte fingerprint probe for already paired TLS peers.
                let (_, fingerprint) = ctx.live_tls_and_fingerprint();
                if paired && fingerprint.len() == 64 {
                    tls_stream.write_all(fingerprint.as_bytes())
                } else {
                    Ok(())
                }
            } else if first_app_byte[0] == 3 {
                // Compatibility with cross-platform (e.g. Linux) paired mTLS clients that probe
                // display inventory by sending marker byte 0x03 over the mTLS session.
                if paired {
                    let payload = super::inventory::build_inventory_with_context(ctx, None);
                    if let Ok(json) = serde_json::to_vec(&payload) {
                        let len_bytes = (json.len() as u32).to_be_bytes();
                        tls_stream
                            .write_all(&len_bytes)
                            .and_then(|_| tls_stream.write_all(&json))
                            .and_then(|_| tls_stream.flush())
                    } else {
                        Ok(())
                    }
                } else {
                    Ok(())
                }
            } else {
                let mut app_stream = PrefixedAppStream {
                    prefix: Some(first_app_byte[0]),
                    inner: &mut tls_stream,
                };
                handle_http_request(&mut app_stream, peer_ip, peer_fp.as_deref(), paired, ctx)
            };
            tls_stream.conn.send_close_notify();
            let _ = tls_stream.flush();
            res?;
        }
        b'G' | b'P' | b'D' => {
            if !canonical_peer_ip(peer_ip).is_loopback() {
                return Ok(());
            }
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            stream.set_write_timeout(Some(Duration::from_secs(10)))?;
            let mut prefixed = PrefixedStream {
                prefix: Some(marker[0]),
                inner: stream,
            };
            handle_http_request(&mut prefixed, peer_ip, None, false, ctx)?;
        }
        _ => {}
    }
    Ok(())
}

pub(super) fn read_framed_json<R: Read>(reader: &mut R) -> std::io::Result<serde_json::Value> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 4096 {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "Invalid device access frame length",
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))
}

pub(super) fn write_framed_json<W: Write>(writer: &mut W, value: &serde_json::Value) -> std::io::Result<()> {
    let payload = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    writer.write_all(&(payload.len() as u32).to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

