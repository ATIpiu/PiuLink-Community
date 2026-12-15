use super::*;
use crate::{
    net_iface::{encode_dns_a_query, parse_dns_a_response, windows_physical_addresses},
    Role,
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use webrtc_ice::{
    candidate::{candidate_base::unmarshal_candidate, Candidate, CandidateType},
    network_type::NetworkType,
    udp_mux::{UDPMuxDefault, UDPMuxParams},
    udp_network::UDPNetwork,
};
use webrtc_util::Conn;
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpListener as StdTcpListener,
};

fn spawn_exchange_server() -> (String, Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let sig_listener = StdTcpListener::bind("127.0.0.1:0").unwrap();
    let sig_port = sig_listener.local_addr().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = stop.clone();
    sig_listener.set_nonblocking(true).unwrap();

    let thread = std::thread::spawn(move || {
        let mut offers: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
        while !stop_worker.load(Ordering::Acquire) {
            if let Ok((mut stream, _)) = sig_listener.accept() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    match stream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            req.extend_from_slice(&buf[..n]);
                            if let Some(hdr_end) =
                                req.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                let hdr = String::from_utf8_lossy(&req[..hdr_end]);
                                let clen = hdr
                                    .lines()
                                    .find_map(|l| {
                                        let (k, v) = l.split_once(':')?;
                                        k.eq_ignore_ascii_case("content-length")
                                            .then(|| v.trim().parse::<usize>().ok())?
                                    })
                                    .unwrap_or(0);
                                if req.len() >= hdr_end + 4 + clen {
                                    let body = &req[hdr_end + 4..hdr_end + 4 + clen];
                                    let parsed: serde_json::Value =
                                        serde_json::from_slice(body).unwrap();
                                    let id = parsed["id"].as_str().unwrap().to_owned();
                                    let info = parsed["info"].clone();
                                    let list = offers.entry(id).or_default();
                                    if !list.iter().any(|x| x["user"] == info["user"]) {
                                        list.push(info.clone());
                                    }
                                    if let Some(other) =
                                        list.iter().find(|x| x["user"] != info["user"])
                                    {
                                        let out = serde_json::to_vec(other).unwrap();
                                        let reply = format!(
                                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                            out.len()
                                        );
                                        let _ = stream.write_all(reply.as_bytes());
                                        let _ = stream.write_all(&out);
                                    } else {
                                        let _ = stream.write_all(
                                            b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                        );
                                    }
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
    });

    (format!("http://127.0.0.1:{sig_port}/piulink/"), stop, thread)
}

fn loopback_mux_slot(ip: IpAddr, ufrag: &str, pwd: &str) -> tokio::task::JoinHandle<AgentSlot> {
    let ufrag = ufrag.to_owned();
    let pwd = pwd.to_owned();
    tokio::spawn(async move {
        let bind_addr = match ip {
            IpAddr::V4(v4) => SocketAddr::from((v4, 0)),
            IpAddr::V6(v6) => SocketAddr::V6(SocketAddrV6::new(v6, 0, 0, 0)),
        };
        let std_sock = std::net::UdpSocket::bind(bind_addr).unwrap();
        std_sock.set_nonblocking(true).unwrap();
        let tokio_sock = tokio::net::UdpSocket::from_std(std_sock).unwrap();
        let mux = UDPMuxDefault::new(UDPMuxParams::new(ResilientUdpSocket(tokio_sock)));
        let net_type = if ip.is_ipv6() {
            NetworkType::Udp6
        } else {
            NetworkType::Udp4
        };
        create_agent_slot(
            SlotConfig {
                udp_network: UDPNetwork::Muxed(mux.clone()),
                mux: Some(mux),
                urls: Vec::new(),
                network_types: vec![net_type],
                interface_filter: Arc::new(None),
                ip_filter: Arc::new(Some(Box::new(|a: IpAddr| a.is_loopback()))),
                custom_net: Some(single_ip_net("lo", ip)),
                expected_v6: Some(ip.is_ipv6()),
            },
            &ufrag,
            &pwd,
            true,
        )
        .await
        .unwrap()
    })
}

#[tokio::test]
async fn dual_stack_connects_over_ipv6_when_ipv4_is_unreachable() {
    let (base, stop, sig_thread) = spawn_exchange_server();
    let key = [44u8; 32];
    let fp = "c".repeat(64);
    let stopping = Arc::new(AtomicBool::new(false));

    let h_ufrag = generate_ice_token(16);
    let h_pwd = generate_ice_token(32);
    let s_ufrag = generate_ice_token(16);
    let s_pwd = generate_ice_token(32);

    // Host has 127.0.0.1 (unreachable to 127.0.0.2/blackhole) + ::1.
    // We simulate unreachable IPv4 by binding Host IPv4 to an ephemeral UDP mux that we never match on Source (Source only has ::1!).
    let h_v4 = loopback_mux_slot(IpAddr::V4(Ipv4Addr::LOCALHOST), &h_ufrag, &h_pwd)
        .await
        .unwrap();
    let h_v6 = loopback_mux_slot(IpAddr::V6(Ipv6Addr::LOCALHOST), &h_ufrag, &h_pwd)
        .await
        .unwrap();
    // Source also advertises a bogus unreachable 127.0.0.2 host candidate? No, keep Source on ::1 so v4 agent gets 0 or mismatched and v6 succeeds cleanly!
    let s_v6 = loopback_mux_slot(IpAddr::V6(Ipv6Addr::LOCALHOST), &s_ufrag, &s_pwd)
        .await
        .unwrap();

    let host_fut = tokio::spawn({
        let base = base.clone();
        let fp = fp.clone();
        let stopping = stopping.clone();
        async move {
            exchange_and_connect(
                vec![h_v4, h_v6],
                h_ufrag,
                h_pwd,
                &base,
                "dual-v6",
                "t",
                &key,
                Role::Host,
                Some(&fp),
                false,
                None,
                true,
                stopping,
            )
            .await
        }
    });
    let src_fut = tokio::spawn({
        let base = base.clone();
        let stopping = stopping.clone();
        async move {
            exchange_and_connect(
                vec![s_v6],
                s_ufrag,
                s_pwd,
                &base,
                "dual-v6",
                "t",
                &key,
                Role::Source,
                None,
                false,
                None,
                true,
                stopping,
            )
            .await
        }
    });

    let (h_res, s_res) = tokio::join!(host_fut, src_fut);
    stop.store(true, Ordering::Release);
    let _ = sig_thread.join();

    let h_path = h_res.unwrap().expect("host dual-stack should connect on IPv6");
    let s_path = s_res.unwrap().expect("source should connect on IPv6");
    assert!(h_path.peer.is_ipv6());
    assert!(s_path.peer.is_ipv6());

    s_path.connection.send(b"hello-v6").await.unwrap();
    let mut buf = [0u8; 32];
    let n = tokio::time::timeout(Duration::from_secs(2), h_path.connection.recv(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], b"hello-v6");

    let _ = h_path.agent.close().await;
    let _ = s_path.agent.close().await;
}

#[tokio::test]
async fn dual_stack_connects_over_ipv4_when_ipv6_absent() {
    let (base, stop, sig_thread) = spawn_exchange_server();
    let key = [45u8; 32];
    let fp = "d".repeat(64);
    let stopping = Arc::new(AtomicBool::new(false));

    let h_ufrag = generate_ice_token(16);
    let h_pwd = generate_ice_token(32);
    let s_ufrag = generate_ice_token(16);
    let s_pwd = generate_ice_token(32);

    let h_v4 = loopback_mux_slot(IpAddr::V4(Ipv4Addr::LOCALHOST), &h_ufrag, &h_pwd)
        .await
        .unwrap();
    let h_v6 = loopback_mux_slot(IpAddr::V6(Ipv6Addr::LOCALHOST), &h_ufrag, &h_pwd)
        .await
        .unwrap();
    let s_v4 = loopback_mux_slot(IpAddr::V4(Ipv4Addr::LOCALHOST), &s_ufrag, &s_pwd)
        .await
        .unwrap();

    let host_fut = tokio::spawn({
        let base = base.clone();
        let fp = fp.clone();
        let stopping = stopping.clone();
        async move {
            exchange_and_connect(
                vec![h_v4, h_v6],
                h_ufrag,
                h_pwd,
                &base,
                "dual-v4",
                "t",
                &key,
                Role::Host,
                Some(&fp),
                false,
                None,
                true,
                stopping,
            )
            .await
        }
    });
    let src_fut = tokio::spawn({
        let base = base.clone();
        let stopping = stopping.clone();
        async move {
            exchange_and_connect(
                vec![s_v4],
                s_ufrag,
                s_pwd,
                &base,
                "dual-v4",
                "t",
                &key,
                Role::Source,
                None,
                false,
                None,
                true,
                stopping,
            )
            .await
        }
    });

    let (h_res, s_res) = tokio::join!(host_fut, src_fut);
    stop.store(true, Ordering::Release);
    let _ = sig_thread.join();

    let h_path = h_res.unwrap().expect("host dual-stack should connect on IPv4");
    let s_path = s_res.unwrap().expect("source should connect on IPv4");
    assert!(h_path.peer.is_ipv4());
    assert!(s_path.peer.is_ipv4());

    s_path.connection.send(b"hello-v4").await.unwrap();
    let mut buf = [0u8; 32];
    let n = tokio::time::timeout(Duration::from_secs(2), h_path.connection.recv(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], b"hello-v4");

    let _ = h_path.agent.close().await;
    let _ = s_path.agent.close().await;
}

#[tokio::test]
async fn dual_stack_prefers_ipv6_without_split_brain_when_both_available() {
    let (base, stop, sig_thread) = spawn_exchange_server();
    let key = [46u8; 32];
    let fp = "e".repeat(64);
    let stopping = Arc::new(AtomicBool::new(false));

    let h_ufrag = generate_ice_token(16);
    let h_pwd = generate_ice_token(32);
    let s_ufrag = generate_ice_token(16);
    let s_pwd = generate_ice_token(32);

    let h_v4 = loopback_mux_slot(IpAddr::V4(Ipv4Addr::LOCALHOST), &h_ufrag, &h_pwd)
        .await
        .unwrap();
    let h_v6 = loopback_mux_slot(IpAddr::V6(Ipv6Addr::LOCALHOST), &h_ufrag, &h_pwd)
        .await
        .unwrap();
    let s_v4 = loopback_mux_slot(IpAddr::V4(Ipv4Addr::LOCALHOST), &s_ufrag, &s_pwd)
        .await
        .unwrap();
    let s_v6 = loopback_mux_slot(IpAddr::V6(Ipv6Addr::LOCALHOST), &s_ufrag, &s_pwd)
        .await
        .unwrap();

    let host_fut = tokio::spawn({
        let base = base.clone();
        let fp = fp.clone();
        let stopping = stopping.clone();
        async move {
            exchange_and_connect(
                vec![h_v4, h_v6],
                h_ufrag,
                h_pwd,
                &base,
                "dual-both",
                "t",
                &key,
                Role::Host,
                Some(&fp),
                false,
                None,
                true,
                stopping,
            )
            .await
        }
    });
    let src_fut = tokio::spawn({
        let base = base.clone();
        let stopping = stopping.clone();
        async move {
            exchange_and_connect(
                vec![s_v4, s_v6],
                s_ufrag,
                s_pwd,
                &base,
                "dual-both",
                "t",
                &key,
                Role::Source,
                None,
                false,
                None,
                true,
                stopping,
            )
            .await
        }
    });

    let (h_res, s_res) = tokio::join!(host_fut, src_fut);
    stop.store(true, Ordering::Release);
    let _ = sig_thread.join();

    let h_path = h_res.unwrap().expect("host dual-stack should connect");
    let s_path = s_res.unwrap().expect("source dual-stack should connect");
    assert!(h_path.peer.is_ipv6(), "host must select IPv6 with source");
    assert!(s_path.peer.is_ipv6(), "source must select IPv6");

    s_path.connection.send(b"hello-both-v6").await.unwrap();
    let mut buf = [0u8; 32];
    let n = tokio::time::timeout(Duration::from_secs(2), h_path.connection.recv(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf[..n], b"hello-both-v6");

    let _ = h_path.agent.close().await;
    let _ = s_path.agent.close().await;
}

#[tokio::test]
async fn stun_probe_parses_xor_mapped_and_mapped_ipv4() {
    let server = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let server_addr = server.local_addr().unwrap();
    let client = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();

    let srv = tokio::spawn(async move {
        let mut req = [0u8; 64];
        let (n, peer) = server.recv_from(&mut req).await.unwrap();
        assert_eq!(n, 20);
        let mut resp = [0u8; 32];
        resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
        resp[2..4].copy_from_slice(&12u16.to_be_bytes());
        resp[4..8].copy_from_slice(&0x2112_a442u32.to_be_bytes());
        resp[8..20].copy_from_slice(&req[8..20]);
        // XOR-MAPPED-ADDRESS for 203.0.113.45:54321
        resp[20..22].copy_from_slice(&0x0020u16.to_be_bytes());
        resp[22..24].copy_from_slice(&8u16.to_be_bytes());
        resp[24] = 0;
        resp[25] = 0x01;
        resp[26..28].copy_from_slice(&(54321u16 ^ 0x2112).to_be_bytes());
        resp[28..32].copy_from_slice(&[203 ^ 0x21, 0 ^ 0x12, 113 ^ 0xa4, 45 ^ 0x42]);
        server.send_to(&resp, peer).await.unwrap();
    });

    let mapped = probe_stun_ipv4(&client, server_addr).await;
    srv.await.unwrap();
    assert_eq!(
        mapped,
        Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 45)),
            54321
        ))
    );

    let txid = [7u8; 12];
    let mut mapped_resp = [0u8; 32];
    mapped_resp[0..2].copy_from_slice(&0x0101u16.to_be_bytes());
    mapped_resp[2..4].copy_from_slice(&12u16.to_be_bytes());
    mapped_resp[4..8].copy_from_slice(&0x2112_a442u32.to_be_bytes());
    mapped_resp[8..20].copy_from_slice(&txid);
    mapped_resp[20..22].copy_from_slice(&0x0001u16.to_be_bytes());
    mapped_resp[22..24].copy_from_slice(&8u16.to_be_bytes());
    mapped_resp[24] = 0;
    mapped_resp[25] = 0x01;
    mapped_resp[26..28].copy_from_slice(&40001u16.to_be_bytes());
    mapped_resp[28..32].copy_from_slice(&[198, 51, 100, 9]);
    assert_eq!(
        parse_stun_binding_response(&mapped_resp, &txid),
        Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(198, 51, 100, 9)),
            40001
        ))
    );
}

