use crate::app::runtime::{
    is_valid_configured_port, next_connection, parse_configured_port, rewrite_host_conf_port_text,
};
use crate::identity::Identity;
use crate::{
    admin_browse, bootstrap, identity, media_crypto, parse_http_content_length, ConnectionGuard,
    DeadlineStream,
};
use rustls::ServerConnection;
use std::hint::black_box;
use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::thread;
use std::time::{Duration, Instant};

#[test]
fn listener_continues_after_a_client_disconnects_before_accept() {
    let mut accepts = [
        Err(io::Error::from(io::ErrorKind::ConnectionReset)),
        Err(io::Error::from(io::ErrorKind::ConnectionAborted)),
        Ok(3),
        Err(io::Error::from(io::ErrorKind::PermissionDenied)),
    ].into_iter();
    assert_eq!(next_connection(&mut accepts).unwrap(), Some(3));
    assert_eq!(next_connection(&mut accepts).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

fn median_us(loops: usize, mut f: impl FnMut()) -> f64 {
    for _ in 0..(loops / 4).max(1) {
        f();
    }
    let mut samples = Vec::with_capacity(7);
    for _ in 0..7 {
        let t0 = Instant::now();
        for _ in 0..loops {
            f();
        }
        samples.push(t0.elapsed().as_nanos() as f64 / 1000.0 / loops as f64);
    }
    samples.sort_by(f64::total_cmp);
    samples[3]
}

#[test]
#[ignore = "benchmark"]
fn engine_hotpath_benchmarks() {
    // 1. Control AES-128-GCM seal + open (36-byte mouse motion packet)
    let key = [0x42u8; 16];
    let mut wire = [0u8; 36];
    wire[24..28].copy_from_slice(&[0x06, 0x02, 8, 0]);
    let mut seq = 1u32;
    let ctrl_us = median_us(20_000, || {
        wire[24..28].copy_from_slice(&[0x06, 0x02, 8, 0]);
        assert!(media_crypto::control(black_box(&key), false, true, seq, &mut wire));
        assert!(media_crypto::control(black_box(&key), false, false, 0, &mut wire));
        seq = seq.wrapping_add(1);
    });
    println!("BENCH control-aes128gcm-roundtrip-36B: {:.3} us", ctrl_us);

    // 2. Audio AES-128-CBC PKCS#7 seal + open (256-byte Opus packet)
    let iv = [0x24u8; 16];
    let opus_in = [0x7au8; 256];
    let mut opus_enc = [0u8; 272];
    let mut opus_dec = [0u8; 272];
    let opus_us = median_us(10_000, || unsafe {
        let n = media_crypto::pl_opus_crypt(
            black_box(key.as_ptr()),
            16,
            iv.as_ptr(),
            true,
            opus_in.as_ptr(),
            opus_in.len(),
            opus_enc.as_mut_ptr(),
            opus_enc.len(),
        );
        assert_eq!(n, 272);
        let m = media_crypto::pl_opus_crypt(
            black_box(key.as_ptr()),
            16,
            iv.as_ptr(),
            false,
            opus_enc.as_ptr(),
            n as usize,
            opus_dec.as_mut_ptr(),
            opus_dec.len(),
        );
        assert_eq!(m, 256);
    });
    println!("BENCH audio-cbc-roundtrip-256B: {:.3} us", opus_us);

    // 3. Identity::tls() + 2x Identity::authorized() per HTTPS request
    let dir = tempfile::tempdir().unwrap();
    let (cert_pem, key_pem) = bootstrap::windows::new_identity().unwrap();
    std::fs::write(dir.path().join("host.pem"), &cert_pem).unwrap();
    std::fs::write(dir.path().join("host-key.pem"), key_pem.as_bytes()).unwrap();
    let id = Identity::open(dir.path()).unwrap();
    let (client_pem, _) = bootstrap::windows::new_identity().unwrap();
    let client_str = std::str::from_utf8(&client_pem).unwrap();
    id.authorize_named(client_str, "BenchClient").unwrap();
    let client_der = identity::certificate(&client_pem).unwrap();
    let id_us = median_us(40, || {
        let (cfg, _) = id.tls().unwrap();
        black_box(&cfg);
        assert!(id.authorized(client_der.as_ref()).unwrap());
        assert!(id.authorized(client_der.as_ref()).unwrap());
    });
    println!("BENCH identity-tls+2x-authorized: {:.3} us", id_us);

    // 4. admin_browse on System32 (executable listing)
    let browse_us = median_us(3, || {
        let (status, body) =
            admin_browse::response("path=C%3A%5CWindows%5CSystem32&type=executable");
        assert_eq!(status, 200);
        black_box(body);
    });
    println!("BENCH admin-browse-system32: {:.3} us ({:.2} ms)", browse_us, browse_us / 1000.0);
}

#[test]
fn deadline_stream_evicts_one_byte_tls_dripper() {
    let dir = tempfile::tempdir().unwrap();
    let (cert_pem, key_pem) = bootstrap::windows::new_identity().unwrap();
    std::fs::write(dir.path().join("host.pem"), &cert_pem).unwrap();
    std::fs::write(dir.path().join("host-key.pem"), key_pem.as_bytes()).unwrap();
    let id = Identity::open(dir.path()).unwrap();
    let (client_pem, _) = bootstrap::windows::new_identity().unwrap();
    id.authorize_named(std::str::from_utf8(&client_pem).unwrap(), "DripTest")
        .unwrap();
    let (tls, _) = id.tls().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let client = thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        let _ = s.write_all(&[0x16, 0x03, 0x01, 0x40, 0x00]);
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(80));
            if s.write_all(&[0x00]).is_err() {
                break;
            }
        }
    });

    let (server_sock, _) = listener.accept().unwrap();
    let started = Instant::now();
    let mut deadline_sock = DeadlineStream::new(
        server_sock,
        started + Duration::from_millis(350),
        Some(Duration::from_secs(2)),
    );
    let mut conn = ServerConnection::new(tls).unwrap();
    let mut timed_out = false;
    while conn.is_handshaking() {
        match conn.complete_io(&mut deadline_sock) {
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                timed_out = true;
                break;
            }
            Err(e) => panic!("unexpected handshake error: {e:?}"),
        }
    }
    assert!(timed_out, "1-byte TLS dripper must time out at cumulative deadline");
    assert!(
        started.elapsed() < Duration::from_millis(1200),
        "dripper bypassed cumulative deadline: {:?}",
        started.elapsed()
    );
    let _ = client.join();
}

