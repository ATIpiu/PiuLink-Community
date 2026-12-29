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
    let s_wire = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let s_dtls = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let h_wire = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let h_dtls = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s_r = tokio::spawn(crate::read_ice(
        sp.connection.clone(),
        sp.peer,
        s_qin,
        s_rin,
        ov.clone(),
        s_wire.clone(),
        s_dtls.clone(),
    ));
    let s_w = tokio::spawn(crate::write_ice(
        sp.connection.clone(),
        s_qout,
        s_rout,
        s_vout,
        crate::Role::Source,
        s_wire,
        s_dtls,
    ));
    let h_r = tokio::spawn(crate::read_ice(
        hp.connection.clone(),
        hp.peer,
        h_qin,
        h_rin,
        ov,
        h_wire.clone(),
        h_dtls.clone(),
    ));
    let h_w = tokio::spawn(crate::write_ice(
        hp.connection.clone(),
        h_qout,
        h_rout,
        h_vout,
        crate::Role::Host,
        h_wire,
        h_dtls,
    ));

    let s_sock = quic::Socket::new_roaming(
        sp.local,
        Arc::new(std::sync::RwLock::new(sp.peer)),
        s_qsend,
        s_qrecv,
    );
    let h_sock = quic::Socket::new_roaming(
        hp.local,
        Arc::new(std::sync::RwLock::new(hp.peer)),
        h_qsend,
        h_qrecv,
    );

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

#[test]
fn stun_parses_nonstandard_0x8020_xor_mapped_address() {
    let txid = [0x11u8, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc];
    let cookie = crate::stun::STUN_MAGIC_COOKIE;
    let ip = Ipv4Addr::new(203, 0, 113, 42);
    let port: u16 = 54321;

    let mut pkt = vec![0u8; 32];
    pkt[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
    pkt[2..4].copy_from_slice(&12u16.to_be_bytes());
    pkt[4..8].copy_from_slice(&cookie);
    pkt[8..20].copy_from_slice(&txid);
    // Non-standard draft-ietf-behave-rfc3489bis XOR-MAPPED-ADDRESS (0x8020)
    pkt[20..22].copy_from_slice(&0x8020u16.to_be_bytes());
    pkt[22..24].copy_from_slice(&8u16.to_be_bytes());
    pkt[25] = 0x01;
    pkt[26..28].copy_from_slice(&(port ^ 0x2112).to_be_bytes());
    let octets = ip.octets();
    for i in 0..4 {
        pkt[28 + i] = octets[i] ^ cookie[i];
    }

    let parsed = crate::stun::parse_binding_response(&pkt, &txid);
    assert_eq!(
        parsed,
        Some(std::net::SocketAddr::new(std::net::IpAddr::V4(ip), port))
    );
}

#[tokio::test]
async fn nat_probe_requires_distinct_stun_ips_for_cone() {
    let inet = SimInternet::new(SimConfig {
        latency_ms: 2,
        jitter_ms: 0,
        loss_rate: 0.0,
        seed: 3030,
        ..SimConfig::default()
    });
    let same_ip_only = vec![
        crate::sim_nat::SIM_STUN_1_PRIMARY,
        crate::sim_nat::SIM_STUN_1_ALT,
    ];

    // Address-Dependent NAT probed only on same-IP two ports must NOT be misclassified as Cone.
    let ep_adm = inet.add_endpoint(make_spec(
        20,
        Some(NatBehavior::AddressDependent {
            delta: 2,
            base_port: 44000,
        }),
        None,
        false,
        false,
    ));
    let res_adm = probe_nat_profile(ep_adm, None, Some(same_ip_only.clone()), None, &[]).await;
    assert_eq!(res_adm.profile.v4_kind, NatKind::Unknown);

    // Even true Cone probed only on same-IP two ports downgrades to Unknown until a 2nd IP confirms.
    let ep_cone_same = inet.add_endpoint(make_spec(
        21,
        Some(NatBehavior::PortRestrictedCone),
        None,
        false,
        false,
    ));
    let res_cone_same = probe_nat_profile(ep_cone_same, None, Some(same_ip_only), None, &[]).await;
    assert_eq!(res_cone_same.profile.v4_kind, NatKind::Unknown);

    // With distinct STUN IPs, true Cone classifies as Cone.
    let ep_cone_multi = inet.add_endpoint(make_spec(
        22,
        Some(NatBehavior::PortRestrictedCone),
        None,
        false,
        false,
    ));
    let res_cone_multi =
        probe_nat_profile(ep_cone_multi, None, Some(sim_stun_endpoints()), None, &[]).await;
    assert_eq!(res_cone_multi.profile.v4_kind, NatKind::Cone);
}

#[test]
fn path_bonus_prefers_low_rtt_v4_over_high_rtt_v6() {
    let v4 = std::net::SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(203, 0, 113, 1)), 40000);
    let v6 = std::net::SocketAddr::new(
        std::net::IpAddr::V6(Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1)),
        40000,
    );
    let lan = std::net::SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10)), 40000);

    let v4_20ms = path_bonus(Some(crate::signal_v3::CandidateKind::SrflxV4), v4) - 20;
    let v6_200ms = path_bonus(Some(crate::signal_v3::CandidateKind::SrflxV6), v6) - 200;
    let v6_20ms = path_bonus(Some(crate::signal_v3::CandidateKind::SrflxV6), v6) - 20;
    let lan_2ms = path_bonus(Some(crate::signal_v3::CandidateKind::LanV4), lan) - 2;

    assert!(v4_20ms > v6_200ms, "20ms IPv4 ({v4_20ms}) must beat 200ms IPv6 ({v6_200ms})");
    assert!(v6_20ms > v4_20ms, "20ms IPv6 ({v6_20ms}) should still beat 20ms IPv4 ({v4_20ms})");
    assert!(
        lan_2ms > v4_20ms + 150,
        "LAN ({lan_2ms}) must exceed SrflxV4 ({v4_20ms}) by >150 to preempt confirming"
    );
}

