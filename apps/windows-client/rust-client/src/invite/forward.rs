use super::raw;
use quinn::{Connection, RecvStream, SendStream, VarInt};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::HashMap,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream, UdpSocket},
    sync::{mpsc, Semaphore},
};

const TCP_PORTS: [u16; 5] = [47984, 47989, 48010, 48011, FILE_PORT];
const FILE_PORT: u16 = 48012;
const RECEIVE_FILE_PORT: u16 = 48013;
const STREAM_ERROR: VarInt = VarInt::from_u32(0x5049);
const MAX_ACTIVE_STREAMS: usize = 64;

pub(super) struct Forwarders {
    tcp: Vec<(u16, TcpListener)>,
    udp: HashMap<u16, Arc<UdpProxy>>,
    pub file_port: u16,
}

struct UdpProxy {
    socket: UdpSocket,
    client: Mutex<Option<SocketAddr>>,
}

impl Forwarders {
    pub(super) async fn bind(address: Ipv4Addr) -> io::Result<Self> {
        let mut tcp = Vec::new();
        let mut udp = HashMap::new();
        let mut file_port = 0;
        for port in TCP_PORTS {
            let listener = if port != FILE_PORT {
                TcpListener::bind((address, port)).await?
            } else {
                let mut reserved = Vec::new();
                loop {
                    let listener = TcpListener::bind((address, 0)).await?;
                    let actual = listener.local_addr()?.port();
                    if !matches!(actual, FILE_PORT | RECEIVE_FILE_PORT) {
                        file_port = actual;
                        break listener;
                    }
                    reserved.push(listener);
                }
            };
            tcp.push((port, listener));
        }
        for port in raw::PORTS {
            let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
            let _ = socket.set_recv_buffer_size(4 << 20);
            let _ = socket.set_send_buffer_size(4 << 20);
            socket.set_nonblocking(true)?;
            socket.bind(&SocketAddr::from((address, port)).into())?;
            let socket = UdpSocket::from_std(socket.into())?;
            udp.insert(
                port,
                Arc::new(UdpProxy {
                    socket,
                    client: Mutex::new(None),
                }),
            );
        }
        Ok(Self {
            tcp,
            udp,
            file_port,
        })
    }

    pub(super) fn start(
        self,
        connection: &Connection,
        reverse_transfer: bool,
        sender: raw::Sender,
        receiver: raw::Receiver,
        mut raw_in: mpsc::Receiver<Vec<u8>>,
        raw_out: mpsc::Sender<Vec<u8>>,
    ) {
        let limit = Arc::new(Semaphore::new(MAX_ACTIVE_STREAMS));
        for (port, listener) in self.tcp {
            tokio::spawn(accept_local(
                listener,
                port,
                connection.clone(),
                limit.clone(),
            ));
        }
        if reverse_transfer {
            tokio::spawn(accept_reverse(connection.clone(), limit));
        }
        let sender = Arc::new(sender);
        for (port, proxy) in &self.udp {
            tokio::spawn(send_udp(
                *port,
                proxy.clone(),
                sender.clone(),
                raw_out.clone(),
            ));
        }
        tokio::spawn(async move {
            let mut receiver = receiver;
            while let Some(packet) = raw_in.recv().await {
                let Some((port, payload)) = receiver.decode(&packet) else {
                    continue;
                };
                if let Some(proxy) = self.udp.get(&port) {
                    let client = proxy.client.lock().ok().and_then(|value| *value);
                    if let Some(client) = client {
                        let _ = proxy.socket.send_to(&payload, client).await;
                    }
                }
            }
        });
    }
}

async fn accept_local(
    listener: TcpListener,
    port: u16,
    connection: Connection,
    limit: Arc<Semaphore>,
) {
    while let Ok((tcp, client)) = listener.accept().await {
        if !client.ip().is_loopback() {
            continue;
        }
        let Ok(admission) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let conn = connection.clone();
        tokio::spawn(async move {
            let _admission = admission;
            if let Ok((mut send, mut recv)) = conn.open_bi().await {
                let [high, low] = port.to_be_bytes();
                if send.write_all(&[b'P', b'T', 1, high, low]).await.is_ok() {
                    let _ = proxy(tcp, send, recv).await;
                    return;
                }
                let _ = send.reset(STREAM_ERROR);
                let _ = recv.stop(STREAM_ERROR);
            }
        });
    }
}

async fn accept_reverse(connection: Connection, limit: Arc<Semaphore>) {
    while let Ok((mut send, mut recv)) = connection.accept_bi().await {
        let Ok(admission) = limit.clone().try_acquire_owned() else {
            let _ = send.reset(STREAM_ERROR);
            let _ = recv.stop(STREAM_ERROR);
            continue;
        };
        tokio::spawn(async move {
            let _admission = admission;
            let mut header = [0; 5];
            let observed =
                tokio::time::timeout(Duration::from_secs(5), recv.read_exact(&mut header)).await;
            if matches!(observed, Ok(Ok(())))
                && header[..3] == [b'P', b'T', 1]
                && u16::from_be_bytes([header[3], header[4]]) == FILE_PORT
            {
                if let Ok(tcp) = TcpStream::connect((Ipv4Addr::LOCALHOST, RECEIVE_FILE_PORT)).await
                {
                    let _ = proxy(tcp, send, recv).await;
                    return;
                }
            }
            let _ = send.reset(STREAM_ERROR);
            let _ = recv.stop(STREAM_ERROR);
        });
    }
}

async fn proxy(tcp: TcpStream, mut send: SendStream, mut recv: RecvStream) -> io::Result<()> {
    let (mut local_read, mut local_write) = tcp.into_split();
    tokio::try_join!(
        async {
            tokio::io::copy(&mut local_read, &mut send).await?;
            send.shutdown().await
        },
        async {
            tokio::io::copy(&mut recv, &mut local_write).await?;
            local_write.shutdown().await
        }
    )?;
    Ok(())
}

async fn send_udp(
    port: u16,
    proxy: Arc<UdpProxy>,
    sender: Arc<raw::Sender>,
    raw_out: mpsc::Sender<Vec<u8>>,
) {
    let mut packet = vec![0; u16::MAX as usize];
    while let Ok((length, origin)) = proxy.socket.recv_from(&mut packet).await {
        if !origin.ip().is_loopback() {
            continue;
        }
        if let Ok(mut client) = proxy.client.lock() {
            *client = Some(origin);
        }
        if let Some(wire) = sender.encode(port, &packet[..length]) {
            for fragment in wire {
                if raw_out.try_send(fragment).is_err() {
                    // Real-time media is time-sensitive. Drop a burst above the queue limit.
                    break;
                }
            }
        }
    }
}