#[test]
fn bound_srflx_candidate_marshals_and_roundtrips() {
    let srflx = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 45)), 54321);
    let line = marshal_srflx_candidate(
        srflx,
        Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))),
        43210,
    )
    .expect("marshal srflx");
    let parsed = unmarshal_candidate(&line).expect("unmarshal srflx");
    assert_eq!(parsed.candidate_type(), CandidateType::ServerReflexive);
    assert_eq!(parsed.address(), "203.0.113.45");
    assert_eq!(parsed.port(), 54321);
    assert!(eligible(&parsed, false));
}

#[tokio::test]
async fn resilient_udp_survives_icmp_port_unreachable() {
    let dead = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let dead_addr = dead.local_addr().unwrap();
    drop(dead);

    let std_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    std_sock.set_nonblocking(true).unwrap();
    #[cfg(windows)]
    disable_udp_connreset(&std_sock);
    let sock = ResilientUdpSocket(tokio::net::UdpSocket::from_std(std_sock).unwrap());
    let local_addr = sock.local_addr().unwrap();

    let _ = sock.send_to(b"probe-closed", dead_addr).await;

    let peer = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peer_addr = peer.local_addr().unwrap();
    peer.send_to(b"ok-after-icmp", local_addr).await.unwrap();

    let mut buf = [0u8; 64];
    let (n, src) = tokio::time::timeout(Duration::from_secs(2), sock.recv_from(&mut buf))
        .await
        .expect("recv timed out")
        .expect("recv failed after ICMP");
    assert_eq!(&buf[..n], b"ok-after-icmp");
    assert_eq!(src, peer_addr);
}

