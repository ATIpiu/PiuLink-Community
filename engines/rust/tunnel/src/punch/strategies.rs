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
use tokio::task::JoinHandle;

pub(super) fn has_plausible_lan(
    local_lans: &[SocketAddr],
    netmask: Option<std::net::Ipv4Addr>,
    remote_cands: &[SignalCandidate],
) -> bool {
    let mask = u32::from(netmask.unwrap_or(std::net::Ipv4Addr::new(255, 255, 255, 0)));
    for l in local_lans {
        if let IpAddr::V4(lip) = l.ip() {
            let lnet = u32::from(lip) & mask;
            for r in remote_cands {
                if r.kind == CandidateKind::LanV4 {
                    if let IpAddr::V4(rip) = r.addr.ip() {
                        if (u32::from(rip) & mask) == lnet {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

pub(super) fn best_v4_srflx(cands: &[SignalCandidate]) -> Option<SocketAddr> {
    cands
        .iter()
        .filter(|c| matches!(c.kind, CandidateKind::UpnpV4 | CandidateKind::SrflxV4))
        .max_by_key(|c| c.pri)
        .map(|c| c.addr)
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
        (64, 512)
    }
    #[cfg(not(any(target_os = "android", target_os = "ios", target_os = "macos")))]
    {
        (256, 512)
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
    target: SocketAddr,
    start_after_ms: u64,
    extra_sockets: usize,
    started: Instant,
    crypto: &PunchCrypto,
) {
    let Some(ref iface) = probe.v4_iface else {
        return;
    };
    let extras = factory.bind_ephemeral_v4_many(iface.ip, extra_sockets, iface.if_index);
    let mut sock_handles = Vec::new();
    for s in extras {
        if let Ok(local) = s.local_addr() {
            let idx = pool.add(s.clone(), local);
            sock_handles.push((idx, s));
        }
    }
    if let Some(ref s1) = probe.v4_sock {
        sock_handles.push((0, s1.clone()));
    }
    let crypto = crypto.clone();
    tasks.push(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
        for wave in 0..3u64 {
            for (i, (_, sock)) in sock_handles.iter().enumerate() {
                if wave == 0 {
                    let _ = sock.set_ttl_v4(3);
                } else {
                    let _ = sock.set_ttl_v4(64);
                }
                let frame = PunchFrame {
                    kind: FrameKind::Ping,
                    stage: 1,
                    flags: u8::from(wave == 0),
                    tx_id: 10_000 + wave * 100 + i as u64,
                    cand_id: 0,
                    send_ts_ms: started.elapsed().as_millis() as u32,
                };
                let _ = sock.send_to(&frame.encode(&crypto), target).await;
                if wave == 0 {
                    // Restore normal TTL immediately so shared v4_sock never sends regular probes at TTL=3.
                    let _ = sock.set_ttl_v4(64);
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
    peer_srflx: Option<SocketAddr>,
    start_after_ms: u64,
    spray_sockets: usize,
    probe_count: usize,
    pool: &mut SocketPool,
    tasks: &mut Vec<JoinHandle<()>>,
    started: Instant,
    crypto: &PunchCrypto,
) {
    let Some(target) = peer_srflx else { return };
    let local_sym = probe.profile.v4_kind.is_symmetric();
    let remote_sym = remote_nat.v4_kind.is_symmetric();

    // Determine role in birthday attack:
    // - Hard (symmetric) opens N sockets and fires to Easy's stable port.
    // - Easy opens 1 socket and sprays M stratified random ports on Hard.
    // - If both are Hard (or neither classified clearly), Source takes spray or both open N/2 sockets.
    let act_as_hard = if local_sym && !remote_sym {
        true
    } else if !local_sym && remote_sym {
        false
    } else {
        role == Role::Host
    };

    if act_as_hard {
        let Some(ref iface) = probe.v4_iface else {
            return;
        };
        let n = if local_sym && remote_sym {
            (spray_sockets / 2).max(64)
        } else {
            spray_sockets
        };
        let sockets = factory.bind_ephemeral_v4_many(iface.ip, n, iface.if_index);
        let mut hard_entries = Vec::with_capacity(sockets.len());
        for s in sockets {
            if let Ok(local) = s.local_addr() {
                let idx = pool.add(s.clone(), local);
                hard_entries.push((idx, s));
            }
        }
        let crypto = crypto.clone();
        let is_sim = factory.is_simulated();
        let wave_gap_ms = if is_sim { 10 } else { 20 };
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            let wave_size = (hard_entries.len() / 4).max(16);
            // Wave 1: TTL=3 warmup then normal TTL
            for (w_idx, chunk) in hard_entries.chunks(wave_size).enumerate() {
                for (i, (_, sock)) in chunk.iter().enumerate() {
                    let _ = sock.set_ttl_v4(3);
                    let warm = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 1,
                        tx_id: 40_000 + (w_idx * wave_size + i) as u64,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    let _ = sock.send_to(&warm.encode(&crypto), target).await;
                    let _ = sock.set_ttl_v4(64);
                    let real = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 0,
                        tx_id: 45_000 + (w_idx * wave_size + i) as u64,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    let _ = sock.send_to(&real.encode(&crypto), target).await;
                }
                tokio::time::sleep(Duration::from_millis(wave_gap_ms)).await;
            }
            // Staggered keepalive re-ping passes overlapping Easy's scan window
            let re_ping_waits_ms: &[u64] = if is_sim { &[110, 150, 220] } else { &[160, 260, 480] };
            let batch_pause_ms = if is_sim { 5 } else { 10 };
            for (pass_idx, &wait_ms) in re_ping_waits_ms.iter().enumerate() {
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                for (i, (_, sock)) in hard_entries.iter().enumerate() {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 0,
                        tx_id: 50_000 + (pass_idx as u64) * 1000 + i as u64,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    let _ = sock.send_to(&frame.encode(&crypto), target).await;
                    if i % 64 == 63 {
                        tokio::time::sleep(Duration::from_millis(batch_pause_ms)).await;
                    }
                }
            }
        }));
    } else {
        let Some(ref sock) = probe.v4_sock else {
            return;
        };
        let sock = sock.clone();
        let ports = stratified_random_ports(
            remote_nat.v4_port_hint,
            probe_count.saturating_add(256).min(64_512),
        );
        let ip = target.ip();
        let crypto = crypto.clone();
        let batch_size = if factory.is_simulated() { 8 } else { 4 };
        let pacing_ms = if factory.is_simulated() { 3 } else { 10 };
        tasks.push(tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            for (i, chunk) in ports.chunks(batch_size).enumerate() {
                for (j, &port) in chunk.iter().enumerate() {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 2,
                        flags: 0,
                        tx_id: 60_000 + (i * batch_size + j) as u64,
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
