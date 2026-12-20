use super::{exchange, exchange_raw, exchange_request, exchange_to, loopback, rejected_record, test_transport};
use super::super::{
    launch::{continuous_audio, playback_mode},
    rtsp::{read_request, read_request_with_timeout, send_bad_request},
};
use crate::rtsp_request::MAX_PAYLOAD_SIZE as MAX_RTSP_PAYLOAD_SIZE;
use crate::{
    diagnostics::Diagnostics,
    encoder_policy::Selection,
    listener::{Bind, HostAddress},
    rtsp_record,
    teardown_watchdog::SessionStop,
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream, UdpSocket},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[test]
fn malformed_oversized_and_unauthenticated_records_get_encrypted_400_then_close() {
    let mut oversized = vec![0; rtsp_record::HEADER];
    oversized[..4].copy_from_slice(&(0x8001_0001u32).to_be_bytes());
    let mut unauthenticated = vec![0; 24];
    unauthenticated[..4].copy_from_slice(&(0x8000_0001u32).to_be_bytes());
    unauthenticated.extend_from_slice(&[0; 1]);
    for input in [&[][..], &[0; 8][..], oversized.as_slice(), unauthenticated.as_slice()] {
        assert_eq!(
            rejected_record(input, Duration::from_millis(100), true).0,
            1,
            "input length {}",
            input.len()
        );
    }
    // An idle peer is bounded by the socket's existing read timeout and
    // receives the same authenticated error response before this socket closes.
    assert_eq!(
        rejected_record(&[], Duration::from_millis(100), false).0,
        1
    );
}

#[test]
fn encrypted_record_within_the_existing_rust_limit_is_accepted() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let key = [0x62; 16];
    let server_key = key;
    let payload_len = MAX_RTSP_PAYLOAD_SIZE as usize;
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        read_request(&mut socket, &server_key).unwrap()
    });
    let mut client = TcpStream::connect(address).unwrap();
    let mut record = vec![0; rtsp_record::HEADER + payload_len];
    record[rtsp_record::HEADER..].fill(b'A');
    assert!(rtsp_record::seal(&key, false, 7, &mut record));
    client.write_all(&record).unwrap();
    client.shutdown(Shutdown::Write).unwrap();
    let (sequence, message) = server.join().unwrap();
    assert_eq!(sequence, 7);
    assert_eq!(message.len(), payload_len);
}

#[test]
fn repeated_partial_header_reads_share_one_total_deadline() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let key = [0x63; 16];
    let server_key = key;
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_write_timeout(Some(Duration::from_secs(1))).unwrap();
        let started = Instant::now();
        let mut outgoing = 0;
        assert!(read_request_with_timeout(
            &mut socket,
            &server_key,
            Duration::from_millis(200),
            &AtomicBool::new(false),
        )
        .is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
        send_bad_request(&mut socket, &server_key, &mut outgoing, None).unwrap();
    });
    let mut client = TcpStream::connect(address).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let mut trickle = client.try_clone().unwrap();
    let writer = thread::spawn(move || {
        for _ in 0..40 {
            if trickle.write_all(&[0]).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    });
    let expected = b"RTSP/1.0 400 BAD REQUEST\r\n\r\n";
    let mut response = vec![0; rtsp_record::HEADER + expected.len()];
    // The sender may still be writing as the server rejects the record.
    // Read the response itself without requiring a clean TCP close.
    client.read_exact(&mut response).unwrap();
    server.join().unwrap();
    let _ = writer.join();
    assert!(rtsp_record::open(&key, true, &mut response));
    assert_eq!(&response[rtsp_record::HEADER..], expected);
}

