use super::*;
use crate::auto_unlock::AutoUnlockController;
use crate::display::{DisplayBackend, LinuxDisplay};
use crate::host_state::generate_host_tls_identity;
use piulink_client_app::{DisplayBounds, DisplayMode};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[test]
fn tls_slowloris_one_byte_drip_times_out_at_preamble_deadline() {
    let id = generate_host_tls_identity().unwrap();
    let tls_config = build_tls_server_config(&id.cert_pem, &id.key_pem).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();

    let client = thread::spawn(move || {
        let mut sock = TcpStream::connect(addr).unwrap();
        // Send 5-byte TLS ClientHello header claiming a 16 KiB record (0x4000 bytes),
        // then drip 1 byte every 80ms so per-syscall SO_RCVTIMEO would never fire if
        // PrefixedStream did not enforce the cumulative deadline.
        let _ = sock.write_all(&[0x16, 0x03, 0x01, 0x40, 0x00]);
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(80));
            if sock.write_all(&[0x00]).is_err() {
                break;
            }
        }
    });

    let (mut server_stream, peer) = listener.accept().unwrap();
    let mut first = [0u8; 1];
    server_stream.read_exact(&mut first).unwrap();
    assert_eq!(first[0], MARKER_TLS_CLIENT_HELLO);

    let state = Arc::new(RwLock::new(CompanionServerConfig::default()));
    let leases: LeaseCell = Arc::new(Mutex::new(None));
    let approvals = PendingApprovalQueue::default();
    let refresher: DisplayRefresherCell = Arc::new(RwLock::new(None));
    let lock_probe: LockStateProbeCell = Arc::new(RwLock::new(None));
    let unlock_ctrl: UnlockControllerCell =
        Arc::new(Mutex::new(AutoUnlockController::default()));
    let stream_disconnect: StreamDisconnectCell = Arc::new(RwLock::new(None));
    let started = Instant::now();
    let preamble_deadline = started + Duration::from_millis(350);
    let req_deadline = started + Duration::from_secs(5);

    let err = handle_tls_connection(
        server_stream,
        first[0],
        peer,
        &state,
        &leases,
        &approvals,
        &tls_config,
        &refresher,
        &lock_probe,
        &unlock_ctrl,
        &stream_disconnect,
        preamble_deadline,
        req_deadline,
    )
    .unwrap_err();
    let elapsed = started.elapsed();
    assert!(
        matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock),
        "expected TimedOut/WouldBlock, got {err:?}"
    );
    assert!(
        elapsed < Duration::from_millis(1200),
        "Slowloris dripper bypassed preamble deadline: elapsed={elapsed:?}"
    );

    let _ = client.join();
}

#[test]
fn display_refresher_updates_inventory_dynamically() {
    let mut server = CompanionServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        CompanionServerConfig {
            host_fingerprint: "A".repeat(64),
            ssh_port: 22,
            username: "tester".to_string(),
            allow_insecure_loopback: true,
            ..Default::default()
        },
    )
    .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = calls.clone();
    server.set_display_refresher(move || {
        let n = calls_ref.fetch_add(1, Ordering::SeqCst);
        vec![LinuxDisplay {
            capture_index: 0,
            capture_output: format!("DP-{n}"),
            device_id: format!("DP-{n}"),
            name: format!("Monitor {n}"),
            connector: format!("DP-{n}"),
            backend: DisplayBackend::X11,
            is_primary: true,
            is_virtual: false,
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            bounds: DisplayBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale_percent: None,
            exact_scale: None,
            transform: None,
            modes: vec![DisplayMode {
                width: 1920,
                height: 1080,
                fps: 60,
            }],
        }]
    });

    let fetch = |addr: SocketAddr| -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    };

    let first = fetch(server.local_addr());
    let second = fetch(server.local_addr());
    assert!(first.contains("\"DP-0\""), "first={first}");
    assert!(second.contains("\"DP-1\""), "second={second}");
    server.stop();
}

#[test]
fn dual_stack_ipv6_listener_accepts_ipv4_loopback_client() {
    let fp = "B".repeat(64);
    let mut server = CompanionServer::start(
        SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0),
        CompanionServerConfig {
            host_fingerprint: fp.clone(),
            ssh_port: 22,
            username: "tester".to_string(),
            ..Default::default()
        },
    )
    .unwrap();
    let port = server.local_addr().port();

    let mut v4_client =
        TcpStream::connect(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)).unwrap();
    v4_client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    v4_client.write_all(&[MARKER_FINGERPRINT]).unwrap();
    let mut reply = [0u8; 64];
    v4_client.read_exact(&mut reply).unwrap();
    assert_eq!(std::str::from_utf8(&reply).unwrap(), fp);

    server.stop();
}

