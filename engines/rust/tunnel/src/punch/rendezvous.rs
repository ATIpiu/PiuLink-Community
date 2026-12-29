use super::{
    run_punch_loop, IncomingPacket, Path, PunchCrypto, PunchedConn, RendezvousOutcome, SocketPool,
};
use crate::{
    nat_probe::{probe_nat_profile, NatKind, ProbeResult},
    signal_v3::{
        CandidateKind, CandidatesPayload, HelloPayload, HttpSignalTransport, PeerSignalEvent,
        PunchReportPayload, SignalCandidate, SignalTransport, SignalV3Client,
    },
    transport::{OsSocketFactory, UdpSocketFactory},
    Role, SocketBinder,
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, Mutex as AsyncMutex};

#[derive(Clone, Debug)]
pub struct PunchOptions {
    pub stun_override: Option<Vec<SocketAddr>>,
    pub stun_v6_override: Option<SocketAddr>,
    pub disable_sym_birthday: bool,
    pub total_timeout: Duration,
}

impl Default for PunchOptions {
    fn default() -> Self {
        let disable_sym_birthday = std::env::var_os("PIULINK_DISABLE_SYM_BIRTHDAY")
            .is_some_and(|v| v != "0" && !v.is_empty());
        Self {
            stun_override: None,
            stun_v6_override: None,
            disable_sym_birthday,
            total_timeout: Duration::from_secs(18),
        }
    }
}

