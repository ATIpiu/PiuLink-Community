use super::{
    all_v4_srflx, birthday_params, compute_dual_predict_target_for_pools, compute_start_after,
    dual_predict_socket_count, has_plausible_lan, is_hard_birthday_side, is_plausible_lan_target,
    launch_birthday_side, launch_birthday_side_with_opts, launch_cone_predict_sweep,
    launch_dual_predict_side, launch_sym_easy_side, path_bonus, refresh_for_kind, FrameKind,
    IncomingPacket, PunchCrypto, PunchFrame, PunchOptions, PunchTelemetry, SocketPool, WinResult,
    WonCandidate,
};
use crate::{
    nat_probe::{NatKind, ProbeResult, SecondaryPoolAnchor},
    signal_v3::{
        CandidateKind, CandidatesPayload, HelloPayload, PeerSignalEvent, PunchWinPayload,
        SignalCandidate, SignalV3Client, StageSyncPayload, SyncMode,
    },
    transport::UdpSocketFactory,
    upnp::UpnpLease,
    Role,
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, Mutex as AsyncMutex},
    task::JoinHandle,
};

const MAX_OBSERVED_SRC_TASKS: usize = 64;
const MAX_EARLY_PING_PEERS: usize = 16;
const STAGE3_SYNC_RETRY_DELAYS_MS: &[u64] = &[400, 600, 800];

