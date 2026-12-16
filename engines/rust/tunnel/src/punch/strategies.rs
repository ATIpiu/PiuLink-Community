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
        return (256, 512);
    }
    #[cfg(any(target_os = "android", target_os = "ios", target_os = "macos"))]
    {
        // Keep ephemeral UDP socket count safely below macOS/iOS default RLIMIT_NOFILE (256).
        (64, 2048)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios", target_os = "macos")))]
    {
        (256, 2048)
    }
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
    let pacing_ms = if is_sim { 2 } else { 8 };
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

fn build_dual_predict_ports(anchor: u16, delta: i16) -> Vec<u16> {
    let sign: i32 = if delta < 0 { -1 } else { 1 };
    let step = delta.unsigned_abs().max(1) as i32;
    let base = anchor as i32;
    let mut rng = rand::rngs::StdRng::from_entropy();
    let mut out = Vec::with_capacity(320);
    let mut seen = HashSet::new();

    // Strictly unique, drift-compensated shuffled blocks so NAT allocation advances 1:1 with index
    // while tracking ~10-15% concurrent background port-steal jitter (slope ~1.12..1.15).
    // (start_off, block_len, block_stride, num_blocks)
    let phases: &[(i32, usize, usize, usize)] = &[
        (1, 12, 12, 5),   // Phase A: offsets 1..=60 (zero gap for 0..8% drift)
        (64, 14, 16, 8),  // Phase B: slope 1.14 across offsets 64..=190
        (194, 20, 23, 6), // Phase C: slope 1.15 across offsets 194..=328
    ];

    for &(start_off, block_len, block_stride, num_blocks) in phases {
        for b in 0..num_blocks {
            let b_start = start_off + (b * block_stride) as i32;
            let mut block: Vec<i32> = (b_start..b_start + block_len as i32).collect();
            block.shuffle(&mut rng);
            for off in block {
                let p = base + sign * (off * step);
                if (1024..=65535).contains(&p) && seen.insert(p as u16) {
                    out.push(p as u16);
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn launch_dual_predict_side(
    sock: Option<Arc<dyn UdpSocketLike>>,
    peer_anchor: SocketAddr,
    peer_delta: i16,
    start_after_ms: u64,
    is_sim: bool,
    started: Instant,
    crypto: &PunchCrypto,
    tasks: &mut Vec<JoinHandle<()>>,
) {
    let Some(sock) = sock else { return };
    let ip = peer_anchor.ip();
    let ports = build_dual_predict_ports(peer_anchor.port(), peer_delta);
    let crypto = crypto.clone();
    let chunk_size = if is_sim { 2 } else { 1 };
    let pacing_ms = if is_sim { 2 } else { 4 };
    tasks.push(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
        let mut prev_window: Vec<u16> = Vec::new();
        let mut cur_window: Vec<u16> = Vec::with_capacity(12);
        let mut tx = 30_000u64;
        for chunk in ports.chunks(chunk_size) {
            for &target_port in chunk {
                let frame = PunchFrame {
                    kind: FrameKind::Ping,
                    stage: 1,
                    flags: 0,
                    tx_id: tx,
                    cand_id: 0,
                    send_ts_ms: started.elapsed().as_millis() as u32,
                };
                tx += 1;
                let _ = sock
                    .send_to(&frame.encode(&crypto), SocketAddr::new(ip, target_port))
                    .await;
                cur_window.push(target_port);
            }
            tokio::time::sleep(Duration::from_millis(pacing_ms)).await;

            // Re-ping already-allocated ports from the previous window to survive packet loss
            // and timing skew without consuming any new symmetric NAT ports.
            if cur_window.len() >= 12 {
                for rp_chunk in prev_window.chunks(4) {
                    for &rp in rp_chunk {
                        let frame = PunchFrame {
                            kind: FrameKind::Ping,
                            stage: 1,
                            flags: 0,
                            tx_id: tx,
                            cand_id: 0,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        tx += 1;
                        let _ = sock
                            .send_to(&frame.encode(&crypto), SocketAddr::new(ip, rp))
                            .await;
                    }
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
                prev_window = std::mem::take(&mut cur_window);
            }
        }
        // Final re-ping pass over tail windows
        prev_window.extend(cur_window);
        if !prev_window.is_empty() {
            tokio::time::sleep(Duration::from_millis(15)).await;
            for rp_chunk in prev_window.chunks(4) {
                for &rp in rp_chunk {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 1,
                        flags: 0,
                        tx_id: tx,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    tx += 1;
                    let _ = sock
                        .send_to(&frame.encode(&crypto), SocketAddr::new(ip, rp))
                        .await;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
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
        let n_socks = spray_sockets.min(if is_sim { 64 } else { 48 }).max(32);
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
        let n = if local_sym && remote_sym {
            if !local_easy && remote_easy {
                if is_sim { 64 } else { spray_sockets.min(96) }
            } else {
                (spray_sockets / 2).max(64)
            }
        } else {
            spray_sockets
        };
        let target_addrs: Vec<SocketAddr> = if remote_easy {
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
            addrs
        } else {
            peer_srflx_list
        };
        if target_addrs.is_empty() {
            return;
        }
        let sockets = factory.bind_ephemeral_v4_many(iface.ip, n, iface.if_index);
        let mut hard_entries = Vec::with_capacity(sockets.len());
        for s in sockets {
            if let Ok(local) = s.local_addr() {
                let idx = pool.add(s.clone(), local);
                hard_entries.push((idx, s));
            }
        }
        let crypto = crypto.clone();
        let wave_gap_ms = if is_sim { 8 } else { 20 };
        let batch_size = 16usize;
        let pacing_ms = if is_sim { 1 } else { 6 };
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            let wave_size = (hard_entries.len() / 4).max(16);
            let mut sent_in_batch = 0usize;
            // Wave 1: TTL=6 warmup (campus multi-hop friendly) then paced normal pings
            for (w_idx, chunk) in hard_entries.chunks(wave_size).enumerate() {
                for (i, (_, sock)) in chunk.iter().enumerate() {
                    let _ = sock.set_ttl_v4(6);
                    let warm = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 1,
                        tx_id: 40_000 + (w_idx * wave_size + i) as u64,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    let _ = sock.send_to(&warm.encode(&crypto), target_addrs[0]).await;
                    let _ = sock.set_ttl_v4(64);
                    for (p_idx, &dst) in target_addrs.iter().enumerate() {
                        let real = PunchFrame {
                            kind: FrameKind::Ping,
                            stage: 2,
                            flags: 0,
                            tx_id: 45_000 + ((w_idx * wave_size + i) * target_addrs.len() + p_idx) as u64,
                            cand_id: 0,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        let _ = sock.send_to(&real.encode(&crypto), dst).await;
                        sent_in_batch += 1;
                        if sent_in_batch >= batch_size {
                            sent_in_batch = 0;
                            tokio::time::sleep(Duration::from_millis(pacing_ms)).await;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(wave_gap_ms)).await;
            }
            // Multi-round staggered keepalive re-ping passes covering Easy's scan window
            let re_ping_waits_ms: &[u64] = if is_sim { &[180, 420] } else { &[250, 600, 1100] };
            let re_ping_targets: &[SocketAddr] = if target_addrs.len() > 32 {
                &target_addrs[..32]
            } else {
                &target_addrs
            };
            for (pass_idx, &wait_ms) in re_ping_waits_ms.iter().enumerate() {
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                for (i, (_, sock)) in hard_entries.iter().enumerate() {
                    for &dst in re_ping_targets {
                        let frame = PunchFrame {
                            kind: FrameKind::Ping,
                            stage: 2,
                            flags: 0,
                            tx_id: 50_000 + (pass_idx as u64) * 10_000 + i as u64,
                            cand_id: 0,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        let _ = sock.send_to(&frame.encode(&crypto), dst).await;
                        sent_in_batch += 1;
                        if sent_in_batch >= batch_size {
                            sent_in_batch = 0;
                            tokio::time::sleep(Duration::from_millis(pacing_ms)).await;
                        }
                    }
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
        let per_ip_count = (probe_count.saturating_add(256) / target_ips.len().max(1)).min(64_512);
        let mut per_ip_ports: Vec<(IpAddr, Vec<u16>)> = Vec::with_capacity(target_ips.len());
        for addr in &target_ips {
            let mut ports = build_birthday_spray_ports(addr.port(), remote_nat, per_ip_count);
            if ports.first().copied() != Some(addr.port()) {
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
        let batch_size = 16usize;
        let pacing_ms = if is_sim { 3 } else { 6 };
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            for (i, chunk) in schedule.chunks(batch_size).enumerate() {
                for (j, &dst) in chunk.iter().enumerate() {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 0,
                        tx_id: 60_000 + (i * batch_size + j) as u64,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    let _ = sock.send_to(&frame.encode(&crypto), dst).await;
                }
                tokio::time::sleep(Duration::from_millis(pacing_ms)).await;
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
    let mut push_port = |p: i32| {
        if (1024..=65535).contains(&p) {
            let port = p as u16;
            if seen.insert(port) {
                ports.push(port);
            }
        }
    };

    if remote_nat.v4_kind.is_easy_sym() {
        let anchor = anchor_port as i32;
        let delta = (remote_nat.v4_delta.unsigned_abs() as i32).clamp(1, 64);
        match remote_nat.v4_kind {
            NatKind::SymEasyInc => {
                for k in 0..=300 {
                    push_port(anchor + k * delta);
                }
                for j in -16..=64 {
                    push_port(anchor + j);
                }
            }
            NatKind::SymEasyDec => {
                for k in 0..=300 {
                    push_port(anchor - k * delta);
                }
                for j in -64..=16 {
                    push_port(anchor + j);
                }
            }
            NatKind::SymPortPreserve => {
                for j in -64..=64 {
                    push_port(anchor + j);
                }
            }
            _ => {}
        }
    }

    for port in stratified_random_ports(remote_nat.v4_port_hint, random_count) {
        if seen.insert(port) {
            ports.push(port);
        }
    }
    ports
}

pub fn stratified_random_ports(hint: PortPoolHint, count: usize) -> Vec<u16> {
    let count = count.min(64_512);
    let mut rng = rand::rngs::StdRng::from_entropy();
    let (primary_start, primary_end, primary_ratio): (u16, u16, usize) = match hint {
        PortPoolHint::Iana49k => (49152, 65535, (count * 80) / 100),
        PortPoolHint::High32k => (32768, 65535, (count * 80) / 100),
        PortPoolHint::Full => (32768, 65535, (count * 60) / 100),
    };

    let mut primary_pool: Vec<u16> = (primary_start..=primary_end).collect();
    primary_pool.shuffle(&mut rng);
    let mut chosen: Vec<u16> = primary_pool.into_iter().take(primary_ratio).collect();
    let mut seen: HashSet<u16> = chosen.iter().copied().collect();

    if chosen.len() < count {
        let mut rest: Vec<u16> = (1024..primary_start).collect();
        rest.shuffle(&mut rng);
        for p in rest {
            if chosen.len() >= count {
                break;
            }
            if seen.insert(p) {
                chosen.push(p);
            }
        }
    }
    chosen
}