pub async fn rendezvous_v3(
    base: &str,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    role: Role,
    host_fingerprint: Option<&str>,
    bound: Option<(&str, &Arc<SocketBinder>)>,
    stopping: Arc<AtomicBool>,
) -> Result<RendezvousOutcome, String> {
    rendezvous_v3_with_gateway(
        base,
        id,
        ticket,
        key,
        role,
        host_fingerprint,
        bound,
        None,
        stopping,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn rendezvous_v3_with_gateway(
    base: &str,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    role: Role,
    host_fingerprint: Option<&str>,
    bound: Option<(&str, &Arc<SocketBinder>)>,
    default_gateway_v4: Option<std::net::Ipv4Addr>,
    stopping: Arc<AtomicBool>,
) -> Result<RendezvousOutcome, String> {
    let stun_host = ureq::http::Uri::try_from(base)
        .ok()
        .and_then(|uri| uri.host().map(str::to_owned));
    let factory: Arc<dyn UdpSocketFactory> = Arc::new(
        OsSocketFactory::new(bound.map(|(iface, b)| (iface.to_owned(), b.clone())))
            .with_default_gateway_v4(default_gateway_v4),
    );
    let signal_transport: Arc<dyn SignalTransport> =
        Arc::new(HttpSignalTransport::with_stopping(base, stopping.clone()));
    rendezvous_v3_with_deps(
        factory,
        signal_transport,
        stun_host.as_deref(),
        id,
        ticket,
        key,
        role,
        host_fingerprint,
        PunchOptions::default(),
        stopping,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn rendezvous_v3_with_deps(
    factory: Arc<dyn UdpSocketFactory>,
    signal_transport: Arc<dyn SignalTransport>,
    stun_host: Option<&str>,
    id: &str,
    ticket: &str,
    key: &[u8; 32],
    role: Role,
    host_fingerprint: Option<&str>,
    opts: PunchOptions,
    stopping: Arc<AtomicBool>,
) -> Result<RendezvousOutcome, String> {
    let started = Instant::now();
    let crypto = PunchCrypto::new(key, id);

    // Start the signaling poll loop immediately in parallel with NAT probing so:
    // 1. The poll connection warms up and registers our peer IP while DNS/STUN runs.
    // 2. Peer Hello/Candidates arriving during probing are buffered without blocking.
    // 3. PeerFallbackV2 / V3Unsupported abort probing immediately without sending Hello.
    // We still wait for the real NAT profile before sending our first Hello because
    // peers (loop_runner.rs) only inspect Hello.nat, fingerprint, and signal_rtt_ms
    // on the first Hello event.
    let sig = SignalV3Client::new(
        signal_transport,
        id.to_owned(),
        ticket.to_owned(),
        *key,
        role,
        stopping.clone(),
    );

    let (poll_handle, forward_handle, mut sig_rx, mut fallback_rx) =
        spawn_poll_with_fallback_watch(&sig);

    let abort_poll = |poll_h: tokio::task::JoinHandle<()>, fwd_h: tokio::task::JoinHandle<()>| async move {
        poll_h.abort();
        fwd_h.abort();
        let _ = poll_h.await;
        let _ = fwd_h.await;
    };

    let mut probe: ProbeResult = match tokio::select! {
        p = probe_nat_profile(
            factory.clone(),
            stun_host,
            opts.stun_override.clone(),
            opts.stun_v6_override,
            &[],
        ) => Some(p),
        _ = wait_for_fallback(&mut fallback_rx) => None,
    } {
        Some(p) => p,
        None => {
            abort_poll(poll_handle, forward_handle).await;
            return Ok(RendezvousOutcome::FallbackToV2);
        }
    };

    if *fallback_rx.borrow() {
        abort_poll(poll_handle, forward_handle).await;
        return Ok(RendezvousOutcome::FallbackToV2);
    }

    let mut local_cands = build_initial_candidates(&probe);
    if local_cands.is_empty() {
        abort_poll(poll_handle, forward_handle).await;
        return Err("no direct UDP candidates on physical interfaces".into());
    }
    let pending_upnp = probe.pending_upnp.take();
    let mut active_upnp_lease = probe.v4_upnp.take();
    let is_simulated = factory.is_simulated();

    if !is_simulated {
        if let Some(IpAddr::V4(pub_v4)) = probe.v4_srflx.first().map(SocketAddr::ip) {
            let cooldown = same_ip_zero_rx_guard().remaining_cooldown(pub_v4, Instant::now());
            if !cooldown.is_zero() {
                let deadline_cd = tokio::time::Instant::now() + cooldown;
                while tokio::time::Instant::now() < deadline_cd {
                    if stopping.load(std::sync::atomic::Ordering::Acquire) {
                        abort_poll(poll_handle, forward_handle).await;
                        return Err("cancelled".into());
                    }
                    if *fallback_rx.borrow() {
                        abort_poll(poll_handle, forward_handle).await;
                        return Ok(RendezvousOutcome::FallbackToV2);
                    }
                    let step = deadline_cd
                        .saturating_duration_since(tokio::time::Instant::now())
                        .min(Duration::from_millis(100));
                    tokio::select! {
                        _ = tokio::time::sleep(step) => {}
                        _ = wait_for_fallback(&mut fallback_rx) => {
                            abort_poll(poll_handle, forward_handle).await;
                            return Ok(RendezvousOutcome::FallbackToV2);
                        }
                    }
                }
                // Refresh anchor after cooldown sleep so busy NAT port drift during
                // the 2–30s guard window does not make the Hello anchor stale.
                if probe.profile.v4_kind.is_symmetric() {
                    if let Some(refreshed) =
                        crate::punch::strategies::refresh_for_kind(factory.as_ref(), &probe).await
                    {
                        let (new_anchor, new_delta, new_secs) =
                            crate::punch::loop_runner::apply_refreshed_anchor(&probe, Some(refreshed));
                        probe.profile.v4_anchor = new_anchor;
                        probe.profile.v4_delta = new_delta;
                        probe.profile.v4_secondary_pools = new_secs;
                        if !probe.v4_srflx.contains(&refreshed) {
                            probe.v4_srflx.insert(0, refreshed);
                        }
                        local_cands = build_initial_candidates(&probe);
                    }
                }
            }
        }
    }

    // Use the real signaling RTT measured by the initial wait_ms=0 poll that ran in
    // parallel with NAT probing, falling back to 40ms only if the probe has not yet
    // produced a sample within a short grace window.
    let signal_rtt_ms = match tokio::select! {
        rtt = sig.wait_measured_rtt_ms(Duration::from_millis(250)) => Some(rtt),
        _ = wait_for_fallback(&mut fallback_rx) => None,
    } {
        Some(Some(rtt)) => rtt,
        Some(None) => 40,
        None => {
            abort_poll(poll_handle, forward_handle).await;
            return Ok(RendezvousOutcome::FallbackToV2);
        }
    };
    let hello = HelloPayload {
        fingerprint: host_fingerprint.unwrap_or("").to_owned(),
        nat: probe.profile.clone(),
        signal_rtt_ms,
        candidates: local_cands.clone(),
        stage3_swap: true,
    };
    let ack = match sig.send_hello(&hello).await {
        Ok(ack) => ack,
        Err(crate::signal_v3::SignalError::V3Unsupported) => {
            abort_poll(poll_handle, forward_handle).await;
            return Ok(RendezvousOutcome::FallbackToV2);
        }
        Err(crate::signal_v3::SignalError::Cancelled) => {
            abort_poll(poll_handle, forward_handle).await;
            return Err("cancelled".into());
        }
        Err(crate::signal_v3::SignalError::Fatal(msg)) => {
            abort_poll(poll_handle, forward_handle).await;
            return Err(msg);
        }
    };

    if ack.peer_mode == crate::signal_v3::PeerMode::V2 {
        abort_poll(poll_handle, forward_handle).await;
        return Ok(RendezvousOutcome::FallbackToV2);
    }

    // The server's alternate list arrives after the initial hello. Probe before handing
    // this socket to the packet reader so they cannot consume each other's replies.
    // Whenever we collected fewer than 2 IPv4 STUN samples (including 0 or 1 sample where
    // NatKind degenerates to Unknown), supplement with ack.extra_stun and reclassify NatKind.
    if probe.v4_samples < 2 && !ack.extra_stun.is_empty() {
        if let Some(sock) = probe.v4_sock.as_deref() {
            let primary = probe
                .primary_stun_v4
                .map(|addr| addr.ip())
                .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
            let extra = async {
                let server = crate::stun::resolve_extra_stun_v4(&ack.extra_stun, primary).await?;
                let mapped = crate::stun::probe_binding(sock, server, &[150, 250]).await?;
                Some((server, mapped))
            };
            if let Ok(Some((server, addr))) = tokio::time::timeout(Duration::from_millis(800), extra).await {
                let already_advertised = local_cands.iter().any(|c| c.addr == addr);
                let distinct_stun_ip = !primary.is_unspecified() && server.ip() != primary;
                let prev_nat = probe.profile.clone();
                probe.reclassify_with_extra_sample_from(addr, Some(server.ip()), distinct_stun_ip);
                let nat_changed = probe.profile.v4_kind != prev_nat.v4_kind
                    || probe.profile.v4_delta != prev_nat.v4_delta
                    || probe.profile.v4_anchor != prev_nat.v4_anchor
                    || probe.profile.v4_secondary_pools != prev_nat.v4_secondary_pools
                    || probe.profile.v4_egress.len() != prev_nat.v4_egress.len();
                if !already_advertised {
                    let candidate = SignalCandidate {
                        id: local_cands.iter().map(|candidate| candidate.id).max().unwrap_or(0) + 1,
                        kind: CandidateKind::SrflxV4,
                        addr,
                        pri: 120,
                    };
                    local_cands.push(candidate.clone());
                    let signal = sig.clone();
                    tokio::spawn(async move {
                        let _ = signal
                            .send_candidates(&CandidatesPayload {
                                candidates: vec![candidate],
                            })
                            .await;
                    });
                }
                if nat_changed {
                    let updated_hello = HelloPayload {
                        fingerprint: host_fingerprint.unwrap_or("").to_owned(),
                        nat: probe.profile.clone(),
                        signal_rtt_ms,
                        candidates: local_cands.clone(),
                        stage3_swap: true,
                    };
                    let signal = sig.clone();
                    tokio::spawn(async move {
                        let _ = signal.send_hello(&updated_hello).await;
                    });
                }
            }
        }
    }
    let (pkt_tx, mut pkt_rx) = mpsc::unbounded_channel::<IncomingPacket>();
    let mut pool = SocketPool::new(crypto.clone(), pkt_tx);

    let v4_sock_idx = match (probe.v4_sock.clone(), probe.v4_local) {
        (Some(sock), Some(local)) => Some(pool.add(sock, local)),
        _ => None,
    };
    let mut extra_v4_sock_idxs = Vec::with_capacity(probe.extra_v4_socks.len());
    for (sock, local) in &probe.extra_v4_socks {
        extra_v4_sock_idxs.push(pool.add(sock.clone(), *local));
    }
    let v6_sock_idx = match (probe.v6_sock.clone(), probe.v6_local) {
        (Some(sock), Some(local)) => Some(pool.add(sock, local)),
        _ => None,
    };

    let local_sig_rtt = if ack.rtt_ms > 0 {
        ack.rtt_ms
    } else {
        signal_rtt_ms
    };
    let mut telemetry = PunchTelemetry::default();
    let outcome = run_punch_loop(
        role,
        factory,
        &probe,
        &mut local_cands,
        pending_upnp,
        &mut active_upnp_lease,
        v4_sock_idx,
        &extra_v4_sock_idxs,
        v6_sock_idx,
        local_sig_rtt,
        &sig,
        &mut sig_rx,
        &mut pkt_rx,
        &mut pool,
        &crypto,
        &opts,
        started,
        stopping,
        &mut telemetry,
    )
    .await;

    abort_poll(poll_handle, forward_handle).await;

    let build_report = |outcome_str: &str,
                        win_path: Option<String>,
                        fail_reason: Option<String>,
                        fail_detail: Option<String>| {
        PunchReportPayload {
            outcome: outcome_str.to_owned(),
            stage: telemetry.stage,
            duration_ms: started.elapsed().as_millis().min(u64::MAX as u128) as u64,
            win_path,
            fail_reason,
            fail_detail,
            local_nat: probe.profile.v4_kind,
            remote_nat: telemetry.remote_nat,
            local_delta: probe.profile.v4_delta,
            remote_delta: telemetry.remote_delta,
            local_v6: probe.profile.v6_reachable,
            remote_v6: telemetry.remote_v6,
            local_upnp: probe.profile.upnp_mapped,
            remote_upnp: telemetry.remote_upnp,
        }
    };

    match outcome {
        Ok(WinResult::FallbackToV2) => {
            pool.close_all_except(None).await;
            let report = build_report("fallback_v2", None, None, None);
            let _ = tokio::time::timeout(
                Duration::from_millis(600),
                sig.send_punch_report(&report),
            )
            .await;
            Ok(RendezvousOutcome::FallbackToV2)
        }
        Ok(WinResult::Won {
            sock_idx,
            peer,
            fingerprint,
            initial_packet,
        }) => {
            let (sock, local) = pool
                .close_all_except(Some(sock_idx))
                .await
                .ok_or_else(|| "missing winning socket".to_string())?;
            // A nomination can finish during a low-TTL discovery wave. All probing
            // tasks have stopped, so subsequent traffic must use the data-plane TTL.
            if local.is_ipv4() {
                sock.set_ttl_v4(64).map_err(|e| format!("restore data socket TTL: {e}"))?;
            }
            if !is_simulated {
                if let SocketAddr::V4(v4) = local {
                    crate::nat_probe::remember_best_v4_port(*v4.ip(), v4.port());
                }
                if let Some(IpAddr::V4(pub_v4)) = probe.v4_srflx.first().map(SocketAddr::ip) {
                    same_ip_zero_rx_guard().record_success(pub_v4);
                }
            }
            sock.tune_media_buffers();
            let has_initial = initial_packet
                .as_ref()
                .is_some_and(|(pkt, _)| super::conn::is_likely_quic_or_raw(pkt));
            let mut buffered = std::collections::VecDeque::new();
            if let Some(pkt) = initial_packet {
                buffered.push_back(pkt);
            }
            let conn = Arc::new(PunchedConn {
                sock,
                local,
                peer: Arc::new(std::sync::RwLock::new(peer)),
                peer_locked: std::sync::atomic::AtomicBool::new(has_initial),
                crypto,
                created_at: Instant::now(),
                tx_lock: AsyncMutex::new(()),
                buffered: AsyncMutex::new(buffered),
            });
            let resolved_fp = match role {
                Role::Source => fingerprint,
                Role::Host => host_fingerprint.unwrap_or("").to_owned(),
            };
            // Report connected outcome asynchronously with a generous timeout so data-plane startup
            // is never delayed while still avoiding spurious v3_expired_no_report audit entries.
            let report = build_report("connected", telemetry.win_path.clone(), None, None);
            if std::env::var_os("PIULINK_ICE_DEBUG")
                .is_some_and(|v| v != "0" && !v.is_empty())
            {
                eprintln!(
                    "[punch_v3] CONNECTED role={:?} stage={} dur={}ms win_path={:?} local_nat={:?}(d={:?},v6={},upnp={}) remote_nat={:?}(d={:?},v6={:?},upnp={:?}) local_cands={}",
                    role,
                    report.stage,
                    report.duration_ms,
                    report.win_path,
                    report.local_nat,
                    report.local_delta,
                    report.local_v6,
                    report.local_upnp,
                    report.remote_nat,
                    report.remote_delta,
                    report.remote_v6,
                    report.remote_upnp,
                    local_cands.len(),
                );
            }
            let sig_c = sig.clone();
            tokio::spawn(async move {
                let _ = tokio::time::timeout(
                    Duration::from_millis(2500),
                    sig_c.send_punch_report_final(&report),
                )
                .await;
            });
            Ok(RendezvousOutcome::Connected(Path {
                connection: conn,
                local,
                peer,
                fingerprint: resolved_fp,
                _upnp_lease: active_upnp_lease,
            }))
        }
        Err(err) => {
            pool.close_all_except(None).await;
            if err == "cancelled" {
                let report = build_report("cancelled", None, Some("cancelled".to_owned()), None);
                let _ = tokio::time::timeout(
                    Duration::from_millis(400),
                    sig.send_punch_report_final(&report),
                )
                .await;
            } else {
                if !is_simulated && telemetry.same_public_ip && telemetry.rx_packets == 0 {
                    if let Some(IpAddr::V4(pub_v4)) = probe.v4_srflx.first().map(SocketAddr::ip) {
                        same_ip_zero_rx_guard().record_failure(pub_v4, Instant::now());
                    }
                }
                let (fail_reason, fail_detail) = classify_and_sanitize_fail_detail(&err);
                let report = build_report(
                    "failed",
                    None,
                    Some(fail_reason.to_owned()),
                    Some(fail_detail),
                );
                if std::env::var_os("PIULINK_ICE_DEBUG")
                    .is_some_and(|v| v != "0" && !v.is_empty())
                {
                    eprintln!(
                        "[punch_v3] FAILED role={:?} stage={} dur={}ms local_nat={:?}(d={:?},v6={},upnp={}) remote_nat={:?}(d={:?},v6={:?},upnp={:?}) local_cands={} reason={:?} detail={:?} err={}",
                        role,
                        report.stage,
                        report.duration_ms,
                        report.local_nat,
                        report.local_delta,
                        report.local_v6,
                        report.local_upnp,
                        report.remote_nat,
                        report.remote_delta,
                        report.remote_v6,
                        report.remote_upnp,
                        local_cands.len(),
                        report.fail_reason,
                        report.fail_detail,
                        err
                    );
                }
                let _ = tokio::time::timeout(
                    Duration::from_millis(1500),
                    sig.send_punch_report(&report),
                )
                .await;
            }
            Err(err)
        }
    }
}

fn spawn_poll_with_fallback_watch(
    sig: &Arc<SignalV3Client>,
) -> (
    tokio::task::JoinHandle<()>,
    tokio::task::JoinHandle<()>,
    mpsc::UnboundedReceiver<PeerSignalEvent>,
    tokio::sync::watch::Receiver<bool>,
) {
    let (sig_tx, sig_rx) = mpsc::unbounded_channel::<PeerSignalEvent>();
    let (raw_sig_tx, mut raw_sig_rx) = mpsc::unbounded_channel::<PeerSignalEvent>();
    let (fallback_tx, fallback_rx) = tokio::sync::watch::channel(false);
    let poll_handle = sig.spawn_poll_loop(raw_sig_tx);
    let forward_handle = tokio::spawn(async move {
        while let Some(ev) = raw_sig_rx.recv().await {
            if matches!(
                ev,
                PeerSignalEvent::V3Unsupported | PeerSignalEvent::PeerFallbackV2
            ) {
                let _ = fallback_tx.send(true);
            }
            if sig_tx.send(ev).is_err() {
                break;
            }
        }
    });
    (poll_handle, forward_handle, sig_rx, fallback_rx)
}

async fn wait_for_fallback(rx: &mut tokio::sync::watch::Receiver<bool>) {
    while !*rx.borrow_and_update() {
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct PunchTelemetry {
    pub(super) stage: u8,
    pub(super) win_path: Option<String>,
    pub(super) remote_nat: Option<NatKind>,
    pub(super) remote_delta: Option<i16>,
    pub(super) remote_v6: Option<bool>,
    pub(super) remote_upnp: Option<bool>,
    pub(super) same_public_ip: bool,
    pub(super) rx_packets: u64,
}

#[derive(Default)]
struct SameIpZeroRxGuard {
    entries: std::sync::Mutex<std::collections::HashMap<std::net::Ipv4Addr, (u32, Instant)>>,
}

impl SameIpZeroRxGuard {
    const BASE_COOLDOWN_SECS: u64 = 2;
    const MAX_COOLDOWN_SECS: u64 = 30;
    const IDLE_RESET_SECS: u64 = 120;
    const MAX_ENTRIES: usize = 64;

    fn remaining_cooldown(&self, ip: std::net::Ipv4Addr, now: Instant) -> Duration {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(&(streak, last_fail)) = guard.get(&ip) else {
            return Duration::ZERO;
        };
        let elapsed = now.saturating_duration_since(last_fail);
        if elapsed >= Duration::from_secs(Self::IDLE_RESET_SECS) {
            guard.remove(&ip);
            return Duration::ZERO;
        }
        let shift = streak.saturating_sub(1).min(4);
        let backoff = Duration::from_secs(
            (Self::BASE_COOLDOWN_SECS << shift).min(Self::MAX_COOLDOWN_SECS),
        );
        backoff.saturating_sub(elapsed)
    }

    fn record_failure(&self, ip: std::net::Ipv4Addr, now: Instant) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= Self::MAX_ENTRIES && !guard.contains_key(&ip) {
            guard.retain(|_, (_, ts)| {
                now.saturating_duration_since(*ts) < Duration::from_secs(Self::IDLE_RESET_SECS)
            });
            if guard.len() >= Self::MAX_ENTRIES {
                guard.clear();
            }
        }
        let entry = guard.entry(ip).or_insert((0, now));
        if now.saturating_duration_since(entry.1) >= Duration::from_secs(Self::IDLE_RESET_SECS) {
            entry.0 = 1;
        } else {
            entry.0 = entry.0.saturating_add(1);
        }
        entry.1 = now;
    }

    fn record_success(&self, ip: std::net::Ipv4Addr) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&ip);
    }
}

fn same_ip_zero_rx_guard() -> &'static SameIpZeroRxGuard {
    static GUARD: std::sync::OnceLock<SameIpZeroRxGuard> = std::sync::OnceLock::new();
    GUARD.get_or_init(SameIpZeroRxGuard::default)
}

pub(super) enum WinResult {
    FallbackToV2,
    Won {
        sock_idx: usize,
        peer: SocketAddr,
        fingerprint: String,
        initial_packet: Option<(Vec<u8>, SocketAddr)>,
    },
}

fn build_initial_candidates(probe: &ProbeResult) -> Vec<SignalCandidate> {
    let mut cands = Vec::new();
    let mut id = 1u32;

    for &lan in &probe.lan_v4 {
        cands.push(SignalCandidate {
            id,
            kind: CandidateKind::LanV4,
            addr: lan,
            pri: 1000,
        });
        id += 1;
    }

    if let Some(srflx6) = probe.v6_srflx {
        cands.push(SignalCandidate {
            id,
            kind: CandidateKind::SrflxV6,
            addr: srflx6,
            pri: 310,
        });
        id += 1;
    }
    if probe.profile.v6_reachable || probe.v6_srflx.is_some() {
        if let Some(local6) = probe.v6_local {
            if !local6.ip().is_unspecified() && Some(local6) != probe.v6_srflx {
                cands.push(SignalCandidate {
                    id,
                    kind: CandidateKind::HostV6,
                    addr: local6,
                    pri: 300,
                });
                id += 1;
            }
        }
    }

    if let Some(ref upnp) = probe.v4_upnp {
        cands.push(SignalCandidate {
            id,
            kind: CandidateKind::UpnpV4,
            addr: upnp.external,
            pri: 220,
        });
        id += 1;
    }

    if probe.profile.v4_kind == NatKind::MultiWan {
        // Guarantee one representative anchor per unique egress IP first, then up to 2 extra
        // distinct ports (total SrflxV4 capped at 6) so secondary WAN IPs are never evicted.
        let mut seen_ips = std::collections::HashSet::new();
        let mut seen_addrs = std::collections::HashSet::new();
        let mut emitted = 0usize;
        for &srflx in &probe.v4_srflx {
            if probe.v4_upnp.as_ref().is_some_and(|u| u.external == srflx) {
                continue;
            }
            if seen_ips.insert(srflx.ip()) && seen_addrs.insert(srflx) {
                cands.push(SignalCandidate {
                    id,
                    kind: CandidateKind::SrflxV4,
                    addr: srflx,
                    pri: 120u32.saturating_sub(emitted as u32),
                });
                id += 1;
                emitted += 1;
                if emitted >= 4 {
                    break;
                }
            }
        }
        for &srflx in &probe.v4_srflx {
            if emitted >= 6 {
                break;
            }
            if probe.v4_upnp.as_ref().is_some_and(|u| u.external == srflx) {
                continue;
            }
            if seen_addrs.insert(srflx) {
                cands.push(SignalCandidate {
                    id,
                    kind: CandidateKind::SrflxV4,
                    addr: srflx,
                    pri: 120u32.saturating_sub(emitted as u32),
                });
                id += 1;
                emitted += 1;
            }
        }
    } else if probe.profile.v4_kind.is_symmetric() {
        // Broadcast primary anchor plus distinct secondary-pool SrflxV4 candidates (up to 4)
        // so dual-pool symmetric NATs advertise every observed port pool even without MultiWan.
        let mut emitted_addrs: Vec<SocketAddr> = Vec::new();
        let mut try_push_sym = |addr: SocketAddr, check_far: bool| {
            if emitted_addrs.len() >= 4
                || probe.v4_upnp.as_ref().is_some_and(|u| u.external == addr)
                || emitted_addrs.contains(&addr)
            {
                return;
            }
            if check_far
                && emitted_addrs.iter().any(|e| {
                    e.ip() == addr.ip()
                        && crate::nat_probe::signed_port_diff(e.port(), addr.port()).abs() <= 128
                })
            {
                return;
            }
            let pri = 120u32.saturating_sub(emitted_addrs.len() as u32);
            emitted_addrs.push(addr);
            cands.push(SignalCandidate {
                id,
                kind: CandidateKind::SrflxV4,
                addr,
                pri,
            });
            id += 1;
        };
        if let Some(anchor) = probe.profile.v4_anchor {
            try_push_sym(anchor, false);
        } else if let Some(&first) = probe
            .v4_srflx
            .iter()
            .find(|&&s| !probe.v4_upnp.as_ref().is_some_and(|u| u.external == s))
        {
            try_push_sym(first, false);
        }
        for sec in &probe.profile.v4_secondary_pools {
            try_push_sym(sec.anchor, false);
        }
        for &srflx in &probe.v4_srflx {
            try_push_sym(srflx, true);
        }
    } else if let Some(&srflx) = probe
        .v4_srflx
        .iter()
        .find(|&&s| !probe.v4_upnp.as_ref().is_some_and(|u| u.external == s))
    {
        cands.push(SignalCandidate {
            id,
            kind: CandidateKind::SrflxV4,
            addr: srflx,
            pri: 120,
        });
        id += 1;
    }

    // Tailscale EndpointSTUN4LocalPort: when behind symmetric NAT, also advertise
    // (wan_ip, local_port) to cover manual port forwarding and first-packet port preservation.
    if probe.profile.v4_kind.is_symmetric() {
        if let (Some(&first_srflx), Some(v4_local)) = (probe.v4_srflx.first(), probe.v4_local) {
            if v4_local.port() != 0 {
                let local_port_cand = SocketAddr::new(first_srflx.ip(), v4_local.port());
                if !cands.iter().any(|c| c.addr == local_port_cand) {
                    cands.push(SignalCandidate {
                        id,
                        kind: CandidateKind::SrflxV4,
                        addr: local_port_cand,
                        pri: 115,
                    });
                    id += 1;
                }
            }
        }
    }

    // Only fall back to unverified HostV6 when there are zero IPv4 candidates (IPv6-only LAN).
    if cands.is_empty() {
        if let Some(local6) = probe.v6_local {
            if !local6.ip().is_unspecified() {
                cands.push(SignalCandidate {
                    id,
                    kind: CandidateKind::HostV6,
                    addr: local6,
                    pri: 300,
                });
            }
        }
    }

    cands
}

#[derive(Clone, Debug)]
pub(super) struct WonCandidate {
    pub(super) sock_idx: usize,
    pub(super) peer: SocketAddr,
    pub(super) score: i32,
}

pub(super) fn path_bonus(kind: Option<CandidateKind>, peer: SocketAddr) -> i32 {
    match kind {
        Some(CandidateKind::LanV4) => 1000,
        Some(CandidateKind::UpnpV4) => 220,
        Some(CandidateKind::SrflxV6 | CandidateKind::HostV6) => 160,
        Some(CandidateKind::SrflxV4) => 100,
        None => {
            if peer.is_ipv6() {
                160
            } else {
                100
            }
        }
    }
}

const MAX_FAIL_DETAIL_CHARS: usize = 256;

fn classify_and_sanitize_fail_detail(err: &str) -> (&'static str, String) {
    let reason = if err.starts_with("direct punch v3 timed out") {
        "timeout"
    } else if err == "cancelled" {
        "cancelled"
    } else if err.contains("no direct UDP candidates") {
        "no_candidates"
    } else if err.contains("socket") || err.contains("TTL") {
        "socket_error"
    } else if err.contains("signal") {
        "signal_error"
    } else {
        "error"
    };
    (reason, sanitize_fail_detail(err))
}

fn is_sensitive_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "token"
            | "ticket"
            | "secret"
            | "password"
            | "passwd"
            | "proof"
            | "signature"
            | "sig"
            | "wrapped"
            | "key"
            | "auth"
            | "authorization"
            | "cookie"
    )
}