#[test]
fn describe_returns_complete_sunshine_sdp_over_encrypted_rtsp() {
    use crate::{codec_support::CodecSupport, encoder_policy::Backend, stream_budget::AudioLayout};
    use std::fmt::Write as _;

    let cases = [
        // HEVC mode, AV1 mode, RFI, gamepads, custom launch map, visible custom SDP rows.
        (1, 1, false, false, "", None),
        (2, 1, true, true, "642543210", Some(["642543102", "642543210"])),
        (1, 3, true, false, "85376543210", Some(["85376532104", "85376543210"])),
        (3, 2, false, true, "642012344", None),
        (2, 2, false, false, "642012345\r\na=unexpected", None),
    ];
    for (hevc, av1, invalidate, gamepads, custom, custom_rows) in cases {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let key = [0x3b; 16];
        let stop = SessionStop::default();
        let mut transport = test_transport(loopback(), Selection {
            backend: Backend::Nvenc,
            support: CodecSupport { hevc, av1, invalidate, ..CodecSupport::AVC_ONLY },
        });
        transport.surround = AudioLayout::custom(custom);
        let controller = if gamepads { "enabled" } else { "disabled" };
        transport.input = crate::input::Settings::read(&format!(
            "native_pen_touch = disabled\ncontroller = {controller}\ngamepad = ds4\n"
        ));
        let response = thread::scope(|scope| {
            let worker = scope.spawn(|| transport.run(listener, loopback(), &key, 0, &stop,
                &AtomicBool::new(false), &Diagnostics::default()));
            let result = std::panic::catch_unwind(|| exchange(port, &key, 19, "DESCRIBE"));
            stop.request();
            worker.join().unwrap().unwrap();
            result.unwrap().unwrap()
        });

        let touch_available = gamepads && vigem_rust::Client::connect().is_ok();
        let mut body = format!("a=x-ss-general.featureFlags:{}\n", if touch_available { 2 } else { 0 });
        body.push_str("a=x-ss-general.encryptionSupported:7\na=x-ss-general.encryptionRequested:7\n");
        if invalidate { body.push_str("a=x-nv-video[0].refPicInvalidation:1\n"); }
        if hevc != 1 { body.push_str("sprop-parameter-sets=AAAAAU\n"); }
        if av1 != 1 { body.push_str("a=rtpmap:98 AV1/90000\n"); }
        let standard = ["21101", "21101", "642012453", "660012345", "85301245673", "88001234567"];
        for row in custom_rows.into_iter().flatten().chain(standard) {
            writeln!(body, "a=fmtp:97 surround-params={row}").unwrap();
        }
        assert_eq!(response, format!("RTSP/1.0 200 OK\r\nCSeq: 19\r\nContent-Length: {}\r\n\r\n{body}", body.len()));
    }
}