#[test]
fn stale_session_release_never_clears_newer_display_lease() {
    let leases: LeaseCell = Arc::new(Mutex::new(None));
    let now = Instant::now();

    let lease1 = acquire_display_lease(&leases, "owner-a", None, now).expect("lease 1");
    let lease2 =
        acquire_display_lease(&leases, "owner-a", None, now + Duration::from_secs(1))
            .expect("lease 2 supersedes lease 1");
    assert_ne!(lease1.lease_id, lease2.lease_id);
    assert!(lease2.generation > lease1.generation);

    // Old session releasing by its stale lease_id must NOT release the newer active lease.
    assert!(!release_display_lease(
        &leases,
        "owner-a",
        Some(&lease1.lease_id),
        None,
        None,
        now + Duration::from_secs(2),
    ));
    // Old session releasing by its stale generation must NOT release the newer active lease.
    assert!(!release_display_lease(
        &leases,
        "owner-a",
        None,
        Some(lease1.generation),
        None,
        now + Duration::from_secs(2),
    ));
    // Old session renewing by its stale lease_id must NOT match the newer lease.
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        Some(&lease1.lease_id),
        None,
        None,
        now + Duration::from_secs(2),
    ));
    // Newer lease is still active, so another owner is blocked.
    assert!(acquire_display_lease(&leases, "owner-b", None, now + Duration::from_secs(2)).is_none());

    // Different owner with lease2's id still cannot release owner-a's lease.
    assert!(!release_display_lease(
        &leases,
        "owner-b",
        Some(&lease2.lease_id),
        Some(lease2.generation),
        None,
        now + Duration::from_secs(2),
    ));

    // Active session releasing with matching lease_id & generation clears the lease.
    assert!(release_display_lease(
        &leases,
        "owner-a",
        Some(&lease2.lease_id),
        Some(lease2.generation),
        None,
        now + Duration::from_secs(2),
    ));
    assert!(acquire_display_lease(&leases, "owner-b", None, now + Duration::from_secs(3)).is_some());
}

#[test]
fn legacy_request_id_only_renew_and_release_are_scoped_to_matching_lease() {
    let leases: LeaseCell = Arc::new(Mutex::new(None));
    let t0 = Instant::now();

    let lease1 = acquire_display_lease(&leases, "owner-a", Some("req-1"), t0)
        .expect("acquire with legacy requestId");
    assert_eq!(lease1.request_id.as_deref(), Some("req-1"));

    // Matching legacy requestId-only renew succeeds before expiry.
    let t1 = t0 + Duration::from_secs(10);
    assert!(renew_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        Some("req-1"),
        t1,
    ));
    // Non-matching requestId cannot renew or release.
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        Some("req-other"),
        t1 + Duration::from_secs(1),
    ));
    assert!(!release_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        Some("req-other"),
        t1 + Duration::from_secs(1),
    ));

    // Same owner supersedes with req-2; stale req-1 must NOT release or renew req-2.
    let lease2 = acquire_display_lease(&leases, "owner-a", Some("req-2"), t1 + Duration::from_secs(2))
        .expect("supersede with req-2");
    assert_eq!(lease2.request_id.as_deref(), Some("req-2"));
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        Some("req-1"),
        t1 + Duration::from_secs(3),
    ));
    assert!(!release_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        Some("req-1"),
        t1 + Duration::from_secs(3),
    ));

    // Active req-2 release clears the lease.
    assert!(release_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        Some("req-2"),
        t1 + Duration::from_secs(4),
    ));
    assert!(acquire_display_lease(&leases, "owner-b", Some("req-3"), t1 + Duration::from_secs(5)).is_some());
}

