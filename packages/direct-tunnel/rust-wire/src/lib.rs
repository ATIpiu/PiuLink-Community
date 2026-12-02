//! Authenticated raw UDP media framing for the PiuLink direct tunnel.
//! ICE, QUIC and loopback forwarding are outside this codec.

use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    hkdf,
};
use std::{
    collections::{HashMap, HashSet},
    fmt,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub const MAGIC: u8 = 0x21;
pub const MAX_PAYLOAD: usize = 65_507;
const VERSION: u8 = 1;
const HEADER_LEN: usize = 20;
const TAG_LEN: usize = 16;
const FRAGMENT_SIZE: usize = 1100;
const MAX_FRAGMENTS: usize = 60;
const MAX_INCOMPLETE: usize = 256;
const REASSEMBLY_LIFETIME: Duration = Duration::from_secs(2);
const REPLAY_SLOTS: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    Source,
    Host,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WireError {
    Port,
    Payload,
    SequenceExhausted,
    Frame,
    Authentication,
    Replay,
    Reassembly,
}

impl fmt::Display for WireError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            Self::Port => "UDP destination port is not allowed",
            Self::Payload => "UDP payload exceeds the protocol limit",
            Self::SequenceExhausted => "UDP packet sequence is exhausted",
            Self::Frame => "invalid raw UDP frame",
            Self::Authentication => "raw UDP authentication failed",
            Self::Replay => "raw UDP sequence is duplicate or stale",
            Self::Reassembly => "raw UDP fragments could not be reassembled",
        };
        formatter.write_str(reason)
    }
}

impl std::error::Error for WireError {}

#[derive(Debug, Eq, PartialEq)]
pub enum Received {
    Pending,
    Datagram { port: u16, payload: Vec<u8> },
}

struct Direction {
    key: LessSafeKey,
    nonce_prefix: [u8; 4],
}

struct Material;

impl hkdf::KeyType for Material {
    fn len(&self) -> usize {
        36
    }
}

impl Direction {
    fn new(prk: &hkdf::Prk, label: &[u8]) -> Self {
        let mut bytes = Zeroizing::new([0; 36]);
        prk.expand(&[label], Material)
            .expect("fixed-size HKDF output")
            .fill(bytes.as_mut())
            .expect("fixed-size directional material");
        let key =
            UnboundKey::new(&aead::AES_256_GCM, &bytes[..32]).expect("fixed-size AES-256 key");
        Self {
            key: LessSafeKey::new(key),
            nonce_prefix: bytes[32..].try_into().unwrap(),
        }
    }

    fn nonce(&self, sequence: u64) -> Nonce {
        let mut bytes = [0; 12];
        bytes[..4].copy_from_slice(&self.nonce_prefix);
        bytes[4..].copy_from_slice(&sequence.to_be_bytes());
        Nonce::assume_unique_for_key(bytes)
    }
}

/// Creates opposite directions for one authenticated, negotiated transport key and lease.
/// The caller must use a fresh key/lease for every new connection and must keep these
/// encoder and decoder instances for its lifetime.
pub fn channel(
    key: &[u8; 32],
    lease_id: &str,
    role: Role,
    ports: impl IntoIterator<Item = u16>,
) -> (Sender, Receiver) {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, lease_id.as_bytes()).extract(key);
    let source = Direction::new(&prk, b"piulink-raw-v1/source-to-host");
    let host = Direction::new(&prk, b"piulink-raw-v1/host-to-source");
    let (send, receive) = match role {
        Role::Source => (source, host),
        Role::Host => (host, source),
    };
    let allowed = Arc::new(ports.into_iter().collect());
    (
        Sender {
            direction: send,
            allowed: Arc::clone(&allowed),
            sequence: AtomicU64::new(0),
            message: AtomicU32::new(0),
        },
        Receiver {
            direction: receive,
            allowed,
            replay: ReplayWindow::new(),
            incomplete: HashMap::new(),
        },
    )
}

struct Header {
    port: u16,
    sequence: u64,
    message: u32,
    index: usize,
    count: usize,
}