fn looks_like_ip_or_socket(s: &str) -> bool {
    if s.parse::<SocketAddr>().is_ok() || s.parse::<IpAddr>().is_ok() {
        return true;
    }
    if let Some(inner) = s.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
        let base = inner.split('%').next().unwrap_or(inner);
        if base.parse::<std::net::Ipv6Addr>().is_ok() {
            return true;
        }
    }
    if let Some(bracket_end) = s.find("]:") {
        if let Some(inner) = s[..bracket_end].strip_prefix('[') {
            let base = inner.split('%').next().unwrap_or(inner);
            let port = &s[bracket_end + 2..];
            if base.parse::<std::net::Ipv6Addr>().is_ok() && port.parse::<u16>().is_ok() {
                return true;
            }
        }
    }
    if let Some((base, _zone)) = s.split_once('%') {
        if base.parse::<std::net::Ipv6Addr>().is_ok() {
            return true;
        }
    }
    false
}

fn looks_like_long_token(s: &str) -> bool {
    s.len() >= 32
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'_' | b'-' | b'='))
}

fn redact_value_token(tok: &str) -> String {
    let lead_trim = |c: char| matches!(c, '(' | '{' | '\'' | '"' | '<');
    let trail_trim = |c: char| matches!(c, ')' | '}' | ',' | ';' | '.' | '\'' | '"' | '>');

    let start = tok.find(|c| !lead_trim(c)).unwrap_or(tok.len());
    let rest = &tok[start..];
    let end_rel = rest
        .rfind(|c| !trail_trim(c))
        .map(|i| i + rest[i..].chars().next().map_or(0, char::len_utf8))
        .unwrap_or(0);
    let prefix = &tok[..start];
    let core = &rest[..end_rel];
    let suffix = &rest[end_rel..];

    if core.is_empty() {
        return tok.to_owned();
    }
    if looks_like_ip_or_socket(core) {
        return format!("{prefix}<ip>{suffix}");
    }
    if looks_like_long_token(core) {
        return format!("{prefix}<redacted>{suffix}");
    }
    tok.to_owned()
}