#[test]
fn post_expiry_renewal_is_rejected_and_cannot_hijack_newer_session_or_owner() {
    let leases: LeaseCell = Arc::new(Mutex::new(None));
    let t0 = Instant::now();

    let lease1 = acquire_display_lease(&leases, "owner-a", Some("req-expired"), t0)
        .expect("acquire lease 1");
    let after_expiry = t0 + DISPLAY_LEASE_TTL + Duration::from_secs(1);

    // Renewing an already-expired lease fails and clears it instead of resurrecting it.
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        Some(&lease1.lease_id),
        Some(lease1.generation),
        Some("req-expired"),
        after_expiry,
    ));
    assert!(leases.lock().unwrap().is_none());

    // Another owner can acquire the display cleanly after expiry.
    let lease_b = acquire_display_lease(&leases, "owner-b", Some("req-b"), after_expiry)
        .expect("owner-b acquires after expiry");
    let b_expiry = lease_b.expires_at;

    // Stale owner-a renewal attempts (with or without IDs) cannot hijack owner-b's active lease.
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        Some(&lease1.lease_id),
        Some(lease1.generation),
        Some("req-expired"),
        after_expiry + Duration::from_secs(5),
    ));
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        None,
        after_expiry + Duration::from_secs(5),
    ));
    assert_eq!(leases.lock().unwrap().as_ref().unwrap().owner, "owner-b");
    assert_eq!(leases.lock().unwrap().as_ref().unwrap().expires_at, b_expiry);

    // Even when owner-a later acquires a new generation, the expired lease1 cannot renew it.
    let after_b_expiry = after_expiry + DISPLAY_LEASE_TTL + Duration::from_secs(1);
    let lease2 = acquire_display_lease(&leases, "owner-a", Some("req-new"), after_b_expiry)
        .expect("owner-a acquires lease 2");
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        Some(&lease1.lease_id),
        None,
        None,
        after_b_expiry + Duration::from_secs(5),
    ));
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        None,
        Some(lease1.generation),
        None,
        after_b_expiry + Duration::from_secs(5),
    ));
    assert!(!renew_display_lease(
        &leases,
        "owner-a",
        None,
        None,
        Some("req-expired"),
        after_b_expiry + Duration::from_secs(5),
    ));
    assert_eq!(leases.lock().unwrap().as_ref().unwrap().lease_id, lease2.lease_id);
    assert_eq!(leases.lock().unwrap().as_ref().unwrap().expires_at, lease2.expires_at);
}

