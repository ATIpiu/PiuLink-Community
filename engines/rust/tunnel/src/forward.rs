use crate::{raw, Config, Role, DESKTOP_FILE_RECEIVE_PORT, FILE_TRANSFER_PORT};
use quinn::{Connection, RecvStream, SendStream, VarInt};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, Semaphore},
};

const STREAM_ERROR: VarInt = VarInt::from_u32(0x5049);
const MAX_ACTIVE_STREAMS: usize = 64;
const MAX_EPHEMERAL_PORT_ATTEMPTS: usize = 64;
const MAX_LOOPBACK_ADDR_ATTEMPTS: usize = 16;
const TCP_SETUP_TIMEOUT: Duration = Duration::from_secs(5);
const RELIABLE_UDP_HEADER: [u8; 5] = [b'P', b'U', 1, 0, 0];
const RELIABLE_UDP_ACK: u8 = 0x01;
const RELIABLE_VIDEO_QUEUE: usize = 192;

fn is_video_udp_port(udp_ports: &[u16], port: u16) -> bool {
    udp_ports.first().copied() == Some(port)
}

fn is_valid_ephemeral_file_port(port: u16, reverse_file_target_port: u16) -> bool {
    port >= 1024
        && port != FILE_TRANSFER_PORT
        && port != DESKTOP_FILE_RECEIVE_PORT
        && port != reverse_file_target_port
        && !crate::DEFAULT_TCP_PORTS.contains(&port)
}

async fn bind_ephemeral_tcp_listener(
    listen_ip: IpAddr,
    reverse_file_target_port: u16,
) -> io::Result<(TcpListener, u16)> {
    bind_ephemeral_tcp_listener_with(reverse_file_target_port, || async {
        let candidate = TcpListener::bind((listen_ip, 0)).await?;
        let allocated = candidate.local_addr()?.port();
        Ok((candidate, allocated))
    })
    .await
}

async fn bind_ephemeral_tcp_listener_with<T, F, Fut>(
    reverse_file_target_port: u16,
    mut bind_once: F,
) -> io::Result<(T, u16)>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = io::Result<(T, u16)>>,
{
    let mut reserved = Vec::with_capacity(MAX_EPHEMERAL_PORT_ATTEMPTS);
    for _ in 0..MAX_EPHEMERAL_PORT_ATTEMPTS {
        let (candidate, allocated) = bind_once().await?;
        if is_valid_ephemeral_file_port(allocated, reverse_file_target_port) {
            return Ok((candidate, allocated));
        }
        reserved.push(candidate);
    }
    Err(io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        format!(
            "failed to allocate ephemeral TCP port after {MAX_EPHEMERAL_PORT_ATTEMPTS} attempts"
        ),
    ))
}

pub struct StartedForwarders {
    pub listen_ip: IpAddr,
    pub file_transfer_port: u16,
    pub tcp_port_map: HashMap<u16, u16>,
    pub udp_port_map: HashMap<u16, u16>,
    pub tcp_streams: Arc<AtomicU64>,
}

pub fn is_port_conflict_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
    ) {
        return true;
    }
    #[cfg(windows)]
    if matches!(err.raw_os_error(), Some(10013 | 10048)) {
        return true;
    }
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(libc::EADDRINUSE | libc::EACCES)) {
        return true;
    }
    false
}

fn format_bind_error(proto: &str, ip: IpAddr, port: u16, err: &io::Error) -> io::Error {
    let msg = format!("bind {proto} {ip}:{port} failed: {err}");
    io::Error::new(err.kind(), msg)
}

async fn bind_source_tcp_listener(
    listen_ip: IpAddr,
    port: u16,
    ephemeral_file_port: bool,
    reverse_file_target_port: u16,
    allow_ephemeral_fallback: bool,
) -> io::Result<(TcpListener, u16)> {
    if port == FILE_TRANSFER_PORT && ephemeral_file_port {
        return bind_ephemeral_tcp_listener(listen_ip, reverse_file_target_port).await;
    }
    match TcpListener::bind((listen_ip, port)).await {
        Ok(bound) => {
            let actual = bound.local_addr()?.port();
            Ok((bound, actual))
        }
        Err(err) if allow_ephemeral_fallback && is_port_conflict_error(&err) => {
            bind_ephemeral_tcp_listener(listen_ip, reverse_file_target_port).await
        }
        Err(err) => Err(format_bind_error("TCP", listen_ip, port, &err)),
    }
}