fn shares_exact_public_v4(local_srflx: &[SocketAddr], remote_cands: &[SignalCandidate]) -> bool {
    for l in local_srflx {
        if let std::net::IpAddr::V4(lip) = l.ip() {
            for r in remote_cands {
                if matches!(r.kind, CandidateKind::SrflxV4 | CandidateKind::UpnpV4) {
                    if let std::net::IpAddr::V4(rip) = r.addr.ip() {
                        if lip == rip {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

/// Sends a Stage 3 `StageSync` immediately and retransmits on `retry_delays_ms`
/// until either the peer echoes Stage 3 `StageSync` (via `ack_rx`), signaling is
/// cancelled/unsupported, or retries are exhausted. Non-blocking for the caller
/// when spawned in `sig_tasks`, and backward-compatible with older Hosts (which
/// ignore duplicate Stage 3 messages or never advertise `stage3_swap`).
async fn send_stage3_sync_with_retries(
    sig: Arc<SignalV3Client>,
    sync: StageSyncPayload,
    mut ack_rx: tokio::sync::watch::Receiver<bool>,
    retry_delays_ms: &[u64],
) {
    let mut attempt = 0usize;
    loop {
        if *ack_rx.borrow() {
            break;
        }
        match sig.send_stage_sync(&sync).await {
            Err(crate::signal_v3::SignalError::Cancelled)
            | Err(crate::signal_v3::SignalError::V3Unsupported) => break,
            Ok(_) | Err(crate::signal_v3::SignalError::Fatal(_)) => {}
        }
        let Some(&delay_ms) = retry_delays_ms.get(attempt) else {
            break;
        };
        attempt += 1;
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
            changed = ack_rx.changed() => {
                if changed.is_err() || *ack_rx.borrow() {
                    break;
                }
            }
        }
    }
}

/// Returns true when a Stage 1/2 STUN refresh suddenly times out returning `None`
/// even though initial probing had a working STUN server and non-empty `v4_srflx`.
/// Treats this as home ONT NAT table exhaustion (conntrack blackhole) and trips the
/// circuit breaker so blind Stage 2 spray is skipped instead of flooding a stale anchor.
pub(super) fn should_trip_stun_blackhole_breaker(
    probe: &ProbeResult,
    refreshed: Option<SocketAddr>,
) -> bool {
    refreshed.is_none()
        && !probe.v4_srflx.is_empty()
        && probe.primary_stun_v4.is_some()
        && probe.v4_iface.is_some()
}

/// Matches a single fresh STUN sample `refreshed` back to the pool it came from
/// (`probe.profile.v4_anchor` vs `probe.profile.v4_secondary_pools`), preventing
/// a dual-pool NAT's secondary pool sample (e.g. incrementing Pool B) from
/// overwriting the primary pool's anchor while keeping the primary pool's
/// opposite-sign delta (e.g. decrementing Pool A).
///
/// Uses signed directional matching for known `delta != 0` pools so opposite-sign
/// pools within proximity cannot cross-contaminate, and preserves known `delta != 0`
/// pools ahead of unknown `delta == 0` seeds.
pub(super) fn apply_refreshed_anchor(
    probe: &ProbeResult,
    refreshed: Option<SocketAddr>,
) -> (Option<SocketAddr>, i16, Vec<SecondaryPoolAnchor>) {
    let primary_anchor = probe
        .profile
        .v4_anchor
        .or_else(|| probe.v4_srflx.first().copied());
    let primary_delta = probe.profile.v4_delta;
    let mut secondaries = probe.profile.v4_secondary_pools.clone();

    let Some(fresh) = refreshed else {
        return (primary_anchor, primary_delta, secondaries);
    };
    let Some(p_anchor) = primary_anchor else {
        return (Some(fresh), primary_delta, secondaries);
    };

    const POOL_FWD_RADIUS: i32 = 1024;
    const POOL_BWD_SLACK: i32 = 16;
    const POOL_UNDIRECTED_RADIUS: i32 = 384;

    let directional_dist = |base: SocketAddr, delta: i16| -> Option<i32> {
        if fresh.ip() != base.ip() {
            return None;
        }
        let diff = crate::nat_probe::signed_port_diff(base.port(), fresh.port());
        if delta > 0 {
            if (-POOL_BWD_SLACK..=POOL_FWD_RADIUS).contains(&diff) {
                Some(diff.abs())
            } else {
                None
            }
        } else if delta < 0 {
            if (-POOL_FWD_RADIUS..=POOL_BWD_SLACK).contains(&diff) {
                Some(diff.abs())
            } else {
                None
            }
        } else if diff.abs() <= POOL_UNDIRECTED_RADIUS {
            Some(diff.abs())
        } else {
            None
        }
    };

    let dist_primary = directional_dist(p_anchor, primary_delta);
    let best_sec = secondaries
        .iter()
        .enumerate()
        .filter_map(|(i, s)| directional_dist(s.anchor, s.delta).map(|d| (i, d)))
        .min_by_key(|&(_, d)| d);

    if let Some((sec_idx, dist_sec)) = best_sec {
        if dist_primary.map_or(true, |dp| dist_sec < dp) {
            let sec = secondaries.remove(sec_idx);
            if sec.delta != 0 {
                secondaries.insert(
                    0,
                    SecondaryPoolAnchor {
                        anchor: p_anchor,
                        delta: primary_delta,
                    },
                );
                return (Some(fresh), sec.delta, secondaries);
            } else {
                secondaries.insert(
                    sec_idx,
                    SecondaryPoolAnchor {
                        anchor: fresh,
                        delta: 0,
                    },
                );
                return (Some(p_anchor), primary_delta, secondaries);
            }
        }
    }

    if dist_primary.is_some() || secondaries.is_empty() {
        return (Some(fresh), primary_delta, secondaries);
    }

    // Unknown new pool: replace an existing stale `delta == 0` seed on the same IP first
    // so drifting unknown-delta pools do not accumulate and crowd out scan slots; otherwise
    // append AFTER known `delta != 0` pools so verified pools stay in the top-2 slots.
    if let Some(stale_same_ip) = secondaries
        .iter()
        .position(|s| s.delta == 0 && s.anchor.ip() == fresh.ip())
    {
        secondaries[stale_same_ip].anchor = fresh;
    } else if secondaries.len() < 3 {
        let insert_pos = secondaries
            .iter()
            .position(|s| s.delta == 0)
            .unwrap_or(secondaries.len());
        secondaries.insert(
            insert_pos,
            SecondaryPoolAnchor {
                anchor: fresh,
                delta: 0,
            },
        );
    }
    (Some(p_anchor), primary_delta, secondaries)
}

/// Computes how long Stage 1 waits before aborting and escalating to Stage 2.
/// Asymmetric `PredictDelta` needs at least 900ms (plus half signaling RTT) so
/// high-RTT / cellular peers receive `StageSync` and return predicted packets
/// before Stage 1 is torn down, while preserving budget for Stage 2 when the
/// overall timeout is tight.
pub(super) fn compute_stage1_wait_ms(
    is_dual_predict: bool,
    is_simulated: bool,
    local_sig_rtt: u32,
    remote_sig_rtt: u32,
    remaining_ms: u64,
) -> u64 {
    let base = if is_dual_predict {
        if is_simulated { 950 } else { 1200 }
    } else {
        (compute_start_after(local_sig_rtt, remote_sig_rtt) + 700).max(900)
    };
    let cap = remaining_ms.saturating_sub(2500).max(450);
    base.min(cap).min(remaining_ms)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_punch_loop(
    role: Role,
    factory: Arc<dyn UdpSocketFactory>,
    probe: &ProbeResult,
    local_cands: &mut Vec<SignalCandidate>,
    mut pending_upnp: Option<tokio::sync::oneshot::Receiver<Option<UpnpLease>>>,
    active_upnp_lease: &mut Option<UpnpLease>,
    v4_sock_idx: Option<usize>,
    extra_v4_sock_idxs: &[usize],
    v6_sock_idx: Option<usize>,
    local_sig_rtt: u32,
    sig: &Arc<SignalV3Client>,
    sig_rx: &mut mpsc::UnboundedReceiver<PeerSignalEvent>,
    pkt_rx: &mut mpsc::UnboundedReceiver<IncomingPacket>,
    pool: &mut SocketPool,
    crypto: &PunchCrypto,
    opts: &PunchOptions,
    started: Instant,
    stopping: Arc<AtomicBool>,
    telemetry: &mut PunchTelemetry,
) -> Result<WinResult, String> {
    let deadline = tokio::time::Instant::now() + opts.total_timeout;
    let mut remote_hello: Option<HelloPayload> = None;
    let mut remote_cands: Vec<SignalCandidate> = Vec::new();
    let mut remote_cand_kinds: HashMap<SocketAddr, CandidateKind> = HashMap::new();
    let mut stage0_tasks: Vec<JoinHandle<()>> = Vec::new();
    let mut spray_tasks: Vec<JoinHandle<()>> = Vec::new();
    let mut triggered_last: HashMap<(usize, SocketAddr), Instant> = HashMap::new();
    let mut call_me_maybe_last: Option<Instant> = None;
    let mut observed_src_tasks: std::collections::HashSet<(usize, SocketAddr)> =
        std::collections::HashSet::new();
    let mut early_ping_peers: Vec<(usize, SocketAddr)> = Vec::new();
    let mut same_public_ip = false;

    let mut stage: u8 = 0;
    let mut stage_timer = deadline;
    let mut signal_open = true;
    let mut stage1_done = false;
    let mut stage2_done = false;
    let mut stage3_done = false;
    let mut stun_blackhole_tripped = false;

    let mut best_win: Option<WonCandidate> = None;
    let mut converge_at: Option<tokio::time::Instant> = None;
    let mut confirming: Option<(usize, SocketAddr, i32, tokio::time::Instant, u8)> = None;
    let mut confirmed_peers: std::collections::HashSet<(usize, SocketAddr)> =
        std::collections::HashSet::new();
    let mut confirm_failures: HashMap<(usize, SocketAddr), u8> = HashMap::new();
    let mut confirm_cooldown_until: HashMap<(usize, SocketAddr), tokio::time::Instant> =
        HashMap::new();
    let mut source_acked: Option<(usize, SocketAddr, Option<u32>)> = None;
    let mut host_acked: Option<(usize, SocketAddr)> = None;
    let mut host_ack_keepalive: Option<(usize, SocketAddr, PunchFrame, tokio::time::Instant, u8)> =
        None;
    let mut host_confirmed_pairs: std::collections::HashSet<(usize, SocketAddr)> =
        std::collections::HashSet::new();
    let mut peer_punch_win: Option<PunchWinPayload> = None;
    let mut remote_prior_consumed_ports: i32 = 0;
    let mut tx_seq: u64 = 1;
    let mut rx_packets: u64 = 0;
    let mut rx_ping: u64 = 0;
    let mut rx_pong: u64 = 0;
    let mut rx_confirm: u64 = 0;
    let mut rx_ack: u64 = 0;
    let mut confirm_sent: u64 = 0;
    let mut confirm_timeouts: u64 = 0;
    let mut host_confirm_acks: u64 = 0;
    let mut last_spray_sockets: usize = 0;
    let v4_ttl_lock = Arc::new(AsyncMutex::new(()));
    let lan_netmask = probe.v4_iface.as_ref().and_then(|iface| iface.netmask);
    let mut sig_tasks: Vec<JoinHandle<()>> = Vec::new();
    let (stage3_ack_tx, stage3_ack_rx) = tokio::sync::watch::channel(false);
    let enqueue_stage_sync = |sig_tasks: &mut Vec<JoinHandle<()>>, sync: StageSyncPayload| {
        let sig_c = sig.clone();
        sig_tasks.push(tokio::spawn(async move {
            let _ = sig_c.send_stage_sync(&sync).await;
        }));
    };

    let spawn_stage0_for_cand = |cand: &SignalCandidate,
                                 pool: &SocketPool,
                                 tasks: &mut Vec<JoinHandle<()>>,
                                 started: Instant,
                                 crypto: &PunchCrypto,
                                 tx_seq: &mut u64| {
        let target = cand.addr;
        let cand_id = cand.id;
        let is_v6 = target.is_ipv6();
        let is_lan_v4 = cand.kind == CandidateKind::LanV4;
        let sock_idxs: Vec<usize> = if is_v6 {
            v6_sock_idx.into_iter().collect()
        } else if is_lan_v4 {
            v4_sock_idx
                .into_iter()
                .chain(extra_v4_sock_idxs.iter().copied())
                .collect()
        } else {
            v4_sock_idx.into_iter().collect()
        };
        if sock_idxs.is_empty() {
            return;
        }
        let is_wan_v4 = matches!(cand.kind, CandidateKind::SrflxV4 | CandidateKind::UpnpV4);
        for sidx in sock_idxs {
            let sock = pool.entries[sidx].sock.clone();
            let crypto = crypto.clone();
            let ttl_lock = v4_ttl_lock.clone();
            let base_tx = *tx_seq;
            *tx_seq += 16;

            tasks.push(tokio::spawn(async move {
                if is_wan_v4 {
                    {
                        let _guard = ttl_lock.lock().await;
                        let _ = sock.set_ttl_v4(3);
                        let frame = PunchFrame {
                            kind: FrameKind::Ping,
                            stage: 0,
                            flags: 1,
                            tx_id: base_tx,
                            cand_id,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        let _ = sock.send_to(&frame.encode(&crypto), target).await;
                        let _ = sock.set_ttl_v4(64);
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                let schedule_ms = if is_wan_v4 {
                    &[0u64, 100, 260, 520, 900, 1400, 2200, 3400, 4800][..]
                } else {
                    &[0u64, 60, 160, 340, 680, 1100, 2000, 3200][..]
                };
                for (idx, &wait) in schedule_ms.iter().enumerate() {
                    if idx > 0 {
                        let prev = schedule_ms[idx - 1];
                        tokio::time::sleep(Duration::from_millis(wait - prev)).await;
                    }
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 0,
                        flags: 0,
                        tx_id: base_tx + 1 + idx as u64,
                        cand_id,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    if is_wan_v4 {
                        let _guard = ttl_lock.lock().await;
                        let _ = sock.send_to(&frame.encode(&crypto), target).await;
                    } else {
                        let _ = sock.send_to(&frame.encode(&crypto), target).await;
                    }
                }
                // Continue steady Stage 0 keepalives across the full punch timeout window so
                // slow-waking mobile peers or late-opening firewalls still converge.
                let mut ka_idx = schedule_ms.len() as u64;
                loop {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    ka_idx += 1;
                    let frame = PunchFrame {
                        kind: FrameKind::Ping,
                        stage: 0,
                        flags: 0,
                        tx_id: base_tx + 1 + ka_idx,
                        cand_id,
                        send_ts_ms: started.elapsed().as_millis() as u32,
                    };
                    if is_wan_v4 {
                        let _guard = ttl_lock.lock().await;
                        let _ = sock.send_to(&frame.encode(&crypto), target).await;
                    } else {
                        let _ = sock.send_to(&frame.encode(&crypto), target).await;
                    }
                }
            }));
        }
    };

    let local_has_v6_cand = probe.profile.v6_reachable || probe.v6_srflx.is_some();

    let classify_win_path =
        |peer: SocketAddr, stage: u8, kinds: &HashMap<SocketAddr, CandidateKind>| -> String {
            if peer.is_ipv6() {
                return "v6".to_owned();
            }
            match kinds.get(&peer) {
                Some(CandidateKind::LanV4) => "lan_v4".to_owned(),
                Some(CandidateKind::UpnpV4) => "upnp_v4".to_owned(),
                _ if stage == 1 => "predicted".to_owned(),
                _ if stage >= 2 => "birthday".to_owned(),
                _ => "srflx_v4".to_owned(),
            }
        };

    loop {
        telemetry.stage = stage;
        if stopping.load(Ordering::Acquire) {
            abort_all(&mut stage0_tasks).await;
            abort_all(&mut spray_tasks).await;
            abort_all(&mut sig_tasks).await;
            return Err("cancelled".into());
        }
        if tokio::time::Instant::now() >= deadline {
            telemetry.same_public_ip = same_public_ip;
            telemetry.rx_packets = rx_packets;
            abort_all(&mut stage0_tasks).await;
            abort_all(&mut spray_tasks).await;
            abort_all(&mut sig_tasks).await;
            let confirm_diag = if role == Role::Host {
                format!("host_confirm_acks={host_confirm_acks}")
            } else {
                format!("confirm_sent={confirm_sent}, confirm_timeouts={confirm_timeouts}")
            };
            let remote_egress_len = remote_hello
                .as_ref()
                .map(|h| h.nat.v4_egress.len())
                .unwrap_or(0);
            let multiwan_hint = if rx_packets == 0
                && is_multiwan_zero_rx_blocked(
                    probe.profile.v4_kind,
                    probe.profile.v4_egress.len(),
                    remote_hello
                        .as_ref()
                        .map(|h| h.nat.v4_kind)
                        .unwrap_or(NatKind::Unknown),
                    remote_egress_len,
                    rx_packets,
                ) {
                "; hint=multiwan_udp_blocked (上游多出口/CGNAT 拦截 UDP 直连，建议切换 TCP 中继或检查虚拟网卡)"
            } else {
                ""
            };
            return Err(format!(
                "direct punch v3 timed out (local={:?}, remote={:?}, stage={}, remote_delta={:?}, remote_cands={}, rx_packets={}, rx_ping={}, rx_pong={}, rx_confirm={}, rx_ack={}, {}, spray_sockets={}, remote_egress={}){}",
                probe.profile.v4_kind,
                remote_hello.as_ref().map(|h| h.nat.v4_kind),
                stage,
                remote_hello.as_ref().map(|h| h.nat.v4_delta),
                remote_cands.len(),
                rx_packets,
                rx_ping,
                rx_pong,
                rx_confirm,
                rx_ack,
                confirm_diag,
                last_spray_sockets,
                remote_egress_len,
                multiwan_hint
            ));
        }

        // Source confirms winning candidate once convergence window elapses
        if role == Role::Source {
            if let (Some(win), Some(conv_t)) = (best_win.as_ref(), converge_at) {
                if confirming.is_none() && tokio::time::Instant::now() >= conv_t {
                    confirmed_peers.insert((win.sock_idx, win.peer));
                    confirming = Some((
                        win.sock_idx,
                        win.peer,
                        win.score,
                        tokio::time::Instant::now(),
                        0,
                    ));
                }
            }
            if let Some((sidx, peer, _score, ref mut next_send, ref mut count)) = confirming {
                if tokio::time::Instant::now() >= *next_send {
                    if *count >= 24 {
                        // Timed out confirming: record failure and cool down/penalize this path
                        // so subsequent Pongs try another candidate instead of looping on a dead one.
                        confirm_timeouts = confirm_timeouts.saturating_add(1);
                        let fails = confirm_failures
                            .entry((sidx, peer))
                            .and_modify(|c| *c = c.saturating_add(1))
                            .or_insert(1);
                        let cooldown_ms = (2000u64.saturating_mul(u64::from(*fails))).min(6000);
                        confirm_cooldown_until.insert(
                            (sidx, peer),
                            tokio::time::Instant::now() + Duration::from_millis(cooldown_ms),
                        );
                        // Keep in confirmed_peers for late ConfirmAck and allow another path.
                        confirming = None;
                        best_win = None;
                        converge_at = None;
                    } else {
                        let frame = PunchFrame {
                            kind: FrameKind::Confirm,
                            stage,
                            flags: 0,
                            tx_id: tx_seq,
                            cand_id: 0,
                            send_ts_ms: started.elapsed().as_millis() as u32,
                        };
                        tx_seq += 1;
                        let sock = pool.entries[sidx].sock.clone();
                        let _ = sock.send_to(&frame.encode(crypto), peer).await;
                        confirm_sent = confirm_sent.saturating_add(1);
                        *count += 1;
                        *next_send = tokio::time::Instant::now() + Duration::from_millis(80);
                    }
                }
            }
        }

        // Host periodically resends ConfirmAck while waiting for Source's PunchWin or QUIC Initial
        // so bursty ConfirmAck loss after Source stops sending Confirm cannot cause split-brain timeout.
        if role == Role::Host {
            if let Some((sidx, peer, ack_frame, ref mut next_send, ref mut count)) =
                host_ack_keepalive
            {
                if tokio::time::Instant::now() >= *next_send {
                    if *count >= 32 {
                        host_ack_keepalive = None;
                    } else {
                        let sock = pool.entries[sidx].sock.clone();
                        let _ = sock.send_to(&ack_frame.encode(crypto), peer).await;
                        host_confirm_acks = host_confirm_acks.saturating_add(1);
                        *count += 1;
                        *next_send = tokio::time::Instant::now() + Duration::from_millis(120);
                    }
                }
            }
        }

        // Source stage progression scheduler
        if role == Role::Source && confirming.is_none() && best_win.is_none() {
            if let Some(ref r_hello) = remote_hello {
                let now = tokio::time::Instant::now();
                if stage == 0 && now >= stage_timer {
                    stage_timer = deadline;
                    let local_kind = probe.profile.v4_kind;
                    let remote_kind = r_hello.nat.v4_kind;
                    let any_easy_sym = local_kind.is_easy_sym() || remote_kind.is_easy_sym();
                    let any_sym = local_kind.is_symmetric() || remote_kind.is_symmetric();
                    let any_multi_or_unknown =
                        matches!(local_kind, NatKind::MultiWan | NatKind::Unknown)
                            || matches!(remote_kind, NatKind::MultiWan | NatKind::Unknown);

                    if any_easy_sym && !stage1_done {
                        stage = 1;
                        stage1_done = true;
                        let mode = if local_kind.is_easy_sym() && remote_kind.is_easy_sym() {
                            SyncMode::DualPredict
                        } else {
                            SyncMode::PredictDelta
                        };
                        let peer_srflx_list = all_v4_srflx(&remote_cands);
                        let local_srflx = probe.v4_srflx.first().copied();
                        let fresh_enough = started.elapsed() < Duration::from_millis(500);

                        if mode == SyncMode::PredictDelta {
                            if remote_kind.is_easy_sym() {
                                remote_prior_consumed_ports =
                                    remote_prior_consumed_ports.saturating_add(16);
                            }
                            if !local_kind.is_easy_sym()
                                && remote_kind.is_easy_sym()
                                && factory.is_simulated()
                                && fresh_enough
                                && r_hello.nat.v4_anchor.is_some()
                            {
                                // Zero-extra-RTT PredictDelta: Source is Cone, Host is SymEasy; use Host's Hello anchor immediately.
                                let host_anchor = r_hello.nat.v4_anchor.unwrap();
                                let start_after =
                                    compute_start_after(local_sig_rtt, r_hello.signal_rtt_ms);
                                let sync = StageSyncPayload {
                                    stage: 1,
                                    mode: SyncMode::PredictDelta,
                                    start_after_ms: start_after,
                                    anchor_addr: Some(host_anchor),
                                    delta: r_hello.nat.v4_delta,
                                    spray_sockets: 8,
                                    probe_count: 192, // signals fast zero-RTT mode to Host
                                    port_pool: r_hello.nat.v4_port_hint,
                                    secondary_anchors: r_hello.nat.v4_secondary_pools.clone(),
                                };
                                enqueue_stage_sync(&mut sig_tasks, sync);
tokio::task::yield_now().await;
                                if let Some(sidx) = v4_sock_idx {
                                    launch_cone_predict_sweep(
                                        pool.entries[sidx].sock.clone(),
                                        host_anchor,
                                        r_hello.nat.v4_delta,
                                        &r_hello.nat.v4_secondary_pools,
                                        start_after,
                                        160,
                                        factory.is_simulated(),
                                        started,
                                        crypto,
                                        &mut spray_tasks,
                                    );
                                }
                            } else {
                                let (anchor, eff_delta, eff_secondaries) = if local_kind.is_easy_sym()
                                {
                                    if factory.is_simulated()
                                        && fresh_enough
                                        && probe.profile.v4_anchor.is_some()
                                    {
                                        (
                                            probe.profile.v4_anchor,
                                            probe.profile.v4_delta,
                                            probe.profile.v4_secondary_pools.clone(),
                                        )
                                    } else {
                                        let refreshed =
                                            refresh_for_kind(factory.as_ref(), probe).await;
                                        if should_trip_stun_blackhole_breaker(probe, refreshed) {
                                            stun_blackhole_tripped = true;
                                            stage2_done = true;
                                            stage3_done = true;
                                            (None, probe.profile.v4_delta, Vec::new())
                                        } else {
                                            let (a, d, s) =
                                                apply_refreshed_anchor(probe, refreshed);
                                            (a.or(local_srflx), d, s)
                                        }
                                    }
                                } else {
                                    (None, probe.profile.v4_delta, Vec::new())
                                };
                                if !stun_blackhole_tripped {
                                    let start_after =
                                        compute_start_after(local_sig_rtt, r_hello.signal_rtt_ms);
                                    let sync = StageSyncPayload {
                                        stage: 1,
                                        mode: SyncMode::PredictDelta,
                                        start_after_ms: start_after,
                                        anchor_addr: anchor,
                                        delta: eff_delta,
                                        spray_sockets: 16,
                                        probe_count: 160,
                                        port_pool: probe.profile.v4_port_hint,
                                        secondary_anchors: eff_secondaries,
                                    };
                                    enqueue_stage_sync(&mut sig_tasks, sync);
                                    tokio::task::yield_now().await;

                                    if local_kind.is_easy_sym() && !remote_kind.is_easy_sym() {
                                        if !peer_srflx_list.is_empty() {
                                            launch_sym_easy_side(
                                                factory.as_ref(),
                                                probe,
                                                pool,
                                                &mut spray_tasks,
                                                peer_srflx_list,
                                                start_after,
                                                16,
                                                v4_ttl_lock.clone(),
                                                started,
                                                crypto,
                                            );
                                        }
                                    }
                                }
                            }
                        } else if fresh_enough
                            && probe.profile.v4_anchor.is_some()
                            && r_hello.nat.v4_anchor.is_some()
                        {
                            // Zero-extra-RTT EasyTier multi-socket convergence DualPredict.
                            let n_sockets = dual_predict_socket_count(factory.as_ref());
                            remote_prior_consumed_ports =
                                remote_prior_consumed_ports.saturating_add(n_sockets as i32);
                            let src_anchor = probe.profile.v4_anchor.unwrap();
                            let host_anchor = r_hello.nat.v4_anchor.unwrap();
                            let src_pools = 1 + probe.profile.v4_secondary_pools.len();
                            let src_target = compute_dual_predict_target_for_pools(
                                src_anchor,
                                probe.profile.v4_delta,
                                n_sockets,
                                src_pools,
                            );
                            let src_sec_targets: Vec<SecondaryPoolAnchor> = probe
                                .profile
                                .v4_secondary_pools
                                .iter()
                                .map(|sec| {
                                    let anchor = if sec.delta != 0 {
                                        compute_dual_predict_target_for_pools(
                                            sec.anchor, sec.delta, n_sockets, src_pools,
                                        )
                                    } else {
                                        sec.anchor
                                    };
                                    SecondaryPoolAnchor { anchor, delta: 0 }
                                })
                                .collect();
                            let host_pools = 1 + r_hello.nat.v4_secondary_pools.len();
                            let mut host_targets = vec![compute_dual_predict_target_for_pools(
                                host_anchor,
                                r_hello.nat.v4_delta,
                                n_sockets,
                                host_pools,
                            )];
                            for sec in &r_hello.nat.v4_secondary_pools {
                                let t = if sec.delta != 0 {
                                    compute_dual_predict_target_for_pools(
                                        sec.anchor, sec.delta, n_sockets, host_pools,
                                    )
                                } else {
                                    sec.anchor
                                };
                                if !host_targets.contains(&t) {
                                    host_targets.push(t);
                                }
                            }
                            let sync = StageSyncPayload {
                                stage: 1,
                                mode: SyncMode::DualPredict,
                                start_after_ms: 0,
                                anchor_addr: Some(src_target),
                                delta: 0,
                                spray_sockets: n_sockets,
                                probe_count: 256, // signals zero-RTT DualPredict to Host
                                port_pool: probe.profile.v4_port_hint,
                                secondary_anchors: src_sec_targets,
                            };
                            enqueue_stage_sync(&mut sig_tasks, sync);
                            tokio::task::yield_now().await;
                            launch_dual_predict_side(
                                factory.as_ref(),
                                probe,
                                pool,
                                &mut spray_tasks,
                                host_targets,
                                n_sockets,
                                0,
                                started,
                                crypto,
                            );
                        } else {
                            let n_sockets = dual_predict_socket_count(factory.as_ref());
                            let refreshed = refresh_for_kind(factory.as_ref(), probe).await;
                            if should_trip_stun_blackhole_breaker(probe, refreshed) {
                                stun_blackhole_tripped = true;
                                stage2_done = true;
                                stage3_done = true;
                            } else {
                                remote_prior_consumed_ports =
                                    remote_prior_consumed_ports.saturating_add(n_sockets as i32);
                                let (base_anchor, eff_delta, eff_secondaries) =
                                    apply_refreshed_anchor(probe, refreshed);
                                let base_anchor = base_anchor.or(local_srflx);
                                let src_pools = 1 + eff_secondaries.len();
                                let src_target = base_anchor.map(|b| {
                                    compute_dual_predict_target_for_pools(
                                        b,
                                        eff_delta,
                                        n_sockets,
                                        src_pools,
                                    )
                                });
                                let src_sec_targets: Vec<SecondaryPoolAnchor> = eff_secondaries
                                    .iter()
                                    .map(|sec| {
                                        let anchor = if sec.delta != 0 {
                                            compute_dual_predict_target_for_pools(
                                                sec.anchor, sec.delta, n_sockets, src_pools,
                                            )
                                        } else {
                                            sec.anchor
                                        };
                                        SecondaryPoolAnchor { anchor, delta: 0 }
                                    })
                                    .collect();
                                let sync = StageSyncPayload {
                                    stage: 1,
                                    mode: SyncMode::DualPredict,
                                    start_after_ms: 0,
                                    anchor_addr: src_target,
                                    delta: 0,
                                    spray_sockets: n_sockets,
                                    probe_count: 128,
                                    port_pool: probe.profile.v4_port_hint,
                                    secondary_anchors: src_sec_targets,
                                };
                                enqueue_stage_sync(&mut sig_tasks, sync);
                                tokio::task::yield_now().await;
                            }
                        }
                        let now_after_s1 = tokio::time::Instant::now();
                        let remaining_ms = deadline
                            .saturating_duration_since(now_after_s1)
                            .as_millis() as u64;
                        let stage1_wait_ms = compute_stage1_wait_ms(
                            local_kind.is_easy_sym() && remote_kind.is_easy_sym(),
                            factory.is_simulated(),
                            local_sig_rtt,
                            r_hello.signal_rtt_ms,
                            remaining_ms,
                        );
                        let effective_s1_ms = if !factory.is_simulated()
                            && local_kind.is_easy_sym()
                            && !remote_kind.is_easy_sym()
                        {
                            // B -> A (Source=SymEasy, Host=Cone): Host does not send a StageSync
                            // reply, so grant the full two-pass Cone sweep window (start_after + 1100ms)
                            // directly at Stage 1 launch (matching A -> B's 1100ms extension).
                            let sym_src_ms = compute_start_after(local_sig_rtt, r_hello.signal_rtt_ms)
                                .saturating_add(1100);
                            stage1_wait_ms.max(sym_src_ms.min(remaining_ms.saturating_sub(1800).max(stage1_wait_ms)))
                        } else {
                            stage1_wait_ms
                        };
                        stage_timer = now_after_s1 + Duration::from_millis(effective_s1_ms);
                    } else if (any_sym || any_multi_or_unknown)
                        && !opts.disable_sym_birthday
                        && !stun_blackhole_tripped
                        && !stage2_done
                        && !should_skip_public_spray_no_hairpin(same_public_ip, rx_packets)
                    {
                        stage = 2;
                        stage2_done = true;
                        let (local_start_after, peer_start_after) = compute_birthday_start_delays(
                            role,
                            local_kind,
                            remote_kind,
                            factory.is_simulated(),
                            local_sig_rtt,
                            r_hello.signal_rtt_ms,
                        );
                        let (spray_sockets, probe_count) = birthday_params(factory.as_ref());
                        last_spray_sockets = spray_sockets;
                        let sync = StageSyncPayload {
                            stage: 2,
                            mode: SyncMode::BirthdaySpray,
                            start_after_ms: peer_start_after,
                            anchor_addr: None,
                            delta: 0,
                            spray_sockets,
                            probe_count,
                            port_pool: probe.profile.v4_port_hint,
                            secondary_anchors: Vec::new(),
                        };
                        enqueue_stage_sync(&mut sig_tasks, sync);
                        tokio::task::yield_now().await;
                        launch_birthday_side(
                            role,
                            factory.as_ref(),
                            probe,
                            &r_hello.nat,
                            all_v4_srflx(&remote_cands),
                            local_start_after,
                            spray_sockets,
                            probe_count,
                            remote_prior_consumed_ports,
                            pool,
                            &mut spray_tasks,
                            started,
                            crypto,
                        );
                        let now_after_s2 = tokio::time::Instant::now();
                        let remaining_ms = deadline
                            .saturating_duration_since(now_after_s2)
                            .as_millis() as u64;
                        let s2_cap = if should_enable_stage3_swap(
                            probe.profile.v4_kind,
                            r_hello.nat.v4_kind,
                            r_hello.stage3_swap,
                        ) {
                            None
                        } else {
                            multiwan_zero_rx_stage2_cap_ms(
                                probe.profile.v4_kind,
                                probe.profile.v4_egress.len(),
                                r_hello.nat.v4_kind,
                                r_hello.nat.v4_egress.len(),
                                rx_packets,
                                factory.is_simulated(),
                            )
                        };
                        stage_timer = match compute_stage2_window_ms(
                            probe.profile.v4_kind,
                            r_hello.nat.v4_kind,
                            r_hello.stage3_swap,
                            remaining_ms,
                        ) {
                            Some(s2_window) => {
                                let eff = s2_cap.map(|c| s2_window.min(c)).unwrap_or(s2_window);
                                now_after_s2 + Duration::from_millis(eff)
                            }
                            None => match s2_cap {
                                Some(cap) => now_after_s2 + Duration::from_millis(cap.min(remaining_ms)),
                                None => now_after_s2 + opts.total_timeout,
                            },
                        };
                    } else if !opts.disable_sym_birthday
                        && !stun_blackhole_tripped
                        && !stage2_done
                        && !should_skip_public_spray_no_hairpin(same_public_ip, rx_packets)
                        && !all_v4_srflx(&remote_cands).is_empty()
                    {
                        // Both sides looked Cone/Open, yet Stage 0 failed for 4.5s (e.g., hidden
                        // symmetric NAT, legacy peer misclassified as Cone, or carrier port drift).
                        // Escalate to a gentle BirthdaySpray fallback instead of idling until timeout.
                        stage = 2;
                        stage2_done = true;
                        let (local_start_after, peer_start_after) = compute_birthday_start_delays(
                            role,
                            local_kind,
                            remote_kind,
                            factory.is_simulated(),
                            local_sig_rtt,
                            r_hello.signal_rtt_ms,
                        );
                        let (max_sockets, probe_count) = birthday_params(factory.as_ref());
                        let gentle_sockets = max_sockets.min(48);
                        last_spray_sockets = gentle_sockets;
                        let sync = StageSyncPayload {
                            stage: 2,
                            mode: SyncMode::BirthdaySpray,
                            start_after_ms: peer_start_after,
                            anchor_addr: None,
                            delta: 0,
                            spray_sockets: gentle_sockets,
                            probe_count,
                            port_pool: probe.profile.v4_port_hint,
                            secondary_anchors: Vec::new(),
                        };
                        enqueue_stage_sync(&mut sig_tasks, sync);
                        tokio::task::yield_now().await;
                        launch_birthday_side(
                            role,
                            factory.as_ref(),
                            probe,
                            &r_hello.nat,
                            all_v4_srflx(&remote_cands),
                            local_start_after,
                            gentle_sockets,
                            probe_count,
                            remote_prior_consumed_ports,
                            pool,
                            &mut spray_tasks,
                            started,
                            crypto,
                        );
                        let now_after_s2 = tokio::time::Instant::now();
                        let remaining_ms = deadline
                            .saturating_duration_since(now_after_s2)
                            .as_millis() as u64;
                        let s2_cap = if should_enable_stage3_swap(
                            probe.profile.v4_kind,
                            r_hello.nat.v4_kind,
                            r_hello.stage3_swap,
                        ) {
                            None
                        } else {
                            multiwan_zero_rx_stage2_cap_ms(
                                probe.profile.v4_kind,
                                probe.profile.v4_egress.len(),
                                r_hello.nat.v4_kind,
                                r_hello.nat.v4_egress.len(),
                                rx_packets,
                                factory.is_simulated(),
                            )
                        };
                        stage_timer = match compute_stage2_window_ms(
                            probe.profile.v4_kind,
                            r_hello.nat.v4_kind,
                            r_hello.stage3_swap,
                            remaining_ms,
                        ) {
                            Some(s2_window) => {
                                let eff = s2_cap.map(|c| s2_window.min(c)).unwrap_or(s2_window);
                                now_after_s2 + Duration::from_millis(eff)
                            }
                            None => match s2_cap {
                                Some(cap) => now_after_s2 + Duration::from_millis(cap.min(remaining_ms)),
                                None => now_after_s2 + opts.total_timeout,
                            },
                        };
                    }
                } else if stage == 1
                    && now >= stage_timer
                    && !opts.disable_sym_birthday
                    && !stun_blackhole_tripped
                    && !stage2_done
                    && !should_skip_public_spray_no_hairpin(same_public_ip, rx_packets)
                {
                    stage = 2;
                    stage2_done = true;
                    abort_all(&mut spray_tasks).await;
                    if probe.profile.v4_kind.is_easy_sym() && r_hello.nat.v4_kind.is_easy_sym() {
                        let n_sockets = dual_predict_socket_count(factory.as_ref());
                        let refreshed = refresh_for_kind(factory.as_ref(), probe).await;
                        if should_trip_stun_blackhole_breaker(probe, refreshed) {
                            stun_blackhole_tripped = true;
                            stage3_done = true;
                            stage_timer = deadline;
                        } else {
                            remote_prior_consumed_ports =
                                remote_prior_consumed_ports.saturating_add(n_sockets as i32);
                            let (base_anchor, src_delta, src_secondaries) =
                                apply_refreshed_anchor(probe, refreshed);
                            let src_pools = 1 + src_secondaries.len();
                            let src_target = base_anchor.map(|b| {
                                compute_dual_predict_target_for_pools(
                                    b,
                                    src_delta,
                                    n_sockets,
                                    src_pools,
                                )
                            });
                            let src_sec_targets: Vec<SecondaryPoolAnchor> = src_secondaries
                                .iter()
                                .map(|sec| {
                                    let anchor = if sec.delta != 0 {
                                        compute_dual_predict_target_for_pools(
                                            sec.anchor, sec.delta, n_sockets, src_pools,
                                        )
                                    } else {
                                        sec.anchor
                                    };
                                    SecondaryPoolAnchor { anchor, delta: 0 }
                                })
                                .collect();
                            let sync = StageSyncPayload {
                                stage: 2,
                                mode: SyncMode::DualPredict,
                                start_after_ms: 0,
                                anchor_addr: src_target,
                                delta: 0,
                                spray_sockets: n_sockets,
                                probe_count: 128,
                                port_pool: probe.profile.v4_port_hint,
                                secondary_anchors: src_sec_targets,
                            };
                            enqueue_stage_sync(&mut sig_tasks, sync);
                            tokio::task::yield_now().await;
                            let stage2_wait_ms = if factory.is_simulated() { 700 } else { 850 };
                            stage_timer =
                                tokio::time::Instant::now() + Duration::from_millis(stage2_wait_ms);
                        }
                    } else {
                        let (local_start_after, peer_start_after) = if !probe.profile.v4_kind.is_easy_sym()
                            && r_hello.nat.v4_kind.is_easy_sym()
                        {
                            (0u64, if factory.is_simulated() { 120u64 } else { 280u64 })
                        } else {
                            compute_birthday_start_delays(
                                role,
                                probe.profile.v4_kind,
                                r_hello.nat.v4_kind,
                                factory.is_simulated(),
                                local_sig_rtt,
                                r_hello.signal_rtt_ms,
                            )
                        };
                        let (spray_sockets, probe_count) = birthday_params(factory.as_ref());
                        last_spray_sockets = spray_sockets;
                        let sync = StageSyncPayload {
                            stage: 2,
                            mode: SyncMode::BirthdaySpray,
                            start_after_ms: peer_start_after,
                            anchor_addr: None,
                            delta: 0,
                            spray_sockets,
                            probe_count,
                            port_pool: probe.profile.v4_port_hint,
                            secondary_anchors: Vec::new(),
                        };
                        enqueue_stage_sync(&mut sig_tasks, sync);
tokio::task::yield_now().await;
                        launch_birthday_side(
                            role,
                            factory.as_ref(),
                            probe,
                            &r_hello.nat,
                            all_v4_srflx(&remote_cands),
                            local_start_after,
                            spray_sockets,
                            probe_count,
                            remote_prior_consumed_ports,
                            pool,
                            &mut spray_tasks,
                            started,
                            crypto,
                        );
                        let now_after_s2 = tokio::time::Instant::now();
                        let remaining_ms = deadline
                            .saturating_duration_since(now_after_s2)
                            .as_millis() as u64;
                        let s2_cap = if should_enable_stage3_swap(
                            probe.profile.v4_kind,
                            r_hello.nat.v4_kind,
                            r_hello.stage3_swap,
                        ) {
                            None
                        } else {
                            multiwan_zero_rx_stage2_cap_ms(
                                probe.profile.v4_kind,
                                probe.profile.v4_egress.len(),
                                r_hello.nat.v4_kind,
                                r_hello.nat.v4_egress.len(),
                                rx_packets,
                                factory.is_simulated(),
                            )
                        };
                        stage_timer = match compute_stage2_window_ms(
                            probe.profile.v4_kind,
                            r_hello.nat.v4_kind,
                            r_hello.stage3_swap,
                            remaining_ms,
                        ) {
                            Some(s2_window) => now_after_s2
                                + Duration::from_millis(
                                    s2_cap.map_or(s2_window, |cap| s2_window.min(cap)),
                                ),
                            None => {
                                if !should_enable_stage3_swap(
                                    probe.profile.v4_kind,
                                    r_hello.nat.v4_kind,
                                    r_hello.stage3_swap,
                                ) {
                                    stage3_done = true;
                                }
                                now_after_s2
                                    + s2_cap
                                        .map(Duration::from_millis)
                                        .unwrap_or(opts.total_timeout)
                            }
                        };
                    }
                } else if stage == 2
                    && now >= stage_timer
                    && !factory.is_simulated()
                    && !should_enable_stage3_swap(
                        probe.profile.v4_kind,
                        r_hello.nat.v4_kind,
                        r_hello.stage3_swap,
                    )
                    && is_multiwan_zero_rx_blocked(
                        probe.profile.v4_kind,
                        probe.profile.v4_egress.len(),
                        r_hello.nat.v4_kind,
                        r_hello.nat.v4_egress.len(),
                        rx_packets,
                    )
                {
                    // Fast circuit breaker: MultiWan (egress >= 2) with zero inbound UDP
                    // packets across Stage 0 + Stage 2 indicates upstream UDP blocking;
                    // abort spray immediately instead of burning 20k+ packets in Stage 3.
                    telemetry.same_public_ip = same_public_ip;
                    telemetry.rx_packets = rx_packets;
                    abort_all(&mut stage0_tasks).await;
                    abort_all(&mut spray_tasks).await;
                    abort_all(&mut sig_tasks).await;
                    return Err(format!(
                        "direct punch v3 aborted by multiwan_zero_rx_breaker (local={:?}, local_egress={}, remote={:?}, remote_egress={}, stage={}, rx_packets=0; hint=multiwan_udp_blocked 上游多出口/CGNAT 拦截 UDP 直连，建议切换 TCP 中继或检查虚拟网卡)",
                        probe.profile.v4_kind,
                        probe.profile.v4_egress.len(),
                        r_hello.nat.v4_kind,
                        r_hello.nat.v4_egress.len(),
                        stage,
                    ));
                } else if stage == 2
                    && now >= stage_timer
                    && !opts.disable_sym_birthday
                    && !stun_blackhole_tripped
                    && !stage3_done
                    && !should_skip_public_spray_no_hairpin(same_public_ip, rx_packets)
                {
                    stage = 3;
                    stage3_done = true;
                    abort_all(&mut spray_tasks).await;
                    let (max_sockets, probe_count) = birthday_params(factory.as_ref());
                    let gentle_sockets = max_sockets.min(48);
                    last_spray_sockets = gentle_sockets;
                    let local_kind_s3 = probe.profile.v4_kind;
                    let remote_kind_s3 = r_hello.nat.v4_kind;
                    let swap_roles =
                        should_enable_stage3_swap(local_kind_s3, remote_kind_s3, r_hello.stage3_swap);
                    let (local_start_after, peer_start_after) = if swap_roles {
                        let normal_hard =
                            is_hard_birthday_side(role, local_kind_s3, remote_kind_s3);
                        if !normal_hard {
                            (0, if factory.is_simulated() { 40 } else { 120 })
                        } else {
                            let local_wait = if factory.is_simulated() {
                                80
                            } else {
                                (compute_start_after(local_sig_rtt, r_hello.signal_rtt_ms) + 180)
                                    .min(400)
                            };
                            (local_wait, 0)
                        }
                    } else {
                        (0, 40)
                    };
                    let sync = StageSyncPayload {
                        stage: 3,
                        mode: SyncMode::BirthdaySpray,
                        start_after_ms: peer_start_after,
                        anchor_addr: None,
                        delta: 0,
                        spray_sockets: gentle_sockets,
                        probe_count,
                        port_pool: probe.profile.v4_port_hint,
                        secondary_anchors: Vec::new(),
                    };
                    sig_tasks.push(tokio::spawn(send_stage3_sync_with_retries(
                        sig.clone(),
                        sync,
                        stage3_ack_rx.clone(),
                        STAGE3_SYNC_RETRY_DELAYS_MS,
                    )));
                    tokio::task::yield_now().await;
                    launch_birthday_side_with_opts(
                        role,
                        factory.as_ref(),
                        probe,
                        &r_hello.nat,
                        all_v4_srflx(&remote_cands),
                        local_start_after,
                        gentle_sockets,
                        probe_count,
                        remote_prior_consumed_ports,
                        pool,
                        &mut spray_tasks,
                        started,
                        crypto,
                        swap_roles,
                        true,
                    );
                    stage_timer = tokio::time::Instant::now() + opts.total_timeout;
                }
            }
        }

        let next_tick = [
            Some(deadline),
            if role == Role::Source && remote_hello.is_some() && confirming.is_none() && best_win.is_none()
                && (stage == 0 || (stage == 1 && !opts.disable_sym_birthday && !stage2_done) || (stage == 2 && !opts.disable_sym_birthday && !stage3_done)) {
                Some(stage_timer)
            } else {
                None
            },
            converge_at.filter(|_| confirming.is_none()),
            confirming.map(|(_, _, _, t, _)| t),
            host_ack_keepalive.map(|(_, _, _, t, _)| t),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(deadline);

        tokio::select! {
            _ = tokio::time::sleep_until(next_tick) => {}

            upnp_res = async {
                if let Some(rx) = pending_upnp.as_mut() {
                    rx.await.ok().flatten()
                } else {
                    std::future::pending().await
                }
            }, if pending_upnp.is_some() => {
                pending_upnp = None;
                if let Some(lease) = upnp_res {
                    // UPnP mapping succeeded; immediately stop any active blind spray so router
                    // conntrack tables are not flooded while direct UPnP handshaking proceeds.
                    abort_all(&mut spray_tasks).await;
                    let ext = lease.external;
                    *active_upnp_lease = Some(lease);
                    let next_id = local_cands.iter().map(|c| c.id).max().unwrap_or(0) + 1;
                    let cand = SignalCandidate {
                        id: next_id,
                        kind: CandidateKind::UpnpV4,
                        addr: ext,
                        pri: 220,
                    };
                    local_cands.push(cand.clone());
                    let sig_c = sig.clone();
                    tokio::spawn(async move {
                        let _ = sig_c.send_candidates(&CandidatesPayload { candidates: vec![cand] }).await;
                    });
                } else if role == Role::Source && stage == 0 && remote_hello.is_some() {
                    // UPnP finished with no mapping; no need to wait out the full 250ms UPnP grace.
                    let accel = tokio::time::Instant::now() + Duration::from_millis(40);
                    if stage_timer > accel && stage_timer < deadline {
                        stage_timer = accel;
                    }
                }
            }

            ev = sig_rx.recv(), if signal_open => {
                match ev {
                    Some(PeerSignalEvent::PeerFallbackV2) | Some(PeerSignalEvent::V3Unsupported) => {
                        abort_all(&mut stage0_tasks).await;
                        abort_all(&mut spray_tasks).await;
                        abort_all(&mut sig_tasks).await;
                        return Ok(WinResult::FallbackToV2);
                    }
                    Some(PeerSignalEvent::PeerCancelled) => {
                        abort_all(&mut stage0_tasks).await;
                        abort_all(&mut spray_tasks).await;
                        abort_all(&mut sig_tasks).await;
                        return Err("cancelled".into());
                    }
                    Some(PeerSignalEvent::Closed(msg)) => {
                        if remote_hello.is_none() {
                            abort_all(&mut stage0_tasks).await;
                            abort_all(&mut spray_tasks).await;
                            abort_all(&mut sig_tasks).await;
                            return Err(msg);
                        }
                    }
                    Some(PeerSignalEvent::Hello(h)) => {
                        let first_hello = remote_hello.is_none();
                        let mut new_cands = Vec::new();
                        for c in &h.candidates {
                            if !crate::net_iface::usable(c.addr.ip()) {
                                continue;
                            }
                            if remote_cand_kinds.insert(c.addr, c.kind).is_none() {
                                remote_cands.push(c.clone());
                                new_cands.push(c.clone());
                            }
                        }
                        for c in &new_cands {
                            if c.kind != CandidateKind::LanV4
                                || is_plausible_lan_target(
                                    &probe.lan_v4,
                                    &probe.v4_srflx,
                                    lan_netmask,
                                    c,
                                    &remote_cands,
                                )
                            {
                                spawn_stage0_for_cand(
                                    c,
                                    pool,
                                    &mut stage0_tasks,
                                    started,
                                    crypto,
                                    &mut tx_seq,
                                );
                            }
                        }
                        if shares_exact_public_v4(&probe.v4_srflx, &remote_cands) {
                            same_public_ip = true;
                        }
                        if first_hello {
                            // Re-ping any direct UDP peers that punched through before signaling
                            // Hello arrived so their NAT-mapped endpoints converge even if their
                            // initial 720ms reinforcement burst already finished.
                            for (sidx, peer) in early_ping_peers.drain(..) {
                                if !remote_cand_kinds.contains_key(&peer)
                                    && sidx < pool.entries.len()
                                {
                                    let sock_c = pool.entries[sidx].sock.clone();
                                    let crypto_c = crypto.clone();
                                    let base_tx = tx_seq;
                                    tx_seq += 16;
                                    let cur_stage = stage;
                                    stage0_tasks.push(tokio::spawn(async move {
                                        for round in 0..6u64 {
                                            if round > 0 {
                                                tokio::time::sleep(Duration::from_millis(150)).await;
                                            }
                                            let ping = PunchFrame {
                                                kind: FrameKind::Ping,
                                                stage: cur_stage,
                                                flags: 0,
                                                tx_id: base_tx + round,
                                                cand_id: 0,
                                                send_ts_ms: started.elapsed().as_millis() as u32,
                                            };
                                            let _ = sock_c.send_to(&ping.encode(&crypto_c), peer).await;
                                        }
                                    }));
                                }
                            }
                            telemetry.remote_nat = Some(h.nat.v4_kind);
                            telemetry.remote_delta = Some(h.nat.v4_delta);
                            telemetry.remote_v6 = Some(h.nat.v6_reachable);
                            telemetry.remote_upnp = Some(h.nat.upnp_mapped);

                            let plausible_lan = has_plausible_lan(
                                &probe.lan_v4,
                                &probe.v4_srflx,
                                lan_netmask,
                                &remote_cands,
                            );
                            let remote_has_v6_cand = h.nat.v6_reachable
                                || remote_cands
                                    .iter()
                                    .any(|c| c.kind == CandidateKind::SrflxV6);
                            let both_v6 = local_has_v6_cand && remote_has_v6_cand;
                            let has_open_or_upnp = probe.profile.upnp_mapped
                                || h.nat.upnp_mapped
                                || probe.profile.v4_kind == NatKind::Open
                                || h.nat.v4_kind == NatKind::Open;
                            let has_fast_path = plausible_lan || both_v6 || has_open_or_upnp;
                            let local_kind = probe.profile.v4_kind;
                            let remote_kind = h.nat.v4_kind;
                            let any_multi_or_unknown =
                                matches!(local_kind, NatKind::MultiWan | NatKind::Unknown)
                                    || matches!(remote_kind, NatKind::MultiWan | NatKind::Unknown);
                            let stage0_ms = if !has_fast_path
                                && (local_kind.is_symmetric() || remote_kind.is_symmetric())
                            {
                                if pending_upnp.is_some() {
                                    250
                                } else {
                                    40
                                }
                            } else if plausible_lan
                                && (local_kind.is_symmetric() || remote_kind.is_symmetric())
                            {
                                200
                            } else if both_v6
                                && !plausible_lan
                                && !has_open_or_upnp
                                && (local_kind.is_symmetric() || remote_kind.is_symmetric())
                            {
                                650
                            } else if !has_fast_path && any_multi_or_unknown {
                                500
                            } else if !local_kind.is_symmetric()
                                && !remote_kind.is_symmetric()
                                && !any_multi_or_unknown
                            {
                                1800
                            } else {
                                850
                            };
                            stage_timer = tokio::time::Instant::now() + Duration::from_millis(stage0_ms);
                            if role == Role::Source && !h.fingerprint.is_empty() {
                                if let Some((win_idx, win_peer, host_cand_id)) = source_acked {
                                    telemetry.stage = stage;
                                    telemetry.win_path = Some(classify_win_path(
                                        win_peer,
                                        stage,
                                        &remote_cand_kinds,
                                    ));
                                    let sig_win = sig.clone();
                                    tokio::spawn(async move {
                                        let _ = tokio::time::timeout(
                                            Duration::from_millis(1500),
                                            sig_win.send_punch_win(&PunchWinPayload {
                                                cand_addr: win_peer,
                                                host_cand_id,
                                            }),
                                        )
                                        .await;
                                    });
                                    abort_all(&mut stage0_tasks).await;
                                    abort_all(&mut spray_tasks).await;
                                    abort_all(&mut sig_tasks).await;
                                    return Ok(WinResult::Won {
                                        sock_idx: win_idx,
                                        peer: win_peer,
                                        fingerprint: h.fingerprint,
                                        initial_packet: None,
                                    });
                                }
                            }
                            remote_hello = Some(h);
                        } else if let Some(ref mut prev) = remote_hello {
                            // Peer reclassified its NAT via extra_stun after initial Hello:
                            // upgrade Unknown NAT or richer secondary/egress info immediately.
                            let upgraded_from_unknown =
                                prev.nat.v4_kind == NatKind::Unknown && h.nat.v4_kind != NatKind::Unknown;
                            let richer_pools =
                                h.nat.v4_secondary_pools.len() > prev.nat.v4_secondary_pools.len()
                                    || h.nat.v4_egress.len() > prev.nat.v4_egress.len();
                            if upgraded_from_unknown || richer_pools {
                                prev.nat = h.nat;
                                telemetry.remote_nat = Some(prev.nat.v4_kind);
                                telemetry.remote_delta = Some(prev.nat.v4_delta);
                                telemetry.remote_v6 = Some(prev.nat.v6_reachable);
                                telemetry.remote_upnp = Some(prev.nat.upnp_mapped);
                            }
                        }
                    }
                    Some(PeerSignalEvent::Candidates(cands)) => {
                        let existing_wan_cands: Vec<SignalCandidate> = remote_cands
                            .iter()
                            .filter(|c| {
                                matches!(
                                    c.kind,
                                    CandidateKind::SrflxV4
                                        | CandidateKind::UpnpV4
                                        | CandidateKind::SrflxV6
                                        | CandidateKind::HostV6
                                )
                            })
                            .cloned()
                            .collect();
                        let mut new_cands = Vec::new();
                        let mut got_upnp_cand = false;
                        for c in cands.candidates {
                            if !crate::net_iface::usable(c.addr.ip()) {
                                continue;
                            }
                            if c.kind == CandidateKind::UpnpV4 {
                                got_upnp_cand = true;
                            }
                            if remote_cand_kinds.insert(c.addr, c.kind).is_none() {
                                remote_cands.push(c.clone());
                                new_cands.push(c);
                            }
                        }
                        if shares_exact_public_v4(&probe.v4_srflx, &remote_cands) {
                            same_public_ip = true;
                        }
                        if got_upnp_cand {
                            abort_all(&mut spray_tasks).await;
                        }
                        for c in &new_cands {
                            if c.kind != CandidateKind::LanV4
                                || is_plausible_lan_target(
                                    &probe.lan_v4,
                                    &probe.v4_srflx,
                                    lan_netmask,
                                    c,
                                    &remote_cands,
                                )
                            {
                                spawn_stage0_for_cand(
                                    c,
                                    pool,
                                    &mut stage0_tasks,
                                    started,
                                    crypto,
                                    &mut tx_seq,
                                );
                            }
                        }
                        // Tailscale CallMeMaybe-style immediate re-ping of existing WAN candidates (200ms throttled)
                        if !existing_wan_cands.is_empty()
                            && call_me_maybe_last
                                .is_none_or(|last| last.elapsed() >= Duration::from_millis(200))
                        {
                            call_me_maybe_last = Some(Instant::now());
                            for c in &existing_wan_cands {
                                let sidx = if c.addr.is_ipv6() {
                                    v6_sock_idx
                                } else {
                                    v4_sock_idx
                                };
                                if let Some(sidx) = sidx {
                                    let frame = PunchFrame {
                                        kind: FrameKind::Ping,
                                        stage,
                                        flags: 0,
                                        tx_id: tx_seq,
                                        cand_id: c.id,
                                        send_ts_ms: started.elapsed().as_millis() as u32,
                                    };
                                    tx_seq += 1;
                                    let sock = pool.entries[sidx].sock.clone();
                                    let _ = sock.send_to(&frame.encode(crypto), c.addr).await;
                                }
                            }
                        }
                    }
                    Some(PeerSignalEvent::StageSync(sync)) => {
                        match sync.mode {
                            SyncMode::PredictDelta => {
                                if role == Role::Host {
                                    stage = stage.max(sync.stage.max(1));
                                    if probe.profile.v4_kind.is_easy_sym() {
                                        if sync.probe_count == 192 && sync.anchor_addr.is_some() {
                                            // Fast zero-RTT PredictDelta: Source already used Host's Hello anchor.
                                            let targets = all_v4_srflx(&remote_cands);
                                            if !targets.is_empty() {
                                                launch_sym_easy_side(
                                                    factory.as_ref(),
                                                    probe,
                                                    pool,
                                                    &mut spray_tasks,
                                                    targets,
                                                    0,
                                                    8,
                                                    v4_ttl_lock.clone(),
                                                    started,
                                                    crypto,
                                                );
                                            }
                                        } else {
                                            let refreshed =
                                                refresh_for_kind(factory.as_ref(), probe).await;
                                            if should_trip_stun_blackhole_breaker(probe, refreshed)
                                            {
                                                stun_blackhole_tripped = true;
                                                stage2_done = true;
                                                stage3_done = true;
                                            } else {
                                                let (anchor, eff_delta, eff_secondaries) =
                                                    apply_refreshed_anchor(probe, refreshed);
                                                let reply = StageSyncPayload {
                                                    stage: 1,
                                                    mode: SyncMode::PredictDelta,
                                                    start_after_ms: 40,
                                                    anchor_addr: anchor,
                                                    delta: eff_delta,
                                                    spray_sockets: 16,
                                                    probe_count: 160,
                                                    port_pool: probe.profile.v4_port_hint,
                                                    secondary_anchors: eff_secondaries,
                                                };
                                                enqueue_stage_sync(&mut sig_tasks, reply);
                                                tokio::task::yield_now().await;
                                                let targets = all_v4_srflx(&remote_cands);
                                                if !targets.is_empty() {
                                                    launch_sym_easy_side(
                                                        factory.as_ref(),
                                                        probe,
                                                        pool,
                                                        &mut spray_tasks,
                                                        targets,
                                                        40,
                                                        16,
                                                        v4_ttl_lock.clone(),
                                                        started,
                                                        crypto,
                                                    );
                                                }
                                            }
                                        }
                                    } else if let Some(anchor) = sync.anchor_addr {
                                        // Host is Cone, Source is SymEasy: promote stage, persist refreshed
                                        // anchor/delta/secondary pools into remote_hello.nat, mark stage1_done,
                                        // extend timer, and open cone filter immediately.
                                        stage = stage.max(sync.stage.max(1));
                                        stage1_done = true;
                                        if let Some(ref mut r_hello) = remote_hello {
                                            r_hello.nat.v4_anchor = Some(anchor);
                                            if sync.delta != 0 {
                                                r_hello.nat.v4_delta = sync.delta;
                                            }
                                            if !sync.secondary_anchors.is_empty() {
                                                r_hello.nat.v4_secondary_pools =
                                                    sync.secondary_anchors.clone();
                                            }
                                        }
                                        let min_end = tokio::time::Instant::now()
                                            + Duration::from_millis(if factory.is_simulated() {
                                                450
                                            } else {
                                                1100
                                            });
                                        if stage_timer < min_end && min_end < deadline {
                                            stage_timer = min_end;
                                        }
                                        if let Some(sidx) = v4_sock_idx {
                                            let sec_anchors: &[SecondaryPoolAnchor] =
                                                if !sync.secondary_anchors.is_empty() {
                                                    &sync.secondary_anchors
                                                } else {
                                                    remote_hello
                                                        .as_ref()
                                                        .map(|h| h.nat.v4_secondary_pools.as_slice())
                                                        .unwrap_or(&[])
                                                };
                                            launch_cone_predict_sweep(
                                                pool.entries[sidx].sock.clone(),
                                                anchor,
                                                sync.delta,
                                                sec_anchors,
                                                0,
                                                sync.probe_count.clamp(96, 256),
                                                factory.is_simulated(),
                                                started,
                                                crypto,
                                                &mut spray_tasks,
                                            );
                                        }
                                    }
                                } else if role == Role::Source {
                                    if let (Some(anchor), Some(sidx)) = (sync.anchor_addr, v4_sock_idx) {
                                        if let Some(ref mut r_hello) = remote_hello {
                                            r_hello.nat.v4_anchor = Some(anchor);
                                            if sync.delta != 0 {
                                                r_hello.nat.v4_delta = sync.delta;
                                            }
                                            if !sync.secondary_anchors.is_empty() {
                                                r_hello.nat.v4_secondary_pools =
                                                    sync.secondary_anchors.clone();
                                            }
                                        }
                                        if stage == 1 {
                                            let min_end = tokio::time::Instant::now()
                                                + Duration::from_millis(if factory.is_simulated() {
                                                    450
                                                } else {
                                                    1100
                                                });
                                            if stage_timer < min_end {
                                                stage_timer = min_end;
                                            }
                                        }
                                        let sec_anchors: &[SecondaryPoolAnchor] =
                                            if !sync.secondary_anchors.is_empty() {
                                                &sync.secondary_anchors
                                            } else {
                                                remote_hello
                                                    .as_ref()
                                                    .map(|h| h.nat.v4_secondary_pools.as_slice())
                                                    .unwrap_or(&[])
                                            };
                                        launch_cone_predict_sweep(
                                            pool.entries[sidx].sock.clone(),
                                            anchor,
                                            sync.delta,
                                            sec_anchors,
                                            sync.start_after_ms,
                                            sync.probe_count.clamp(96, 256),
                                            factory.is_simulated(),
                                            started,
                                            crypto,
                                            &mut spray_tasks,
                                        );
                                    }
                                }
                            }
                            SyncMode::DualPredict => {
                                let local_n = dual_predict_socket_count(factory.as_ref());
                                let peer_pools = 1 + sync.secondary_anchors.len();
                                let resolve_peer_target =
                                    |addr: SocketAddr, delta: i16| -> SocketAddr {
                                        if delta == 0 {
                                            addr
                                        } else {
                                            compute_dual_predict_target_for_pools(
                                                addr, delta, local_n, peer_pools,
                                            )
                                        }
                                    };
                                let build_peer_targets = || -> Vec<SocketAddr> {
                                    let mut out = Vec::new();
                                    if let Some(peer_addr) = sync.anchor_addr {
                                        out.push(resolve_peer_target(peer_addr, sync.delta));
                                    }
                                    for sec in &sync.secondary_anchors {
                                        let t = resolve_peer_target(sec.anchor, sec.delta);
                                        if !out.contains(&t) {
                                            out.push(t);
                                        }
                                    }
                                    out
                                };
                                if role == Role::Host {
                                    stage = stage.max(sync.stage.max(1));
                                    stage1_done = true;
                                    abort_all(&mut spray_tasks).await;
                                    if sync.probe_count == 256 {
                                        // Fast zero-RTT DualPredict: both sides already have Hello anchors.
                                        let peer_targets = build_peer_targets();
                                        if !peer_targets.is_empty() {
                                            launch_dual_predict_side(
                                                factory.as_ref(),
                                                probe,
                                                pool,
                                                &mut spray_tasks,
                                                peer_targets,
                                                local_n,
                                                0,
                                                started,
                                                crypto,
                                            );
                                        }
                                    } else {
                                        let refreshed =
                                            refresh_for_kind(factory.as_ref(), probe).await;
                                        if should_trip_stun_blackhole_breaker(probe, refreshed) {
                                            stun_blackhole_tripped = true;
                                            stage2_done = true;
                                            stage3_done = true;
                                        } else {
                                            let (base_anchor, eff_delta, eff_secondaries) =
                                                apply_refreshed_anchor(probe, refreshed);
                                            let local_pools = 1 + eff_secondaries.len();
                                            let host_target = base_anchor.map(|b| {
                                                compute_dual_predict_target_for_pools(
                                                    b,
                                                    eff_delta,
                                                    local_n,
                                                    local_pools,
                                                )
                                            });
                                            let host_sec_targets: Vec<SecondaryPoolAnchor> =
                                                eff_secondaries
                                                    .iter()
                                                    .map(|sec| {
                                                        let anchor = if sec.delta != 0 {
                                                            compute_dual_predict_target_for_pools(
                                                                sec.anchor,
                                                                sec.delta,
                                                                local_n,
                                                                local_pools,
                                                            )
                                                        } else {
                                                            sec.anchor
                                                        };
                                                        SecondaryPoolAnchor { anchor, delta: 0 }
                                                    })
                                                    .collect();
                                            let reply = StageSyncPayload {
                                                stage: sync.stage.max(1),
                                                mode: SyncMode::DualPredict,
                                                start_after_ms: 0,
                                                anchor_addr: host_target,
                                                delta: 0,
                                                spray_sockets: local_n,
                                                probe_count: 128,
                                                port_pool: probe.profile.v4_port_hint,
                                                secondary_anchors: host_sec_targets,
                                            };
                                            enqueue_stage_sync(&mut sig_tasks, reply);
                                            tokio::task::yield_now().await;
                                            let peer_targets = build_peer_targets();
                                            if !peer_targets.is_empty() {
                                                launch_dual_predict_side(
                                                    factory.as_ref(),
                                                    probe,
                                                    pool,
                                                    &mut spray_tasks,
                                                    peer_targets,
                                                    local_n,
                                                    0,
                                                    started,
                                                    crypto,
                                                );
                                            }
                                        }
                                    }
                                } else if role == Role::Source {
                                    let peer_targets = build_peer_targets();
                                    if !peer_targets.is_empty() {
                                        launch_dual_predict_side(
                                            factory.as_ref(),
                                            probe,
                                            pool,
                                            &mut spray_tasks,
                                            peer_targets,
                                            local_n,
                                            0,
                                            started,
                                            crypto,
                                        );
                                    }
                                }
                            }
                            SyncMode::BirthdaySpray => {
                                let is_stage3 = sync.stage >= 3;
                                if role == Role::Host
                                    && !opts.disable_sym_birthday
                                    && !stun_blackhole_tripped
                                    && ((is_stage3 && !stage3_done) || (!is_stage3 && !stage2_done))
                                {
                                    abort_all(&mut spray_tasks).await;
                                    stage = sync.stage.max(2);
                                    stage2_done = true;
                                    if is_stage3 {
                                        stage3_done = true;
                                    }
                                    if let Some(ref r_hello) = remote_hello {
                                        let (max_sockets, max_probes) = birthday_params(factory.as_ref());
                                        let bounded_sockets = sync.spray_sockets.min(max_sockets);
                                        last_spray_sockets = bounded_sockets;
                                        let bounded_probes = sync.probe_count.min(max_probes);
                                        let host_prior_consumed = if stage1_done {
                                            if probe.profile.v4_kind.is_easy_sym()
                                                && r_hello.nat.v4_kind.is_easy_sym()
                                            {
                                                dual_predict_socket_count(factory.as_ref()) as i32
                                            } else if r_hello.nat.v4_kind.is_easy_sym() {
                                                16
                                            } else {
                                                0
                                            }
                                        } else {
                                            0
                                        };
                                        let swap_roles = is_stage3
                                            && should_enable_stage3_swap(
                                                probe.profile.v4_kind,
                                                r_hello.nat.v4_kind,
                                                r_hello.stage3_swap,
                                            );
                                        if is_stage3 {
                                            // Echo Stage 3 entry so Source stops retransmitting
                                            // Stage 3 StageSync; older Sources safely ignore this.
                                            enqueue_stage_sync(
                                                &mut sig_tasks,
                                                StageSyncPayload {
                                                    stage: 3,
                                                    mode: SyncMode::BirthdaySpray,
                                                    start_after_ms: 0,
                                                    anchor_addr: None,
                                                    delta: 0,
                                                    spray_sockets: bounded_sockets,
                                                    probe_count: bounded_probes,
                                                    port_pool: probe.profile.v4_port_hint,
                                                    secondary_anchors: Vec::new(),
                                                },
                                            );
                                        }
                                        launch_birthday_side_with_opts(
                                            role,
                                            factory.as_ref(),
                                            probe,
                                            &r_hello.nat,
                                            all_v4_srflx(&remote_cands),
                                            sync.start_after_ms,
                                            bounded_sockets,
                                            bounded_probes,
                                            host_prior_consumed,
                                            pool,
                                            &mut spray_tasks,
                                            started,
                                            crypto,
                                            swap_roles,
                                            is_stage3,
                                        );
                                    }
                                } else if role == Role::Source && is_stage3 {
                                    let _ = stage3_ack_tx.send(true);
                                }
                            }
                        }
                    }
                    Some(PeerSignalEvent::PunchWin(pw)) => {
                        let matched_pair = if role == Role::Host {
                            pw.host_cand_id
                                .and_then(|cid| cid.checked_sub(1).map(|i| i as usize))
                                .and_then(|target_idx| {
                                    host_confirmed_pairs
                                        .iter()
                                        .copied()
                                        .find(|&(idx, _)| idx == target_idx)
                                        .or_else(|| {
                                            host_acked.filter(|&(idx, _)| idx == target_idx)
                                        })
                                })
                                .or_else(|| {
                                    host_confirmed_pairs
                                        .iter()
                                        .copied()
                                        .find(|&(_, peer)| peer == pw.cand_addr)
                                })
                                .or(host_acked)
                        } else {
                            None
                        };
                        peer_punch_win = Some(pw);
                        if role == Role::Host {
                            if let Some((win_idx, win_peer)) = matched_pair {
                                telemetry.stage = stage;
                                telemetry.win_path = Some(classify_win_path(
                                    win_peer,
                                    stage,
                                    &remote_cand_kinds,
                                ));
                                abort_all(&mut stage0_tasks).await;
                                abort_all(&mut spray_tasks).await;
                                abort_all(&mut sig_tasks).await;
                                return Ok(WinResult::Won {
                                    sock_idx: win_idx,
                                    peer: win_peer,
                                    fingerprint: String::new(),
                                    initial_packet: None,
                                });
                            }
                        }
                    }
                    None => signal_open = false,
                }
            }

            pkt = pkt_rx.recv() => {
                let (sock_idx, src, frame) = match pkt {
                    Some(IncomingPacket::Punch { sock_idx, src, frame }) => (sock_idx, src, frame),
                    Some(IncomingPacket::Data { sock_idx, src, payload }) => {
                        let data_pair_allowed = if !host_confirmed_pairs.is_empty() {
                            host_confirmed_pairs.contains(&(sock_idx, src))
                        } else {
                            host_acked.is_some() || peer_punch_win.is_some()
                        };
                        if role == Role::Host && data_pair_allowed {
                            telemetry.stage = stage;
                            telemetry.win_path = Some(classify_win_path(
                                src,
                                stage,
                                &remote_cand_kinds,
                            ));
                            abort_all(&mut stage0_tasks).await;
                            abort_all(&mut spray_tasks).await;
                            abort_all(&mut sig_tasks).await;
                            return Ok(WinResult::Won {
                                sock_idx,
                                peer: src,
                                fingerprint: String::new(),
                                initial_packet: Some((payload, src)),
                            });
                        }
                        continue;
                    }
                    None => continue,
                };
                rx_packets = rx_packets.saturating_add(1);
                match frame.kind {
                    FrameKind::Ping => {
                        rx_ping = rx_ping.saturating_add(1);
                        let pong = PunchFrame {
                            kind: FrameKind::Pong,
                            stage: frame.stage,
                            flags: 0,
                            tx_id: frame.tx_id,
                            cand_id: frame.cand_id,
                            send_ts_ms: frame.send_ts_ms,
                        };
                        let sock = pool.entries[sock_idx].sock.clone();
                        let pong_bytes = pong.encode(crypto);
                        let _ = sock.send_to(&pong_bytes, src).await;
                        // Under Stage 1/2 spray or on unknown source addresses, send a duplicate Pong
                        // immediately so 5-10% mobile/campus packet loss does not drop a lucky hit.
                        let is_unknown_src = !remote_cand_kinds.contains_key(&src);
                        let is_spray_sock = Some(sock_idx) != v4_sock_idx && Some(sock_idx) != v6_sock_idx;
                        if stage >= 1 || is_unknown_src || is_spray_sock || rx_pong == 0 {
                            let _ = sock.send_to(&pong_bytes, src).await;
                        }
                        if remote_hello.is_none()
                            && early_ping_peers.len() < MAX_EARLY_PING_PEERS
                            && !early_ping_peers.contains(&(sock_idx, src))
                        {
                            early_ping_peers.push((sock_idx, src));
                        }
                        // Triggered reverse Ping so the peer also sees bidirectional confirmation
                        let now = Instant::now();
                        let should_trigger = triggered_last
                            .get(&(sock_idx, src))
                            .is_none_or(|last| now.duration_since(*last) >= Duration::from_millis(180));
                        if should_trigger {
                            triggered_last.insert((sock_idx, src), now);
                            let ping = PunchFrame {
                                kind: FrameKind::Ping,
                                stage,
                                flags: 0,
                                tx_id: tx_seq,
                                cand_id: 0,
                                send_ts_ms: started.elapsed().as_millis() as u32,
                            };
                            tx_seq += 1;
                            let _ = sock.send_to(&ping.encode(crypto), src).await;
                        }
                        // Dynamic source-address / spray-socket reinforcement: once any Ping arrives
                        // from an unobserved peer address or on a Stage 1/2 ephemeral socket, launch a
                        // deduplicated directed burst (Pong + 2x Ping every 120ms x 6 rounds) so a
                        // one-way pinhole reliably locks in bidirectionally even under packet loss.
                        // Capped at MAX_OBSERVED_SRC_TASKS to prevent task explosion under spray.
                        if (is_unknown_src || is_spray_sock)
                            && observed_src_tasks.len() < MAX_OBSERVED_SRC_TASKS
                            && observed_src_tasks.insert((sock_idx, src))
                        {
                            let sock_c = sock.clone();
                            let crypto_c = crypto.clone();
                            let base_tx = tx_seq;
                            tx_seq += 16;
                            let cur_stage = stage;
                            let pong_dup = pong_bytes;
                            stage0_tasks.push(tokio::spawn(async move {
                                for round in 0..6u64 {
                                    tokio::time::sleep(Duration::from_millis(120)).await;
                                    let _ = sock_c.send_to(&pong_dup, src).await;
                                    for pkt_i in 0..2u64 {
                                        let ping = PunchFrame {
                                            kind: FrameKind::Ping,
                                            stage: cur_stage,
                                            flags: 0,
                                            tx_id: base_tx + round * 2 + pkt_i,
                                            cand_id: 0,
                                            send_ts_ms: started.elapsed().as_millis() as u32,
                                        };
                                        let _ = sock_c.send_to(&ping.encode(&crypto_c), src).await;
                                    }
                                }
                            }));
                        }
                    }
                    FrameKind::Pong => {
                        rx_pong = rx_pong.saturating_add(1);
                        if role == Role::Host && host_acked.is_none() {
                            // Receiving Pong on Host proves (sock_idx, src) is bidirectionally
                            // open, yet Source only enters Confirm upon receiving a Pong.
                            // Send a throttled reverse Ping + hint Pong so Source immediately
                            // converges instead of stalling with rx_pong > 0, rx_confirm = 0.
                            let now = Instant::now();
                            let should_trigger = triggered_last
                                .get(&(sock_idx, src))
                                .is_none_or(|last| now.duration_since(*last) >= Duration::from_millis(180));
                            if should_trigger {
                                triggered_last.insert((sock_idx, src), now);
                                let sock = pool.entries[sock_idx].sock.clone();
                                let hint_pong = PunchFrame {
                                    kind: FrameKind::Pong,
                                    stage,
                                    flags: 1,
                                    tx_id: frame.tx_id,
                                    cand_id: frame.cand_id,
                                    send_ts_ms: started.elapsed().as_millis() as u32,
                                };
                                let _ = sock.send_to(&hint_pong.encode(crypto), src).await;
                                let ping = PunchFrame {
                                    kind: FrameKind::Ping,
                                    stage,
                                    flags: 0,
                                    tx_id: tx_seq,
                                    cand_id: 0,
                                    send_ts_ms: started.elapsed().as_millis() as u32,
                                };
                                tx_seq += 1;
                                let _ = sock.send_to(&ping.encode(crypto), src).await;
                            }
                        }
                        if role == Role::Source {
                            let now_inst = tokio::time::Instant::now();
                            if confirm_cooldown_until
                                .get(&(sock_idx, src))
                                .is_some_and(|until| now_inst < *until)
                            {
                                continue;
                            }
                            let rtt = if frame.flags == 1 {
                                50
                            } else {
                                (started.elapsed().as_millis() as u32)
                                    .saturating_sub(frame.send_ts_ms)
                                    .min(5000)
                            };
                            let kind = remote_cand_kinds.get(&src).copied();
                            let fail_penalty = i32::from(
                                confirm_failures.get(&(sock_idx, src)).copied().unwrap_or(0),
                            )
                            .saturating_mul(1000);
                            let score = path_bonus(kind, src) - rtt as i32 - fail_penalty;
                            // Once Source has emitted Confirm and entered confirming state, never
                            // preempt it on a higher-scoring Pong (prevents split-brain with Host).
                            // Reselection is only allowed if confirming times out without ConfirmAck.
                            if confirming.is_none() {
                                let replace = best_win
                                    .as_ref()
                                    .is_none_or(|cur| score > cur.score);
                                if replace {
                                    best_win = Some(WonCandidate {
                                        sock_idx,
                                        peer: src,
                                        score,
                                    });
                                    let wait_ms = if stage >= 1 {
                                        0
                                    } else {
                                        let plausible_lan = has_plausible_lan(
                                            &probe.lan_v4,
                                            &probe.v4_srflx,
                                            lan_netmask,
                                            &remote_cands,
                                        );
                                        let remote_has_v6_cand = remote_hello
                                            .as_ref()
                                            .is_some_and(|h| h.nat.v6_reachable)
                                            || remote_cands
                                                .iter()
                                                .any(|c| c.kind == CandidateKind::SrflxV6);
                                        let both_v6 = local_has_v6_cand && remote_has_v6_cand;
                                        let has_upnp = probe.profile.upnp_mapped
                                            || pending_upnp.is_some()
                                            || remote_hello
                                                .as_ref()
                                                .is_some_and(|h| h.nat.upnp_mapped);
                                        if both_v6 && score < 140 {
                                            150
                                        } else if plausible_lan && score < 900 {
                                            // Allow another LAN probe before accepting NAT hairpin.
                                            150
                                        } else if has_upnp && score < 200 {
                                            45
                                        } else {
                                            0
                                        }
                                    };
                                    let target_t =
                                        tokio::time::Instant::now() + Duration::from_millis(wait_ms);
                                    converge_at = Some(
                                        converge_at.map_or(target_t, |cur| cur.min(target_t)),
                                    );
                                }
                            }
                        }
                    }
                    FrameKind::Confirm => {
                        rx_confirm = rx_confirm.saturating_add(1);
                        if role == Role::Host {
                            let host_cand_id = (sock_idx as u32).saturating_add(1);
                            let ack = PunchFrame {
                                kind: FrameKind::ConfirmAck,
                                stage: frame.stage,
                                flags: 0,
                                tx_id: frame.tx_id,
                                cand_id: host_cand_id,
                                send_ts_ms: frame.send_ts_ms,
                            };
                            let sock = pool.entries[sock_idx].sock.clone();
                            let encoded = ack.encode(crypto);
                            let _ = sock.send_to(&encoded, src).await;
                            let _ = sock.send_to(&encoded, src).await;
                            host_confirm_acks = host_confirm_acks.saturating_add(4);
                            stage0_tasks.push(tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(15)).await;
                                let _ = sock.send_to(&encoded, src).await;
                                tokio::time::sleep(Duration::from_millis(30)).await;
                                let _ = sock.send_to(&encoded, src).await;
                            }));
                            host_acked = Some((sock_idx, src));
                            host_ack_keepalive = Some((
                                sock_idx,
                                src,
                                ack,
                                tokio::time::Instant::now() + Duration::from_millis(120),
                                0,
                            ));
                            host_confirmed_pairs.insert((sock_idx, src));
                            // Keep SocketPool alive and continue answering any new Confirm until
                            // Source sends either a valid non-punch packet (QUIC Initial) or
                            // signaling PunchWin. If PunchWin already arrived and matches this
                            // socket (or carries no host_cand_id), finalize now.
                            let punch_win_matches = peer_punch_win.as_ref().is_some_and(|pw| {
                                pw.host_cand_id
                                    .is_none_or(|cid| cid == (sock_idx as u32).saturating_add(1))
                            });
                            if punch_win_matches {
                                telemetry.stage = stage;
                                telemetry.win_path = Some(classify_win_path(
                                    src,
                                    stage,
                                    &remote_cand_kinds,
                                ));
                                abort_all(&mut stage0_tasks).await;
                                abort_all(&mut spray_tasks).await;
                                abort_all(&mut sig_tasks).await;
                                return Ok(WinResult::Won {
                                    sock_idx,
                                    peer: src,
                                    fingerprint: String::new(),
                                    initial_packet: None,
                                });
                            }
                        }
                    }
                    FrameKind::ConfirmAck => {
                        rx_ack = rx_ack.saturating_add(1);
                        if role == Role::Source {
                            let matched_confirm = confirming
                                .is_some_and(|(win_idx, win_peer, _, _, _)| {
                                    sock_idx == win_idx && src == win_peer
                                })
                                || confirmed_peers.contains(&(sock_idx, src));
                            if matched_confirm {
                                let host_cand_id = (frame.cand_id > 0).then_some(frame.cand_id);
                                let Some(fp) = remote_hello
                                    .as_ref()
                                    .map(|h| h.fingerprint.as_str())
                                    .filter(|fp| !fp.is_empty())
                                    .map(str::to_owned)
                                else {
                                    // Record ConfirmAck and wait for Host's signaling Hello so we never return an empty TLS fingerprint.
                                    // Stop resending Confirm so we do not trigger a false confirm_timeout cooldown on the winning path.
                                    source_acked = Some((sock_idx, src, host_cand_id));
                                    confirming = None;
                                    continue;
                                };
                                telemetry.stage = stage;
                                telemetry.win_path = Some(classify_win_path(
                                    src,
                                    stage,
                                    &remote_cand_kinds,
                                ));
                                let sig_win = sig.clone();
                                tokio::spawn(async move {
                                    for attempt in 0..2 {
                                        let res = tokio::time::timeout(
                                            Duration::from_millis(1500),
                                            sig_win.send_punch_win(&PunchWinPayload {
                                                cand_addr: src,
                                                host_cand_id,
                                            }),
                                        )
                                        .await;
                                        if matches!(res, Ok(Ok(_))) {
                                            break;
                                        }
                                        if attempt == 0 {
                                            tokio::time::sleep(Duration::from_millis(100)).await;
                                        }
                                    }
                                });
                                abort_all(&mut stage0_tasks).await;
                                abort_all(&mut spray_tasks).await;
                                abort_all(&mut sig_tasks).await;
                                return Ok(WinResult::Won {
                                    sock_idx,
                                    peer: src,
                                    fingerprint: fp,
                                    initial_packet: None,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Computes `(local_start_after_ms, peer_start_after_ms)` for Stage 2 `BirthdaySpray`
/// initiated by `Role::Source`, ensuring the multi-socket ("hard") side always opens
/// its NAT pinholes before the spraying ("easy") side fires its highest-priority ports.
pub(super) fn compute_birthday_start_delays(
    role: Role,
    local_kind: NatKind,
    remote_kind: NatKind,
    is_simulated: bool,
    local_sig_rtt: u32,
    remote_sig_rtt: u32,
) -> (u64, u64) {
    if local_kind.is_hard_sym() && remote_kind.is_hard_sym() {
        // Bilateral SymHard <-> SymHard: Source delays by ~half signaling RTT so both
        // sides open sockets and spray simultaneously.
        return (compute_start_after(local_sig_rtt, remote_sig_rtt), 0);
    }
    if is_hard_birthday_side(role, local_kind, remote_kind) {
        // Local (Source) is multi-socket hard side: open sockets immediately; give Peer
        // (Host, sprayer) a brief stagger so Source's initial pinhole wave lands first.
        (0, if is_simulated { 40 } else { 120 })
    } else {
        // Peer (Host) is multi-socket hard side: Host opens sockets immediately upon
        // receiving StageSync; Source (sprayer) waits for signaling delivery + socket bind.
        let local_wait = if is_simulated {
            80
        } else {
            (compute_start_after(local_sig_rtt, remote_sig_rtt) + 180).min(400)
        };
        (local_wait, 0)
    }
}

/// Returns `true` when both peers share the exact same public IPv4 and zero UDP
/// packets have arrived across Stage 0/1, indicating the shared gateway lacks NAT
/// hairpinning so public-IP `BirthdaySpray` would only waste time and NAT slots.
pub(super) fn should_skip_public_spray_no_hairpin(same_public_ip: bool, rx_packets: u64) -> bool {
    same_public_ip && rx_packets == 0
}

/// Returns `true` when either side is `MultiWan` with at least 2 distinct public
/// egress IPs and zero UDP packets have been received (`rx_packets == 0`).
pub(super) fn is_multiwan_zero_rx_blocked(
    local_kind: NatKind,
    local_egress: usize,
    remote_kind: NatKind,
    remote_egress: usize,
    rx_packets: u64,
) -> bool {
    if rx_packets > 0 {
        return false;
    }
    (local_kind == NatKind::MultiWan && local_egress >= 2)
        || (remote_kind == NatKind::MultiWan && remote_egress >= 2)
}

/// Caps Stage 2 `BirthdaySpray` duration to 3500ms on real networks when
/// `MultiWan (egress >= 2)` has received zero UDP packets, enabling fast
/// circuit-breaking to relay/TCP fallback instead of 20k+ blind UDP spray.
pub(super) fn multiwan_zero_rx_stage2_cap_ms(
    local_kind: NatKind,
    local_egress: usize,
    remote_kind: NatKind,
    remote_egress: usize,
    rx_packets: u64,
    is_sim: bool,
) -> Option<u64> {
    if is_sim {
        return None;
    }
    if is_multiwan_zero_rx_blocked(local_kind, local_egress, remote_kind, remote_egress, rx_packets)
    {
        Some(7000)
    } else {
        None
    }
}

/// Computes the Stage 2 `BirthdaySpray` duration before escalating to Stage 3
/// role-swap. Returns `Some(window_ms)` when Stage 3 role-swap is eligible and
/// at least 5500ms remain before the punch deadline, splitting the remaining
/// budget (clamped to `3500..=6500` ms); otherwise returns `None` so Stage 2
/// uses the full remaining timeout.
pub(super) fn compute_stage2_window_ms(
    local_kind: NatKind,
    remote_kind: NatKind,
    peer_supports_stage3_swap: bool,
    remaining_ms: u64,
) -> Option<u64> {
    if should_enable_stage3_swap(local_kind, remote_kind, peer_supports_stage3_swap)
        && remaining_ms >= 5500
    {
        Some((remaining_ms / 2).clamp(3500, 6500))
    } else {
        None
    }
}

/// Only allow Stage 3 role-swap for ambiguous `MultiWan`/`Unknown` paired with
/// `Cone`/`Open`/`SymPortPreserve` when the peer explicitly advertises `stage3_swap`
/// support. Never swap `SymEasy`/`SymHard` into the multi-port sprayer role (on a
/// symmetric NAT, spraying thousands of destination ports creates thousands of NAT
/// entries and can exhaust home ONT / carrier CGNAT session tables).
pub(super) fn should_enable_stage3_swap(
    local_kind: NatKind,
    remote_kind: NatKind,
    peer_supports_stage3_swap: bool,
) -> bool {
    if !peer_supports_stage3_swap {
        return false;
    }
    let local_ambiguous = matches!(local_kind, NatKind::MultiWan | NatKind::Unknown);
    let remote_ambiguous = matches!(remote_kind, NatKind::MultiWan | NatKind::Unknown);
    let local_stable = matches!(
        local_kind,
        NatKind::Cone | NatKind::Open | NatKind::SymPortPreserve
    );
    let remote_stable = matches!(
        remote_kind,
        NatKind::Cone | NatKind::Open | NatKind::SymPortPreserve
    );
    (local_ambiguous && remote_stable) || (remote_ambiguous && local_stable)
}

async fn abort_all(tasks: &mut Vec<JoinHandle<()>>) {
    for task in tasks.iter() {
        task.abort();
    }
    for task in tasks.drain(..) {
        let _ = task.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_hairpin_guard_skips_public_spray_only_when_same_ip_and_zero_rx() {
        assert!(should_skip_public_spray_no_hairpin(true, 0));
        assert!(!should_skip_public_spray_no_hairpin(true, 1));
        assert!(!should_skip_public_spray_no_hairpin(false, 0));
        assert!(!should_skip_public_spray_no_hairpin(false, 5));
    }

    #[test]
    fn multiwan_zero_rx_breaker_caps_stage2_and_skips_when_rx_positive_or_sim() {
        assert_eq!(
            multiwan_zero_rx_stage2_cap_ms(NatKind::Cone, 1, NatKind::MultiWan, 2, 0, false),
            Some(7000)
        );
        assert_eq!(
            multiwan_zero_rx_stage2_cap_ms(NatKind::MultiWan, 3, NatKind::SymHard, 1, 0, false),
            Some(7000)
        );
        // Once any UDP packet arrives, do not cap or trip breaker.
        assert_eq!(
            multiwan_zero_rx_stage2_cap_ms(NatKind::Cone, 1, NatKind::MultiWan, 2, 1, false),
            None
        );
        // Single-egress MultiWan or non-MultiWan is unaffected.
        assert_eq!(
            multiwan_zero_rx_stage2_cap_ms(NatKind::Cone, 1, NatKind::MultiWan, 1, 0, false),
            None
        );
        // Simulated test harness is unaffected.
        assert_eq!(
            multiwan_zero_rx_stage2_cap_ms(NatKind::Cone, 1, NatKind::MultiWan, 2, 0, true),
            None
        );
    }

    #[test]
    fn stage1_wait_ms_widens_predict_delta_and_preserves_stage2_budget() {
        // Low RTT PredictDelta is floored at 900ms (up from 450ms).
        assert_eq!(compute_stage1_wait_ms(false, false, 10, 10, 10_000), 900);
        // High RTT PredictDelta scales with (compute_start_after + 700).max(900).
        // compute_start_after(200, 200) clamps to 160 => 160 + 700 = 860 => floored at 900.
        let high_rtt = compute_stage1_wait_ms(false, false, 200, 200, 10_000);
        assert_eq!(high_rtt, (compute_start_after(200, 200) + 700).max(900));
        // DualPredict keeps 950ms (sim) / 1200ms (real).
        assert_eq!(compute_stage1_wait_ms(true, true, 10, 10, 10_000), 950);
        assert_eq!(compute_stage1_wait_ms(true, false, 10, 10, 10_000), 1200);
        // Tight remaining timeout reserves 2500ms for Stage 2 (floor 450ms).
        assert_eq!(compute_stage1_wait_ms(false, false, 10, 10, 3_100), 600);
        assert_eq!(compute_stage1_wait_ms(false, false, 10, 10, 2_000), 450);
        assert_eq!(compute_stage1_wait_ms(false, false, 10, 10, 300), 300);
    }

    #[test]
    fn birthday_start_delays_let_hard_side_open_pinholes_before_sprayer() {
        // Source=SymHard (hard), Host=Cone (easy sprayer): Source starts immediately, Host staggers.
        let (local, peer) =
            compute_birthday_start_delays(Role::Source, NatKind::SymHard, NatKind::Cone, false, 40, 40);
        assert_eq!(local, 0);
        assert_eq!(peer, 120);

        // Source=Cone (easy sprayer), Host=SymHard (hard): Host starts immediately, Source waits.
        let (local, peer) =
            compute_birthday_start_delays(Role::Source, NatKind::Cone, NatKind::SymHard, false, 40, 40);
        assert!(local >= 200, "Source sprayer must wait for Host SymHard sockets: local={local}");
        assert_eq!(peer, 0);

        // Bilateral SymHard <-> SymHard: Source delays by ~half RTT, Host starts at 0.
        let (local, peer) = compute_birthday_start_delays(
            Role::Source,
            NatKind::SymHard,
            NatKind::SymHard,
            false,
            40,
            40,
        );
        assert_eq!(local, compute_start_after(40, 40));
        assert_eq!(peer, 0);
    }

    #[test]
    fn stage2_window_ms_splits_budget_only_when_stage3_swap_eligible() {
        // Eligible MultiWan <-> Cone with stage3_swap support splits remaining budget, clamped [3500, 6500].
        assert_eq!(
            compute_stage2_window_ms(NatKind::MultiWan, NatKind::Cone, true, 16_000),
            Some(6500)
        );
        assert_eq!(
            compute_stage2_window_ms(NatKind::Cone, NatKind::Unknown, true, 10_000),
            Some(5000)
        );
        assert_eq!(
            compute_stage2_window_ms(NatKind::MultiWan, NatKind::Open, true, 5_500),
            Some(3500)
        );
        // Tight remaining budget (< 5500ms) keeps full Stage 2 window.
        assert_eq!(
            compute_stage2_window_ms(NatKind::MultiWan, NatKind::Cone, true, 5_499),
            None
        );
        // Peer without stage3_swap or non-ambiguous pairs do not shrink Stage 2.
        assert_eq!(
            compute_stage2_window_ms(NatKind::MultiWan, NatKind::Cone, false, 12_000),
            None
        );
        assert_eq!(
            compute_stage2_window_ms(NatKind::Cone, NatKind::SymEasyInc, true, 12_000),
            None
        );
        assert_eq!(
            compute_stage2_window_ms(NatKind::SymHard, NatKind::Cone, true, 12_000),
            None
        );
        assert_eq!(
            compute_stage2_window_ms(NatKind::Cone, NatKind::Cone, true, 12_000),
            None
        );
    }

    #[tokio::test]
    async fn stage3_sync_retries_on_loss_and_stops_on_peer_ack() {
        use crate::nat_probe::PortPoolHint;
        use crate::signal_v3::{
            PeerMode, PollBatch, SignalAck, SignalEnvelope, SignalError, SignalTransport,
        };
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingTransport {
            sends: AtomicUsize,
            fail_first: usize,
        }

        #[async_trait::async_trait]
        impl SignalTransport for CountingTransport {
            async fn send_signal(
                &self,
                _id: &str,
                _ticket: &str,
                _envelope: SignalEnvelope,
            ) -> Result<SignalAck, SignalError> {
                let n = self.sends.fetch_add(1, Ordering::SeqCst);
                if n < self.fail_first {
                    return Err(SignalError::Fatal("simulated loss".into()));
                }
                Ok(SignalAck {
                    ack_seq: (n + 1) as u32,
                    peer_mode: PeerMode::V3,
                    extra_stun: Vec::new(),
                    rtt_ms: 5,
                })
            }

            async fn poll_signals(
                &self,
                _id: &str,
                _ticket: &str,
                _after_seq: u32,
                _wait_ms: u32,
            ) -> Result<PollBatch, SignalError> {
                Ok(PollBatch {
                    peer_mode: PeerMode::V3,
                    events: Vec::new(),
                    rtt_ms: None,
                })
            }
        }

        let sync = StageSyncPayload {
            stage: 3,
            mode: SyncMode::BirthdaySpray,
            start_after_ms: 0,
            anchor_addr: None,
            delta: 0,
            spray_sockets: 48,
            probe_count: 1536,
            port_pool: PortPoolHint::Full,
            secondary_anchors: Vec::new(),
        };

        // Case 1: Without peer ack, initial send fails then retries proceed through all intervals.
        let transport = Arc::new(CountingTransport {
            sends: AtomicUsize::new(0),
            fail_first: 1,
        });
        let sig = SignalV3Client::new(
            transport.clone(),
            "inv".into(),
            "tkt".into(),
            [7u8; 32],
            Role::Source,
            Arc::new(AtomicBool::new(false)),
        );
        let (_ack_tx, ack_rx) = tokio::sync::watch::channel(false);
        send_stage3_sync_with_retries(sig, sync.clone(), ack_rx, &[10, 10, 10]).await;
        assert_eq!(transport.sends.load(Ordering::SeqCst), 4);

        // Case 2: Peer ack arrives right after first send -> stops immediately without extra retries.
        let transport2 = Arc::new(CountingTransport {
            sends: AtomicUsize::new(0),
            fail_first: 0,
        });
        let sig2 = SignalV3Client::new(
            transport2.clone(),
            "inv".into(),
            "tkt".into(),
            [7u8; 32],
            Role::Source,
            Arc::new(AtomicBool::new(false)),
        );
        let (ack_tx2, ack_rx2) = tokio::sync::watch::channel(false);
        let handle = tokio::spawn(send_stage3_sync_with_retries(
            sig2,
            sync,
            ack_rx2,
            &[200, 200, 200],
        ));
        tokio::time::sleep(Duration::from_millis(20)).await;
        let _ = ack_tx2.send(true);
        handle.await.unwrap();
        assert_eq!(transport2.sends.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn stun_blackhole_circuit_breaker_trips_only_when_prior_stun_worked() {
        use crate::nat_probe::{NatProfile, PortPoolHint};
        use crate::net_iface::V4IfaceAddr;
        use std::net::{IpAddr, Ipv4Addr};

        let pub_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)), 40000);
        let stun_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1)), 3478);
        let make_probe = |with_srflx: bool, with_stun: bool| ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::SymEasyInc,
                v4_delta: 1,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: with_srflx.then_some(pub_addr),
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: Some(V4IfaceAddr {
                name: "eth0".into(),
                ip: Ipv4Addr::new(192, 168, 1, 10),
                if_index: 1,
                netmask: None,
            }),
            v4_local: None,
            v4_srflx: if with_srflx { vec![pub_addr] } else { Vec::new() },
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: Vec::new(),
            extra_v4_socks: Vec::new(),
            primary_stun_v4: with_stun.then_some(stun_addr),
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 2,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };

        let healthy = make_probe(true, true);
        // Sudden STUN refresh timeout (None) after initial v4_srflx succeeded -> trip breaker.
        assert!(should_trip_stun_blackhole_breaker(&healthy, None));
        // Successful STUN refresh -> do NOT trip breaker.
        assert!(!should_trip_stun_blackhole_breaker(&healthy, Some(pub_addr)));
        // No initial v4_srflx or no STUN server configured -> do NOT trip breaker.
        assert!(!should_trip_stun_blackhole_breaker(&make_probe(false, true), None));
        assert!(!should_trip_stun_blackhole_breaker(&make_probe(true, false), None));
    }

    #[test]
    fn shares_exact_public_v4_detects_matching_wan_ip() {
        use std::net::{IpAddr, Ipv4Addr};
        let local = vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)), 40000)];
        let same_remote = vec![SignalCandidate {
            id: 1,
            kind: CandidateKind::SrflxV4,
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)), 50000),
            pri: 120,
        }];
        let diff_remote = vec![SignalCandidate {
            id: 1,
            kind: CandidateKind::SrflxV4,
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 8)), 50000),
            pri: 120,
        }];
        let lan_only = vec![SignalCandidate {
            id: 1,
            kind: CandidateKind::LanV4,
            addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7)), 50000),
            pri: 1000,
        }];
        assert!(shares_exact_public_v4(&local, &same_remote));
        assert!(!shares_exact_public_v4(&local, &diff_remote));
        assert!(!shares_exact_public_v4(&local, &lan_only));
    }

    #[tokio::test]
    async fn early_ping_before_hello_and_host_pong_hint_complete_handshake() {
        use crate::nat_probe::{NatProfile, PortPoolHint};
        use crate::signal_v3::test_support::{InMemorySignalEndpoint, InMemorySignalHub};
        use crate::transport::{OsSocketFactory, UdpSocketFactory};
        use std::net::{IpAddr, Ipv4Addr};

        let factory: Arc<dyn UdpSocketFactory> = Arc::new(OsSocketFactory::new(None));
        let src_sock = factory.bind_v4(Ipv4Addr::LOCALHOST, 0, 0).unwrap();
        let host_sock = factory.bind_v4(Ipv4Addr::LOCALHOST, 0, 0).unwrap();
        let src_addr = src_sock.local_addr().unwrap();
        let host_addr = host_sock.local_addr().unwrap();

        let key = [55u8; 32];
        let id = "aabbccddeeff00112233445566778899";
        let crypto = PunchCrypto::new(&key, id);
        let hub = InMemorySignalHub::new(5);
        let src_sig = SignalV3Client::new(
            Arc::new(InMemorySignalEndpoint {
                hub: hub.clone(),
                role: Role::Source,
                extra_stun: Vec::new(),
            }),
            id.to_owned(),
            "src-tkt".to_owned(),
            key,
            Role::Source,
            Arc::new(AtomicBool::new(false)),
        );
        let host_sig = SignalV3Client::new(
            Arc::new(InMemorySignalEndpoint {
                hub: hub.clone(),
                role: Role::Host,
                extra_stun: Vec::new(),
            }),
            id.to_owned(),
            "host-tkt".to_owned(),
            key,
            Role::Host,
            Arc::new(AtomicBool::new(false)),
        );

        let make_probe = |local: SocketAddr| ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::Cone,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: Some(local),
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(local),
            v4_srflx: vec![local],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![local],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 2,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };

        let (src_sig_tx, mut src_sig_rx) = mpsc::unbounded_channel();
        let (host_sig_tx, mut host_sig_rx) = mpsc::unbounded_channel();
        let (src_pkt_tx, mut src_pkt_rx) = mpsc::unbounded_channel();
        let (host_pkt_tx, mut host_pkt_rx) = mpsc::unbounded_channel();

        let mut src_pool = SocketPool::new(crypto.clone(), src_pkt_tx);
        let src_sidx = src_pool.add(src_sock.clone(), src_addr);
        let mut host_pool = SocketPool::new(crypto.clone(), host_pkt_tx);
        let host_sidx = host_pool.add(host_sock.clone(), host_addr);

        let src_probe = make_probe(src_addr);
        let host_probe = make_probe(host_addr);
        let mut src_cands = Vec::new();
        let mut host_cands = Vec::new();
        let mut src_upnp = None;
        let mut host_upnp = None;
        let mut src_tel = PunchTelemetry::default();
        let mut host_tel = PunchTelemetry::default();
        let opts = PunchOptions {
            total_timeout: Duration::from_secs(3),
            ..PunchOptions::default()
        };

        // Simulate a Pong arriving on Host BEFORE either side has received signaling Hello:
        // Host responds with hint Pong + Ping -> Source sends Confirm -> Host sends ConfirmAck ->
        // Source buffers source_acked until Host's Hello arrives 120ms later, then both win.
        let initial_pong = PunchFrame {
            kind: FrameKind::Pong,
            stage: 0,
            flags: 0,
            tx_id: 1,
            cand_id: 0,
            send_ts_ms: 0,
        };
        let _ = src_sock.send_to(&initial_pong.encode(&crypto), host_addr).await;

        let host_fp = "f".repeat(64);
        let delayed_hello = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let _ = src_sig_tx.send(PeerSignalEvent::Hello(HelloPayload {
                fingerprint: host_fp,
                nat: NatProfile {
                    v4_kind: NatKind::Cone,
                    v4_delta: 0,
                    v4_port_hint: PortPoolHint::Full,
                    v6_reachable: false,
                    upnp_mapped: false,
                    v4_anchor: Some(host_addr),
                    v4_egress: Vec::new(),
                    v4_secondary_pools: Vec::new(),
                },
                signal_rtt_ms: 10,
                candidates: Vec::new(),
                stage3_swap: true,
            }));
            // Forward Source's PunchWin to Host once Source wins.
            tokio::time::sleep(Duration::from_millis(80)).await;
            let _ = host_sig_tx.send(PeerSignalEvent::PunchWin(PunchWinPayload {
                cand_addr: src_addr,
                host_cand_id: None,
            }));
        });

        let (src_res, host_res) = tokio::join!(
            run_punch_loop(
                Role::Source,
                factory.clone(),
                &src_probe,
                &mut src_cands,
                None,
                &mut src_upnp,
                Some(src_sidx),
                &[],
                None,
                10,
                &src_sig,
                &mut src_sig_rx,
                &mut src_pkt_rx,
                &mut src_pool,
                &crypto,
                &opts,
                Instant::now(),
                Arc::new(AtomicBool::new(false)),
                &mut src_tel,
            ),
            run_punch_loop(
                Role::Host,
                factory,
                &host_probe,
                &mut host_cands,
                None,
                &mut host_upnp,
                Some(host_sidx),
                &[],
                None,
                10,
                &host_sig,
                &mut host_sig_rx,
                &mut host_pkt_rx,
                &mut host_pool,
                &crypto,
                &opts,
                Instant::now(),
                Arc::new(AtomicBool::new(false)),
                &mut host_tel,
            )
        );
        delayed_hello.await.unwrap();
        match &src_res {
            Ok(WinResult::Won { peer, .. }) => assert_eq!(*peer, host_addr, "src peer mismatch"),
            Ok(WinResult::FallbackToV2) => panic!("src unexpected FallbackToV2"),
            Err(e) => panic!("src_res err: {e}"),
        }
        match &host_res {
            Ok(WinResult::Won { peer, .. }) => assert_eq!(*peer, src_addr, "host peer mismatch"),
            Ok(WinResult::FallbackToV2) => panic!("host unexpected FallbackToV2"),
            Err(e) => panic!("host_res err: {e}"),
        }
        let _ = IpAddr::V4(Ipv4Addr::LOCALHOST);
    }

    #[test]
    fn apply_refreshed_anchor_preserves_dual_pool_signs() {
        use crate::nat_probe::{NatProfile, PortPoolHint};
        use std::net::{IpAddr, Ipv4Addr};

        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
        let pool_a = SocketAddr::new(pub_ip, 20528);
        let pool_b = SocketAddr::new(pub_ip, 38864);
        let probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::SymEasyDec,
                v4_delta: -1,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: Some(pool_a),
                v4_egress: Vec::new(),
                v4_secondary_pools: vec![SecondaryPoolAnchor {
                    anchor: pool_b,
                    delta: 1,
                }],
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: None,
            v4_srflx: vec![pool_a, pool_b],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: Vec::new(),
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 4,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };

        // 1. Fresh probe lands in Pool A (decrementing): updates primary anchor, keeps -1 & Pool B.
        let fresh_a = SocketAddr::new(pub_ip, 20510);
        let (a1, d1, s1) = apply_refreshed_anchor(&probe, Some(fresh_a));
        assert_eq!(a1, Some(fresh_a));
        assert_eq!(d1, -1);
        assert_eq!(s1.len(), 1);
        assert_eq!(s1[0].anchor, pool_b);
        assert_eq!(s1[0].delta, 1);

        // 2. Fresh probe lands in Pool B (incrementing): promotes Pool B with +1 and demotes Pool A with -1.
        let fresh_b = SocketAddr::new(pub_ip, 38890);
        let (a2, d2, s2) = apply_refreshed_anchor(&probe, Some(fresh_b));
        assert_eq!(a2, Some(fresh_b));
        assert_eq!(d2, 1);
        assert_eq!(s2.len(), 1);
        assert_eq!(s2[0].anchor, pool_a);
        assert_eq!(s2[0].delta, -1);

        // 3. Fresh probe lands in an unseen Pool C: keeps Pool A primary, preserves known Pool B
        // ahead of unseen Pool C (delta=0) so known pools are never evicted out of top-2 slots.
        let fresh_c = SocketAddr::new(pub_ip, 51200);
        let (a3, d3, s3) = apply_refreshed_anchor(&probe, Some(fresh_c));
        assert_eq!(a3, Some(pool_a));
        assert_eq!(d3, -1);
        assert_eq!(s3.len(), 2);
        assert_eq!(s3[0].anchor, pool_b);
        assert_eq!(s3[0].delta, 1);
        assert_eq!(s3[1].anchor, fresh_c);
        assert_eq!(s3[1].delta, 0);
    }
}
