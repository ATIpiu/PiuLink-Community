use crate::{raw, Config, Role, DESKTOP_FILE_RECEIVE_PORT, FILE_TRANSFER_PORT};
use quinn::{Connection, RecvStream, SendStream, VarInt};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        atomic::{AtomicU64, Ordering},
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
const TCP_SETUP_TIMEOUT: Duration = Duration::from_secs(5);
const VIDEO_UDP_PORT: u16 = 48998;

pub struct StartedForwarders {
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

async fn bind_ephemeral_tcp_listener(
    listen_ip: IpAddr,
    reverse_file_target_port: u16,
) -> io::Result<(TcpListener, u16)> {
    let mut reserved = Vec::new();
    loop {
        let candidate = TcpListener::bind((listen_ip, 0)).await?;
        let allocated = candidate.local_addr()?.port();
        if allocated >= 1024
            && allocated != FILE_TRANSFER_PORT
            && allocated != DESKTOP_FILE_RECEIVE_PORT
            && allocated != reverse_file_target_port
            && !crate::DEFAULT_TCP_PORTS.contains(&allocated)
        {
            return Ok((candidate, allocated));
        }
        reserved.push(candidate);
    }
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

#[allow(clippy::too_many_arguments)]
pub async fn start_forwarders(
    cfg: &Config,
    connection: &Connection,
    reverse_transfer: bool,
    sender: raw::Sender,
    receiver: raw::Receiver,
    raw_in: mpsc::Receiver<Vec<u8>>,
    priority_out: mpsc::Sender<Vec<u8>>,
    video_out: mpsc::Sender<Vec<u8>>,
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
            let mut tcp_listeners = Vec::with_capacity(cfg.tcp_ports.len());
            let mut tcp_port_map = HashMap::with_capacity(cfg.tcp_ports.len());
            let mut file_port = 0u16;
            for &port in &cfg.tcp_ports {
                let (listener, actual_port) = bind_source_tcp_listener(
                    listen_ip,
                    port,
                    cfg.ephemeral_file_port,
                    cfg.reverse_file_target_port,
                    cfg.allow_ephemeral_port_fallback,
                )
                .await?;
                if port == FILE_TRANSFER_PORT {
                    file_port = actual_port;
                }
                tcp_port_map.insert(port, actual_port);
                tcp_listeners.push((port, listener));
            }

            let mut udp_proxies = HashMap::with_capacity(cfg.udp_ports.len());
            let mut udp_port_map = HashMap::with_capacity(cfg.udp_ports.len());
            for &port in &cfg.udp_ports {
                let (udp, actual_port) =
                    bind_source_udp_socket(listen_ip, port, cfg.allow_ephemeral_port_fallback)?;
                udp_port_map.insert(port, actual_port);
                udp_proxies.insert(
                    port,
                    Arc::new(SourceUdpProxy {
                        socket: udp,
                        client: Mutex::new(None),
                    }),
                );
            }

            for (port, listener) in tcp_listeners {
                tokio::spawn(accept_local_tcp(
                    listener,
                    port,
                    connection.clone(),
                    limit.clone(),
                    tcp_streams.clone(),
                ));
            }
            if reverse_transfer {
                let mut allowed = HashSet::new();
                allowed.insert(FILE_TRANSFER_PORT);
                let target_override = if cfg.reverse_file_target_port != 0 {
                    cfg.reverse_file_target_port
                } else {
                    DESKTOP_FILE_RECEIVE_PORT
                };
                tokio::spawn(accept_remote_tcp(
                    connection.clone(),
                    forward_ip,
                    allowed,
                    [(FILE_TRANSFER_PORT, target_override)]
                        .into_iter()
                        .collect(),
                    limit.clone(),
                    tcp_streams.clone(),
                ));
            }

            let sender = Arc::new(sender);
            for (&port, proxy) in &udp_proxies {
                let out = if port == VIDEO_UDP_PORT {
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
            tokio::spawn(write_source_udp(udp_proxies, receiver, raw_in));

            Ok(StartedForwarders {
                file_transfer_port: file_port,
                tcp_port_map,
                udp_port_map,
                tcp_streams,
            })
        }
        Role::Host => {
            let mut file_port = 0u16;
            if reverse_transfer {
                let reverse_listener = TcpListener::bind((listen_ip, 0)).await?;
                file_port = reverse_listener.local_addr()?.port();
                tokio::spawn(accept_local_tcp(
                    reverse_listener,
                    FILE_TRANSFER_PORT,
                    connection.clone(),
                    limit.clone(),
                    tcp_streams.clone(),
                ));
            }

            let allowed: HashSet<u16> = cfg.tcp_ports.iter().copied().collect();
            tokio::spawn(accept_remote_tcp(
                connection.clone(),
                forward_ip,
                allowed,
                cfg.host_tcp_mappings().collect(),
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
            for (&port, sock) in &host_udp {
                let out = if port == VIDEO_UDP_PORT {
                    video_out.clone()
                } else {
                    priority_out.clone()
                };
                tokio::spawn(read_host_udp(
                    port,
                    sock.clone(),
                    sender.clone(),
                    out,
                ));
            }
            tokio::spawn(write_host_udp(host_udp, receiver, raw_in));

            Ok(StartedForwarders {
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

async fn accept_remote_tcp(
    connection: Connection,
    forward_ip: IpAddr,
    allowed: HashSet<u16>,
    remap: HashMap<u16, u16>,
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
        let streams = tcp_streams.clone();
        tokio::spawn(async move {
            let _admission = admission;
            let mut header = [0u8; 5];
            let observed =
                tokio::time::timeout(TCP_SETUP_TIMEOUT, recv.read_exact(&mut header)).await;
            if matches!(observed, Ok(Ok(()))) && header[..3] == [b'P', b'T', 1] {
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
            let _ = send.reset(STREAM_ERROR);
            let _ = recv.stop(STREAM_ERROR);
        });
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
    mut raw_in: mpsc::Receiver<Vec<u8>>,
) {
    while let Some(packet) = raw_in.recv().await {
        let Some((port, payload)) = receiver.decode(&packet) else {
            continue;
        };
        if let Some(proxy) = proxies.get(&port) {
            let client = proxy.client.lock().ok().and_then(|v| *v);
            if let Some(dest) = client {
                if let Err(err) = proxy.socket.send_to(&payload, dest).await {
                    let is_refused_or_reset = matches!(
                        err.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset
                    ) || matches!(err.raw_os_error(), Some(10054 | 10061));
                    if is_refused_or_reset {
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
        sender.enqueue(&raw_out, port, &packet[..len]);
    }
}

async fn write_host_udp(
    sockets: HashMap<u16, Arc<UdpSocket>>,
    mut receiver: raw::Receiver,
    mut raw_in: mpsc::Receiver<Vec<u8>>,
) {
    while let Some(packet) = raw_in.recv().await {
        let Some((port, payload)) = receiver.decode(&packet) else {
            continue;
        };
        if let Some(sock) = sockets.get(&port) {
            let _ = sock.send(&payload).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_conflict_error_classification() {
        assert!(is_port_conflict_error(&io::Error::from(
            io::ErrorKind::AddrInUse
        )));
        assert!(is_port_conflict_error(&io::Error::from(
            io::ErrorKind::PermissionDenied
        )));
        assert!(!is_port_conflict_error(&io::Error::from(
            io::ErrorKind::TimedOut
        )));
        assert!(!is_port_conflict_error(&io::Error::from(
            io::ErrorKind::ConnectionReset
        )));
        #[cfg(windows)]
        {
            assert!(is_port_conflict_error(&io::Error::from_raw_os_error(10013)));
            assert!(is_port_conflict_error(&io::Error::from_raw_os_error(10048)));
        }
        #[cfg(unix)]
        {
            assert!(is_port_conflict_error(&io::Error::from_raw_os_error(
                libc::EADDRINUSE
            )));
            assert!(is_port_conflict_error(&io::Error::from_raw_os_error(
                libc::EACCES
            )));
        }
    }

    #[test]
    fn source_tcp_and_udp_ephemeral_fallback_maps_conflicting_ports() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let listen_ip = IpAddr::V4(std::net::Ipv4Addr::LOCALHOST);

            let busy_tcp = TcpListener::bind((listen_ip, 0)).await.unwrap();
            let busy_tcp_port = busy_tcp.local_addr().unwrap().port();

            let err = bind_source_tcp_listener(listen_ip, busy_tcp_port, false, 0, false)
                .await
                .unwrap_err();
            assert!(is_port_conflict_error(&err));
            assert!(err.to_string().contains(&format!(":{busy_tcp_port}")));

            let (fallback_tcp, mapped_tcp_port) =
                bind_source_tcp_listener(listen_ip, busy_tcp_port, false, 0, true)
                    .await
                    .unwrap();
            assert_ne!(mapped_tcp_port, busy_tcp_port);
            assert_eq!(fallback_tcp.local_addr().unwrap().port(), mapped_tcp_port);
            drop(fallback_tcp);
            drop(busy_tcp);

            let busy_udp = create_source_udp_socket(listen_ip, 0).unwrap();
            let busy_udp_port = busy_udp.local_addr().unwrap().port();

            let err = bind_source_udp_socket(listen_ip, busy_udp_port, false).unwrap_err();
            assert!(is_port_conflict_error(&err));
            assert!(err.to_string().contains(&format!(":{busy_udp_port}")));

            let (fallback_udp, mapped_udp_port) =
                bind_source_udp_socket(listen_ip, busy_udp_port, true).unwrap();
            assert_ne!(mapped_udp_port, busy_udp_port);
            assert_eq!(fallback_udp.local_addr().unwrap().port(), mapped_udp_port);
            drop(fallback_udp);
            drop(busy_udp);
        });
    }
}
