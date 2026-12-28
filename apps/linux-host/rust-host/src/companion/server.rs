use super::approvals::{ApprovalDecision, PendingApprovalQueue, PendingApprovalSummary};
use super::auth::{canonical_peer_ip, is_paired_or_dev_loopback, match_paired_client_cert};
use super::device_access::{handle_device_access_v1, PasswordFailureRateLimiter};
use super::routes::{handle_http_request_io, refresh_displays_if_configured};
use super::transfer_server::LinuxFileTransferServer;
use super::transport::{
    build_tls_server_config, set_remaining_read_timeout, write_http_json, PrefixedStream,
};
use super::{
    CompanionServerConfig, DisplayRefresherCell, LeaseCell, LockStateProbeCell,
    StreamDisconnectCell, UnlockControllerCell, MARKER_DEVICE_ACCESS, MARKER_DISPLAY_INVENTORY,
    MARKER_FINGERPRINT, MARKER_TLS_CLIENT_HELLO, MAX_CONCURRENT_CONNECTIONS,
    MAX_CONNECTIONS_PER_PEER, PREAMBLE_DEADLINE, REQUEST_DEADLINE,
};
use crate::auto_unlock::AutoUnlockController;
use crate::display::{build_companion_inventory, LinuxDisplay};
use crate::host_state::{generate_host_tls_identity, HostTlsIdentity};
use anyhow::{Context, Result};
use rustls::{ServerConfig, ServerConnection};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Returns `true` for transient `TcpListener::accept()` errors that must be retried
/// rather than terminating the Companion daemon accept loop.
pub fn is_transient_accept_error(err: &std::io::Error) -> bool {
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
        if matches!(
            code,
            libc::EINVAL
                | libc::EPROTO
                | libc::EMFILE
                | libc::ENFILE
                | libc::ENOBUFS
                | libc::ENOMEM
                | libc::ECONNABORTED
                | libc::EAGAIN
        ) {
            return true;
        }
    }
    #[cfg(not(unix))]
    if let Some(code) = err.raw_os_error() {
        // Common POSIX errno values for cross-platform unit tests.
        if matches!(code, 22 | 71 | 24 | 23 | 105 | 12) {
            return true;
        }
    }
    false
}