#[test]
fn lock_state_auto_unlock_transfer_pair_input_status_and_clash_filter() {
    assert!(!is_local("198.18.0.1:48011".parse().unwrap()));
    assert!(!is_local("198.19.255.254:48011".parse().unwrap()));
    assert!(!is_local("[::ffff:198.18.1.5]:48011".parse().unwrap()));

    let dir = std::env::temp_dir().join(format!("piulink-companion-routes-{}", Uuid::new_v4()));
    let paths = crate::host_state::XdgPaths::from_root(dir.clone());
    let _store = crate::host_state::HostStateStore::open(paths.clone()).unwrap();

    let mut server = CompanionServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        CompanionServerConfig {
            host_fingerprint: "C".repeat(64),
            ssh_port: 22,
            username: "tester".to_string(),
            allow_insecure_loopback: true,
            host_state_path: Some(paths.host_state_file()),
            microphone_state_path: Some(paths.microphone_state_file()),
            ..Default::default()
        },
    )
    .unwrap();

    let locked_flag = Arc::new(AtomicBool::new(true));
    let flag_ref = locked_flag.clone();
    server.set_lock_state_probe(move || flag_ref.load(Ordering::Acquire));

    let send_req = |addr: SocketAddr, req: &str| -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    };

    // GET /v1/lock-state reflects live probe (true -> false)
    let r1 = send_req(
        server.local_addr(),
        "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r1.starts_with("HTTP/1.1 200 OK"), "r1={r1}");
    assert!(r1.contains("\"locked\":true"), "r1={r1}");

    locked_flag.store(false, Ordering::Release);
    let r2 = send_req(
        server.local_addr(),
        "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(r2.contains("\"locked\":false"), "r2={r2}");

    // POST /piulink/auto-unlock -> already_unlocked when unlocked, invalid on empty credential
    let unlock_body = r#"{"credential":"secret-pass"}"#;
    let r3 = send_req(
        server.local_addr(),
        &format!(
            "POST /piulink/auto-unlock HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            unlock_body.len(),
            unlock_body
        ),
    );
    assert!(r3.starts_with("HTTP/1.1 200 OK"), "r3={r3}");
    assert!(r3.contains("\"status\":\"already_unlocked\""), "r3={r3}");

    let bad_unlock = r#"{"credential":""}"#;
    let r4 = send_req(
        server.local_addr(),
        &format!(
            "POST /piulink/auto-unlock HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            bad_unlock.len(),
            bad_unlock
        ),
    );
    assert!(r4.starts_with("HTTP/1.1 400 Bad Request"), "r4={r4}");

    // POST /v1/transfer/pair rejects non-tls-v2 with 409, accepts tls-v2 and returns stable token
    let old_tp = r#"{"transport":"plain","deviceId":"device-12345678","deviceName":"Tab"}"#;
    let r5 = send_req(
        server.local_addr(),
        &format!(
            "POST /v1/transfer/pair HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            old_tp.len(),
            old_tp
        ),
    );
    assert!(r5.starts_with("HTTP/1.1 409 Conflict"), "r5={r5}");

    let good_tp = r#"{"transport":"tls-v2","deviceId":"device-12345678","deviceName":"Tab"}"#;
    let r6 = send_req(
        server.local_addr(),
        &format!(
            "POST /v1/transfer/pair HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            good_tp.len(),
            good_tp
        ),
    );
    assert!(r6.starts_with("HTTP/1.1 200 OK"), "r6={r6}");
    assert!(r6.contains("\"status\":\"ready\""), "r6={r6}");
    assert!(r6.contains("\"port\":48012"), "r6={r6}");

    // POST /v1/displays/input-status -> 200 for virtualMicrophoneUse, 501 for unknown action
    let mic_body = format!(
        r#"{{"action":"virtualMicrophoneUse","sessionId":"{}"}}"#,
        Uuid::new_v4()
    );
    let r7 = send_req(
        server.local_addr(),
        &format!(
            "POST /v1/displays/input-status HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            mic_body.len(),
            mic_body
        ),
    );
    assert!(r7.starts_with("HTTP/1.1 200 OK"), "r7={r7}");
    assert!(r7.contains("\"supported\":"), "r7={r7}");

    // POST /v1/displays/input-status textFocus -> follows lock screen state
    locked_flag.store(true, Ordering::Release);
    let tf_body = r#"{"action":"textFocus"}"#;
    let r_tf_locked = send_req(
        server.local_addr(),
        &format!(
            "POST /v1/displays/input-status HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            tf_body.len(),
            tf_body
        ),
    );
    assert!(r_tf_locked.starts_with("HTTP/1.1 200 OK"), "r_tf_locked={r_tf_locked}");
    assert!(r_tf_locked.contains("\"active\":true"), "r_tf_locked={r_tf_locked}");

    locked_flag.store(false, Ordering::Release);
    let r_tf_unlocked = send_req(
        server.local_addr(),
        &format!(
            "POST /v1/displays/input-status HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            tf_body.len(),
            tf_body
        ),
    );
    assert!(r_tf_unlocked.starts_with("HTTP/1.1 200 OK"), "r_tf_unlocked={r_tf_unlocked}");
    assert!(r_tf_unlocked.contains("\"active\":false"), "r_tf_unlocked={r_tf_unlocked}");
    locked_flag.store(true, Ordering::Release);

    let unknown_in = r#"{"action":"other"}"#;
    let r8 = send_req(
        server.local_addr(),
        &format!(
            "POST /v1/displays/input-status HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            unknown_in.len(),
            unknown_in
        ),
    );
    assert!(r8.starts_with("HTTP/1.1 501 Not Implemented"), "r8={r8}");

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn transient_accept_errors_are_classified_for_retry() {
    for kind in [
        ErrorKind::WouldBlock,
        ErrorKind::Interrupted,
        ErrorKind::ConnectionAborted,
        ErrorKind::ConnectionReset,
        ErrorKind::TimedOut,
        ErrorKind::InvalidInput,
    ] {
        let err = std::io::Error::new(kind, "transient");
        assert!(is_transient_accept_error(&err), "expected transient: {kind:?}");
    }
    // Synthetic POSIX errno (EINVAL=22, EPROTO=71, EMFILE=24, ENFILE=23, ENOBUFS=105, ENOMEM=12)
    for code in [22, 71, 24, 23, 105, 12] {
        let err = std::io::Error::from_raw_os_error(code);
        assert!(is_transient_accept_error(&err), "expected transient errno {code}");
    }
    let fatal = std::io::Error::new(ErrorKind::PermissionDenied, "fatal");
    assert!(!is_transient_accept_error(&fatal));
}