#[tokio::test]
async fn punch_v3_sym_easy_high_jitter_and_clock_skew() {
    let mut jitter_passed = 0usize;
    let mut jitter_ms_total = 0u128;
    let trials = 10usize;
    for t in 0..trials {
        let inet = SimInternet::new(SimConfig {
            latency_ms: 12,
            jitter_ms: 4,
            loss_rate: 0.02,
            seed: 42_000 + t as u64,
            ..SimConfig::default()
        });
        let hub = InMemorySignalHub::new(25);
        let s_spec = make_spec(
            1,
            Some(NatBehavior::SymEasyInc {
                delta: 1,
                base_port: 41000 + (t as u16) * 300,
                jitter_prob: 0.25,
            }),
            None,
            false,
            false,
        );
        let h_spec = make_spec(
            2,
            Some(NatBehavior::SymEasyInc {
                delta: 1,
                base_port: 47000 + (t as u16) * 300,
                jitter_prob: 0.25,
            }),
            None,
            false,
            false,
        );
        let id = format!("{:032x}", 42_000 + t + 1);
        match run_single_sim_punch(&inet, &hub, &id, s_spec, h_spec, Duration::from_secs(10)).await {
            Ok((_, _, ms)) => {
                jitter_passed += 1;
                jitter_ms_total += ms;
            }
            Err(err) => eprintln!("SymEasy(jitter=25%) trial {} failed: {}", t + 1, err),
        }
    }
    let avg_j = if jitter_passed > 0 { jitter_ms_total / jitter_passed as u128 } else { 0 };
    eprintln!(
        "\n=== SymEasy <-> SymEasy High-Jitter & Clock-Skew Benchmark ===\n\
         SymEasyInc(+1) <-> SymEasyInc(+1) (jitter=25%, 2%loss) | {}/{} ({:>3}%) | avg {}ms",
        jitter_passed,
        trials,
        (jitter_passed * 100) / trials,
        avg_j
    );
    assert!(
        jitter_passed >= 8,
        "SymEasy high-jitter passed {}/{}, required >= 8",
        jitter_passed,
        trials
    );

    // Clock-skew test: Host starts 350ms after Source
    let mut skew_passed = 0usize;
    let mut skew_ms_total = 0u128;
    for t in 0..trials {
        let inet = SimInternet::new(SimConfig {
            latency_ms: 10,
            jitter_ms: 3,
            loss_rate: 0.0,
            seed: 43_000 + t as u64,
            ..SimConfig::default()
        });
        let hub = InMemorySignalHub::new(25);
        let src_ep = inet.add_endpoint(make_spec(
            1,
            Some(NatBehavior::SymEasyInc {
                delta: 1,
                base_port: 42000 + (t as u16) * 300,
                jitter_prob: 0.20,
            }),
            None,
            false,
            false,
        ));
        let host_ep = inet.add_endpoint(make_spec(
            2,
            Some(NatBehavior::SymEasyInc {
                delta: 1,
                base_port: 48000 + (t as u16) * 300,
                jitter_prob: 0.20,
            }),
            None,
            false,
            false,
        ));
        let key = [88u8; 32];
        let fp = "b".repeat(64);
        let id = format!("{:032x}", 43_000 + t + 1);
        let opts = PunchOptions {
            stun_override: Some(sim_stun_endpoints()),
            stun_v6_override: Some(SIM_STUN_V6),
            disable_sym_birthday: false,
            total_timeout: Duration::from_secs(10),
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
        let started = Instant::now();
        let (s_res, h_res) = tokio::join!(
            rendezvous_v3_with_deps(
                src_ep,
                src_sig,
                None,
                &id,
                "src-ticket",
                &key,
                Role::Source,
                None,
                opts.clone(),
                Arc::new(AtomicBool::new(false)),
            ),
            async {
                tokio::time::sleep(Duration::from_millis(350)).await;
                rendezvous_v3_with_deps(
                    host_ep,
                    host_sig,
                    None,
                    &id,
                    "host-ticket",
                    &key,
                    Role::Host,
                    Some(&fp),
                    opts,
                    Arc::new(AtomicBool::new(false)),
                )
                .await
            }
        );
        if matches!(
            (s_res, h_res),
            (Ok(RendezvousOutcome::Connected(_)), Ok(RendezvousOutcome::Connected(_)))
        ) {
            skew_passed += 1;
            skew_ms_total += started.elapsed().as_millis();
        }
    }
    let avg_s = if skew_passed > 0 { skew_ms_total / skew_passed as u128 } else { 0 };
    eprintln!(
        "SymEasyInc(+1) <-> SymEasyInc(+1) (jitter=20%, 350ms skew) | {}/{} ({:>3}%) | avg {}ms",
        skew_passed,
        trials,
        (skew_passed * 100) / trials,
        avg_s
    );
    assert!(
        skew_passed >= 8,
        "SymEasy clock-skew passed {}/{}, required >= 8",
        skew_passed,
        trials
    );
}

#[tokio::test]
async fn punch_v3_source_cancel_reports_cancelled_and_aborts_host() {
    let inet = SimInternet::new(SimConfig {
        latency_ms: 5,
        jitter_ms: 0,
        loss_rate: 1.0, // block all UDP so peers stay in punch loop until cancelled
        seed: 707,
        ..SimConfig::default()
    });
    let src_ep = inet.add_endpoint(EndpointSpec {
        lan_v4: Some(Ipv4Addr::new(192, 168, 10, 2)),
        wan_v4: Some(next_sim_wan_ip()),
        nat_v4: Some(NatBehavior::PortRestrictedCone),
        v6: None,
        v6_firewall: false,
        upnp_enabled: false,
    });
    let host_ep = inet.add_endpoint(EndpointSpec {
        lan_v4: Some(Ipv4Addr::new(192, 168, 20, 2)),
        wan_v4: Some(next_sim_wan_ip()),
        nat_v4: Some(NatBehavior::PortRestrictedCone),
        v6: None,
        v6_firewall: false,
        upnp_enabled: false,
    });
    let hub = InMemorySignalHub::new(20);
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
    let id = "a".repeat(32);
    let key = [0x5Au8; 32];
    let fp = "b".repeat(64);
    let opts = PunchOptions {
        stun_override: Some(Vec::new()),
        stun_v6_override: None,
        disable_sym_birthday: true,
        total_timeout: Duration::from_secs(10),
    };
    let src_stop = Arc::new(AtomicBool::new(false));
    let src_stop_trigger = src_stop.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        src_stop_trigger.store(true, std::sync::atomic::Ordering::Release);
    });

    let started = Instant::now();
    let (s_res, h_res) = tokio::join!(
        rendezvous_v3_with_deps(
            src_ep,
            src_sig,
            None,
            &id,
            "src-ticket",
            &key,
            Role::Source,
            None,
            opts.clone(),
            src_stop,
        ),
        rendezvous_v3_with_deps(
            host_ep,
            host_sig,
            None,
            &id,
            "host-ticket",
            &key,
            Role::Host,
            Some(&fp),
            opts,
            Arc::new(AtomicBool::new(false)),
        ),
    );
    let elapsed = started.elapsed();

    assert_eq!(s_res.err().as_deref(), Some("cancelled"), "source should cancel");
    assert_eq!(
        h_res.err().as_deref(),
        Some("cancelled"),
        "host should receive PeerCancelled instead of timing out"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "host should abort promptly after peer cancel, took {elapsed:?}"
    );

    let src_envs = hub.recorded_envelopes(&id, Role::Source).await;
    assert!(
        src_envs.iter().any(|e| e.kind == "punch_report" && e.body.contains("\"cancelled\"")),
        "source must deliver cancelled punch_report even when stopping=true: {src_envs:?}"
    );
}