fn sanitize_fail_detail(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut prev_space = true;
    for ch in raw.chars() {
        if ch == '\r' || ch == '\n' || ch == '\t' || ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else if !ch.is_control() {
            normalized.push(ch);
            prev_space = false;
        }
    }
    let normalized = normalized.trim();
    if normalized.is_empty() {
        return String::new();
    }

    let mut out_words = Vec::new();
    let mut redact_next = false;
    for word in normalized.split(' ') {
        if redact_next {
            out_words.push("<redacted>".to_owned());
            redact_next = false;
            continue;
        }
        if word.eq_ignore_ascii_case("bearer") {
            out_words.push(word.to_owned());
            redact_next = true;
            continue;
        }
        if let Some((lhs, rhs)) = word.split_once('=') {
            let clean_key = lhs.trim_start_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
            if is_sensitive_key(clean_key) {
                let trail = rhs
                    .rfind(|c: char| !matches!(c, ')' | '}' | ',' | ';' | '.' | '\'' | '"' | '>'))
                    .map(|i| &rhs[i + rhs[i..].chars().next().map_or(0, char::len_utf8)..])
                    .unwrap_or("");
                out_words.push(format!("{lhs}=<redacted>{trail}"));
                continue;
            }
            out_words.push(format!("{lhs}={}", redact_value_token(rhs)));
            continue;
        }
        out_words.push(redact_value_token(word));
    }

    let joined = out_words.join(" ");
    joined.chars().take(MAX_FAIL_DETAIL_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_fail_detail_redacts_ips_control_chars_and_tokens() {
        let raw = "dial 203.0.113.42:51820\r\npeer=[2001:db8::1]:443\x07 ipv6 2001:db8:abcd::56 token=supersecret123 Bearer eyJhbGciOiJIUzI1NiJ9";
        let (reason, detail) = classify_and_sanitize_fail_detail(raw);
        assert_eq!(reason, "error");
        assert!(!detail.contains("203.0.113.42"), "IPv4 leaked: {detail}");
        assert!(!detail.contains("2001:db8"), "IPv6 leaked: {detail}");
        assert!(!detail.contains('\n') && !detail.contains('\r') && !detail.contains('\x07'));
        assert!(!detail.contains("supersecret123"), "token leaked: {detail}");
        assert!(!detail.contains("eyJhbGciOiJIUzI1NiJ9"), "bearer leaked: {detail}");
        assert!(detail.contains("<ip>"));
        assert!(detail.contains("token=<redacted>"));
        assert!(detail.contains("Bearer <redacted>"));
    }

    #[test]
    fn sanitize_fail_detail_preserves_timeout_summary_and_truncates_utf8() {
        let timeout_msg = "direct punch v3 timed out (local=SymHard, remote=Some(SymHard), stage=2, remote_delta=Some(0), remote_cands=3, rx_packets=0)";
        let (reason, detail) = classify_and_sanitize_fail_detail(timeout_msg);
        assert_eq!(reason, "timeout");
        assert_eq!(detail, timeout_msg);

        let long_cn = "打洞失败".repeat(80);
        let (_, truncated) = classify_and_sanitize_fail_detail(&long_cn);
        assert_eq!(truncated.chars().count(), MAX_FAIL_DETAIL_CHARS);
    }

    #[tokio::test]
    async fn poll_fallback_watch_signals_immediately_and_preserves_event_order() {
        use crate::signal_v3::{
            PollBatch, SignalAck, SignalEnvelope, SignalError, SignalTransport, PeerMode,
        };
        use crate::nat_probe::{NatProfile, PortPoolHint};

        struct ScriptedTransport {
            events: std::sync::Mutex<Vec<Result<PollBatch, SignalError>>>,
            polls: std::sync::atomic::AtomicUsize,
            sent: std::sync::atomic::AtomicUsize,
        }

        #[async_trait::async_trait]
        impl SignalTransport for ScriptedTransport {
            async fn send_signal(
                &self,
                _id: &str,
                _ticket: &str,
                _envelope: SignalEnvelope,
            ) -> Result<SignalAck, SignalError> {
                self.sent.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(SignalAck {
                    ack_seq: 1,
                    peer_mode: PeerMode::V3,
                    extra_stun: Vec::new(),
                    rtt_ms: 10,
                })
            }

            async fn poll_signals(
                &self,
                _id: &str,
                _ticket: &str,
                _after_seq: u32,
                _wait_ms: u32,
            ) -> Result<PollBatch, SignalError> {
                self.polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut guard = self.events.lock().unwrap();
                if guard.is_empty() {
                    Ok(PollBatch {
                        peer_mode: PeerMode::Unknown,
                        events: Vec::new(),
                        rtt_ms: None,
                    })
                } else {
                    guard.remove(0)
                }
            }
        }

        let key = [7u8; 32];
        let id = "0123456789abcdef0123456789abcdef";
        let hello_body = serde_json::to_string(&HelloPayload {
            fingerprint: "fp-host".into(),
            nat: NatProfile {
                v4_kind: NatKind::Cone,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: None,
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            signal_rtt_ms: 20,
            candidates: Vec::new(),
            stage3_swap: false,
        })
        .unwrap();
        let hello_env = SignalEnvelope::sign(&key, id, Role::Host, 1, "hello", hello_body);
        let cands_body =
            serde_json::to_string(&CandidatesPayload { candidates: Vec::new() }).unwrap();
        let cands_env = SignalEnvelope::sign(&key, id, Role::Host, 2, "candidates", cands_body);

        let transport = Arc::new(ScriptedTransport {
            events: std::sync::Mutex::new(vec![
                Ok(PollBatch {
                    peer_mode: PeerMode::V3,
                    events: vec![(1, hello_env), (2, cands_env)],
                    rtt_ms: Some(15),
                }),
                Err(SignalError::V3Unsupported),
            ]),
            polls: std::sync::atomic::AtomicUsize::new(0),
            sent: std::sync::atomic::AtomicUsize::new(0),
        });

        let sig = SignalV3Client::new(
            transport.clone(),
            id.to_owned(),
            "ticket".to_owned(),
            key,
            Role::Source,
            Arc::new(AtomicBool::new(false)),
        );
        let (poll_h, fwd_h, mut sig_rx, fallback_rx) = spawn_poll_with_fallback_watch(&sig);

        // First batch delivers Hello then Candidates in exact FIFO order without tripping fallback.
        let ev1 = tokio::time::timeout(Duration::from_secs(1), sig_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(ev1, PeerSignalEvent::Hello(h) if h.fingerprint == "fp-host"));
        let ev2 = tokio::time::timeout(Duration::from_secs(1), sig_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(ev2, PeerSignalEvent::Candidates(_)));
        assert!(!*fallback_rx.borrow());

        // Subsequent V3Unsupported trips the fallback watch immediately.
        // Because seen_any_v3 became true on batch 1, poll loop emits Closed instead of V3Unsupported.
        let ev3 = tokio::time::timeout(Duration::from_secs(1), sig_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(ev3, PeerSignalEvent::Closed(_)));
        assert!(!*fallback_rx.borrow());

        poll_h.abort();
        fwd_h.abort();
        let _ = poll_h.await;
        let _ = fwd_h.await;
        assert!(transport.polls.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        assert_eq!(transport.sent.load(std::sync::atomic::Ordering::SeqCst), 0);

        // Fresh transport returning PeerMode::V2 immediately triggers wait_for_fallback.
        let v2_transport = Arc::new(ScriptedTransport {
            events: std::sync::Mutex::new(vec![Ok(PollBatch {
                peer_mode: PeerMode::V2,
                events: Vec::new(),
                rtt_ms: None,
            })]),
            polls: std::sync::atomic::AtomicUsize::new(0),
            sent: std::sync::atomic::AtomicUsize::new(0),
        });
        let sig_v2 = SignalV3Client::new(
            v2_transport,
            id.to_owned(),
            "ticket".to_owned(),
            key,
            Role::Source,
            Arc::new(AtomicBool::new(false)),
        );
        let (poll_h2, fwd_h2, _sig_rx2, mut fallback_rx2) = spawn_poll_with_fallback_watch(&sig_v2);
        tokio::time::timeout(Duration::from_secs(1), wait_for_fallback(&mut fallback_rx2))
            .await
            .expect("PeerMode::V2 must trigger fallback watch promptly");
        poll_h2.abort();
        fwd_h2.abort();
        let _ = poll_h2.await;
        let _ = fwd_h2.await;
    }

    #[tokio::test]
    async fn rendezvous_aborts_poll_when_no_candidates_and_handles_v2_peer_during_probe() {
        use crate::signal_v3::{PeerMode, PollBatch, SignalAck, SignalEnvelope, SignalError};
        use crate::transport::{UdpSocketFactory, UdpSocketLike};
        use crate::net_iface::{V4IfaceAddr, V6IfaceAddr};

        struct EmptyIfaceFactory;
        impl UdpSocketFactory for EmptyIfaceFactory {
            fn local_v4_ifaces(&self) -> Vec<V4IfaceAddr> {
                Vec::new()
            }
            fn local_v6_ifaces(&self) -> Vec<V6IfaceAddr> {
                Vec::new()
            }
            fn bind_v4(
                &self,
                _ip: std::net::Ipv4Addr,
                _port: u16,
                _if_index: u32,
            ) -> std::io::Result<Arc<dyn UdpSocketLike>> {
                Err(std::io::Error::other("no iface"))
            }
            fn bind_ephemeral_v4_many(
                &self,
                _ip: std::net::Ipv4Addr,
                _count: usize,
                _if_index: u32,
            ) -> Vec<Arc<dyn UdpSocketLike>> {
                Vec::new()
            }
            fn bind_v6(
                &self,
                _ip: std::net::Ipv6Addr,
                _port: u16,
                _if_index: u32,
            ) -> std::io::Result<Arc<dyn UdpSocketLike>> {
                Err(std::io::Error::other("no iface"))
            }
            fn default_gateway_v4(&self) -> Option<std::net::Ipv4Addr> {
                None
            }
            fn is_simulated(&self) -> bool {
                true
            }
        }

        struct V2PeerTransport {
            poll_started: Arc<tokio::sync::Notify>,
            sent_count: Arc<std::sync::atomic::AtomicUsize>,
            peer_mode: PeerMode,
        }

        #[async_trait::async_trait]
        impl SignalTransport for V2PeerTransport {
            async fn send_signal(
                &self,
                _id: &str,
                _ticket: &str,
                _envelope: SignalEnvelope,
            ) -> Result<SignalAck, SignalError> {
                self.sent_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(SignalAck {
                    ack_seq: 1,
                    peer_mode: self.peer_mode,
                    extra_stun: Vec::new(),
                    rtt_ms: 10,
                })
            }
            async fn poll_signals(
                &self,
                _id: &str,
                _ticket: &str,
                _after_seq: u32,
                _wait_ms: u32,
            ) -> Result<PollBatch, SignalError> {
                self.poll_started.notify_waiters();
                if self.peer_mode == PeerMode::V2 {
                    return Ok(PollBatch {
                        peer_mode: PeerMode::V2,
                        events: Vec::new(),
                        rtt_ms: None,
                    });
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok(PollBatch {
                    peer_mode: PeerMode::Unknown,
                    events: Vec::new(),
                    rtt_ms: None,
                })
            }
        }

        let sent_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let transport = Arc::new(V2PeerTransport {
            poll_started: Arc::new(tokio::sync::Notify::new()),
            sent_count: sent_count.clone(),
            peer_mode: PeerMode::Unknown,
        });
        let err = rendezvous_v3_with_deps(
            Arc::new(EmptyIfaceFactory),
            transport,
            None,
            "0123456789abcdef0123456789abcdef",
            "ticket",
            &[3u8; 32],
            Role::Source,
            None,
            PunchOptions::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
        assert!(err.is_err());
        assert_eq!(sent_count.load(std::sync::atomic::Ordering::SeqCst), 0);

        let sent_v2 = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let v2_transport = Arc::new(V2PeerTransport {
            poll_started: Arc::new(tokio::sync::Notify::new()),
            sent_count: sent_v2.clone(),
            peer_mode: PeerMode::V2,
        });
        let outcome = rendezvous_v3_with_deps(
            Arc::new(EmptyIfaceFactory),
            v2_transport,
            None,
            "0123456789abcdef0123456789abcdef",
            "ticket",
            &[3u8; 32],
            Role::Source,
            None,
            PunchOptions::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
        // EmptyIfaceFactory has no interfaces, so either the concurrent V2 poll wins
        // (FallbackToV2) or the fast empty-interface check aborts the poll loop and
        // returns Err("no direct UDP candidates..."). Either way, no Hello is sent.
        match outcome {
            Ok(RendezvousOutcome::FallbackToV2) => {}
            Err(msg) => assert!(msg.contains("no direct UDP candidates"), "unexpected err: {msg}"),
            Ok(RendezvousOutcome::Connected(_)) => panic!("must not connect"),
        }
        assert_eq!(sent_v2.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn build_initial_candidates_skips_unverified_host_v6_when_v6_stun_failed() {
        use crate::nat_probe::{NatProfile, PortPoolHint};
        use std::collections::HashMap;
        use std::net::{Ipv4Addr, Ipv6Addr};

        let lan4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 50000);
        let srflx4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)), 50000);
        let local6 = SocketAddr::new(
            IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 1, 0, 0, 0, 0, 2)),
            50001,
        );

        let make_probe = |v6_reachable: bool, v6_srflx: Option<SocketAddr>, with_v4: bool| ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::Cone,
                v4_delta: 0,
                v4_port_hint: PortPoolHint::Full,
                v6_reachable,
                upnp_mapped: false,
                v4_anchor: with_v4.then_some(srflx4),
                v4_egress: Vec::new(),
                v4_secondary_pools: Vec::new(),
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: with_v4.then_some(lan4),
            v4_srflx: if with_v4 { vec![srflx4] } else { Vec::new() },
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: Some(local6),
            v6_srflx,
            lan_v4: if with_v4 { vec![lan4] } else { Vec::new() },
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: if with_v4 { 2 } else { 0 },
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };

        // STUN-v6 failed (v6_reachable=false, v6_srflx=None) with IPv4 present -> must NOT advertise HostV6.
        let cands_v6_failed = build_initial_candidates(&make_probe(false, None, true));
        assert!(
            !cands_v6_failed
                .iter()
                .any(|c| matches!(c.kind, CandidateKind::HostV6 | CandidateKind::SrflxV6)),
            "must not advertise unverified HostV6 when STUN-v6 failed: {cands_v6_failed:?}"
        );

        // STUN-v6 succeeded -> advertise both SrflxV6 and distinct HostV6.
        let srflx6 = SocketAddr::new(local6.ip(), 50002);
        let cands_v6_ok = build_initial_candidates(&make_probe(true, Some(srflx6), true));
        assert!(cands_v6_ok.iter().any(|c| c.kind == CandidateKind::SrflxV6));
        assert!(cands_v6_ok.iter().any(|c| c.kind == CandidateKind::HostV6));

        // IPv6-only machine (zero IPv4 candidates) -> last-resort HostV6 fallback preserved.
        let cands_v6_only = build_initial_candidates(&make_probe(false, None, false));
        assert_eq!(cands_v6_only.len(), 1);
        assert_eq!(cands_v6_only[0].kind, CandidateKind::HostV6);
    }

    #[test]
    fn build_initial_candidates_broadcasts_secondary_pool_srflx_for_non_multiwan_sym_nat() {
        use crate::nat_probe::{NatProfile, PortPoolHint, SecondaryPoolAnchor};
        use std::collections::HashMap;
        use std::net::Ipv4Addr;

        let lan4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 50000);
        let pub_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10));
        let primary = SocketAddr::new(pub_ip, 36884);
        let secondary = SocketAddr::new(pub_ip, 22511);

        let probe = ProbeResult {
            profile: NatProfile {
                v4_kind: NatKind::SymEasyInc,
                v4_delta: 4,
                v4_port_hint: PortPoolHint::High32k,
                v6_reachable: false,
                upnp_mapped: false,
                v4_anchor: Some(primary),
                v4_egress: Vec::new(),
                v4_secondary_pools: vec![SecondaryPoolAnchor {
                    anchor: secondary,
                    delta: -1,
                }],
            },
            v4_sock: None,
            v4_iface: None,
            v4_local: Some(lan4),
            v4_srflx: vec![primary, secondary],
            v4_upnp: None,
            pending_upnp: None,
            v6_sock: None,
            v6_iface: None,
            v6_local: None,
            v6_srflx: None,
            lan_v4: vec![lan4],
            extra_v4_socks: Vec::new(),
            primary_stun_v4: None,
            secondary_stun_v4: None,
            v4_observed_ordered: Vec::new(),
            v4_samples: 4,
            v4_s2_mapped: None,
            v4_egress_stun_ips: HashMap::new(),
        };

        let cands = build_initial_candidates(&probe);
        let srflx_addrs: Vec<SocketAddr> = cands
            .iter()
            .filter(|c| c.kind == CandidateKind::SrflxV4)
            .map(|c| c.addr)
            .collect();
        assert!(srflx_addrs.contains(&primary), "missing primary srflx: {srflx_addrs:?}");
        assert!(
            srflx_addrs.contains(&secondary),
            "missing secondary pool srflx: {srflx_addrs:?}"
        );
    }

    #[test]
    fn same_ip_zero_rx_guard_backs_off_and_resets_on_success() {
        let guard = SameIpZeroRxGuard::default();
        let ip = std::net::Ipv4Addr::new(198, 51, 100, 42);
        let t0 = Instant::now();
        assert_eq!(guard.remaining_cooldown(ip, t0), Duration::ZERO);

        guard.record_failure(ip, t0);
        assert_eq!(guard.remaining_cooldown(ip, t0), Duration::from_secs(2));

        guard.record_failure(ip, t0 + Duration::from_secs(1));
        assert_eq!(
            guard.remaining_cooldown(ip, t0 + Duration::from_secs(1)),
            Duration::from_secs(4)
        );

        guard.record_failure(ip, t0 + Duration::from_secs(2));
        guard.record_failure(ip, t0 + Duration::from_secs(3));
        guard.record_failure(ip, t0 + Duration::from_secs(4));
        assert_eq!(
            guard.remaining_cooldown(ip, t0 + Duration::from_secs(4)),
            Duration::from_secs(30)
        );

        guard.record_success(ip);
        assert_eq!(
            guard.remaining_cooldown(ip, t0 + Duration::from_secs(5)),
            Duration::ZERO
        );
    }

    #[tokio::test]
    async fn rendezvous_hello_uses_measured_signal_rtt_instead_of_40ms() {
        use crate::signal_v3::test_support::{InMemorySignalEndpoint, InMemorySignalHub};
        use crate::sim_nat::{
            next_sim_wan_ip, sim_stun_endpoints, EndpointSpec, NatBehavior, SimConfig, SimInternet,
            SIM_STUN_V6,
        };
        use std::net::Ipv4Addr;

        let inet = SimInternet::new(SimConfig {
            latency_ms: 2,
            jitter_ms: 0,
            loss_rate: 0.0,
            seed: 4242,
            ..SimConfig::default()
        });
        let hub = InMemorySignalHub::new(135);
        let id = "11223344556677889900aabbccddeeff";
        let key = [9u8; 32];
        let fp = "b".repeat(64);
        let stopping = Arc::new(AtomicBool::new(false));
        let opts = PunchOptions {
            stun_override: Some(sim_stun_endpoints()),
            stun_v6_override: Some(SIM_STUN_V6),
            disable_sym_birthday: false,
            total_timeout: Duration::from_secs(5),
        };
        let src_ep = inet.add_endpoint(EndpointSpec {
            lan_v4: Some(Ipv4Addr::new(192, 168, 41, 10)),
            wan_v4: Some(next_sim_wan_ip()),
            nat_v4: Some(NatBehavior::PortRestrictedCone),
            v6: None,
            v6_firewall: false,
            upnp_enabled: false,
        });
        let host_ep = inet.add_endpoint(EndpointSpec {
            lan_v4: Some(Ipv4Addr::new(192, 168, 42, 10)),
            wan_v4: Some(next_sim_wan_ip()),
            nat_v4: Some(NatBehavior::PortRestrictedCone),
            v6: None,
            v6_firewall: false,
            upnp_enabled: false,
        });
        let src_sig = Arc::new(InMemorySignalEndpoint {
            hub: hub.clone(),
            role: Role::Source,
            extra_stun: Vec::new(),
        });
        let host_sig = Arc::new(InMemorySignalEndpoint {
            hub: hub.clone(),
            role: Role::Host,
            extra_stun: Vec::new(),
        });
        let (s_res, h_res) = tokio::join!(
            rendezvous_v3_with_deps(
                src_ep,
                src_sig,
                None,
                id,
                "src-tkt",
                &key,
                Role::Source,
                None,
                opts.clone(),
                stopping.clone(),
            ),
            rendezvous_v3_with_deps(
                host_ep,
                host_sig,
                None,
                id,
                "host-tkt",
                &key,
                Role::Host,
                Some(&fp),
                opts,
                stopping,
            ),
        );
        assert!(matches!(s_res, Ok(RendezvousOutcome::Connected(_))));
        assert!(matches!(h_res, Ok(RendezvousOutcome::Connected(_))));

        for role in [Role::Source, Role::Host] {
            let envs = hub.recorded_envelopes(id, role).await;
            let hello_env = envs
                .iter()
                .find(|e| e.kind == "hello")
                .expect("hello envelope recorded");
            let hello: HelloPayload = serde_json::from_str(&hello_env.body).unwrap();
            assert_eq!(
                hello.signal_rtt_ms, 135,
                "role={role:?} must report measured signaling RTT instead of hardcoded 40ms"
            );
        }
    }
}

