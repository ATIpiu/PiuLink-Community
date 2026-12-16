use crate::{
    nat_probe::{probe_nat_profile, NatKind},
    Role,
};
use std::{
    sync::{
        atomic::AtomicBool,
        Arc,
    },
    time::{Duration, Instant},
};
use super::*;
use crate::{
    quic, raw,
    signal_v3::test_support::{InMemorySignalEndpoint, InMemorySignalHub},
    sim_nat::{
        next_sim_wan_ip, sim_stun_endpoints, EndpointSpec, NatBehavior, SimConfig, SimInternet,
        SIM_STUN_V6,
    },
    Stats,
};
use std::net::{Ipv4Addr, Ipv6Addr};
use tokio::sync::mpsc as asynchronous;

fn make_spec(
    lan_last: u8,
    nat: Option<NatBehavior>,
    v6: Option<Ipv6Addr>,
    v6_firewall: bool,
    upnp_enabled: bool,
) -> EndpointSpec {
    let wan = nat.as_ref().map(|_| next_sim_wan_ip());
    let lan = match nat {
        Some(NatBehavior::Open) => wan,
        Some(_) => Some(Ipv4Addr::new(192, 168, lan_last, 10)),
        None => None,
    };
    EndpointSpec {
        lan_v4: lan,
        wan_v4: wan,
        nat_v4: nat,
        v6,
        v6_firewall,
        upnp_enabled,
    }
}

#[tokio::test]
async fn nat_probe_classifies_all_nat_behaviors() {
    let inet = SimInternet::new(SimConfig {
        latency_ms: 2,
        jitter_ms: 0,
        loss_rate: 0.0,
        seed: 101,
        ..SimConfig::default()
    });
    let cases = vec![
        ("open", make_spec(1, Some(NatBehavior::Open), None, false, false), NatKind::Open),
        ("full_cone", make_spec(2, Some(NatBehavior::FullCone), None, false, false), NatKind::Cone),
        ("port_restricted", make_spec(3, Some(NatBehavior::PortRestrictedCone), None, false, false), NatKind::Cone),
        ("sym_preserve", make_spec(4, Some(NatBehavior::SymPortPreserve { delta: 2 }), None, false, false), NatKind::SymPortPreserve),
        ("sym_inc", make_spec(5, Some(NatBehavior::SymEasyInc { delta: 1, base_port: 42000, jitter_prob: 0.0 }), None, false, false), NatKind::SymEasyInc),
        ("sym_dec", make_spec(6, Some(NatBehavior::SymEasyDec { delta: 1, base_port: 52000 }), None, false, false), NatKind::SymEasyDec),
        ("sym_hard_32k", make_spec(7, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), None, false, false), NatKind::SymHard),
        ("double_nat", make_spec(8, Some(NatBehavior::DoubleNat {
            inner: Box::new(NatBehavior::PortRestrictedCone),
            outer: Box::new(NatBehavior::SymEasyInc { delta: 2, base_port: 44000, jitter_prob: 0.0 }),
        }), None, false, false), NatKind::SymEasyInc),
    ];

    for (label, spec, expected) in cases {
        let ep = inet.add_endpoint(spec);
        let res = probe_nat_profile(
            ep,
            None,
            Some(sim_stun_endpoints()),
            None,
            &[],
        )
        .await;
        assert_eq!(
            res.profile.v4_kind, expected,
            "case {label}: got {:?}, expected {:?}",
            res.profile.v4_kind, expected
        );
    }

    let ep_v6 = inet.add_endpoint(make_spec(
        9,
        Some(NatBehavior::PortRestrictedCone),
        Some(Ipv6Addr::new(0x2001, 0x0db8, 0x10, 0, 0, 0, 0, 2)),
        true,
        false,
    ));
    let res_v6 = probe_nat_profile(
        ep_v6,
        None,
        Some(sim_stun_endpoints()),
        Some(SIM_STUN_V6),
        &[],
    )
    .await;
    assert!(res_v6.profile.v6_reachable, "expected IPv6 reachable through SPI firewall");
}

