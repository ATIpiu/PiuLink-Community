use serde::Serialize;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

const STUN_MAGIC_COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
const PROBE_TARGETS: &[(&str, u16)] = &[
    (super::OFFICIAL_RENDEZVOUS_HOST, 3478),
    ("stun.miwifi.com", 3478),
    ("atipiu.org", 3478),
    ("stun.cloudflare.com", 3478),
];

const PACKET_READ_TIMEOUT: Duration = Duration::from_millis(600);
const GLOBAL_PROBE_BUDGET: Duration = Duration::from_secs(6);
const QUICK_PING_GLOBAL_BUDGET: Duration = Duration::from_secs(2);
const CANDIDATE_UNREACHABLE_THRESHOLD: usize = 2;
const BASELINE_PACKETS: usize = 8;
const BURST_PACKETS: usize = 16;

fn is_fake_ip(addr: SocketAddr) -> bool {
    match addr {
        SocketAddr::V4(v4) => {
            let octets = v4.ip().octets();
            // RFC 2544 benchmark range (198.18.0.0/15), commonly used by TUN/Clash fake-IP DNS.
            octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)
        }
        SocketAddr::V6(_) => false,
    }
}

fn build_stun_binding_request(tx_id: [u8; 12]) -> [u8; 20] {
    let mut pkt = [0u8; 20];
    // Binding Request (0x0001), message length 0x0000
    pkt[0] = 0x00;
    pkt[1] = 0x01;
    pkt[4..8].copy_from_slice(&STUN_MAGIC_COOKIE);
    pkt[8..20].copy_from_slice(&tx_id);
    pkt
}