#[test]
fn pending_approval_queue_allows_once_denies_cancels_on_password_and_rejects_direct_trust() {
    let queue = PendingApprovalQueue::default();
    let fp = "F".repeat(64);
    let (id1, cell1) = queue.enqueue("Client-1".into(), fp.clone(), "127.0.0.1".into());
    assert_eq!(queue.list().len(), 1);
    assert!(queue.decide(&id1, ApprovalDecision::AllowOnce));
    assert_eq!(*cell1.0.lock().unwrap(), Some(ApprovalDecision::AllowOnce));
    assert!(queue.list().is_empty());

    // Concurrent password verification auto-cancels pending approval for the same fingerprint.
    let (_id2, cell2) = queue.enqueue("Client-1".into(), fp.clone(), "127.0.0.1".into());
    assert_eq!(queue.cancel_for_fingerprint(&fp), 1);
    assert_eq!(
        *cell2.0.lock().unwrap(),
        Some(ApprovalDecision::CancelledByPassword)
    );
    assert!(queue.list().is_empty());

    // HTTP /v1/approvals/decide must require X-PiuLink-Local-Token on loopback (to prevent
    // remote P2P self-approval via piulink-direct forwarding) and reject "trust" when authorized.
    let approval_token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string();
    let mut server = CompanionServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        CompanionServerConfig {
            host_fingerprint: "D".repeat(64),
            local_approval_token: Some(approval_token.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let bad_body = r#"{"id":"req-1","decision":"trust"}"#;
    // Missing local token -> 403 Forbidden
    {
        let mut s_unauth = TcpStream::connect(server.local_addr()).unwrap();
        s_unauth.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req_unauth = format!(
            "POST /v1/approvals/decide HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            bad_body.len(),
            bad_body
        );
        s_unauth.write_all(req_unauth.as_bytes()).unwrap();
        let mut resp_unauth = String::new();
        s_unauth.read_to_string(&mut resp_unauth).unwrap();
        assert!(resp_unauth.starts_with("HTTP/1.1 403 Forbidden"), "resp={resp_unauth}");
        assert!(resp_unauth.contains("local_approval_token_required"), "resp={resp_unauth}");
    }

    // Valid local token -> reaches validation and rejects "trust" with 400
    let mut s = TcpStream::connect(server.local_addr()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let req = format!(
        "POST /v1/approvals/decide HTTP/1.1\r\nHost: localhost\r\nX-PiuLink-Local-Token: {}\r\nContent-Length: {}\r\n\r\n{}",
        approval_token,
        bad_body.len(),
        bad_body
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 400 Bad Request"), "resp={resp}");
    assert!(resp.contains("invalid_approval_decision"), "resp={resp}");
    server.stop();
}

#[test]
fn sessions_disconnect_route_requires_local_token_and_reports_true_outcome() {
    use super::sessions::{ActiveSessionGuard, SessionKind};
    use std::sync::atomic::AtomicBool;

    let _term_lock = super::terminal::terminal_test_lock();
    let token = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_string();
    let peer_fp = "A".repeat(64);
    let mut server = CompanionServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        CompanionServerConfig {
            host_fingerprint: "E".repeat(64),
            paired_fingerprints: vec![peer_fp.clone()],
            local_approval_token: Some(token.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let stream_ok = Arc::new(AtomicBool::new(true));
    let stream_ok_cb = Arc::clone(&stream_ok);
    server.set_stream_disconnect_handler(move |_peer| stream_ok_cb.load(Ordering::Acquire));

    let body = format!(r#"{{"scope":"peer","fingerprint":"{peer_fp}"}}"#);

    // 1. Without local token -> 403 Forbidden
    {
        let mut s = TcpStream::connect(server.local_addr()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!(
            "POST /v1/sessions/disconnect HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 403 Forbidden"), "resp={resp}");
    }

    // 2. With local token -> disconnects active mic + file sessions and returns disconnected=true
    let mic_guard = ActiveSessionGuard::register(SessionKind::Microphone, Some(&peer_fp));
    let file_guard = ActiveSessionGuard::register(SessionKind::FileTransfer, Some(&peer_fp));
    {
        let mut s = TcpStream::connect(server.local_addr()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!(
            "POST /v1/sessions/disconnect HTTP/1.1\r\nHost: localhost\r\nX-PiuLink-Local-Token: {}\r\nContent-Length: {}\r\n\r\n{}",
            token,
            body.len(),
            body
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        let json_body = resp.split("\r\n\r\n").nth(1).unwrap_or("");
        let val: serde_json::Value = serde_json::from_str(json_body).unwrap();
        assert_eq!(val["disconnected"], serde_json::json!(true));
        assert_eq!(val["streamDisconnected"], serde_json::json!(true));
        assert_eq!(val["microphoneDisconnected"], serde_json::json!(1));
        assert_eq!(val["filesDisconnected"], serde_json::json!(1));
    }
    assert!(mic_guard.is_cancelled());
    assert!(file_guard.is_cancelled());

    // 3. When stream disconnect fails, returns disconnected=false (not hardcoded true)
    stream_ok.store(false, Ordering::Release);
    {
        let mut s = TcpStream::connect(server.local_addr()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let all_body = r#"{"scope":"all"}"#;
        let req = format!(
            "POST /v1/sessions/disconnect HTTP/1.1\r\nHost: localhost\r\nX-PiuLink-Local-Token: {}\r\nContent-Length: {}\r\n\r\n{}",
            token,
            all_body.len(),
            all_body
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        let json_body = resp.split("\r\n\r\n").nth(1).unwrap_or("");
        let val: serde_json::Value = serde_json::from_str(json_body).unwrap();
        assert_eq!(val["disconnected"], serde_json::json!(false));
        assert_eq!(val["streamDisconnected"], serde_json::json!(false));
    }

    server.stop();
}

#[test]
fn display_select_consumes_smart_super_screen_with_backward_compatibility() {
    let make_display = |device_id: &str, is_primary: bool, is_virtual: bool| LinuxDisplay {
        capture_index: if is_primary { 0 } else { 1 },
        capture_output: device_id.to_string(),
        device_id: device_id.to_string(),
        name: device_id.to_string(),
        connector: device_id.to_string(),
        backend: if is_virtual {
            DisplayBackend::DrmVirtual
        } else {
            DisplayBackend::X11
        },
        is_primary,
        is_virtual,
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        bounds: DisplayBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        },
        scale_percent: None,
        exact_scale: None,
        transform: None,
        modes: vec![DisplayMode {
            width: 1920,
            height: 1080,
            fps: 60,
        }],
    };

    let post_select = |addr: SocketAddr, body: &str| -> serde_json::Value {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!(
            "POST /v1/displays/select HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        let json_body = resp.split("\r\n\r\n").nth(1).unwrap_or("");
        serde_json::from_str(json_body).unwrap()
    };

    // Case 1: Both primary and virtual displays exist.
    let mut server = CompanionServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        CompanionServerConfig {
            host_fingerprint: "1".repeat(64),
            allow_insecure_loopback: true,
            displays: vec![
                make_display("DP-1", true, false),
                make_display("Virtual-1", false, true),
            ],
            ..Default::default()
        },
    )
    .unwrap();

    // 1a. smartSuperScreen omitted -> selects primary, omits smartSuperScreen metadata.
    let legacy = post_select(server.local_addr(), r#"{"exclusive":false}"#);
    assert_eq!(legacy["selectedDeviceId"], serde_json::json!("DP-1"));
    assert!(legacy.get("smartSuperScreen").is_none());
    assert!(legacy.get("virtualDisplayFallback").is_none());

    // 1b. smartSuperScreen=true without deviceId -> prefers virtual display.
    let smart_virtual = post_select(
        server.local_addr(),
        r#"{"exclusive":false,"smartSuperScreen":true}"#,
    );
    assert_eq!(
        smart_virtual["selectedDeviceId"],
        serde_json::json!("Virtual-1")
    );
    assert_eq!(smart_virtual["smartSuperScreen"], serde_json::json!(true));
    assert_eq!(smart_virtual["selectedIsVirtual"], serde_json::json!(true));
    assert_eq!(
        smart_virtual["virtualDisplayFallback"],
        serde_json::json!(false)
    );
    assert_eq!(
        smart_virtual["displaySelectionMode"],
        serde_json::json!("virtual")
    );

    // 1c. smartSuperScreen=true with explicit deviceId -> honors explicit display.
    let explicit = post_select(
        server.local_addr(),
        r#"{"deviceId":"DP-1","exclusive":false,"smartSuperScreen":true}"#,
    );
    assert_eq!(explicit["selectedDeviceId"], serde_json::json!("DP-1"));
    assert_eq!(explicit["smartSuperScreen"], serde_json::json!(true));
    assert_eq!(explicit["selectedIsVirtual"], serde_json::json!(false));
    assert_eq!(
        explicit["virtualDisplayFallback"],
        serde_json::json!(false)
    );
    assert_eq!(
        explicit["displaySelectionMode"],
        serde_json::json!("explicit")
    );

    server.stop();

    // Case 2: Only physical primary display exists -> smartSuperScreen=true falls back to primary.
    let mut server_no_virt = CompanionServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        CompanionServerConfig {
            host_fingerprint: "2".repeat(64),
            allow_insecure_loopback: true,
            displays: vec![make_display("DP-1", true, false)],
            ..Default::default()
        },
    )
    .unwrap();

    let fallback = post_select(
        server_no_virt.local_addr(),
        r#"{"exclusive":false,"smartSuperScreen":true}"#,
    );
    assert_eq!(fallback["selectedDeviceId"], serde_json::json!("DP-1"));
    assert_eq!(fallback["smartSuperScreen"], serde_json::json!(true));
    assert_eq!(fallback["selectedIsVirtual"], serde_json::json!(false));
    assert_eq!(
        fallback["virtualDisplayFallback"],
        serde_json::json!(true)
    );
    assert_eq!(
        fallback["displaySelectionMode"],
        serde_json::json!("primary_fallback")
    );

    server_no_virt.stop();
}

#[test]
fn transfer_pair_returns_standard_metadata_and_http_upload_streams_body() {
    let host_fp = "A5".repeat(32);
    let mut server = CompanionServer::start(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        CompanionServerConfig {
            host_fingerprint: host_fp.clone(),
            allow_insecure_loopback: true,
            ..Default::default()
        },
    )
    .unwrap();
    let addr = server.local_addr();

    // 1. POST /v1/transfer/pair returns full cross-platform metadata fields
    let pair_body = r#"{"transport":"tls-v2","deviceId":"android_dev_01","deviceName":"Pixel 9","receiverPort":48012}"#;
    let pair_req = format!(
        "POST /v1/transfer/pair HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        pair_body.len(),
        pair_body
    );
    let mut s_pair = TcpStream::connect(addr).unwrap();
    s_pair.write_all(pair_req.as_bytes()).unwrap();
    let mut pair_resp = String::new();
    s_pair.read_to_string(&mut pair_resp).unwrap();
    assert!(pair_resp.starts_with("HTTP/1.1 200 OK"), "{pair_resp}");
    let pair_json: serde_json::Value =
        serde_json::from_str(pair_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(pair_json["status"], "ready");
    assert_eq!(pair_json["transport"], "tls-v2");
    assert_eq!(pair_json["protocol"], "tls-v2");
    assert_eq!(pair_json["tls"], true);
    assert_eq!(pair_json["directoryV1"], true);
    assert_eq!(pair_json["paired"], true);
    assert_eq!(pair_json["hostFingerprint"], host_fp);
    assert_eq!(pair_json["receiverPort"], 48012);
    assert!(pair_json["token"].as_str().unwrap().len() >= 32);

    // 2. POST /v1/transfer/upload?name=... accepts payloads > MAX_BODY_BYTES (8192)
    let unique_name = format!("upload_test_{}.bin", uuid::Uuid::new_v4().simple());
    let payload = vec![b'X'; 20_000];
    let upload_hdr = format!(
        "POST /v1/transfer/upload?name={unique_name} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n",
        payload.len()
    );
    let mut s_up = TcpStream::connect(addr).unwrap();
    s_up.write_all(upload_hdr.as_bytes()).unwrap();
    s_up.write_all(&payload).unwrap();
    let mut up_resp = String::new();
    s_up.read_to_string(&mut up_resp).unwrap();
    assert!(up_resp.starts_with("HTTP/1.1 200 OK"), "{up_resp}");
    let up_json: serde_json::Value =
        serde_json::from_str(up_resp.split_once("\r\n\r\n").unwrap().1).unwrap();
    assert_eq!(up_json["ok"], true);
    assert_eq!(up_json["fileName"], unique_name);
    assert_eq!(up_json["size"], 20_000);
    if let Some(saved) = up_json["savedPath"].as_str() {
        let _ = std::fs::remove_file(saved);
    }

    server.stop();
}
