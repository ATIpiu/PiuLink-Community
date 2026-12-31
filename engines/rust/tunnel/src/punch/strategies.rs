use super::{FrameKind, PunchCrypto, PunchFrame, SocketPool};
use crate::{
    nat_probe::{
        NatKind, NatProfile, PortPoolHint, ProbeResult, SecondaryPoolAnchor,
    },
    signal_v3::{CandidateKind, SignalCandidate},
    stun::STUN_ALT_PORT,
    transport::{UdpSocketFactory, UdpSocketLike},
    Role,
};
use rand::{seq::SliceRandom, SeedableRng};
use std::{
    collections::{HashMap, HashSet},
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
    let missing_any_srflx = local_srflx.is_empty()
        || !all_remote_cands
            .iter()
            .any(|c| matches!(c.kind, CandidateKind::SrflxV4 | CandidateKind::UpnpV4));
    for l in local_lans {
        if let IpAddr::V4(lip) = l.ip() {
            let lnet = u32::from(lip) & mask;
            if (u32::from(rip) & mask) == lnet
                || campus_shared_private_block(lip, rip)
                || ((same_egress_24 || missing_any_srflx)
                    && is_rfc1918_or_cgnat(lip)
                    && is_rfc1918_or_cgnat(rip))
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
    let mut seen_ips = HashSet::new();
    let mut seen_addrs = HashSet::new();
    // Pass 1: guarantee at least one highest-priority candidate per unique IP (up to 4 IPs)
    // so multiple ports on a primary WAN IP never evict a secondary MultiWan IP.
    for c in &filtered {
        if seen_ips.insert(c.addr.ip()) && seen_addrs.insert(c.addr) {
            out.push(c.addr);
            if out.len() >= 4 {
                break;
            }
        }
    }
    // Pass 2: fill any remaining slots with additional distinct (ip, port) entries (up to 8)
    // so secondary-pool anchors on dual-pool symmetric NATs are preserved alongside MultiWan IPs.
    for c in &filtered {
        if seen_addrs.insert(c.addr) {
            out.push(c.addr);
            if out.len() >= 8 {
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

pub(super) fn birthday_params_for_os(is_simulated: bool, os: &str) -> (usize, usize) {
    if is_simulated {
        return (96, 1536);
    }
    match os {
        // Keep ephemeral UDP socket count safely below macOS/iOS default RLIMIT_NOFILE (256).
        "ios" | "macos" => (64, 2048),
        // Android's default RLIMIT_NOFILE is far higher than 256 (typically >= 1024),
        // so allow 96 sockets to reduce the SymHard->Cone asymmetry vs desktop (128).
        "android" => (96, 2048),
        _ => (128, 2048),
    }
}

pub(super) fn birthday_params(factory: &dyn UdpSocketFactory) -> (usize, usize) {
    birthday_params_for_os(factory.is_simulated(), std::env::consts::OS)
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

#[allow(dead_code)]
pub(super) fn compute_dual_predict_target(
    base_addr: SocketAddr,
    delta: i16,
    n_sockets: usize,
) -> SocketAddr {
    compute_dual_predict_target_for_pools(base_addr, delta, n_sockets, 1)
}

pub(super) fn compute_dual_predict_target_for_pools(
    base_addr: SocketAddr,
    delta: i16,
    n_sockets: usize,
    pool_count: usize,
) -> SocketAddr {
    let sign: i32 = if delta < 0 { -1 } else { 1 };
    let step = delta.unsigned_abs().max(1) as i32;
    let pools = pool_count.max(1);
    let half = (n_sockets / (2 * pools)).max(1) as i32;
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
    // Dual-pool symmetric NATs alternate pools across STUN targets; when secondary pools
    // are known, query both primary and secondary STUN so we can refresh across pools.
    if !probe.profile.v4_secondary_pools.is_empty() {
        if let Some(sec_stun) = probe.secondary_stun_v4 {
            let batch =
                crate::stun::probe_stun_batch(tmp_sock.as_ref(), &[primary, sec_stun], &[220, 350])
                    .await;
            let first = batch.first().copied().flatten();
            let second = batch.get(1).copied().flatten();
            if let (Some(a), Some(b)) = (first, second) {
                let primary_port = probe.profile.v4_anchor.map(|p| p.port());
                // Prefer the sample that belongs to the primary anchor's pool when both reply,
                // otherwise return the fresher second sample.
                if let Some(pp) = primary_port {
                    let da = crate::nat_probe::signed_port_diff(pp, a.port()).abs();
                    let db = crate::nat_probe::signed_port_diff(pp, b.port()).abs();
                    return Some(if da <= db { a } else { b });
                }
                return Some(b);
            }
            return first.or(second);
        }
    }
    crate::nat_probe::refresh_anchor_port_with_backup(
        tmp_sock.as_ref(),
        primary,
        probe.secondary_stun_v4,
    )
    .await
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
        let v4_idx = probe
            .v4_local
            .and_then(|l| {
                pool.entries
                    .iter()
                    .position(|e| e.sock.local_addr().ok() == Some(l))
            })
            .unwrap_or(0);
        sock_handles.push((v4_idx, s1.clone(), true));
    }
    let crypto = crypto.clone();
    tasks.push(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
        let waves: u64 = 6;
        for wave in 0..waves {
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
                        // Never lower IP_TTL on shared v4_sock: concurrent Pong/Confirm/ConfirmAck
                        // sends in loop_runner share this FD and could inherit TTL=3 in transit.
                        let _guard = v4_ttl_lock.lock().await;
                        let mut real_frame = frame;
                        real_frame.flags = 0;
                        let _ = sock.send_to(&real_frame.encode(&crypto), target).await;
                    } else {
                        if wave == 0 {
                            let _ = sock.set_ttl_v4(3);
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
            if wave + 1 < waves {
                tokio::time::sleep(Duration::from_millis(if wave == 0 { 25 } else { 180 })).await;
            }
        }
    }));
}

/// Reuses ephemeral IPv4 sockets already opened in `pool` (excluding `probe.v4_local`
/// and `probe.extra_v4_socks` base sockets) up to `desired`, and only binds
/// `desired.saturating_sub(reused)` additional sockets via `factory`.
pub(super) fn acquire_ephemeral_v4_sockets(
    factory: &dyn UdpSocketFactory,
    probe: &ProbeResult,
    pool: &mut SocketPool,
    desired: usize,
) -> Vec<(usize, Arc<dyn UdpSocketLike>)> {
    if desired == 0 {
        return Vec::new();
    }
    let Some(ref iface) = probe.v4_iface else {
        return Vec::new();
    };
    let mut reserved_locals: HashSet<SocketAddr> = HashSet::new();
    if let Some(v4_local) = probe.v4_local {
        reserved_locals.insert(v4_local);
    }
    for (_, extra_local) in &probe.extra_v4_socks {
        reserved_locals.insert(*extra_local);
    }

    let mut out: Vec<(usize, Arc<dyn UdpSocketLike>)> = Vec::with_capacity(desired);
    for (idx, entry) in pool.entries.iter().enumerate() {
        if out.len() >= desired {
            break;
        }
        let Ok(local) = entry.sock.local_addr() else {
            continue;
        };
        if !local.is_ipv4() || reserved_locals.contains(&local) {
            continue;
        }
        if !iface.ip.is_unspecified() && local.ip() != IpAddr::V4(iface.ip) {
            continue;
        }
        out.push((idx, entry.sock.clone()));
    }

    let need = desired.saturating_sub(out.len());
    if need > 0 {
        let fresh = factory.bind_ephemeral_v4_many(iface.ip, need, iface.if_index);
        for s in fresh {
            if let Ok(local) = s.local_addr() {
                let idx = pool.add(s.clone(), local);
                out.push((idx, s));
            }
        }
    }
    out
}

/// Builds the Stage 1 Cone predict sweep target list.
/// When `secondary_anchors` exist, splits scan budget across the primary anchor
/// (up to 128 ports) plus up to 2 secondary anchors (96 ports each), interleaved
/// round-robin so dual/tri-pool CGNAT gateways are probed early even under busy drift.
pub(super) fn build_cone_predict_targets(
    primary_anchor: SocketAddr,
    primary_delta: i16,
    secondary_anchors: &[SecondaryPoolAnchor],
    probe_count: usize,
) -> Vec<SocketAddr> {
    let mut valid_secs: Vec<&SecondaryPoolAnchor> = secondary_anchors
        .iter()
        .filter(|s| s.anchor != primary_anchor && s.anchor.port() >= 1024)
        .collect();
    // Prefer verified secondary pools (delta != 0) ahead of unknown delta == 0 seeds
    // so an unknown seed never evicts a known secondary pool out of the top-2 slots.
    valid_secs.sort_by_key(|s| u8::from(s.delta == 0));
    valid_secs.truncate(2);

    if valid_secs.is_empty() {
        return build_predict_ports(primary_anchor.port(), primary_delta, probe_count)
            .into_iter()
            .map(|p| SocketAddr::new(primary_anchor.ip(), p))
            .collect();
    }

    let primary_limit = probe_count.min(128);
    let sec_limit = 96usize;

    let mut per_pool: Vec<Vec<SocketAddr>> = Vec::with_capacity(1 + valid_secs.len());
    per_pool.push(
        build_predict_ports(primary_anchor.port(), primary_delta, primary_limit)
            .into_iter()
            .map(|p| SocketAddr::new(primary_anchor.ip(), p))
            .collect(),
    );
    for sec in valid_secs {
        let sec_ports = if sec.delta != 0 {
            build_predict_ports(sec.anchor.port(), sec.delta, sec_limit)
        } else {
            // Unknown direction: probe symmetrically (+1, -1, +2, -2, ...) around sec.anchor
            // instead of inheriting primary_delta (which would drop all opposite-sign ports).
            build_bidirectional_ports(sec.anchor.port(), sec_limit)
        };
        let mut addrs = Vec::with_capacity(sec_ports.len() + 1);
        addrs.push(sec.anchor);
        for p in sec_ports {
            let a = SocketAddr::new(sec.anchor.ip(), p);
            if a != sec.anchor {
                addrs.push(a);
            }
        }
        addrs.truncate(sec_limit);
        per_pool.push(addrs);
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let max_len = per_pool.iter().map(Vec::len).max().unwrap_or(0);
    for idx in 0..max_len {
        for list in &per_pool {
            if let Some(&addr) = list.get(idx) {
                if seen.insert(addr) {
                    out.push(addr);
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub(super) fn launch_cone_predict_sweep(
    sock: Arc<dyn UdpSocketLike>,
    anchor: SocketAddr,
    delta: i16,
    secondary_anchors: &[SecondaryPoolAnchor],
    start_after_ms: u64,
    probe_count: usize,
    is_sim: bool,
    started: Instant,
    crypto: &PunchCrypto,
    tasks: &mut Vec<JoinHandle<()>>,
) {
    let targets = build_cone_predict_targets(anchor, delta, secondary_anchors, probe_count);
    let crypto = crypto.clone();
    let batch_size = if is_sim || targets.len() > 160 { 8 } else { 4 };
    let pacing_ms = if is_sim { 2 } else { 3 };
    let second_pass_delay_ms = if is_sim { 60 } else { 220 };
    tasks.push(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
        for pass in 0..2u64 {
            if pass > 0 {
                tokio::time::sleep(Duration::from_millis(second_pass_delay_ms)).await;
            }
            let pass_start = tokio::time::Instant::now();
            for (i, chunk) in targets.chunks(batch_size).enumerate() {
                for (j, &dst) in chunk.iter().enumerate() {
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 1,
                        flags: 0,
                        tx_id: 20_000 + pass * 1000 + (i * batch_size + j) as u64,
                        cand_id: 0,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    let _ = sock.send_to(&frame.encode(&crypto), dst).await;
                }
                let next_tick = pass_start + Duration::from_millis((i as u64 + 1) * pacing_ms);
                if next_tick > tokio::time::Instant::now() {
                    tokio::time::sleep_until(next_tick).await;
                }
            }
        }
    }));
}

fn wrap_port_add(anchor: u16, offset: i32) -> u16 {
    const MIN_PORT: i32 = 1024;
    const SPAN: i32 = 65536 - MIN_PORT;
    let rel = (anchor as i32 - MIN_PORT + offset).rem_euclid(SPAN);
    (MIN_PORT + rel) as u16
}

fn build_bidirectional_ports(anchor: u16, limit: usize) -> Vec<u16> {
    let cap = limit.min(192);
    let mut ports = Vec::with_capacity(cap);
    let mut seen = HashSet::new();
    let max_offset = (cap / 2 + 2) as i32;
    for offset in 1..=max_offset {
        let p_pos = wrap_port_add(anchor, offset);
        if p_pos != anchor && seen.insert(p_pos) {
            ports.push(p_pos);
            if ports.len() >= cap {
                break;
            }
        }
        let p_neg = wrap_port_add(anchor, -offset);
        if p_neg != anchor && seen.insert(p_neg) {
            ports.push(p_neg);
            if ports.len() >= cap {
                break;
            }
        }
    }
    ports.truncate(cap);
    ports
}

fn build_predict_ports(anchor: u16, delta: i16, limit: usize) -> Vec<u16> {
    let sign: i32 = if delta < 0 { -1 } else { 1 };
    let step = delta.unsigned_abs().max(1) as i32;
    let cap = limit.min(192);
    let mut ports = Vec::with_capacity(cap);
    let mut seen = HashSet::new();

    // Exact step multiples first (wrap-aware around 1024..=65535)
    for k in 1..=32i32 {
        let p = wrap_port_add(anchor, sign * step * k);
        if p != anchor && seen.insert(p) {
            ports.push(p);
        }
    }
    // Dense forward window to tolerate background port steals (N+k drift)
    for offset in 1..=128i32 {
        let p = wrap_port_add(anchor, sign * offset);
        if p != anchor && seen.insert(p) {
            ports.push(p);
        }
    }
    // Backward window in case of slight reorder or multi-core CGNAT pool rollback
    for offset in 1..=32i32 {
        let p = wrap_port_add(anchor, -sign * offset);
        if p != anchor && seen.insert(p) {
            ports.push(p);
        }
    }
    ports.truncate(cap);
    ports
}

/// EasyTier-inspired bilateral multi-socket convergence for `SymEasy <-> SymEasy`.
/// Both peers bind `N` ephemeral UDP sockets into `SocketPool` and repeatedly send 2 Ping
/// packets every 100ms from all `N` sockets to the peer's agreed convergence port(s)
/// `target_port = base_port + sign * (step * (N / (2 * K)))`. When `peer_targets` has
/// multiple pools (e.g. a 50/50 dual-pool gateway), sockets are split round-robin across
/// pools so each socket only allocates a single NAT mapping while covering every pool.
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_dual_predict_side(
    factory: &dyn UdpSocketFactory,
    probe: &ProbeResult,
    pool: &mut SocketPool,
    tasks: &mut Vec<JoinHandle<()>>,
    peer_targets: Vec<SocketAddr>,
    n_sockets: usize,
    start_after_ms: u64,
    started: Instant,
    crypto: &PunchCrypto,
) {
    if peer_targets.is_empty() {
        return;
    }
    if probe.v4_iface.is_none() {
        return;
    }
    let is_sim = factory.is_simulated();
    let count = n_sockets.clamp(8, 32);
    let sock_handles = acquire_ephemeral_v4_sockets(factory, probe, pool, count);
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
        let fanout_offsets: [i32; 5] = [0, 1, -1, 2, -2];
        for round in 0..rounds {
            let tick_start = tokio::time::Instant::now();
            let round_off = if round == 0 {
                0
            } else {
                fanout_offsets[(round as usize) % fanout_offsets.len()]
            };
            for (s_idx, (_, sock)) in sock_handles.iter().enumerate() {
                let base_target = peer_targets[s_idx % peer_targets.len()];
                let peer_target = if round_off == 0 {
                    base_target
                } else {
                    SocketAddr::new(base_target.ip(), wrap_port_add(base_target.port(), round_off))
                };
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

/// Determines whether the local side acts as the multi-socket ("hard") side in an
/// asymmetric birthday punch. Shared by `loop_runner` (for StageSync timing skew)
/// and `launch_birthday_side`.
pub(super) fn is_hard_birthday_side(role: Role, local_kind: NatKind, remote_kind: NatKind) -> bool {
    let local_sym = local_kind.is_symmetric();
    let remote_sym = remote_kind.is_symmetric();
    let local_easy = local_kind.is_easy_sym();
    let remote_easy = remote_kind.is_easy_sym();
    let local_multi_or_unknown = matches!(local_kind, NatKind::MultiWan | NatKind::Unknown);
    let remote_multi_or_unknown = matches!(remote_kind, NatKind::MultiWan | NatKind::Unknown);

    if local_sym && !remote_sym {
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
    }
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
    prior_consumed_ports: i32,
    pool: &mut SocketPool,
    tasks: &mut Vec<JoinHandle<()>>,
    started: Instant,
    crypto: &PunchCrypto,
) {
    launch_birthday_side_with_opts(
        role,
        factory,
        probe,
        remote_nat,
        peer_srflx_list,
        start_after_ms,
        spray_sockets,
        probe_count,
        prior_consumed_ports,
        pool,
        tasks,
        started,
        crypto,
        false,
        false,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn launch_birthday_side_with_opts(
    role: Role,
    factory: &dyn UdpSocketFactory,
    probe: &ProbeResult,
    remote_nat: &NatProfile,
    peer_srflx_list: Vec<SocketAddr>,
    start_after_ms: u64,
    spray_sockets: usize,
    probe_count: usize,
    prior_consumed_ports: i32,
    pool: &mut SocketPool,
    tasks: &mut Vec<JoinHandle<()>>,
    started: Instant,
    crypto: &PunchCrypto,
    swap_roles: bool,
    gentle_pacing: bool,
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

    // Bilateral SymHard <-> SymHard:
    // Both sides run a controlled, smoothly paced multi-socket interleaved spray across
    // stratified random ports + a per-user CGNAT port-block neighborhood around peer's STUN port,
    // instead of firing all sockets at a single static STUN port.
    if local_hard && remote_hard {
        if probe.v4_iface.is_none() {
            return;
        }
        let (n_socks, ports_per_sock) = compute_bilateral_hard_budget(spray_sockets);
        if n_socks == 0 || ports_per_sock == 0 {
            return;
        }
        let pre_pool_len = pool.entries.len();
        let hard_entries = acquire_ephemeral_v4_sockets(factory, probe, pool, n_socks);
        if hard_entries.is_empty() {
            return;
        }
        let wave_ports = (hard_entries.len() * ports_per_sock).min(512);
        let mut hard_seed_ports: Vec<u16> = vec![target.port()];
        for sec in &remote_nat.v4_secondary_pools {
            if sec.anchor.port() >= 1024 && !hard_seed_ports.contains(&sec.anchor.port()) {
                hard_seed_ports.push(sec.anchor.port());
            }
        }
        for addr in &peer_srflx_list {
            if addr.port() >= 1024 && !hard_seed_ports.contains(&addr.port()) {
                hard_seed_ports.push(addr.port());
            }
        }
        // Generate two complementary <=512-port halves covering the full 1024-port PBA blocks
        // across primary and secondary pools while keeping Wave 1 strictly <= 512 5-tuples.
        let spray_ports =
            build_hard_peer_ports(&hard_seed_ports, remote_nat.v4_port_hint, wave_ports * 2);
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
            // Warmup wave: TTL=3 across all sockets first, staggered 20ms before TTL=64 packets
            // so local router pinholes open without reaching nearby peer NATs prematurely.
            let first_half_len = wave_ports.min(spray_ports.len()).max(1);
            for (s_idx, (pool_idx, sock)) in hard_entries.iter().enumerate() {
                if *pool_idx < pre_pool_len {
                    // Already-pooled sockets may be sending concurrent Pong/Confirm replies;
                    // never lower their IP_TTL to 3.
                    continue;
                }
                let port_idx = s_idx % first_half_len;
                let dport = spray_ports[port_idx];
                let dip = target_ips[s_idx % target_ips.len()];
                let dst = SocketAddr::new(dip, dport);
                let _ = sock.set_ttl_v4(3);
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
            tokio::time::sleep(Duration::from_millis(20)).await;
            for round in 0..ports_per_sock {
                for (s_idx, (_, sock)) in hard_entries.iter().enumerate() {
                    let port_idx = (round * n_entries + s_idx) % first_half_len;
                    let dport = spray_ports[port_idx];
                    let dip = target_ips[(s_idx + round) % target_ips.len()];
                    let dst = SocketAddr::new(dip, dport);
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
            // Staggered keepalive re-ping passes over all opened mappings (reusing the exact same
            // <= 512 5-tuples, zero new NAT entries) to survive packet loss and start-time skew.
            let re_ping_waits_ms: &[u64] = if is_sim {
                &[160, 340, 560]
            } else {
                &[250, 650, 1200]
            };
            for (pass_idx, &wait_ms) in re_ping_waits_ms.iter().enumerate() {
                tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                let use_second_half = pass_idx >= 1 && spray_ports.len() > first_half_len;
                let base_off = if use_second_half { first_half_len } else { 0 };
                let slice_len = if use_second_half {
                    spray_ports.len() - first_half_len
                } else {
                    first_half_len
                };
                let keepalive_rounds = ports_per_sock;
                for round in 0..keepalive_rounds {
                    for (s_idx, (_, sock)) in hard_entries.iter().enumerate() {
                        let port_idx = base_off + ((round * n_entries + s_idx) % slice_len);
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
    // - On Stage 3 escalation (`swap_roles`), invert the roles for asymmetric pairs so if the
    //   first direction hit anti-flood / conntrack blackholing or asymmetric filtering, the
    //   reverse direction gets a clean attempt.
    let base_hard = is_hard_birthday_side(role, probe.profile.v4_kind, remote_nat.v4_kind);
    let act_as_hard = if swap_roles { !base_hard } else { base_hard };

    if act_as_hard {
        if probe.v4_iface.is_none() {
            return;
        }
        let effective_spray = if gentle_pacing {
            spray_sockets.min(48)
        } else {
            spray_sockets
        };
        let n = compute_hard_socket_count(
            effective_spray,
            local_sym,
            remote_sym,
            local_easy,
            remote_easy,
            is_sim,
        );
        if n == 0 {
            return;
        }
        let target_addrs = build_hard_target_addrs_with_offset(
            target,
            peer_srflx_list,
            remote_nat,
            prior_consumed_ports,
        );
        let pre_pool_len = pool.entries.len();
        let hard_entries = acquire_ephemeral_v4_sockets(factory, probe, pool, n);
        if hard_entries.is_empty() {
            return;
        }
        let crypto = crypto.clone();
        let pkts_per_dst: usize = if target_addrs.len() <= 4 { 2 } else { 1 };
        let keepalive_interval_ms: u64 = if gentle_pacing { 300 } else { 220 };
        let mut warmup_ips: Vec<SocketAddr> = Vec::new();
        let mut seen_warmup = HashSet::new();
        for &addr in &target_addrs {
            if seen_warmup.insert(addr.ip()) {
                warmup_ips.push(addr);
                if warmup_ips.len() >= 4 {
                    break;
                }
            }
        }
        if warmup_ips.is_empty() {
            warmup_ips.push(target_addrs[0]);
        }
        // Keep the persistent socket pool alive across the entire multi-round scan window (~13s).
        let keepalive_rounds: usize = if is_sim { 24 } else { 60 };
        tasks.push(tokio::spawn(async move {
            if start_after_ms > 0 {
                tokio::time::sleep(Duration::from_millis(start_after_ms)).await;
            }
            let mut tx = 40_000u64;
            let pace_start = tokio::time::Instant::now();
            let mut paced_pkts = 0u64;
            // Initial wave: TTL=3 warmup across all sockets, staggered 20ms before TTL=64 real pings
            // so local router pinholes open cleanly without hitting nearby peer NATs prematurely.
            for (s_i, (pool_idx, sock)) in hard_entries.iter().enumerate() {
                if *pool_idx < pre_pool_len {
                    // Already-pooled sockets may be sending concurrent Pong/Confirm replies;
                    // never lower their IP_TTL to 3.
                    continue;
                }
                let _ = sock.set_ttl_v4(3);
                let warm = PunchFrame {
                    kind: FrameKind::Ping,
                    stage: 2,
                    flags: 1,
                    tx_id: tx,
                    cand_id: 0,
                    send_ts_ms: started.elapsed().as_millis() as u32,
                };
                tx += 1;
                let w_dst = warmup_ips[s_i % warmup_ips.len()];
                let _ = sock.send_to(&warm.encode(&crypto), w_dst).await;
                let _ = sock.set_ttl_v4(64);
                paced_pkts += 1;
                if paced_pkts % 4 == 0 {
                    let delay_ms = if gentle_pacing {
                        paced_pkts * 2
                    } else {
                        paced_pkts / 2
                    };
                    let target_t = pace_start + Duration::from_millis(delay_ms);
                    let now = tokio::time::Instant::now();
                    if target_t > now {
                        tokio::time::sleep_until(target_t).await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            let real_pace_start = tokio::time::Instant::now();
            let mut real_paced_pkts = 0u64;
            if remote_easy && target_addrs.len() > 1 {
                for &dst in &target_addrs {
                    for (_, sock) in &hard_entries {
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
                            if let Err(err) = sock.send_to(&real.encode(&crypto), dst).await {
                                if matches!(
                                    err.kind(),
                                    std::io::ErrorKind::WouldBlock
                                        | std::io::ErrorKind::OutOfMemory
                                ) {
                                    tokio::time::sleep(Duration::from_millis(5)).await;
                                    let _ = sock.send_to(&real.encode(&crypto), dst).await;
                                }
                            }
                            real_paced_pkts += 1;
                            if real_paced_pkts % 4 == 0 {
                                // Cap burst rate (~400 pps) so Windows 15.6ms timer ticks do not
                                // overflow TCPIP/WFP transmit queues (WSAENOBUFS).
                                let target_t = real_pace_start
                                    + Duration::from_millis(real_paced_pkts * 5 / 2);
                                let now = tokio::time::Instant::now();
                                if target_t > now {
                                    tokio::time::sleep_until(target_t).await;
                                }
                            }
                        }
                    }
                }
            } else {
                for (_, sock) in &hard_entries {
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
                            if let Err(err) = sock.send_to(&real.encode(&crypto), dst).await {
                                if matches!(
                                    err.kind(),
                                    std::io::ErrorKind::WouldBlock
                                        | std::io::ErrorKind::OutOfMemory
                                ) {
                                    tokio::time::sleep(Duration::from_millis(5)).await;
                                    let _ = sock.send_to(&real.encode(&crypto), dst).await;
                                }
                            }
                            real_paced_pkts += 1;
                            if real_paced_pkts % 4 == 0 {
                                // Cap burst rate (~400 pps) so Windows 15.6ms timer ticks do not
                                // overflow TCPIP/WFP transmit queues (WSAENOBUFS).
                                let target_t = real_pace_start
                                    + Duration::from_millis(real_paced_pkts * 5 / 2);
                                let now = tokio::time::Instant::now();
                                if target_t > now {
                                    tokio::time::sleep_until(target_t).await;
                                }
                            }
                        }
                    }
                }
            }
            // Persistent socket pool keepalive: re-ping every 220ms covering the entire scan window.
            // When remote is SymEasy (e.g. SymHard -> SymEasyInc), slide the 32-target window
            // forward through `target_addrs` each round so keepalives track forward delta drift
            // instead of hammering stale initial ports.
            for round in 0..keepalive_rounds {
                let re_ping_targets = select_keepalive_target_window(&target_addrs, remote_easy, round, 32);
                let ka_pkts_per_dst: usize = if re_ping_targets.len() <= 4 { 2 } else { 1 };
                let round_start = tokio::time::Instant::now();
                let mut round_pkts = 0u64;
                for (_, sock) in &hard_entries {
                    for &dst in &re_ping_targets {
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
                            if let Err(err) = sock.send_to(&frame.encode(&crypto), dst).await {
                                if matches!(
                                    err.kind(),
                                    std::io::ErrorKind::WouldBlock
                                        | std::io::ErrorKind::OutOfMemory
                                ) {
                                    tokio::time::sleep(Duration::from_millis(5)).await;
                                    let _ = sock.send_to(&frame.encode(&crypto), dst).await;
                                }
                            }
                            round_pkts += 1;
                            if round_pkts % 4 == 0 {
                                let target_t =
                                    round_start + Duration::from_millis(round_pkts * 5 / 2);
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
        let mut target_ips: Vec<SocketAddr> = Vec::new();
        let mut extra_ports_by_ip: HashMap<IpAddr, Vec<u16>> = HashMap::new();
        {
            let mut seen = HashSet::new();
            let mut push_addr = |addr: SocketAddr| {
                if seen.insert(addr.ip()) {
                    target_ips.push(addr);
                } else {
                    let list = extra_ports_by_ip.entry(addr.ip()).or_default();
                    if !list.contains(&addr.port()) {
                        list.push(addr.port());
                    }
                }
            };
            for addr in peer_srflx_list {
                push_addr(addr);
            }
            if let Some(anchor) = remote_nat.v4_anchor {
                push_addr(anchor);
            }
            for e in &remote_nat.v4_egress {
                push_addr(e.anchor);
            }
            for sec in &remote_nat.v4_secondary_pools {
                push_addr(sec.anchor);
            }
        }
        // Dual-sided 5-tuple budget for single-socket port-scan side:
        // Cap first-round burst to <= 384..512 ports and pace real-network sending at
        // 250..333 pps so a weak home ONT on the scanning side never blows its 512-entry
        // nf_conntrack table.
        let scan_budget = single_socket_scan_budget(probe_count, is_sim, gentle_pacing);
        let total_budget = scan_budget.total_budget;
        let per_ip_budgets = if remote_nat.v4_kind == NatKind::MultiWan && target_ips.len() >= 2 {
            // On MultiWan peers we don't know which ISP egress IP routes to us; split evenly.
            let even = (total_budget / target_ips.len()).max(512.min(total_budget)).min(64_512);
            vec![even; target_ips.len()]
        } else {
            allocate_ip_budgets(total_budget, target_ips.len())
        };
        let mut per_ip_ports: Vec<(IpAddr, Vec<u16>)> = Vec::with_capacity(target_ips.len());
        for (addr, ip_budget) in target_ips.iter().zip(per_ip_budgets) {
            let mut ip_nat = remote_nat.clone();
            if let Some(egress) = remote_nat.v4_egress.iter().find(|e| e.ip == addr.ip()) {
                ip_nat.v4_kind = egress.kind;
                ip_nat.v4_delta = egress.delta;
                ip_nat.v4_anchor = Some(egress.anchor);
            }
            // Keep only secondary pools belonging to this egress IP so MultiWan peers
            // never cross-pollute port pools across different public IPs.
            ip_nat
                .v4_secondary_pools
                .retain(|s| s.anchor.ip() == addr.ip());
            let anchor_port = ip_nat.v4_anchor.map(|a| a.port()).unwrap_or(addr.port());
            let mut ports = build_birthday_spray_ports_with_offset(
                anchor_port,
                &ip_nat,
                ip_budget,
                prior_consumed_ports,
            );
            // Keep anchor (for SymHard dual-pool compatibility with older peers) and any
            // additional observed ports on this IP with a ±64 neighborhood ahead of random spray.
            let mut pool_seeds: Vec<u16> = Vec::new();
            if ip_nat.v4_kind == NatKind::SymHard {
                pool_seeds.push(anchor_port);
            }
            if let Some(extras) = extra_ports_by_ip.get(&addr.ip()) {
                pool_seeds.extend_from_slice(extras);
            }
            for sec in &ip_nat.v4_secondary_pools {
                if sec.anchor.ip() == addr.ip() && !pool_seeds.contains(&sec.anchor.port()) {
                    pool_seeds.push(sec.anchor.port());
                }
            }
            if !pool_seeds.is_empty() && !pool_seeds.contains(&anchor_port) {
                pool_seeds.insert(0, anchor_port);
            }
            if !pool_seeds.is_empty() {
                prepend_extra_port_neighborhoods(&mut ports, &pool_seeds);
            }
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
        // Smooth 2-pass pacing:
        // - Normal (Cone -> SymHard): Pass 1 sends 1 pkt/port at 2 ports/ms (2000 pps) for fast discovery.
        // - SymEasy -> SymHard (local_easy && remote_sym): each outbound probe advances our own SymEasy
        //   NAT port by +delta, so pace 1 probe per ~(spray_sockets / 2) ms to stay in lock-step behind
        //   SymHard's per-port socket fanout wave instead of burning past the predicted window in 100ms.
        let sym_easy_lockstep_ms: Option<u64> = if local_easy && remote_sym {
            Some(if is_sim {
                2
            } else {
                (spray_sockets as u64 / 2).clamp(24, 60)
            })
        } else {
            None
        };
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
                    if let Some(step_ms) = sym_easy_lockstep_ms {
                        let target_t = pace_start + Duration::from_millis((wave_idx as u64) * step_ms);
                        let now = tokio::time::Instant::now();
                        if target_t > now {
                            tokio::time::sleep_until(target_t).await;
                        }
                    } else if scan_budget.inter_packet_ms > 0 {
                        if wave_idx >= scan_budget.first_round_burst {
                            tokio::time::sleep(Duration::from_millis(scan_budget.wave_pause_ms))
                                .await;
                            pace_start = tokio::time::Instant::now();
                            wave_idx = 0;
                        } else {
                            let target_t = pace_start
                                + Duration::from_millis(
                                    (wave_idx as u64) * scan_budget.inter_packet_ms,
                                );
                            let now = tokio::time::Instant::now();
                            if target_t > now {
                                tokio::time::sleep_until(target_t).await;
                            }
                        }
                    } else if wave_idx >= scan_budget.first_round_burst {
                        tokio::time::sleep(Duration::from_millis(scan_budget.wave_pause_ms)).await;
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

/// Prepends additional observed ports on an egress IP along with their `±1..=64`
/// unprivileged neighborhoods ahead of `ports` (capped at 4 distinct seed clusters),
/// deduplicating in `O(1)` per candidate with a `HashSet<u16>`.
pub(super) fn prepend_extra_port_neighborhoods(ports: &mut Vec<u16>, extras: &[u16]) {
    if extras.is_empty() {
        return;
    }
    let mut seen: HashSet<u16> = ports.iter().copied().collect();
    let mut prepend = Vec::new();
    for &ep in extras.iter().take(4) {
        if seen.insert(ep) {
            prepend.push(ep);
        }
        for off in 1..=64i32 {
            for cand in [ep as i32 + off, ep as i32 - off] {
                if (1024..=65535).contains(&cand) {
                    let p = cand as u16;
                    if seen.insert(p) {
                        prepend.push(p);
                    }
                }
            }
        }
    }
    if !prepend.is_empty() {
        prepend.extend(std::mem::take(ports));
        *ports = prepend;
    }
}

/// Allocates birthday-spray port budget across unique remote egress IPs.
/// The primary (first / highest-priority) egress IP receives at least 50% of
/// `total_budget`, and any secondary egress IPs split the remaining 50% (floored
/// at 512 ports per IP when `total_budget >= 512`) so MultiWan peers with 3–4
/// egress IPs do not dilute primary spray density to 1/3–1/4.
pub(super) fn allocate_ip_budgets(total_budget: usize, num_ips: usize) -> Vec<usize> {
    if num_ips == 0 {
        return Vec::new();
    }
    if num_ips == 1 {
        return vec![total_budget.min(64_512)];
    }
    let secondary_count = num_ips - 1;
    let floor = 512.min(total_budget);
    let primary_budget = ((total_budget + 1) / 2).max(floor).min(total_budget);
    let remaining = total_budget.saturating_sub(primary_budget);
    let per_secondary = (remaining / secondary_count).max(floor);
    let mut budgets = Vec::with_capacity(num_ips);
    budgets.push(primary_budget.min(64_512));
    for _ in 0..secondary_count {
        budgets.push(per_secondary.min(64_512));
    }
    budgets
}

/// Build target port list for bilateral `SymHard <-> SymHard` spray.
/// Scans ±64 neighborhoods around all primary/secondary pool seeds first, then interleaves
/// shuffled 1024-port aligned CGNAT PBA blocks across every unique pool block, and fills
/// any remaining budget with stratified random ports across `hint`.
fn build_hard_peer_ports(seed_ports: &[u16], hint: PortPoolHint, count: usize) -> Vec<u16> {
    let count = count.max(1).min(64_512);
    let mut rng = rand::rngs::StdRng::from_entropy();
    let mut ports = Vec::with_capacity(count);
    let mut seen = HashSet::with_capacity(count);

    let seeds: Vec<u16> = seed_ports
        .iter()
        .copied()
        .filter(|&p| p >= 1024)
        .collect();

    // 1) Interleaved ±64 neighborhood around each seed pool port.
    for &p in &seeds {
        if ports.len() >= count {
            return ports;
        }
        if seen.insert(p) {
            ports.push(p);
        }
    }
    'nbr: for offset in 1i32..=64i32 {
        for &a in &seeds {
            for cand in [a as i32 + offset, a as i32 - offset] {
                if ports.len() >= count {
                    break 'nbr;
                }
                if (1024..=65535).contains(&cand) {
                    let p = cand as u16;
                    if seen.insert(p) {
                        ports.push(p);
                    }
                }
            }
        }
    }

    // 2) Interleaved shuffled 1024-port aligned PBA blocks across all unique seed blocks.
    let block_budget = if count <= 1024 {
        count
    } else {
        (count * 2) / 3
    };
    let mut unique_blocks: Vec<u16> = Vec::new();
    for &a in &seeds {
        let block_lo = (a & !0x03FF).max(1024);
        if !unique_blocks.contains(&block_lo) {
            unique_blocks.push(block_lo);
        }
    }
    let mut per_block: Vec<Vec<u16>> = unique_blocks
        .into_iter()
        .map(|block_lo| {
            let block_hi = block_lo.saturating_add(1023);
            let mut b: Vec<u16> = (block_lo..=block_hi)
                .filter(|p| !seen.contains(p))
                .collect();
            b.shuffle(&mut rng);
            b
        })
        .collect();
    let max_blen = per_block.iter().map(Vec::len).max().unwrap_or(0);
    'pba: for idx in 0..max_blen {
        for blk in &per_block {
            if ports.len() >= block_budget {
                break 'pba;
            }
            if let Some(&p) = blk.get(idx) {
                if seen.insert(p) {
                    ports.push(p);
                }
            }
        }
    }
    let _ = &mut per_block;

    let remaining = count.saturating_sub(ports.len());
    if remaining > 0 {
        for p in stratified_random_ports(hint, remaining * 2) {
            if ports.len() >= count {
                break;
            }
            if seen.insert(p) {
                ports.push(p);
            }
        }
    }
    ports
}

/// Build the target port list for the spraying side of a birthday punch.
/// When the remote side is a predictable symmetric NAT (`SymEasyInc` / `SymEasyDec` /
/// `SymPortPreserve`), prepend ports predicted from its STUN anchor and measured delta
/// before filling the remainder with stratified random ports.
#[cfg(test)]
pub(super) fn build_birthday_spray_ports(
    anchor_port: u16,
    remote_nat: &NatProfile,
    random_count: usize,
) -> Vec<u16> {
    build_birthday_spray_ports_with_offset(anchor_port, remote_nat, random_count, 0)
}

pub(super) fn build_birthday_spray_ports_with_offset(
    anchor_port: u16,
    remote_nat: &NatProfile,
    random_count: usize,
    prior_consumed_ports: i32,
) -> Vec<u16> {
    let mut ports = Vec::new();
    let mut seen = HashSet::new();
    let mut predict_window = Vec::new();

    if remote_nat.v4_kind.is_easy_sym() {
        let pool_count = (1 + remote_nat.v4_secondary_pools.len()) as i32;
        let consumed = prior_consumed_ports.max(0) / pool_count.max(1);

        let build_pool_window = |base_port: u16, kind: NatKind, raw_delta: i16, span: i32| -> Vec<u16> {
            let mut win = Vec::new();
            let mut local_seen = HashSet::new();
            let mut push_p = |p: i32| {
                if (1024..=65535).contains(&p) {
                    let port = p as u16;
                    if local_seen.insert(port) {
                        win.push(port);
                    }
                }
            };
            let anchor = base_port as i32;
            let delta = (raw_delta.unsigned_abs() as i32).clamp(1, 64);
            match kind {
                NatKind::SymEasyInc => {
                    let shifted = anchor + consumed * delta;
                    for k in 0..=span {
                        push_p(shifted + k * delta);
                    }
                    for j in -16..=64 {
                        push_p(shifted + j);
                    }
                    if consumed > 0 {
                        for k in 0..consumed {
                            push_p(anchor + k * delta);
                        }
                    }
                }
                NatKind::SymEasyDec => {
                    let shifted = anchor - consumed * delta;
                    for k in 0..=span {
                        push_p(shifted - k * delta);
                    }
                    for j in -64..=16 {
                        push_p(shifted + j);
                    }
                    if consumed > 0 {
                        for k in 0..consumed {
                            push_p(anchor - k * delta);
                        }
                    }
                }
                _ => {
                    push_p(anchor);
                    for j in 1..=64 {
                        push_p(anchor + j);
                        push_p(anchor - j);
                    }
                }
            }
            win
        };

        let mut pool_windows: Vec<Vec<u16>> = Vec::with_capacity(pool_count as usize);
        pool_windows.push(build_pool_window(
            anchor_port,
            remote_nat.v4_kind,
            remote_nat.v4_delta,
            300,
        ));
        for sec in &remote_nat.v4_secondary_pools {
            let sec_kind = if sec.delta > 0 {
                NatKind::SymEasyInc
            } else if sec.delta < 0 {
                NatKind::SymEasyDec
            } else {
                NatKind::SymPortPreserve
            };
            pool_windows.push(build_pool_window(sec.anchor.port(), sec_kind, sec.delta, 150));
        }

        // Interleave primary and secondary pool prediction windows round-robin so dual-pool
        // SymEasy gateways are probed evenly from the very first wave.
        let max_len = pool_windows.iter().map(Vec::len).max().unwrap_or(0);
        for idx in 0..max_len {
            for win in &pool_windows {
                if let Some(&port) = win.get(idx) {
                    if seen.insert(port) {
                        predict_window.push(port);
                    }
                }
            }
        }
        // Scan SymEasy predicted window once (catches single-pool linear NATs in <1s),
        // then interleave the aligned 1024-port PBA block with stratified full-range
        // random ports so cross-IP multi-pool SymEasy gateways (whose peer-specific pool
        // may lie outside the STUN anchor's 1024-port block) still get high birthday
        // collision coverage immediately.
        ports.extend_from_slice(&predict_window);
        let mut pba_ports: Vec<u16> = Vec::new();
        if anchor_port >= 1024 {
            let mut rng = rand::rngs::StdRng::from_entropy();
            let mut pba_anchors: Vec<u16> = vec![anchor_port];
            for sec in &remote_nat.v4_secondary_pools {
                if sec.anchor.port() >= 1024 && !pba_anchors.contains(&sec.anchor.port()) {
                    pba_anchors.push(sec.anchor.port());
                }
            }
            for a in pba_anchors {
                let block_lo = (a & !0x03FF).max(1024);
                let block_hi = block_lo.saturating_add(1023);
                let mut block: Vec<u16> = (block_lo..=block_hi)
                    .filter(|p| !seen.contains(p))
                    .collect();
                block.shuffle(&mut rng);
                pba_ports.extend(block);
            }
        }
        let rand_ports = stratified_random_ports(remote_nat.v4_port_hint, random_count);
        let max_tail = pba_ports.len().max(rand_ports.len());
        for i in 0..max_tail {
            if let Some(&p) = pba_ports.get(i) {
                if seen.insert(p) {
                    ports.push(p);
                }
            }
            if let Some(&p) = rand_ports.get(i) {
                if seen.insert(p) {
                    ports.push(p);
                }
            }
        }
    } else if anchor_port >= 1024 {
        // For SymHard / MultiWan / Unknown / hidden-sym Cone:
        // 1) Immediate neighborhood around STUN anchor (±32 ports, ~65ms) interleaved with
        //    any secondary pool anchors catches dual-pool or mildly shifting NATs fast.
        let mut seed_anchors: Vec<u16> = vec![anchor_port];
        for sec in &remote_nat.v4_secondary_pools {
            if sec.anchor.port() >= 1024 && !seed_anchors.contains(&sec.anchor.port()) {
                seed_anchors.push(sec.anchor.port());
            }
        }
        for &a in &seed_anchors {
            if seen.insert(a) {
                predict_window.push(a);
            }
        }
        for offset in 1..=32i32 {
            for &a in &seed_anchors {
                for cand in [a as i32 + offset, a as i32 - offset] {
                    if (1024..=65535).contains(&cand) {
                        let p = cand as u16;
                        if seen.insert(p) {
                            predict_window.push(p);
                        }
                    }
                }
            }
        }
        ports.extend_from_slice(&predict_window);

        // 2) Shuffled 1024-port aligned CGNAT Port Block Allocation (PBA) blocks interleaved
        //    across all unique seed pool blocks so dual-pool SymHard gateways never starve.
        let mut rng = rand::rngs::StdRng::from_entropy();
        let mut unique_blocks: Vec<u16> = Vec::new();
        for &a in &seed_anchors {
            let block_lo = (a & !0x03FF).max(1024);
            if !unique_blocks.contains(&block_lo) {
                unique_blocks.push(block_lo);
            }
        }
        let per_block: Vec<Vec<u16>> = unique_blocks
            .into_iter()
            .map(|block_lo| {
                let block_hi = block_lo.saturating_add(1023);
                let mut b: Vec<u16> = (block_lo..=block_hi)
                    .filter(|p| !seen.contains(p))
                    .collect();
                b.shuffle(&mut rng);
                b
            })
            .collect();
        let max_blen = per_block.iter().map(Vec::len).max().unwrap_or(0);
        for idx in 0..max_blen {
            for blk in &per_block {
                if let Some(&p) = blk.get(idx) {
                    if seen.insert(p) {
                        ports.push(p);
                    }
                }
            }
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SingleSocketScanBudget {
    pub total_budget: usize,
    pub first_round_burst: usize,
    pub inter_packet_ms: u64,
    pub wave_pause_ms: u64,
}

/// Computes the single-socket port-scan budget and pacing.
/// On real networks, caps first-round burst to `384` (gentle) or `512` (normal) ports
/// and paces at `250..333 pps` (`4ms` / `3ms` per packet) so weak home ONTs with 512-entry
/// `nf_conntrack` tables are never exhausted.
pub(super) fn single_socket_scan_budget(
    probe_count: usize,
    is_sim: bool,
    gentle_pacing: bool,
) -> SingleSocketScanBudget {
    if is_sim {
        SingleSocketScanBudget {
            total_budget: probe_count.saturating_mul(2).clamp(1024, 4096),
            first_round_burst: 512,
            inter_packet_ms: 0,
            wave_pause_ms: 30,
        }
    } else if gentle_pacing {
        // 250 pps (4ms/pkt) with 384-port first-round burst cap.
        SingleSocketScanBudget {
            total_budget: probe_count.clamp(384, 1536),
            first_round_burst: 384,
            inter_packet_ms: 4,
            wave_pause_ms: 300,
        }
    } else {
        // ~500 pps (2ms/pkt) with 512-port first-round burst cap and 4096 total budget
        // so cross-IP multi-pool SymEasy <-> Cone reaches >99% birthday collision probability.
        SingleSocketScanBudget {
            total_budget: probe_count.saturating_mul(2).clamp(1024, 4096),
            first_round_burst: 512,
            inter_packet_ms: 2,
            wave_pause_ms: 120,
        }
    }
}

/// Computes `(n_socks, ports_per_sock)` for bilateral `SymHard <-> SymHard` spray,
/// strictly capping total 5-tuples (`n_socks * ports_per_sock <= 512`) and socket count (`<= 32`).
pub(super) fn compute_bilateral_hard_budget(spray_sockets: usize) -> (usize, usize) {
    let n_socks = spray_sockets.min(32);
    if n_socks == 0 {
        return (0, 0);
    }
    let ports_per_sock = (512 / n_socks).clamp(1, 32);
    (n_socks, ports_per_sock)
}

/// Computes the ephemeral socket count for the multi-socket ("hard") side of an
/// asymmetric birthday punch, strictly enforcing `spray_sockets` as the upper
/// bound and capping symmetric NATs in ALL scenarios (`SymEasy <= 32`,
/// `SymHard <= 48`, bilateral `SymHard <-> SymHard <= 32`) regardless of `remote_sym`.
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
    let _ = is_sim;
    let desired = if local_easy {
        if !remote_sym {
            // Pure SymEasy <-> Cone targets a single (ip, port), so up to 96 sockets
            // only creates 96 NAT entries (well within 512-entry ONTs) while raising
            // full-range birthday collision probability above 99%.
            spray_sockets.min(96)
        } else {
            // Against another symmetric peer, keep <= 32 sockets to protect ONTs.
            spray_sockets.min(32)
        }
    } else if local_sym {
        if remote_sym && !remote_easy {
            // Bilateral SymHard <-> SymHard: keep <= 32 sockets so total 5-tuples <= 512.
            (spray_sockets / 2).max(1).min(32)
        } else {
            // SymHard against Cone or SymEasy: cap at 48 in ALL scenarios.
            spray_sockets.min(48)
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
#[cfg(test)]
pub(super) fn build_hard_target_addrs(
    target: SocketAddr,
    peer_srflx_list: Vec<SocketAddr>,
    remote_nat: &NatProfile,
) -> Vec<SocketAddr> {
    build_hard_target_addrs_with_offset(target, peer_srflx_list, remote_nat, 0)
}

/// Selects the keepalive target slice for `round`.
/// For non-easy remotes, pins to the leading `window_size` targets.
/// For `SymEasy*` remotes (`remote_easy == true`), slides a `window_size` window
/// forward by `window_size / 2` per round across `target_addrs` so keepalives track
/// forward NAT port increments during long `SymHard -> SymEasyInc` scans.
pub(super) fn select_keepalive_target_window(
    target_addrs: &[SocketAddr],
    remote_easy: bool,
    round: usize,
    window_size: usize,
) -> Vec<SocketAddr> {
    if target_addrs.is_empty() || window_size == 0 {
        return Vec::new();
    }
    if target_addrs.len() <= window_size || !remote_easy {
        return target_addrs[..target_addrs.len().min(window_size)].to_vec();
    }
    let step = (window_size / 2).max(1);
    let start = (round.saturating_mul(step)) % target_addrs.len();
    let mut out = Vec::with_capacity(window_size);
    for i in 0..window_size {
        out.push(target_addrs[(start + i) % target_addrs.len()]);
    }
    out
}

pub(super) fn build_hard_target_addrs_with_offset(
    target: SocketAddr,
    peer_srflx_list: Vec<SocketAddr>,
    remote_nat: &NatProfile,
    prior_consumed_ports: i32,
) -> Vec<SocketAddr> {
    if remote_nat.v4_kind.is_easy_sym() {
        // Collect secondary pools from explicit `v4_secondary_pools` and any distant
        // `peer_srflx_list` candidates (for backward compatibility with older peers).
        let mut secondary_pools: Vec<(SocketAddr, i16)> = Vec::new();
        for sec in &remote_nat.v4_secondary_pools {
            if crate::nat_probe::signed_port_diff(sec.anchor.port(), target.port()).abs() > 128
                || sec.anchor.ip() != target.ip()
            {
                secondary_pools.push((sec.anchor, sec.delta));
            }
        }
        for &cand in &peer_srflx_list {
            let far_from_primary = cand.ip() != target.ip()
                || crate::nat_probe::signed_port_diff(cand.port(), target.port()).abs() > 128;
            let far_from_secs = secondary_pools.iter().all(|(sa, _)| {
                cand.ip() != sa.ip()
                    || crate::nat_probe::signed_port_diff(cand.port(), sa.port()).abs() > 128
            });
            if far_from_primary && far_from_secs && secondary_pools.len() < 3 {
                secondary_pools.push((cand, 0));
            }
        }

        let pool_count = (1 + secondary_pools.len()) as i32;
        let consumed = prior_consumed_ports.max(0) / pool_count.max(1);

        let anchor = target.port() as i32;
        let delta = (remote_nat.v4_delta.unsigned_abs() as i32).clamp(1, 64);
        let shifted = match remote_nat.v4_kind {
            NatKind::SymEasyDec => anchor - consumed * delta,
            NatKind::SymEasyInc => anchor + consumed * delta,
            _ => anchor,
        };
        let count = 256i32;
        let mut primary_addrs = Vec::with_capacity((count + consumed + 24) as usize);
        let mut primary_seen = HashSet::new();
        let mut push_primary = |p: i32| {
            if (1024..=65535).contains(&p) {
                let addr = SocketAddr::new(target.ip(), p as u16);
                if primary_seen.insert(addr) {
                    primary_addrs.push(addr);
                }
            }
        };
        // First 32 exact delta-predicted forward slots go out immediately in Wave 1.
        for k in 0..32.min(count) {
            let p = match remote_nat.v4_kind {
                NatKind::SymEasyDec => shifted - k * delta,
                _ => shifted + k * delta,
            };
            push_primary(p);
        }
        // When delta > 1, interleave a compact forward dense neighborhood (+1..=24 or -1..-24)
        // right after the first 32 exact-delta slots so a +1 parity shift caused by background
        // NAT traffic on the SymEasy peer still collides instead of missing every delta step.
        if delta > 1 {
            for off in 1..=24i32 {
                let p = match remote_nat.v4_kind {
                    NatKind::SymEasyDec => shifted - off,
                    _ => shifted + off,
                };
                push_primary(p);
            }
        }
        for k in 32..count {
            let p = match remote_nat.v4_kind {
                NatKind::SymEasyDec => shifted - k * delta,
                _ => shifted + k * delta,
            };
            push_primary(p);
        }
        // Backfill [anchor .. shifted) for ADM-style SymEasy peers that reuse their Stage 0
        // s1 port mapping during Stage 2.
        if consumed > 0 {
            for k in 0..consumed {
                let p = match remote_nat.v4_kind {
                    NatKind::SymEasyDec => anchor - k * delta,
                    _ => anchor + k * delta,
                };
                push_primary(p);
            }
        }

        if secondary_pools.is_empty() {
            if primary_addrs.is_empty() {
                primary_addrs.push(target);
            }
            return primary_addrs;
        }

        let mut per_pool_lists: Vec<Vec<SocketAddr>> = Vec::with_capacity(1 + secondary_pools.len());
        per_pool_lists.push(primary_addrs);
        for (sec_anchor, sec_delta) in secondary_pools {
            let mut sec_list = Vec::new();
            let sa = sec_anchor.port() as i32;
            if sec_delta != 0 {
                let sd = (sec_delta.unsigned_abs() as i32).clamp(1, 64);
                let s_shifted = if sec_delta < 0 {
                    sa - consumed * sd
                } else {
                    sa + consumed * sd
                };
                for k in 0..128i32 {
                    let p = if sec_delta < 0 {
                        s_shifted - k * sd
                    } else {
                        s_shifted + k * sd
                    };
                    if (1024..=65535).contains(&p) {
                        sec_list.push(SocketAddr::new(sec_anchor.ip(), p as u16));
                    }
                }
            } else {
                if (1024..=65535).contains(&sa) {
                    sec_list.push(sec_anchor);
                }
                for off in 1..=64i32 {
                    for p in [sa + off, sa - off] {
                        if (1024..=65535).contains(&p) {
                            sec_list.push(SocketAddr::new(sec_anchor.ip(), p as u16));
                        }
                    }
                }
            }
            per_pool_lists.push(sec_list);
        }

        // Interleave primary and secondary pool target addresses round-robin.
        let mut addrs = Vec::new();
        let mut seen = HashSet::new();
        let max_len = per_pool_lists.iter().map(Vec::len).max().unwrap_or(0);
        for idx in 0..max_len {
            for list in &per_pool_lists {
                if let Some(&addr) = list.get(idx) {
                    if seen.insert(addr) {
                        addrs.push(addr);
                    }
                }
            }
        }
        if addrs.is_empty() {
            addrs.push(target);
        }
        addrs
    } else if remote_nat.v4_kind == NatKind::MultiWan && !remote_nat.v4_egress.is_empty() {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut per_ip_lists: Vec<Vec<SocketAddr>> = Vec::new();
        for egress in &remote_nat.v4_egress {
            if egress.kind.is_easy_sym() {
                let mut ip_nat = remote_nat.clone();
                ip_nat.v4_kind = egress.kind;
                ip_nat.v4_delta = egress.delta;
                ip_nat.v4_anchor = Some(egress.anchor);
                let predicted = build_hard_target_addrs_with_offset(
                    egress.anchor,
                    vec![egress.anchor],
                    &ip_nat,
                    prior_consumed_ports,
                );
                per_ip_lists.push(predicted.into_iter().take(64).collect());
            } else {
                per_ip_lists.push(vec![egress.anchor]);
            }
        }
        let max_len = per_ip_lists.iter().map(Vec::len).max().unwrap_or(0);
        for idx in 0..max_len {
            for list in &per_ip_lists {
                if let Some(&addr) = list.get(idx) {
                    if seen.insert(addr) {
                        out.push(addr);
                    }
                }
            }
        }
        for addr in peer_srflx_list {
            if seen.insert(addr) {
                out.push(addr);
            }
        }
        for sec in &remote_nat.v4_secondary_pools {
            if seen.insert(sec.anchor) {
                out.push(sec.anchor);
            }
        }
        if out.is_empty() {
            vec![target]
        } else {
            out
        }
    } else {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for addr in peer_srflx_list {
            if seen.insert(addr) {
                out.push(addr);
            }
        }
        for sec in &remote_nat.v4_secondary_pools {
            if seen.insert(sec.anchor) {
                out.push(sec.anchor);
            }
        }
        if out.is_empty() {
            vec![target]
        } else {
            out
        }
    }
}

/// Port tiers partitioning the full unprivileged range `1024..=65535` (64,512 ports):
/// - `49152..=60999` (11,848): overlap of Windows/iOS/macOS/BSD (`49152..=65535`) and Linux (`32768..=60999`)
/// - `61000..=65535` ( 4,536): upper Windows/iOS/macOS/BSD ephemeral range
/// - `32768..=49151` (16,384): lower Linux/Android/OpenWrt ephemeral range
/// - `10000..=32767` (22,768): common carrier CGNAT / campus / router mid-range NAT pool
/// - ` 1024..= 9999` ( 8,976): rare low-range pool (still sampled to avoid blind spots)
///
/// Weights sum to 100 and are derived from observed PiuLink audit traffic where `full`
/// accounts for 85.8% of `sym_hard <-> cone` and 62.6% of `multi_wan` failures.
fn port_tier_specs(hint: PortPoolHint) -> [(u16, u16, i64); 5] {
    match hint {
        // 80% in >=49152 (55 overlap + 25 upper), 12% in 32768..=49151, 6% mid, 2% rare low.
        PortPoolHint::Iana49k => [
            (49152, 60999, 55),
            (61000, 65535, 25),
            (32768, 49151, 12),
            (10000, 32767, 6),
            (1024, 9999, 2),
        ],
        // 80% in >=32768 (34 overlap + 14 upper + 32 linux-low), 16% mid CGNAT, 4% rare low.
        PortPoolHint::High32k => [
            (49152, 60999, 34),
            (61000, 65535, 14),
            (32768, 49151, 32),
            (10000, 32767, 16),
            (1024, 9999, 4),
        ],
        // 60% in >=32768 (26 overlap + 10 upper + 24 linux-low), 32% mid CGNAT, 8% rare low.
        PortPoolHint::Full => [
            (49152, 60999, 26),
            (61000, 65535, 10),
            (32768, 49151, 24),
            (10000, 32767, 32),
            (1024, 9999, 8),
        ],
    }
}

pub fn stratified_random_ports(hint: PortPoolHint, count: usize) -> Vec<u16> {
    let count = count.min(64_512);
    if count == 0 {
        return Vec::new();
    }
    let mut rng = rand::rngs::StdRng::from_entropy();
    let specs = port_tier_specs(hint);

    let mut pools: Vec<(Vec<u16>, usize, i64, i64)> = specs
        .iter()
        .map(|&(start, end, weight)| {
            let mut pool: Vec<u16> = (start..=end).collect();
            pool.shuffle(&mut rng);
            (pool, 0usize, weight, 0i64)
        })
        .collect();

    // Smooth weighted round-robin (deficit scheduling) across all non-exhausted tiers:
    // preserves exact target ratios in every prefix window (first 100/500/2000 ports),
    // never emits duplicates, and seamlessly redistributes weight once a smaller tier drains.
    let mut chosen = Vec::with_capacity(count);
    while chosen.len() < count {
        let mut active_weight: i64 = 0;
        let mut best_idx: Option<usize> = None;
        let mut best_current: i64 = i64::MIN;
        for (idx, (pool, cursor, weight, current)) in pools.iter_mut().enumerate() {
            if *cursor >= pool.len() {
                continue;
            }
            active_weight += *weight;
            *current += *weight;
            if *current > best_current {
                best_current = *current;
                best_idx = Some(idx);
            }
        }
        let Some(idx) = best_idx else {
            break;
        };
        let (pool, cursor, _, current) = &mut pools[idx];
        chosen.push(pool[*cursor]);
        *cursor += 1;
        *current -= active_weight;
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
            v4_egress: Vec::new(),
            v4_secondary_pools: Vec::new(),
        }
    }

    #[test]
    fn birthday_params_splits_android_from_ios_macos() {
        assert_eq!(birthday_params_for_os(true, "android"), (96, 1536));
        assert_eq!(birthday_params_for_os(false, "ios"), (64, 2048));
        assert_eq!(birthday_params_for_os(false, "macos"), (64, 2048));
        assert_eq!(birthday_params_for_os(false, "android"), (96, 2048));
        assert_eq!(birthday_params_for_os(false, "windows"), (128, 2048));
        assert_eq!(birthday_params_for_os(false, "linux"), (128, 2048));
    }

    #[test]
    fn multi_wan_allocate_ip_budgets_prioritizes_primary_ip() {
        assert!(allocate_ip_budgets(10_240, 0).is_empty());
        assert_eq!(allocate_ip_budgets(10_240, 1), vec![10_240]);
        assert_eq!(allocate_ip_budgets(10_240, 2), vec![5_120, 5_120]);
        assert_eq!(allocate_ip_budgets(10_240, 3), vec![5_120, 2_560, 2_560]);
        assert_eq!(
            allocate_ip_budgets(10_240, 4),
            vec![5_120, 1_706, 1_706, 1_706]
        );
        // Tight budget still keeps primary >= 50% and floors secondaries at 512.
        assert_eq!(allocate_ip_budgets(2_048, 4), vec![1_024, 512, 512, 512]);
        assert_eq!(allocate_ip_budgets(1_024, 3), vec![512, 512, 512]);
        assert_eq!(allocate_ip_budgets(200, 3), vec![200, 200, 200]);
    }

    #[test]
    fn hard_socket_count_respects_mobile_macos_budget() {
        // Symmetric side is capped in ALL scenarios: SymEasy <= 32, SymHard <= 48,
        // bilateral SymHard <-> SymHard <= 32 (no !remote_sym exemption).
        assert_eq!(compute_hard_socket_count(64, true, true, false, true, false), 48);
        assert_eq!(compute_hard_socket_count(64, true, true, false, true, true), 48);
        assert_eq!(compute_hard_socket_count(64, true, true, false, false, false), 32);
        // SymEasy <-> Cone uses up to 96 sockets (single target = 96 NAT entries);
        // SymEasy <-> Sym* stays capped at 32 sockets.
        assert_eq!(compute_hard_socket_count(128, true, false, true, false, false), 96);
        assert_eq!(compute_hard_socket_count(128, true, true, true, true, false), 32);
        // SymHard capped at <= 48 against Cone and SymEasy.
        assert_eq!(compute_hard_socket_count(128, true, false, false, false, false), 48);
        assert_eq!(compute_hard_socket_count(64, true, false, false, false, false), 48);
        assert_eq!(compute_hard_socket_count(128, true, true, false, true, false), 48);
        assert_eq!(compute_hard_socket_count(128, true, true, false, true, true), 48);
        // Bilateral SymHard <-> SymHard capped at <= 32.
        assert_eq!(compute_hard_socket_count(128, true, true, false, false, false), 32);

        // Tight custom budget = 24: must never exceed 24.
        assert_eq!(compute_hard_socket_count(24, true, true, false, true, true), 24);
        assert_eq!(compute_hard_socket_count(24, true, true, false, false, false), 12);
        assert_eq!(compute_hard_socket_count(0, true, true, false, true, false), 0);
    }

    #[test]
    fn bilateral_hard_budget_caps_total_five_tuples_at_512() {
        for spray in [0usize, 1, 8, 16, 24, 32, 48, 64, 128] {
            let (n_socks, ports_per_sock) = compute_bilateral_hard_budget(spray);
            assert!(n_socks <= 32, "n_socks={n_socks} exceeded 32 for spray={spray}");
            assert!(
                n_socks * ports_per_sock <= 512,
                "5-tuples {} exceeded 512 for spray={spray}",
                n_socks * ports_per_sock
            );
            if spray > 0 {
                assert!(n_socks >= 1 && ports_per_sock >= 1);
            }
        }
        assert_eq!(compute_bilateral_hard_budget(128), (32, 16));
        assert_eq!(compute_bilateral_hard_budget(16), (16, 32));
    }

    #[test]
    fn single_socket_scan_budget_caps_first_round_and_paces_within_ont_limits() {
        let normal = single_socket_scan_budget(2048, false, false);
        assert!((384..=512).contains(&normal.first_round_burst));
        assert!(normal.total_budget >= 2048);
        // 2ms/pkt => ~500 pps.
        let normal_pps = 1000 / normal.inter_packet_ms;
        assert!((250..=500).contains(&normal_pps), "normal_pps={normal_pps}");

        let gentle = single_socket_scan_budget(2048, false, true);
        assert!((384..=512).contains(&gentle.first_round_burst));
        let gentle_pps = 1000 / gentle.inter_packet_ms;
        assert!((250..=400).contains(&gentle_pps), "gentle_pps={gentle_pps}");
    }

    #[test]
    fn cone_predict_targets_splits_budget_across_primary_and_secondary_anchors() {
        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 88));
        let primary = SocketAddr::new(pub_ip, 40000);
        let sec1 = SecondaryPoolAnchor {
            anchor: SocketAddr::new(pub_ip, 22000),
            delta: 2,
        };
        let sec2 = SecondaryPoolAnchor {
            anchor: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 89)), 51000),
            delta: -1,
        };
        let sec3_ignored = SecondaryPoolAnchor {
            anchor: SocketAddr::new(pub_ip, 15000),
            delta: 1,
        };

        // Without secondary anchors: uses primary up to probe_count (160).
        let single = build_cone_predict_targets(primary, 1, &[], 160);
        assert_eq!(single.len(), 160);

        // With 1 secondary anchor: primary (128) + sec1 (96) = 224, interleaved.
        let dual = build_cone_predict_targets(primary, 1, &[sec1.clone()], 192);
        assert_eq!(dual.len(), 128 + 96);
        assert_eq!(dual[0].ip(), pub_ip);
        assert_eq!(dual[1], sec1.anchor);

        // With 3 secondary anchors: caps at 2 secondaries => primary (128) + 96 + 96 = 320.
        let tri = build_cone_predict_targets(primary, 1, &[sec1.clone(), sec2.clone(), sec3_ignored.clone()], 192);
        assert_eq!(tri.len(), 128 + 96 + 96);
        assert!(tri.contains(&sec1.anchor));
        assert!(tri.contains(&sec2.anchor));
        assert!(!tri.contains(&sec3_ignored.anchor));
    }

    #[test]
    fn hard_target_addrs_traverses_secondary_pools_and_peer_srflx_list_in_non_easy_modes() {
        let ip1 = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
        let ip2 = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 11));
        let primary = SocketAddr::new(ip1, 40000);
        let peer_alt = SocketAddr::new(ip2, 41000);
        let sec_anchor = SocketAddr::new(ip1, 25000);

        let mut nat = sample_nat(NatKind::SymHard, 0);
        nat.v4_secondary_pools = vec![SecondaryPoolAnchor {
            anchor: sec_anchor,
            delta: 0,
        }];
        let addrs = build_hard_target_addrs_with_offset(primary, vec![primary, peer_alt], &nat, 0);
        assert_eq!(addrs, vec![primary, peer_alt, sec_anchor]);
    }

    #[tokio::test]
    async fn acquire_ephemeral_v4_sockets_reuses_stage1_pool_without_rebinding() {
        use crate::net_iface::V4IfaceAddr;
        use crate::transport::OsSocketFactory;
        use tokio::sync::mpsc;

        let factory = OsSocketFactory::new(None);
        let base_sock = factory.bind_v4(Ipv4Addr::LOCALHOST, 0, 0).unwrap();
        let base_local = base_sock.local_addr().unwrap();
        let probe = ProbeResult {
            profile: sample_nat(NatKind::SymEasyInc, 1),
            v4_sock: Some(base_sock.clone()),
            v4_iface: Some(V4IfaceAddr {
                name: "lo".into(),
                ip: Ipv4Addr::LOCALHOST,
                if_index: 0,
                netmask: None,
            }),
            v4_local: Some(base_local),
            v4_srflx: vec![base_local],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![base_local],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 2,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };

        let crypto = PunchCrypto::new(&[1u8; 32], "00112233445566778899aabbccddeeff");
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut pool = SocketPool::new(crypto, tx);
        let base_idx = pool.add(base_sock, base_local);

        // Stage 1 opens 8 ephemeral sockets.
        let s1 = acquire_ephemeral_v4_sockets(&factory, &probe, &mut pool, 8);
        assert_eq!(s1.len(), 8);
        assert_eq!(pool.entries.len(), 1 + 8);
        assert!(s1.iter().all(|(idx, _)| *idx != base_idx));

        // Stage 2 requests 12 sockets: must reuse all 8 from Stage 1 and bind only 4 new ones.
        let s2 = acquire_ephemeral_v4_sockets(&factory, &probe, &mut pool, 12);
        assert_eq!(s2.len(), 12);
        assert_eq!(pool.entries.len(), 1 + 12);
        for (i, (idx, _)) in s1.iter().enumerate() {
            assert_eq!(s2[i].0, *idx, "Stage 2 must reuse Stage 1 socket at slot {i}");
        }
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

    #[test]
    fn stratified_random_ports_matches_tiered_weights_and_is_unique() {
        fn tier_counts(ports: &[u16]) -> (usize, usize, usize, usize, usize) {
            let mut c = (0, 0, 0, 0, 0);
            for &p in ports {
                assert!(p >= 1024, "privileged port emitted: {p}");
                if (49152..=60999).contains(&p) {
                    c.0 += 1;
                } else if p >= 61000 {
                    c.1 += 1;
                } else if (32768..=49151).contains(&p) {
                    c.2 += 1;
                } else if (10000..=32767).contains(&p) {
                    c.3 += 1;
                } else {
                    c.4 += 1;
                }
            }
            c
        }

        // Iana49k: 55 / 25 / 12 / 6 / 2 => 1100 / 500 / 240 / 120 / 40 in 2000
        let iana = stratified_random_ports(PortPoolHint::Iana49k, 2000);
        assert_eq!(iana.len(), 2000);
        assert_eq!(iana.iter().copied().collect::<HashSet<_>>().len(), 2000);
        assert_eq!(tier_counts(&iana), (1100, 500, 240, 120, 40));

        // High32k: 34 / 14 / 32 / 16 / 4 => 680 / 280 / 640 / 320 / 80 in 2000
        let high = stratified_random_ports(PortPoolHint::High32k, 2000);
        assert_eq!(high.len(), 2000);
        assert_eq!(high.iter().copied().collect::<HashSet<_>>().len(), 2000);
        assert_eq!(tier_counts(&high), (680, 280, 640, 320, 80));

        // Full: 26 / 10 / 24 / 32 / 8 => 520 / 200 / 480 / 640 / 160 in 2000
        let full = stratified_random_ports(PortPoolHint::Full, 2000);
        assert_eq!(full.len(), 2000);
        assert_eq!(full.iter().copied().collect::<HashSet<_>>().len(), 2000);
        assert_eq!(tier_counts(&full), (520, 200, 480, 640, 160));
        // Prefix stability in first 100 ports
        assert_eq!(tier_counts(&full[..100]), (26, 10, 24, 32, 8));

        // Full range exhaustion returns all 64,512 unique unprivileged ports.
        let all = stratified_random_ports(PortPoolHint::Full, 64_512);
        assert_eq!(all.len(), 64_512);
        assert_eq!(all.iter().copied().collect::<HashSet<_>>().len(), 64_512);
        assert!(stratified_random_ports(PortPoolHint::Full, 0).is_empty());
    }

    #[test]
    fn plausible_lan_allows_rfc1918_when_srflx_missing() {
        let local_lan: SocketAddr = "192.168.1.20:50000".parse().unwrap();
        let remote_lan = SignalCandidate {
            id: 1,
            kind: CandidateKind::LanV4,
            addr: "192.168.2.30:50001".parse().unwrap(),
            pri: 1000,
        };
        assert!(
            is_plausible_lan_target(&[local_lan], &[], None, &remote_lan, &[remote_lan.clone()]),
            "different 192.168.x subnets should be tried when STUN srflx is missing"
        );
    }

    #[test]
    fn stage2_predicted_ports_compensate_prior_consumed_offset() {
        let inc_nat = sample_nat(NatKind::SymEasyInc, 2);
        let target: SocketAddr = "203.0.113.5:40000".parse().unwrap();
        let shifted = build_hard_target_addrs_with_offset(target, vec![target], &inc_nat, 32);
        // 40000 + 32 * 2 = 40064
        assert_eq!(shifted[0].port(), 40064);
        assert_eq!(shifted[1].port(), 40066);

        let dec_nat = sample_nat(NatKind::SymEasyDec, -1);
        let shifted_dec = build_hard_target_addrs_with_offset(target, vec![target], &dec_nat, 40);
        assert_eq!(shifted_dec[0].port(), 39960);

        let spray_inc = build_birthday_spray_ports_with_offset(40000, &inc_nat, 64, 32);
        assert_eq!(spray_inc[0], 40064);
    }

    #[test]
    fn dual_pool_sym_easy_interleaves_secondary_pools_and_scales_dual_predict() {
        use crate::nat_probe::SecondaryPoolAnchor;

        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 55));
        let primary = SocketAddr::new(pub_ip, 36884);
        let secondary = SocketAddr::new(pub_ip, 22511);

        let mut dual_nat = sample_nat(NatKind::SymEasyInc, 4);
        dual_nat.v4_anchor = Some(primary);
        dual_nat.v4_secondary_pools = vec![SecondaryPoolAnchor {
            anchor: secondary,
            delta: -1,
        }];

        // Hard-side target list must interleave primary (36884, +4) and secondary (22511, -1).
        let hard_targets =
            build_hard_target_addrs_with_offset(primary, vec![primary, secondary], &dual_nat, 0);
        assert_eq!(hard_targets[0], SocketAddr::new(pub_ip, 36884));
        assert_eq!(hard_targets[1], SocketAddr::new(pub_ip, 22511));
        assert_eq!(hard_targets[2], SocketAddr::new(pub_ip, 36888));
        assert_eq!(hard_targets[3], SocketAddr::new(pub_ip, 22510));

        // Spray-side port list must interleave primary and secondary predicted windows.
        let spray_ports = build_birthday_spray_ports_with_offset(36884, &dual_nat, 64, 0);
        assert_eq!(spray_ports[0], 36884);
        assert_eq!(spray_ports[1], 22511);
        assert_eq!(spray_ports[2], 36888);
        assert_eq!(spray_ports[3], 22510);

        // DualPredict convergence step scales by 1 / (2 * K) = N / 4 for 2 pools.
        let single_t = compute_dual_predict_target_for_pools(primary, 4, 32, 1);
        let dual_t = compute_dual_predict_target_for_pools(primary, 4, 32, 2);
        assert_eq!(single_t.port(), 36884 + 4 * 16);
        assert_eq!(dual_t.port(), 36884 + 4 * 8);
    }

    #[test]
    fn all_v4_srflx_retains_up_to_8_candidates_without_truncating_secondary_pools() {
        let mut cands = Vec::new();
        for i in 0..8u32 {
            let ip = Ipv4Addr::new(203, 0, 113, (10 + (i % 4)) as u8);
            let port = 30000 + (i as u16) * 2000;
            cands.push(SignalCandidate {
                id: i + 1,
                kind: CandidateKind::SrflxV4,
                addr: SocketAddr::new(IpAddr::V4(ip), port),
                pri: 120 - i,
            });
        }
        let out = all_v4_srflx(&cands);
        assert_eq!(out.len(), 8);
    }

    #[test]
    fn prepend_extra_port_neighborhoods_deduplicates_with_hashset_and_preserves_order() {
        let mut ports = vec![40000, 40001, 50000];
        // Overlapping extras (40000 already in ports, 40002 overlaps ±16 with 40000)
        // plus boundary port 1024 (below-1024 neighbors must be excluded).
        prepend_extra_port_neighborhoods(&mut ports, &[40000, 40002, 1024]);

        // Original ports remain at the tail in their original order.
        let tail = &ports[ports.len() - 3..];
        assert_eq!(tail, &[40000, 40001, 50000]);

        // All entries are unique and every prepended neighbor is within 1024..=65535.
        let unique: HashSet<u16> = ports.iter().copied().collect();
        assert_eq!(unique.len(), ports.len());
        assert!(ports.iter().all(|&p| p >= 1024));
        for p in 39984..=40018u16 {
            assert!(unique.contains(&p), "missing neighborhood port {p}");
        }
        for p in 1024..=1040u16 {
            assert!(unique.contains(&p), "missing boundary port {p}");
        }
    }

    #[test]
    fn cone_predict_unknown_secondary_probes_both_directions_and_preserves_known_pools() {
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 20));
        let primary = SocketAddr::new(ip, 22000);
        let unknown_sec = SecondaryPoolAnchor {
            anchor: SocketAddr::new(ip, 45000),
            delta: 0,
        };
        let known_sec = SecondaryPoolAnchor {
            anchor: SocketAddr::new(ip, 38000),
            delta: 2,
        };
        // Even if unknown delta=0 seed is listed first alongside 2 known pools, known pools
        // are prioritized and when an unknown seed IS scanned it probes both + and - offsets.
        let targets = build_cone_predict_targets(primary, -1, &[unknown_sec.clone()], 128);
        assert!(targets.contains(&SocketAddr::new(ip, 45001)));
        assert!(targets.contains(&SocketAddr::new(ip, 44999)));
        assert!(targets.contains(&SocketAddr::new(ip, 45020)));
        assert!(targets.contains(&SocketAddr::new(ip, 44980)));

        let known_sec2 = SecondaryPoolAnchor {
            anchor: SocketAddr::new(ip, 52000),
            delta: 3,
        };
        let targets_prio =
            build_cone_predict_targets(primary, -1, &[unknown_sec, known_sec, known_sec2], 128);
        assert!(targets_prio.contains(&SocketAddr::new(ip, 38002)));
        assert!(targets_prio.contains(&SocketAddr::new(ip, 52003)));
    }

    #[test]
    fn sym_hard_to_sym_easy_inc_predicts_delta_plus_parity_drift_and_slides_keepalive() {
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42));
        let anchor = SocketAddr::new(ip, 30000);
        let mut nat = sample_nat(NatKind::SymEasyInc, 4);
        nat.v4_anchor = Some(anchor);

        let targets = build_hard_target_addrs_with_offset(anchor, vec![anchor], &nat, 0);
        // Wave 1 (first 32) are exact delta=4 forward predictions: 30000, 30004, ..., 30124.
        assert_eq!(targets[0].port(), 30000);
        assert_eq!(targets[1].port(), 30004);
        assert_eq!(targets[31].port(), 30000 + 31 * 4);
        // Dense forward parity-drift fill (+1..=+24) is present right after Wave 1.
        assert!(
            targets[32..60].iter().any(|a| a.port() == 30001),
            "expected off-parity +1 port 30001 right after Wave 1"
        );
        assert!(
            targets[32..60].iter().any(|a| a.port() == 30002),
            "expected off-parity +2 port 30002 right after Wave 1"
        );

        // Sliding keepalive window advances across forward-predicted targets on remote_easy.
        let r0 = select_keepalive_target_window(&targets, true, 0, 32);
        let r1 = select_keepalive_target_window(&targets, true, 1, 32);
        let r2 = select_keepalive_target_window(&targets, true, 2, 32);
        assert_eq!(r0.len(), 32);
        assert_eq!(r0[0], targets[0]);
        assert_eq!(r1[0], targets[16]);
        assert_eq!(r2[0], targets[32]);

        // Non-easy remotes remain pinned to the leading window.
        let static_r2 = select_keepalive_target_window(&targets, false, 2, 32);
        assert_eq!(static_r2[0], targets[0]);
    }
}
