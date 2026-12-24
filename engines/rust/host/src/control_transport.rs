use crate::{
    listener::HostAddress,
    traffic_qos::{Flow, Traffic},
};
use rusty_enet::{PacketReceived, Socket, SocketOptions, MTU_MAX};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};
mod qos;
mod shared;
use qos::{Decision, Handshake};
pub(crate) use shared::{ControlHost, Endpoint, Incoming};

const MAX_MIGRATED_PEERS: usize = 256;
const MIGRATED_PEER_TTL: Duration = Duration::from_secs(10 * 60);

struct ControlSocket<'a> {
    socket: &'a UdpSocket,
    registered: HashMap<SocketAddr, usize>,
    clients: HashMap<SocketAddr, usize>,
    allowed_tokens: HashSet<u32>,
    migrated_peers: HashMap<SocketAddr, Instant>,
    migrated_order: VecDeque<(SocketAddr, Instant)>,
    tags: HashMap<SocketAddr, PeerQos<'a>>,
}

struct PeerQos<'a> {
    handshake: Handshake,
    flow: Option<Flow<'a>>,
}

impl<'a> ControlSocket<'a> {
    fn new(socket: &'a UdpSocket) -> Self {
        Self {
            socket,
            registered: HashMap::new(),
            clients: HashMap::new(),
            allowed_tokens: HashSet::new(),
            migrated_peers: HashMap::new(),
            migrated_order: VecDeque::new(),
            tags: HashMap::new(),
        }
    }

    fn prune_and_insert_migrated_peer(&mut self, peer: SocketAddr, now: Instant) {
        while let Some(&(oldest_peer, seen_at)) = self.migrated_order.front() {
            if now.duration_since(seen_at) >= MIGRATED_PEER_TTL
                || self.migrated_peers.len() >= MAX_MIGRATED_PEERS
            {
                self.migrated_order.pop_front();
                if self.migrated_peers.get(&oldest_peer).copied() == Some(seen_at) {
                    self.migrated_peers.remove(&oldest_peer);
                }
            } else {
                break;
            }
        }
        self.migrated_peers.insert(peer, now);
        self.migrated_order.push_back((peer, now));
        if self.migrated_order.len() > MAX_MIGRATED_PEERS * 2 {
            self.migrated_order
                .retain(|(p, t)| self.migrated_peers.get(p).copied() == Some(*t));
        }
    }

    fn is_migrated_peer(&self, peer: &SocketAddr, now: Instant) -> bool {
        self.migrated_peers
            .get(peer)
            .is_some_and(|seen| now.duration_since(*seen) < MIGRATED_PEER_TTL)
    }

    fn refresh_migrated_peer_if_stale(&mut self, peer: SocketAddr, now: Instant) {
        const REFRESH_INTERVAL: Duration = Duration::from_secs(60);
        if self
            .migrated_peers
            .get(&peer)
            .is_some_and(|seen| now.duration_since(*seen) >= REFRESH_INTERVAL)
        {
            self.prune_and_insert_migrated_peer(peer, now);
        }
    }

    fn register_token(&mut self, token: u32) {
        self.allowed_tokens.insert(token);
    }

    fn unregister_token(&mut self, token: u32) {
        self.allowed_tokens.remove(&token);
    }

    fn register_client(&mut self, client: HostAddress) {
        *self.registered.entry(client.with_port(0)).or_default() += 1;
    }

    fn unregister_client(&mut self, client: HostAddress) {
        let addr = client.with_port(0);
        if let Some(count) = self.registered.get_mut(&addr) {
            *count -= 1;
            if *count == 0 {
                self.registered.remove(&addr);
            }
        }
    }

    fn allow(&mut self, client: HostAddress) {
        *self.registered.entry(client.with_port(0)).or_default() += 1;
        *self.clients.entry(client.with_port(0)).or_default() += 1;
    }

    fn remove_client(&mut self, client: HostAddress) {
        self.unregister_client(client);
        let addr = client.with_port(0);
        if let Some(count) = self.clients.get_mut(&addr) {
            *count -= 1;
            if *count == 0 {
                self.clients.remove(&addr);
                self.tags
                    .retain(|peer, _| HostAddress::from(*peer) != client);
            }
        }
    }

    fn accept(&mut self, peer: SocketAddr) {
        if let Some(tag) = self.tags.get_mut(&peer) {
            tag.handshake.accept();
        }
    }

    fn discard(&mut self, peer: SocketAddr) {
        self.tags.remove(&peer);
        self.migrated_peers.remove(&peer);
    }

    fn retain_peers(&mut self, live: &HashSet<SocketAddr>) {
        self.tags.retain(|peer, _| live.contains(peer));
        self.migrated_peers.retain(|peer, _| live.contains(peer));
    }
}

