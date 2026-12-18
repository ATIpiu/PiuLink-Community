//! Pure P2P UDP hole-punching module (no relay).
//!
//! Implements:
//! - Fixed-port-preferred UDP hole punching (default local `14711` -> peer `7654`,
//!   with `(src, seq)` deduplication, tiered primary/backup pacing, and min-RTT selection)
//! - Embedded candidate exchange inside punch packets (`0x03` header + `"6.2.0"` version)
//! - Dynamic-port P2P media socket allocation once punched

use std::{
    collections::{HashMap, VecDeque},
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{net::UdpSocket, sync::Notify};

pub const DEFAULT_PUNCH_LOCAL_PORT: u16 = 14711;
pub const DEFAULT_PUNCH_TARGET_PORT: u16 = 7654;
pub const PUNCH_PKT_TYPE: u8 = 0x03;
pub const PUNCH_SUBTYPE_REQUEST: u8 = 0x05;
pub const PUNCH_SUBTYPE_RESPONSE: u8 = 0x06;
pub const PROTOCOL_VERSION: &str = "6.2.0";
pub const DEFAULT_PUNCH_TIMEOUT: Duration = Duration::from_secs(5);

/// Converts an ASCII room identifier into a fixed 8-byte `room_id` (zero-padded).
pub fn room_id_from_ascii(s: &str) -> [u8; 8] {
    let mut out = [0u8; 8];
    let bytes = s.as_bytes();
    let n = bytes.len().min(8);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

/// UDP `:7654` punch packet:
/// `type=0x03 (1B) | subtype (1B) | 0x00 (1B) | seq (1B) | room_id (8B) |
///  nonce (8B BE) | ver_len (1B) | ver | cand_count (1B) | cands...`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectPunchPacket {
    pub subtype: u8,
    pub seq: u8,
    pub room_id: [u8; 8],
    pub nonce: u64,
    pub version: String,
    pub candidates: Vec<SocketAddr>,
}

impl DirectPunchPacket {
    pub const MIN_HEADER_LEN: usize = 22;

    pub fn encode(&self) -> Vec<u8> {
        let ver_bytes = self.version.as_bytes();
        let ver_len = ver_bytes.len().min(u8::MAX as usize);
        let cand_count = self.candidates.len().min(u8::MAX as usize);
        let mut buf = Vec::with_capacity(Self::MIN_HEADER_LEN + ver_len + cand_count * 19);
        buf.push(PUNCH_PKT_TYPE);
        buf.push(self.subtype);
        buf.push(0x00);
        buf.push(self.seq);
        buf.extend_from_slice(&self.room_id);
        buf.extend_from_slice(&self.nonce.to_be_bytes());
        buf.push(ver_len as u8);
        buf.extend_from_slice(&ver_bytes[..ver_len]);
        buf.push(cand_count as u8);
        for addr in self.candidates.iter().take(cand_count) {
            match addr {
                SocketAddr::V4(v4) => {
                    buf.push(4);
                    buf.extend_from_slice(&v4.ip().octets());
                    buf.extend_from_slice(&v4.port().to_be_bytes());
                }
                SocketAddr::V6(v6) => {
                    buf.push(6);
                    buf.extend_from_slice(&v6.ip().octets());
                    buf.extend_from_slice(&v6.port().to_be_bytes());
                }
            }
        }
        buf
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::MIN_HEADER_LEN {
            return None;
        }
        if buf[0] != PUNCH_PKT_TYPE || buf[2] != 0x00 {
            return None;
        }
        let subtype = buf[1];
        let seq = buf[3];
        let mut room_id = [0u8; 8];
        room_id.copy_from_slice(&buf[4..12]);
        let nonce = u64::from_be_bytes(buf[12..20].try_into().ok()?);
        let ver_len = buf[20] as usize;
        let mut off = 21;
        if buf.len() < off + ver_len + 1 {
            return None;
        }
        let version = String::from_utf8_lossy(&buf[off..off + ver_len]).into_owned();
        off += ver_len;
        let cand_count = buf[off] as usize;
        off += 1;
        let mut candidates = Vec::with_capacity(cand_count);
        for _ in 0..cand_count {
            if off >= buf.len() {
                return None;
            }
            match buf[off] {
                4 => {
                    off += 1;
                    if buf.len() < off + 6 {
                        return None;
                    }
                    let ip = Ipv4Addr::new(buf[off], buf[off + 1], buf[off + 2], buf[off + 3]);
                    let port = u16::from_be_bytes([buf[off + 4], buf[off + 5]]);
                    off += 6;
                    candidates.push(SocketAddr::new(IpAddr::V4(ip), port));
                }
                6 => {
                    off += 1;
                    if buf.len() < off + 18 {
                        return None;
                    }
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(&buf[off..off + 16]);
                    let port = u16::from_be_bytes([buf[off + 16], buf[off + 17]]);
                    off += 18;
                    candidates.push(SocketAddr::new(IpAddr::V6(octets.into()), port));
                }
                _ => return None,
            }
        }
        Some(Self {
            subtype,
            seq,
            room_id,
            nonce,
            version,
            candidates,
        })
    }
}

/// Sliding-window deduplicator keyed by `(source_addr, seq)`.
#[derive(Default)]
pub struct SeqDeduper {
    cap: usize,
    ring: VecDeque<(SocketAddr, u8)>,
}

impl SeqDeduper {
    pub fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(16),
            ring: VecDeque::with_capacity(cap.max(16)),
        }
    }

    /// Returns `true` if `(src, seq)` has not been seen recently.
    pub fn check_and_insert(&mut self, src: SocketAddr, seq: u8) -> bool {
        let key = (src, seq);
        if self.ring.contains(&key) {
            return false;
        }
        if self.ring.len() >= self.cap {
            self.ring.pop_front();
        }
        self.ring.push_back(key);
        true
    }
}

