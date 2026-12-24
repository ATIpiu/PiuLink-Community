use crate::listener::HostAddress;
use std::{
    collections::HashMap,
    io::{self, ErrorKind},
    net::{SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError},
        Arc, Mutex, Weak,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

type Cookie = [u8; 16];
type Routes = Mutex<HashMap<Cookie, Route>>;
type Ports = Mutex<HashMap<SocketAddr, Weak<Channel>>>;

/// One receiver per concrete local address and fixed media port. The local
/// address preserves the interface selected by the paired TCP connection.
#[derive(Default)]
pub(crate) struct MediaUdp(Arc<Ports>);

struct Route {
    client: HostAddress,
    destination: Option<SocketAddr>,
    notify: SyncSender<SocketAddr>,
}

fn modern_cookie(packet: &[u8]) -> Option<Cookie> {
    if packet.len() < 20 {
        return None;
    }
    packet[..16].try_into().ok()
}

impl Route {
    fn receive(&mut self, from: SocketAddr) {
        // The 16-byte random one-time X-SS-Ping-Payload already authenticates the session.
        // Accept pings across multi-exit CGNAT source IPs and NAT port rebindings, and
        // dynamically update the active media destination.
        self.client = HostAddress::from(from);
        self.destination = Some(from);
        let _ = self.notify.try_send(from);
    }
}

struct Channel {
    socket: Arc<UdpSocket>,
    routes: Arc<Routes>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

const MEDIA_UDP_SOCKET_BUFFER_BYTES: usize = 4 << 20;
const MEDIA_UDP_NETWORK_DOWN_BACKOFF: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UdpRecvErrorClass {
    Transient,
    NetworkDown,
    Fatal,
}

fn is_network_down_udp_error(error: &io::Error) -> bool {
    if matches!(
        error.kind(),
        ErrorKind::NetworkDown
            | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable
            | ErrorKind::AddrNotAvailable
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(
        error.raw_os_error(),
        Some(10049 | 10050 | 10051 | 10052 | 10065)
    ) {
        return true;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if matches!(
        error.raw_os_error(),
        Some(
            libc::ENETDOWN
                | libc::ENETUNREACH
                | libc::EHOSTDOWN
                | libc::EHOSTUNREACH
                | libc::EADDRNOTAVAIL
        )
    ) {
        return true;
    }
    #[cfg(target_os = "macos")]
    if matches!(error.raw_os_error(), Some(49 | 50 | 51 | 64 | 65)) {
        return true;
    }
    false
}

fn classify_udp_recv_error(error: &io::Error) -> UdpRecvErrorClass {
    if is_network_down_udp_error(error) {
        return UdpRecvErrorClass::NetworkDown;
    }
    if matches!(
        error.kind(),
        ErrorKind::TimedOut
            | ErrorKind::WouldBlock
            | ErrorKind::Interrupted
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionAborted
    ) {
        return UdpRecvErrorClass::Transient;
    }
    #[cfg(windows)]
    if matches!(
        error.raw_os_error(),
        Some(996 | 997 | 10035 | 10036 | 10037 | 10040 | 10053 | 10054 | 10055 | 10061)
    ) {
        return UdpRecvErrorClass::Transient;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if matches!(error.raw_os_error(), Some(libc::ENOBUFS | libc::EMSGSIZE)) {
        return UdpRecvErrorClass::Transient;
    }
    #[cfg(target_os = "macos")]
    if matches!(error.raw_os_error(), Some(40 | 55)) {
        return UdpRecvErrorClass::Transient;
    }
    UdpRecvErrorClass::Fatal
}

fn bind_media_socket(address: SocketAddr) -> io::Result<UdpSocket> {
    let socket = socket2::Socket::new(
        socket2::Domain::for_address(address),
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    let _ = socket.set_reuse_address(true);
    let _ = socket.set_send_buffer_size(MEDIA_UDP_SOCKET_BUFFER_BYTES);
    let _ = socket.set_recv_buffer_size(MEDIA_UDP_SOCKET_BUFFER_BYTES);
    socket.bind(&address.into())?;
    Ok(socket.into())
}

fn wait_udp_readable(socket: &UdpSocket, timeout: Duration) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{WSAPoll, POLLRDNORM, WSAPOLLFD};
        let mut pfd = WSAPOLLFD {
            fd: socket.as_raw_socket() as usize,
            events: POLLRDNORM as i16,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        unsafe {
            let _ = WSAPoll(&mut pfd, 1, ms);
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::fd::AsRawFd;
        let mut pfd = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        unsafe {
            let _ = libc::poll(&mut pfd, 1, ms);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = socket;
        thread::sleep(timeout.min(Duration::from_millis(2)));
    }
}

impl Channel {
    fn bind(address: SocketAddr, nonblocking: bool) -> io::Result<Self> {
        let socket = Arc::new(bind_media_socket(address)?);
        socket.set_nonblocking(nonblocking)?;
        if !nonblocking {
            socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        }
        let routes: Arc<Routes> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = {
            let socket = socket.clone();
            let routes = routes.clone();
            let stop = stop.clone();
            thread::Builder::new()
                .name("piulink-media-udp".into())
                .spawn(move || {
                    let mut packet = [0u8; 2048];
                    while !stop.load(Ordering::Acquire) {
                        match socket.recv_from(&mut packet) {
                            Ok((length, from)) => {
                                if let Some(cookie) = modern_cookie(&packet[..length]) {
                                    if let Some(route) = routes.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&cookie) {
                                        route.receive(from);
                                    }
                                }
                            }
                            Err(error) if nonblocking && error.kind() == ErrorKind::WouldBlock => {
                                wait_udp_readable(&socket, Duration::from_millis(50));
                            }
                            Err(error) => match classify_udp_recv_error(&error) {
                                UdpRecvErrorClass::Transient => {}
                                UdpRecvErrorClass::NetworkDown => {
                                    thread::sleep(MEDIA_UDP_NETWORK_DOWN_BACKOFF);
                                }
                                UdpRecvErrorClass::Fatal => {
                                    eprintln!("Media UDP receive failed: {error}");
                                    break;
                                }
                            },
                        }
                    }
                    let mut routes = routes.lock().unwrap_or_else(|e| e.into_inner());
                    stop.store(true, Ordering::Release);
                    routes.clear();
                })?
        };
        Ok(Self {
            socket,
            routes,
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl MediaUdp {
    pub(crate) fn subscribe(
        &self,
        address: SocketAddr,
        client: HostAddress,
        cookie: Cookie,
        nonblocking: bool,
    ) -> io::Result<Endpoint> {
        let mut attempt = 0;
        let (mut ports, channel) = loop {
            let mut ports = self.0.lock().unwrap_or_else(|e| e.into_inner());
            match ports.get(&address).and_then(Weak::upgrade) {
                Some(channel) if !channel.stop.load(Ordering::Acquire) => {
                    break (ports, channel);
                }
                stale => {
                    ports.remove(&address);
                    // Release `ports` before dropping a stale channel or binding/sleeping so
                    // `Endpoint::drop` on another thread can acquire `ports` and close the old
                    // UDP socket without deadlocking.
                    drop(ports);
                    drop(stale);
                }
            }

            match Channel::bind(address, nonblocking) {
                Ok(ch) => {
                    let channel = Arc::new(ch);
                    let ports = self.0.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(existing) = ports
                        .get(&address)
                        .and_then(Weak::upgrade)
                        .filter(|existing| !existing.stop.load(Ordering::Acquire))
                    {
                        drop(ports);
                        drop(channel);
                        let ports = self.0.lock().unwrap_or_else(|e| e.into_inner());
                        break (ports, existing);
                    }
                    break (ports, channel);
                }
                Err(err) if err.kind() == ErrorKind::AddrInUse && attempt < 4 => {
                    attempt += 1;
                    // Prune any dead/stopped entries sharing this UDP port on another local IP
                    // (e.g. a lingering 127.0.0.1:48998 P2P channel before LAN 0.0.0.0:48998).
                    {
                        let mut ports = self.0.lock().unwrap_or_else(|e| e.into_inner());
                        ports.retain(|k, w| {
                            if k.port() != address.port() {
                                return true;
                            }
                            w.upgrade()
                                .is_some_and(|ch| !ch.stop.load(Ordering::Acquire))
                        });
                    }
                    thread::sleep(Duration::from_millis(60));
                }
                Err(err) => return Err(err),
            }
        };
        let address = channel.socket.local_addr()?;
        let (notify, receive) = mpsc::sync_channel(1);
        {
            let mut routes = channel.routes.lock().unwrap_or_else(|e| e.into_inner());
            if channel.stop.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    ErrorKind::BrokenPipe,
                    "media UDP receiver stopped",
                ));
            }
            if routes.contains_key(&cookie) {
                return Err(io::Error::new(
                    ErrorKind::AlreadyExists,
                    "media ping cookie already registered",
                ));
            }
            routes.insert(
                cookie,
                Route {
                    client,
                    destination: None,
                    notify,
                },
            );
        }
        ports.insert(address, Arc::downgrade(&channel));
        Ok(Endpoint {
            channel: Some(channel),
            ports: self.0.clone(),
            address,
            cookie,
            receive,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ping(socket: &UdpSocket, destination: SocketAddr, cookie: Cookie, length: usize) {
        let mut packet = [0; 24];
        packet[..16].copy_from_slice(&cookie);
        socket.send_to(&packet[..length], destination).unwrap();
    }

    #[test]
    fn two_clients_on_one_source_port_keep_independent_destinations() {
        for (host, nonblocking) in [("127.0.0.1", true), ("::1", false)] {
            let host: HostAddress = host.parse().unwrap();
            let bind = host.with_port(0);
            let network = MediaUdp::default();
            let first = network
                .subscribe(bind, host, *b"first-session-01", nonblocking)
                .unwrap();
            let fixed = first.socket().local_addr().unwrap();
            let second = network
                .subscribe(fixed, host, *b"second-session02", nonblocking)
                .unwrap();
            assert!(std::ptr::eq(first.socket(), second.socket()));
            assert!(network
                .subscribe(fixed, host, first.cookie, nonblocking)
                .is_err());

            let a = UdpSocket::bind(bind).unwrap();
            let b = UdpSocket::bind(bind).unwrap();
            let wait = Duration::from_secs(2);
            ping(&b, fixed, second.cookie, 24);
            ping(&a, fixed, first.cookie, 20);
            assert_eq!(first.wait(wait).unwrap(), Some(a.local_addr().unwrap()));
            assert_eq!(second.wait(wait).unwrap(), Some(b.local_addr().unwrap()));

            // A matching 16-byte cookie from a rebound source port updates destination dynamically.
            ping(&b, fixed, first.cookie, 20);
            ping(&b, fixed, second.cookie, 20);
            assert_eq!(second.wait(wait).unwrap(), Some(b.local_addr().unwrap()));
            assert_eq!(first.wait(wait).unwrap(), Some(b.local_addr().unwrap()));
            let retired = first.cookie;
            drop(first);

            ping(&a, fixed, retired, 20);
            ping(&b, fixed, second.cookie, 20);
            assert_eq!(second.wait(wait).unwrap(), Some(b.local_addr().unwrap()));
            b.set_read_timeout(Some(wait)).unwrap();
            second
                .socket()
                .send_to(b"reply", b.local_addr().unwrap())
                .unwrap();
            let mut reply = [0; 5];
            assert_eq!(b.recv_from(&mut reply).unwrap(), (5, fixed));
            assert_eq!(&reply, b"reply");
            drop(second);
            let _fresh = network
                .subscribe(fixed, host, retired, nonblocking)
                .unwrap();
        }
    }

    #[test]
    fn rejects_short_packets_and_unknown_tokens_while_accepting_cgnat_cookie_migration() {
        let network = MediaUdp::default();
        let host: HostAddress = "127.0.0.1".parse().unwrap();
        let client = UdpSocket::bind(host.with_port(0)).unwrap();
        let selected = network
            .subscribe(host.with_port(0), host, [1; 16], true)
            .unwrap();
        let fixed = selected.socket().local_addr().unwrap();
        let cgnat_migrated = network
            .subscribe(fixed, "127.0.0.2".parse().unwrap(), [2; 16], true)
            .unwrap();
        client.send_to(b"PING", fixed).unwrap();
        ping(&client, fixed, [3; 16], 20);
        ping(&client, fixed, selected.cookie, 19);
        assert_eq!(selected.wait(Duration::from_millis(75)).unwrap(), None);
        // Matching 16-byte cookie from a different CGNAT exit IP is accepted and updates destination.
        ping(&client, fixed, cgnat_migrated.cookie, 20);
        assert_eq!(
            cgnat_migrated.wait(Duration::from_secs(2)).unwrap(),
            Some(client.local_addr().unwrap())
        );
        ping(&client, fixed, selected.cookie, 20);
        assert_eq!(
            selected.wait(Duration::from_secs(2)).unwrap(),
            Some(client.local_addr().unwrap())
        );
    }

    #[test]
    fn subscribe_releases_ports_lock_during_addr_in_use_retry_so_endpoint_drop_succeeds() {
        let network = Arc::new(MediaUdp::default());
        let host: HostAddress = "127.0.0.1".parse().unwrap();
        let first = network
            .subscribe(host.with_port(0), host, *b"stale-session-01", true)
            .unwrap();
        let fixed = first.socket().local_addr().unwrap();

        // Mark the existing channel stopped so the next `subscribe` takes the stale/rebind path
        // while `first` still owns the UDP socket until `Endpoint::drop` runs on another thread.
        first
            .channel
            .as_ref()
            .unwrap()
            .stop
            .store(true, Ordering::Release);

        let dropper = thread::spawn(move || {
            thread::sleep(Duration::from_millis(30));
            drop(first);
        });

        let rebound = network
            .subscribe(fixed, host, *b"fresh-session-02", true)
            .expect("subscribe must release ports lock while retrying so Endpoint::drop can finish");
        dropper.join().unwrap();
        assert_eq!(rebound.socket().local_addr().unwrap(), fixed);
    }

    #[test]
    fn classifies_transient_vs_network_down_udp_recv_errors() {
        for kind in [
            ErrorKind::WouldBlock,
            ErrorKind::Interrupted,
            ErrorKind::TimedOut,
            ErrorKind::ConnectionReset,
            ErrorKind::ConnectionRefused,
            ErrorKind::ConnectionAborted,
        ] {
            assert_eq!(
                classify_udp_recv_error(&io::Error::from(kind)),
                UdpRecvErrorClass::Transient,
                "{kind:?} should be Transient"
            );
        }
        for kind in [
            ErrorKind::NetworkDown,
            ErrorKind::NetworkUnreachable,
            ErrorKind::HostUnreachable,
            ErrorKind::AddrNotAvailable,
        ] {
            assert_eq!(
                classify_udp_recv_error(&io::Error::from(kind)),
                UdpRecvErrorClass::NetworkDown,
                "{kind:?} should be NetworkDown"
            );
        }
        assert_eq!(
            classify_udp_recv_error(&io::Error::from(ErrorKind::PermissionDenied)),
            UdpRecvErrorClass::Fatal
        );
        #[cfg(windows)]
        {
            for code in [10049, 10050, 10051, 10052, 10065] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::NetworkDown,
                    "WSA {code} should be NetworkDown"
                );
            }
            for code in [996, 997, 10035, 10036, 10037, 10040, 10053, 10054, 10055, 10061] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::Transient,
                    "WSA {code} should be Transient"
                );
            }
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            for code in [
                libc::ENETDOWN,
                libc::ENETUNREACH,
                libc::EHOSTDOWN,
                libc::EHOSTUNREACH,
                libc::EADDRNOTAVAIL,
            ] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::NetworkDown,
                    "errno {code} should be NetworkDown"
                );
            }
            for code in [libc::ENOBUFS, libc::EMSGSIZE] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::Transient,
                    "errno {code} should be Transient"
                );
            }
        }
        #[cfg(target_os = "macos")]
        {
            for code in [49, 50, 51, 64, 65] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::NetworkDown
                );
            }
            for code in [40, 55] {
                assert_eq!(
                    classify_udp_recv_error(&io::Error::from_raw_os_error(code)),
                    UdpRecvErrorClass::Transient
                );
            }
        }
    }
}

pub(crate) struct Endpoint {
    channel: Option<Arc<Channel>>,
    ports: Arc<Ports>,
    address: SocketAddr,
    cookie: Cookie,
    receive: Receiver<SocketAddr>,
}

impl Endpoint {
    pub(crate) fn socket(&self) -> &UdpSocket {
        &self.channel.as_ref().unwrap().socket
    }

    pub(crate) fn poll(&self) -> io::Result<Option<SocketAddr>> {
        match self.receive.try_recv() {
            Ok(address) => Ok(Some(address)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(ErrorKind::BrokenPipe.into()),
        }
    }

    pub(crate) fn wait(&self, timeout: Duration) -> io::Result<Option<SocketAddr>> {
        match self.receive.recv_timeout(timeout) {
            Ok(address) => Ok(Some(address)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(ErrorKind::BrokenPipe.into()),
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        let mut ports = self.ports.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(channel) = self.channel.take() {
            channel
                .routes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&self.cookie);
            if Arc::strong_count(&channel) == 1 {
                ports.remove(&self.address);
            }
            // Close the last receiver before another launch can bind the port.
            drop(channel);
        }
    }
}
