pub(super) fn replay() {
    let args: Vec<_> = std::env::args().collect();
    assert_eq!(args.len(), 7);
    let media = if args[1] == "audio" {
        Traffic::Audio
    } else {
        Traffic::Video
    };
    let port = args[4].parse().unwrap();
    let ip: std::net::IpAddr = args[2].parse().unwrap();
    let peer = match ip {
        std::net::IpAddr::V4(ip) => SocketAddr::new(ip.into(), port),
        std::net::IpAddr::V6(ip) => {
            std::net::SocketAddrV6::new(ip, port, 0, args[3].parse().unwrap()).into()
        }
    };
    if args[6] == "system" {
        let socket = UdpSocket::bind(if ip.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).unwrap();
        socket.send_to(b"before\n", peer).unwrap();
        let active = Flow::enable(&socket, peer, media, args[5] == "1");
        println!("active={}", u8::from(active.is_some()));
        socket.send_to(b"during\n", peer).unwrap();
        drop(active);
        socket.send_to(b"after\n", peer).unwrap();
        assert!(socket.peer_addr().is_err());
        return;
    }
    let socket = UdpSocket::bind(if ip.is_ipv4() {
        "127.0.0.1:0"
    } else {
        "[::1]:0"
    })
    .unwrap();
    std::env::set_var("PIULINK_QWAVE_FIXTURE", &args[6]);
    let active = if args[5] == "0" {
        Flow::enable(&socket, peer, media, false)
    } else {
        // Only the fixture substitutes the library. The loader in the Host
        // selects the system DLL by absolute search policy.
        let dll =
            unsafe { LoadLibraryExW(windows_sys::w!(".\\fixture-qwave.dll"), ptr::null_mut(), 0) };
        assert!(!dll.is_null());
        Qwave::from_library(Library(dll))
            .and_then(|api| Flow::register(&socket, peer, media, api))
            .ok()
    };
    println!("active={}", u8::from(active.is_some()));
    drop(active);
    assert!(socket.peer_addr().is_err());
}