#[test]
fn connection_guard_decrements_on_panic_and_enforces_cap() {
    let active = Arc::new(AtomicUsize::new(0));
    let g1 = ConnectionGuard::try_acquire(&active, 1).unwrap();
    assert!(ConnectionGuard::try_acquire(&active, 1).is_none());
    drop(g1);
    assert_eq!(active.load(Ordering::Acquire), 0);

    let active_panic = active.clone();
    let res = std::panic::catch_unwind(move || {
        let _g = ConnectionGuard::try_acquire(&active_panic, 1).unwrap();
        panic!("simulated handler panic");
    });
    assert!(res.is_err());
    assert_eq!(active.load(Ordering::Acquire), 0);
}

#[test]
fn http_header_parser_rejects_transfer_encoding_and_bad_content_length() {
    let mut buf = [httparse::EMPTY_HEADER; 8];
    let mut req = httparse::Request::new(&mut buf);
    req.parse(b"POST /piulink/auto-unlock HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n")
        .unwrap();
    assert!(parse_http_content_length(req.headers).is_err());

    let mut buf = [httparse::EMPTY_HEADER; 8];
    let mut req = httparse::Request::new(&mut buf);
    req.parse(b"POST /piulink/auto-unlock HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 5\r\n\r\n")
        .unwrap();
    assert!(parse_http_content_length(req.headers).is_err());

    let mut buf = [httparse::EMPTY_HEADER; 8];
    let mut req = httparse::Request::new(&mut buf);
    req.parse(b"POST /piulink/auto-unlock HTTP/1.1\r\nContent-Length: +12\r\n\r\n")
        .unwrap();
    assert!(parse_http_content_length(req.headers).is_err());

    let mut buf = [httparse::EMPTY_HEADER; 8];
    let mut req = httparse::Request::new(&mut buf);
    req.parse(b"POST /piulink/auto-unlock HTTP/1.1\r\nContent-Length: 42\r\n\r\n")
        .unwrap();
    assert_eq!(parse_http_content_length(req.headers), Ok(Some(42)));
}

#[test]
fn configured_port_validates_collisions_handles_bom_and_uses_last_wins() {
    for valid in [48989, 47989, 1024, 65514] {
        assert!(is_valid_configured_port(valid), "expected valid port {valid}");
    }
    for invalid in [
        0, 1023, 65515, 47990, 47992, 48000, 48001, 48003, 48004, 48010, 48011, 48012,
        48013, 48016, 48018,
    ] {
        assert!(
            !is_valid_configured_port(invalid),
            "expected colliding/invalid port {invalid} to be rejected"
        );
    }

    // UTF-8 BOM on line 1 is stripped cleanly.
    assert_eq!(parse_configured_port("\u{feff}port = 49100\n"), Some(49100));

    // Last-wins across multiple valid entries while skipping comments, invalid, and colliding lines.
    let conf = "\u{feff}# comment\nport = 47989\n; ignored\nport = 48011\nport = bogus\nport = 49200\nport = 47990\nport = 48016\n";
    assert_eq!(parse_configured_port(conf), Some(49200));

    // Only colliding/invalid ports yields None.
    assert_eq!(parse_configured_port("port = 48011\nport = 48018\n"), None);

    // Migrating legacy port 47989 preserves all other settings and comments.
    let migrated = rewrite_host_conf_port_text(
        "\u{feff}# user comment\ncapture = wgc\nport = 47989\nmin_threads = 2\n",
        48989,
    );
    assert_eq!(parse_configured_port(&migrated), Some(48989));
    assert!(migrated.contains("# user comment"));
    assert!(migrated.contains("capture = wgc"));
    assert!(migrated.contains("min_threads = 2"));
    assert!(!migrated.contains("47989"));
}
