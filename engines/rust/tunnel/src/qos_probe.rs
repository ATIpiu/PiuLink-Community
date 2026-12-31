//! Stepped large-packet UDP QoS probe (`2 -> 5 -> 10 -> 20 Mbps`).
//!
//! Standard STUN/ping probes only send tiny low-rate packets and miss ISP UDP QoS
//! token-bucket throttling. This module blasts configurable large UDP payloads
//! (default 1000 bytes, matching WAN video shards) across stepped bitrates to find
//! the exact loss/jitter knee (`qos_ceiling_mbps`) and recommend `udp` vs `tcp-relay`.

use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};
use tokio::net::UdpSocket;

pub const DEFAULT_PROBE_STEPS_MBPS: [f64; 4] = [2.0, 5.0, 10.0, 20.0];
pub const DEFAULT_PAYLOAD_BYTES: usize = 1000;
pub const DEFAULT_STEP_DURATION_MS: u64 = 2000;

const MAGIC_DATA: [u8; 4] = *b"PQD1";
const MAGIC_FIN: [u8; 4] = *b"PQF1";
const MAGIC_REP: [u8; 4] = *b"PQR1";
const HEADER_LEN: usize = 24;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QosProbeConfig {
    pub steps_mbps: Vec<f64>,
    pub payload_bytes: usize,
    pub step_duration_ms: u64,
}

