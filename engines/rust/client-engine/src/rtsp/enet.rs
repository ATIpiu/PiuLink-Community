use std::{
    io,
    net::{SocketAddr, UdpSocket},
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

use rusty_enet::{Event, EventNoRef, Host, HostSettings, Packet, PeerID};
use socket2::{Domain, Protocol, Socket, Type};

use super::{response::RtspResponse, transport::check_deadline, EXCHANGE_TIMEOUT, MAX_MESSAGE};

pub(super) struct LegacyEnet {
    host: Host<UdpSocket>,
    peer: PeerID,
}

impl LegacyEnet {
    pub(super) fn connect(
        peer_addr: SocketAddr,
        network_handle: u64,
        stopped: &AtomicBool,
    ) -> io::Result<Self> {
        let deadline = Instant::now() + EXCHANGE_TIMEOUT;
        let domain = if peer_addr.is_ipv4() {
            Domain::IPV4
        } else {
            Domain::IPV6
        };
        let sock = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
        let _ = crate::bind_socket_to_network(&sock, network_handle);
        let bind_addr = if peer_addr.is_ipv4() {
            SocketAddr::from(([0, 0, 0, 0], 0))
        } else {
            SocketAddr::from(([0u16; 8], 0))
        };
        sock.bind(&bind_addr.into())?;
        let udp: UdpSocket = sock.into();
        let mut host = Host::new(
            udp,
            HostSettings {
                peer_limit: 1,
                channel_limit: 1,
                ..Default::default()
            },
        )
        .map_err(io::Error::other)?;
        host.set_maximum_packet_size(MAX_MESSAGE)
            .map_err(io::Error::other)?;
        host.set_maximum_waiting_data(MAX_MESSAGE * 2)
            .map_err(io::Error::other)?;
        let peer = host.connect(peer_addr, 1, 0).map_err(io::Error::other)?.id();
        let mut link = Self { host, peer };
        loop {
            check_deadline(stopped, deadline)?;
            let event = match link.host.service() {
                Ok(event) => event.map(Event::no_ref),
                Err(error) if is_transient_udp_error(&error) => {
                    thread::sleep(Duration::from_millis(3));
                    continue;
                }
                Err(error) => return Err(error),
            };
            match event {
                Some(EventNoRef::Connect { peer: id, .. }) if id == peer => {
                    link.host.flush();
                    return Ok(link);
                }
                Some(EventNoRef::Disconnect { peer: id, .. }) if id == peer => {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "Legacy RTSP ENet disconnected",
                    ))
                }
                _ => thread::sleep(Duration::from_millis(3)),
            }
        }
    }

    pub(super) fn exchange(
        &mut self,
        stopped: &AtomicBool,
        seq: u32,
        header: Vec<u8>,
        body: &[u8],
        expect_desc: bool,
    ) -> io::Result<RtspResponse> {
        let deadline = Instant::now() + EXCHANGE_TIMEOUT;
        self.host
            .peer_mut(self.peer)
            .send(0, &Packet::reliable(header))
            .map_err(io::Error::other)?;
        if !body.is_empty() {
            self.host
                .peer_mut(self.peer)
                .send(0, &Packet::reliable(body))
                .map_err(io::Error::other)?;
        }
        self.host.flush();
        let hdr_pkt = self.recv_pkt(stopped, deadline)?;
        let (mut resp, _) = RtspResponse::parse_header(&hdr_pkt, seq)?;
        let len = resp.body_length()?;
        if expect_desc || len.is_some_and(|l| l > 0) {
            resp.body = self.recv_pkt(stopped, deadline)?;
        }
        Ok(resp)
    }

    fn recv_pkt(&mut self, stopped: &AtomicBool, deadline: Instant) -> io::Result<Vec<u8>> {
        loop {
            check_deadline(stopped, deadline)?;
            let event = match self.host.service() {
                Ok(event) => event.map(Event::no_ref),
                Err(error) if is_transient_udp_error(&error) => {
                    thread::sleep(Duration::from_millis(3));
                    continue;
                }
                Err(error) => return Err(error),
            };
            match event {
                Some(EventNoRef::Receive {
                    peer,
                    channel_id: 0,
                    packet,
                }) if peer == self.peer => return Ok(packet.data().to_vec()),
                Some(EventNoRef::Disconnect { peer, .. }) if peer == self.peer => {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "Legacy RTSP ENet closed",
                    ))
                }
                _ => thread::sleep(Duration::from_millis(3)),
            }
        }
    }
}

impl Drop for LegacyEnet {
    fn drop(&mut self) {
        self.host.peer_mut(self.peer).disconnect_now(0);
        self.host.flush();
    }
}

pub(super) fn is_transient_udp_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::TimedOut
            | io::ErrorKind::Interrupted
    ) || matches!(
        error.raw_os_error(),
        Some(996 | 997 | 10035 | 10036 | 10037 | 10054 | 10061)
    )
}