// Extract the 32-bit ENet connect_data from an incoming ENET_PROTOCOL_COMMAND_CONNECT datagram
// so multi-exit CGNAT clients with a registered connect token are accepted while unauthenticated
// connect floods from unknown IPs are dropped before consuming ENet peer slots.
fn extract_enet_connect_data(packet: &[u8]) -> Option<u32> {
    let flags = *packet.first()?;
    let header_len = if flags & 0x80 != 0 { 4 } else { 2 };
    let cmd = packet.get(header_len..)?;
    if cmd.len() < 48 || (cmd[0] & 0x0f) != 2 {
        return None;
    }
    let bytes: [u8; 4] = cmd[44..48].try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

// The ENet Host uses no checksum or compression. VERIFY_CONNECT
// is its first command in a server handshake datagram. A timestamp adds two
// bytes to the header. Inspect only datagrams produced by the local Host.
fn verification(packet: &[u8]) -> bool {
    let Some(flags) = packet.first() else {
        return false;
    };
    let header = if flags & 0x80 != 0 { 4 } else { 2 };
    packet
        .get(header)
        .is_some_and(|command| command & 0x0f == 3)
}

pub(crate) fn is_transient_udp_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::Interrupted
    ) || matches!(
        error.raw_os_error(),
        Some(996 | 997 | 10035 | 10036 | 10037 | 10040 | 10050 | 10051 | 10052 | 10053 | 10054 | 10055 | 10061 | 10065)
    )
}