#[test]
fn negotiated_rtsp_session_reports_capabilities_and_recovers_from_a_rejected_offer() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = SessionStop::default();
    let playing = AtomicBool::new(false);
    let key = [0x37; 16];
    let transport = test_transport(
        loopback(),
        Selection {
            backend: crate::encoder_policy::Backend::Nvenc,
            support: crate::codec_support::CodecSupport {
                hevc: 3,
                av1: 3,
                invalidate: true,
                ..crate::codec_support::CodecSupport::AVC_ONLY
            },
        },
    );
    let session = transport.id.clone();
    let ping = transport.ping.clone();
    let connect = transport.connect;
    let ports = [
        ("audio", transport.audio.socket().local_addr().unwrap().port()),
        ("video", transport.video.socket().local_addr().unwrap().port()),
        ("control", transport.control.local_addr().port()),
    ];

    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            transport.run(
                listener,
                loopback(),
                &key,
                0,
                &stop,
                &playing,
                &Diagnostics::default(),
            )
        });
        let result = std::panic::catch_unwind(|| {
            // Exercise the production accept loop and then negotiate on the
            // same session to verify only the rejected socket was closed.
            let mut rejected = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            rejected.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            rejected.write_all(&[0; 8]).unwrap();
            rejected.shutdown(Shutdown::Write).unwrap();
            let mut error = Vec::new();
            rejected.read_to_end(&mut error).unwrap();
            assert!(rtsp_record::open(&key, true, &mut error));
            assert_eq!(
                &error[rtsp_record::HEADER..],
                b"RTSP/1.0 400 BAD REQUEST\r\n\r\n"
            );
            let mut rejected = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            rejected.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut record = vec![0; rtsp_record::HEADER];
            record.extend_from_slice(b"OPTIONS / RTSP/1.0\r\nCSeq: 1\r\nContent-Length: 1\r\n\r\n");
            assert!(rtsp_record::seal(&key, false, 1, &mut record));
            rejected.write_all(&record).unwrap();
            let mut error = Vec::new();
            rejected.read_to_end(&mut error).unwrap();
            assert!(rtsp_record::open(&key, true, &mut error));
            assert_eq!(
                &error[rtsp_record::HEADER..],
                b"RTSP/1.0 400 BAD REQUEST\r\nCSeq: 1\r\n\r\n"
            );
            let mut seq = 1u32;
            let mut request = |method: &str, target: &str, body: &str, code: &str| {
                seq += 1;
                let response = exchange_request(loopback(), port, &key, seq, method, target, body)
                    .expect("authenticated RTSP response");
                let (headers, payload) = response.split_once("\r\n\r\n").unwrap();
                let status = headers.lines().next().unwrap();
                assert_eq!(status.split_whitespace().nth(1).unwrap(), code);
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .unwrap();
                assert_eq!(length.parse::<usize>().unwrap(), payload.len());
                assert!(headers.lines().any(|line| line == format!("CSeq: {seq}")));
                response
            };
            request("SETUP", "streamid=video", "", "455");
            let description = request("DESCRIBE", "/", "", "200");
            for field in [
                "a=x-ss-general.featureFlags:",
                "a=x-ss-general.encryptionSupported:7",
                "a=x-ss-general.encryptionRequested:7",
                "a=x-nv-video[0].refPicInvalidation:1",
                "sprop-parameter-sets=AAAAAU",
                "a=rtpmap:98 AV1/90000",
                "a=fmtp:97 surround-params=",
            ] {
                assert!(description.contains(field), "missing DESCRIBE field {field}");
            }
            for target in ["streamid", "streamid=", "streamid=microphone", "streamid=VIDEO"] {
                request("SETUP", target, "", "404");
            }
            for (channel, udp_port) in ports {
                for target in [
                    format!("streamid={channel}"),
                    format!("rtsp://localhost/session/track={channel}/0/0"),
                ] {
                    let reply = request("SETUP", &target, "", "200");
                    assert!(reply.contains(&format!("\r\nSession: {session};timeout = 90\r\n")));
                    assert!(reply.contains(&format!("\r\nTransport: server_port={udp_port}\r\n")));
                    if channel == "control" {
                        assert!(reply.contains(&format!("\r\nX-SS-Connect-Data: {connect}\r\n")));
                    } else {
                        assert!(reply.contains(&format!("\r\nX-SS-Ping-Payload: {ping}\r\n")));
                    }
                }
            }
            let sdp = crate::media::TEST_STEREO_SDP;
            request("ANNOUNCE", "/", sdp, "200");
            let malformed = sdp.replace("a=x-nv-video[0].clientViewportWd:1280\r\n", "");
            let bad_request = request("ANNOUNCE", "/", &malformed, "400");
            assert!(bad_request.starts_with("RTSP/1.0 400 BAD REQUEST\r\n"));
            let insufficient_encryption = sdp.replace("encryptionEnabled:7", "encryptionEnabled:2");
            let forbidden = request("ANNOUNCE", "/", &insufficient_encryption, "403");
            assert!(forbidden.starts_with("RTSP/1.0 403 Forbidden\r\n"));
            request("PLAY", "/", "", "455");
            let duration = |ms: u32| sdp.replace("packetDuration:5", &format!("packetDuration:{ms}"));
            request("ANNOUNCE", "/", &duration(20), "200");
            request("ANNOUNCE", "/", &duration(30), "461");
            request("PLAY", "/", "", "455");
            request("ANNOUNCE", "/", &duration(40), "200");
            request("ANNOUNCE", "/", &duration(60), "200");
            let play = request("PLAY", "/", "", "200");
            assert!(play.starts_with("RTSP/1.0 200 OK\r\n"));
        });
        stop.request();
        if let Err(failure) = result {
            std::panic::resume_unwind(failure);
        }
        worker.join().unwrap().unwrap();
        assert!(playing.load(Ordering::Acquire));
    });
}