impl Header {
    fn parse(packet: &[u8]) -> Result<Self, WireError> {
        if !(HEADER_LEN + TAG_LEN..=HEADER_LEN + TAG_LEN + FRAGMENT_SIZE).contains(&packet.len())
            || packet[0] != MAGIC
            || packet[1] != VERSION
        {
            return Err(WireError::Frame);
        }
        let index = u16::from_be_bytes(packet[16..18].try_into().unwrap()) as usize;
        let count = u16::from_be_bytes(packet[18..20].try_into().unwrap()) as usize;
        if count == 0 || count > MAX_FRAGMENTS || index >= count {
            return Err(WireError::Frame);
        }
        Ok(Self {
            port: u16::from_be_bytes(packet[2..4].try_into().unwrap()),
            sequence: u64::from_be_bytes(packet[4..12].try_into().unwrap()),
            message: u32::from_be_bytes(packet[12..16].try_into().unwrap()),
            index,
            count,
        })
    }

    fn bytes(&self) -> [u8; HEADER_LEN] {
        let mut bytes = [0; HEADER_LEN];
        bytes[0] = MAGIC;
        bytes[1] = VERSION;
        bytes[2..4].copy_from_slice(&self.port.to_be_bytes());
        bytes[4..12].copy_from_slice(&self.sequence.to_be_bytes());
        bytes[12..16].copy_from_slice(&self.message.to_be_bytes());
        bytes[16..18].copy_from_slice(&(self.index as u16).to_be_bytes());
        bytes[18..20].copy_from_slice(&(self.count as u16).to_be_bytes());
        bytes
    }
}

pub struct Sender {
    direction: Direction,
    allowed: Arc<HashSet<u16>>,
    sequence: AtomicU64,
    message: AtomicU32,
}

impl Sender {
    /// Returns the authenticated wire packets for one loopback UDP datagram.
    /// Reserve sequence numbers atomically before encryption to prevent nonce reuse.
    pub fn seal(&self, port: u16, payload: &[u8]) -> Result<Vec<Vec<u8>>, WireError> {
        if !self.allowed.contains(&port) {
            return Err(WireError::Port);
        }
        if payload.len() > MAX_PAYLOAD {
            return Err(WireError::Payload);
        }

        let count = payload.len().div_ceil(FRAGMENT_SIZE).max(1);
        let mut previous = self.sequence.load(Relaxed);
        let first = loop {
            let last = previous
                .checked_add(count as u64)
                .ok_or(WireError::SequenceExhausted)?;
            match self
                .sequence
                .compare_exchange_weak(previous, last, Relaxed, Relaxed)
            {
                Ok(_) => break previous + 1,
                Err(current) => previous = current,
            }
        };
        let message = self.message.fetch_add(1, Relaxed).wrapping_add(1);
        let mut packets = Vec::with_capacity(count);
        for index in 0..count {
            let start = index * FRAGMENT_SIZE;
            let end = (start + FRAGMENT_SIZE).min(payload.len());
            let sequence = first + index as u64;
            let header = Header {
                port,
                sequence,
                message,
                index,
                count,
            }
            .bytes();
            let mut packet = Vec::with_capacity(HEADER_LEN + end - start + TAG_LEN);
            packet.extend_from_slice(&header);
            packet.extend_from_slice(&payload[start..end]);
            let tag = self
                .direction
                .key
                .seal_in_place_separate_tag(
                    self.direction.nonce(sequence),
                    Aad::from(header),
                    &mut packet[HEADER_LEN..],
                )
                .map_err(|_| WireError::Authentication)?;
            packet.extend_from_slice(tag.as_ref());
            packets.push(packet);
        }
        Ok(packets)
    }
}

struct ReplayWindow {
    highest: u64,
    seen: Box<[u64; REPLAY_SLOTS]>,
}

impl ReplayWindow {
    fn new() -> Self {
        Self {
            highest: 0,
            seen: Box::new([0; REPLAY_SLOTS]),
        }
    }

    fn accept(&mut self, sequence: u64) -> bool {
        if sequence == 0 || self.highest.saturating_sub(sequence) >= REPLAY_SLOTS as u64 {
            return false;
        }
        let slot = &mut self.seen[(sequence % REPLAY_SLOTS as u64) as usize];
        if *slot == sequence {
            return false;
        }
        *slot = sequence;
        self.highest = self.highest.max(sequence);
        true
    }
}

