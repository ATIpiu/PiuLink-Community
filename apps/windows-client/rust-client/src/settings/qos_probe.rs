use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

const STUN_MAGIC_COOKIE: [u8; 4] = [0x21, 0x12, 0xA4, 0x42];
const PROBE_TARGETS: &[(&str, u16)] = &[
    (super::OFFICIAL_RENDEZVOUS_HOST, 3478),
    ("atipiu.org", 3478),
    ("stun.miwifi.com", 3478),
];

const BASELINE_PACKETS: usize = 8;
const BURST_PACKETS: usize = 16;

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
) -> WaveStats {
    let mut rtts_ms: Vec<u32> = Vec::with_capacity(count);
    let mut buf = [0u8; 256];
    let _ = socket.set_read_timeout(Some(Duration::from_millis(220)));

    for i in 0..count {
        let mut tx = [0u8; 12];
        tx[0..4].copy_from_slice(&seed.to_be_bytes());
        tx[4..8].copy_from_slice(&(i as u32).to_be_bytes());
        tx[8..12].copy_from_slice(&0x5049_5531u32.to_be_bytes());
        let req = build_stun_binding_request(tx);
        let sent_at = Instant::now();
        if socket.send_to(&req, target).is_ok() {
            let deadline = sent_at + Duration::from_millis(220);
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
        if i + 1 < count {
            let elapsed = sent_at.elapsed();
            if let Some(rem) = pacing.checked_sub(elapsed) {
                std::thread::sleep(rem);
            }
        }
    }

    if rtts_ms.is_empty() {
        return WaveStats {
            sent: count,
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
        sent: count,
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

/// Runs a lightweight, on-demand UDP QoS probe (~480 bytes total across 24 STUN
/// Binding Requests in ~1.1s). Only called when the user explicitly clicks
/// "QoS 探测" in 设备自查; adds zero background network or hardware load.
pub(crate) fn run_udp_qos_probe() -> String {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(err) => return format!("无法绑定本地 UDP 端口进行探测：{err}"),
    };

    let mut chosen_target: Option<SocketAddr> = None;
    let mut first_probe: Option<WaveStats> = None;

    for &(host, port) in PROBE_TARGETS {
        let Ok(addrs) = (host, port).to_socket_addrs() else {
            continue;
        };
        let Some(addr) = addrs.into_iter().find(SocketAddr::is_ipv4) else {
            continue;
        };
        let probe = run_wave(&socket, addr, BASELINE_PACKETS, Duration::from_millis(40), 1);
        if probe.received > 0 {
            chosen_target = Some(addr);
            first_probe = Some(probe);
            break;
        }
    }

    let (Some(target), Some(baseline)) = (chosen_target, first_probe) else {
        return "UDP 探测不可达（所有探测节点均无响应，请检查防火墙或路由器 UDP 限制）".to_string();
    };

    let burst = run_wave(&socket, target, BURST_PACKETS, Duration::from_millis(15), 2);
    format_qos_verdict(baseline, burst)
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
}
