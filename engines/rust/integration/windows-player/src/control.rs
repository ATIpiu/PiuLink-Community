use crate::{
    input::{KEYBOARD, UTF8_TEXT},
    media_crypto,
};
use rusty_enet::{Event, EventNoRef, Host, HostSettings, Packet, PeerID};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

mod legacy;

#[cfg(test)]
mod tests;

const CHANNEL_LIMIT: usize = 0x30;
const KEEP_ALIVE: Duration = Duration::from_millis(100);
const CONTROL_TIMEOUT_LIMIT: u32 = 32;
const CONTROL_TIMEOUT_MIN_MS: u32 = 15_000;
const CONTROL_TIMEOUT_MAX_MS: u32 = 30_000;
const REQUEST_IDR: u16 = 0x0302;
const START_A: u16 = 0x0305;
const START_B: u16 = 0x0307;
const INPUT_DATA: u16 = 0x0206;
const TERMINATION: u16 = 0x0109;

pub(crate) struct NegotiatedControl(Mode);

enum Mode {
    V2 { sunshine: bool },
    V1(legacy::Profile),
}

impl NegotiatedControl {
    /// The version and peer come from authenticated GameStream launch, and the
    /// encryption bits come from the RTSP offer that the peer accepted.
    pub(crate) fn select(version: [i32; 4], encryption: u32) -> io::Result<Self> {
        let [major, minor, patch, build] = version;
        let release = (major, minor, patch);
        let encrypted = encryption & 1 != 0;
        if release >= (7, 1, 431) && encrypted {
            return Ok(Self(Mode::V2 {
                sunshine: build < 0,
            }));
        }
        if release < (7, 1, 431)
            && (5..=7).contains(&major)
            && minor >= 0
            && patch >= 0
            && build >= 0
            && !encrypted
        {
            return Ok(Self(Mode::V1(legacy::Profile::new(release))));
        }
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "The host did not negotiate a compatible control protocol",
        ))
    }
}

enum Protocol {
    V2 {
        sunshine: bool,
        sequence: u32,
        server_sequence: Option<u32>,
    },
    V1(legacy::Legacy),
}

pub(crate) struct Control {
    host: Host<UdpSocket>,
    peer: PeerID,
    key: Zeroizing<[u8; 16]>,
    protocol: Protocol,
    last_ping: Instant,
    enable_legacy_haptics: bool,
    video_decoded: bool,
    keys_in_flight: Arc<AtomicUsize>,
    text_in_flight: Arc<AtomicUsize>,
}

struct TrackedRecord {
    bytes: Vec<u8>,
    counter: Arc<AtomicUsize>,
}

impl AsRef<[u8]> for TrackedRecord {
    fn as_ref(&self) -> &[u8] {
        &self.bytes
    }
}