async fn run_single_sim_punch(
    inet: &Arc<SimInternet>,
    hub: &Arc<InMemorySignalHub>,
    id: &str,
    src_spec: EndpointSpec,
    host_spec: EndpointSpec,
    timeout: Duration,
) -> Result<(Path, Path, u128), String> {
    let src_ep = inet.add_endpoint(src_spec);
    let host_ep = inet.add_endpoint(host_spec);
    let key = [77u8; 32];
    let fp = "a".repeat(64);
    let stopping = Arc::new(AtomicBool::new(false));
    let started = Instant::now();

    let opts = PunchOptions {
        stun_override: Some(sim_stun_endpoints()),
        stun_v6_override: Some(SIM_STUN_V6),
        disable_sym_birthday: false,
        total_timeout: timeout,
    };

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

    let id_s = id.to_owned();
    let id_h = id.to_owned();
    let fp_h = fp.clone();
    let stop_s = stopping.clone();
    let stop_h = stopping.clone();
    let opts_s = opts.clone();
    let opts_h = opts;

    let (s_res, h_res) = tokio::join!(
        rendezvous_v3_with_deps(
            src_ep,
            src_sig,
            None,
            &id_s,
            "src-ticket",
            &key,
            Role::Source,
            None,
            opts_s,
            stop_s,
        ),
        rendezvous_v3_with_deps(
            host_ep,
            host_sig,
            None,
            &id_h,
            "host-ticket",
            &key,
            Role::Host,
            Some(&fp_h),
            opts_h,
            stop_h,
        )
    );

    let elapsed = started.elapsed().as_millis();
    match (s_res?, h_res?) {
        (RendezvousOutcome::Connected(sp), RendezvousOutcome::Connected(hp)) => {
            let mut buf = [0u8; 64];
            let mut got_ping = false;
            for _ in 0..4 {
                sp.connection
                    .send(b"ping-data-plane")
                    .await
                    .map_err(|e| format!("send data: {e}"))?;
                if let Ok(Ok(n)) = tokio::time::timeout(
                    Duration::from_millis(300),
                    hp.connection.recv(&mut buf),
                )
                .await
                {
                    if &buf[..n] == b"ping-data-plane" {
                        got_ping = true;
                        break;
                    }
                }
            }
            if !got_ping {
                return Err("data plane ping timeout/mismatch".into());
            }

            let mut got_pong = false;
            for _ in 0..4 {
                hp.connection
                    .send(b"pong-data-plane")
                    .await
                    .map_err(|e| format!("host send: {e}"))?;
                if let Ok(Ok(n2)) = tokio::time::timeout(
                    Duration::from_millis(300),
                    sp.connection.recv(&mut buf),
                )
                .await
                {
                    if &buf[..n2] == b"pong-data-plane" {
                        got_pong = true;
                        break;
                    }
                }
            }
            if !got_pong {
                return Err("data plane pong timeout/mismatch".into());
            }
            Ok((sp, hp, elapsed))
        }
        _ => Err("unexpected v2 fallback in v3 sim".into()),
    }
}