impl Socket for ControlSocket<'_> {
    type Address = SocketAddr;
    type Error = io::Error;

    fn init(&mut self, _: SocketOptions) -> io::Result<()> {
        self.socket.set_nonblocking(true)?;
        self.socket.set_broadcast(true)
    }

    fn send(&mut self, peer: SocketAddr, packet: &[u8]) -> io::Result<usize> {
        let addr = HostAddress::from(peer).with_port(0);
        let now = Instant::now();
        let migrated = self.is_migrated_peer(&peer, now);
        if !self.registered.contains_key(&addr) && !migrated {
            return Ok(packet.len());
        }
        if migrated {
            self.refresh_migrated_peer_if_stale(peer, now);
        }
        let verify = (self.clients.contains_key(&addr) || migrated) && verification(packet);
        let mut tag = verify.then(|| {
            self.tags.entry(peer).or_insert_with(|| PeerQos {
                handshake: Handshake::Starting,
                flow: None,
            })
        });
        if let Some(tag) = tag.as_deref_mut() {
            match tag.handshake.before_verification() {
                Decision::Register => {
                    tag.flow = Flow::enable(self.socket, peer, Traffic::Control, true);
                }
                Decision::Keep => {}
                Decision::Remove => {
                    tag.flow = None;
                    eprintln!("ENet control handshake retry without qWAVE");
                }
            }
        }
        match self.socket.send_to(packet, peer) {
            Ok(size) => {
                if size == packet.len() {
                    if let Some(tag) = tag {
                        tag.handshake.sent();
                    }
                }
                Ok(size)
            }
            Err(error) if is_transient_udp_error(&error) => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn receive(
        &mut self,
        buffer: &mut [u8; MTU_MAX],
    ) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
        // Return to the dispatcher regularly so session commands and timers can run
        // even when the socket has a backlog of unrelated datagrams.
        for _ in 0..32 {
            match self.socket.recv_from(buffer) {
                Ok((size, peer)) => {
                    let addr = HostAddress::from(peer).with_port(0);
                    let now = Instant::now();
                    if !self.registered.contains_key(&addr) {
                        if self.is_migrated_peer(&peer, now) {
                            self.refresh_migrated_peer_if_stale(peer, now);
                        } else if extract_enet_connect_data(&buffer[..size])
                            .is_some_and(|token| self.allowed_tokens.contains(&token))
                        {
                            self.prune_and_insert_migrated_peer(peer, now);
                        } else {
                            continue;
                        }
                    }
                    return Ok(Some((peer, PacketReceived::Complete(size))));
                }
                Err(error) if is_transient_udp_error(&error) => {
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_enet::{Event, Host, HostSettings, Packet};
    use std::{cell::Cell, rc::Rc, time::Duration};

    struct DropVerification(UdpSocket, usize);

    impl Socket for DropVerification {
        type Address = SocketAddr;
        type Error = io::Error;

        fn init(&mut self, options: SocketOptions) -> io::Result<()> {
            self.0.init(options)
        }

        fn send(&mut self, peer: SocketAddr, packet: &[u8]) -> io::Result<usize> {
            Socket::send(&mut self.0, peer, packet)
        }

        fn receive(
            &mut self,
            buffer: &mut [u8; MTU_MAX],
        ) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
            let received = self.0.receive(buffer)?;
            if let Some((_, PacketReceived::Complete(size))) = received {
                if self.1 < 3 && verification(&buffer[..size]) {
                    self.1 += 1;
                    return Ok(None);
                }
            }
            Ok(received)
        }
    }

    #[test]
    fn enet_connects_after_three_verification_replies_are_lost() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let now = Rc::new(Cell::new(Duration::ZERO));
        let settings = || {
            let now = now.clone();
            HostSettings {
                peer_limit: 2,
                time: Box::new(move || now.get()),
                ..Default::default()
            }
        };
        let mut server = Host::new(ControlSocket::new(&socket), settings()).unwrap();
        server.socket_mut().allow(address.into());
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client_addr = udp.local_addr().unwrap();
        let mut client = Host::new(DropVerification(udp, 0), settings()).unwrap();
        let unaffected_socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let unaffected_addr = unaffected_socket.local_addr().unwrap();
        let mut unaffected = Host::new(unaffected_socket, settings()).unwrap();
        unaffected.connect(address, 1, 456).unwrap();
        client.connect(address, 1, 123).unwrap();
        let mut recovered = false;
        let mut unaffected_arrived = false;
        for tick in 0..1200 {
            now.set(Duration::from_millis(tick * 10));
            while let Some(event) = client.service().unwrap() {
                if let Event::Connect { peer, .. } = event {
                    peer.send(0, &Packet::reliable(b"recovered".as_slice()))
                        .unwrap();
                }
            }
            while let Some(event) = unaffected.service().unwrap() {
                if let Event::Connect { peer, .. } = event {
                    peer.send(0, &Packet::reliable(b"unaffected".as_slice()))
                        .unwrap();
                }
            }
            while let Some(event) = server.service().unwrap() {
                match event {
                    Event::Connect { peer, data } => {
                        let peer = peer.address().unwrap();
                        assert_eq!(
                            peer,
                            if data == 123 {
                                client_addr
                            } else {
                                unaffected_addr
                            }
                        );
                        server.socket_mut().accept(peer);
                        match data {
                            123 => assert!(
                                server.socket().tags[&client_addr].handshake == Handshake::Untagged
                            ),
                            456 => assert!(
                                server.socket().tags[&unaffected_addr].handshake
                                    == Handshake::Confirmed
                            ),
                            _ => panic!("unknown connect data"),
                        }
                    }
                    Event::Receive { peer, packet, .. } => {
                        if peer.address() == Some(client_addr) {
                            assert_eq!(packet.data(), b"recovered");
                            recovered = true;
                        } else {
                            assert_eq!(peer.address(), Some(unaffected_addr));
                            assert_eq!(packet.data(), b"unaffected");
                            unaffected_arrived = true;
                        }
                    }
                    _ => {}
                }
            }
            if recovered && unaffected_arrived {
                assert_eq!(client.socket().1, 3);
                assert!(server.socket().tags[&client_addr].handshake == Handshake::Untagged);
                assert!(server.socket().tags[&unaffected_addr].handshake == Handshake::Confirmed);
                return;
            }
        }
        panic!(
            "ENet did not recover after losing {} responses",
            client.socket().1
        );
    }

    #[test]
    fn unauthenticated_connect_flood_cannot_exhaust_enet_peer_slots() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let now = Rc::new(Cell::new(Duration::ZERO));
        let settings = |limit| {
            let now = now.clone();
            HostSettings {
                peer_limit: limit,
                time: Box::new(move || now.get()),
                ..Default::default()
            }
        };
        let mut server = Host::new(ControlSocket::new(&socket), settings(1)).unwrap();
        server.socket_mut().allow("127.0.0.1:0".parse::<SocketAddr>().unwrap().into());

        // Flood from 127.0.0.2 (unregistered IP) trying to grab the single ENet peer slot.
        let mut attackers = Vec::new();
        for i in 0..4 {
            if let Ok(atk_sock) = UdpSocket::bind("127.0.0.2:0") {
                let mut atk = Host::new(atk_sock, settings(1)).unwrap();
                atk.connect(address, 1, 900 + i).unwrap();
                let _ = atk.service();
                attackers.push(atk);
            }
        }
        let _ = server.service().unwrap();

        // Authorized 127.0.0.1 client must still connect immediately on peer_limit = 1.
        let legit_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let legit_addr = legit_sock.local_addr().unwrap();
        let mut legit = Host::new(legit_sock, settings(1)).unwrap();
        legit.connect(address, 1, 777).unwrap();
        let mut connected = false;
        for tick in 1..20 {
            now.set(Duration::from_millis(tick * 10));
            let _ = legit.service().unwrap();
            while let Some(ev) = server.service().unwrap() {
                if let Event::Connect { peer, data } = ev {
                    assert_eq!((peer.address(), data), (Some(legit_addr), 777));
                    connected = true;
                }
            }
            if connected {
                return;
            }
        }
        panic!("Authorized client failed to connect under unauthenticated flood");
    }

    #[test]
    fn transient_udp_errors_cover_windows_wsa_codes_and_kinds() {
        for code in [10040, 10050, 10051, 10052, 10053, 10054, 10055, 10061, 10065] {
            assert!(is_transient_udp_error(&io::Error::from_raw_os_error(code)));
        }
        for kind in [
            io::ErrorKind::WouldBlock,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::ConnectionRefused,
            io::ErrorKind::ConnectionAborted,
            io::ErrorKind::NetworkDown,
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
            io::ErrorKind::Interrupted,
        ] {
            assert!(is_transient_udp_error(&io::Error::new(kind, "transient")));
        }
        assert!(!is_transient_udp_error(&io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fatal"
        )));
    }
}