impl Drop for TrackedRecord {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Control {
    pub(crate) fn connect(
        address: SocketAddr,
        connect_data: u32,
        key: &[u8; 16],
        key_id: u32,
        negotiated: NegotiatedControl,
        stopped: &AtomicBool,
    ) -> io::Result<Self> {
        let address = canonical_socket_addr(address);
        let socket = UdpSocket::bind(wildcard(address))?;
        let settings = HostSettings {
            peer_limit: 1,
            channel_limit: CHANNEL_LIMIT,
            ..HostSettings::default()
        };
        let mut host = Host::new(socket, settings).map_err(io::Error::other)?;
        let peer = host
            .connect(address, CHANNEL_LIMIT, connect_data)
            .map_err(io::Error::other)?
            .id();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !stopped.load(Ordering::Acquire) && Instant::now() < deadline {
            let event = match host.service() {
                Ok(event) => event.map(Event::no_ref),
                Err(error) if is_transient_udp_error(&error) => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => return Err(error),
            };
            match event {
                Some(EventNoRef::Connect {
                    peer: connected, ..
                }) if connected == peer => {
                    let (protocol, enable_legacy_haptics) = match negotiated.0 {
                        Mode::V2 { sunshine } => {
                            host.peer_mut(peer).set_timeout(
                                CONTROL_TIMEOUT_LIMIT,
                                CONTROL_TIMEOUT_MIN_MS,
                                CONTROL_TIMEOUT_MAX_MS,
                            );
                            (
                                Protocol::V2 {
                                    sunshine,
                                    sequence: 0,
                                    server_sequence: None,
                                },
                                false,
                            )
                        }
                        Mode::V1(profile) => {
                            host.flush();
                            host.peer_mut(peer).set_timeout(
                                CONTROL_TIMEOUT_LIMIT,
                                CONTROL_TIMEOUT_MIN_MS,
                                CONTROL_TIMEOUT_MAX_MS,
                            );
                            (
                                Protocol::V1(legacy::Legacy::new(profile, key_id)),
                                profile.supports_haptics(),
                            )
                        }
                    };
                    let mut control = Self {
                        host,
                        peer,
                        key: Zeroizing::new(*key),
                        protocol,
                        last_ping: Instant::now(),
                        enable_legacy_haptics,
                        video_decoded: false,
                        keys_in_flight: Arc::default(),
                        text_in_flight: Arc::default(),
                    };
                    control.start()?;
                    control.host.flush();
                    return Ok(control);
                }
                Some(EventNoRef::Disconnect { .. }) => {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "Control peer disconnected during startup",
                    ))
                }
                _ => thread::sleep(Duration::from_millis(3)),
            }
        }
        if stopped.load(Ordering::Acquire) {
            Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Stream setup cancelled",
            ))
        } else {
            Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Host control connection timed out",
            ))
        }
    }

    fn start(&mut self) -> io::Result<()> {
        if matches!(self.protocol, Protocol::V1(_)) {
            self.queue_legacy(legacy::record(START_A, &[0, 0]), true)?;
            self.queue_legacy(legacy::record(START_B, &[0]), true)
        } else {
            self.request_keyframe()?;
            self.send_encrypted(START_B, &[0], 0)
        }
    }

    pub(crate) fn enable_haptics(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.enable_legacy_haptics) {
            self.send_input(&[0, 0, 0, 6, 13, 0, 0, 0, 1, 0], 0)?;
        }
        Ok(())
    }

    pub(crate) fn observe_video(&mut self, latest_seen: Option<u32>, complete: Option<u32>) {
        if let Protocol::V1(legacy) = &mut self.protocol {
            legacy.tracks_frame(latest_seen, complete);
        }
    }

    pub(crate) fn mark_video_decoded(&mut self) {
        self.video_decoded = true;
    }

    pub(crate) fn flush(&mut self) {
        self.host.flush();
    }

    pub(crate) fn request_keyframe(&mut self) -> io::Result<()> {
        if let Protocol::V1(legacy) = &self.protocol {
            return self.queue_legacy(legacy.recovery_record(), true);
        }
        self.send_encrypted(REQUEST_IDR, &[0, 0], 0)
    }

    pub(crate) fn round_trip_time_ms(&self) -> Option<u32> {
        let peer = self.host.peer(self.peer);
        let rtt = u32::try_from(peer.round_trip_time().as_millis()).ok()?;
        let default = rusty_enet::consts::PEER_DEFAULT_ROUND_TRIP_TIME;
        (rtt != 0 && (rtt != default || !peer.round_trip_time_variance().is_zero())).then_some(rtt)
    }

    pub(crate) fn scroll_clicks(&mut self, amount: i16) -> Option<i32> {
        match &mut self.protocol {
            Protocol::V1(legacy) => legacy.scroll_clicks(amount),
            Protocol::V2 { .. } => None,
        }
    }

    pub(crate) fn keys_in_flight(&self) -> usize {
        self.keys_in_flight.load(Ordering::Relaxed)
    }

    pub(crate) fn text_in_flight(&self) -> usize {
        self.text_in_flight.load(Ordering::Relaxed)
    }

    pub(crate) fn send_input(&mut self, body: &[u8], channel: u8) -> io::Result<()> {
        self.send_input_with_reliability(body, channel, true)
    }

    pub(crate) fn send_input_unreliable(&mut self, body: &[u8], channel: u8) -> io::Result<()> {
        self.send_input_with_reliability(body, channel, false)
    }

    fn send_input_with_reliability(
        &mut self,
        body: &[u8],
        channel: u8,
        reliable: bool,
    ) -> io::Result<()> {
        if let Protocol::V1(legacy) = &mut self.protocol {
            let record = legacy.input(&self.key, body)?;
            if reliable {
                self.queue_reliable(record, 0, channel)
            } else {
                self.queue_unreliable(record, 0)
            }
        } else {
            self.send_encrypted_with_reliability(INPUT_DATA, body, channel, reliable)
        }
    }

    fn queue_unreliable(&mut self, bytes: Vec<u8>, wire_channel: u8) -> io::Result<()> {
        let packet = Packet::unreliable(bytes);
        self.host
            .peer_mut(self.peer)
            .send(wire_channel, &packet)
            .map_err(|err| io::Error::new(io::ErrorKind::ConnectionAborted, err))
    }

    fn queue_reliable(
        &mut self,
        bytes: Vec<u8>,
        wire_channel: u8,
        input_channel: u8,
    ) -> io::Result<()> {
        let counter = match input_channel {
            KEYBOARD => Some(&self.keys_in_flight),
            UTF8_TEXT => Some(&self.text_in_flight),
            _ => None,
        };
        let packet = if let Some(counter) = counter {
            counter.fetch_add(1, Ordering::Relaxed);
            // ENet keeps the packet until the reliable command is acknowledged or the peer closes.
            Packet::reliable(Box::new(TrackedRecord {
                bytes,
                counter: Arc::clone(counter),
            }))
        } else {
            Packet::reliable(bytes)
        };
        self.host
            .peer_mut(self.peer)
            .send(wire_channel, &packet)
            .map_err(|err| io::Error::new(io::ErrorKind::ConnectionAborted, err))
    }

    pub(crate) fn send_extension(&mut self, body: &[u8]) -> io::Result<()> {
        if matches!(self.protocol, Protocol::V2 { .. }) {
            self.send_encrypted(0x55a0, body, 0)?;
        }
        Ok(())
    }

    fn queue_legacy(&mut self, record: Vec<u8>, reliable: bool) -> io::Result<()> {
        let packet = if reliable {
            Packet::reliable(record)
        } else {
            Packet::unreliable(record)
        };
        self.host
            .peer_mut(self.peer)
            .send(0, &packet)
            .map_err(|err| io::Error::new(io::ErrorKind::ConnectionAborted, err))
    }

    fn send_encrypted(&mut self, kind: u16, body: &[u8], channel: u8) -> io::Result<()> {
        self.send_encrypted_with_reliability(kind, body, channel, true)
    }

    fn send_encrypted_with_reliability(
        &mut self,
        kind: u16,
        body: &[u8],
        channel: u8,
        reliable: bool,
    ) -> io::Result<()> {
        let Protocol::V2 {
            sunshine, sequence, ..
        } = &mut self.protocol
        else {
            return Err(io::Error::other(
                "Encrypted control is unavailable in this session",
            ));
        };
        let length = u16::try_from(body.len())
            .ok()
            .filter(|&size| size <= 32_768)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "Control message is too large")
            })?;
        let count = *sequence;
        *sequence = count
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Control sequence exhausted"))?;
        let mut record = vec![0; 24];
        record.extend_from_slice(&kind.to_le_bytes());
        record.extend_from_slice(&length.to_le_bytes());
        record.extend_from_slice(body);
        if !media_crypto::control_packet(&self.key[..], *sunshine, false, true, count, &mut record)
        {
            return Err(io::Error::other("Could not encrypt control packet"));
        }
        let wire_channel = if channel == UTF8_TEXT && !*sunshine {
            0
        } else {
            channel
        };
        if reliable {
            self.queue_reliable(record, wire_channel, channel)
        } else {
            self.queue_unreliable(record, wire_channel)
        }
    }

    pub(crate) fn service(&mut self, mut incoming: impl FnMut(u16, &[u8])) -> io::Result<bool> {
        let period = match &self.protocol {
            Protocol::V1(legacy) => legacy.report_period(),
            Protocol::V2 { .. } => KEEP_ALIVE,
        };
        if self.last_ping.elapsed() >= period {
            if let Protocol::V1(legacy) = &self.protocol {
                let (report, reliable) = legacy.report();
                self.queue_legacy(report, reliable)?;
            } else {
                self.send_encrypted(0x0200, &[4, 0, 0, 0, 0, 0, 0, 0], 0)?;
            }
            self.last_ping = Instant::now();
        }
        for _ in 0..32 {
            let event = match self.host.service() {
                Ok(event) => event.map(Event::no_ref),
                Err(error) if is_transient_udp_error(&error) => break,
                Err(error) if error.raw_os_error() == Some(10022) => {
                    // Winsock WSAEINVAL (10022) on an established UDP socket indicates the local
                    // interface/route binding was invalidated (e.g., VPN/Wi-Fi adapter reset).
                    // Surface as ConnectionAborted so the player triggers auto-reconnect (exit 10)
                    // rather than exiting fatally with exit code 1.
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        format!("Control UDP socket invalidated during network transition ({error})"),
                    ));
                }
                Err(error) => return Err(error),
            };
            match event {
                Some(EventNoRef::Disconnect { peer, .. }) if peer == self.peer => {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "The control connection was lost before the host ended the session",
                    ));
                }
                Some(EventNoRef::Receive {
                    peer,
                    channel_id,
                    packet,
                }) if peer == self.peer => {
                    if let Protocol::V1(legacy) = &self.protocol {
                        if channel_id != 0 {
                            continue;
                        }
                        match legacy.feedback(packet.data()) {
                            Some(legacy::Feedback::Rumble(body)) => incoming(0x010b, body),
                            Some(legacy::Feedback::Terminated { graceful: true, .. }) => {
                                return Ok(false)
                            }
                            Some(legacy::Feedback::Terminated { code, .. }) => {
                                return Err(io::Error::new(
                                    io::ErrorKind::ConnectionAborted,
                                    format!("Legacy control session ended ({code:#x})"),
                                ))
                            }
                            None => {}
                        }
                    } else if let Some((kind, body)) = self.decode_encrypted(packet.data()) {
                        if kind == TERMINATION {
                            if let Some(result) = self.termination(&body) {
                                return result;
                            }
                            continue;
                        }
                        incoming(kind, &body);
                    }
                }
                None => break,
                _ => {}
            }
        }
        Ok(true)
    }

    fn termination(&self, body: &[u8]) -> Option<io::Result<bool>> {
        let (code, graceful) = match body {
            [a, b, c, d, ..] => {
                let code = u32::from_be_bytes([*a, *b, *c, *d]);
                (code, code == 0x80030023)
            }
            [a, b] => {
                let code = u32::from(u16::from_le_bytes([*a, *b]));
                (code, code == 0x0100)
            }
            _ => return None,
        };
        if graceful && self.video_decoded {
            return Some(Ok(false));
        }
        let kind = match code {
            0x800e9403 | 0x800e9302 => io::ErrorKind::Unsupported,
            _ => io::ErrorKind::ConnectionAborted,
        };
        Some(Err(io::Error::new(
            kind,
            format!("Host ended the control session ({code:#x})"),
        )))
    }

    fn decode_encrypted(&mut self, bytes: &[u8]) -> Option<(u16, Vec<u8>)> {
        let Protocol::V2 {
            sunshine,
            server_sequence,
            ..
        } = &mut self.protocol
        else {
            return None;
        };
        if !(28..=(32_768 + 28)).contains(&bytes.len()) {
            return None;
        }
        let mut data = bytes.to_vec();
        if !media_crypto::control_packet(&self.key[..], *sunshine, true, false, 0, &mut data) {
            return None;
        }
        let count = u32::from_le_bytes(data[4..8].try_into().ok()?);
        if server_sequence.is_some_and(|previous| count <= previous) {
            return None;
        }
        *server_sequence = Some(count);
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

pub(crate) fn is_transient_udp_error(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::TimedOut
            | io::ErrorKind::Interrupted
    ) || matches!(
        error.raw_os_error(),
        Some(
            996 | 997
                | 10035
                | 10036
                | 10037
                | 10050
                | 10051
                | 10052
                | 10053
                | 10054
                | 10055
                | 10061
                | 10065
        )
    )
}