#[tokio::test]
async fn punch_v3_nat_matrix_benchmark() {
    struct Cell {
        name: &'static str,
        trials: usize,
        min_pass: usize,
        make_pair: Box<dyn Fn(usize) -> (EndpointSpec, EndpointSpec)>,
    }

    let cells = vec![
        Cell {
            name: "UPnP/Open <-> SymHard(32k..65k)",
            trials: 3,
            min_pass: 3,
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, true),
            )),
        },
        Cell {
            name: "PortRestricted <-> PortRestricted",
            trials: 3,
            min_pass: 3,
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
        Cell {
            name: "IPv6-SPI <-> IPv6-SPI (even w/ SymHard v4)",
            trials: 3,
            min_pass: 3,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), Some(Ipv6Addr::new(0x2001, 0xdb8, 1, i as u16, 0, 0, 0, 1)), true, false),
                make_spec(2, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), Some(Ipv6Addr::new(0x2001, 0xdb8, 2, i as u16, 0, 0, 0, 2)), true, false),
            )),
        },
        Cell {
            name: "PortRestricted <-> SymPortPreserve",
            trials: 5,
            min_pass: 5,
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::SymPortPreserve { delta: 1 }), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
        Cell {
            name: "PortRestricted <-> SymEasyInc(+1, jitter=15%)",
            trials: 10,
            min_pass: 9,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::SymEasyInc { delta: 1, base_port: 41000 + (i as u16) * 200, jitter_prob: 0.15 }), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
        Cell {
            name: "PortRestricted <-> SymEasyInc(+2, jitter=15%)",
            trials: 10,
            min_pass: 9,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
                make_spec(2, Some(NatBehavior::SymEasyInc { delta: 2, base_port: 42000 + (i as u16) * 200, jitter_prob: 0.15 }), None, false, false),
            )),
        },
        Cell {
            name: "PortRestricted <-> SymEasyDec(-1)",
            trials: 5,
            min_pass: 4,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::SymEasyDec { delta: 1, base_port: 55000 - (i as u16) * 200 }), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
        Cell {
            name: "SymEasyInc(+1) <-> SymEasyInc(+1) (jitter=10%)",
            trials: 10,
            min_pass: 8,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::SymEasyInc { delta: 1, base_port: 40000 + (i as u16) * 300, jitter_prob: 0.10 }), None, false, false),
                make_spec(2, Some(NatBehavior::SymEasyInc { delta: 1, base_port: 46000 + (i as u16) * 300, jitter_prob: 0.10 }), None, false, false),
            )),
        },
        Cell {
            name: "PortRestricted <-> SymHard(49k..65k)",
            trials: 10,
            min_pass: 9,
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::SymHardRandom { pool_start: 49152, pool_end: 65535 }), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
        Cell {
            name: "PortRestricted <-> SymHard(32k..65k)",
            trials: 10,
            min_pass: 9,
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
                make_spec(2, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), None, false, false),
            )),
        },
        Cell {
            name: "DoubleNat(PortRest+SymEasy) <-> PortRestricted",
            trials: 10,
            min_pass: 8,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::DoubleNat {
                    inner: Box::new(NatBehavior::PortRestrictedCone),
                    outer: Box::new(NatBehavior::SymEasyInc { delta: 1, base_port: 43000 + (i as u16) * 200, jitter_prob: 0.10 }),
                }), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
    ];

    eprintln!("\n=== PiuLink Punch v3 NAT Matrix Benchmark ===");
    for (c_idx, cell) in cells.iter().enumerate() {
        let mut passed = 0usize;
        let mut total_ms = 0u128;
        for t in 0..cell.trials {
            let inet = SimInternet::new(SimConfig {
                latency_ms: 8,
                jitter_ms: 2,
                loss_rate: 0.0,
                seed: (c_idx as u64 + 1) * 1000 + t as u64,
                ..SimConfig::default()
            });
            let hub = InMemorySignalHub::new(20);
            let (s_spec, h_spec) = (cell.make_pair)(t);
            let id = format!("{:032x}", c_idx * 100 + t + 1);
            if let Ok((_, _, ms)) =
                run_single_sim_punch(&inet, &hub, &id, s_spec, h_spec, Duration::from_secs(10))
                    .await
            {
                passed += 1;
                total_ms += ms;
            }
        }
        let avg_ms = if passed > 0 { total_ms / passed as u128 } else { 0 };
        let pct = (passed * 100) / cell.trials;
        eprintln!(
            "{:<48} | {}/{} ({:>3}%) | avg {}ms",
            cell.name, passed, cell.trials, pct, avg_ms
        );
        assert!(
            passed >= cell.min_pass,
            "cell '{}' passed {}/{}, required >= {}",
            cell.name,
            passed,
            cell.trials,
            cell.min_pass
        );
    }
}

