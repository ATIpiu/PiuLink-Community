//! Pure P2P UDP hole-punching + always-on TLV relay failover module.
//!
//! Implements:
//! - Fixed-port-preferred UDP hole punching (default local `14711` with `+1` retry -> peer `7654`,
//!   3s punch window, 50ms pacing, `(src, seq)` deduplication, 8 rotating punch variants, and min-RTT selection)
//! - Embedded candidate exchange inside punch packets (`0x03` header + `"6.2.0"` version + optional 32B challenge nonce)
//! - Direct reuse of the punched UDP socket for P2P media traffic
//! - Always-on `7088` plaintext TLV relay (`0x2112A442` + 16B `stream_id`) with 5s no-media seamless failover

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
pub const DEFAULT_PUNCH_PREDICT_PORT: u16 = 13056;
pub const DEFAULT_PUNCH_TARGET_PORTS: [u16; 2] =
    [DEFAULT_PUNCH_TARGET_PORT, DEFAULT_PUNCH_PREDICT_PORT];
pub const DEFAULT_RELAY_PORT: u16 = 7088;
pub const DEFAULT_RELAY_MEDIA_PORT: u16 = 59053;
pub const DEFAULT_RELAY_ALT_PORT: u16 = 443;
pub const DEFAULT_RELAY_EXTRA_PORT: u16 = 18579;
pub const DEFAULT_RELAY_PORTS: [u16; 4] = [
    DEFAULT_RELAY_PORT,
    DEFAULT_RELAY_MEDIA_PORT,
    DEFAULT_RELAY_ALT_PORT,
    DEFAULT_RELAY_EXTRA_PORT,
];
pub const RELAY_FRAME_MAGIC: u32 = 0x2112_A442;
pub const STREAM_ID_LEN: usize = 16;
pub const PUNCH_PKT_TYPE: u8 = 0x03;
pub const PUNCH_SUBTYPE_REQUEST: u8 = 0x05;
pub const PUNCH_SUBTYPE_RESPONSE: u8 = 0x06;
pub const PUNCH_REPLY_ACK_TYPE: u8 = 0x44;
pub const LEGACY_PROTOCOL_VERSION: &str = "6.2.0";
pub const PROTOCOL_VERSION: &str = "1736.2.0";
pub const DEFAULT_PUNCH_TIMEOUT: Duration = Duration::from_secs(3);
pub const DEFAULT_PUNCH_INTERVAL: Duration = Duration::from_millis(50);
pub const DEFAULT_P2P_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(1);
pub const DEFAULT_RELAY_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);
pub const DEFAULT_RELAY_FAILOVER_TIMEOUT: Duration = Duration::from_secs(5);
const PREFERRED_PORT_RETRY_SPAN: u16 = 16;

/// 8 observed punch payload variants rotated on primary candidates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PunchVariant {
    BasicProbe = 0x2a,
    WithCandidates = 0x41,
    Challenge = 0x43,
    Short = 0x4b,
    Subtype05 = 0x61,
    LongCandidates = 0x45,
    MultiCandidates = 0x67,
    Mixed = 0x6a,
}

impl PunchVariant {
    pub const ALL: [Self; 8] = [
        Self::BasicProbe,
        Self::WithCandidates,
        Self::Challenge,
        Self::Short,
        Self::Subtype05,
        Self::LongCandidates,
        Self::MultiCandidates,
        Self::Mixed,
    ];

    pub fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub fn subtype(self) -> u8 {
        match self {
            Self::Subtype05 => PUNCH_SUBTYPE_REQUEST,
            _ => PUNCH_SUBTYPE_RESPONSE,
        }
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x2a => Some(Self::BasicProbe),
            0x41 => Some(Self::WithCandidates),
            0x43 => Some(Self::Challenge),
            0x4b => Some(Self::Short),
            0x61 => Some(Self::Subtype05),
            0x45 => Some(Self::LongCandidates),
            0x67 => Some(Self::MultiCandidates),
            0x6a => Some(Self::Mixed),
            _ => None,
        }
    }
}