struct Fragments {
    created: Instant,
    parts: Vec<Option<Vec<u8>>>,
    received: usize,
    total: usize,
}

impl Fragments {
    fn new(created: Instant, count: usize) -> Self {
        Self {
            created,
            parts: vec![None; count],
            received: 0,
            total: 0,
        }
    }

    fn expired(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.created) > REASSEMBLY_LIFETIME
    }
}

pub struct Receiver {
    direction: Direction,
    allowed: Arc<HashSet<u16>>,
    replay: ReplayWindow,
    incomplete: HashMap<(u16, u32), Fragments>,
}

impl Receiver {
    /// Checks the allowlist and AEAD before updating replay or reassembly state.
    /// Use the same monotonic clock for all calls in a session.
    pub fn open(&mut self, packet: &[u8], now: Instant) -> Result<Received, WireError> {
        let header = Header::parse(packet)?;
        if !self.allowed.contains(&header.port) {
            return Err(WireError::Port);
        }
        let mut plaintext = packet[HEADER_LEN..].to_vec();
        let len = self
            .direction
            .key
            .open_in_place(
                self.direction.nonce(header.sequence),
                Aad::from(&packet[..HEADER_LEN]),
                &mut plaintext,
            )
            .map_err(|_| WireError::Authentication)?
            .len();
        plaintext.truncate(len);
        if !self.replay.accept(header.sequence) {
            return Err(WireError::Replay);
        }
        if header.count == 1 {
            // The original forwarding loop treats an authenticated empty payload like an
            // incomplete packet, because Go's AEAD opens it to a nil slice.
            return if plaintext.is_empty() {
                Ok(Received::Pending)
            } else {
                Ok(Received::Datagram {
                    port: header.port,
                    payload: plaintext,
                })
            };
        }
        if plaintext.is_empty() || (header.index + 1 < header.count && len != FRAGMENT_SIZE) {
            return Err(WireError::Frame);
        }
        self.add_fragment(header, plaintext, now)
    }

