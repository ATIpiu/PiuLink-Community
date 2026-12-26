use crate::{Role, Stats};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use hkdf::Hkdf;
use sha2::Sha256;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub const MAGIC: u8 = 0x21;
pub const SRTP_V2_BYTE0: u8 = 0x80;
pub const SRTP_PT_VIDEO: u8 = 0x60;
pub const SRTP_HEADER_LEN: usize = 12;
pub const SRTP_INNER_META_LEN: usize = 8;
pub const SRTP_MIN_WIRE_LEN: usize = SRTP_HEADER_LEN + SRTP_INNER_META_LEN + 16;
pub const DEFAULT_PORTS: [u16; 4] = [48998, 48999, 49000, 49010];
pub const HEADER_LEN: usize = 20;
pub const MIN_WIRE_LEN: usize = HEADER_LEN + 16;
const MAX_PART: usize = 1100;
const MAX_PARTS: usize = 60;
const MAX_DATAGRAM: usize = 65_507;
const MAX_PENDING: usize = 256;
const TTL: Duration = Duration::from_secs(2);

pub fn is_raw_wire(payload: &[u8]) -> bool {
    (payload.len() >= MIN_WIRE_LEN && payload[0] == MAGIC && payload[1] == 1)
        || (payload.len() >= SRTP_MIN_WIRE_LEN
            && payload[0] == SRTP_V2_BYTE0
            && payload[1] == SRTP_PT_VIDEO)
}

#[derive(Default)]
pub struct Counters {
    pub packets_sent: AtomicU64,
    pub packets_recv: AtomicU64,
    pub bytes_sent: AtomicU64,
    pub bytes_recv: AtomicU64,
    pub dropped: AtomicU64,
    pub wire_packets_recv: AtomicU64,
    pub highest_seq_recv: AtomicU64,
}

impl Counters {
    pub fn snapshot(&self, tcp_streams: u64) -> Stats {
        Stats {
            tcp_streams,
            udp_packets_sent: self.packets_sent.load(Ordering::Relaxed),
            udp_packets_recv: self.packets_recv.load(Ordering::Relaxed),
            udp_bytes_sent: self.bytes_sent.load(Ordering::Relaxed),
            udp_bytes_recv: self.bytes_recv.load(Ordering::Relaxed),
            dropped_datagrams: self.dropped.load(Ordering::Relaxed),
        }
    }
}

pub struct Sender {
    cipher: Aes256Gcm,
    nonce: [u8; 4],
    allowed: HashSet<u16>,
    sequence: AtomicU64,
    message_id: AtomicU32,
    counters: Arc<Counters>,
    webrtc_wire: Arc<AtomicBool>,
}

pub struct Receiver {
    cipher: Aes256Gcm,
    nonce: [u8; 4],
    allowed: HashSet<u16>,
    reassembly: HashMap<(u16, u32), Pending>,
    replay: Replay,
    counters: Arc<Counters>,
}

pub fn pair(
    secret: &[u8; 32],
    lease: &str,
    role: Role,
    ports: &[u16],
    counters: Arc<Counters>,
) -> (Sender, Receiver) {
    pair_with_wire(
        secret,
        lease,
        role,
        ports,
        counters,
        Arc::new(AtomicBool::new(false)),
    )
}

pub fn pair_with_wire(
    secret: &[u8; 32],
    lease: &str,
    role: Role,
    ports: &[u16],
    counters: Arc<Counters>,
    webrtc_wire: Arc<AtomicBool>,
) -> (Sender, Receiver) {
    let key = Hkdf::<Sha256>::new(Some(lease.as_bytes()), secret);
    let s2h = direction(&key, b"piulink-raw-v1/source-to-host");
    let h2s = direction(&key, b"piulink-raw-v1/host-to-source");
    let ((send_cipher, send_nonce), (recv_cipher, recv_nonce)) = match role {
        Role::Source => (s2h, h2s),
        Role::Host => (h2s, s2h),
    };
    let allowed: HashSet<u16> = ports.iter().copied().collect();
    (
        Sender {
            cipher: send_cipher,
            nonce: send_nonce,
            allowed: allowed.clone(),
            sequence: 0.into(),
            message_id: 0.into(),
            counters: counters.clone(),
            webrtc_wire,
        },
        Receiver {
            cipher: recv_cipher,
            nonce: recv_nonce,
            allowed,
            reassembly: HashMap::new(),
            replay: Replay::new(),
            counters,
        },
    )
}