#[tokio::test]
async fn punch_v3_weak_network_loss_and_latency() {
    struct Cell {
        name: &'static str,
        trials: usize,
        min_pass: usize,
        make_pair: Box<dyn Fn(usize) -> (EndpointSpec, EndpointSpec)>,
    }

    let cells = vec![
        Cell {
            name: "WeakNet(35ms,3%loss) PortRestricted <-> PortRestricted",
            trials: 5,
            min_pass: 5,
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
        Cell {
            name: "WeakNet(35ms,3%loss) IPv6-SPI <-> IPv6-SPI",
            trials: 5,
            min_pass: 5,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), Some(Ipv6Addr::new(0x2001, 0xdb8, 11, i as u16, 0, 0, 0, 1)), true, false),
                make_spec(2, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), Some(Ipv6Addr::new(0x2001, 0xdb8, 22, i as u16, 0, 0, 0, 2)), true, false),
            )),
        },
        Cell {
            name: "WeakNet(35ms,3%loss) PortRest <-> SymEasyInc(+1,j=15%)",
            trials: 10,
            min_pass: 9,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
                make_spec(2, Some(NatBehavior::SymEasyInc { delta: 1, base_port: 41000 + (i as u16) * 200, jitter_prob: 0.15 }), None, false, false),
            )),
        },
        Cell {
            name: "WeakNet(35ms,3%loss) SymEasyInc(+1) <-> SymEasyInc(+1)",
            trials: 10,
            min_pass: 8,
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::SymEasyInc { delta: 1, base_port: 40000 + (i as u16) * 300, jitter_prob: 0.10 }), None, false, false),
                make_spec(2, Some(NatBehavior::SymEasyInc { delta: 1, base_port: 46000 + (i as u16) * 300, jitter_prob: 0.10 }), None, false, false),
            )),
        },
        Cell {
            name: "WeakNet(35ms,3%loss) PortRest <-> SymHard(32k..65k)",
            trials: 10,
            min_pass: 8,
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
                make_spec(2, Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }), None, false, false),
            )),
        },
    ];

    eprintln!("\n=== PiuLink Punch v3 Weak-Network (35ms RTT/way, 3% loss) Benchmark ===");
    for (c_idx, cell) in cells.iter().enumerate() {
        let mut passed = 0usize;
        let mut total_ms = 0u128;
        for t in 0..cell.trials {
            let inet = SimInternet::new(SimConfig {
                latency_ms: 35,
                jitter_ms: 8,
                loss_rate: 0.03,
                seed: (c_idx as u64 + 50) * 1000 + t as u64,
                ..SimConfig::default()
            });
            let hub = InMemorySignalHub::new(60);
            let (s_spec, h_spec) = (cell.make_pair)(t);
            let id = format!("{:032x}", 5000 + c_idx * 100 + t + 1);
            match run_single_sim_punch(&inet, &hub, &id, s_spec, h_spec, Duration::from_secs(12)).await {
                Ok((_, _, ms)) => {
                    passed += 1;
                    total_ms += ms;
                }
                Err(error) => eprintln!("{} trial {} failed: {}", cell.name, t + 1, error),
            }
        }
        let avg_ms = if passed > 0 { total_ms / passed as u128 } else { 0 };
        let pct = (passed * 100) / cell.trials;
        eprintln!(
            "{:<56} | {}/{} ({:>3}%) | avg {}ms",
            cell.name, passed, cell.trials, pct, avg_ms
        );
        assert!(
            passed >= cell.min_pass,
            "weak-net cell '{}' passed {}/{}, required >= {}",
            cell.name,
            passed,
            cell.trials,
            cell.min_pass
        );
    }
}

