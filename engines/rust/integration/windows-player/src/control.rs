use crate::media_crypto;
use rusty_enet::{Event, EventNoRef, Host, HostSettings, Packet, PeerID};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const CHANNEL_LIMIT: usize = 0x30;
const KEEP_ALIVE: Duration = Duration::from_millis(100);
const REQUEST_IDR: u16 = 0x0302;
const START_B: u16 = 0x0307;

pub(crate) struct Control {
    host: Host<UdpSocket>,
    peer: PeerID,
    key: Zeroizing<[u8; 16]>,
    sequence: u32,
    server_sequence: Option<u32>,
    modern: bool,
    last_ping: Instant,
}

impl Control {
    pub(crate) fn connect(
        address: SocketAddr,
        connect_data: u32,
        key: &[u8; 16],
        modern: bool,
        stopped: &AtomicBool,
    ) -> io::Result<Self> {
        let socket = UdpSocket::bind(wildcard(address))?;
        let settings = HostSettings { peer_limit: 1, channel_limit: CHANNEL_LIMIT, ..HostSettings::default() };
        let mut host = Host::new(socket, settings).map_err(io::Error::other)?;
        let peer = host.connect(address, CHANNEL_LIMIT, connect_data).map_err(io::Error::other)?.id();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !stopped.load(Ordering::Acquire) && Instant::now() < deadline {
            match host.service()?.map(Event::no_ref) {
                Some(EventNoRef::Connect { peer: connected, .. }) if connected == peer => {
                    let mut control = Self {
                        host, peer, key: Zeroizing::new(*key), modern, sequence: 0,
                        server_sequence: None, last_ping: Instant::now(),
                    };
                    control.request_keyframe()?;
                    control.send(START_B, &[0], 0, true)?;
                    control.host.flush();
                    return Ok(control);
                }
                Some(EventNoRef::Disconnect { .. }) => return Err(io::Error::new(io::ErrorKind::ConnectionAborted, "Control peer disconnected during startup")),
                _ => thread::sleep(Duration::from_millis(3)),
            }
        }
        if stopped.load(Ordering::Acquire) {
            Err(io::Error::new(io::ErrorKind::Interrupted, "Stream setup cancelled"))
        } else {
            Err(io::Error::new(io::ErrorKind::TimedOut, "Host control connection timed out"))
        }
    }

    pub(crate) fn request_keyframe(&mut self) -> io::Result<()> {
        self.send(REQUEST_IDR, &[0, 0], 0, true)
    }

    pub(crate) fn round_trip_time_ms(&self) -> Option<u32> {
        let peer = self.host.peer(self.peer);
        let rtt = u32::try_from(peer.round_trip_time().as_millis()).ok()?;
        let default = rusty_enet::consts::PEER_DEFAULT_ROUND_TRIP_TIME;
        (rtt != 0 && (rtt != default || !peer.round_trip_time_variance().is_zero())).then_some(rtt)
    }

    pub(crate) fn send(&mut self, kind: u16, body: &[u8], channel: u8, reliable: bool) -> io::Result<()> {
        let length = u16::try_from(body.len()).ok().filter(|&size| size <= 32_768)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Control message is too large"))?;
        let sequence = self.sequence;
        self.sequence = sequence.checked_add(1).ok_or_else(|| io::Error::other("Control sequence exhausted"))?;
        let mut record = vec![0; 24];
        record.extend_from_slice(&kind.to_le_bytes());
        record.extend_from_slice(&length.to_le_bytes());
        record.extend_from_slice(body);
        if !media_crypto::control_packet(&self.key[..], self.modern, false, true, sequence, &mut record) {
            return Err(io::Error::other("Could not encrypt control packet"));
        }
        let packet = if reliable { Packet::reliable(record) } else { Packet::unreliable_unsequenced(record) };
        self.host.peer_mut(self.peer).send(channel, &packet).map_err(io::Error::other)?;
        Ok(())
    }

    pub(crate) fn service(&mut self, mut incoming: impl FnMut(u16, &[u8])) -> io::Result<bool> {
        if self.last_ping.elapsed() >= KEEP_ALIVE {
            self.send(0x0200, &[4, 0, 0, 0, 0, 0, 0, 0], 0, true)?;
            self.last_ping = Instant::now();
        }
        for _ in 0..32 {
            match self.host.service()?.map(Event::no_ref) {
                Some(EventNoRef::Disconnect { peer, .. }) if peer == self.peer => return Ok(false),
                Some(EventNoRef::Receive { peer, packet, .. }) if peer == self.peer => {
                    if let Some((kind, body)) = self.decode(packet.data()) {
                        incoming(kind, &body);
                    }
                }
                None => break,
                _ => {}
            }
        }
        Ok(true)
    }

    fn decode(&mut self, bytes: &[u8]) -> Option<(u16, Vec<u8>)> {
        if !(28..=(32_768 + 28)).contains(&bytes.len()) {
            return None;
        }
        let mut data = bytes.to_vec();
        if !media_crypto::control_packet(&self.key[..], self.modern, true, false, 0, &mut data) {
            return None;
        }
        let count = u32::from_le_bytes(data[4..8].try_into().ok()?);
        if self.server_sequence.is_some_and(|previous| count <= previous) {
            return None;
        }
        self.server_sequence = Some(count);
        let kind = u16::from_le_bytes(data[24..26].try_into().ok()?);
        Some((kind, data.split_off(28)))
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        self.host.peer_mut(self.peer).disconnect_now(0);
        self.host.flush();
    }
}

pub(crate) fn wildcard(peer: SocketAddr) -> (IpAddr, u16) {
    let local = if peer.is_ipv4() { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V6(Ipv6Addr::UNSPECIFIED) };
    (local, 0)
}