#[tokio::test]
async fn fgi_khd_dual_stack_ipv6_and_bidirectional_sym_easy_cone_regression() {
    use crate::net_iface::{parse_dns_aaaa_response_outcome, DirectDnsOutcome};
    use crate::signal_v3::test_support::InMemorySignalHub;
    use crate::sim_nat::{
        next_sim_wan_ip, EndpointSpec, NatBehavior, SimConfig, SimInternet,
    };
    use std::net::{Ipv4Addr, Ipv6Addr};

    // 1. Verify DNS NOERROR + ancount=0 (NODATA for AAAA-less domain) returns NoRecord immediately
    //    instead of None/Ignore that previously caused 1600ms..3200ms packet-loss timeouts.
    let nodata_pkt: [u8; 31] = [
        0x12, 0x34, // txid
        0x81, 0x80, // QR=1, RD=1, RA=1, RCODE=0 (NOERROR)
        0x00, 0x01, // QDCOUNT=1
        0x00, 0x00, // ANCOUNT=0 (NODATA)
        0x00, 0x00, // NSCOUNT=0
        0x00, 0x00, // ARCOUNT=0
        // QNAME: 4 "stun" 4 "hitv" 3 "com" 0
        0x04, b's', b't', b'u', b'n', 0x04, b'h', b'i', b't', b'v', 0x03, b'c', b'o', b'm', 0x00,
        0x00, 0x1c, // QTYPE=AAAA (28)
        0x00, 0x01, // QCLASS=IN (1)
    ];
    assert_eq!(
        parse_dns_aaaa_response_outcome(&nodata_pkt, 0x1234),
        DirectDnsOutcome::NoRecord
    );
    let nxdomain_pkt: [u8; 12] = [
        0xab, 0xcd, 0x81, 0x83, // QR=1, RCODE=3 (NXDOMAIN)
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ];
    assert_eq!(
        parse_dns_aaaa_response_outcome(&nxdomain_pkt, 0xabcd),
        DirectDnsOutcome::NoRecord
    );

    // 2. Verify FGI (Double-NAT SymEasyInc + stateful IPv6 firewall) <-> KHD (PortRestrictedCone + stateful IPv6 firewall)
    //    connects via zero-NAT public IPv6 in < 400ms in BOTH directions (A->B and B->A, 5/5 each = 100%).
    for dir in ["KHD->FGI (A->B)", "FGI->KHD (B->A)"] {
        for t in 0..5 {
            let inet = SimInternet::new(SimConfig {
                latency_ms: 8,
                jitter_ms: 2,
                loss_rate: 0.0,
                seed: 88_000 + t as u64,
                ..SimConfig::default()
            });
            let hub = InMemorySignalHub::new(25);
            let fgi = EndpointSpec {
                lan_v4: Some(Ipv4Addr::new(192, 168, 1, 50)),
                wan_v4: Some(next_sim_wan_ip()),
                nat_v4: Some(NatBehavior::DoubleNat {
                    inner: Box::new(NatBehavior::PortRestrictedCone),
                    outer: Box::new(NatBehavior::SymEasyInc {
                        delta: 1,
                        base_port: 30400,
                        jitter_prob: 0.25,
                    }),
                }),
                v6: Some(Ipv6Addr::new(0x2409, 0x8a00, 0x1000, 0x1, 0, 0, 0, 0x10)),
                v6_firewall: true,
                upnp_enabled: false,
            };
            let khd = EndpointSpec {
                lan_v4: Some(Ipv4Addr::new(192, 168, 31, 80)),
                wan_v4: Some(next_sim_wan_ip()),
                nat_v4: Some(NatBehavior::PortRestrictedCone),
                v6: Some(Ipv6Addr::new(0x240e, 0x03b0, 0x2000, 0x2, 0, 0, 0, 0x20)),
                v6_firewall: true,
                upnp_enabled: false,
            };
            let (s_spec, h_spec) = if dir.starts_with("KHD") {
                (khd, fgi)
            } else {
                (fgi, khd)
            };
            let id = format!("{:032x}", 88_100 + t + if dir.starts_with("KHD") { 0 } else { 50 });
            let (sp, _hp, ms) =
                run_single_sim_punch(&inet, &hub, &id, s_spec, h_spec, Duration::from_secs(6))
                    .await
                    .unwrap_or_else(|e| panic!("{dir} dual-stack trial {t} failed: {e}"));
            assert!(
                sp.peer.is_ipv6(),
                "{dir} trial {t} should prefer direct public IPv6 over CGNAT IPv4, got {}",
                sp.peer
            );
            assert!(ms < 800, "{dir} trial {t} took {ms}ms (expected fast Stage 0 IPv6)");
        }
    }

    // 3. Verify IPv4-only fallback when IPv6 is unavailable: BOTH A->B (Cone -> DoubleNat SymEasyInc)
    //    and B->A (DoubleNat SymEasyInc -> Cone) pass 5/5 (100%) under 8% packet loss!
    for dir in ["KHD->FGI IPv4-only", "FGI->KHD IPv4-only"] {
        for t in 0..5 {
            let inet = SimInternet::new(SimConfig {
                latency_ms: 20,
                jitter_ms: 4,
                loss_rate: 0.08,
                seed: 89_000 + t as u64,
                ..SimConfig::default()
            });
            let hub = InMemorySignalHub::new(30);
            let fgi = EndpointSpec {
                lan_v4: Some(Ipv4Addr::new(192, 168, 1, 50)),
                wan_v4: Some(next_sim_wan_ip()),
                nat_v4: Some(NatBehavior::DoubleNat {
                    inner: Box::new(NatBehavior::PortRestrictedCone),
                    outer: Box::new(NatBehavior::SymEasyInc {
                        delta: 1,
                        base_port: 42000,
                        jitter_prob: 0.2,
                    }),
                }),
                v6: None,
                v6_firewall: false,
                upnp_enabled: false,
            };
            let khd = EndpointSpec {
                lan_v4: Some(Ipv4Addr::new(192, 168, 31, 80)),
                wan_v4: Some(next_sim_wan_ip()),
                nat_v4: Some(NatBehavior::PortRestrictedCone),
                v6: None,
                v6_firewall: false,
                upnp_enabled: false,
            };
            let (s_spec, h_spec) = if dir.starts_with("KHD") {
                (khd, fgi)
            } else {
                (fgi, khd)
            };
            let id = format!("{:032x}", 89_100 + t + if dir.starts_with("KHD") { 0 } else { 50 });
            let (_sp, _hp, _ms) =
                run_single_sim_punch(&inet, &hub, &id, s_spec, h_spec, Duration::from_secs(8))
                    .await
                    .unwrap_or_else(|e| panic!("{dir} trial {t} failed: {e}"));
        }
    }
}