#[tokio::test]
async fn punch_v3_falls_back_when_peer_uses_v2() {
    let inet = SimInternet::new(SimConfig::default());
    let hub = InMemorySignalHub::new(10);
    let id = "000000000000000000000000000000aa";
    hub.mark_v2_peer(id, Role::Host).await;

    let src_ep = inet.add_endpoint(make_spec(
        1,
        Some(NatBehavior::PortRestrictedCone),
        None,
        false,
        false,
    ));
    let src_sig = Arc::new(InMemorySignalEndpoint {
        hub,
        role: Role::Source,
        extra_stun: Vec::new(),
    });
    let outcome = rendezvous_v3_with_deps(
        src_ep,
        src_sig,
        None,
        id,
        "ticket",
        &[11u8; 32],
        Role::Source,
        None,
        PunchOptions {
            stun_override: Some(sim_stun_endpoints()),
            stun_v6_override: None,
            disable_sym_birthday: false,
            total_timeout: Duration::from_secs(3),
        },
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .expect("v3 outcome");

    assert!(matches!(outcome, RendezvousOutcome::FallbackToV2));
}

#[tokio::test]
async fn punch_v3_quic_and_raw_end_to_end_over_sym_hard() {
    let inet = SimInternet::new(SimConfig {
        latency_ms: 8,
        jitter_ms: 2,
        loss_rate: 0.0,
        seed: 9999,
        ..SimConfig::default()
    });
    let hub = InMemorySignalHub::new(20);
    let id = "11111111222222223333333344444444";
    let (sp, hp, _) = run_single_sim_punch(
        &inet,
        &hub,
        id,
        make_spec(
            1,
            Some(NatBehavior::PortRestrictedCone),
            None,
            false,
            false,
        ),
        make_spec(
            2,
            Some(NatBehavior::SymHardRandom {
                pool_start: 32768,
                pool_end: 65535,
            }),
            None,
            false,
            false,
        ),
        Duration::from_secs(10),
    )
    .await
    .expect("punch over SymHard");

    let secret = [55u8; 32];
    let cert = quic::generate_ephemeral_cert().unwrap();
    let fp = cert.fingerprint.clone();

    let (s_qin, s_qrecv) = asynchronous::channel(64);
    let (s_qsend, s_qout) = asynchronous::channel(64);
    let (s_rin, _s_rrecv) = asynchronous::channel(64);
    let (_s_rsend, s_rout) = asynchronous::channel(64);
    let (_s_vsend, s_vout) = asynchronous::channel(64);

    let (h_qin, h_qrecv) = asynchronous::channel(64);
    let (h_qsend, h_qout) = asynchronous::channel(64);
    let (h_rin, _h_rrecv) = asynchronous::channel(64);
    let (_h_rsend, h_rout) = asynchronous::channel(64);
    let (_h_vsend, h_vout) = asynchronous::channel(64);

    let ov = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let s_r = tokio::spawn(crate::read_ice(sp.connection.clone(), s_qin, s_rin, ov.clone()));
    let s_w = tokio::spawn(crate::write_ice(sp.connection.clone(), s_qout, s_rout, s_vout));
    let h_r = tokio::spawn(crate::read_ice(hp.connection.clone(), h_qin, h_rin, ov));
    let h_w = tokio::spawn(crate::write_ice(hp.connection.clone(), h_qout, h_rout, h_vout));

    let s_sock = quic::Socket::new(sp.local, sp.peer, s_qsend, s_qrecv);
    let h_sock = quic::Socket::new(hp.local, hp.peer, h_qsend, h_qrecv);

    let (c_res, a_res) = tokio::time::timeout(
        Duration::from_secs(5),
        async {
            tokio::join!(
                quic::connect(s_sock, &fp, Duration::from_secs(10)),
                quic::accept(h_sock, cert, Duration::from_secs(10))
            )
        },
    )
    .await
    .expect("quic handshake timeout");
    let (_c_ep, c_conn) = c_res.expect("quic connect");
    let (_h_ep, h_conn) = a_res.expect("quic accept");

    let (auth_s, auth_h) = tokio::join!(
        quic::authenticate(&c_conn, Role::Source, id, "src", "host", &fp, &secret, false),
        quic::authenticate(&h_conn, Role::Host, id, "host", "src", &fp, &secret, false)
    );
    assert!(!auth_s.unwrap());
    assert!(!auth_h.unwrap());

    let (sender, _) = raw::pair(&secret, id, Role::Source, &raw::DEFAULT_PORTS, Arc::new(raw::Counters::default()));
    let (_, mut receiver) = raw::pair(&secret, id, Role::Host, &raw::DEFAULT_PORTS, Arc::new(raw::Counters::default()));
    let frames = sender.encode(48998, b"video-frame").unwrap();
    let decoded = receiver.decode(&frames[0]);
    assert_eq!(decoded, Some((48998, b"video-frame".to_vec())));
    let _: Stats = raw::Counters::default().snapshot(0);

    s_r.abort();
    s_w.abort();
    h_r.abort();
    h_w.abort();
}

#[tokio::test]
async fn nat_probe_classifies_campus_nats() {
    let inet = SimInternet::new(SimConfig {
        latency_ms: 5,
        jitter_ms: 2,
        loss_rate: 0.0,
        seed: 2026,
        ..SimConfig::default()
    });

    let wan_sec = next_sim_wan_ip();
    let cases = vec![
        (
            "address_dependent_inc",
            make_spec(10, Some(NatBehavior::AddressDependent { delta: 2, base_port: 43000 }), None, false, false),
            NatKind::SymEasyInc,
        ),
        (
            "address_dependent_rand",
            make_spec(11, Some(NatBehavior::AddressDependent { delta: 0, base_port: 49152 }), None, false, false),
            NatKind::SymHard,
        ),
        (
            "busy_campus_delta_32",
            make_spec(12, Some(NatBehavior::SymEasyInc { delta: 32, base_port: 40000, jitter_prob: 0.0 }), None, false, false),
            NatKind::SymEasyInc,
        ),
        (
            "multi_wan",
            make_spec(
                13,
                Some(NatBehavior::MultiWan {
                    secondary_wan: wan_sec,
                    inner: Box::new(NatBehavior::PortRestrictedCone),
                }),
                None,
                false,
                false,
            ),
            NatKind::MultiWan,
        ),
    ];

    for (label, spec, expected) in cases {
        let ep = inet.add_endpoint(spec);
        let res = probe_nat_profile(ep, None, Some(sim_stun_endpoints()), None, &[]).await;
        assert_eq!(
            res.profile.v4_kind, expected,
            "campus case {label}: got {:?}, expected {:?}",
            res.profile.v4_kind, expected
        );
    }
}

#[tokio::test]
async fn punch_v3_campus_network_scenarios() {
    struct CampusCell {
        name: &'static str,
        trials: usize,
        min_pass: usize,
        cfg: fn(usize) -> SimConfig,
        make_pair: Box<dyn Fn(usize) -> (EndpointSpec, EndpointSpec)>,
    }

    let cells = vec![
        CampusCell {
            name: "Campus AddressDependent(+2) <-> PortRestricted",
            trials: 5,
            min_pass: 5,
            cfg: |t| SimConfig {
                latency_ms: 10,
                jitter_ms: 3,
                loss_rate: 0.0,
                seed: 7000 + t as u64,
                ..SimConfig::default()
            },
            make_pair: Box::new(|i| (
                make_spec(1, Some(NatBehavior::AddressDependent { delta: 2, base_port: 43000 + (i as u16) * 100 }), None, false, false),
                make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
            )),
        },
        CampusCell {
            name: "Campus MultiWan(PortRest) <-> PortRestricted",
            trials: 5,
            min_pass: 5,
            cfg: |t| SimConfig {
                latency_ms: 10,
                jitter_ms: 2,
                loss_rate: 0.0,
                seed: 7100 + t as u64,
                ..SimConfig::default()
            },
            make_pair: Box::new(|_| {
                let sec = next_sim_wan_ip();
                (
                    make_spec(
                        1,
                        Some(NatBehavior::MultiWan {
                            secondary_wan: sec,
                            inner: Box::new(NatBehavior::PortRestrictedCone),
                        }),
                        None,
                        false,
                        false,
                    ),
                    make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
                )
            }),
        },
        CampusCell {
            name: "Campus MultiWan(SymHard) <-> PortRestricted",
            trials: 5,
            min_pass: 4,
            cfg: |t| SimConfig {
                latency_ms: 10,
                jitter_ms: 2,
                loss_rate: 0.0,
                seed: 7200 + t as u64,
                ..SimConfig::default()
            },
            make_pair: Box::new(|_| {
                let sec = next_sim_wan_ip();
                (
                    make_spec(
                        1,
                        Some(NatBehavior::MultiWan {
                            secondary_wan: sec,
                            inner: Box::new(NatBehavior::SymHardRandom { pool_start: 49152, pool_end: 65535 }),
                        }),
                        None,
                        false,
                        false,
                    ),
                    make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
                )
            }),
        },
        CampusCell {
            name: "Campus L3 Cross-/24 LAN (10.10.x <-> 10.20.x)",
            trials: 3,
            min_pass: 3,
            cfg: |t| SimConfig {
                latency_ms: 4,
                jitter_ms: 1,
                loss_rate: 0.0,
                seed: 7300 + t as u64,
                lan_routing: true,
                rate_limit_pps: None,
            },
            make_pair: Box::new(|_| (
                EndpointSpec {
                    lan_v4: Some(Ipv4Addr::new(10, 10, 1, 5)),
                    wan_v4: Some(next_sim_wan_ip()),
                    nat_v4: Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }),
                    v6: None,
                    v6_firewall: false,
                    upnp_enabled: false,
                },
                EndpointSpec {
                    lan_v4: Some(Ipv4Addr::new(10, 20, 2, 8)),
                    wan_v4: Some(next_sim_wan_ip()),
                    nat_v4: Some(NatBehavior::SymHardRandom { pool_start: 32768, pool_end: 65535 }),
                    v6: None,
                    v6_firewall: false,
                    upnp_enabled: false,
                },
            )),
        },
        CampusCell {
            name: "Campus SymHard(1k block) <-> SymHard(1k block)",
            trials: 5,
            min_pass: 4,
            cfg: |t| SimConfig {
                latency_ms: 8,
                jitter_ms: 2,
                loss_rate: 0.0,
                seed: 7400 + t as u64,
                ..SimConfig::default()
            },
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::SymHardRandom { pool_start: 49152, pool_end: 50175 }), None, false, false),
                make_spec(2, Some(NatBehavior::SymHardRandom { pool_start: 52224, pool_end: 53247 }), None, false, false),
            )),
        },
        CampusCell {
            name: "Campus Loss(10%)+RateLimit(3kpps) Cone<->SymHard",
            trials: 5,
            min_pass: 4,
            cfg: |t| SimConfig {
                latency_ms: 20,
                jitter_ms: 5,
                loss_rate: 0.10,
                seed: 7500 + t as u64,
                lan_routing: false,
                rate_limit_pps: Some(3000),
            },
            make_pair: Box::new(|_| (
                make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
                make_spec(2, Some(NatBehavior::SymHardRandom { pool_start: 49152, pool_end: 65535 }), None, false, false),
            )),
        },
    ];

    eprintln!("\n=== PiuLink Punch v3 Campus Network Scenarios ===");
    for (c_idx, cell) in cells.iter().enumerate() {
        let mut passed = 0usize;
        let mut total_ms = 0u128;
        for t in 0..cell.trials {
            let inet = SimInternet::new((cell.cfg)(t));
            let hub = InMemorySignalHub::new(25);
            let (s_spec, h_spec) = (cell.make_pair)(t);
            let id = format!("{:032x}", 9000 + c_idx * 100 + t + 1);
            match run_single_sim_punch(&inet, &hub, &id, s_spec, h_spec, Duration::from_secs(10)).await {
                Ok((sp, _hp, ms)) => {
                    if cell.name.contains("Cross-/24 LAN") {
                        assert_eq!(
                            sp.peer.ip(),
                            std::net::IpAddr::V4(Ipv4Addr::new(10, 20, 2, 8)),
                            "expected direct campus L3 LAN connection"
                        );
                    }
                    passed += 1;
                    total_ms += ms;
                }
                Err(err) => eprintln!("{} trial {} failed: {}", cell.name, t + 1, err),
            }
        }
        let avg_ms = if passed > 0 { total_ms / passed as u128 } else { 0 };
        let pct = (passed * 100) / cell.trials;
        eprintln!(
            "{:<52} | {}/{} ({:>3}%) | avg {}ms",
            cell.name, passed, cell.trials, pct, avg_ms
        );
        assert!(
            passed >= cell.min_pass,
            "campus cell '{}' passed {}/{}, required >= {}",
            cell.name,
            passed,
            cell.trials,
            cell.min_pass
        );
    }
}