#[test]
fn resume_preserves_or_overrides_the_retained_audio_preference() {
    assert!(!playback_mode(None, None).unwrap());
    assert!(playback_mode(Some("1"), None).unwrap());
    assert!(playback_mode(None, Some(true)).unwrap());
    assert!(!playback_mode(None, Some(false)).unwrap());
    assert!(!playback_mode(Some("0"), Some(true)).unwrap());
    assert!(playback_mode(Some("1"), Some(false)).unwrap());
    assert!(playback_mode(Some("invalid"), Some(true)).is_err());
}

#[test]
fn continuous_audio_defaults_to_off_and_accepts_signed_numeric_flags() {
    for (input, expected) in [
        (None, false),
        (Some("0"), false),
        (Some("000"), false),
        (Some("-0"), false),
        (Some("1"), true),
        (Some("-1"), true),
        (Some("2"), true),
    ] {
        assert_eq!(continuous_audio(input).unwrap(), expected, "{input:?}");
    }
    for input in ["", "on", "0x1", "9223372036854775808"] {
        assert!(continuous_audio(Some(input)).is_err(), "{input}");
    }
}

#[test]
fn rtsp_rejects_unauthenticated_records_replays_and_premature_play() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = SessionStop::default();
    let key = [0x41; 16];
    thread::scope(|scope| {
        scope.spawn(|| {
            let encoder = Selection {
                backend: crate::encoder_policy::Backend::Nvenc,
                support: crate::codec_support::CodecSupport::AVC_ONLY,
            };
            test_transport(loopback(), encoder)
                .run(
                    listener,
                    loopback(),
                    &key,
                    0,
                    &stop,
                    &AtomicBool::new(false),
                    &Diagnostics::default(),
                )
                .unwrap()
        });
        let result = std::panic::catch_unwind(|| {
            assert!(!exchange_raw(loopback(), port, &[0x42; 16], 1, "OPTIONS", "/", "").is_empty());
            assert!(exchange(port, &key, 1, "PLAY")
                .unwrap()
                .starts_with("RTSP/1.0 455"));
            assert!(exchange(port, &key, 1, "OPTIONS").is_none());
            let unknown = exchange(port, &key, 2, "UNKNOWN").unwrap();
            assert!(unknown.starts_with("RTSP/1.0 404 NOT FOUND\r\n"));
            assert!(unknown.contains("\r\nCSeq: 2\r\n"));
            assert!(exchange(port, &key, 3, "DESCRIBE")
                .unwrap()
                .starts_with("RTSP/1.0 200"));
            assert!(exchange(port, &key, 4, "SETUP")
                .unwrap()
                .starts_with("RTSP/1.0 404 NOT FOUND"));
            let reply = exchange(port, &key, 5, "OPTIONS").unwrap();
            assert!(reply.starts_with("RTSP/1.0 200"));
            assert!(reply.contains("\r\nCSeq: 5\r\n"));
        });
        stop.request();
        if let Err(failure) = result {
            std::panic::resume_unwind(failure);
        }
    });
}

