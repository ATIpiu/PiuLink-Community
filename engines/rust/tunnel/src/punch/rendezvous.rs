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
            total_timeout: Duration::from_secs(12),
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
    let stun_host = ureq::http::Uri::try_from(base)
        .ok()
        .and_then(|uri| uri.host().map(str::to_owned));
    let factory: Arc<dyn UdpSocketFactory> = Arc::new(OsSocketFactory::new(
        bound.map(|(iface, b)| (iface.to_owned(), b.clone())),
    ));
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

    let mut probe: ProbeResult = probe_nat_profile(
        factory.clone(),
        stun_host,
        opts.stun_override.clone(),
        opts.stun_v6_override,
        &[],
    )
    .await;

    let mut local_cands = build_initial_candidates(&probe);
    if local_cands.is_empty() {
        return Err("no direct UDP candidates on physical interfaces".into());
    }
    let pending_upnp = probe.pending_upnp.take();
    let mut active_upnp_lease = probe.v4_upnp.take();

    let sig = SignalV3Client::new(
        signal_transport,
        id.to_owned(),
        ticket.to_owned(),
        *key,
        role,
        stopping.clone(),
    );

    let (sig_tx, mut sig_rx) = mpsc::unbounded_channel::<PeerSignalEvent>();
    let poll_handle = sig.spawn_poll_loop(sig_tx);

    let hello = HelloPayload {
        fingerprint: host_fingerprint.unwrap_or("").to_owned(),
        nat: probe.profile.clone(),
        signal_rtt_ms: 40,
        candidates: local_cands.clone(),
    };
    let ack = match sig.send_hello(&hello).await {
        Ok(ack) => ack,
        Err(crate::signal_v3::SignalError::V3Unsupported) => {
            poll_handle.abort();
            let _ = poll_handle.await;
            return Ok(RendezvousOutcome::FallbackToV2);
        }
        Err(crate::signal_v3::SignalError::Cancelled) => {
            poll_handle.abort();
            let _ = poll_handle.await;
            return Err("cancelled".into());
        }
        Err(crate::signal_v3::SignalError::Fatal(msg)) => {
            poll_handle.abort();
            let _ = poll_handle.await;
            return Err(msg);
        }
    };

    if ack.peer_mode == crate::signal_v3::PeerMode::V2 {
        poll_handle.abort();
        let _ = poll_handle.await;
        return Ok(RendezvousOutcome::FallbackToV2);
    }

    // The server's alternate list arrives after the initial hello. Probe before handing
    // this socket to the packet reader so they cannot consume each other's replies.
    if probe.v4_srflx.is_empty() && !ack.extra_stun.is_empty() {
        if let Some(sock) = probe.v4_sock.as_deref() {
            let primary = probe.primary_stun_v4.map(|addr| addr.ip())
                .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
            let extra = async {
                let server = crate::stun::resolve_extra_stun_v4(&ack.extra_stun, primary).await?;
                crate::stun::probe_binding(sock, server, &[150, 250]).await
            };
            if let Ok(Some(addr)) = tokio::time::timeout(Duration::from_millis(800), extra).await {
                let candidate = SignalCandidate {
                    id: local_cands.iter().map(|candidate| candidate.id).max().unwrap_or(0) + 1,
                    kind: CandidateKind::SrflxV4,
                    addr,
                    pri: 120,
                };
                local_cands.push(candidate.clone());
                probe.v4_srflx.push(addr);
                let signal = sig.clone();
                tokio::spawn(async move {
                    let _ = signal.send_candidates(&CandidatesPayload { candidates: vec![candidate] }).await;
                });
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

    let is_simulated = factory.is_simulated();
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
        ack.rtt_ms,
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

    poll_handle.abort();
    let _ = poll_handle.await;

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
            }
            sock.tune_media_buffers();
            let conn = Arc::new(PunchedConn {
                sock,
                local,
                peer,
                crypto,
                created_at: Instant::now(),
                tx_lock: AsyncMutex::new(()),
            });
            let resolved_fp = match role {
                Role::Source => fingerprint,
                Role::Host => host_fingerprint.unwrap_or("").to_owned(),
            };
            // Report connected outcome asynchronously with a generous timeout so data-plane startup
            // is never delayed while still avoiding spurious v3_expired_no_report audit entries.
            let report = build_report("connected", telemetry.win_path.clone(), None, None);
            let sig_c = sig.clone();
            tokio::spawn(async move {
                let _ = tokio::time::timeout(
                    Duration::from_millis(2500),
                    sig_c.send_punch_report(&report),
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
                let sig_c = sig.clone();
                tokio::spawn(async move {
                    let _ = tokio::time::timeout(
                        Duration::from_millis(1500),
                        sig_c.send_punch_report(&report),
                    )
                    .await;
                });
            } else {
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

#[derive(Clone, Debug, Default)]
pub(super) struct PunchTelemetry {
    pub(super) stage: u8,
    pub(super) win_path: Option<String>,
    pub(super) remote_nat: Option<NatKind>,
    pub(super) remote_delta: Option<i16>,
    pub(super) remote_v6: Option<bool>,
    pub(super) remote_upnp: Option<bool>,
}

pub(super) enum WinResult {
    FallbackToV2,
    Won {
        sock_idx: usize,
        peer: SocketAddr,
        fingerprint: String,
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

    if let Some(ref upnp) = probe.v4_upnp {
        cands.push(SignalCandidate {
            id,
            kind: CandidateKind::UpnpV4,
            addr: upnp.external,
            pri: 220,
        });
        id += 1;
    }

    for (idx, &srflx) in probe.v4_srflx.iter().enumerate() {
        if probe.v4_upnp.as_ref().is_some_and(|u| u.external == srflx) {
            continue;
        }
        cands.push(SignalCandidate {
            id,
            kind: CandidateKind::SrflxV4,
            addr: srflx,
            pri: 120u32.saturating_sub(idx as u32),
        });
        id += 1;
        if probe.profile.v4_kind != NatKind::MultiWan {
            break;
        }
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
                }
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

const MAX_FAIL_DETAIL_CHARS: usize = 160;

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

        let long_cn = "打洞失败".repeat(60);
        let (_, truncated) = classify_and_sanitize_fail_detail(&long_cn);
        assert_eq!(truncated.chars().count(), MAX_FAIL_DETAIL_CHARS);
    }
}