impl Default for QosProbeConfig {
    fn default() -> Self {
        Self {
            steps_mbps: DEFAULT_PROBE_STEPS_MBPS.to_vec(),
            payload_bytes: DEFAULT_PAYLOAD_BYTES,
            step_duration_ms: DEFAULT_STEP_DURATION_MS,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QosStepResult {
    pub target_mbps: f64,
    pub sent_packets: u32,
    pub recv_packets: u32,
    pub loss_pct: f64,
    pub achieved_mbps: f64,
    pub rtt_ms: f64,
    pub passed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QosProbeReport {
    pub target: String,
    pub payload_bytes: usize,
    pub step_duration_ms: u64,
    pub steps: Vec<QosStepResult>,
    pub qos_detected: bool,
    pub qos_ceiling_mbps: f64,
    pub recommended_transport: String,
    pub summary: String,
}

fn encode_data_packet(session_id: u32, step_id: u16, seq: u32, send_us: u64, payload_len: usize) -> Vec<u8> {
    let total = payload_len.max(HEADER_LEN);
    let mut buf = vec![0xA5u8; total];
    buf[0..4].copy_from_slice(&MAGIC_DATA);
    buf[4..8].copy_from_slice(&session_id.to_be_bytes());
    buf[8..10].copy_from_slice(&step_id.to_be_bytes());
    buf[10..12].copy_from_slice(&0u16.to_be_bytes());
    buf[12..16].copy_from_slice(&seq.to_be_bytes());
    buf[16..24].copy_from_slice(&send_us.to_be_bytes());
    buf
}

fn encode_fin_packet(session_id: u32, step_id: u16, sent_packets: u32, send_us: u64) -> [u8; HEADER_LEN] {
    let mut buf = [0u8; HEADER_LEN];
    buf[0..4].copy_from_slice(&MAGIC_FIN);
    buf[4..8].copy_from_slice(&session_id.to_be_bytes());
    buf[8..10].copy_from_slice(&step_id.to_be_bytes());
    buf[10..12].copy_from_slice(&0u16.to_be_bytes());
    buf[12..16].copy_from_slice(&sent_packets.to_be_bytes());
    buf[16..24].copy_from_slice(&send_us.to_be_bytes());
    buf
}

fn encode_report_packet(
    session_id: u32,
    step_id: u16,
    recv_packets: u32,
    recv_bytes: u64,
    echo_send_us: u64,
) -> [u8; 32] {
    let mut buf = [0u8; 32];
    buf[0..4].copy_from_slice(&MAGIC_REP);
    buf[4..8].copy_from_slice(&session_id.to_be_bytes());
    buf[8..10].copy_from_slice(&step_id.to_be_bytes());
    buf[10..12].copy_from_slice(&0u16.to_be_bytes());
    buf[12..16].copy_from_slice(&recv_packets.to_be_bytes());
    buf[16..24].copy_from_slice(&recv_bytes.to_be_bytes());
    buf[24..32].copy_from_slice(&echo_send_us.to_be_bytes());
    buf
}

struct StepCounter {
    recv_packets: u32,
    recv_bytes: u64,
    last_seen: Instant,
}

/// Runs a stateless-enough UDP QoS probe receiver/responder on `bind_addr`.
pub async fn run_probe_server(bind_addr: SocketAddr) -> Result<(), String> {
    let sock = UdpSocket::bind(bind_addr)
        .await
        .map_err(|e| format!("bind qos-probe server on {bind_addr}: {e}"))?;
    serve_probe_socket(sock).await
}

pub async fn serve_probe_socket(sock: UdpSocket) -> Result<(), String> {
    let mut buf = vec![0u8; 65_535];
    let mut counters: HashMap<(SocketAddr, u32, u16), StepCounter> = HashMap::new();
    let mut last_prune = Instant::now();

    loop {
        let (n, peer) = sock
            .recv_from(&mut buf)
            .await
            .map_err(|e| format!("qos-probe recv_from: {e}"))?;
        if n < HEADER_LEN {
            continue;
        }
        let magic = &buf[0..4];
        let session_id = u32::from_be_bytes(buf[4..8].try_into().unwrap());
        let step_id = u16::from_be_bytes(buf[8..10].try_into().unwrap());
        let send_us = u64::from_be_bytes(buf[16..24].try_into().unwrap());

        if magic == MAGIC_DATA {
            let entry = counters
                .entry((peer, session_id, step_id))
                .or_insert_with(|| StepCounter {
                    recv_packets: 0,
                    recv_bytes: 0,
                    last_seen: Instant::now(),
                });
            entry.recv_packets = entry.recv_packets.saturating_add(1);
            entry.recv_bytes = entry.recv_bytes.saturating_add(n as u64);
            entry.last_seen = Instant::now();
        } else if magic == MAGIC_FIN {
            let (recv_packets, recv_bytes) = counters
                .get(&(peer, session_id, step_id))
                .map(|c| (c.recv_packets, c.recv_bytes))
                .unwrap_or((0, 0));
            let rep = encode_report_packet(session_id, step_id, recv_packets, recv_bytes, send_us);
            let _ = sock.send_to(&rep, peer).await;
        }

        if last_prune.elapsed() >= Duration::from_secs(15) {
            counters.retain(|_, v| v.last_seen.elapsed() < Duration::from_secs(30));
            last_prune = Instant::now();
        }
    }
}

/// Evaluates step results into a QoS ceiling and transport recommendation.
pub fn summarize_report(target: String, cfg: &QosProbeConfig, steps: Vec<QosStepResult>) -> QosProbeReport {
    let mut ceiling = 0.0_f64;
    let mut qos_detected = false;

    for step in &steps {
        if step.passed {
            ceiling = ceiling.max(step.achieved_mbps.min(step.target_mbps));
        } else {
            qos_detected = true;
            if ceiling == 0.0 {
                ceiling = step.achieved_mbps;
            }
            break;
        }
    }

    let recommended_transport = if qos_detected && ceiling < 6.0 {
        "tcp-relay".to_string()
    } else {
        "udp".to_string()
    };

    let summary = if qos_detected {
        format!(
            "UDP QoS / loss ceiling detected around {:.1} Mbps (recommended: {})",
            ceiling, recommended_transport
        )
    } else {
        format!(
            "UDP clean up to {:.1} Mbps with <2% loss (recommended: udp)",
            ceiling
        )
    };

    QosProbeReport {
        target,
        payload_bytes: cfg.payload_bytes,
        step_duration_ms: cfg.step_duration_ms,
        steps,
        qos_detected,
        qos_ceiling_mbps: (ceiling * 100.0).round() / 100.0,
        recommended_transport,
        summary,
    }
}

/// Executes a stepped large-packet UDP QoS probe against `target`.
pub async fn run_probe_client(
    target: SocketAddr,
    cfg: QosProbeConfig,
) -> Result<QosProbeReport, String> {
    let bind_addr: SocketAddr = match target {
        SocketAddr::V4(_) => "0.0.0.0:0".parse().unwrap(),
        SocketAddr::V6(_) => "[::]:0".parse().unwrap(),
    };
    let sock = UdpSocket::bind(bind_addr)
        .await
        .map_err(|e| format!("bind qos-probe client: {e}"))?;
    sock.connect(target)
        .await
        .map_err(|e| format!("connect qos-probe target {target}: {e}"))?;

    let session_id: u32 = rand::random();
    let epoch = Instant::now();
    let payload_bytes = cfg.payload_bytes.clamp(HEADER_LEN, 1400);
    let step_dur = Duration::from_millis(cfg.step_duration_ms.max(300));
    let mut results = Vec::with_capacity(cfg.steps_mbps.len());

    for (idx, &mbps) in cfg.steps_mbps.iter().enumerate() {
        let step_id = idx as u16;
        let bytes_per_sec = (mbps.max(0.2) * 1_000_000.0) / 8.0;
        let pps = (bytes_per_sec / payload_bytes as f64).max(1.0);
        let interval = Duration::from_secs_f64(1.0 / pps);

        let step_start = Instant::now();
        let mut next_send = step_start;
        let mut sent: u32 = 0;

        while step_start.elapsed() < step_dur {
            let now = Instant::now();
            if now < next_send {
                let wait = next_send - now;
                if wait >= Duration::from_millis(2) {
                    tokio::time::sleep(wait).await;
                } else {
                    tokio::task::yield_now().await;
                }
            }
            let send_us = epoch.elapsed().as_micros() as u64;
            let pkt = encode_data_packet(session_id, step_id, sent, send_us, payload_bytes);
            if sock.send(&pkt).await.is_ok() {
                sent = sent.saturating_add(1);
            }
            next_send += interval;
        }
        let elapsed_secs = step_start.elapsed().as_secs_f64().max(0.001);

        // Allow in-flight packets to settle, then query server counters via FIN (up to 3 retries).
        tokio::time::sleep(Duration::from_millis(60)).await;
        let mut recv_packets = 0u32;
        let mut recv_bytes = 0u64;
        let mut rtt_ms = 0.0_f64;
        let mut got_reply = false;
        let mut rbuf = [0u8; 64];

        for _ in 0..3 {
            let fin_us = epoch.elapsed().as_micros() as u64;
            let fin = encode_fin_packet(session_id, step_id, sent, fin_us);
            let _ = sock.send(&fin).await;
            if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_millis(400), sock.recv(&mut rbuf)).await {
                if n >= 32 && &rbuf[0..4] == &MAGIC_REP {
                    let rep_sid = u32::from_be_bytes(rbuf[4..8].try_into().unwrap());
                    let rep_step = u16::from_be_bytes(rbuf[8..10].try_into().unwrap());
                    if rep_sid == session_id && rep_step == step_id {
                        recv_packets = u32::from_be_bytes(rbuf[12..16].try_into().unwrap());
                        recv_bytes = u64::from_be_bytes(rbuf[16..24].try_into().unwrap());
                        let echoed = u64::from_be_bytes(rbuf[24..32].try_into().unwrap());
                        let now_us = epoch.elapsed().as_micros() as u64;
                        rtt_ms = (now_us.saturating_sub(echoed)) as f64 / 1000.0;
                        got_reply = true;
                        break;
                    }
                }
            }
        }

        let loss_pct = if sent == 0 || !got_reply {
            100.0
        } else {
            ((sent.saturating_sub(recv_packets)) as f64 * 100.0) / sent as f64
        };
        let achieved_mbps = (recv_bytes as f64 * 8.0) / (elapsed_secs * 1_000_000.0);
        // Step passes if loss < 2.0% and achieved throughput reaches >= 80% of target.
        let passed = got_reply && loss_pct < 2.0 && achieved_mbps >= mbps * 0.80;

        results.push(QosStepResult {
            target_mbps: mbps,
            sent_packets: sent,
            recv_packets,
            loss_pct: (loss_pct * 100.0).round() / 100.0,
            achieved_mbps: (achieved_mbps * 100.0).round() / 100.0,
            rtt_ms: (rtt_ms * 10.0).round() / 10.0,
            passed,
        });
    }

    Ok(summarize_report(target.to_string(), &cfg, results))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_qos_probe_passes_clean_steps() {
        let server_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server_sock.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = serve_probe_socket(server_sock).await;
        });

        let cfg = QosProbeConfig {
            steps_mbps: vec![2.0, 5.0],
            payload_bytes: 1000,
            step_duration_ms: 350,
        };
        let report = run_probe_client(addr, cfg).await.unwrap();
        assert_eq!(report.steps.len(), 2);
        assert!(!report.qos_detected, "unexpected QoS on loopback: {report:?}");
        assert_eq!(report.recommended_transport, "udp");
        assert!(report.qos_ceiling_mbps >= 4.0);
        srv.abort();
    }

    #[test]
    fn summarize_report_detects_qos_knee_and_recommends_tcp_relay() {
        let cfg = QosProbeConfig::default();
        let steps = vec![
            QosStepResult {
                target_mbps: 2.0,
                sent_packets: 500,
                recv_packets: 500,
                loss_pct: 0.0,
                achieved_mbps: 2.0,
                rtt_ms: 38.0,
                passed: true,
            },
            QosStepResult {
                target_mbps: 5.0,
                sent_packets: 1250,
                recv_packets: 850,
                loss_pct: 32.0,
                achieved_mbps: 3.4,
                rtt_ms: 65.0,
                passed: false,
            },
        ];
        let rep = summarize_report("1.2.3.4:7444".into(), &cfg, steps);
        assert!(rep.qos_detected);
        assert_eq!(rep.qos_ceiling_mbps, 2.0);
        assert_eq!(rep.recommended_transport, "tcp-relay");
    }
}