/// Converts an ASCII stream identifier into a fixed 16-byte `stream_id` (zero-padded).
pub fn stream_id_from_ascii(s: &str) -> [u8; STREAM_ID_LEN] {
    let mut out = [0u8; STREAM_ID_LEN];
    let bytes = s.as_bytes();
    let n = bytes.len().min(STREAM_ID_LEN);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

fn generate_challenge_nonce(seq: u8) -> [u8; 32] {
    let mut out = [0u8; 32];
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut state = (nanos as u64) ^ ((nanos >> 64) as u64) ^ ((seq as u64) << 56) ^ 0x9E37_79B9_7F4A_7C15;
    for chunk in out.chunks_exact_mut(8) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        chunk.copy_from_slice(&state.to_le_bytes());
    }
    out
}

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
        if subtype != PUNCH_SUBTYPE_REQUEST && subtype != PUNCH_SUBTYPE_RESPONSE {
            return None;
        }
        let seq = buf[3];
        let mut room_id = [0u8; 8];
        room_id.copy_from_slice(&buf[4..12]);
        let nonce = u64::from_be_bytes(buf[12..20].try_into().ok()?);
        let ver_len = buf[20] as usize;
        let mut off = 21usize;
        let ver_end = off.checked_add(ver_len)?;
        let count_idx = ver_end;
        let after_count = count_idx.checked_add(1)?;
        if buf.len() < after_count {
            return None;
        }
        let version = String::from_utf8_lossy(buf.get(off..ver_end)?).into_owned();
        off = ver_end;
        let cand_count = *buf.get(off)? as usize;
        off = after_count;
        let max_possible = buf.len().saturating_sub(off) / 7;
        if cand_count > max_possible {
            return None;
        }
        let mut candidates = Vec::with_capacity(cand_count);
        for _ in 0..cand_count {
            let family = *buf.get(off)?;
            match family {
                4 => {
                    off = off.checked_add(1)?;
                    let end = off.checked_add(6)?;
                    let slice = buf.get(off..end)?;
                    let ip = Ipv4Addr::new(slice[0], slice[1], slice[2], slice[3]);
                    let port = u16::from_be_bytes([slice[4], slice[5]]);
                    off = end;
                    candidates.push(SocketAddr::new(IpAddr::V4(ip), port));
                }
                6 => {
                    off = off.checked_add(1)?;
                    let end = off.checked_add(18)?;
                    let slice = buf.get(off..end)?;
                    let mut octets = [0u8; 16];
                    octets.copy_from_slice(&slice[..16]);
                    let port = u16::from_be_bytes([slice[16], slice[17]]);
                    off = end;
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

/// Sliding-window deduplicator keyed by `(source_addr, seq)` with O(1) lookup.
#[derive(Default)]
pub struct SeqDeduper {
    cap: usize,
    ring: VecDeque<(SocketAddr, u8)>,
    seen: std::collections::HashSet<(SocketAddr, u8)>,
}

impl SeqDeduper {
    pub fn new(cap: usize) -> Self {
        let cap = cap.max(16);
        Self {
            cap,
            ring: VecDeque::with_capacity(cap),
            seen: std::collections::HashSet::with_capacity(cap),
        }
    }

    /// Returns `true` if `(src, seq)` has not been seen recently.
    pub fn check_and_insert(&mut self, src: SocketAddr, seq: u8) -> bool {
        let key = (src, seq);
        if !self.seen.insert(key) {
            return false;
        }
        if self.ring.len() >= self.cap {
            if let Some(old) = self.ring.pop_front() {
                self.seen.remove(&old);
            }
        }
        self.ring.push_back(key);
        true
    }
}

/// Builds a deduplicated target port pool (`[base..., predicted..., history...]`)
/// following v2 `port_predict_cb` (`7654` primary + `13056` predicted + optional offset/history).
pub fn predict_ports(base_ports: &[u16], history_ports: &[u16], offset: i32) -> Vec<u16> {
    let mut ports = Vec::with_capacity(base_ports.len() + history_ports.len() + 2);
    for &p in base_ports {
        if p != 0 && !ports.contains(&p) {
            ports.push(p);
        }
    }
    if ports.is_empty() {
        ports.push(DEFAULT_PUNCH_TARGET_PORT);
    }
    if !ports.contains(&DEFAULT_PUNCH_PREDICT_PORT) {
        ports.push(DEFAULT_PUNCH_PREDICT_PORT);
    }
    for &p in base_ports {
        if offset != 0 {
            if let Ok(cand) = u16::try_from(i32::from(p) + offset) {
                if cand != 0 && !ports.contains(&cand) {
                    ports.push(cand);
                }
            }
        }
    }
    for &p in history_ports {
        if p != 0 && !ports.contains(&p) {
            ports.push(p);
        }
    }
    ports
}

/// Per-target punch tracking state (corresponds to v2 `punch_target_map_insert`).
#[derive(Clone, Debug)]
pub struct PunchTargetEntry {
    pub last_seq: u8,
    pub last_ack: Option<Instant>,
    pub best_rtt: Option<Duration>,
    pub hits: u32,
    pub acked: bool,
}

impl Default for PunchTargetEntry {
    fn default() -> Self {
        Self {
            last_seq: 0,
            last_ack: None,
            best_rtt: None,
            hits: 0,
            acked: false,
        }
    }
}

/// Target table keyed by `(ip, port)` for `candidate_ip × port_pool` simultaneous punching.
#[derive(Clone, Debug, Default)]
pub struct PunchTargetMap {
    pub entries: HashMap<SocketAddr, PunchTargetEntry>,
}

impl PunchTargetMap {
    pub fn insert(&mut self, addr: SocketAddr) {
        self.entries.entry(addr).or_default();
    }

    pub fn insert_pool(&mut self, ips: &[IpAddr], ports: &[u16]) {
        for &ip in ips {
            for &port in ports {
                if port != 0 {
                    self.insert(SocketAddr::new(ip, port));
                }
            }
        }
    }

    pub fn record_reply(&mut self, src: SocketAddr, seq: u8, rtt: Duration, is_ack44: bool) {
        let entry = self.entries.entry(src).or_default();
        entry.last_seq = seq;
        entry.last_ack = Some(Instant::now());
        entry.hits = entry.hits.saturating_add(1);
        if is_ack44 {
            entry.acked = true;
        }
        entry.best_rtt = Some(match entry.best_rtt {
            Some(prev) => prev.min(rtt),
            None => rtt,
        });
    }

    /// Selects the best opened target, preferring `0x44`-acked targets and then minimum RTT.
    pub fn best_target(&self) -> Option<(SocketAddr, Duration)> {
        self.entries
            .iter()
            .filter_map(|(&addr, e)| e.best_rtt.map(|rtt| (addr, e.acked, rtt)))
            .min_by_key(|&(_, acked, rtt)| (!acked, rtt))
            .map(|(addr, _, rtt)| (addr, rtt))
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
    pub protocol_version: String,
    pub target_ports: Vec<u16>,
}

impl DirectPunchConfig {
    pub fn new(room_id: &str) -> Self {
        Self {
            room_id: room_id_from_ascii(room_id),
            preferred_local_port: DEFAULT_PUNCH_LOCAL_PORT,
            punch_timeout: DEFAULT_PUNCH_TIMEOUT,
            primary_interval: DEFAULT_PUNCH_INTERVAL,
            backup_burst_count: 10,
            backup_fast_interval: DEFAULT_PUNCH_INTERVAL,
            backup_slow_interval: Duration::from_millis(400),
            local_candidates: Vec::new(),
            protocol_version: PROTOCOL_VERSION.to_owned(),
            target_ports: DEFAULT_PUNCH_TARGET_PORTS.to_vec(),
        }
    }
}

fn bind_std_tokio_udp(addr: SocketAddr) -> io::Result<UdpSocket> {
    let std_sock = if addr.is_ipv6() && addr.ip().is_unspecified() {
        let sock = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )?;
        sock.set_only_v6(false)?;
        let _ = sock.set_recv_buffer_size(4 << 20);
        let _ = sock.set_send_buffer_size(4 << 20);
        sock.bind(&addr.into())?;
        std::net::UdpSocket::from(sock)
    } else {
        let s = std::net::UdpSocket::bind(addr)?;
        let sock_ref = socket2::SockRef::from(&s);
        let _ = sock_ref.set_recv_buffer_size(4 << 20);
        let _ = sock_ref.set_send_buffer_size(4 << 20);
        s
    };
    crate::net_iface::disable_udp_connreset(&std_sock);
    std_sock.set_nonblocking(true)?;
    UdpSocket::from_std(std_sock)
}

/// Bind preferred local UDP port (e.g., `14711`), retrying `+1`..`+15` if occupied, then `:0`.
pub async fn bind_preferred_udp(ip: IpAddr, preferred_port: u16) -> io::Result<UdpSocket> {
    if preferred_port != 0 {
        for offset in 0..PREFERRED_PORT_RETRY_SPAN {
            let Some(port) = preferred_port.checked_add(offset) else {
                break;
            };
            if let Ok(sock) = bind_std_tokio_udp(SocketAddr::new(ip, port)) {
                return Ok(sock);
            }
        }
    }
    bind_std_tokio_udp(SocketAddr::new(ip, 0))
}

/// Established pure P2P direct link reusing the punched UDP socket.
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
        loop {
            match self.media_sock.recv_from(buf).await {
                Ok((n, src)) => {
                    if buf[..n].starts_with(&crate::punch::PUNCH_MAGIC)
                        || DirectPunchPacket::decode(&buf[..n]).is_some()
                    {
                        continue;
                    }
                    return Ok((n, src));
                }
                Err(err) if crate::net_iface::is_transient_udp_recv_error(&err) => {
                    if crate::net_iface::is_network_down_udp_error(&err) {
                        tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                    }
                    continue;
                }
                Err(err) => return Err(err),
            }
        }
    }
}

/// Runs tiered multi-candidate UDP hole punching (`[primary, backups...]`),
/// selecting the minimum-RTT P2P endpoint and reusing the punched UDP socket for media.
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

    let all_loopback = peer_candidates.iter().all(|a| a.ip().is_loopback());
    let all_v6 = peer_candidates.iter().all(|a| a.is_ipv6());
    let has_v4 = peer_candidates.iter().any(|a| a.is_ipv4());
    let has_v6 = peer_candidates.iter().any(|a| a.is_ipv6());
    let (punch_sock, peer_candidates) = if has_v4 && has_v6 {
        // Prefer a dual-stack IPv6 socket so native IPv6 and IPv4 candidates race together
        // (essential on 5G/CGNAT + home IPv6 dual-stack networks).
        match bind_preferred_udp(
            IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
            cfg.preferred_local_port,
        )
        .await
        {
            Ok(sock) => {
                let mapped: Vec<SocketAddr> = peer_candidates
                    .into_iter()
                    .map(|a| match a {
                        SocketAddr::V4(v4) => SocketAddr::V6(std::net::SocketAddrV6::new(
                            v4.ip().to_ipv6_mapped(),
                            v4.port(),
                            0,
                            0,
                        )),
                        SocketAddr::V6(_) => a,
                    })
                    .collect();
                (Arc::new(sock), mapped)
            }
            Err(_) => {
                // Only drop IPv6 candidates when a dual-stack IPv6 socket cannot be bound.
                let v4_only: Vec<SocketAddr> = peer_candidates
                    .into_iter()
                    .filter(|a| a.is_ipv4())
                    .collect();
                let sock = bind_preferred_udp(
                    IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                    cfg.preferred_local_port,
                )
                .await?;
                (Arc::new(sock), v4_only)
            }
        }
    } else {
        let bind_ip = match (all_v6, all_loopback) {
            (false, true) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            (false, false) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            (true, true) => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
            (true, false) => IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
        };
        let sock = bind_preferred_udp(bind_ip, cfg.preferred_local_port).await?;
        (Arc::new(sock), peer_candidates)
    };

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
    let rx_version = cfg.protocol_version.clone();
    let target_map: Arc<Mutex<PunchTargetMap>> = Arc::new(Mutex::new(PunchTargetMap::default()));
    {
        if let Ok(mut tm) = target_map.lock() {
            for &cand in &peer_candidates {
                tm.insert(cand);
            }
        }
    }
    let rx_targets = target_map.clone();
    let rx_task = tokio::spawn(async move {
        let mut dedup = SeqDeduper::new(256);
        let mut buf = [0u8; 2048];
        while !rx_stop.load(Ordering::Acquire) {
            let (n, src) = match rx_sock.recv_from(&mut buf).await {
                Ok(pair) => pair,
                Err(ref err) if crate::net_iface::is_transient_udp_recv_error(err) => {
                    if crate::net_iface::is_network_down_udp_error(err) {
                        tokio::time::sleep(crate::net_iface::UDP_RECV_NETWORK_DOWN_BACKOFF).await;
                    }
                    continue;
                }
                Err(_) => break,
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
                    version: rx_version.clone(),
                    candidates: rx_local_cands.clone(),
                };
                let _ = rx_sock.send_to(&resp.encode(), src).await;
            } else if pkt.subtype == PUNCH_SUBTYPE_RESPONSE || pkt.subtype == PUNCH_REPLY_ACK_TYPE {
                // Only treat an explicit 0x44 subtype as ACK44; never confuse rolling packet seq == 0x44 (68) with ACK.
                let is_ack44 = pkt.subtype == PUNCH_REPLY_ACK_TYPE;
                let rtt = rx_sent
                    .lock()
                    .ok()
                    .and_then(|m| m.get(&(src, pkt.seq)).map(|t| t.elapsed()))
                    .unwrap_or(Duration::from_secs(60));
                if let Ok(mut tm) = rx_targets.lock() {
                    tm.record_reply(src, pkt.seq, rtt, is_ack44);
                    if let Some(best) = tm.best_target() {
                        if let Ok(mut guard) = rx_best.lock() {
                            *guard = Some(best);
                        }
                    }
                }
                rx_notify.notify_one();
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
                let variant = PunchVariant::from_index(sent_count);
                let nonce = if variant == PunchVariant::Challenge {
                    let c32 = generate_challenge_nonce(seq);
                    u64::from_be_bytes(c32[..8].try_into().unwrap_or([0; 8]))
                } else {
                    seq as u64
                };
                let cands = if variant == PunchVariant::Short {
                    Vec::new()
                } else {
                    local_cands.clone()
                };
                let pkt = DirectPunchPacket {
                    subtype: PUNCH_SUBTYPE_REQUEST,
                    seq,
                    room_id,
                    nonce,
                    version: PROTOCOL_VERSION.to_owned(),
                    candidates: cands,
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
    let _ = rx_task.await;
    for t in tx_tasks {
        t.abort();
    }

    if let Some((peer, rtt)) = best_hit.lock().ok().and_then(|g| *g) {
        Ok(DirectP2pLink {
            media_sock: punch_sock,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayDirection {
    Outbound,
    Inbound,
}

impl RelayDirection {
    fn header(self) -> [u8; 2] {
        match self {
            Self::Outbound => [0x00, 0x01],
            Self::Inbound => [0x01, 0x01],
        }
    }

    fn from_bytes(b: [u8; 2]) -> Option<Self> {
        match b {
            [0x00, 0x01] => Some(Self::Outbound),
            [0x01, 0x01] => Some(Self::Inbound),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayTlv {
    pub tag: u16,
    pub value: Vec<u8>,
}

/// Plaintext TLV relay frame (`7088`):
/// `dir (2B: 00 01 out / 01 01 in) | len (u16 BE) | 0x2112A442 (4B BE) | stream_id (16B) | TLV*`
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelayFrame {
    pub direction: RelayDirection,
    pub stream_id: [u8; STREAM_ID_LEN],
    pub tlvs: Vec<RelayTlv>,
}

impl RelayFrame {
    pub const HEADER_LEN: usize = 2 + 2 + 4 + STREAM_ID_LEN;

    pub fn encode(&self) -> Vec<u8> {
        let tlv_bytes: usize = self.tlvs.iter().map(|t| 4 + t.value.len()).sum();
        let body_len = (4 + STREAM_ID_LEN + tlv_bytes).min(u16::MAX as usize) as u16;
        let mut out = Vec::with_capacity(Self::HEADER_LEN + tlv_bytes);
        out.extend_from_slice(&self.direction.header());
        out.extend_from_slice(&body_len.to_be_bytes());
        out.extend_from_slice(&RELAY_FRAME_MAGIC.to_be_bytes());
        out.extend_from_slice(&self.stream_id);
        for tlv in &self.tlvs {
            out.extend_from_slice(&tlv.tag.to_be_bytes());
            out.extend_from_slice(&(tlv.value.len().min(u16::MAX as usize) as u16).to_be_bytes());
            out.extend_from_slice(&tlv.value);
        }
        out
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::HEADER_LEN {
            return None;
        }
        let direction = RelayDirection::from_bytes([buf[0], buf[1]])?;
        let body_len = u16::from_be_bytes([buf[2], buf[3]]) as usize;
        if buf.len() < 4 + body_len || body_len < 4 + STREAM_ID_LEN {
            return None;
        }
        let magic = u32::from_be_bytes(buf[4..8].try_into().ok()?);
        if magic != RELAY_FRAME_MAGIC {
            return None;
        }
        let mut stream_id = [0u8; STREAM_ID_LEN];
        stream_id.copy_from_slice(&buf[8..8 + STREAM_ID_LEN]);
        let mut off = 8 + STREAM_ID_LEN;
        let end = 4 + body_len;
        let mut tlvs = Vec::new();
        while off + 4 <= end {
            let tag = u16::from_be_bytes([buf[off], buf[off + 1]]);
            let vlen = u16::from_be_bytes([buf[off + 2], buf[off + 3]]) as usize;
            off += 4;
            if off + vlen > end {
                return None;
            }
            tlvs.push(RelayTlv {
                tag,
                value: buf[off..off + vlen].to_vec(),
            });
            off += vlen;
        }
        Some(Self {
            direction,
            stream_id,
            tlvs,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportMode {
    P2p,
    Relay,
}

/// Active P2P session with an always-on relay port pool and 5s no-media seamless failover.
pub struct DirectOrRelaySession {
    mode: TransportMode,
    p2p: Option<DirectP2pLink>,
    relay_sock: Arc<UdpSocket>,
    relay_servers: Vec<SocketAddr>,
    active_relay_idx: usize,
    stream_id: [u8; STREAM_ID_LEN],
    last_p2p_rx: Instant,
    failover_timeout: Duration,
}

impl DirectOrRelaySession {
    pub fn mode(&self) -> TransportMode {
        self.mode
    }

    pub fn p2p_peer(&self) -> Option<SocketAddr> {
        self.p2p.as_ref().map(DirectP2pLink::peer)
    }

    pub fn active_relay(&self) -> SocketAddr {
        self.relay_servers[self.active_relay_idx % self.relay_servers.len()]
    }

    /// Rotates to the next relay server in the port pool (`[7088, 59053, 443, 18579]`).
    pub fn rotate_relay(&mut self) -> SocketAddr {
        if !self.relay_servers.is_empty() {
            self.active_relay_idx = (self.active_relay_idx + 1) % self.relay_servers.len();
        }
        self.active_relay()
    }

    pub fn note_p2p_rx(&mut self) {
        self.last_p2p_rx = Instant::now();
    }

    pub fn should_failover_to_relay(&self) -> bool {
        self.mode == TransportMode::P2p && self.last_p2p_rx.elapsed() >= self.failover_timeout
    }

    pub fn switch_to_relay(&mut self) {
        self.mode = TransportMode::Relay;
    }

    pub async fn send_tlvs(&self, tlvs: Vec<RelayTlv>) -> io::Result<usize> {
        let frame = RelayFrame {
            direction: RelayDirection::Outbound,
            stream_id: self.stream_id,
            tlvs,
        }
        .encode();
        match (self.mode, &self.p2p) {
            (TransportMode::P2p, Some(link)) => link.send(&frame).await,
            _ => self.relay_sock.send_to(&frame, self.active_relay()).await,
        }
    }

    pub async fn send_keepalive(&self) -> io::Result<usize> {
        let ka = RelayFrame {
            direction: RelayDirection::Outbound,
            stream_id: self.stream_id,
            tlvs: vec![RelayTlv {
                tag: 0x0008,
                value: Vec::new(),
            }],
        }
        .encode();
        match (self.mode, &self.p2p) {
            (TransportMode::P2p, Some(link)) => link.send(&ka).await,
            _ => self.relay_sock.send_to(&ka, self.active_relay()).await,
        }
    }
}

/// Attempts direct P2P hole punching while keeping the relay port pool bound;
/// falls back seamlessly to `TransportMode::Relay` if punching times out.
pub async fn establish_direct_or_relay(
    cfg: DirectPunchConfig,
    peer_candidates: Vec<SocketAddr>,
    relay_server: SocketAddr,
    stream_id: &str,
) -> io::Result<DirectOrRelaySession> {
    let mut relay_servers = vec![relay_server];
    for &port in &DEFAULT_RELAY_PORTS {
        let cand = SocketAddr::new(relay_server.ip(), port);
        if !relay_servers.contains(&cand) {
            relay_servers.push(cand);
        }
    }
    let bind_ip = match relay_server {
        SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        SocketAddr::V6(_) => IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
    };
    let relay_sock = Arc::new(bind_std_tokio_udp(SocketAddr::new(bind_ip, 0))?);
    let sid = stream_id_from_ascii(stream_id);
    match establish_direct_p2p(cfg, peer_candidates).await {
        Ok(link) => Ok(DirectOrRelaySession {
            mode: TransportMode::P2p,
            p2p: Some(link),
            relay_sock,
            relay_servers,
            active_relay_idx: 0,
            stream_id: sid,
            last_p2p_rx: Instant::now(),
            failover_timeout: DEFAULT_RELAY_FAILOVER_TIMEOUT,
        }),
        Err(_) => Ok(DirectOrRelaySession {
            mode: TransportMode::Relay,
            p2p: None,
            relay_sock,
            relay_servers,
            active_relay_idx: 0,
            stream_id: sid,
            last_p2p_rx: Instant::now(),
            failover_timeout: DEFAULT_RELAY_FAILOVER_TIMEOUT,
        }),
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

    #[test]
    fn relay_frame_and_variants_roundtrip() {
        for (i, v) in PunchVariant::ALL.iter().enumerate() {
            assert_eq!(PunchVariant::from_index(i), *v);
            assert_eq!(PunchVariant::from_u8(*v as u8), Some(*v));
        }

        let frame = RelayFrame {
            direction: RelayDirection::Outbound,
            stream_id: stream_id_from_ascii("stream_012345678"),
            tlvs: vec![
                RelayTlv {
                    tag: 0x0008,
                    value: vec![0x01, 0x02],
                },
                RelayTlv {
                    tag: 0x0020,
                    value: vec![0xaa, 0xbb, 0xcc],
                },
            ],
        };
        let encoded = frame.encode();
        assert_eq!(&encoded[4..8], &RELAY_FRAME_MAGIC.to_be_bytes());
        assert_eq!(RelayFrame::decode(&encoded).unwrap(), frame);
    }

    #[tokio::test]
    async fn bind_preferred_udp_steps_port_and_relay_failover_works() {
        let holder = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let occupied = holder.local_addr().unwrap().port();
        let stepped = bind_preferred_udp(IpAddr::V4(Ipv4Addr::LOCALHOST), occupied)
            .await
            .unwrap();
        assert_ne!(stepped.local_addr().unwrap().port(), occupied);

        let mut cfg = DirectPunchConfig::new("22890539");
        cfg.preferred_local_port = 0;
        cfg.punch_timeout = Duration::from_millis(80);
        let relay_srv: SocketAddr = "127.0.0.1:7088".parse().unwrap();
        let dead_peer: SocketAddr = "127.0.0.1:1".parse().unwrap();
        let session = establish_direct_or_relay(cfg, vec![dead_peer], relay_srv, "stream_012345678")
            .await
            .unwrap();
        assert_eq!(session.mode(), TransportMode::Relay);
        assert!(session.p2p_peer().is_none());
    }

    #[test]
    fn decode_rejects_invalid_subtype_and_inflated_cand_count() {
        let valid = DirectPunchPacket {
            subtype: PUNCH_SUBTYPE_REQUEST,
            seq: 1,
            room_id: room_id_from_ascii("room1234"),
            nonce: 42,
            version: PROTOCOL_VERSION.to_string(),
            candidates: vec![],
        };
        let mut bytes = valid.encode();
        // Corrupt subtype
        bytes[1] = 0x7f;
        assert!(DirectPunchPacket::decode(&bytes).is_none());
        // Restore subtype, inflate cand_count with no trailing bytes
        bytes[1] = PUNCH_SUBTYPE_REQUEST;
        let last = bytes.len() - 1;
        bytes[last] = 255;
        assert!(DirectPunchPacket::decode(&bytes).is_none());
    }

    #[tokio::test]
    async fn direct_punch_reuses_punched_port_and_filters_late_punch_packets() {
        let peer_sock = Arc::new(bind_std_tokio_udp("127.0.0.1:0".parse().unwrap()).unwrap());
        let peer_addr = peer_sock.local_addr().unwrap();
        let observed_src = Arc::new(Mutex::new(None));
        let observed_src_bg = observed_src.clone();
        let room = room_id_from_ascii("room9876");

        let peer_for_resp = peer_sock.clone();
        let responder = tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, src)) = peer_for_resp.recv_from(&mut buf).await {
                if let Some(pkt) = DirectPunchPacket::decode(&buf[..n]) {
                    if pkt.room_id == room && pkt.subtype == PUNCH_SUBTYPE_REQUEST {
                        *observed_src_bg.lock().unwrap() = Some(src);
                        let resp = DirectPunchPacket {
                            subtype: PUNCH_SUBTYPE_RESPONSE,
                            seq: pkt.seq,
                            room_id: room,
                            nonce: pkt.nonce,
                            version: PROTOCOL_VERSION.to_owned(),
                            candidates: vec![],
                        };
                        let _ = peer_for_resp.send_to(&resp.encode(), src).await;
                    }
                }
            }
        });

        let mut cfg = DirectPunchConfig::new("room9876");
        cfg.preferred_local_port = 0;
        cfg.punch_timeout = Duration::from_millis(500);

        let link = establish_direct_p2p(cfg, vec![peer_addr]).await.unwrap();
        responder.abort();
        let _ = responder.await;

        let punched_addr = observed_src.lock().unwrap().expect("peer observed punch");
        assert_eq!(
            link.local_addr().unwrap().port(),
            punched_addr.port(),
            "DirectP2pLink must reuse the punched UDP port instead of re-binding :0"
        );

        // Late PLDP frame + late DirectPunchPacket frame must be ignored by recv().
        let mut pldp = vec![0u8; crate::punch::PUNCH_FRAME_LEN];
        pldp[..4].copy_from_slice(&crate::punch::PUNCH_MAGIC);
        peer_sock.send_to(&pldp, punched_addr).await.unwrap();

        let late_punch = DirectPunchPacket {
            subtype: PUNCH_SUBTYPE_RESPONSE,
            seq: 9,
            room_id: room,
            nonce: 9,
            version: PROTOCOL_VERSION.to_owned(),
            candidates: vec![],
        };
        peer_sock
            .send_to(&late_punch.encode(), punched_addr)
            .await
            .unwrap();

        let media_payload = b"quic-or-media-frame";
        peer_sock
            .send_to(media_payload, punched_addr)
            .await
            .unwrap();

        let mut recv_buf = [0u8; 256];
        let (n, src) = tokio::time::timeout(Duration::from_secs(1), link.recv(&mut recv_buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(src, peer_addr);
        assert_eq!(&recv_buf[..n], media_payload);
    }
}
