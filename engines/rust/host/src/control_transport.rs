use crate::traffic_qos::{Flow, Traffic};
use rusty_enet::{PacketReceived, Socket, SocketOptions, MTU_MAX};
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handshake {
    Starting,
    Probing(u8),
    Confirmed,
    Untagged,
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Register,
    Keep,
    Remove,
}

impl Handshake {
    fn before_verification(&mut self) -> Decision {
        match self {
            Self::Starting => {
                *self = Self::Probing(0);
                Decision::Register
            }
            Self::Probing(3) => {
                *self = Self::Untagged;
                Decision::Remove
            }
            _ => Decision::Keep,
        }
    }

    fn sent(&mut self) {
        if let Self::Probing(transmissions) = self {
            *transmissions += 1;
        }
    }

    fn accept(&mut self) {
        if *self != Self::Untagged {
            *self = Self::Confirmed;
        }
    }
}

pub(super) struct ControlSocket<'a> {
    socket: &'a UdpSocket,
    client: IpAddr,
    candidate: Option<SocketAddr>,
    handshake: Handshake,
    flow: Option<Flow<'a>>,
}

impl<'a> ControlSocket<'a> {
    pub(super) fn new(socket: &'a UdpSocket, client: IpAddr) -> Self {
        Self {
            socket,
            client,
            candidate: None,
            handshake: Handshake::Starting,
            flow: None,
        }
    }

    pub(super) fn accept(&mut self, peer: SocketAddr) {
        if self.candidate != Some(peer) {
            self.flow = None;
        }
        self.handshake.accept();
    }
}

// The dedicated ENet Host uses no checksum or compression. VERIFY_CONNECT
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

impl Socket for ControlSocket<'_> {
    type Address = SocketAddr;
    type Error = io::Error;

    fn init(&mut self, _: SocketOptions) -> io::Result<()> {
        self.socket.set_nonblocking(true)?;
        self.socket.set_broadcast(true)
    }

    fn send(&mut self, peer: SocketAddr, packet: &[u8]) -> io::Result<usize> {
        let verify = peer.ip() == self.client
            && self.candidate.is_none_or(|address| address == peer)
            && verification(packet);
        if verify {
            match self.handshake.before_verification() {
                Decision::Register => {
                    self.candidate = Some(peer);
                    self.flow = Flow::enable(self.socket, peer, Traffic::Control, true);
                }
                Decision::Keep => {}
                Decision::Remove => {
                    self.flow = None;
                    eprintln!("ENet control handshake retry without qWAVE");
                }
            }
        }
        match self.socket.send_to(packet, peer) {
            Ok(size) => {
                if verify && size == packet.len() {
                    self.handshake.sent();
                }
                Ok(size)
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn receive(
        &mut self,
        buffer: &mut [u8; MTU_MAX],
    ) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
        match self.socket.recv_from(buffer) {
            Ok((size, peer)) => Ok(Some((peer, PacketReceived::Complete(size)))),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        }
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
                peer_limit: 1,
                time: Box::new(move || now.get()),
                ..Default::default()
            }
        };
        let mut server = Host::new(ControlSocket::new(&socket, address.ip()), settings()).unwrap();
        let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut client = Host::new(DropVerification(udp, 0), settings()).unwrap();
        client.connect(address, 1, 123).unwrap();
        for tick in 0..1200 {
            now.set(Duration::from_millis(tick * 10));
            while let Some(event) = client.service().unwrap() {
                if let Event::Connect { peer, .. } = event {
                    peer.send(0, &Packet::reliable(b"recovered".as_slice()))
                        .unwrap();
                }
            }
            while let Some(event) = server.service().unwrap() {
                match event {
                    Event::Connect { peer, data } => {
                        assert_eq!(data, 123);
                        let peer = peer.address().unwrap();
                        assert!(server.socket().handshake == Handshake::Untagged);
                        server.socket_mut().accept(peer);
                    }
                    Event::Receive { packet, .. } => {
                        assert_eq!(client.socket().1, 3);
                        assert_eq!(packet.data(), b"recovered");
                        assert!(server.socket().handshake == Handshake::Untagged);
                        return;
                    }
                    _ => {}
                }
            }
        }
        panic!(
            "ENet did not recover after losing {} responses",
            client.socket().1
        );
    }
}