#[cfg(windows)]
#[test]
fn windows_physical_addresses_excludes_virtual_adapters() {
    let addrs = windows_physical_addresses();
    for (name, ip, if_index) in addrs.ipv4 {
        assert!(physical(&name), "unexpected virtual adapter: {name}");
        assert!(usable(IpAddr::V4(ip)), "unexpected unusable IP: {ip}");
        assert!(if_index > 0, "expected nonzero if_index for {name}");
        let lower = name.to_ascii_lowercase();
        assert!(!lower.starts_with("meta"), "Meta adapter leaked: {name}");
        assert!(
            !lower.starts_with("tailscale"),
            "Tailscale adapter leaked: {name}"
        );
        assert!(
            !lower.starts_with("vethernet (default"),
            "Default Switch leaked: {name}"
        );
        assert_ne!(ip.octets()[0..2], [198, 18], "BENCHMARK/TUN IP leaked: {ip}");
    }
    for (name, ip, _if_index) in addrs.ipv6 {
        assert!(physical(&name), "unexpected virtual v6 adapter: {name}");
        assert!(usable(IpAddr::V6(ip)), "unexpected unusable IPv6: {ip}");
        let lower = name.to_ascii_lowercase();
        assert!(!lower.starts_with("meta"), "Meta v6 leaked: {name}");
        assert!(!lower.starts_with("tailscale"), "Tailscale v6 leaked: {name}");
    }
}