#[derive(Clone, Debug)]
pub struct DirectPunchConfig {
    pub room_id: [u8; 8],
    pub preferred_local_port: u16,
    pub punch_timeout: Duration,
    pub primary_interval: Duration,
    pub backup_burst_count: usize,
    pub backup_fast_interval: Duration,
    pub backup_slow_interval: Duration,
    pub local_candidates: Vec<SocketAddr>,
}

impl DirectPunchConfig {
    pub fn new(room_id: &str) -> Self {
        Self {
            room_id: room_id_from_ascii(room_id),
            preferred_local_port: DEFAULT_PUNCH_LOCAL_PORT,
            punch_timeout: DEFAULT_PUNCH_TIMEOUT,
            primary_interval: Duration::from_millis(60),
            backup_burst_count: 10,
            backup_fast_interval: Duration::from_millis(60),
            backup_slow_interval: Duration::from_millis(400),
            local_candidates: Vec::new(),
        }
    }
}

/// Bind preferred local UDP port (e.g., `14711`), falling back to `:0` if occupied.
pub async fn bind_preferred_udp(ip: IpAddr, preferred_port: u16) -> io::Result<UdpSocket> {
    if preferred_port != 0 {
        if let Ok(sock) = UdpSocket::bind(SocketAddr::new(ip, preferred_port)).await {
            return Ok(sock);
        }
    }
    UdpSocket::bind(SocketAddr::new(ip, 0)).await
}

/// Established pure P2P direct link with a dynamically allocated media socket.
pub struct DirectP2pLink {
    media_sock: Arc<UdpSocket>,
    peer: SocketAddr,
    best_rtt: Duration,
}

impl DirectP2pLink {
    pub fn peer(&self) -> SocketAddr {
        self.peer
    }

    pub fn best_rtt(&self) -> Duration {
        self.best_rtt
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.media_sock.local_addr()
    }

    pub async fn send(&self, payload: &[u8]) -> io::Result<usize> {
        self.media_sock.send_to(payload, self.peer).await
    }

    pub async fn recv(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.media_sock.recv_from(buf).await
    }
}