fn create_source_udp_socket(listen_ip: IpAddr, port: u16) -> io::Result<UdpSocket> {
    let domain = if listen_ip.is_ipv4() {
        Domain::IPV4
    } else {
        Domain::IPV6
    };
    let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
    let _ = sock.set_recv_buffer_size(4 << 20);
    let _ = sock.set_send_buffer_size(4 << 20);
    sock.set_nonblocking(true)?;
    sock.bind(&SocketAddr::new(listen_ip, port).into())?;
    let std_sock: std::net::UdpSocket = sock.into();
    crate::net_iface::disable_udp_connreset(&std_sock);
    UdpSocket::from_std(std_sock)
}

fn bind_source_udp_socket(
    listen_ip: IpAddr,
    port: u16,
    allow_ephemeral_fallback: bool,
) -> io::Result<(UdpSocket, u16)> {
    match create_source_udp_socket(listen_ip, port) {
        Ok(udp) => {
            let actual = udp.local_addr()?.port();
            Ok((udp, actual))
        }
        Err(err) if allow_ephemeral_fallback && is_port_conflict_error(&err) => {
            let udp = create_source_udp_socket(listen_ip, 0)?;
            let actual = udp.local_addr()?.port();
            Ok((udp, actual))
        }
        Err(err) => Err(format_bind_error("UDP", listen_ip, port, &err)),
    }
}

struct SourceUdpProxy {
    socket: UdpSocket,
    client: Mutex<Option<SocketAddr>>,
}

struct BoundSourceForwarders {
    listen_ip: IpAddr,
    file_port: u16,
    tcp_listeners: Vec<(u16, TcpListener)>,
    tcp_port_map: HashMap<u16, u16>,
    udp_proxies: HashMap<u16, Arc<SourceUdpProxy>>,
    udp_port_map: HashMap<u16, u16>,
}

fn pick_fresh_loopback_v4(avoid: &HashSet<IpAddr>) -> IpAddr {
    for _ in 0..32 {
        let b1 = 16u8 + (rand::random::<u8>() % 224); // 16..=239
        let b2 = 1u8 + (rand::random::<u8>() % 254);  // 1..=254
        let b3 = 2u8 + (rand::random::<u8>() % 253);  // 2..=254
        let candidate = IpAddr::V4(std::net::Ipv4Addr::new(127, b1, b2, b3));
        if !avoid.contains(&candidate) {
            return candidate;
        }
    }
    IpAddr::V4(std::net::Ipv4Addr::new(
        127,
        16 + (rand::random::<u8>() % 224),
        1 + (rand::random::<u8>() % 254),
        2 + (rand::random::<u8>() % 253),
    ))
}

async fn try_bind_source_ports_on_ip(
    listen_ip: IpAddr,
    tcp_ports: &[u16],
    udp_ports: &[u16],
    ephemeral_file_port: bool,
    reverse_file_target_port: u16,
    allow_ephemeral_port_fallback: bool,
) -> io::Result<BoundSourceForwarders> {
    let mut tcp_listeners = Vec::with_capacity(tcp_ports.len());
    let mut tcp_port_map = HashMap::with_capacity(tcp_ports.len());
    let mut file_port = 0u16;
    for &port in tcp_ports {
        let (listener, actual_port) = bind_source_tcp_listener(
            listen_ip,
            port,
            ephemeral_file_port,
            reverse_file_target_port,
            allow_ephemeral_port_fallback,
        )
        .await?;
        tcp_port_map.insert(port, actual_port);
        if port == FILE_TRANSFER_PORT {
            file_port = actual_port;
        }
        tcp_listeners.push((port, listener));
    }

    let mut udp_proxies = HashMap::with_capacity(udp_ports.len());
    let mut udp_port_map = HashMap::with_capacity(udp_ports.len());
    for &port in udp_ports {
        let (udp, actual_port) =
            bind_source_udp_socket(listen_ip, port, allow_ephemeral_port_fallback)?;
        udp_port_map.insert(port, actual_port);
        udp_proxies.insert(
            port,
            Arc::new(SourceUdpProxy {
                socket: udp,
                client: Mutex::new(None),
            }),
        );
    }

    Ok(BoundSourceForwarders {
        listen_ip,
        file_port,
        tcp_listeners,
        tcp_port_map,
        udp_proxies,
        udp_port_map,
    })
}

