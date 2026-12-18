use super::{FrameKind, PunchCrypto, PunchFrame, SocketPool};
use crate::{
    nat_probe::{refresh_anchor_port, NatKind, NatProfile, PortPoolHint, ProbeResult},
    signal_v3::{CandidateKind, SignalCandidate},
    stun::STUN_ALT_PORT,
    transport::{UdpSocketFactory, UdpSocketLike},
    Role,
};
use rand::{seq::SliceRandom, SeedableRng};
use std::{
    collections::HashSet,
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::Mutex as AsyncMutex, task::JoinHandle};

fn is_rfc1918_or_cgnat(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || (a == 100 && (64..=127).contains(&b))
}

fn campus_shared_private_block(a: std::net::Ipv4Addr, b: std::net::Ipv4Addr) -> bool {
    let [a0, a1, _, _] = a.octets();
    let [b0, b1, _, _] = b.octets();
    (a0 == 10 && b0 == 10)
        || (a0 == 172 && (16..=31).contains(&a1) && b0 == 172 && (16..=31).contains(&b1))
        || (a0 == 100 && (64..=127).contains(&a1) && b0 == 100 && (64..=127).contains(&b1))
}

fn shares_srflx_prefix24(local_srflx: &[SocketAddr], remote_cands: &[SignalCandidate]) -> bool {
    for l in local_srflx {
        if let IpAddr::V4(lip) = l.ip() {
            let l24 = u32::from(lip) & 0xFFFF_FF00;
            for r in remote_cands {
                if matches!(r.kind, CandidateKind::SrflxV4 | CandidateKind::UpnpV4) {
                    if let IpAddr::V4(rip) = r.addr.ip() {
                        if (u32::from(rip) & 0xFFFF_FF00) == l24 {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

pub(super) fn is_plausible_lan_target(
    local_lans: &[SocketAddr],
    local_srflx: &[SocketAddr],
    netmask: Option<std::net::Ipv4Addr>,
    target: &SignalCandidate,
    all_remote_cands: &[SignalCandidate],
) -> bool {
    if target.kind != CandidateKind::LanV4 {
        return false;
    }
    let IpAddr::V4(rip) = target.addr.ip() else {
        return false;
    };
    let mask = u32::from(netmask.unwrap_or(std::net::Ipv4Addr::new(255, 255, 255, 0)));
    let same_egress_24 = shares_srflx_prefix24(local_srflx, all_remote_cands);
    for l in local_lans {
        if let IpAddr::V4(lip) = l.ip() {
            let lnet = u32::from(lip) & mask;
            if (u32::from(rip) & mask) == lnet
                || campus_shared_private_block(lip, rip)
                || (same_egress_24 && is_rfc1918_or_cgnat(lip) && is_rfc1918_or_cgnat(rip))
            {
                return true;
            }
        }
    }
    false
}

pub(super) fn has_plausible_lan(
    local_lans: &[SocketAddr],
    local_srflx: &[SocketAddr],
    netmask: Option<std::net::Ipv4Addr>,
    remote_cands: &[SignalCandidate],
) -> bool {
    remote_cands
        .iter()
        .any(|r| is_plausible_lan_target(local_lans, local_srflx, netmask, r, remote_cands))
}

pub(super) fn all_v4_srflx(cands: &[SignalCandidate]) -> Vec<SocketAddr> {
    let mut filtered: Vec<&SignalCandidate> = cands
        .iter()
        .filter(|c| matches!(c.kind, CandidateKind::UpnpV4 | CandidateKind::SrflxV4))
        .collect();
    filtered.sort_by(|a, b| b.pri.cmp(&a.pri));
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for c in filtered {
        if seen.insert(c.addr) {
            out.push(c.addr);
            if out.len() >= 4 {
                break;
            }
        }
    }
    out
}

pub(super) fn compute_start_after(local_rtt: u32, peer_rtt: u32) -> u64 {
    let half = local_rtt.saturating_add(peer_rtt) / 2;
    (half as u64 + 15).clamp(15, 160)
}

pub(super) fn birthday_params(factory: &dyn UdpSocketFactory) -> (usize, usize) {
    if factory.is_simulated() {
        return (96, 1536);
    }
    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
    {
        // Keep ephemeral UDP socket count safely below macOS/iOS default RLIMIT_NOFILE (256).
        (64, 2048)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios", target_os = "macos")))]
    {
        (128, 2048)
    }
}

pub(super) fn dual_predict_socket_count(factory: &dyn UdpSocketFactory) -> usize {
    if factory.is_simulated() {
        return 24;
    }
    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
    {
        24
    }
    #[cfg(not(any(target_os = "android", target_os = "ios", target_os = "macos")))]
    {
        32
    }
}

pub(super) fn compute_dual_predict_target(
    base_addr: SocketAddr,
    delta: i16,
    n_sockets: usize,
) -> SocketAddr {
    let sign: i32 = if delta < 0 { -1 } else { 1 };
    let step = delta.unsigned_abs().max(1) as i32;
    let half = (n_sockets / 2).max(1) as i32;
    let target_port = (base_addr.port() as i32 + sign * (step * half)).clamp(1024, 65535) as u16;
    SocketAddr::new(base_addr.ip(), target_port)
}

pub(super) async fn refresh_for_kind(
    factory: &dyn UdpSocketFactory,
    probe: &ProbeResult,
) -> Option<SocketAddr> {
    let iface = probe.v4_iface.as_ref()?;
    let primary = probe.primary_stun_v4?;
    let tmp_sock = factory.bind_v4(iface.ip, 0, iface.if_index).ok()?;
    if probe.profile.v4_kind == NatKind::SymPortPreserve {
        let alt = SocketAddr::new(primary.ip(), STUN_ALT_PORT);
        let batch = crate::stun::probe_stun_batch(tmp_sock.as_ref(), &[primary, alt], &[220, 350]).await;
        return batch
            .get(1)
            .copied()
            .flatten()
            .or_else(|| batch.first().copied().flatten());
    }
    refresh_anchor_port(tmp_sock.as_ref(), primary).await
}

#[allow(clippy::too_many_arguments)]
pub(super) fn launch_sym_easy_side(
    factory: &dyn UdpSocketFactory,
    probe: &ProbeResult,
    pool: &mut SocketPool,
    tasks: &mut Vec<JoinHandle<()>>,
    targets: Vec<SocketAddr>,
    start_after_ms: u64,
    extra_sockets: usize,
    v4_ttl_lock: Arc<AsyncMutex<()>>,
    started: Instant,
    crypto: &PunchCrypto,
) {
    if targets.is_empty() {
        return;
    }
    let Some(ref iface) = probe.v4_iface else {
        return;
    };
    let extras = factory.bind_ephemeral_v4_many(iface.ip, extra_sockets, iface.if_index);
    let mut sock_handles: Vec<(usize, Arc<dyn UdpSocketLike>, bool)> = Vec::new();
    for s in extras {
        if let Ok(local) = s.local_addr() {
            let idx = pool.add(s.clone(), local);
            sock_handles.push((idx, s, false));
        }
    }
    if let Some(ref s1) = probe.v4_sock {
        sock_handles.push((0, s1.clone(), true));
    }
    let crypto = crypto.clone();
    tasks.push(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
        for wave in 0..3u64 {
            for (i, (_, sock, is_shared)) in sock_handles.iter().enumerate() {
                for (t_idx, &target) in targets.iter().enumerate() {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 1,
                        flags: u8::from(wave == 0),
                        tx_id: 10_000 + wave * 1000 + (i * targets.len() + t_idx) as u64,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    if *is_shared {
                        // Guard shared v4_sock with v4_ttl_lock so TTL warmup never races with Stage 0 or Confirm.
                        let _guard = v4_ttl_lock.lock().await;
                        if wave == 0 {
                            let _ = sock.set_ttl_v4(6);
                        }
                        let _ = sock.send_to(&frame.encode(&crypto), target).await;
                        if wave == 0 {
                            let _ = sock.set_ttl_v4(64);
                        }
                    } else {
                        if wave == 0 {
                            let _ = sock.set_ttl_v4(6);
                        } else {
                            let _ = sock.set_ttl_v4(64);
                        }
                        let _ = sock.send_to(&frame.encode(&crypto), target).await;
                        if wave == 0 {
                            let _ = sock.set_ttl_v4(64);
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(if wave == 0 { 25 } else { 180 })).await;
        }
    }));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn launch_cone_predict_sweep(
    sock: Arc<dyn UdpSocketLike>,
    anchor: SocketAddr,
    delta: i16,
    start_after_ms: u64,
    probe_count: usize,
    is_sim: bool,
    started: Instant,
    crypto: &PunchCrypto,
    tasks: &mut Vec<JoinHandle<()>>,
) {
    let ports = build_predict_ports(anchor.port(), delta, probe_count);
    let ip = anchor.ip();
    let crypto = crypto.clone();
    let batch_size = if is_sim { 8 } else { 4 };
    let pacing_ms = if is_sim { 2 } else { 3 };
    tasks.push(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
        for (i, chunk) in ports.chunks(batch_size).enumerate() {
            for (j, &port) in chunk.iter().enumerate() {
                let frame = PunchFrame {
                    kind: FrameKind::Ping,
                    stage: 1,
                    flags: 0,
                    tx_id: 20_000 + (i * batch_size + j) as u64,
                    cand_id: 0,
                    send_ts_ms: started.elapsed().as_millis() as u32,
                };
                let _ = sock
                    .send_to(&frame.encode(&crypto), SocketAddr::new(ip, port))
                    .await;
            }
            tokio::time::sleep(Duration::from_millis(pacing_ms)).await;
        }
    }));
}

fn build_predict_ports(anchor: u16, delta: i16, limit: usize) -> Vec<u16> {
    let sign: i32 = if delta < 0 { -1 } else { 1 };
    let step = delta.unsigned_abs().max(1) as i32;
    let mut ports = Vec::with_capacity(limit.min(128));
    let mut seen = HashSet::new();

    // Exact step multiples first
    for k in 1..=32i32 {
        let p = anchor as i32 + sign * step * k;
        if (1024..=65535).contains(&p) && seen.insert(p as u16) {
            ports.push(p as u16);
        }
    }
    // Dense forward window to tolerate background port steals (N+k drift)
    for offset in 1..=80i32 {
        let p = anchor as i32 + sign * offset;
        if (1024..=65535).contains(&p) && seen.insert(p as u16) {
            ports.push(p as u16);
        }
    }
    // Small backward window in case of slight reorder
    for offset in 1..=12i32 {
        let p = anchor as i32 - sign * offset;
        if (1024..=65535).contains(&p) && seen.insert(p as u16) {
            ports.push(p as u16);
        }
    }
    ports.truncate(limit);
    ports
}

/// EasyTier-inspired bilateral multi-socket convergence for `SymEasy <-> SymEasy`.
/// Both peers bind `N` ephemeral UDP sockets into `SocketPool` and repeatedly send 2 Ping
/// packets every 100ms from all `N` sockets to the peer's single agreed convergence port
/// `target_port = base_port + sign * (step * (N / 2))`. This is 100% immune to clock skew
/// and strongly absorbs ±16~20 background port drift.
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_dual_predict_side(
    factory: &dyn UdpSocketFactory,
    probe: &ProbeResult,
    pool: &mut SocketPool,
    tasks: &mut Vec<JoinHandle<()>>,
    peer_target: SocketAddr,
    n_sockets: usize,
    start_after_ms: u64,
    started: Instant,
    crypto: &PunchCrypto,
) {
    let Some(ref iface) = probe.v4_iface else {
        return;
    };
    let is_sim = factory.is_simulated();
    let count = n_sockets.clamp(8, 64);
    let sockets = factory.bind_ephemeral_v4_many(iface.ip, count, iface.if_index);
    let mut sock_handles: Vec<(usize, Arc<dyn UdpSocketLike>)> = Vec::with_capacity(sockets.len());
    for s in sockets {
        if let Ok(local) = s.local_addr() {
            let idx = pool.add(s.clone(), local);
            sock_handles.push((idx, s));
        }
    }
    if sock_handles.is_empty() {
        return;
    }
    let crypto = crypto.clone();
    let total_ms: u64 = if is_sim { 2000 } else { 3500 };
    let interval_ms: u64 = 100;
    let rounds = (total_ms / interval_ms).max(1);
    tasks.push(tokio::spawn(async move {
        if start_after_ms > 0 {
            tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
        }
        let mut tx = 30_000u64;
        for round in 0..rounds {
            let tick_start = tokio::time::Instant::now();
            for (_, sock) in &sock_handles {
                for _ in 0..2 {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 1,
                        flags: 0,
                        tx_id: tx,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    tx += 1;
                    let _ = sock.send_to(&frame.encode(&crypto), peer_target).await;
                }
            }
            if round + 1 < rounds {
                let next_tick = tick_start + Duration::from_millis(interval_ms);
                tokio::time::sleep_until(next_tick).await;
            }
        }
    }));
}

#[allow(clippy::too_many_arguments)]
pub(super) fn launch_birthday_side(
    role: Role,
    factory: &dyn UdpSocketFactory,
    probe: &ProbeResult,
    remote_nat: &NatProfile,
    peer_srflx_list: Vec<SocketAddr>,
    start_after_ms: u64,
    spray_sockets: usize,
    probe_count: usize,
    pool: &mut SocketPool,
    tasks: &mut Vec<JoinHandle<()>>,
    started: Instant,
    crypto: &PunchCrypto,
) {
    let Some(&target) = peer_srflx_list.first() else {
        return;
    };
    let is_sim = factory.is_simulated();
    let local_sym = probe.profile.v4_kind.is_symmetric();
    let remote_sym = remote_nat.v4_kind.is_symmetric();
    let local_easy = probe.profile.v4_kind.is_easy_sym();
    let remote_easy = remote_nat.v4_kind.is_easy_sym();
    let local_hard = probe.profile.v4_kind.is_hard_sym();
    let remote_hard = remote_nat.v4_kind.is_hard_sym();
    let local_multi_or_unknown = matches!(probe.profile.v4_kind, NatKind::MultiWan | NatKind::Unknown);
    let remote_multi_or_unknown = matches!(remote_nat.v4_kind, NatKind::MultiWan | NatKind::Unknown);

    // Bilateral SymHard <-> SymHard:
    // Both sides run a controlled, smoothly paced multi-socket interleaved spray across
    // stratified random ports + a per-user CGNAT port-block neighborhood around peer's STUN port,
    // instead of firing all sockets at a single static STUN port.
    if local_hard && remote_hard {
        let Some(ref iface) = probe.v4_iface else {
            return;
        };
        let n_socks = spray_sockets.min(if is_sim { 64 } else { 48 });
        if n_socks == 0 {
            return;
        }
        let ports_per_sock: usize = 64;
        let sockets = factory.bind_ephemeral_v4_many(iface.ip, n_socks, iface.if_index);
        let mut hard_entries = Vec::with_capacity(sockets.len());
        for s in sockets {
            if let Ok(local) = s.local_addr() {
                let idx = pool.add(s.clone(), local);
                hard_entries.push((idx, s));
            }
        }
        if hard_entries.is_empty() {
            return;
        }
        let total_ports = hard_entries.len() * ports_per_sock;
        let spray_ports = build_hard_peer_ports(target.port(), remote_nat.v4_port_hint, total_ports);
        let target_ips: Vec<IpAddr> = {
            let mut ips = Vec::new();
            let mut seen = HashSet::new();
            for addr in &peer_srflx_list {
                if seen.insert(addr.ip()) {
                    ips.push(addr.ip());
                }
            }
            ips
        };
        let crypto = crypto.clone();
        let batch_size = 16usize;
        let pacing_ms = if is_sim { 1 } else { 6 };
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            let n_entries = hard_entries.len();
            let mut sent_in_batch = 0usize;
            let mut tx = 40_000u64;
            for round in 0..ports_per_sock {
                for (s_idx, (_, sock)) in hard_entries.iter().enumerate() {
                    let port_idx = (round * n_entries + s_idx) % spray_ports.len();
                    let dport = spray_ports[port_idx];
                    let dip = target_ips[(s_idx + round) % target_ips.len()];
                    let dst = SocketAddr::new(dip, dport);
                    if round == 0 {
                        let _ = sock.set_ttl_v4(6);
                        let warm = PunchFrame {
                            kind: FrameKind::Ping,
                            stage: 2,
                            flags: 1,
                            tx_id: tx,
                            cand_id: 0,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        tx += 1;
                        let _ = sock.send_to(&warm.encode(&crypto), dst).await;
                        let _ = sock.set_ttl_v4(64);
                        sent_in_batch += 1;
                        if sent_in_batch >= batch_size {
                            sent_in_batch = 0;
                            tokio::time::sleep(Duration::from_millis(pacing_ms)).await;
                        }
                    }
                    let real = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 0,
                        tx_id: tx,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    tx += 1;
                    let _ = sock.send_to(&real.encode(&crypto), dst).await;
                    sent_in_batch += 1;
                    if sent_in_batch >= batch_size {
                        sent_in_batch = 0;
                        tokio::time::sleep(Duration::from_millis(pacing_ms)).await;
                    }
                }
            }
            // Staggered keepalive re-ping passes over early mappings to survive packet loss and skew
            let re_ping_waits_ms: &[u64] = if is_sim { &[180, 420] } else { &[250, 600, 1100] };
            for &wait_ms in re_ping_waits_ms {
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                let keepalive_rounds = ports_per_sock.min(4);
                for round in 0..keepalive_rounds {
                    for (s_idx, (_, sock)) in hard_entries.iter().enumerate() {
                        let port_idx = (round * n_entries + s_idx) % spray_ports.len();
                        let dport = spray_ports[port_idx];
                        let dip = target_ips[(s_idx + round) % target_ips.len()];
                        let frame = PunchFrame {
                            kind: FrameKind::Ping,
                            stage: 2,
                            flags: 0,
                            tx_id: tx,
                            cand_id: 0,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        tx += 1;
                        let _ = sock.send_to(&frame.encode(&crypto), SocketAddr::new(dip, dport)).await;
                        sent_in_batch += 1;
                        if sent_in_batch >= batch_size {
                            sent_in_batch = 0;
                            tokio::time::sleep(Duration::from_millis(pacing_ms)).await;
                        }
                    }
                }
            }
        }));
        return;
    }

    // Determine role in asymmetric birthday attack:
    // - Hard (symmetric) opens N sockets and fires to Easy's stable (or predicted) ports.
    // - Easy opens 1 socket and sprays M stratified random ports on Hard.
    // - If one side is SymHard and the other is EasySym, SymHard MUST act as hard (multi-socket)
    //   targeting EasySym's predicted delta ports, while EasySym sprays from 1 socket.
    // - If one side is MultiWan/Unknown and the other is Cone/Open, MultiWan/Unknown acts as hard.
    // - If both are the same class, Host acts as hard.
    let act_as_hard = if local_sym && !remote_sym {
        true
    } else if !local_sym && remote_sym {
        false
    } else if !local_easy && remote_easy {
        true
    } else if local_easy && !remote_easy {
        false
    } else if local_multi_or_unknown && !remote_multi_or_unknown {
        true
    } else if !local_multi_or_unknown && remote_multi_or_unknown {
        false
    } else {
        role == Role::Host
    };

    if act_as_hard {
        let Some(ref iface) = probe.v4_iface else {
            return;
        };
        let n = compute_hard_socket_count(
            spray_sockets,
            local_sym,
            remote_sym,
            local_easy,
            remote_easy,
            is_sim,
        );
        if n == 0 {
            return;
        }
        let target_addrs = build_hard_target_addrs(target, peer_srflx_list, remote_nat);
        let sockets = factory.bind_ephemeral_v4_many(iface.ip, n, iface.if_index);
        let mut hard_entries = Vec::with_capacity(sockets.len());
        for s in sockets {
            if let Ok(local) = s.local_addr() {
                let idx = pool.add(s.clone(), local);
                hard_entries.push((idx, s));
            }
        }
        let crypto = crypto.clone();
        let pkts_per_dst: usize = if target_addrs.len() <= 4 { 2 } else { 1 };
        let keepalive_interval_ms: u64 = 220;
        // Keep the persistent socket pool alive across the entire multi-round scan window (~13s).
        let keepalive_rounds: usize = if is_sim { 24 } else { 60 };
        tasks.push(tokio::spawn(async move {
            if start_after_ms > 0 {
                tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            }
            let mut tx = 40_000u64;
            let pace_start = tokio::time::Instant::now();
            let mut paced_pkts = 0u64;
            // Initial wave: TTL=6 warmup then 2 normal pings per (sock, dst) with smooth pacing (~2000 pps)
            for (_, sock) in &hard_entries {
                let _ = sock.set_ttl_v4(6);
                let warm = PunchFrame {
                    kind: FrameKind::Ping,
                    stage: 2,
                    flags: 1,
                    tx_id: tx,
                    cand_id: 0,
                    send_ts_ms: started.elapsed().as_millis() as u32,
                };
                tx += 1;
                let _ = sock.send_to(&warm.encode(&crypto), target_addrs[0]).await;
                let _ = sock.set_ttl_v4(64);
                for &dst in &target_addrs {
                    for _ in 0..pkts_per_dst {
                        let real = PunchFrame {
                            kind: FrameKind::Ping,
                            stage: 2,
                            flags: 0,
                            tx_id: tx,
                            cand_id: 0,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        tx += 1;
                        let _ = sock.send_to(&real.encode(&crypto), dst).await;
                        paced_pkts += 1;
                        if paced_pkts % 4 == 0 {
                            let target_t = pace_start + Duration::from_millis(paced_pkts / 2);
                            let now = tokio::time::Instant::now();
                            if target_t > now {
                                tokio::time::sleep_until(target_t).await;
                            }
                        }
                    }
                }
            }
            // Persistent socket pool keepalive: re-ping every 220ms (2 pkts/sock) covering the entire scan window
            let re_ping_targets: &[SocketAddr] = if target_addrs.len() > 32 {
                &target_addrs[..32]
            } else {
                &target_addrs
            };
            let ka_pkts_per_dst: usize = if re_ping_targets.len() <= 4 { 2 } else { 1 };
            for _ in 0..keepalive_rounds {
                let round_start = tokio::time::Instant::now();
                let mut round_pkts = 0u64;
                for (_, sock) in &hard_entries {
                    for &dst in re_ping_targets {
                        for _ in 0..ka_pkts_per_dst {
                            let frame = PunchFrame {
                                kind: FrameKind::Ping,
                                stage: 2,
                                flags: 0,
                                tx_id: tx,
                                cand_id: 0,
                                send_ts_ms: started.elapsed().as_millis() as u32,
                            };
                            tx += 1;
                            let _ = sock.send_to(&frame.encode(&crypto), dst).await;
                            round_pkts += 1;
                            if round_pkts % 4 == 0 {
                                let target_t = round_start + Duration::from_millis(round_pkts / 2);
                                let now = tokio::time::Instant::now();
                                if target_t > now {
                                    tokio::time::sleep_until(target_t).await;
                                }
                            }
                        }
                    }
                }
                let next_round = round_start + Duration::from_millis(keepalive_interval_ms);
                let now = tokio::time::Instant::now();
                if next_round > now {
                    tokio::time::sleep_until(next_round).await;
                }
            }
        }));
    } else {
        let Some(ref sock) = probe.v4_sock else {
            return;
        };
        let sock = sock.clone();
        let target_ips: Vec<SocketAddr> = {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            for addr in peer_srflx_list {
                if seen.insert(addr.ip()) {
                    out.push(addr);
                }
            }
            out
        };
        // Multi-round non-repeating shuffled sweep: instead of stopping after a single 2s pass
        // and sitting idle for the remaining 13s, advance continuously along a unique shuffled
        // port cursor across up to 5 rounds (up to 10,240 unique ports) with a brief 120ms
        // breather every 2048 ports so campus/ONT queues stay clean.
        let total_budget = if is_sim {
            probe_count.saturating_mul(2).clamp(1024, 4096)
        } else {
            probe_count.saturating_mul(5).clamp(2048, 12_288)
        };
        let per_ip_count = (total_budget / target_ips.len().max(1)).min(64_512);
        let mut per_ip_ports: Vec<(IpAddr, Vec<u16>)> = Vec::with_capacity(target_ips.len());
        for addr in &target_ips {
            let mut ports = build_birthday_spray_ports(addr.port(), remote_nat, per_ip_count);
            if !ports.contains(&addr.port()) {
                ports.insert(0, addr.port());
            }
            per_ip_ports.push((addr.ip(), ports));
        }
        // Interleave across all remote egress IPs (crucial for MultiWan peers)
        let max_len = per_ip_ports.iter().map(|(_, p)| p.len()).max().unwrap_or(0);
        let mut schedule: Vec<SocketAddr> = Vec::with_capacity(max_len * per_ip_ports.len());
        for idx in 0..max_len {
            for (ip, ports) in &per_ip_ports {
                if let Some(&port) = ports.get(idx) {
                    schedule.push(SocketAddr::new(*ip, port));
                }
            }
        }
        let crypto = crypto.clone();
        // Smooth 2-pass pacing: Pass 1 sends 1 pkt/port at 2 ports/ms (2000 ports/sec <= 2000 pps)
        // for 2x faster initial port discovery, followed by Pass 2 for loss tolerance.
        tasks.push(tokio::spawn(async move {
            if start_after_ms > 0 {
                tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            }
            let mut tx = 60_000u64;
            for _pass in 0..2 {
                let mut pace_start = tokio::time::Instant::now();
                let mut wave_idx = 0usize;
                for &dst in &schedule {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 0,
                        tx_id: tx,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    tx += 1;
                    let _ = sock.send_to(&frame.encode(&crypto), dst).await;
                    wave_idx += 1;
                    if wave_idx % 2048 == 0 {
                        tokio::time::sleep(Duration::from_millis(if is_sim { 30 } else { 100 }))
                            .await;
                        pace_start = tokio::time::Instant::now();
                        wave_idx = 0;
                    } else if wave_idx % 2 == 0 {
                        let target_t = pace_start + Duration::from_millis((wave_idx / 2) as u64);
                        let now = tokio::time::Instant::now();
                        if target_t > now {
                            tokio::time::sleep_until(target_t).await;
                        }
                    }
                }
            }
        }));
    }
}

/// Build target port list for bilateral `SymHard <-> SymHard` spray.
/// Prioritizes two shuffled passes over the 1024-port aligned CGNAT block containing
/// `anchor_port` (so multiple sockets probe each port in typical campus/ISP per-user port
/// blocks), then fills the remaining budget with stratified random ports across `hint`.
fn build_hard_peer_ports(anchor_port: u16, hint: PortPoolHint, count: usize) -> Vec<u16> {
    let count = count.max(1).min(64_512);
    let mut rng = rand::rngs::StdRng::from_entropy();
    let mut ports = Vec::with_capacity(count);

    let block_lo = (anchor_port & !0x03FF).max(1024);
    let block_hi = block_lo.saturating_add(1023);
    let block_budget = (count * 2) / 3;
    let mut block: Vec<u16> = (block_lo..=block_hi).collect();
    for _ in 0..2 {
        block.shuffle(&mut rng);
        for &p in &block {
            if ports.len() >= block_budget {
                break;
            }
            ports.push(p);
        }
        if ports.len() >= block_budget {
            break;
        }
    }

    let remaining = count.saturating_sub(ports.len());
    if remaining > 0 {
        ports.extend(stratified_random_ports(hint, remaining));
    }
    ports
}

/// Build the target port list for the spraying side of a birthday punch.
/// When the remote side is a predictable symmetric NAT (`SymEasyInc` / `SymEasyDec` /
/// `SymPortPreserve`), prepend ports predicted from its STUN anchor and measured delta
/// before filling the remainder with stratified random ports.
pub(super) fn build_birthday_spray_ports(
    anchor_port: u16,
    remote_nat: &NatProfile,
    random_count: usize,
) -> Vec<u16> {
    let mut ports = Vec::new();
    let mut seen = HashSet::new();
    let mut predict_window = Vec::new();
    let mut push_predict = |p: i32| {
        if (1024..=65535).contains(&p) {
            let port = p as u16;
            if seen.insert(port) {
                predict_window.push(port);
            }
        }
    };

    if remote_nat.v4_kind.is_easy_sym() {
        let anchor = anchor_port as i32;
        let delta = (remote_nat.v4_delta.unsigned_abs() as i32).clamp(1, 64);
        match remote_nat.v4_kind {
            NatKind::SymEasyInc => {
                for k in 0..=300 {
                    push_predict(anchor + k * delta);
                }
                for j in -16..=64 {
                    push_predict(anchor + j);
                }
            }
            NatKind::SymEasyDec => {
                for k in 0..=300 {
                    push_predict(anchor - k * delta);
                }
                for j in -64..=16 {
                    push_predict(anchor + j);
                }
            }
            NatKind::SymPortPreserve => {
                for j in -64..=64 {
                    push_predict(anchor + j);
                }
            }
            _ => {}
        }
        // Scan SymEasy predicted window x2 passes before transitioning seamlessly
        // into non-repeating stratified random ports.
        ports.extend_from_slice(&predict_window);
        ports.extend_from_slice(&predict_window);
    } else if anchor_port >= 1024 {
        // For SymHard / MultiWan / Unknown / hidden-sym Cone:
        // 1) Immediate neighborhood around STUN anchor (±32 ports, ~65ms) catches port-drifting
        //    MultiWan or mildly shifting NATs almost instantly.
        let anchor = anchor_port as i32;
        push_predict(anchor);
        for offset in 1..=32i32 {
            push_predict(anchor + offset);
            push_predict(anchor - offset);
        }
        ports.extend_from_slice(&predict_window);

        // 2) Shuffled 1024-port aligned CGNAT Port Block Allocation (PBA) block around anchor
        //    (~1s) catches carrier/campus per-user PBA blocks before full-range birthday spray.
        let mut rng = rand::rngs::StdRng::from_entropy();
        let block_lo = (anchor_port & !0x03FF).max(1024);
        let block_hi = block_lo.saturating_add(1023);
        let mut block: Vec<u16> = (block_lo..=block_hi)
            .filter(|p| seen.insert(*p))
            .collect();
        block.shuffle(&mut rng);
        ports.extend(block);
    }

    for port in stratified_random_ports(remote_nat.v4_port_hint, random_count) {
        if seen.insert(port) {
            ports.push(port);
        }
    }
    if ports.is_empty() {
        ports.push(anchor_port.max(1024));
    }
    ports
}

/// Computes the ephemeral socket count for the multi-socket ("hard") side of an
/// asymmetric birthday punch, strictly enforcing `spray_sockets` as the upper
/// bound so mobile/macOS FD budgets (e.g. 64 under default RLIMIT_NOFILE=256)
/// are never exceeded.
pub(super) fn compute_hard_socket_count(
    spray_sockets: usize,
    local_sym: bool,
    remote_sym: bool,
    local_easy: bool,
    remote_easy: bool,
    is_sim: bool,
) -> usize {
    if spray_sockets == 0 {
        return 0;
    }
    let desired = if local_sym && remote_sym {
        if !local_easy && remote_easy {
            if is_sim { 64 } else { 96 }
        } else {
            (spray_sockets / 2).max(1)
        }
    } else {
        spray_sockets
    };
    desired.min(spray_sockets)
}

/// Builds the non-empty target address list for the hard side of an asymmetric
/// birthday punch. When the remote NAT is `SymEasy*` and all predicted ports
/// fall outside `1024..=65535` (for example `SymEasyDec` from a privileged
/// anchor port), falls back to `[target]` so callers never receive an empty list.
pub(super) fn build_hard_target_addrs(
    target: SocketAddr,
    peer_srflx_list: Vec<SocketAddr>,
    remote_nat: &NatProfile,
) -> Vec<SocketAddr> {
    if remote_nat.v4_kind.is_easy_sym() {
        let anchor = target.port() as i32;
        let delta = (remote_nat.v4_delta.unsigned_abs() as i32).clamp(1, 64);
        let count = 192i32;
        let mut addrs = Vec::with_capacity(count as usize);
        for k in 0..count {
            let p = match remote_nat.v4_kind {
                NatKind::SymEasyDec => anchor - k * delta,
                _ => anchor + k * delta,
            };
            if (1024..=65535).contains(&p) {
                addrs.push(SocketAddr::new(target.ip(), p as u16));
            }
        }
        if addrs.is_empty() {
            addrs.push(target);
        }
        addrs
    } else if peer_srflx_list.is_empty() {
        vec![target]
    } else {
        peer_srflx_list
    }
}

pub fn stratified_random_ports(hint: PortPoolHint, count: usize) -> Vec<u16> {
    let count = count.min(64_512);
    let mut rng = rand::rngs::StdRng::from_entropy();
    let (primary_start, primary_end, primary_ratio, primary_weight): (u16, u16, usize, usize) =
        match hint {
            PortPoolHint::Iana49k => (49152, 65535, (count * 80) / 100, 4),
            PortPoolHint::High32k => (32768, 65535, (count * 80) / 100, 4),
            PortPoolHint::Full => (32768, 65535, (count * 60) / 100, 3),
        };

    let mut primary_pool: Vec<u16> = (primary_start..=primary_end).collect();
    primary_pool.shuffle(&mut rng);
    let primary: Vec<u16> = primary_pool.into_iter().take(primary_ratio).collect();

    let rest_target = count.saturating_sub(primary.len());
    let mut rest_pool: Vec<u16> = (1024..primary_start).collect();
    rest_pool.shuffle(&mut rng);
    let rest: Vec<u16> = rest_pool.into_iter().take(rest_target).collect();

    // Interleave primary (high) and rest (low) pools so peers with low-range NAT ports
    // are probed within the first 1-2s instead of waiting until all high ports finish.
    let mut chosen = Vec::with_capacity(primary.len() + rest.len());
    let mut p_it = primary.into_iter();
    let mut r_it = rest.into_iter();
    let rest_weight = if primary_weight == 3 { 2 } else { 1 };
    while chosen.len() < count {
        let mut progressed = false;
        for _ in 0..primary_weight {
            if let Some(p) = p_it.next() {
                chosen.push(p);
                progressed = true;
            } else {
                break;
            }
        }
        for _ in 0..rest_weight {
            if let Some(r) = r_it.next() {
                chosen.push(r);
                progressed = true;
            } else {
                break;
            }
        }
        if !progressed {
            break;
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    fn sample_nat(kind: NatKind, delta: i16) -> NatProfile {
        NatProfile {
            v4_kind: kind,
            v4_delta: delta,
            v4_port_hint: PortPoolHint::High32k,
            v6_reachable: false,
            upnp_mapped: false,
            v4_anchor: None,
        }
    }

    #[test]
    fn hard_socket_count_respects_mobile_macos_budget() {
        // Mobile / macOS budget = 64: must never exceed 64 in any branch.
        assert_eq!(compute_hard_socket_count(64, true, true, false, true, false), 64);
        assert_eq!(compute_hard_socket_count(64, true, true, false, true, true), 64);
        assert_eq!(compute_hard_socket_count(64, true, true, false, false, false), 32);
        assert_eq!(compute_hard_socket_count(64, true, false, false, false, false), 64);

        // Tight custom budget = 24: must never exceed 24 even in sim or sym-sym.
        assert_eq!(compute_hard_socket_count(24, true, true, false, true, true), 24);
        assert_eq!(compute_hard_socket_count(24, true, true, false, false, false), 12);
        assert_eq!(compute_hard_socket_count(0, true, true, false, true, false), 0);

        // Desktop budget = 128: caps SymHard->SymEasy at 96 (64 in sim) and halves sym-sym to 64.
        assert_eq!(compute_hard_socket_count(128, true, true, false, true, false), 96);
        assert_eq!(compute_hard_socket_count(128, true, true, false, true, true), 64);
        assert_eq!(compute_hard_socket_count(128, true, true, false, false, false), 64);
    }

    #[test]
    fn hard_target_addrs_is_never_empty_on_out_of_range_easy_sym() {
        let low_target = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)), 500);
        let dec_nat = sample_nat(NatKind::SymEasyDec, 4);
        let addrs = build_hard_target_addrs(low_target, vec![low_target], &dec_nat);
        assert_eq!(addrs, vec![low_target]);

        let high_target = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)), 65535);
        let inc_nat = sample_nat(NatKind::SymEasyInc, 10);
        let addrs = build_hard_target_addrs(high_target, vec![high_target], &inc_nat);
        assert_eq!(addrs, vec![high_target]);

        // Non-easy fallback with empty peer_srflx_list still guarantees non-empty.
        let cone_nat = sample_nat(NatKind::Cone, 0);
        let addrs = build_hard_target_addrs(low_target, Vec::new(), &cone_nat);
        assert_eq!(addrs, vec![low_target]);
    }

    #[test]
    fn birthday_spray_ports_prioritizes_anchor_neighborhood_and_pba_block_for_sym_hard() {
        let mut sym_hard = sample_nat(NatKind::SymHard, 0);
        sym_hard.v4_port_hint = PortPoolHint::Full;
        let anchor: u16 = 41_500;
        let ports = build_birthday_spray_ports(anchor, &sym_hard, 2048);

        // First 65 ports must cover anchor and ±32 neighborhood.
        assert_eq!(ports[0], anchor);
        let near: HashSet<u16> = ports[..65].iter().copied().collect();
        for offset in -32i32..=32 {
            assert!(near.contains(&((anchor as i32 + offset) as u16)));
        }

        // First 1024 ports must completely cover the aligned 1024-port PBA block [40960..=41983].
        let block_lo = anchor & !0x03FF;
        let block_hi = block_lo + 1023;
        let prefix: HashSet<u16> = ports[..1024].iter().copied().collect();
        for p in block_lo..=block_hi {
            assert!(prefix.contains(&p), "missing PBA port {p} in first 1024 spray ports");
        }

        // All ports must be unique.
        let unique: HashSet<u16> = ports.iter().copied().collect();
        assert_eq!(unique.len(), ports.len());
    }

    #[test]
    fn stratified_random_ports_interleaves_high_and_low_pools() {
        let ports = stratified_random_ports(PortPoolHint::Full, 2000);
        assert_eq!(ports.len(), 2000);
        let first_100 = &ports[..100];
        let high_count = first_100.iter().filter(|&&p| p >= 32768).count();
        let low_count = first_100.iter().filter(|&&p| p < 32768).count();
        assert!(high_count >= 50 && low_count >= 30, "expected interleaved high/low in first 100: high={high_count}, low={low_count}");
    }
}