#[test]
fn authenticated_rtsp_and_udp_bindings_work_over_both_tcp_families() {
    let listener = Bind::configured("address_family=both").unwrap().tcp(0).unwrap();
    let port = listener.local_addr().unwrap().port();
    let encoder = Selection {
        backend: crate::encoder_policy::Backend::Nvenc,
        support: crate::codec_support::CodecSupport::AVC_ONLY,
    };
    for address in [loopback(), "::1".parse().unwrap()] {
        let transport = test_transport(address, encoder);
        let client = UdpSocket::bind(address.with_port(0)).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        for (socket, tag) in [
            (transport.video.socket(), b'V'),
            (transport.audio.socket(), b'A'),
        ] {
            let bound = socket.local_addr().unwrap();
            assert_eq!(HostAddress::from(bound), address);
            socket.send_to(&[tag], client.local_addr().unwrap()).unwrap();
            let mut byte = [0];
            let (received, source) = client.recv_from(&mut byte).unwrap();
            assert_eq!((received, source, byte[0]), (1, bound, tag));
        }
        let peer = listener.try_clone().unwrap();
        let stop = SessionStop::default();
        let key = [0x79; 16];
        thread::scope(|scope| {
            scope.spawn(|| {
                transport
                    .run(peer, address, &key, 0, &stop, &AtomicBool::new(false), &Diagnostics::default())
                    .unwrap();
            });
            let result = std::panic::catch_unwind(|| {
                assert!(!exchange_raw(address, port, &[0x61; 16], 1, "OPTIONS", "/", "").is_empty());
                assert!(exchange_to(address, port, &key, 2, "DESCRIBE")
                    .unwrap().starts_with("RTSP/1.0 200"));
            });
            stop.request();
            if let Err(failure) = result {
                std::panic::resume_unwind(failure);
            }
        });
    }
}

#[test]
fn preconnected_rtsp_socket_is_not_poisoned_across_two_second_control_handshake() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = SessionStop::default();
    let key = [0x52; 16];
    let mut transport = test_transport(
        loopback(),
        Selection {
            backend: crate::encoder_policy::Backend::Nvenc,
            support: crate::codec_support::CodecSupport::AVC_ONLY,
        },
    );
    transport.ping_timeout = Duration::from_secs(5);
    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            transport.run(
                listener,
                loopback(),
                &key,
                0,
                &stop,
                &AtomicBool::new(false),
                &Diagnostics::default(),
            )
        });
        let result = std::panic::catch_unwind(|| {
            // Match Moonlight rtsp_tcp.rs wire order: connect #1 and send OPTIONS,
            // immediately preconnect #2 before reading #1's reply, then wait >2s
            // (simulating ENet connectControlStream retries) before sending DESCRIBE on #2.
            let mut first = TcpStream::connect(addr).unwrap();
            first.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut opt = vec![0; 24];
            write!(opt, "OPTIONS / RTSP/1.0\r\nCSeq: 1\r\nContent-Length: 0\r\n\r\n").unwrap();
            assert!(rtsp_record::seal(&key, false, 1, &mut opt));
            first.write_all(&opt).unwrap();

            let mut preconnected = TcpStream::connect(addr).unwrap();
            preconnected
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut opt_reply = Vec::new();
            first.read_to_end(&mut opt_reply).unwrap();
            assert!(rtsp_record::open(&key, true, &mut opt_reply));
            assert!(String::from_utf8(opt_reply.split_off(24))
                .unwrap()
                .starts_with("RTSP/1.0 200 OK"));

            thread::sleep(Duration::from_millis(2150));
            let mut req = vec![0; 24];
            write!(req, "DESCRIBE / RTSP/1.0\r\nCSeq: 2\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            assert!(rtsp_record::seal(&key, false, 2, &mut req));
            preconnected.write_all(&req).unwrap();
            let mut reply = Vec::new();
            preconnected.read_to_end(&mut reply).unwrap();
            assert!(rtsp_record::open(&key, true, &mut reply));
            let text = String::from_utf8(reply.split_off(24)).unwrap();
            assert!(text.starts_with("RTSP/1.0 200 OK\r\nCSeq: 2\r\n"), "got: {text}");
        });
        stop.request();
        worker.join().unwrap().unwrap();
        if let Err(failure) = result {
            std::panic::resume_unwind(failure);
        }
    });
}