/// Runs tiered multi-candidate UDP hole punching (`[primary, backups...]`),
/// selecting the minimum-RTT P2P endpoint and allocating a dynamic media socket.
/// Returns `TimedOut` if no candidate responds (no relay fallback).
pub async fn establish_direct_p2p(
    cfg: DirectPunchConfig,
    peer_candidates: Vec<SocketAddr>,
) -> io::Result<DirectP2pLink> {
    if peer_candidates.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no peer candidates provided",
        ));
    }

    let bind_ip = peer_candidates
        .first()
        .map(|a| match a {
            SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            SocketAddr::V6(_) => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        })
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));

    let punch_sock = Arc::new(bind_preferred_udp(bind_ip, cfg.preferred_local_port).await?);

    let stop = Arc::new(AtomicBool::new(false));
    let won_notify = Arc::new(Notify::new());
    let sent_times: Arc<Mutex<HashMap<(SocketAddr, u8), Instant>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let best_hit: Arc<Mutex<Option<(SocketAddr, Duration)>>> = Arc::new(Mutex::new(None));
    let seq_counter = Arc::new(AtomicU8::new(1));

    // Receiver with (src, seq) deduplication.
    let rx_sock = punch_sock.clone();
    let rx_stop = stop.clone();
    let rx_sent = sent_times.clone();
    let rx_best = best_hit.clone();
    let rx_notify = won_notify.clone();
    let rx_room = cfg.room_id;
    let rx_local_cands = cfg.local_candidates.clone();
    let rx_task = tokio::spawn(async move {
        let mut dedup = SeqDeduper::new(256);
        let mut buf = [0u8; 2048];
        while !rx_stop.load(Ordering::Acquire) {
            let Ok((n, src)) = rx_sock.recv_from(&mut buf).await else {
                continue;
            };
            let Some(pkt) = DirectPunchPacket::decode(&buf[..n]) else {
                continue;
            };
            if pkt.room_id != rx_room {
                continue;
            }
            if pkt.subtype == PUNCH_SUBTYPE_REQUEST {
                if !dedup.check_and_insert(src, pkt.seq) {
                    continue;
                }
                let resp = DirectPunchPacket {
                    subtype: PUNCH_SUBTYPE_RESPONSE,
                    seq: pkt.seq,
                    room_id: rx_room,
                    nonce: pkt.nonce,
                    version: PROTOCOL_VERSION.to_owned(),
                    candidates: rx_local_cands.clone(),
                };
                let _ = rx_sock.send_to(&resp.encode(), src).await;
            } else if pkt.subtype == PUNCH_SUBTYPE_RESPONSE {
                let rtt = rx_sent
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&(src, pkt.seq)).map(|t| t.elapsed()))
                    .unwrap_or(Duration::from_millis(1));
                if let Ok(mut guard) = rx_best.lock() {
                    let replace = match *guard {
                        None => true,
                        Some((_, prev_rtt)) => rtt < prev_rtt,
                    };
                    if replace {
                        *guard = Some((src, rtt));
                    }
                }
                rx_notify.notify_waiters();
            }
        }
    });

    // Tiered senders: index 0 = primary (high frequency), 1.. = backup (burst then decay).
    let mut tx_tasks = Vec::with_capacity(peer_candidates.len());
    for (idx, cand) in peer_candidates.into_iter().enumerate() {
        let tx_sock = punch_sock.clone();
        let tx_stop = stop.clone();
        let tx_sent = sent_times.clone();
        let tx_seq = seq_counter.clone();
        let room_id = cfg.room_id;
        let local_cands = cfg.local_candidates.clone();
        let primary_iv = cfg.primary_interval;
        let burst_n = cfg.backup_burst_count;
        let fast_iv = cfg.backup_fast_interval;
        let slow_iv = cfg.backup_slow_interval;
        tx_tasks.push(tokio::spawn(async move {
            let mut sent_count = 0usize;
            while !tx_stop.load(Ordering::Acquire) {
                let seq = tx_seq.fetch_add(1, Ordering::Relaxed);
                let pkt = DirectPunchPacket {
                    subtype: PUNCH_SUBTYPE_REQUEST,
                    seq,
                    room_id,
                    nonce: seq as u64,
                    version: PROTOCOL_VERSION.to_owned(),
                    candidates: local_cands.clone(),
                };
                if let Ok(mut map) = tx_sent.lock() {
                    map.insert((cand, seq), Instant::now());
                }
                let _ = tx_sock.send_to(&pkt.encode(), cand).await;
                sent_count += 1;
                let wait = if idx == 0 {
                    primary_iv
                } else if sent_count < burst_n {
                    fast_iv
                } else {
                    slow_iv
                };
                tokio::time::sleep(wait).await;
            }
        }));
    }

    let deadline = tokio::time::Instant::now() + cfg.punch_timeout;
    let _ = tokio::time::timeout_at(deadline, won_notify.notified()).await;
    if best_hit.lock().ok().and_then(|g| *g).is_some() {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    stop.store(true, Ordering::Release);
    rx_task.abort();
    for t in tx_tasks {
        t.abort();
    }

    if let Some((peer, rtt)) = best_hit.lock().ok().and_then(|g| *g) {
        let media_sock = Arc::new(UdpSocket::bind(SocketAddr::new(bind_ip, 0)).await?);
        Ok(DirectP2pLink {
            media_sock,
            peer,
            best_rtt: rtt,
        })
    } else {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "direct P2P punch timed out",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punch_packet_roundtrip_and_seq_dedup() {
        let pkt = DirectPunchPacket {
            subtype: PUNCH_SUBTYPE_REQUEST,
            seq: 7,
            room_id: room_id_from_ascii("22890539"),
            nonce: 0x1234_5678,
            version: PROTOCOL_VERSION.to_owned(),
            candidates: vec![
                "192.168.1.8:14711".parse().unwrap(),
                "[2001:db8::1]:14711".parse().unwrap(),
            ],
        };
        let raw = pkt.encode();
        assert_eq!(raw[0], PUNCH_PKT_TYPE);
        assert_eq!(raw[1], PUNCH_SUBTYPE_REQUEST);
        assert_eq!(raw[3], 7);
        assert_eq!(DirectPunchPacket::decode(&raw).unwrap(), pkt);

        let mut dedup = SeqDeduper::new(16);
        let peer: SocketAddr = "127.0.0.1:7654".parse().unwrap();
        assert!(dedup.check_and_insert(peer, 7));
        assert!(!dedup.check_and_insert(peer, 7));
        assert!(dedup.check_and_insert(peer, 8));
    }

    #[tokio::test]
    async fn direct_punch_picks_lowest_rtt_and_times_out_without_relay() {
        let slow_peer = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let fast_peer = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let slow_addr = slow_peer.local_addr().unwrap();
        let fast_addr = fast_peer.local_addr().unwrap();

        let room = room_id_from_ascii("22890539");
        let spawn_responder = |sock: Arc<UdpSocket>, delay: Duration| {
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                while let Ok((n, src)) = sock.recv_from(&mut buf).await {
                    if let Some(pkt) = DirectPunchPacket::decode(&buf[..n]) {
                        if pkt.room_id == room && pkt.subtype == PUNCH_SUBTYPE_REQUEST {
                            if !delay.is_zero() {
                                tokio::time::sleep(delay).await;
                            }
                            let resp = DirectPunchPacket {
                                subtype: PUNCH_SUBTYPE_RESPONSE,
                                seq: pkt.seq,
                                room_id: room,
                                nonce: pkt.nonce,
                                version: PROTOCOL_VERSION.to_owned(),
                                candidates: vec![],
                            };
                            let _ = sock.send_to(&resp.encode(), src).await;
                        }
                    }
                }
            })
        };
        let t_slow = spawn_responder(slow_peer, Duration::from_millis(25));
        let t_fast = spawn_responder(fast_peer, Duration::ZERO);

        let mut cfg = DirectPunchConfig::new("22890539");
        cfg.preferred_local_port = 0;
        cfg.punch_timeout = Duration::from_millis(500);

        let link = establish_direct_p2p(cfg, vec![slow_addr, fast_addr])
            .await
            .unwrap();
        assert_eq!(link.peer(), fast_addr);
        assert_ne!(link.local_addr().unwrap().port(), 0);
        t_slow.abort();
        t_fast.abort();

        // Unreachable peer times out cleanly with no relay fallback.
        let mut timeout_cfg = DirectPunchConfig::new("22890539");
        timeout_cfg.preferred_local_port = 0;
        timeout_cfg.punch_timeout = Duration::from_millis(120);
        let dead_addr: SocketAddr = "127.0.0.1:1".parse().unwrap();
        let err = establish_direct_p2p(timeout_cfg, vec![dead_addr])
            .await
            .err()
            .expect("must time out without relay");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }
}