async fn bind_source_forwarder_ports(
    listen_ip: IpAddr,
    tcp_ports: &[u16],
    udp_ports: &[u16],
    ephemeral_file_port: bool,
    reverse_file_target_port: u16,
    allow_ephemeral_port_fallback: bool,
) -> io::Result<BoundSourceForwarders> {
    let first_err = match try_bind_source_ports_on_ip(
        listen_ip,
        tcp_ports,
        udp_ports,
        ephemeral_file_port,
        reverse_file_target_port,
        allow_ephemeral_port_fallback,
    )
    .await
    {
        Ok(bound) => return Ok(bound),
        Err(err) if is_port_conflict_error(&err) && listen_ip.is_ipv4() => err,
        Err(err) => return Err(err),
    };

    // On IPv4 loopback (Windows/Linux), a co-located Host or colliding deterministic
    // loopback session can occupy the requested 127.x.y.z:port (os error 10048 / 10013).
    // Retry atomically on fresh random 127.x.y.z loopback addresses so exact virtual
    // ports remain usable without colliding with 127.0.0.1.
    let mut tried = HashSet::with_capacity(MAX_LOOPBACK_ADDR_ATTEMPTS + 2);
    tried.insert(listen_ip);
    tried.insert(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    for _ in 0..MAX_LOOPBACK_ADDR_ATTEMPTS {
        let candidate_ip = pick_fresh_loopback_v4(&tried);
        tried.insert(candidate_ip);
        match try_bind_source_ports_on_ip(
            candidate_ip,
            tcp_ports,
            udp_ports,
            ephemeral_file_port,
            reverse_file_target_port,
            allow_ephemeral_port_fallback,
        )
        .await
        {
            Ok(bound) => return Ok(bound),
            Err(err) if is_port_conflict_error(&err) => continue,
            Err(err) if err.kind() == io::ErrorKind::AddrNotAvailable => break,
            Err(_) => break,
        }
    }

    // macOS normally exposes only 127.0.0.1 on lo0. Keep the standard ports
    // together on IPv6 loopback if none of the IPv4 aliases can be bound.
    // Source clients learn the actual address from the ready event.
    #[cfg(target_os = "macos")]
    if listen_ip.is_loopback() {
        if let Ok(bound) = try_bind_source_ports_on_ip(
            IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
            tcp_ports,
            udp_ports,
            ephemeral_file_port,
            reverse_file_target_port,
            allow_ephemeral_port_fallback,
        )
        .await
        {
            return Ok(bound);
        }
    }

    Err(first_err)
}

#[allow(clippy::too_many_arguments)]
pub async fn start_forwarders(
    cfg: &Config,
    connection: &Connection,
    reverse_transfer: bool,
    sender: raw::Sender,
    receiver: raw::Receiver,
    raw_in: mpsc::Receiver<(Vec<u8>, SocketAddr)>,
    priority_out: mpsc::Sender<Vec<u8>>,
    video_out: mpsc::Sender<Vec<u8>>,
    on_authenticated_peer: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>>,
) -> io::Result<StartedForwarders> {
    let listen_ip: IpAddr = cfg
        .listen_host
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid listenHost"))?;
    let forward_ip: IpAddr = cfg
        .forward_host
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid forwardHost"))?;
    let tcp_streams = Arc::new(AtomicU64::new(0));
    let limit = Arc::new(Semaphore::new(MAX_ACTIVE_STREAMS));

    match cfg.role {
        Role::Source => {
            let bound = bind_source_forwarder_ports(
                listen_ip,
                &cfg.tcp_ports,
                &cfg.udp_ports,
                cfg.ephemeral_file_port,
                cfg.reverse_file_target_port,
                cfg.allow_ephemeral_port_fallback,
            )
            .await?;
            let actual_listen_ip = bound.listen_ip;
            let file_port = bound.file_port;
            let tcp_port_map = bound.tcp_port_map;
            let udp_port_map = bound.udp_port_map;
            let tcp_listeners = bound.tcp_listeners;
            let udp_proxies = bound.udp_proxies;

            for (port, listener) in tcp_listeners {
                tokio::spawn(accept_local_tcp(
                    listener,
                    port,
                    connection.clone(),
                    limit.clone(),
                    tcp_streams.clone(),
                ));
            }
            let mut allowed = HashSet::new();
            let mut reverse_remap = HashMap::new();
            if reverse_transfer {
                allowed.insert(FILE_TRANSFER_PORT);
                let target_override = if cfg.reverse_file_target_port != 0 {
                    cfg.reverse_file_target_port
                } else {
                    DESKTOP_FILE_RECEIVE_PORT
                };
                reverse_remap.insert(FILE_TRANSFER_PORT, target_override);
            }
            let sender = Arc::new(sender);
            let counters = sender.counters();
            tokio::spawn(accept_remote_streams(
                connection.clone(),
                forward_ip,
                allowed,
                reverse_remap,
                Some((udp_proxies.clone(), counters)),
                limit.clone(),
                tcp_streams.clone(),
            ));

            for (&port, proxy) in &udp_proxies {
                let out = if is_video_udp_port(&cfg.udp_ports, port) {
                    video_out.clone()
                } else {
                    priority_out.clone()
                };
                tokio::spawn(read_source_udp(
                    port,
                    proxy.clone(),
                    sender.clone(),
                    out,
                ));
            }
            tokio::spawn(write_source_udp(
                udp_proxies,
                receiver,
                raw_in,
                on_authenticated_peer,
            ));

            Ok(StartedForwarders {
                listen_ip: actual_listen_ip,
                file_transfer_port: file_port,
                tcp_port_map,
                udp_port_map,
                tcp_streams,
            })
        }
        Role::Host => {
            let mut file_port = 0u16;
            if reverse_transfer {
                let (reverse_listener, allocated_port) =
                    bind_ephemeral_tcp_listener(listen_ip, cfg.reverse_file_target_port).await?;
                file_port = allocated_port;
                tokio::spawn(accept_local_tcp(
                    reverse_listener,
                    FILE_TRANSFER_PORT,
                    connection.clone(),
                    limit.clone(),
                    tcp_streams.clone(),
                ));
            }

            let allowed: HashSet<u16> = cfg.tcp_ports.iter().copied().collect();
            tokio::spawn(accept_remote_streams(
                connection.clone(),
                forward_ip,
                allowed,
                cfg.host_tcp_mappings().collect(),
                None,
                limit.clone(),
                tcp_streams.clone(),
            ));

            let mut host_udp = HashMap::with_capacity(cfg.udp_ports.len());
            let bind_unspec: IpAddr = if forward_ip.is_ipv4() {
                IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
            } else {
                IpAddr::V6(std::net::Ipv6Addr::LOCALHOST)
            };
            for &port in &cfg.udp_ports {
                let domain = if forward_ip.is_ipv4() {
                    Domain::IPV4
                } else {
                    Domain::IPV6
                };
                let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
                let _ = sock.set_recv_buffer_size(4 << 20);
                let _ = sock.set_send_buffer_size(4 << 20);
                sock.set_nonblocking(true)?;
                sock.bind(&SocketAddr::new(bind_unspec, 0).into())?;
                sock.connect(&SocketAddr::new(forward_ip, port).into())?;
                let std_sock: std::net::UdpSocket = sock.into();
                crate::net_iface::disable_udp_connreset(&std_sock);
                let udp = Arc::new(UdpSocket::from_std(std_sock)?);
                host_udp.insert(port, udp);
            }

            let sender = Arc::new(sender);
            let reliable_active = Arc::new(AtomicBool::new(false));
            let (reliable_tx, reliable_rx) =
                mpsc::channel::<(u16, Vec<u8>)>(RELIABLE_VIDEO_QUEUE);
            tokio::spawn(drive_reliable_video_stream(
                connection.clone(),
                reliable_active.clone(),
                reliable_rx,
                sender.counters(),
            ));
            for (&port, sock) in &host_udp {
                let is_video = is_video_udp_port(&cfg.udp_ports, port);
                let out = if is_video {
                    video_out.clone()
                } else {
                    priority_out.clone()
                };
                let reliable = if is_video {
                    Some((reliable_active.clone(), reliable_tx.clone()))
                } else {
                    None
                };
                tokio::spawn(read_host_udp(
                    port,
                    sock.clone(),
                    sender.clone(),
                    out,
                    reliable,
                ));
            }
            tokio::spawn(write_host_udp(
                host_udp,
                receiver,
                raw_in,
                on_authenticated_peer,
            ));

            Ok(StartedForwarders {
                listen_ip,
                file_transfer_port: file_port,
                tcp_port_map: HashMap::new(),
                udp_port_map: HashMap::new(),
                tcp_streams,
            })
        }
    }
}

fn is_transient_accept_error(err: &io::Error) -> bool {
    if matches!(
        err.kind(),
        io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::Interrupted
            | io::ErrorKind::WouldBlock
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(libc::EMFILE | libc::ENFILE)) {
        return true;
    }
    false
}

async fn accept_local_tcp(
    listener: TcpListener,
    port: u16,
    connection: Connection,
    limit: Arc<Semaphore>,
    tcp_streams: Arc<AtomicU64>,
) {
    loop {
        let (tcp, client) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(err) if is_transient_accept_error(&err) => {
                #[cfg(unix)]
                if matches!(err.raw_os_error(), Some(libc::EMFILE | libc::ENFILE)) {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                continue;
            }
            Err(_) => break,
        };
        if !client.ip().is_loopback() {
            continue;
        }
        let _ = tcp.set_nodelay(true);
        let Ok(admission) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let conn = connection.clone();
        let streams = tcp_streams.clone();
        tokio::spawn(async move {
            let _admission = admission;
            if let Ok(Ok((mut send, recv))) =
                tokio::time::timeout(TCP_SETUP_TIMEOUT, conn.open_bi()).await
            {
                streams.fetch_add(1, Ordering::Relaxed);
                let [high, low] = port.to_be_bytes();
                if let Ok(Ok(())) = tokio::time::timeout(
                    TCP_SETUP_TIMEOUT,
                    send.write_all(&[b'P', b'T', 1, high, low]),
                )
                .await
                {
                    let _ = proxy_tcp(tcp, send, recv).await;
                    return;
                }
                let _ = send.reset(STREAM_ERROR);
            }
        });
    }
}

async fn accept_remote_streams(
    connection: Connection,
    forward_ip: IpAddr,
    allowed: HashSet<u16>,
    remap: HashMap<u16, u16>,
    udp_sink: Option<(HashMap<u16, Arc<SourceUdpProxy>>, Arc<raw::Counters>)>,
    limit: Arc<Semaphore>,
    tcp_streams: Arc<AtomicU64>,
) {
    let remap = Arc::new(remap);
    while let Ok((mut send, mut recv)) = connection.accept_bi().await {
        let Ok(admission) = limit.clone().try_acquire_owned() else {
            let _ = send.reset(STREAM_ERROR);
            let _ = recv.stop(STREAM_ERROR);
            continue;
        };
        let allowed = allowed.clone();
        let remap = remap.clone();
        let udp_sink = udp_sink.clone();
        let streams = tcp_streams.clone();
        tokio::spawn(async move {
            let _admission = admission;
            let mut header = [0u8; 5];
            let observed =
                tokio::time::timeout(TCP_SETUP_TIMEOUT, recv.read_exact(&mut header)).await;
            if matches!(observed, Ok(Ok(()))) {
                if header == RELIABLE_UDP_HEADER {
                    if let Some((proxies, counters)) = udp_sink {
                        if send.write_all(&[RELIABLE_UDP_ACK]).await.is_ok() {
                            let _ = receive_reliable_udp(recv, proxies, counters).await;
                            return;
                        }
                    }
                } else if header[..3] == [b'P', b'T', 1] {
                    let requested = u16::from_be_bytes([header[3], header[4]]);
                    if allowed.contains(&requested) {
                        let actual_port = remap.get(&requested).copied().unwrap_or(requested);
                        if let Ok(Ok(tcp)) = tokio::time::timeout(
                            TCP_SETUP_TIMEOUT,
                            TcpStream::connect((forward_ip, actual_port)),
                        )
                        .await
                        {
                            let _ = tcp.set_nodelay(true);
                            streams.fetch_add(1, Ordering::Relaxed);
                            let _ = proxy_tcp(tcp, send, recv).await;
                            return;
                        }
                    }
                }
            }
            let _ = send.reset(STREAM_ERROR);
            let _ = recv.stop(STREAM_ERROR);
        });
    }
}

async fn drive_reliable_video_stream(
    connection: Connection,
    active: Arc<AtomicBool>,
    mut rx: mpsc::Receiver<(u16, Vec<u8>)>,
    counters: Arc<raw::Counters>,
) {
    let Ok(Ok((mut send, mut recv))) =
        tokio::time::timeout(TCP_SETUP_TIMEOUT, connection.open_bi()).await
    else {
        return;
    };
    if tokio::time::timeout(TCP_SETUP_TIMEOUT, send.write_all(&RELIABLE_UDP_HEADER))
        .await
        .is_err()
    {
        let _ = send.reset(STREAM_ERROR);
        return;
    }
    let mut ack = [0u8; 1];
    let acked = matches!(
        tokio::time::timeout(Duration::from_secs(3), recv.read_exact(&mut ack)).await,
        Ok(Ok(())) if ack[0] == RELIABLE_UDP_ACK
    );
    if !acked {
        let _ = send.reset(STREAM_ERROR);
        let _ = recv.stop(STREAM_ERROR);
        return;
    }
    active.store(true, Ordering::Release);
    let mut batch = Vec::with_capacity(32 * 1024);
    while let Some((first_port, first_payload)) = rx.recv().await {
        batch.clear();
        let mut batch_packets = 0u64;
        let mut batch_bytes = 0u64;
        let mut item = Some((first_port, first_payload));
        while let Some((port, payload)) = item {
            if let Ok(len) = u16::try_from(payload.len()) {
                batch.extend_from_slice(&port.to_be_bytes());
                batch.extend_from_slice(&len.to_be_bytes());
                batch.extend_from_slice(&payload);
                batch_packets += 1;
                batch_bytes += payload.len() as u64;
            } else {
                counters.dropped.fetch_add(1, Ordering::Relaxed);
            }
            if batch.len() >= 16 * 1024 {
                break;
            }
            item = rx.try_recv().ok();
        }
        if !batch.is_empty() {
            if send.write_all(&batch).await.is_err() {
                break;
            }
            counters
                .packets_sent
                .fetch_add(batch_packets, Ordering::Relaxed);
            counters.bytes_sent.fetch_add(batch_bytes, Ordering::Relaxed);
        }
    }
    active.store(false, Ordering::Release);
    let _ = send.reset(STREAM_ERROR);
}

async fn receive_reliable_udp(
    mut recv: RecvStream,
    proxies: HashMap<u16, Arc<SourceUdpProxy>>,
    counters: Arc<raw::Counters>,
) -> io::Result<()> {
    let mut meta = [0u8; 4];
    let mut payload = vec![0u8; 2048];
    loop {
        if recv.read_exact(&mut meta).await.is_err() {
            return Ok(());
        }
        let port = u16::from_be_bytes([meta[0], meta[1]]);
        let len = u16::from_be_bytes([meta[2], meta[3]]) as usize;
        if payload.len() < len {
            payload.resize(len, 0);
        }
        if recv.read_exact(&mut payload[..len]).await.is_err() {
            return Ok(());
        }
        counters.packets_recv.fetch_add(1, Ordering::Relaxed);
        counters.bytes_recv.fetch_add(len as u64, Ordering::Relaxed);
        if let Some(proxy) = proxies.get(&port) {
            let client = proxy.client.lock().ok().and_then(|v| *v);
            if let Some(dest) = client {
                if let Err(err) = proxy.socket.send_to(&payload[..len], dest).await {
                    let is_refused = err.kind() == io::ErrorKind::ConnectionRefused
                        || err.raw_os_error() == Some(10061);
                    if is_refused {
                        if let Ok(mut guard) = proxy.client.lock() {
                            if *guard == Some(dest) {
                                *guard = None;
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn proxy_tcp(tcp: TcpStream, mut send: SendStream, mut recv: RecvStream) -> io::Result<()> {
    let (mut local_read, mut local_write) = tcp.into_split();
    let up = async {
        match tokio::io::copy(&mut local_read, &mut send).await {
            Ok(_) => {
                send.finish().map_err(io::Error::other)?;
                Ok::<(), io::Error>(())
            }
            Err(err) => {
                let _ = send.reset(STREAM_ERROR);
                Err(err)
            }
        }
    };
    let down = async {
        match tokio::io::copy(&mut recv, &mut local_write).await {
            Ok(_) => {
                if let Err(err) = local_write.shutdown().await {
                    if !matches!(
                        err.kind(),
                        io::ErrorKind::NotConnected
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionReset
                    ) {
                        return Err(err);
                    }
                }
                Ok::<(), io::Error>(())
            }
            Err(err) => {
                let _ = recv.stop(STREAM_ERROR);
                Err(err)
            }
        }
    };
    // Drive both directions independently so an early server HTTP error or file rejection
    // finishes draining to the local peer even if the local upload half fails or resets.
    let (up_res, down_res) = tokio::join!(up, down);
    up_res.and(down_res)
}

async fn read_source_udp(
    port: u16,
    proxy: Arc<SourceUdpProxy>,
    sender: Arc<raw::Sender>,
    raw_out: mpsc::Sender<Vec<u8>>,
) {
    let mut packet = vec![0u8; 65535];
    loop {
        let (len, origin) = match proxy.socket.recv_from(&mut packet).await {
            Ok(pair) => pair,
            Err(ref e) => match crate::net_iface::classify_udp_recv_error(e) {
                crate::net_iface::UdpRecvErrorClass::Transient => continue,
                crate::net_iface::UdpRecvErrorClass::NetworkDown => {
                    tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                    continue;
                }
                crate::net_iface::UdpRecvErrorClass::Fatal => break,
            },
        };
        if !origin.ip().is_loopback() {
            continue;
        }
        if let Ok(mut guard) = proxy.client.lock() {
            *guard = Some(origin);
        }
        sender.enqueue(&raw_out, port, &packet[..len]);
    }
}

async fn write_source_udp(
    proxies: HashMap<u16, Arc<SourceUdpProxy>>,
    mut receiver: raw::Receiver,
    mut raw_in: mpsc::Receiver<(Vec<u8>, SocketAddr)>,
    on_authenticated_peer: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>>,
) {
    while let Some((packet, src)) = raw_in.recv().await {
        let Some((port, payload)) = receiver.decode(&packet) else {
            continue;
        };
        if let Some(ref update_peer) = on_authenticated_peer {
            update_peer(src);
        }
        if let Some(proxy) = proxies.get(&port) {
            let client = proxy.client.lock().ok().and_then(|v| *v);
            if let Some(dest) = client {
                if let Err(err) = proxy.socket.send_to(&payload, dest).await {
                    let is_refused = err.kind() == io::ErrorKind::ConnectionRefused
                        || err.raw_os_error() == Some(10061);
                    if is_refused {
                        if let Ok(mut guard) = proxy.client.lock() {
                            if *guard == Some(dest) {
                                *guard = None;
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn read_host_udp(
    port: u16,
    sock: Arc<UdpSocket>,
    sender: Arc<raw::Sender>,
    raw_out: mpsc::Sender<Vec<u8>>,
    reliable: Option<(Arc<AtomicBool>, mpsc::Sender<(u16, Vec<u8>)>)>,
) {
    let mut packet = vec![0u8; 65535];
    loop {
        let len = match sock.recv(&mut packet).await {
            Ok(len) => len,
            Err(ref error) => match crate::net_iface::classify_udp_recv_error(error) {
                crate::net_iface::UdpRecvErrorClass::Transient => continue,
                crate::net_iface::UdpRecvErrorClass::NetworkDown => {
                    tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                    continue;
                }
                crate::net_iface::UdpRecvErrorClass::Fatal => break,
            },
        };
        if let Some((ref active, ref tx)) = reliable {
            if active.load(Ordering::Acquire) {
                if tx.send((port, packet[..len].to_vec())).await.is_err() {
                    active.store(false, Ordering::Release);
                    sender.enqueue(&raw_out, port, &packet[..len]);
                }
                continue;
            }
        }
        sender.enqueue(&raw_out, port, &packet[..len]);
    }
}

async fn write_host_udp(
    sockets: HashMap<u16, Arc<UdpSocket>>,
    mut receiver: raw::Receiver,
    mut raw_in: mpsc::Receiver<(Vec<u8>, SocketAddr)>,
    on_authenticated_peer: Option<Arc<dyn Fn(SocketAddr) + Send + Sync>>,
) {
    while let Some((packet, src)) = raw_in.recv().await {
        let Some((port, payload)) = receiver.decode(&packet) else {
            continue;
        };
        if let Some(ref update_peer) = on_authenticated_peer {
            update_peer(src);
        }
        if let Some(sock) = sockets.get(&port) {
            let _ = sock.send(&payload).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[tokio::test]
    async fn bind_ephemeral_tcp_listener_allocates_valid_port() {
        let (listener, port) =
            bind_ephemeral_tcp_listener(IpAddr::V4(Ipv4Addr::LOCALHOST), 0)
                .await
                .expect("ephemeral bind should succeed on localhost");
        assert!(is_valid_ephemeral_file_port(port, 0));
        assert_eq!(listener.local_addr().unwrap().port(), port);
    }

    #[tokio::test]
    async fn bind_ephemeral_tcp_listener_retries_disallowed_ports_then_succeeds() {
        let sequence = [80u16, FILE_TRANSFER_PORT, DESKTOP_FILE_RECEIVE_PORT, 55000, 55123];
        let mut idx = 0usize;
        let (token, port) = bind_ephemeral_tcp_listener_with(55000, || {
            let p = sequence[idx];
            idx += 1;
            async move { Ok((p, p)) }
        })
        .await
        .expect("should succeed once a valid port is returned");
        assert_eq!(token, 55123);
        assert_eq!(port, 55123);
        assert_eq!(idx, 5);
    }

    #[tokio::test]
    async fn bind_ephemeral_tcp_listener_fails_after_bounded_attempts() {
        let mut attempts = 0usize;
        let err = bind_ephemeral_tcp_listener_with(0, || {
            attempts += 1;
            async move { Ok(((), FILE_TRANSFER_PORT)) }
        })
        .await
        .expect_err("should fail when all attempts collide with reserved ports");
        assert_eq!(attempts, MAX_EPHEMERAL_PORT_ATTEMPTS);
        assert_eq!(err.kind(), io::ErrorKind::AddrNotAvailable);
        assert!(err.to_string().contains("64"));
    }

    #[tokio::test]
    async fn bind_source_tcp_listener_falls_back_on_conflict_when_enabled() {
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let occupied = TcpListener::bind((ip, 0))
            .await
            .expect("bind occupied listener");
        let busy_port = occupied.local_addr().unwrap().port();

        let (fallback, actual) = bind_source_tcp_listener(ip, busy_port, false, 0, true)
            .await
            .expect("fallback bind should succeed on conflict");
        assert_ne!(actual, busy_port);
        assert_eq!(fallback.local_addr().unwrap().port(), actual);

        let err = bind_source_tcp_listener(ip, busy_port, false, 0, false)
            .await
            .expect_err("should fail without fallback when port is occupied");
        assert!(is_port_conflict_error(&err));
        assert!(err.to_string().contains(&busy_port.to_string()));
    }

    #[tokio::test]
    async fn bind_source_forwarder_ports_retries_fresh_loopback_ip_on_port_conflict() {
        let primary_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let occupied = TcpListener::bind((primary_ip, 0))
            .await
            .expect("bind occupied listener on 127.0.0.1");
        let busy_tcp_port = occupied.local_addr().unwrap().port();
        let udp_probe = UdpSocket::bind((primary_ip, 0))
            .await
            .expect("allocate free udp port");
        let free_udp_port = udp_probe.local_addr().unwrap().port();
        drop(udp_probe);

        let bound = bind_source_forwarder_ports(
            primary_ip,
            &[busy_tcp_port],
            &[free_udp_port],
            false,
            0,
            false,
        )
        .await
        .expect("should automatically retry on another loopback address");
        assert!(bound.listen_ip.is_loopback());
        assert_ne!(bound.listen_ip, primary_ip);
        assert_eq!(bound.tcp_port_map.get(&busy_tcp_port), Some(&busy_tcp_port));
        assert_eq!(bound.udp_port_map.get(&free_udp_port), Some(&free_udp_port));
    }

    #[test]
    fn video_udp_port_tracks_first_configured_port() {
        assert!(is_video_udp_port(&[48998, 48999, 49000, 49010], 48998));
        assert!(!is_video_udp_port(&[48998, 48999, 49000, 49010], 48999));
        assert!(is_video_udp_port(&[52000, 52001, 52002, 52012], 52000));
        assert!(!is_video_udp_port(&[52000, 52001, 52002, 52012], 48998));
        assert!(!is_video_udp_port(&[], 48998));
    }
}
