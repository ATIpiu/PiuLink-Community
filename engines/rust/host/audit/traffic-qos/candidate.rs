use std::{net::SocketAddrV6, os::windows::io::FromRawSocket, time::Duration};
use windows_sys::Win32::Networking::WinSock::{
    bind, setsockopt, socket, INVALID_SOCKET, IPPROTO_IPV6, IPPROTO_UDP, IPV6_V6ONLY, SOCK_DGRAM,
};

fn mode_socket(ipv6_only: bool) -> UdpSocket {
    // Initialize Winsock through std before creating a socket that needs a pre-bind option.
    let _startup = UdpSocket::bind("127.0.0.1:0").unwrap();
    let raw = unsafe { socket(AF_INET6.into(), SOCK_DGRAM, IPPROTO_UDP) };
    assert_ne!(raw, INVALID_SOCKET);
    let socket = unsafe { UdpSocket::from_raw_socket(raw as _) };
    let flag = u32::from(ipv6_only);
    assert_eq!(
        unsafe {
            setsockopt(
                raw,
                IPPROTO_IPV6,
                IPV6_V6ONLY,
                ptr::from_ref(&flag).cast(),
                size_of::<u32>() as i32,
            )
        },
        0
    );
    let local = SOCKADDR_IN6 {
        sin6_family: AF_INET6,
        ..Default::default()
    };
    assert_eq!(
        unsafe {
            bind(
                raw,
                ptr::from_ref(&local).cast(),
                size_of::<SOCKADDR_IN6>() as i32,
            )
        },
        0
    );
    socket
}

fn fixture_qwave() -> io::Result<Qwave> {
    // Only the fixture substitutes the library. The loader in the Host
    // selects the system DLL by absolute search policy.
    let dll =
        unsafe { LoadLibraryExW(windows_sys::w!(".\\fixture-qwave.dll"), ptr::null_mut(), 0) };
    assert!(!dll.is_null());
    Qwave::from_library(Library(dll))
}

fn mapped_addr(addr: SocketAddr) -> SocketAddr {
    let SocketAddr::V4(addr) = addr else {
        panic!("expected an IPv4 endpoint")
    };
    SocketAddrV6::new(addr.ip().to_ipv6_mapped(), addr.port(), 0, 0).into()
}

fn check_mapped_recovery(media: Traffic) {
    for stage in ["none", "add", "system"] {
        let socket = mode_socket(false);
        let port = socket.local_addr().unwrap().port();
        let peers = [
            UdpSocket::bind("127.0.0.1:0").unwrap(),
            UdpSocket::bind("127.0.0.1:0").unwrap(),
        ];
        let timeout = Some(Duration::from_secs(2));
        socket.set_read_timeout(timeout).unwrap();
        let target = mapped_addr(peers[0].local_addr().unwrap());
        let flow = if stage == "system" {
            Flow::enable(&socket, target, media, true)
        } else {
            std::env::set_var("PIULINK_QWAVE_FIXTURE", stage);
            let result = Flow::register(&socket, target, media, fixture_qwave().unwrap());
            assert_eq!(result.is_ok(), stage == "none");
            if let Err(error) = &result {
                assert_eq!(error.raw_os_error(), Some(50)); // ERROR_NOT_SUPPORTED
            }
            result.ok()
        };
        assert_eq!(socket.peer_addr().unwrap_err().raw_os_error(), Some(10057)); // WSAENOTCONN
        assert_eq!(socket.local_addr().unwrap().port(), port);
        for client in &peers {
            let client_addr = client.local_addr().unwrap();
            client.set_read_timeout(timeout).unwrap();
            let mut buf = [0; 16];
            socket.send_to(b"out", mapped_addr(client_addr)).unwrap();
            let (len, from) = client.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..len], b"out");
            assert_eq!(from.port(), port);
            client.send_to(b"in", from).unwrap();
            let (len, from) = socket.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..len], b"in");
            assert_eq!(from, mapped_addr(client_addr));
        }
        println!(
            "mapped recovery {stage} active={} peers=2",
            u8::from(flow.is_some())
        );
    }

    let socket = mode_socket(false);
    let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
    let other = UdpSocket::bind("127.0.0.1:0").unwrap();
    let connected = mapped_addr(peer.local_addr().unwrap());
    socket.connect(connected).unwrap();
    std::env::set_var("PIULINK_QWAVE_FIXTURE", "none");
    for target in [connected, mapped_addr(other.local_addr().unwrap())] {
        let _flow = Flow::register(&socket, target, media, fixture_qwave().unwrap()).unwrap();
        assert_eq!(socket.peer_addr().unwrap(), connected);
    }
    println!("mapped preconnected peer preserved");
}

pub(super) fn replay() {
    let args: Vec<_> = std::env::args().collect();
    assert_eq!(args.len(), 7);
    let media = if args[1] == "audio" {
        Traffic::Audio
    } else {
        Traffic::Video
    };
    if args[6] == "recovery" {
        check_mapped_recovery(media);
        return;
    }
    let port = args[4].parse().unwrap();
    let ip: std::net::IpAddr = args[2].parse().unwrap();
    let peer = match ip {
        std::net::IpAddr::V4(ip) => SocketAddr::new(ip.into(), port),
        std::net::IpAddr::V6(ip) => {
            std::net::SocketAddrV6::new(ip, port, 0, args[3].parse().unwrap()).into()
        }
    };
    let mapped = matches!(ip, std::net::IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some());
    if args[6] == "system" {
        let socket = if mapped {
            mode_socket(false)
        } else {
            UdpSocket::bind(if ip.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).unwrap()
        };
        socket.send_to(b"before\n", peer).unwrap();
        let active = Flow::enable(&socket, peer, media, args[5] == "1");
        println!("active={}", u8::from(active.is_some()));
        socket.send_to(b"during\n", peer).unwrap();
        drop(active);
        socket.send_to(b"after\n", peer).unwrap();
        assert!(socket.peer_addr().is_err());
        return;
    }
    let socket = if mapped {
        mode_socket(args[6] == "connect")
    } else {
        UdpSocket::bind(if ip.is_ipv4() {
            "127.0.0.1:0"
        } else {
            "[::1]:0"
        })
        .unwrap()
    };
    std::env::set_var("PIULINK_QWAVE_FIXTURE", &args[6]);
    let active = if args[5] == "0" {
        Flow::enable(&socket, peer, media, false)
    } else {
        fixture_qwave()
            .and_then(|api| Flow::register(&socket, peer, media, api))
            .ok()
    };
    if mapped {
        assert_eq!(socket.peer_addr().unwrap_err().raw_os_error(), Some(10057));
        println!("connectionless=1");
    }
    println!("active={}", u8::from(active.is_some()));
    drop(active);
    assert!(socket.peer_addr().is_err());
}