#[tokio::test]
async fn punch_v3_reports_structured_punch_report() {
    let inet = SimInternet::new(SimConfig {
        latency_ms: 5,
        jitter_ms: 0,
        loss_rate: 0.0,
        seed: 8888,
        ..SimConfig::default()
    });
    let hub = InMemorySignalHub::new(10);
    let id = "abcdef0123456789abcdef0123456789";
    let _ = run_single_sim_punch(
        &inet,
        &hub,
        id,
        make_spec(1, Some(NatBehavior::PortRestrictedCone), None, false, false),
        make_spec(2, Some(NatBehavior::PortRestrictedCone), None, false, false),
        Duration::from_secs(5),
    )
    .await
    .expect("connected");

    // Allow the background report task to flush to the in-memory hub.
    tokio::time::sleep(Duration::from_millis(60)).await;
    let src_envs = hub.recorded_envelopes(id, Role::Source).await;
    let report_env = src_envs
        .iter()
        .find(|e| e.kind == "punch_report")
        .expect("expected punch_report envelope from source");
    let v: serde_json::Value = serde_json::from_str(&report_env.body).expect("valid json");
    assert_eq!(v["outcome"], "connected");
    assert_eq!(v["stage"], 0);
    assert!(v["durationMs"].is_u64());
    assert_eq!(v["winPath"], "srflx_v4");
    assert_eq!(v["localNat"], "cone");
    assert_eq!(v["remoteNat"], "cone");
    assert_eq!(v["localDelta"], 0);
    assert_eq!(v["remoteDelta"], 0);
    assert_eq!(v["localV6"], false);
    assert_eq!(v["remoteV6"], false);
    assert_eq!(v["localUpnp"], false);
    assert_eq!(v["remoteUpnp"], false);
}