fn is_matching_stun_response(buf: &[u8], expected_tx: &[u8; 12]) -> bool {
    buf.len() >= 20
        && buf[0] == 0x01
        && buf[1] == 0x01
        && buf[4..8] == STUN_MAGIC_COOKIE
        && buf[8..20] == *expected_tx
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WaveStats {
    sent: usize,
    received: usize,
    avg_rtt_ms: u32,
    max_rtt_ms: u32,
    min_rtt_ms: u32,
}

impl WaveStats {
    fn loss_pct(&self) -> u32 {
        if self.sent == 0 {
            return 0;
        }
        (((self.sent.saturating_sub(self.received)) * 100) / self.sent) as u32
    }

    fn jitter_ms(&self) -> u32 {
        self.max_rtt_ms.saturating_sub(self.min_rtt_ms)
    }
}

fn run_wave(
    socket: &UdpSocket,
    target: SocketAddr,
    count: usize,
    pacing: Duration,
    seed: u32,
    global_deadline: Instant,
    abort_if_zero_replies_after: Option<usize>,
) -> WaveStats {
    let mut rtts_ms: Vec<u32> = Vec::with_capacity(count);
    let mut buf = [0u8; 256];
    let mut sent = 0usize;

    for i in 0..count {
        let Some(remaining_budget) = global_deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining_budget.is_zero() {
            break;
        }
        let read_timeout = PACKET_READ_TIMEOUT.min(remaining_budget);
        let _ = socket.set_read_timeout(Some(read_timeout));

        let mut tx = [0u8; 12];
        tx[0..4].copy_from_slice(&seed.to_be_bytes());
        tx[4..8].copy_from_slice(&(i as u32).to_be_bytes());
        tx[8..12].copy_from_slice(&0x5049_5531u32.to_be_bytes());
        let req = build_stun_binding_request(tx);
        let sent_at = Instant::now();
        sent += 1;
        if socket.send_to(&req, target).is_ok() {
            let deadline = (sent_at + read_timeout).min(global_deadline);
            while Instant::now() < deadline {
                match socket.recv_from(&mut buf) {
                    Ok((n, _)) if is_matching_stun_response(&buf[..n], &tx) => {
                        let ms = sent_at.elapsed().as_millis().min(u32::MAX as u128) as u32;
                        rtts_ms.push(ms);
                        break;
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        }
        if let Some(threshold) = abort_if_zero_replies_after {
            if rtts_ms.is_empty() && sent >= threshold {
                break;
            }
        }
        if i + 1 < count {
            let now = Instant::now();
            if now >= global_deadline {
                break;
            }
            let elapsed = sent_at.elapsed();
            if let Some(rem) = pacing.checked_sub(elapsed) {
                let sleep_for = rem.min(global_deadline.saturating_duration_since(now));
                if !sleep_for.is_zero() {
                    std::thread::sleep(sleep_for);
                }
            }
        }
    }

    if rtts_ms.is_empty() {
        return WaveStats {
            sent,
            received: 0,
            avg_rtt_ms: 0,
            max_rtt_ms: 0,
            min_rtt_ms: 0,
        };
    }
    let sum: u64 = rtts_ms.iter().map(|&v| u64::from(v)).sum();
    let min_rtt_ms = *rtts_ms.iter().min().unwrap_or(&0);
    let max_rtt_ms = *rtts_ms.iter().max().unwrap_or(&0);
    WaveStats {
        sent,
        received: rtts_ms.len(),
        avg_rtt_ms: (sum / rtts_ms.len() as u64) as u32,
        max_rtt_ms,
        min_rtt_ms,
    }
}

fn format_qos_verdict(baseline: WaveStats, burst: WaveStats) -> String {
    let total_sent = baseline.sent + burst.sent;
    let total_recv = baseline.received + burst.received;
    if total_recv == 0 {
        return "UDP 探测不可达（请检查本机防火墙或路由器是否拦截 UDP 出入站）".to_string();
    }
    let total_loss = (((total_sent.saturating_sub(total_recv)) * 100) / total_sent.max(1)) as u32;
    let burst_loss = burst.loss_pct();
    let base_loss = baseline.loss_pct();
    let avg_rtt = if burst.received > 0 {
        burst.avg_rtt_ms
    } else {
        baseline.avg_rtt_ms
    };
    let jitter = burst.jitter_ms().max(baseline.jitter_ms());
    let burst_rtt_spike =
        baseline.received > 0 && burst.received > 0 && burst.avg_rtt_ms > baseline.avg_rtt_ms + 35;

    if burst_loss >= 15 || total_loss >= 10 || burst_rtt_spike || jitter >= 45 {
        format!(
            "疑似存在运营商 UDP 限速或高抖动（总丢包 {total_loss}% / 突发丢包 {burst_loss}% / 基线丢包 {base_loss}%，平均 RTT {avg_rtt} ms，抖动 {jitter} ms；建议串流码率适当调低并开启 H.265/HEVC）"
        )
    } else if total_loss > 0 {
        format!(
            "轻度 UDP 丢包（总丢包 {total_loss}%，平均 RTT {avg_rtt} ms，抖动 {jitter} ms；一般不影响 60fps，若卡顿可适当降低码率）"
        )
    } else {
        format!(
            "正常（未检出明显 UDP 限速，丢包 0%，平均 RTT {avg_rtt} ms，抖动 {jitter} ms）"
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaveReport {
    pub sent: usize,
    pub received: usize,
    pub loss_pct: u32,
    pub avg_rtt_ms: u32,
    pub min_rtt_ms: u32,
    pub max_rtt_ms: u32,
    pub jitter_ms: u32,
}

impl From<WaveStats> for WaveReport {
    fn from(w: WaveStats) -> Self {
        Self {
            sent: w.sent,
            received: w.received,
            loss_pct: w.loss_pct(),
            avg_rtt_ms: w.avg_rtt_ms,
            min_rtt_ms: w.min_rtt_ms,
            max_rtt_ms: w.max_rtt_ms,
            jitter_ms: w.jitter_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UdpQosReport {
    pub udp_socket_bind_ok: bool,
    pub local_udp_port: Option<u16>,
    pub reachable: bool,
    pub target: Option<String>,
    pub total_sent: usize,
    pub total_received: usize,
    pub total_loss_pct: u32,
    pub avg_rtt_ms: Option<u32>,
    pub jitter_ms: Option<u32>,
    pub policed_suspected: bool,
    pub baseline: Option<WaveReport>,
    pub burst: Option<WaveReport>,
    pub verdict: String,
}

fn parse_custom_qos_target(raw: &str) -> Result<(String, u16), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.len() > 253
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("Invalid STUN target. Supply host or host:port.".to_string());
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((host, tail)) = rest.split_once(']') {
            if host.is_empty() {
                return Err("Invalid IPv6 STUN target.".to_string());
            }
            let port = if tail.is_empty() {
                3478
            } else if let Some(p_str) = tail.strip_prefix(':') {
                p_str
                    .parse::<u16>()
                    .ok()
                    .filter(|&p| p > 0)
                    .ok_or_else(|| "Invalid STUN port (must be 1..=65535).".to_string())?
            } else {
                return Err("Invalid IPv6 STUN target.".to_string());
            };
            return Ok((host.to_string(), port));
        }
        return Err("Unclosed '[' in IPv6 STUN target.".to_string());
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if !host.contains(':') {
            if host.is_empty() {
                return Err("Invalid STUN host.".to_string());
            }
            let port = port_str
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| "Invalid STUN port (must be 1..=65535).".to_string())?;
            return Ok((host.to_string(), port));
        }
    }
    Ok((trimmed.to_string(), 3478))
}

fn is_policed_or_high_jitter(baseline: WaveStats, burst: WaveStats) -> (u32, u32, u32, bool) {
    let total_sent = baseline.sent + burst.sent;
    let total_recv = baseline.received + burst.received;
    let total_loss = (((total_sent.saturating_sub(total_recv)) * 100) / total_sent.max(1)) as u32;
    let burst_loss = burst.loss_pct();
    let avg_rtt = if burst.received > 0 {
        burst.avg_rtt_ms
    } else {
        baseline.avg_rtt_ms
    };
    let jitter = burst.jitter_ms().max(baseline.jitter_ms());
    let burst_rtt_spike =
        baseline.received > 0 && burst.received > 0 && burst.avg_rtt_ms > baseline.avg_rtt_ms + 35;
    let policed = burst_loss >= 15 || total_loss >= 10 || burst_rtt_spike || jitter >= 45;
    (total_loss, avg_rtt, jitter, policed)
}

fn bind_addr_for_target(addr: SocketAddr) -> &'static str {
    if addr.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    }
}

fn quick_ping_tx_id(target_index: usize) -> [u8; 12] {
    let mut tx = [0x50, 0x49, 0x55, 0x4C, 0x49, 0x4E, 0x4B, 0x5F, 0, 0, 0, 0];
    tx[8..12].copy_from_slice(&(target_index as u32).to_be_bytes());
    tx
}

/// Sends a single real STUN UDP Binding Request across default probe targets (~400ms max per host)
/// so `piulink tunnel` can verify actual UDP traversal rather than TCP-only reachability.
pub(crate) fn quick_stun_udp_ping() -> Option<(String, u64)> {
    let mut buf = [0u8; 256];
    let global_deadline = Instant::now() + QUICK_PING_GLOBAL_BUDGET;

    for (idx, &(host, port)) in PROBE_TARGETS.iter().enumerate() {
        let Some(remaining_budget) = global_deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining_budget.is_zero() {
            break;
        }
        let Ok(addrs) = (host, port).to_socket_addrs() else {
            continue;
        };
        let all_addrs: Vec<SocketAddr> = addrs.collect();
        let Some(addr) = all_addrs
            .iter()
            .copied()
            .find(|a| a.is_ipv4() && !is_fake_ip(*a))
            .or_else(|| all_addrs.iter().copied().find(SocketAddr::is_ipv6))
        else {
            continue;
        };
        // Bind a dedicated socket and unique transaction ID per target so Windows WSAECONNRESET
        // or late replies from an earlier target cannot poison subsequent targets.
        let Ok(socket) = UdpSocket::bind(bind_addr_for_target(addr)) else {
            continue;
        };
        let timeout = Duration::from_millis(400).min(remaining_budget);
        let _ = socket.set_read_timeout(Some(timeout));
        let tx = quick_ping_tx_id(idx);
        let req = build_stun_binding_request(tx);
        let sent_at = Instant::now();
        if socket.send_to(&req, addr).is_ok() {
            let deadline = (sent_at + timeout).min(global_deadline);
            while Instant::now() < deadline {
                match socket.recv_from(&mut buf) {
                    Ok((n, _)) if is_matching_stun_response(&buf[..n], &tx) => {
                        let ms = sent_at.elapsed().as_millis() as u64;
                        return Some((format!("{host}:{port}"), ms));
                    }
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        }
    }
    None
}

/// Structured UDP STUN QoS probe (8 baseline + 16 burst Binding Requests, ~480 bytes total).
pub(crate) fn run_udp_qos_probe_report(custom_target: Option<&str>) -> Result<UdpQosReport, String> {
    let candidates: Vec<(String, u16)> = match custom_target {
        Some(raw) => vec![parse_custom_qos_target(raw)?],
        None => PROBE_TARGETS
            .iter()
            .map(|&(h, p)| (h.to_string(), p))
            .collect(),
    };
    Ok(run_udp_qos_probe_with_budget(
        &candidates,
        custom_target,
        GLOBAL_PROBE_BUDGET,
    ))
}

fn run_udp_qos_probe_with_budget(
    candidates: &[(String, u16)],
    custom_target: Option<&str>,
    global_budget: Duration,
) -> UdpQosReport {
    let global_deadline = Instant::now() + global_budget;

    let fallback_local_udp_port = match UdpSocket::bind("0.0.0.0:0")
        .or_else(|_| UdpSocket::bind("[::]:0"))
    {
        Ok(s) => s.local_addr().ok().map(|a| a.port()),
        Err(err) => {
            return UdpQosReport {
                udp_socket_bind_ok: false,
                local_udp_port: None,
                reachable: false,
                target: None,
                total_sent: 0,
                total_received: 0,
                total_loss_pct: 100,
                avg_rtt_ms: None,
                jitter_ms: None,
                policed_suspected: false,
                baseline: None,
                burst: None,
                verdict: format!("无法绑定本地 UDP 端口进行探测：{err}"),
            };
        }
    };

    let mut chosen_addr: Option<(String, SocketAddr)> = None;
    let mut chosen_socket: Option<UdpSocket> = None;
    let mut first_probe: Option<WaveStats> = None;
    let mut failed_sent_packets = 0usize;
    let early_abort = if candidates.len() > 1 {
        Some(CANDIDATE_UNREACHABLE_THRESHOLD)
    } else {
        None
    };

    for (host, port) in candidates {
        if Instant::now() >= global_deadline {
            break;
        }
        let Ok(addrs) = (host.as_str(), *port).to_socket_addrs() else {
            continue;
        };
        let all_addrs: Vec<SocketAddr> = addrs.collect();
        let Some(addr) = all_addrs
            .iter()
            .copied()
            .find(|a| a.is_ipv4() && !is_fake_ip(*a))
            .or_else(|| all_addrs.iter().copied().find(SocketAddr::is_ipv4))
            .or_else(|| all_addrs.first().copied())
        else {
            continue;
        };
        // Skip TUN fake-IP destinations (198.18.0.0/15) for default probes so we don't stall
        // before trying direct IP / domestic STUN servers.
        if custom_target.is_none() && is_fake_ip(addr) {
            continue;
        }
        // Use a dedicated socket per candidate (matching address family) so Windows WSAECONNRESET
        // or late replies from a previous target cannot poison the next STUN server probe.
        let Ok(candidate_sock) = UdpSocket::bind(bind_addr_for_target(addr)) else {
            continue;
        };
        let probe = run_wave(
            &candidate_sock,
            addr,
            BASELINE_PACKETS,
            Duration::from_millis(40),
            1,
            global_deadline,
            early_abort,
        );
        if probe.received > 0 {
            chosen_addr = Some((format!("{host}:{port}"), addr));
            chosen_socket = Some(candidate_sock);
            first_probe = Some(probe);
            break;
        }
        failed_sent_packets += probe.sent;
    }

    let (Some((target_label, target)), Some(probe_socket), Some(baseline)) =
        (chosen_addr, chosen_socket, first_probe)
    else {
        return UdpQosReport {
            udp_socket_bind_ok: true,
            local_udp_port: fallback_local_udp_port,
            reachable: false,
            target: custom_target.map(str::to_string),
            total_sent: failed_sent_packets,
            total_received: 0,
            total_loss_pct: 100,
            avg_rtt_ms: None,
            jitter_ms: None,
            policed_suspected: false,
            baseline: None,
            burst: None,
            verdict: "UDP 探测不可达（所有探测节点均无响应；如开启了 VPN/TUN 代理请确认 UDP 已放行，或检查防火墙/路由器限制）".to_string(),
        };
    };

    let winning_local_udp_port = probe_socket.local_addr().ok().map(|a| a.port());
    let burst = run_wave(
        &probe_socket,
        target,
        BURST_PACKETS,
        Duration::from_millis(15),
        2,
        global_deadline,
        None,
    );
    let total_sent = baseline.sent + burst.sent;
    let total_received = baseline.received + burst.received;
    let (total_loss_pct, avg_rtt, jitter, policed_suspected) =
        is_policed_or_high_jitter(baseline, burst);
    let verdict = format_qos_verdict(baseline, burst);

    UdpQosReport {
        udp_socket_bind_ok: true,
        local_udp_port: winning_local_udp_port,
        reachable: true,
        target: Some(target_label),
        total_sent,
        total_received,
        total_loss_pct,
        avg_rtt_ms: Some(avg_rtt),
        jitter_ms: Some(jitter),
        policed_suspected,
        baseline: Some(WaveReport::from(baseline)),
        burst: Some(WaveReport::from(burst)),
        verdict,
    }
}

/// Runs a lightweight, on-demand UDP QoS probe (~480 bytes total across 24 STUN
/// Binding Requests in ~1.1s). Only called when the user explicitly clicks
/// "QoS 探测" in 设备自查; adds zero background network or hardware load.
pub(crate) fn run_udp_qos_probe() -> String {
    match run_udp_qos_probe_report(None) {
        Ok(report) => report.verdict,
        Err(err) => err,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stun_binding_request_round_trips_magic_cookie_and_tx_id() {
        let tx = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let req = build_stun_binding_request(tx);
        assert_eq!(req.len(), 20);
        assert_eq!(&req[0..2], &[0x00, 0x01]);
        assert_eq!(&req[4..8], &STUN_MAGIC_COOKIE);
        assert_eq!(&req[8..20], &tx);

        let mut resp = req;
        resp[0] = 0x01;
        resp[1] = 0x01;
        assert!(is_matching_stun_response(&resp, &tx));
        resp[19] ^= 0xFF;
        assert!(!is_matching_stun_response(&resp, &tx));
    }

    #[test]
    fn format_qos_verdict_classifies_clean_and_policed_paths() {
        let clean_base = WaveStats {
            sent: 8,
            received: 8,
            avg_rtt_ms: 24,
            min_rtt_ms: 22,
            max_rtt_ms: 27,
        };
        let clean_burst = WaveStats {
            sent: 16,
            received: 16,
            avg_rtt_ms: 25,
            min_rtt_ms: 22,
            max_rtt_ms: 29,
        };
        assert!(format_qos_verdict(clean_base, clean_burst).starts_with("正常"));

        let policed_burst = WaveStats {
            sent: 16,
            received: 10,
            avg_rtt_ms: 42,
            min_rtt_ms: 35,
            max_rtt_ms: 55,
        };
        assert!(format_qos_verdict(clean_base, policed_burst).contains("疑似存在运营商 UDP 限速"));
    }

    #[test]
    fn bind_addr_and_quick_ping_tx_match_family_and_are_unique() {
        let v4: SocketAddr = "127.0.0.1:3478".parse().unwrap();
        let v6: SocketAddr = "[::1]:3478".parse().unwrap();
        assert_eq!(bind_addr_for_target(v4), "0.0.0.0:0");
        assert_eq!(bind_addr_for_target(v6), "[::]:0");
        assert_ne!(quick_ping_tx_id(0), quick_ping_tx_id(1));
    }

    #[test]
    fn run_udp_qos_probe_report_reports_winning_socket_port_for_ipv4_and_ipv6() {
        fn run_mock_stun_test(bind: &str, target_fmt: impl FnOnce(u16) -> String) {
            let Ok(server) = UdpSocket::bind(bind) else {
                return;
            };
            server
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let server_port = server.local_addr().unwrap().port();
            let (tx, rx) = std::sync::mpsc::channel::<u16>();

            let handle = std::thread::spawn(move || {
                let mut buf = [0u8; 256];
                let mut seen_port = None;
                for _ in 0..(BASELINE_PACKETS + BURST_PACKETS) {
                    let Ok((n, peer)) = server.recv_from(&mut buf) else {
                        break;
                    };
                    if n >= 20 && buf[0] == 0x00 && buf[1] == 0x01 && buf[4..8] == STUN_MAGIC_COOKIE {
                        seen_port = Some(peer.port());
                        let mut resp = [0u8; 20];
                        resp[0] = 0x01;
                        resp[1] = 0x01;
                        resp[4..8].copy_from_slice(&STUN_MAGIC_COOKIE);
                        resp[8..20].copy_from_slice(&buf[8..20]);
                        let _ = server.send_to(&resp, peer);
                    }
                }
                if let Some(p) = seen_port {
                    let _ = tx.send(p);
                }
            });

            let target = target_fmt(server_port);
            let report = run_udp_qos_probe_report(Some(&target)).unwrap();
            handle.join().unwrap();

            let seen_port = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(report.reachable);
            assert_eq!(report.local_udp_port, Some(seen_port));
            assert_eq!(report.total_received, BASELINE_PACKETS + BURST_PACKETS);
        }

        run_mock_stun_test("127.0.0.1:0", |p| format!("127.0.0.1:{p}"));
        run_mock_stun_test("[::1]:0", |p| format!("[::1]:{p}"));
    }

    #[test]
    fn probe_targets_avoid_hardcoded_ips_and_enforce_global_timeout_budget() {
        for &(host, _) in PROBE_TARGETS {
            assert!(
                host.parse::<std::net::IpAddr>().is_err(),
                "PROBE_TARGETS must not contain hardcoded IP literal: {host}"
            );
        }

        // Bind 3 silent local UDP sockets that never reply; without a global budget
        // 3 * 8 * 600ms = 14.4s would stall. With an 800ms budget it must finish quickly.
        let blackholes: Vec<UdpSocket> = (0..3)
            .map(|_| UdpSocket::bind("127.0.0.1:0").unwrap())
            .collect();
        let candidates: Vec<(String, u16)> = blackholes
            .iter()
            .map(|s| ("127.0.0.1".to_string(), s.local_addr().unwrap().port()))
            .collect();

        let started = Instant::now();
        let report = run_udp_qos_probe_with_budget(&candidates, None, Duration::from_millis(800));
        let elapsed = started.elapsed();

        assert!(!report.reachable);
        assert!(report.total_sent > 0 && report.total_sent < BASELINE_PACKETS * candidates.len());
        assert!(
            elapsed < Duration::from_millis(2000),
            "probe exceeded global timeout budget: {elapsed:?}"
        );
    }
}
