use super::*;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{SocketAddr, SocketAddrV4};

fn fixture_host(directory: &std::path::Path, port: u16) -> Host {
    let identity = Identity::open_or_create(directory).unwrap();
    let catalog = app_catalog::Catalog::open(directory, directory.into(), false).unwrap();
    let bind = Bind::development("127.0.0.1").unwrap();
    let sessions = (0..8)
        .find_map(|_| {
            let rtsp = bind.tcp(0).unwrap();
            let port = rtsp.local_addr().unwrap().port();
            drop(rtsp);
            session::Sessions::new(
                bind,
                port - 21,
                None,
                catalog.fec_percentage,
                catalog.ping_timeout,
                catalog.input,
                diagnostics::Diagnostics::default(),
            )
            .ok()
        })
        .unwrap();
    Host {
        catalog,
        identity,
        sessions,
        name: "Connection limit fixture".into(),
        port,
        connections: AtomicUsize::new(0),
        peers: peer_limit::PeerLimiter::new(MAX_CONNECTIONS_PER_PEER),
        gate: None,
        upnp: Vec::new(),
        discovery: Mutex::new(None),
        advertised_encoder: Mutex::default(),
        owned_vdd: None,
    }
}

fn connect_from(source: Ipv4Addr, target: SocketAddr) -> io::Result<TcpStream> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    socket.bind(&SocketAddr::V4(SocketAddrV4::new(source, 0)).into())?;
    socket.connect(&target.into())?;
    Ok(socket.into())
}

fn serverinfo_from(source: Ipv4Addr, target: SocketAddr) -> io::Result<String> {
    let mut connection = connect_from(source, target)?;
    connection.set_read_timeout(Some(Duration::from_secs(20)))?;
    connection.write_all(b"GET /serverinfo HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
    let mut reply = String::new();
    connection.read_to_string(&mut reply)?;
    Ok(reply)
}

/// Replays the Round 26 lock-out: one peer opens more half-open sockets than the
/// global cap and sends a single byte on each. Other peers must keep working, and
/// the attacker's idle sockets must be evicted by the short pre-header timeout.
#[test]
fn one_peer_with_half_open_sockets_cannot_lock_out_other_peers() {
    let profile = tempfile::tempdir().unwrap();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let target = listener.local_addr().unwrap();
    let host = Arc::new(fixture_host(profile.path(), target.port()));
    let server = host.clone();
    thread::spawn(move || listen(server, listener, false));

    let attacker = Ipv4Addr::new(127, 0, 0, 1);
    let legit = Ipv4Addr::new(127, 0, 0, 2);
    let mut held = Vec::new();
    for _ in 0..MAX_CONNECTIONS + 8 {
        // Sockets beyond the peer budget are closed by the Host as soon as they are accepted.
        if let Ok(mut socket) = connect_from(attacker, target) {
            let _ = socket.write_all(b"G");
            held.push(socket);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while host.connections.load(Ordering::Relaxed) < MAX_CONNECTIONS_PER_PEER
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        host.connections.load(Ordering::Relaxed),
        MAX_CONNECTIONS_PER_PEER,
        "a single peer must be capped at its own budget"
    );

    let started = Instant::now();
    let reply = serverinfo_from(legit, target).expect("another peer must still be served");
    assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
    assert!(reply.contains("<uniqueid>"), "{reply}");
    eprintln!("other-peer /serverinfo under attack: {:?}", started.elapsed());

    // The attacker's one-byte sockets are dropped after the idle timeout.
    let started = Instant::now();
    while host.connections.load(Ordering::Relaxed) > 0
        && started.elapsed() < Duration::from_secs(PRE_HEADER_IDLE_SECS + 3)
    {
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(host.connections.load(Ordering::Relaxed), 0);
    assert!(started.elapsed() < Duration::from_secs(PRE_HEADER_IDLE_SECS + 3));
    eprintln!("attacker slots released after {:?}", started.elapsed());
    drop(held);

    let reply = serverinfo_from(attacker, target).expect("the peer recovers after eviction");
    assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
}