struct ConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ConnectionGuard {
    fn try_acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut curr = active.load(Ordering::Acquire);
        loop {
            if curr >= max {
                return None;
            }
            match active.compare_exchange_weak(
                curr,
                curr + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: active.clone(),
                    });
                }
                Err(next) => curr = next,
            }
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub struct PeerConnectionLimiter {
    limit: usize,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

pub struct PeerSlotGuard {
    ip: IpAddr,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl PeerConnectionLimiter {
    pub fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn try_acquire(&self, ip: IpAddr) -> Option<PeerSlotGuard> {
        let ip = canonical_peer_ip(ip);
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let count = map.entry(ip).or_insert(0);
        if *count >= self.limit {
            return None;
        }
        *count += 1;
        Some(PeerSlotGuard {
            ip,
            active: self.active.clone(),
        })
    }

    pub fn active_for(&self, ip: IpAddr) -> usize {
        let ip = canonical_peer_ip(ip);
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&ip)
            .copied()
            .unwrap_or(0)
    }
}

impl Drop for PeerSlotGuard {
    fn drop(&mut self) {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = map.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

struct AliveGuard {
    alive: Arc<AtomicBool>,
}

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

pub struct CompanionServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
    state: Arc<RwLock<CompanionServerConfig>>,
    tls_config: Arc<RwLock<Arc<ServerConfig>>>,
    approvals: PendingApprovalQueue,
    display_refresher: DisplayRefresherCell,
    lock_state_probe: LockStateProbeCell,
    stream_disconnect: StreamDisconnectCell,
    transfer_server: Option<LinuxFileTransferServer>,
    thread: Option<JoinHandle<()>>,
}

#[cfg(unix)]
fn bind_dual_stack_ipv6(port: u16) -> std::io::Result<TcpListener> {
    use std::os::unix::io::FromRawFd;
    unsafe {
        let fd = libc::socket(libc::AF_INET6, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let reuse: libc::c_int = 1;
        if libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            (&reuse as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        ) != 0
        {
            eprintln!(
                "[piulink-linux-host] companion setsockopt(SO_REUSEADDR) failed: {}",
                std::io::Error::last_os_error()
            );
        }
        let v6only: libc::c_int = 0;
        if libc::setsockopt(
            fd,
            libc::IPPROTO_IPV6,
            libc::IPV6_V6ONLY,
            (&v6only as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        ) != 0
        {
            let err = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        let mut addr: libc::sockaddr_in6 = std::mem::zeroed();
        addr.sin6_family = libc::AF_INET6 as libc::sa_family_t;
        addr.sin6_port = port.to_be();
        if libc::bind(
            fd,
            (&addr as *const libc::sockaddr_in6).cast(),
            std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
        ) != 0
        {
            let err = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        if libc::listen(fd, 128) != 0 {
            let err = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        Ok(TcpListener::from_raw_fd(fd))
    }
}

#[cfg(windows)]
fn bind_dual_stack_ipv6(port: u16) -> std::io::Result<TcpListener> {
    use std::os::windows::io::{FromRawSocket, RawSocket};
    #[repr(C)]
    struct SockAddrIn6 {
        sin6_family: u16,
        sin6_port: u16,
        sin6_flowinfo: u32,
        sin6_addr: [u8; 16],
        sin6_scope_id: u32,
    }
    #[link(name = "ws2_32")]
    extern "system" {
        fn socket(af: i32, sock_type: i32, protocol: i32) -> RawSocket;
        fn setsockopt(
            s: RawSocket,
            level: i32,
            optname: i32,
            optval: *const u8,
            optlen: i32,
        ) -> i32;
        fn bind(s: RawSocket, name: *const SockAddrIn6, namelen: i32) -> i32;
        fn listen(s: RawSocket, backlog: i32) -> i32;
        fn closesocket(s: RawSocket) -> i32;
    }
    const AF_INET6: i32 = 23;
    const SOCK_STREAM: i32 = 1;
    const IPPROTO_IPV6: i32 = 41;
    const IPV6_V6ONLY: i32 = 27;
    const INVALID_SOCKET: RawSocket = !0;

    // Ensure Winsock is initialized via std before calling raw ws2_32 functions.
    let _ = std::net::UdpSocket::bind("127.0.0.1:0");

    unsafe {
        let sock = socket(AF_INET6, SOCK_STREAM, 0);
        if sock == INVALID_SOCKET {
            return Err(std::io::Error::last_os_error());
        }
        let v6only: i32 = 0;
        if setsockopt(
            sock,
            IPPROTO_IPV6,
            IPV6_V6ONLY,
            (&v6only as *const i32).cast(),
            std::mem::size_of::<i32>() as i32,
        ) != 0
        {
            let err = std::io::Error::last_os_error();
            closesocket(sock);
            return Err(err);
        }
        let addr = SockAddrIn6 {
            sin6_family: AF_INET6 as u16,
            sin6_port: port.to_be(),
            sin6_flowinfo: 0,
            sin6_addr: [0u8; 16],
            sin6_scope_id: 0,
        };
        if bind(sock, &addr, std::mem::size_of::<SockAddrIn6>() as i32) != 0 {
            let err = std::io::Error::last_os_error();
            closesocket(sock);
            return Err(err);
        }
        if listen(sock, 128) != 0 {
            let err = std::io::Error::last_os_error();
            closesocket(sock);
            return Err(err);
        }
        Ok(TcpListener::from_raw_socket(sock))
    }
}

fn bind_companion_listener(bind_addr: SocketAddr) -> Result<TcpListener> {
    if bind_addr.is_ipv6() && bind_addr.ip().is_unspecified() {
        return match bind_dual_stack_ipv6(bind_addr.port()) {
            Ok(listener) => Ok(listener),
            Err(v6_err) => {
                let fallback =
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), bind_addr.port());
                TcpListener::bind(fallback).with_context(|| {
                    format!(
                        "bind Companion TCP server on {bind_addr} ({v6_err}) and IPv4 fallback {fallback}"
                    )
                })
            }
        };
    }
    TcpListener::bind(bind_addr)
        .with_context(|| format!("bind Companion TCP server on {bind_addr}"))
}

impl CompanionServer {
    pub fn start(bind_addr: SocketAddr, mut config: CompanionServerConfig) -> Result<Self> {
        let (cert_pem, key_pem) = match (&config.host_cert_pem, &config.host_key_pem) {
            (Some(c), Some(k)) => (c.clone(), k.clone()),
            _ => {
                let id = generate_host_tls_identity()?;
                if config.host_fingerprint.is_empty() {
                    config.host_fingerprint = id.fingerprint;
                }
                config.host_cert_pem = Some(id.cert_pem.clone());
                config.host_key_pem = Some(id.key_pem.clone());
                (id.cert_pem, id.key_pem)
            }
        };
        let tls_config = Arc::new(RwLock::new(build_tls_server_config(&cert_pem, &key_pem)?));
        let tls_config_ref = tls_config.clone();

        let listener = bind_companion_listener(bind_addr)?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_flag = alive.clone();
        let active_connections = Arc::new(AtomicUsize::new(0));
        let active_ref = active_connections.clone();
        let peer_limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);
        let lease_cell: LeaseCell = Arc::new(Mutex::new(None));
        let state = Arc::new(RwLock::new(config));
        let state_ref = state.clone();
        let approvals = PendingApprovalQueue::default();
        let approvals_ref = approvals.clone();
        let password_limiter = Arc::new(PasswordFailureRateLimiter::new());
        let display_refresher: DisplayRefresherCell = Arc::new(RwLock::new(None));
        let refresher_ref = display_refresher.clone();
        let lock_state_probe: LockStateProbeCell = Arc::new(RwLock::new(None));
        let lock_probe_ref = lock_state_probe.clone();
        let stream_disconnect: StreamDisconnectCell = Arc::new(RwLock::new(None));
        let stream_disconnect_ref = stream_disconnect.clone();
        let unlock_controller: UnlockControllerCell =
            Arc::new(Mutex::new(AutoUnlockController::default()));

        let thread = thread::spawn(move || {
            let _alive_guard = AliveGuard { alive: alive_flag };
            const ACCEPT_BACKOFF_MIN: Duration = Duration::from_millis(50);
            const ACCEPT_BACKOFF_MAX: Duration = Duration::from_secs(1);
            const ACCEPT_LOG_INTERVAL: Duration = Duration::from_secs(5);
            let mut accept_backoff = ACCEPT_BACKOFF_MIN;
            let mut last_accept_log: Option<Instant> = None;
            let mut suppressed_accept_errors: u64 = 0;

            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        accept_backoff = ACCEPT_BACKOFF_MIN;
                        suppressed_accept_errors = 0;
                        let Some(peer_guard) = peer_limiter.try_acquire(peer.ip()) else {
                            drop(stream);
                            continue;
                        };
                        let Some(conn_guard) =
                            ConnectionGuard::try_acquire(&active_ref, MAX_CONCURRENT_CONNECTIONS)
                        else {
                            drop(peer_guard);
                            drop(stream);
                            continue;
                        };
                        let st = state_ref.clone();
                        let tls = match tls_config_ref.read() {
                            Ok(guard) => guard.clone(),
                            Err(_) => continue,
                        };
                        let leases = lease_cell.clone();
                        let app_q = approvals_ref.clone();
                        let pw_limiter = password_limiter.clone();
                        let stop_conn = stop_flag.clone();
                        let refresher = refresher_ref.clone();
                        let lock_probe = lock_probe_ref.clone();
                        let unlock_ctrl = unlock_controller.clone();
                        let stream_disc = stream_disconnect_ref.clone();
                        if thread::Builder::new()
                            .name("companion-conn".to_string())
                            .spawn(move || {
                                let _peer_guard = peer_guard;
                                let _guard = conn_guard;
                                let _ = handle_connection(
                                    stream,
                                    peer,
                                    &st,
                                    &leases,
                                    &app_q,
                                    &pw_limiter,
                                    &stop_conn,
                                    &tls,
                                    &refresher,
                                    &lock_probe,
                                    &unlock_ctrl,
                                    &stream_disc,
                                );
                            })
                            .is_err()
                        {
                            // peer_guard and conn_guard are dropped here if spawn fails.
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(err) if is_transient_accept_error(&err) => {
                        if last_accept_log.is_none_or(|t| t.elapsed() >= ACCEPT_LOG_INTERVAL) {
                            if suppressed_accept_errors > 0 {
                                eprintln!(
                                    "Companion accept transient error (retrying in {:?}, suppressed {}): {err}",
                                    accept_backoff, suppressed_accept_errors
                                );
                            } else {
                                eprintln!(
                                    "Companion accept transient error (retrying in {:?}): {err}",
                                    accept_backoff
                                );
                            }
                            last_accept_log = Some(Instant::now());
                            suppressed_accept_errors = 0;
                        } else {
                            suppressed_accept_errors = suppressed_accept_errors.saturating_add(1);
                        }
                        thread::sleep(accept_backoff);
                        accept_backoff = (accept_backoff * 2).min(ACCEPT_BACKOFF_MAX);
                    }
                    Err(err) => {
                        eprintln!("Companion accept fatal error: {err}");
                        break;
                    }
                }
            }
        });

        let transfer_server = if bind_addr.port() != 0 {
            match LinuxFileTransferServer::start(
                bind_addr.ip(),
                state.clone(),
                tls_config.clone(),
            ) {
                Ok(srv) => Some(srv),
                Err(err) => {
                    eprintln!(
                        "[piulink-linux-host] WARN: failed to start file transfer server on port 48012: {err}"
                    );
                    None
                }
            }
        } else {
            None
        };

        Ok(Self {
            addr,
            stop,
            alive,
            active_connections,
            state,
            tls_config,
            approvals,
            display_refresher,
            lock_state_probe,
            stream_disconnect,
            transfer_server,
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    pub fn update_displays(&self, displays: Vec<LinuxDisplay>) {
        if let Ok(mut guard) = self.state.write() {
            guard.displays = displays;
        }
    }

    pub fn set_display_refresher(
        &self,
        refresher: impl Fn() -> Vec<LinuxDisplay> + Send + Sync + 'static,
    ) {
        if let Ok(mut guard) = self.display_refresher.write() {
            *guard = Some(Arc::new(refresher));
        }
    }

    pub fn set_lock_state_probe(&self, probe: impl Fn() -> bool + Send + Sync + 'static) {
        if let Ok(mut guard) = self.lock_state_probe.write() {
            *guard = Some(Arc::new(probe));
        }
    }

    pub fn set_stream_disconnect_handler(
        &self,
        handler: impl Fn(Option<&str>) -> bool + Send + Sync + 'static,
    ) {
        if let Ok(mut guard) = self.stream_disconnect.write() {
            *guard = Some(Arc::new(handler));
        }
    }

    pub fn set_paired_fingerprints(&self, fps: Vec<String>) {
        if let Ok(mut guard) = self.state.write() {
            guard.paired_fingerprints = fps
                .into_iter()
                .map(|fp| fp.trim().to_ascii_uppercase())
                .collect();
            guard.prune_expired_session_fingerprints(Instant::now());
        }
    }

    pub fn selected_display_id(&self) -> Option<String> {
        self.state
            .read()
            .ok()
            .and_then(|guard| guard.selected_display_id.clone())
    }

    pub fn host_cert_pem(&self) -> Option<String> {
        self.state
            .read()
            .ok()
            .and_then(|guard| guard.host_cert_pem.clone())
    }

    pub fn set_tls_identity(&self, identity: &HostTlsIdentity) -> Result<()> {
        let next_tls = build_tls_server_config(&identity.cert_pem, &identity.key_pem)?;
        if let Ok(mut guard) = self.tls_config.write() {
            *guard = next_tls;
        }
        if let Ok(mut guard) = self.state.write() {
            guard.host_fingerprint = identity.fingerprint.clone();
            guard.host_cert_pem = Some(identity.cert_pem.clone());
            guard.host_key_pem = Some(identity.key_pem.clone());
        }
        Ok(())
    }

    pub fn pending_approvals(&self) -> Vec<PendingApprovalSummary> {
        self.approvals.list()
    }

    pub fn decide_approval(&self, id: &str, decision: ApprovalDecision) -> bool {
        self.approvals.decide(id, decision)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.approvals.notify_all_shutdown();
        if let Some(mut ft) = self.transfer_server.take() {
            ft.stop();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CompanionServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: &Arc<RwLock<CompanionServerConfig>>,
    leases: &LeaseCell,
    approvals: &PendingApprovalQueue,
    password_limiter: &Arc<PasswordFailureRateLimiter>,
    stop: &Arc<AtomicBool>,
    tls_config: &Arc<ServerConfig>,
    refresher: &DisplayRefresherCell,
    lock_probe: &LockStateProbeCell,
    unlock_ctrl: &UnlockControllerCell,
    stream_disconnect: &StreamDisconnectCell,
) -> std::io::Result<()> {
    let now = Instant::now();
    let deadline = now + REQUEST_DEADLINE;
    let preamble_deadline = now + PREAMBLE_DEADLINE;
    stream.set_nonblocking(false)?;
    set_remaining_read_timeout(&stream, preamble_deadline)?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut first = [0u8; 1];
    stream.read_exact(&mut first)?;

    let snapshot = match state.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return Ok(()),
    };

    match first[0] {
        MARKER_DEVICE_ACCESS => {
            handle_device_access_v1(
                stream,
                peer,
                state,
                approvals,
                password_limiter,
                stop,
                Some(tls_config),
                deadline,
            )
            .map_err(std::io::Error::other)?;
        }
        MARKER_FINGERPRINT => {
            let bytes = snapshot.host_fingerprint.as_bytes();
            if bytes.len() == 64 {
                stream.write_all(bytes)?;
                stream.flush()?;
            }
        }
        MARKER_DISPLAY_INVENTORY => {
            if !is_paired_or_dev_loopback(peer, false, &snapshot) {
                let resp = serde_json::json!({ "error": "paired_tls_required" });
                write_http_json(
                    &mut stream,
                    403,
                    "Forbidden",
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                )?;
                return Ok(());
            }
            let displays = refresh_displays_if_configured(state, refresher, &snapshot.displays);
            let inv = build_companion_inventory(
                &displays,
                snapshot.selected_display_id.as_deref(),
            );
            let payload = serde_json::to_vec(&inv).unwrap_or_default();
            stream.write_all(&(payload.len() as u32).to_be_bytes())?;
            stream.write_all(&payload)?;
            stream.flush()?;
        }
        MARKER_TLS_CLIENT_HELLO => {
            handle_tls_connection(
                stream,
                first[0],
                peer,
                state,
                leases,
                approvals,
                tls_config,
                refresher,
                lock_probe,
                unlock_ctrl,
                stream_disconnect,
                preamble_deadline,
                deadline,
            )?;
        }
        b'G' | b'P' | b'H' | b'D' | b'O' => {
            handle_http_request_io(
                &mut stream,
                first[0],
                peer,
                false,
                None,
                state,
                leases,
                approvals,
                refresher,
                lock_probe,
                unlock_ctrl,
                stream_disconnect,
                preamble_deadline,
                deadline,
            )?;
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_tls_connection(
    stream: TcpStream,
    first_byte: u8,
    peer: SocketAddr,
    state: &Arc<RwLock<CompanionServerConfig>>,
    leases: &LeaseCell,
    approvals: &PendingApprovalQueue,
    tls_config: &Arc<ServerConfig>,
    refresher: &DisplayRefresherCell,
    lock_probe: &LockStateProbeCell,
    unlock_ctrl: &UnlockControllerCell,
    stream_disconnect: &StreamDisconnectCell,
    preamble_deadline: Instant,
    deadline: Instant,
) -> std::io::Result<()> {
    let mut prefixed = PrefixedStream::new(first_byte, stream, preamble_deadline);
    let mut conn = ServerConnection::new(tls_config.clone())
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;

    while conn.is_handshaking() {
        prefixed.set_deadline(preamble_deadline);
        set_remaining_read_timeout(&prefixed.inner, preamble_deadline)?;
        conn.complete_io(&mut prefixed)?;
    }

    let snapshot = match state.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return Ok(()),
    };

    let now = Instant::now();
    let active_session_fps = snapshot.active_session_authorized_fingerprints(now);
    if active_session_fps.len() < snapshot.session_authorized_fingerprints.len() {
        if let Ok(mut guard) = state.write() {
            guard.prune_expired_session_fingerprints(now);
        }
    }

    let owner = conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .and_then(|cert| {
            match_paired_client_cert(cert.as_ref(), &snapshot.paired_fingerprints)
                .or_else(|| match_paired_client_cert(cert.as_ref(), &active_session_fps))
        });

    let mut tls_stream = rustls::Stream::new(&mut conn, &mut prefixed);
    set_remaining_read_timeout(&tls_stream, preamble_deadline)?;

    let mut inner_first = [0u8; 1];
    if let Err(err) = tls_stream.read_exact(&mut inner_first) {
        if matches!(err.kind(), ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset) {
            return Ok(());
        }
        return Err(err);
    }

    match inner_first[0] {
        MARKER_FINGERPRINT => {
            let bytes = snapshot.host_fingerprint.as_bytes();
            if bytes.len() == 64 {
                tls_stream.write_all(bytes)?;
                tls_stream.flush()?;
            }
        }
        MARKER_DISPLAY_INVENTORY => {
            if owner.is_none() {
                let resp = serde_json::json!({ "error": "paired_tls_required" });
                write_http_json(
                    &mut tls_stream,
                    403,
                    "Forbidden",
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                )?;
                return Ok(());
            }
            let displays = refresh_displays_if_configured(state, refresher, &snapshot.displays);
            let inv = build_companion_inventory(
                &displays,
                snapshot.selected_display_id.as_deref(),
            );
            let payload = serde_json::to_vec(&inv).unwrap_or_default();
            tls_stream.write_all(&(payload.len() as u32).to_be_bytes())?;
            tls_stream.write_all(&payload)?;
            tls_stream.flush()?;
        }
        b'G' | b'P' | b'H' | b'D' | b'O' => {
            handle_http_request_io(
                &mut tls_stream,
                inner_first[0],
                peer,
                true,
                owner.as_deref(),
                state,
                leases,
                approvals,
                refresher,
                lock_probe,
                unlock_ctrl,
                stream_disconnect,
                preamble_deadline,
                deadline,
            )?;
        }
        _ => {}
    }

    let _ = tls_stream.conn.send_close_notify();
    let _ = tls_stream.flush();
    Ok(())
}

#[cfg(test)]
mod session_fingerprint_tests {
    use super::*;
    use super::super::SESSION_AUTHORIZED_FINGERPRINT_TTL;

    #[test]
    fn host_state_reload_preserves_active_session_fingerprints_and_prunes_expired() {
        let now = Instant::now();
        let active_fp = "A".repeat(64);
        let expired_fp = "B".repeat(64);
        let reloaded_paired_fp = "C".repeat(64);

        let mut initial_sessions = HashMap::new();
        initial_sessions.insert(active_fp.clone(), now);
        if let Some(old_ts) = now.checked_sub(SESSION_AUTHORIZED_FINGERPRINT_TTL + Duration::from_secs(1)) {
            initial_sessions.insert(expired_fp.clone(), old_ts);
        }

        let mut server = CompanionServer::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            CompanionServerConfig {
                host_fingerprint: "D".repeat(64),
                paired_fingerprints: vec!["E".repeat(64)],
                session_authorized_fingerprints: initial_sessions,
                ..Default::default()
            },
        )
        .unwrap();

        // Simulate the 1s host-state.json reload loop replacing paired_fingerprints.
        server.set_paired_fingerprints(vec![reloaded_paired_fp.to_ascii_lowercase()]);

        let guard = server.state.read().unwrap();
        assert_eq!(guard.paired_fingerprints, vec![reloaded_paired_fp]);
        assert!(
            guard.session_authorized_fingerprints.contains_key(&active_fp),
            "active session fingerprint must survive host-state.json reload"
        );
        if now
            .checked_sub(SESSION_AUTHORIZED_FINGERPRINT_TTL + Duration::from_secs(1))
            .is_some()
        {
            assert!(
                !guard.session_authorized_fingerprints.contains_key(&expired_fp),
                "expired session fingerprint must be pruned on reload"
            );
        }
        drop(guard);
        server.stop();
    }

    #[test]
    fn sessions_disconnect_removes_single_and_all_session_authorized_fingerprints() {
        let token = "1122334455667788112233445566778811223344556677881122334455667788".to_string();
        let fp1 = "1".repeat(64);
        let fp2 = "2".repeat(64);
        let fp3 = "3".repeat(64);
        let now = Instant::now();

        let mut sessions = HashMap::new();
        sessions.insert(fp1.clone(), now);
        sessions.insert(fp2.clone(), now);
        sessions.insert(fp3.clone(), now);

        let mut server = CompanionServer::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            CompanionServerConfig {
                host_fingerprint: "F".repeat(64),
                paired_fingerprints: vec![fp1.clone()],
                session_authorized_fingerprints: sessions,
                local_approval_token: Some(token.clone()),
                ..Default::default()
            },
        )
        .unwrap();

        let post_disconnect = |addr: SocketAddr, body: &str| {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let req = format!(
                "POST /v1/sessions/disconnect HTTP/1.1\r\nHost: localhost\r\nX-PiuLink-Local-Token: {}\r\nContent-Length: {}\r\n\r\n{}",
                token,
                body.len(),
                body
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            s.read_to_string(&mut resp).unwrap();
            assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        };

        // 1. Single-peer revoke removes fp1 from both paired and session maps, preserving fp2/fp3.
        post_disconnect(
            server.local_addr(),
            &format!(r#"{{"scope":"peer","fingerprint":"{}"}}"#, fp1.to_ascii_lowercase()),
        );
        {
            let guard = server.state.read().unwrap();
            assert!(!guard.paired_fingerprints.contains(&fp1));
            assert!(!guard.session_authorized_fingerprints.contains_key(&fp1));
            assert!(guard.session_authorized_fingerprints.contains_key(&fp2));
            assert!(guard.session_authorized_fingerprints.contains_key(&fp3));
        }

        // 2. Clear-all revoke removes all remaining session_authorized_fingerprints even when
        //    host_state_path is None.
        post_disconnect(server.local_addr(), r#"{"scope":"all"}"#);
        {
            let guard = server.state.read().unwrap();
            assert!(
                guard.session_authorized_fingerprints.is_empty(),
                "scope=all must clear all session_authorized_fingerprints"
            );
        }

        server.stop();
    }
}