    fn add_fragment(
        &mut self,
        header: Header,
        plaintext: Vec<u8>,
        now: Instant,
    ) -> Result<Received, WireError> {
        let key = (header.port, header.message);
        if self.incomplete.len() >= MAX_INCOMPLETE && !self.incomplete.contains_key(&key) {
            self.incomplete
                .retain(|_, fragments| !fragments.expired(now));
            if self.incomplete.len() >= MAX_INCOMPLETE {
                return Err(WireError::Reassembly);
            }
        }
        let fragments = self
            .incomplete
            .entry(key)
            .or_insert_with(|| Fragments::new(now, header.count));
        if fragments.parts.len() != header.count || fragments.expired(now) {
            self.incomplete.remove(&key);
            return Err(WireError::Reassembly);
        }
        if fragments.parts[header.index].is_none() {
            fragments.total += plaintext.len();
            if fragments.total > MAX_PAYLOAD {
                self.incomplete.remove(&key);
                return Err(WireError::Payload);
            }
            fragments.parts[header.index] = Some(plaintext);
            fragments.received += 1;
        }
        if fragments.received != header.count {
            return Ok(Received::Pending);
        }
        let fragments = self.incomplete.remove(&key).unwrap();
        let mut payload = Vec::with_capacity(fragments.total);
        for part in fragments.parts.into_iter().flatten() {
            payload.extend_from_slice(&part);
        }
        Ok(Received::Datagram {
            port: header.port,
            payload,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 47998;

    fn peers() -> (Sender, Receiver) {
        let key = [17; 32];
        let (sender, _) = channel(&key, "fixture", Role::Source, [PORT]);
        let (_, receiver) = channel(&key, "fixture", Role::Host, [PORT]);
        (sender, receiver)
    }

    #[test]
    fn authenticated_packets_reassemble_out_of_order() {
        let (sender, mut receiver) = peers();
        let body = vec![0x8d; MAX_PAYLOAD];
        let frames = sender.seal(PORT, &body).unwrap();
        assert_eq!(frames.len(), MAX_FRAGMENTS);
        let now = Instant::now();
        for packet in frames[1..].iter().rev() {
            assert_eq!(receiver.open(packet, now), Ok(Received::Pending));
        }
        assert_eq!(
            receiver.open(&frames[0], now),
            Ok(Received::Datagram {
                port: PORT,
                payload: body
            })
        );
        assert_eq!(receiver.open(&frames[0], now), Err(WireError::Replay));
    }

    #[test]
    fn bad_authentication_does_not_consume_sequence() {
        let (sender, mut receiver) = peers();
        let frame = sender.seal(PORT, b"authenticated").unwrap().pop().unwrap();
        let mut malformed = frame.clone();
        *malformed.last_mut().unwrap() ^= 1;
        let now = Instant::now();
        assert_eq!(
            receiver.open(&malformed, now),
            Err(WireError::Authentication)
        );
        assert!(matches!(
            receiver.open(&frame, now),
            Ok(Received::Datagram { .. })
        ));
    }

    #[test]
    fn send_rejects_oversize_ports_and_nonce_rollover() {
        let (sender, _) = peers();
        assert_eq!(sender.seal(PORT + 1, b"test"), Err(WireError::Port));
        assert_eq!(
            sender.seal(PORT, &vec![0; MAX_PAYLOAD + 1]),
            Err(WireError::Payload)
        );
        sender.sequence.store(u64::MAX - 1, Relaxed);
        assert_eq!(
            sender.seal(PORT, &vec![0; FRAGMENT_SIZE + 1]),
            Err(WireError::SequenceExhausted)
        );
        let frame = sender.seal(PORT, b"last").unwrap().pop().unwrap();
        assert_eq!(Header::parse(&frame).unwrap().sequence, u64::MAX);
        assert_eq!(
            sender.seal(PORT, b"overflow"),
            Err(WireError::SequenceExhausted)
        );
    }

    #[test]
    fn expires_incomplete_datagrams_and_bounds_in_flight_allocations() {
        let (sender, mut receiver) = peers();
        let now = Instant::now();
        let body = vec![1u8; FRAGMENT_SIZE + 1];
        let first = sender.seal(PORT, &body).unwrap();
        assert_eq!(receiver.open(&first[0], now), Ok(Received::Pending));
        let after_expiry = now + REASSEMBLY_LIFETIME + Duration::from_millis(1);
        assert_eq!(
            receiver.open(&first[1], after_expiry),
            Err(WireError::Reassembly)
        );
        for _ in 0..MAX_INCOMPLETE {
            let frames = sender.seal(PORT, &body).unwrap();
            assert_eq!(
                receiver.open(&frames[0], after_expiry),
                Ok(Received::Pending)
            );
        }
        let overflow = sender.seal(PORT, &body).unwrap();
        assert_eq!(
            receiver.open(&overflow[0], after_expiry),
            Err(WireError::Reassembly)
        );
        let reclaimed = sender.seal(PORT, &body).unwrap();
        let future = after_expiry + REASSEMBLY_LIFETIME + Duration::from_millis(1);
        assert_eq!(receiver.open(&reclaimed[0], future), Ok(Received::Pending));
        assert_eq!(receiver.incomplete.len(), 1);
    }

    #[test]
    fn concurrent_senders_reserve_disjoint_packet_sequences() {
        let (sender, _) = peers();
        let sequences = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        let body = vec![0; FRAGMENT_SIZE + 1];
                        (0..32)
                            .flat_map(|_| sender.seal(PORT, &body).unwrap())
                            .map(|frame| Header::parse(&frame).unwrap().sequence)
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap())
                .collect::<HashSet<_>>()
        });
        assert_eq!(sequences.len(), 4 * 32 * 2);
    }

    #[test]
    fn replay_window_matches_go_window_edges() {
        let mut window = ReplayWindow::new();
        for sequence in [1, 3, 2, 4097, 4096, 8192, 4098] {
            assert!(window.accept(sequence));
            assert!(!window.accept(sequence));
        }
        for sequence in [0, 4096, 3] {
            assert!(!window.accept(sequence));
        }
    }
}