#[test]
fn persistent_rtsp_keep_alive_completes_handshake_on_one_tcp_connection() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = SessionStop::default();
    let playing = AtomicBool::new(false);
    let key = [0x47; 16];
    let transport = test_transport(
        loopback(),
        Selection {
            backend: crate::encoder_policy::Backend::Nvenc,
            support: crate::codec_support::CodecSupport::AVC_ONLY,
        },
    );
    let session = transport.id.clone();

    fn read_framed_reply(socket: &mut TcpStream, key: &[u8; 16]) -> String {
        let mut header = [0u8; rtsp_record::HEADER];
        socket.read_exact(&mut header).unwrap();
        let size = rtsp_record::encrypted_payload_length(header[..4].try_into().unwrap()).unwrap() as usize;
        let mut record = vec![0u8; rtsp_record::HEADER + size];
        record[..rtsp_record::HEADER].copy_from_slice(&header);
        socket.read_exact(&mut record[rtsp_record::HEADER..]).unwrap();
        assert!(rtsp_record::open(key, true, &mut record));
        String::from_utf8(record.split_off(rtsp_record::HEADER)).unwrap()
    }

    thread::scope(|scope| {
        let worker = scope.spawn(|| {
            transport.run(
                listener,
                loopback(),
                &key,
                0,
                &stop,
                &playing,
                &Diagnostics::default(),
            )
        });
        let result = std::panic::catch_unwind(|| {
            let mut stream = TcpStream::connect(addr).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            stream.set_write_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut seq = 0u32;
            let mut send = |method: &str, target: &str, headers: &str, body: &str, keep_alive: bool| {
                seq += 1;
                let mut req = vec![0u8; rtsp_record::HEADER];
                let ka = if keep_alive { "Connection: keep-alive\r\n" } else { "" };
                write!(
                    req,
                    "{method} {target} RTSP/1.0\r\nCSeq: {seq}\r\n{ka}{headers}Content-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
                assert!(rtsp_record::seal(&key, false, seq, &mut req));
                stream.write_all(&req).unwrap();
                read_framed_reply(&mut stream, &key)
            };

            let r1 = send("OPTIONS", "/", "", "", true);
            assert!(r1.starts_with("RTSP/1.0 200 OK\r\n") && r1.contains("\r\nConnection: keep-alive\r\n"));
            let r2 = send("DESCRIBE", "/", "", "", true);
            assert!(r2.starts_with("RTSP/1.0 200 OK\r\n") && r2.contains("\r\nConnection: keep-alive\r\n"));
            for channel in ["audio", "video", "control"] {
                let r = send(
                    "SETUP",
                    &format!("streamid={channel}/0/0"),
                    &format!("Session: {session}\r\n"),
                    "",
                    true,
                );
                assert!(r.starts_with("RTSP/1.0 200 OK\r\n") && r.contains("\r\nConnection: keep-alive\r\n"));
            }
            let r6 = send(
                "ANNOUNCE",
                "/",
                &format!("Session: {session}\r\n"),
                crate::media::TEST_STEREO_SDP,
                true,
            );
            assert!(r6.starts_with("RTSP/1.0 200 OK\r\n") && r6.contains("\r\nConnection: keep-alive\r\n"));
            let r7 = send("PLAY", "/", &format!("Session: {session}\r\n"), "", false);
            assert!(r7.starts_with("RTSP/1.0 200 OK\r\n") && !r7.contains("Connection: keep-alive"));
            // Verify the Host closes the persistent TCP socket after PLAY and begins streaming.
            let mut eof = Vec::new();
            let _ = stream.read_to_end(&mut eof);
            assert!(eof.is_empty());
        });
        stop.request();
        if let Err(failure) = result {
            std::panic::resume_unwind(failure);
        }
        worker.join().unwrap().unwrap();
        assert!(playing.load(Ordering::Acquire));
    });
}