fn direction(key: &Hkdf<Sha256>, tag: &[u8]) -> (Aes256Gcm, [u8; 4]) {
    let mut bytes = Zeroizing::new([0u8; 36]);
    key.expand(tag, bytes.as_mut())
        .expect("36 bytes is a valid HKDF output");
    (
        Aes256Gcm::new_from_slice(&bytes[..32]).expect("32 byte AES key"),
        bytes[32..].try_into().unwrap(),
    )
}

impl Sender {
    pub fn counters(&self) -> Arc<Counters> {
        self.counters.clone()
    }

    pub fn enqueue(&self, queue: &tokio::sync::mpsc::Sender<Vec<u8>>, port: u16, data: &[u8]) {
        if !self.allowed.contains(&port) || data.len() > MAX_DATAGRAM {
            self.counters.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let count = data.len().div_ceil(MAX_PART).max(1);
        if count > MAX_PARTS {
            self.counters.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // Reserve queue capacity BEFORE encoding so sequence numbers do not advance and
        // AES-GCM CPU is not burned on congested drops.
        let Ok(permits) = queue.try_reserve_many(count) else {
            self.counters.dropped.fetch_add(count as u64, Ordering::Relaxed);
            return;
        };
        let Some(fragments) = self.encode(port, data) else {
            self.counters.dropped.fetch_add(count as u64, Ordering::Relaxed);
            return;
        };
        for (permit, fragment) in permits.zip(fragments) {
            permit.send(fragment);
        }
        self.counters.packets_sent.fetch_add(count as u64, Ordering::Relaxed);
        self.counters.bytes_sent.fetch_add(data.len() as u64, Ordering::Relaxed);
    }

    pub fn encode(&self, port: u16, data: &[u8]) -> Option<Vec<Vec<u8>>> {
        if !self.allowed.contains(&port) || data.len() > MAX_DATAGRAM {
            return None;
        }
        let count = data.len().div_ceil(MAX_PART).max(1);
        if count > MAX_PARTS {
            return None;
        }
        let message = self
            .message_id
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        (0..count)
            .map(|index| {
                let seq = {
                    let mut cur = self.sequence.load(Ordering::Relaxed);
                    loop {
                        let next = cur.checked_add(1)?;
                        match self.sequence.compare_exchange_weak(
                            cur,
                            next,
                            Ordering::Relaxed,
                            Ordering::Relaxed,
                        ) {
                            Ok(_) => break next,
                            Err(actual) => cur = actual,
                        }
                    }
                };
                let start = index * MAX_PART;
                let slice = &data[start..data.len().min(start + MAX_PART)];
                if self.webrtc_wire.load(Ordering::Relaxed) {
                    // Standard 12-byte RTP v2 header (V=2, PT=96, seq16, ts, SSRC)
                    // followed by AES-256-GCM encrypted [port, id, idx, cnt, payload].
                    // Net wire overhead is identical (36 bytes) with zero non-WebRTC bytes.
                    let mut rtp = [0u8; SRTP_HEADER_LEN];
                    rtp[0] = SRTP_V2_BYTE0;
                    rtp[1] = SRTP_PT_VIDEO;
                    rtp[2..4].copy_from_slice(&(seq as u16).to_be_bytes());
                    rtp[4..8].copy_from_slice(&message.wrapping_mul(3000).to_be_bytes());
                    rtp[8..12].copy_from_slice(&self.nonce);
                    let mut plain = Vec::with_capacity(SRTP_INNER_META_LEN + slice.len());
                    plain.extend_from_slice(&port.to_be_bytes());
                    plain.extend_from_slice(&message.to_be_bytes());
                    plain.push(index as u8);
                    plain.push(count as u8);
                    plain.extend_from_slice(slice);
                    let payload = self
                        .cipher
                        .encrypt(
                            Nonce::from_slice(&nonce(self.nonce, seq)),
                            Payload {
                                msg: &plain,
                                aad: &rtp,
                            },
                        )
                        .ok()?;
                    let mut wire = Vec::with_capacity(SRTP_HEADER_LEN + payload.len());
                    wire.extend_from_slice(&rtp);
                    wire.extend_from_slice(&payload);
                    Some(wire)
                } else {
                    let mut header = [0u8; HEADER_LEN];
                    header[..2].copy_from_slice(&[MAGIC, 1]);
                    header[2..4].copy_from_slice(&port.to_be_bytes());
                    header[4..12].copy_from_slice(&seq.to_be_bytes());
                    header[12..16].copy_from_slice(&message.to_be_bytes());
                    header[16..18].copy_from_slice(&(index as u16).to_be_bytes());
                    header[18..20].copy_from_slice(&(count as u16).to_be_bytes());
                    let payload = self
                        .cipher
                        .encrypt(
                            Nonce::from_slice(&nonce(self.nonce, seq)),
                            Payload {
                                msg: slice,
                                aad: &header,
                            },
                        )
                        .ok()?;
                    let mut wire = Vec::with_capacity(HEADER_LEN + payload.len());
                    wire.extend_from_slice(&header);
                    wire.extend_from_slice(&payload);
                    Some(wire)
                }
            })
            .collect()
    }
}

impl Receiver {
    pub fn decode(&mut self, wire: &[u8]) -> Option<(u16, Vec<u8>)> {
        let Some(result) = self.decode_inner(wire) else {
            self.counters.dropped.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if let Some((port, data)) = result {
            self.counters.packets_recv.fetch_add(1, Ordering::Relaxed);
            self.counters
                .bytes_recv
                .fetch_add(data.len() as u64, Ordering::Relaxed);
            Some((port, data))
        } else {
            None
        }
    }

    fn decode_inner(&mut self, wire: &[u8]) -> Option<Option<(u16, Vec<u8>)>> {
        let (port, seq, id, index, count, data) = if wire.len() >= SRTP_MIN_WIRE_LEN
            && wire.len() <= SRTP_MIN_WIRE_LEN + MAX_PART
            && wire[0] == SRTP_V2_BYTE0
            && wire[1] == SRTP_PT_VIDEO
        {
            let seq16 = u16::from_be_bytes(wire[2..4].try_into().ok()?);
            let seq = reconstruct_srtp_seq(self.replay.highest, seq16);
            if !self.replay.check(seq) {
                return None;
            }
            let plain = self
                .cipher
                .decrypt(
                    Nonce::from_slice(&nonce(self.nonce, seq)),
                    Payload {
                        msg: &wire[SRTP_HEADER_LEN..],
                        aad: &wire[..SRTP_HEADER_LEN],
                    },
                )
                .ok()?;
            if plain.len() < SRTP_INNER_META_LEN {
                return None;
            }
            let port = u16::from_be_bytes(plain[0..2].try_into().ok()?);
            let id = u32::from_be_bytes(plain[2..6].try_into().ok()?);
            let index = plain[6] as usize;
            let count = plain[7] as usize;
            if !self.allowed.contains(&port) || !(1..=MAX_PARTS).contains(&count) || index >= count
            {
                return None;
            }
            (port, seq, id, index, count, plain[SRTP_INNER_META_LEN..].to_vec())
        } else if (HEADER_LEN + 16..=HEADER_LEN + 16 + MAX_PART).contains(&wire.len())
            && wire[..2] == [MAGIC, 1]
        {
            let port = u16::from_be_bytes(wire[2..4].try_into().ok()?);
            let seq = u64::from_be_bytes(wire[4..12].try_into().ok()?);
            let id = u32::from_be_bytes(wire[12..16].try_into().ok()?);
            let index = u16::from_be_bytes(wire[16..18].try_into().ok()?) as usize;
            let count = u16::from_be_bytes(wire[18..20].try_into().ok()?) as usize;
            if !self.allowed.contains(&port) || !(1..=MAX_PARTS).contains(&count) || index >= count
            {
                return None;
            }
            if !self.replay.check(seq) {
                return None;
            }
            let data = self
                .cipher
                .decrypt(
                    Nonce::from_slice(&nonce(self.nonce, seq)),
                    Payload {
                        msg: &wire[HEADER_LEN..],
                        aad: &wire[..HEADER_LEN],
                    },
                )
                .ok()?;
            (port, seq, id, index, count, data)
        } else {
            return None;
        };
        if !self.replay.add(seq) {
            return None;
        }
        self.counters.wire_packets_recv.fetch_add(1, Ordering::Relaxed);
        self.counters
            .highest_seq_recv
            .fetch_max(seq, Ordering::Relaxed);
        if count == 1 {
            return Some(Some((port, data)));
        }
        let message = (port, id);
        let now = Instant::now();
        if self.reassembly.len() >= MAX_PENDING && !self.reassembly.contains_key(&message) {
            self.reassembly
                .retain(|_, set| now.duration_since(set.started) < TTL);
            if self.reassembly.len() >= MAX_PENDING {
                if let Some(oldest_key) = self
                    .reassembly
                    .iter()
                    .min_by_key(|(_, set)| set.started)
                    .map(|(&k, _)| k)
                {
                    self.reassembly.remove(&oldest_key);
                }
            }
        }
        let set = self.reassembly.entry(message).or_insert_with(|| Pending {
            parts: vec![None; count],
            started: now,
            filled: 0,
        });
        if set.parts.len() != count || now.duration_since(set.started) >= TTL {
            self.reassembly.remove(&message);
            return None;
        }
        if set.parts[index].is_none() {
            set.parts[index] = Some(data);
            set.filled += 1;
        }
        if set.filled != count {
            return Some(None);
        }
        let set = self.reassembly.remove(&message)?;
        let joined: Vec<u8> = set.parts.into_iter().flatten().flatten().collect();
        (joined.len() <= MAX_DATAGRAM).then_some(Some((port, joined)))
    }
}

struct Pending {
    started: Instant,
    filled: usize,
    parts: Vec<Option<Vec<u8>>>,
}

struct Replay {
    highest: u64,
    seen: [u64; 4096],
}

impl Replay {
    fn new() -> Self {
        Self {
            highest: 0,
            seen: [0; 4096],
        }
    }

    fn check(&self, seq: u64) -> bool {
        if seq == 0 || self.highest.saturating_sub(seq) >= self.seen.len() as u64 {
            return false;
        }
        let slot = seq as usize % self.seen.len();
        self.seen[slot] != seq
    }

    fn add(&mut self, seq: u64) -> bool {
        if seq == 0 || self.highest.saturating_sub(seq) >= self.seen.len() as u64 {
            return false;
        }
        let slot = seq as usize % self.seen.len();
        if self.seen[slot] == seq {
            return false;
        }
        self.seen[slot] = seq;
        self.highest = self.highest.max(seq);
        true
    }
}

fn reconstruct_srtp_seq(highest: u64, seq16: u16) -> u64 {
    if highest == 0 {
        return u64::from(seq16);
    }
    let hi = highest & !0xFFFF;
    let base = hi | u64::from(seq16);
    let mut best = base;
    let mut best_dist = base.abs_diff(highest);
    if let Some(up) = base.checked_add(0x1_0000) {
        let d = up.abs_diff(highest);
        if d < best_dist {
            best = up;
            best_dist = d;
        }
    }
    if let Some(down) = base.checked_sub(0x1_0000) {
        if down > 0 && down.abs_diff(highest) < best_dist {
            best = down;
        }
    }
    best
}

fn nonce(prefix: [u8; 4], seq: u64) -> [u8; 12] {
    let mut out = [0u8; 12];
    out[..4].copy_from_slice(&prefix);
    out[4..].copy_from_slice(&seq.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srtp_wire_roundtrip_and_rollover() {
        let key = [7u8; 32];
        let wire_on = Arc::new(AtomicBool::new(true));
        let src_counters = Arc::new(Counters::default());
        let host_counters = Arc::new(Counters::default());
        let (src_send, mut src_recv) = pair_with_wire(
            &key,
            "lease-srtp",
            Role::Source,
            &DEFAULT_PORTS,
            src_counters,
            wire_on.clone(),
        );
        let (host_send, mut host_recv) = pair_with_wire(
            &key,
            "lease-srtp",
            Role::Host,
            &DEFAULT_PORTS,
            host_counters,
            wire_on,
        );

        let clear = vec![42u8; 1072];
        let frames = src_send.encode(48998, &clear).unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0][0], SRTP_V2_BYTE0);
        assert_eq!(frames[0][1], SRTP_PT_VIDEO);
        assert!(is_raw_wire(&frames[0]));
        assert_eq!(host_recv.decode(&frames[0]), Some((48998, clear.clone())));
        assert!(host_recv.decode(&frames[0]).is_none());

        // Test 16-bit sequence rollover reconstruction
        assert_eq!(reconstruct_srtp_seq(65535, 0), 65536);
        assert_eq!(reconstruct_srtp_seq(65536, 65535), 65535);
        assert_eq!(reconstruct_srtp_seq(65536, 1), 65537);

        let reply = host_send.encode(49000, &clear).unwrap();
        assert_eq!(src_recv.decode(&reply[0]), Some((49000, clear)));
    }

    #[test]
    fn queue_accounts_for_a_complete_datagram_or_drops_all_its_fragments() {
        let counters = Arc::new(Counters::default());
        let (sender, _) = pair(&[8; 32], "queue-test", Role::Source, &[49000], counters.clone());
        let (queue, mut receiver) = tokio::sync::mpsc::channel(1);
        sender.enqueue(&queue, 49000, &vec![0; MAX_PART + 1]);
        assert!(receiver.try_recv().is_err());
        let stats = counters.snapshot(0);
        assert_eq!((stats.udp_packets_sent, stats.udp_bytes_sent, stats.dropped_datagrams), (0, 0, 2));
        sender.enqueue(&queue, 49000, &[0; 128]);
        assert!(receiver.try_recv().is_ok());
        let stats = counters.snapshot(0);
        assert_eq!((stats.udp_packets_sent, stats.udp_bytes_sent, stats.dropped_datagrams), (1, 128, 2));
    }

    #[test]
    fn bidirectional_source_and_host_protects_headers_and_reassembles() {
        let key = [5u8; 32];
        let src_counters = Arc::new(Counters::default());
        let host_counters = Arc::new(Counters::default());
        let (src_send, mut src_recv) = pair(&key, "lease-1", Role::Source, &DEFAULT_PORTS, src_counters);
        let (host_send, mut host_recv) = pair(&key, "lease-1", Role::Host, &DEFAULT_PORTS, host_counters);

        let clear = vec![17u8; 5000];
        let frames = src_send.encode(49000, &clear).unwrap();
        let mut tampered = frames[0].clone();
        tampered[3] = tampered[3].wrapping_sub(1);
        assert!(host_recv.decode(&tampered).is_none());
        for frame in frames[1..].iter().rev() {
            assert!(host_recv.decode(frame).is_none());
        }
        assert_eq!(host_recv.decode(&frames[0]), Some((49000, clear.clone())));
        assert!(host_recv.decode(&frames[0]).is_none());

        let reply = host_send.encode(48998, &clear).unwrap();
        for frame in &reply[..reply.len() - 1] {
            assert!(src_recv.decode(frame).is_none());
        }
        assert_eq!(src_recv.decode(reply.last().unwrap()), Some((48998, clear)));
    }
}