/// Normalizes IPv4-mapped IPv6 addresses (`[::ffff:a.b.c.d]:port`) to `SocketAddr::V4`
/// while preserving `scope_id` and `flowinfo` on native IPv6 addresses.
/// Prevents Windows `IPV6_V6ONLY=1` dual-stack family mismatches (`WSAEINVAL` / `os error 10022`).
pub fn canonical_socket_addr(peer: SocketAddr) -> SocketAddr {
    match peer {
        SocketAddr::V4(_) => peer,
        SocketAddr::V6(v6) => match v6.ip().to_canonical() {
            IpAddr::V4(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            IpAddr::V6(_) => SocketAddr::V6(v6),
        },
    }
}

pub(crate) fn wildcard(peer: SocketAddr) -> (IpAddr, u16) {
    let peer = canonical_socket_addr(peer);
    let local = if peer.is_ipv4() {
        IpAddr::V4(Ipv4Addr::UNSPECIFIED)
    } else {
        IpAddr::V6(Ipv6Addr::UNSPECIFIED)
    };
    (local, 0)
}

#[cfg(test)]
mod udp_error_tests {
    use super::*;

    #[test]
    fn transient_udp_errors_cover_windows_icmp_connreset_and_refused() {
        for code in [
            996, 997, 10035, 10036, 10037, 10050, 10051, 10052, 10053, 10054, 10055, 10061, 10065,
        ] {
            assert!(is_transient_udp_error(&io::Error::from_raw_os_error(code)));
        }
        assert!(is_transient_udp_error(&io::Error::new(
            io::ErrorKind::NetworkDown,
            "network down"
        )));
        assert!(is_transient_udp_error(&io::Error::new(
            io::ErrorKind::NetworkUnreachable,
            "network unreachable"
        )));
        assert!(is_transient_udp_error(&io::Error::new(
            io::ErrorKind::HostUnreachable,
            "host unreachable"
        )));
        assert!(is_transient_udp_error(&io::Error::new(
            io::ErrorKind::ConnectionReset,
            "reset"
        )));
        assert!(is_transient_udp_error(&io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "refused"
        )));
        assert!(is_transient_udp_error(&io::Error::new(
            io::ErrorKind::WouldBlock,
            "would block"
        )));
        assert!(!is_transient_udp_error(&io::Error::new(
            io::ErrorKind::PermissionDenied,
            "denied"
        )));
    }

    #[test]
    fn canonical_socket_addr_unmaps_ipv4_mapped_ipv6_and_preserves_scoped_ipv6() {
        let mapped: SocketAddr = "[::ffff:192.168.1.46]:49010".parse().unwrap();
        let canonical = canonical_socket_addr(mapped);
        assert_eq!(canonical, "192.168.1.46:49010".parse::<SocketAddr>().unwrap());
        assert_eq!(wildcard(mapped), (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));

        let scoped: SocketAddr = "[fe80::1234%14]:49010".parse().unwrap();
        let kept = canonical_socket_addr(scoped);
        match kept {
            SocketAddr::V6(v6) => assert_eq!(v6.scope_id(), 14),
            SocketAddr::V4(_) => panic!("expected native IPv6 to stay V6"),
        }
        assert_eq!(wildcard(scoped), (IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0));
    }
}