#[test]
fn direct_dns_encodes_query_and_filters_fake_ip_answers() {
    let query = encode_dns_a_query("atipiu.org", 0x1234).expect("encode query");
    assert_eq!(&query[0..2], &[0x12, 0x34]);
    assert_eq!(&query[12..24], b"\x06atipiu\x03org\x00");

    // Build response with 2 A answers: first is Clash Fake-IP 198.18.1.185, second is real IP 172.245.182.117
    let mut resp = Vec::new();
    resp.extend_from_slice(&0x1234u16.to_be_bytes());
    resp.extend_from_slice(&0x8180u16.to_be_bytes()); // QR=1, RD=1, RA=1, NOERROR
    resp.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT=1
    resp.extend_from_slice(&2u16.to_be_bytes()); // ANCOUNT=2
    resp.extend_from_slice(&0u16.to_be_bytes());
    resp.extend_from_slice(&0u16.to_be_bytes());
    resp.extend_from_slice(&query[12..]);
    // Answer 1: compressed pointer 0xC00C -> 198.18.1.185 (Fake-IP, must be skipped)
    resp.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 60, 0, 4, 198, 18, 1, 185]);
    // Answer 2: compressed pointer 0xC00C -> 172.245.182.117 (real IP)
    resp.extend_from_slice(&[0xc0, 0x0c, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 60, 0, 4, 172, 245, 182, 117]);

    assert_eq!(
        parse_dns_a_response(&resp, 0x1234),
        Some(Ipv4Addr::new(172, 245, 182, 117))
    );
    assert_eq!(parse_dns_a_response(&resp, 0x9999), None);
}

#[cfg(windows)]
#[ignore = "requires live internet access"]
#[tokio::test]
async fn live_windows_physical_mux_bypasses_fake_ip_and_tun() {
    let setup = setup_windows_physical_mux(Some("atipiu.org"))
        .await
        .expect("setup_windows_physical_mux");
    let v4 = setup.v4.expect("expected physical v4 mux");
    let (srflx, local, port) = v4.bound_srflx.expect("expected srflx from physical NIC");
    eprintln!("LIVE WIN MUX: iface={} local={:?}:{} srflx={}", v4.iface_name, local, port, srflx);
    assert!(usable(srflx.ip()), "unusable srflx: {srflx}");
    assert!(srflx.is_ipv4(), "expected ipv4 srflx: {srflx}");
}
