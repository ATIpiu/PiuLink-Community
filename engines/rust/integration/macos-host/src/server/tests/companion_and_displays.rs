use super::*;

#[test]
fn microphone_requires_the_windows_upgrade_and_single_exact_session_header() {
    let session = Uuid::new_v4();
    let headers = format!("Upgrade: {MICROPHONE_UPGRADE}\r\nConnection: UpGrAdE\r\nX-PiuLink-Session: {session}\r\n");
    let deadline = Instant::now() + Duration::from_secs(1);
    let request = |version: &str, headers: &str, body: &str| {
        let request = format!("GET {MICROPHONE_PATH} HTTP/{version}\r\n{headers}\r\n{body}");
        read_companion_request(&mut request.as_bytes(), deadline)
    };
    let parsed = request("1.1", &headers, "").ok().unwrap();
    assert_eq!(parsed.microphone_session, Some(session));
    assert!(parsed.body.is_empty());
    assert_eq!(
        request("1.1", &format!("{headers}Content-Length: 0\r\n"), "")
            .ok()
            .unwrap()
            .microphone_session,
        Some(session),
    );
    assert_eq!(
        request(
            "1.1",
            &headers.replace("UpGrAdE", "keep-alive, Upgrade"),
            ""
        )
        .ok()
        .unwrap()
        .microphone_session,
        Some(session),
    );
    for (version, headers, body) in [
        ("1.0", headers.clone(), ""),
        ("1.1", headers.replace(MICROPHONE_UPGRADE, "unknown"), ""),
        ("1.1", headers.replace("UpGrAdE", "keep-alive"), ""),
        (
            "1.1",
            headers.replace(&session.to_string(), &session.simple().to_string()),
            "",
        ),
        (
            "1.1",
            format!("{headers}X-PiuLink-Session: {session}\r\n"),
            "",
        ),
        (
            "1.1",
            format!("{headers}Upgrade: {MICROPHONE_UPGRADE}\r\n"),
            "",
        ),
        (
            "1.1",
            format!("{headers}Transfer-Encoding: chunked\r\n"),
            "",
        ),
        (
            "1.1",
            format!("{headers}Content-Length: 0\r\nContent-Length: 0\r\n"),
            "",
        ),
        ("1.1", headers, "early PCM"),
    ] {
        let rejection = request(version, &headers, body).err().unwrap();
        assert_eq!(
            (rejection.status, rejection.code),
            (400, "invalid_microphone_request")
        );
    }
    let mut reply = Vec::new();
    microphone_upgrade(&mut reply, "测试").unwrap();
    assert_eq!(
        reply,
        format!("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: {MICROPHONE_UPGRADE}\r\nX-PiuLink-Input: 5rWL6K+V\r\n\r\n").as_bytes(),
    );
}

#[test]
fn microphone_claim_stays_exclusive_until_its_transport_closes() {
    let device = RemoteMicrophone {
        helper: PathBuf::new(),
        uid: "test".into(),
        name: "Virtual input fixture".into(),
        default_input_route: None,
        claimed: AtomicBool::new(false),
        active: AtomicBool::new(false),
        use_probe: Mutex::new(None),
    };
    let connection = device.claim().unwrap();
    assert!(device.claim().is_none());
    device.active.store(true, Ordering::Release);
    assert!(device.claim().is_none());
    assert!(device.active.load(Ordering::Acquire));
    drop(connection);
    assert!(!device.active.load(Ordering::Acquire));
    assert!(device.claim().is_some());
}

fn paired_tls_profiles() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let fixture = tempfile::tempdir().unwrap();
    let certificate_config = fixture.path().join("fixture.cnf");
    fs::write(
        &certificate_config,
        concat!(
            "[req]\ndistinguished_name=subject\nx509_extensions=extensions\n",
            "[subject]\n[extensions]\nbasicConstraints=critical,CA:FALSE\n",
            "keyUsage=critical,digitalSignature,keyEncipherment\n",
            "extendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost\n",
        ),
    )
    .unwrap();
    let make_profile = |name: &str| {
        let path = fixture.path().join(name);
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        assert!(Command::new("/usr/bin/openssl")
            .args([
                "req",
                "-new",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-nodes",
                "-days",
                "1",
                "-subj",
                "/CN=localhost",
                "-config"
            ])
            .arg(&certificate_config)
            .arg("-out")
            .arg(path.join("host.pem"))
            .arg("-keyout")
            .arg(path.join("host-key.pem"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success());
        path
    };
    let host_profile = make_profile("host");
    let client_profile = make_profile("client");
    (fixture, host_profile, client_profile)
}

#[test]
fn microphone_tls_upgrade_accepts_pcm_only_for_the_live_owner_and_closes_after_revocation() {
    let (fixture, host_profile, client_profile) = paired_tls_profiles();
    let client_pem = fs::read(client_profile.join("host.pem")).unwrap();
    let client_cert = crate::identity::certificate(&client_pem).unwrap();
    let identity = Identity::open(&host_profile).unwrap();
    let server_cert = crate::identity::certificate(&identity.public_pem).unwrap();
    identity
        .authorize_named(
            std::str::from_utf8(&client_pem).unwrap(),
            "Microphone fixture",
        )
        .unwrap();

    let helper = fixture.path().join("fake-microphone");
    fs::write(&helper, concat!(
        "#!/bin/sh\ncase \"$1\" in\n",
        "--list) printf '%s\\n' '[{\"id\":\"BlackHole2ch_UID\",\"name\":\"Fixture loopback\"}]' ;;\n",
        "--in-use) printf 'true\\n' ;;\n",
        "--device) [ \"$2\" = BlackHole2ch_UID ] && [ \"$3\" = --default-input-route ] || exit 1;\n",
        "  : > \"${0%/*}/helper-started\"; printf 'READY\\n';\n",
        "  /bin/dd bs=640 count=1 of=\"${0%/*}/frames\" 2>/dev/null;\n",
        "  [ \"$(/usr/bin/wc -c < \"${0%/*}/frames\")\" -eq 640 ] || exit 0;\n",
        "  : > \"$4\"; /bin/cat >/dev/null; /bin/rm -- \"$4\"; : > \"${0%/*}/restored\" ;;\n",
        "*) exit 1 ;;\nesac\n",
    )).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let mut host = fixture_host(identity, &host_profile);
    let uid = microphone::SUPPORTED_UID;
    let late_helper = fixture.path().join("installed-later");
    assert!(host.ready_microphone().is_none());
    host.microphone_auto = Some((late_helper.clone(), Some(host_profile.join(microphone::ROUTE_JOURNAL))));
    assert!(host.ready_microphone().is_none());
    fs::rename(&helper, &late_helper).unwrap();
    assert_eq!(host.ready_microphone().unwrap().uid, uid);
    let host = Arc::new(host);
    let route = host_profile.join(microphone::ROUTE_JOURNAL);
    let address = network::loopback_v4();
    let channel = observed_channel(client_cert.as_ref(), address, address, Protocol::Companion);
    let session = Uuid::new_v4();

    let caps = CompanionRequest {
        method: "GET".into(), path: "/v1/capabilities".into(),
        body: Zeroizing::new(Vec::new()), microphone_session: None,
    };
    let (status, features) = host.companion_response(&caps, channel, client_cert.as_ref()).unwrap();
    assert_eq!(status, 200);
    assert_eq!(features["terminal"], false);
    assert_eq!(features["transferUpload"], host.ready_file_transfers().is_some());
    assert_eq!(features["fileReceiverPort"], host.files.as_ref().unwrap().port);
    assert_eq!(host.companion_response(&caps, channel, server_cert.as_ref()).unwrap().0, 403);

    let mut roots = rustls::RootCertStore::empty();
    roots.add(server_cert).unwrap();
    let pem = fs::read(client_profile.join("host-key.pem")).unwrap();
    let key = rustls_pemfile::private_key(&mut pem.as_slice())
        .unwrap()
        .unwrap();
    let client = Arc::new(
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_client_auth_cert(vec![client_cert.clone()], key)
            .unwrap(),
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let endpoint = listener.local_addr().unwrap();
    let request = |id| {
        let socket = TcpStream::connect(endpoint).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut stream = StreamOwned::new(
            rustls::ClientConnection::new(client.clone(), "localhost".try_into().unwrap())
                .unwrap(),
            socket,
        );
        write!(stream, "GET {MICROPHONE_PATH} HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: {MICROPHONE_UPGRADE}\r\nX-PiuLink-Session: {id}\r\n\r\n").unwrap();
        stream.flush().unwrap();
        let mut response = io::BufReader::new(stream);
        let mut headers = String::new();
        loop {
            let start = headers.len();
            assert!(response.read_line(&mut headers).unwrap() != 0);
            if &headers[start..] == "\r\n" {
                break;
            }
        }
        (headers, response)
    };

    let drained = crate::session::tests::start_prepared_fixture(
        &host.sessions,
        client_cert.as_ref(),
        Preparation {
            request: session,
            channel,
            display: 12,
        },
    );
    let state = host.microphone_status();
    assert_eq!(
        state,
        json!({"ok":true,"enabled":true,"deviceId":uid,"deviceName":"Fixture loopback","active":false})
    );
    let use_status = CompanionRequest {
        method: "POST".into(),
        path: INPUT_STATUS_PATH.into(),
        microphone_session: None,
        body: Zeroizing::new(
            serde_json::to_vec(
                &json!({"sessionId":session.to_string(),"action":"virtualMicrophoneUse"}),
            )
            .unwrap(),
        ),
    };
    assert_eq!(
        host.companion_response(&use_status, channel, client_cert.as_ref())
            .unwrap(),
        (200, json!({"supported":true, "active":true}))
    );
    let server_host = host.clone();
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (socket, _) = listener.accept().unwrap();
            server_host.serve(socket, Protocol::Companion).unwrap();
        }
    });
    let (denied, mut stale) = request(Uuid::new_v4());
    assert!(denied.starts_with("HTTP/1.1 403 Forbidden"));
    let mut denial = String::new();
    stale.read_to_string(&mut denial).unwrap();
    assert_eq!(denial, r#"{"error":"microphone_session_inactive"}"#);
    assert!(!fixture.path().join("helper-started").exists());
    assert!(!route.exists());

    let (accepted, mut active) = request(session);
    assert!(accepted.starts_with("HTTP/1.1 101 Switching Protocols"));
    assert!(accepted.contains(&format!(
        "X-PiuLink-Input: {}\r\n",
        BASE64.encode("Fixture loopback")
    )));
    assert!(fixture.path().join("helper-started").exists());
    assert!(
        !route.exists(),
        "an authorized upgrade without PCM does not route input"
    );
    let frame = [0x65; microphone::FRAME_BYTES];
    active.get_mut().write_all(&frame).unwrap();
    active.get_mut().flush().unwrap();
    let mut acknowledgement = [0; 1];
    active.read_exact(&mut acknowledgement).unwrap();
    assert_eq!(acknowledgement, [1]);
    assert_eq!(host.microphone_status()["active"], true);
    let until = Instant::now() + Duration::from_secs(1);
    while !route.exists() && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        route.exists(),
        "authorized PCM reached the optional route helper"
    );

    let paired = host.paired_devices().unwrap();
    host.change_client(paired_clients::Change::Enable(
        paired[0]["id"].as_str().unwrap(),
        false,
    ))
    .unwrap();
    assert_eq!(drained.recv_timeout(Duration::from_secs(1)), Ok(()));
    assert_eq!(active.read(&mut acknowledgement).unwrap(), 0);
    server.join().unwrap();
    assert_eq!(host.microphone_status()["active"], false);
    assert!(!route.exists());
    assert!(fixture.path().join("restored").exists());
    assert_eq!(fs::read(fixture.path().join("frames")).unwrap(), frame);
}

#[test]
fn input_status_parses_windows_actions_and_bounds_its_body() {
    let session = Uuid::new_v4();
    for action in [
        "textFocus",
        "viewportPointer",
        "viewportCaret",
        "virtualMicrophoneUse",
    ] {
        let body = json!({"sessionId":session.to_string(),"action":action}).to_string();
        assert_eq!(
            InputStatusRequest::parse(body.as_bytes()).map(|(id, _)| id),
            Some(session)
        );
    }
    for body in [
        json!({"sessionId":session.simple().to_string(),"action":"textFocus"}),
        json!({"sessionId":session.to_string(),"action":"inject"}),
        json!({"sessionId":session.to_string(),"action":true}),
        json!({"action":"textFocus"}),
    ] {
        assert!(InputStatusRequest::parse(&serde_json::to_vec(&body).unwrap()).is_none());
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    for size in [
        "".to_owned(),
        "Content-Length: 1\r\n".to_owned(),
        "Content-Length: 513\r\n".to_owned(),
    ] {
        let request = format!("POST {INPUT_STATUS_PATH} HTTP/1.1\r\n{size}\r\n");
        let rejection = read_companion_request(&mut request.as_bytes(), deadline)
            .err()
            .unwrap();
        assert_eq!((rejection.status, rejection.code), (400, "invalid_request"));
    }
}

#[test]
fn session_display_http_requires_a_bounded_content_length() {
    let deadline = Instant::now() + Duration::from_secs(1);
    for header in ["", "Content-Length: 1\r\n", "Content-Length: 1025\r\n"] {
        let wire = format!("POST {} HTTP/1.1\r\n{header}\r\n", displays::SESSION_PATH);
        let error = read_companion_request(&mut wire.as_bytes(), deadline)
            .err()
            .unwrap();
        assert_eq!((error.status, error.code), (400, "invalid_request"));
    }
    let body = format!(r#"{{"sessionId":"{}","action":"list"}}"#, Uuid::new_v4());
    let wire = format!(
        "POST {} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
        displays::SESSION_PATH,
        body.len()
    );
    let request = match read_companion_request(&mut wire.as_bytes(), deadline) {
        Ok(request) => request,
        Err(error) => panic!("valid session-display request rejected: {}", error.code),
    };
    assert_eq!(request.path, displays::SESSION_PATH);
    assert_eq!(request.body.as_slice(), body.as_bytes());
}

#[test]
fn display_lease_binds_owner_ip_nonce_and_expires_once() {
    let address: HostAddress = "127.0.0.1".parse().unwrap();
    let other_address: HostAddress = "127.0.0.2".parse().unwrap();
    let channel = Channel {
        owner: [5; 32],
        local: address,
        remote: address,
        route: ChannelRoute::Lan,
    };
    let other_owner = Channel {
        owner: [6; 32],
        ..channel
    };
    let other_remote = Channel {
        remote: other_address,
        ..channel
    };
    let other_local = Channel {
        local: other_address,
        ..channel
    };
    let request = Uuid::new_v4();
    let unrelated_request = Uuid::new_v4();
    let mut access = AccessState::default();

    assert!(access.can_prepare(request, channel, 12));
    access.prepare(request, channel, 12);
    let expiry = access.pending_display.as_ref().unwrap().expires;
    assert!(access.can_prepare(request, channel, 12));
    access.prepare(request, channel, 12);
    assert_eq!(access.pending_display.as_ref().unwrap().expires, expiry);
    assert_eq!(access.launch_display(None, channel, false), None);
    assert_eq!(access.launch_display(Some(""), channel, false), None);
    assert_eq!(access.launch_display(None, other_owner, false), Some(None));
    assert_eq!(access.launch_display(None, other_remote, false), Some(None));
    assert_eq!(access.launch_display(None, other_owner, true), None);
    assert_eq!(access.launch_display(None, other_local, false), None);
    assert!(access.can_prepare(request, channel, 13));
    assert!(!access.can_prepare(unrelated_request, other_owner, 13));
    assert!(!access.abort(request, other_owner));
    assert_eq!(access.consume(request, other_remote), None);
    assert_eq!(access.consume(request, other_local), None);
    assert_eq!(access.consume(unrelated_request, channel), None);
    assert_eq!(
        access.launch_display(Some(&request.to_string()), channel, true),
        Some(Some(Preparation {
            request,
            channel,
            display: 12
        }))
    );
    assert_eq!(access.consume(request, channel), None);
    assert!(access.abort(request, channel));

    assert!(access.can_prepare(request, channel, 12));
    access.prepare(request, channel, 12);
    access.pending_display.as_mut().unwrap().expires = Instant::now();
    assert_eq!(access.consume(request, channel), None);
    assert!(access.can_prepare(unrelated_request, other_owner, 13));
    access.prepare(unrelated_request, other_owner, 13);
    assert!(access.abort(unrelated_request, other_owner));
    assert!(access.pending_display.is_none());
}

#[test]
fn same_owner_can_supersede_stale_pending_display_lease_while_other_owner_is_blocked() {
    let address = network::loopback_v4();
    let owner_a = observed_channel(b"owner-a", address, address, Protocol::Companion);
    let owner_b = observed_channel(b"owner-b", address, address, Protocol::Companion);
    let first_request = Uuid::new_v4();
    let retry_request = Uuid::new_v4();
    let other_request = Uuid::new_v4();
    let mut access = AccessState::default();

    assert!(access.can_prepare(first_request, owner_a, 12));
    access.prepare(first_request, owner_a, 12);

    // A different owner must still be blocked with 409 display_preparing.
    assert!(!access.can_prepare(other_request, owner_b, 12));

    // The same owner can supersede its own stale pending lease with a new requestId/display.
    assert!(access.can_prepare(retry_request, owner_a, 13));
    access.prepare(retry_request, owner_a, 13);

    // The old lease is replaced and cannot be consumed; the new lease succeeds.
    assert_eq!(access.consume(first_request, owner_a), None);
    assert!(!access.can_prepare(other_request, owner_b, 13));
    assert_eq!(
        access.consume(retry_request, owner_a),
        Some(Preparation {
            request: retry_request,
            channel: owner_a,
            display: 13,
        })
    );
    assert!(access.can_prepare(other_request, owner_b, 13));
}

#[test]
fn tunnel_preparation_requires_exact_launch_lease_and_cannot_be_reused() {
    let address = network::loopback_v4();
    let lan = observed_channel(b"certificate", address, address, Protocol::GameStreamTls);
    let tunnel = observed_channel(b"certificate", address, address, Protocol::TunnelCompanion);
    assert_ne!(lan.route, tunnel.route);
    assert_eq!(tunnel.route, ChannelRoute::Tunnel);
    let request = Uuid::new_v4();
    let request_text = request.to_string();
    let mut access = AccessState::default();
    access.prepare(request, tunnel, 12);
    assert!(!access.abort(request, lan));
    assert!(!access.is_tunnel_launch(Some(&Uuid::new_v4().to_string()), lan));
    assert!(!access.is_tunnel_launch(
        Some(&request_text),
        Channel {
            owner: [0; 32],
            ..lan
        }
    ));
    assert!(access.is_tunnel_launch(Some(&request_text), lan));
    assert_eq!(access.launch_display(Some(&request_text), lan, true), None);
    assert_eq!(
        access.launch_display(Some(&request_text), tunnel, true),
        Some(Some(Preparation {
            request,
            channel: tunnel,
            display: 12
        }))
    );
    assert_eq!(
        access.launch_display(Some(&request_text), tunnel, true),
        None
    );

    access.prepare(request, tunnel, 12);
    access.close_tunnel();
    assert!(!access.is_tunnel_launch(Some(&request_text), lan));
    assert_eq!(
        access.launch_display(Some(&request_text), tunnel, true),
        None
    );
}

#[test]
fn companion_request_parser_bounds_and_rejects_ambiguous_framing() {
    let request = b"POST /v1/displays/select HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}";
    let deadline = Instant::now() + Duration::from_secs(1);
    let decoded = read_companion_request(&mut &request[..], deadline)
        .ok()
        .unwrap();
    assert_eq!(decoded.method, "POST");
    assert_eq!(decoded.path, "/v1/displays/select");
    assert_eq!(decoded.body.as_slice(), b"{}");

    for (request, status) in [
        (b"POST /v1/displays/lease HTTP/1.1\r\n\r\n".as_slice(), 411),
        (b"POST /v1/displays/lease HTTP/1.1\r\nContent-Length: 4097\r\n\r\n", 413),
        (b"POST /v1/displays/lease HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}", 400),
        (b"POST /v1/displays/lease HTTP/1.1\r\nTransfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n{}", 400),
        (b"POST /v1/displays/lease HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}more", 400),
    ] {
        assert_eq!(read_companion_request(&mut &request[..], deadline).err().unwrap().status, status);
    }
    assert_eq!(
        read_companion_request(&mut &[b'A'; COMPANION_HEADER_LIMIT][..], deadline)
            .err()
            .unwrap()
            .status,
        431
    );
}

#[test]
fn input_access_observes_live_state_and_prompts_only_on_explicit_request() {
    use std::cell::Cell;

    let allowed = Cell::new(false);
    let preflight = || allowed.get();
    let unexpected_prompt = || panic!("Status must not display the permission prompt");
    assert_eq!(
        input_access_result(false, preflight, unexpected_prompt),
        json!({"ok": true, "allowed": false}),
    );
    assert_eq!(
        input_access_result(true, preflight, || {
            // The system can open Settings before the owner actually enables access.
            false
        }),
        json!({"ok": true, "allowed": false}),
    );
    allowed.set(true);
    assert_eq!(
        input_access_result(false, preflight, unexpected_prompt),
        json!({"ok": true, "allowed": true}),
    );
    assert_eq!(
        input_access_result(true, preflight, unexpected_prompt),
        json!({"ok": true, "allowed": true}),
    );
}

#[test]
fn clipboard_http_allows_its_extended_body_limit_without_widening_other_routes() {
    let deadline = Instant::now() + Duration::from_secs(1);
    let body = format!(
        r#"{{"sessionId":"{}","sequence":9,"text":"{}"}}"#,
        Uuid::new_v4(),
        "字".repeat(32_768)
    );
    let request = format!(
        "POST {} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
        clipboard::PATH,
        body.len(),
    );
    let decoded = read_companion_request(&mut request.as_bytes(), deadline)
        .ok()
        .unwrap();
    assert!(clipboard::Request::parse(&decoded.body).is_some());
    let oversized = format!(
        "POST {} HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        clipboard::PATH,
        clipboard::MAX_JSON + 1
    );
    assert_eq!(
        read_companion_request(&mut oversized.as_bytes(), deadline)
            .err()
            .unwrap()
            .code,
        "invalid_clipboard",
    );
    let selection = format!(
        "POST /v1/displays/select HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    assert_eq!(
        read_companion_request(&mut selection.as_bytes(), deadline)
            .err()
            .unwrap()
            .status,
        413
    );
}

#[test]
fn device_access_only_reveals_the_password_on_explicit_request() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("host");
    let host = fixture_host(prepare_profile(&profile).unwrap(), &profile);
    let password = Uuid::new_v4().to_string();
    let set = json!({"enabled": true, "password": password}).to_string();
    let verify = json!({"password": password}).to_string();
    for (command, payload) in [
        ("device-access-set", set.as_str()),
        ("device-access", ""),
        ("device-access-verify-password", verify.as_str()),
    ] {
        let result = host.device_access_command(command, payload).unwrap();
        assert!(result.get("currentPassword").is_none());
        assert_eq!(result["hasPassword"], true);
    }
    assert!(host.device_access_command("device-access-reveal-password", "extra").is_err());
    let result = host.device_access_command("device-access-reveal-password", "").unwrap();
    assert!(result["currentPassword"].as_str() == Some(&password));
    drop(host);
    fs::remove_file(profile.join("device-access.secret")).unwrap();
    let host = fixture_host(prepare_profile(&profile).unwrap(), &profile);
    assert!(host.device_access_command("device-access-reveal-password", "").unwrap()["currentPassword"].is_null());
}

#[test]
fn super_screen_isolate_command_persists_preference_and_updates_sessions() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("host");
    let host = fixture_host(prepare_profile(&profile).unwrap(), &profile);
    assert!(!host.super_screen_isolate_enabled());
    assert_eq!(
        host.super_screen_isolate_command(std::iter::empty()),
        json!({"ok": true, "enabled": false})
    );
    assert_eq!(
        host.super_screen_isolate_command(["true"].into_iter()),
        json!({"ok": true, "enabled": true})
    );
    assert!(host.super_screen_isolate_enabled());
    let persisted: bool =
        serde_json::from_slice(&fs::read(profile.join("super-screen-isolate.json")).unwrap())
            .unwrap();
    assert!(persisted);
    assert_eq!(
        host.super_screen_isolate_command(["false"].into_iter()),
        json!({"ok": true, "enabled": false})
    );
    assert!(!host.super_screen_isolate_enabled());
    let persisted_off: bool =
        serde_json::from_slice(&fs::read(profile.join("super-screen-isolate.json")).unwrap())
            .unwrap();
    assert!(!persisted_off);
    assert_eq!(
        host.super_screen_isolate_command(["invalid"].into_iter())["ok"],
        false
    );
}

#[test]
fn tunnel_display_lease_accepts_ipv4_and_ipv6_loopback_families_without_403() {
    let v4: HostAddress = "127.0.0.1".parse().unwrap();
    let v6: HostAddress = "::1".parse().unwrap();
    let non_loopback: HostAddress = "10.0.0.2".parse().unwrap();
    let owner = b"tunnel-owner";
    let other_owner = b"other-owner";
    let tunnel_v4 = observed_channel(owner, v4, v4, Protocol::TunnelCompanion);
    let tunnel_v6 = observed_channel(owner, v6, v6, Protocol::TunnelCompanion);
    assert_eq!(tunnel_v4.route, ChannelRoute::Tunnel);
    assert_eq!(tunnel_v6.route, ChannelRoute::Tunnel);
    assert_eq!(
        observed_channel(owner, v4, non_loopback, Protocol::TunnelCompanion).route,
        ChannelRoute::Unavailable
    );

    let request = Uuid::new_v4();
    let mut access = AccessState::default();
    access.prepare(request, tunnel_v4, 12);

    // GameStream TLS arriving on ::1 loopback with the same owner & request ID must match the
    // Tunnel lease instead of failing with 403 prepared display lease invalid.
    let gs_v6 = Channel {
        owner: tunnel_v4.owner,
        local: v6,
        remote: v6,
        route: ChannelRoute::Lan,
    };
    assert!(access.is_tunnel_launch(Some(&request.to_string()), gs_v6));
    let other_gs_v6 = Channel {
        owner: certificate_owner(other_owner),
        ..gs_v6
    };
    assert!(!access.is_tunnel_launch(Some(&request.to_string()), other_gs_v6));

    let consumed = access.launch_display(
        Some(&request.to_string()),
        Channel {
            route: ChannelRoute::Tunnel,
            ..gs_v6
        },
        true,
    );
    assert!(consumed.is_some());
}

#[test]
fn transfer_routes_enforce_permanent_trust_authorized_roots_and_joint_diagnostics_upload() {
    std::env::set_var("PIULINK_DISABLE_JOINT_DIAG_NET", "1");
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("host");
    let host = fixture_host(prepare_profile(&profile).unwrap(), &profile);
    host.authority
        .configure(true, Some("HostPass#2026"))
        .unwrap();

    let inbox_dir = host.files.as_ref().unwrap().inbox.clone();
    fs::create_dir_all(&inbox_dir).unwrap();
    let safe_file = inbox_dir.join("welcome.txt");
    fs::write(&safe_file, b"safe inbox payload").unwrap();
    let hidden_ssh = inbox_dir.join(".ssh");
    fs::create_dir_all(&hidden_ssh).unwrap();
    let hidden_key = hidden_ssh.join("id_ed25519");
    fs::write(&hidden_key, b"PRIVATE KEY").unwrap();
    let outside_secret = directory.path().join("outside-secret.txt");
    fs::write(&outside_secret, b"OUTSIDE").unwrap();
    let escape_link = inbox_dir.join("escape.txt");
    std::os::unix::fs::symlink(&outside_secret, &escape_link).unwrap();

    // 1. Temporary / device-access-only peer (not permanently trusted)
    let guest_identity = prepare_profile(&directory.path().join("guest-client")).unwrap();
    host.identity
        .authorize_device_access(
            std::str::from_utf8(&guest_identity.public_pem).unwrap(),
            "Temp Guest",
        )
        .unwrap();
    let guest_cert = crate::identity::certificate(&guest_identity.public_pem).unwrap();
    let loopback = network::loopback_v4();
    let guest_channel =
        observed_channel(guest_cert.as_ref(), loopback, loopback, Protocol::Companion);

    let roots_req = CompanionRequest {
        method: "GET".into(),
        path: "/v1/transfer/roots".into(),
        body: Zeroizing::new(Vec::new()),
        microphone_session: None,
    };
    let (status, guest_roots_body) = host
        .companion_response(&roots_req, guest_channel, guest_cert.as_ref())
        .unwrap();
    assert_eq!(status, 200);
    let guest_roots = guest_roots_body["roots"].as_array().unwrap();
    assert!(guest_roots.iter().all(|r| r["kind"] == "inbox"));
    assert!(guest_roots.iter().all(|r| r["path"] != "/"));

    let list_inbox_req = CompanionRequest {
        method: "POST".into(),
        path: "/v1/transfer/list".into(),
        body: Zeroizing::new(
            serde_json::to_vec(&json!({ "path": inbox_dir.to_str().unwrap() })).unwrap(),
        ),
        microphone_session: None,
    };
    assert_eq!(
        host.companion_response(&list_inbox_req, guest_channel, guest_cert.as_ref())
            .unwrap(),
        (403, json!({"error": "permanent_trust_required"}))
    );

    // 2. Permanently trusted peer
    let trusted_identity = prepare_profile(&directory.path().join("trusted-client")).unwrap();
    host.identity
        .authorize_named(
            std::str::from_utf8(&trusted_identity.public_pem).unwrap(),
            "Trusted Mac",
        )
        .unwrap();
    let trusted_cert = crate::identity::certificate(&trusted_identity.public_pem).unwrap();
    host.authority
        .grant_trust_for_paired(certificate_owner(trusted_cert.as_ref()), "Trusted Mac")
        .unwrap();
    let trusted_channel = observed_channel(
        trusted_cert.as_ref(),
        loopback,
        loopback,
        Protocol::Companion,
    );

    assert!(!host.inbox_upload_authorized(guest_channel, guest_cert.as_ref()));
    assert!(host.inbox_upload_authorized(trusted_channel, trusted_cert.as_ref()));
    let mut ssh = CompanionRequest {
        method: "GET".into(),
        path: "/v1/ssh".into(),
        body: Zeroizing::new(Vec::new()),
        microphone_session: None,
    };
    let (status, body) = host.companion_response(&ssh, guest_channel, guest_cert.as_ref()).unwrap();
    assert_eq!(status, 403);
    assert!(body.get("username").is_none());
    let (status, body) = host.companion_response(&ssh, trusted_channel, trusted_cert.as_ref()).unwrap();
    match status {
        200 => {
            assert_eq!(body["enabled"], true);
            assert_eq!(body["port"], 22);
            assert!(body["username"].as_str().is_some_and(|user| !user.is_empty() && user != "root"));
        }
        503 => {
            assert_eq!(body["enabled"], false);
            assert!(body.get("username").is_none());
            assert!(body.get("port").is_none());
        }
        _ => panic!("unexpected ssh availability status {status}"),
    }
    ssh.path = "/v1/terminal/sessions".into();
    let (status, body) = host.companion_response(&ssh, trusted_channel, trusted_cert.as_ref()).unwrap();
    assert_eq!(status, 404);
    assert_eq!(body["sshProfile"], "/v1/ssh");
    let (status, trusted_roots_body) = host
        .companion_response(&roots_req, trusted_channel, trusted_cert.as_ref())
        .unwrap();
    assert_eq!(status, 200);
    let trusted_roots = trusted_roots_body["roots"].as_array().unwrap();
    let home_str = env::var("HOME").unwrap_or_default();
    for root in trusted_roots {
        let p = root["path"].as_str().unwrap();
        assert_ne!(p, "/", "must never expose system root /");
        if !home_str.is_empty() {
            assert_ne!(p, home_str, "must never expose bare $HOME");
        }
    }

    let (list_status, list_body) = host
        .companion_response(&list_inbox_req, trusted_channel, trusted_cert.as_ref())
        .unwrap();
    assert_eq!(list_status, 200);
    let entries = list_body["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "welcome.txt");
    assert!(list_body["parent"].is_null());

    for forbidden_path in [
        "/",
        outside_secret.to_str().unwrap(),
        hidden_key.to_str().unwrap(),
        escape_link.to_str().unwrap(),
        profile.to_str().unwrap(),
    ] {
        let bad_req = CompanionRequest {
            method: "POST".into(),
            path: "/v1/transfer/list".into(),
            body: Zeroizing::new(serde_json::to_vec(&json!({ "path": forbidden_path })).unwrap()),
            microphone_session: None,
        };
        let (st, err_val) = host
            .companion_response(&bad_req, trusted_channel, trusted_cert.as_ref())
            .unwrap();
        assert_eq!((st, &err_val), (403, &json!({"error": "access_denied"})));
    }

    // 3. Joint diagnostics upload endpoint
    let diag_req = CompanionRequest {
        method: "POST".into(),
        path: "/v1/diagnostics/upload".into(),
        body: Zeroizing::new(
            serde_json::to_vec(&json!({
                "correlationId": "deadbeef001122334455",
                "clientPlatform": "macos-client",
                "clientReportId": "deadbeef001122334455"
            }))
            .unwrap(),
        ),
        microphone_session: None,
    };
    let (diag_status, diag_body) = host
        .companion_response(&diag_req, trusted_channel, trusted_cert.as_ref())
        .unwrap();
    assert_eq!(diag_status, 200);
    assert_eq!(
        diag_body,
        json!({
            "ok": true,
            "accepted": true,
            "correlationId": "deadbeef001122334455",
            "hostPlatform": "macos-host"
        })
    );
}

#[test]
fn companion_upload_streams_only_to_configured_inbox_with_permanent_trust() {
    let (_fixture, host_profile, client_profile) = paired_tls_profiles();
    let client_pem = fs::read(client_profile.join("host.pem")).unwrap();
    let client_cert = crate::identity::certificate(&client_pem).unwrap();
    let identity = Identity::open(&host_profile).unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(crate::identity::certificate(&identity.public_pem).unwrap()).unwrap();
    identity.authorize_named(std::str::from_utf8(&client_pem).unwrap(), "Upload fixture").unwrap();
    let host = Arc::new(fixture_host(identity, &host_profile));
    let inbox = host.files.as_ref().unwrap().inbox.clone();
    let pem = fs::read(client_profile.join("host-key.pem")).unwrap();
    let key = rustls_pemfile::private_key(&mut pem.as_slice()).unwrap().unwrap();
    let client = Arc::new(rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_client_auth_cert(vec![client_cert.clone()], key).unwrap());
    let send = |name: &str, payload: &[u8], expect: bool| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let socket = TcpStream::connect(addr).unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let server_host = host.clone();
        let server = thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            server_host.serve(socket, Protocol::Companion).unwrap();
        });
        let mut stream = StreamOwned::new(
            rustls::ClientConnection::new(client.clone(), "localhost".try_into().unwrap()).unwrap(),
            socket,
        );
        let header = if expect { "Expect: 100-continue\r\n" } else { "" };
        write!(stream, "POST /v1/transfer/upload HTTP/1.1\r\nX-PiuLink-Filename: {name}\r\nX-PiuLink-Path: /outside/escape.txt\r\n{header}Content-Length: {}\r\n\r\n", payload.len()).unwrap();
        if expect {
            stream.flush().unwrap();
            let mut ack = [0; 25];
            stream.read_exact(&mut ack).unwrap();
            assert_eq!(&ack, b"HTTP/1.1 100 Continue\r\n\r\n");
        }
        stream.write_all(payload).unwrap();
        stream.flush().unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        server.join().unwrap();
        reply
    };
    let data = vec![0xa7; 196_613];
    let filename = "%E6%B5%8B%20a%25.bin";
    assert!(send(filename, &data, true).starts_with("HTTP/1.1 200"));
    assert_eq!(fs::read(inbox.join("测 a%.bin")).unwrap(), data);
    assert!(send(filename, b"other", false).starts_with("HTTP/1.1 200"));
    assert_eq!(fs::read(inbox.join("测 a% (2).bin")).unwrap(), b"other");
    for invalid in ["%2E%2E%2Fkey", "%5Cpath", ".hidden", "%FF", "%0D", "broken%"] {
        assert!(send(invalid, b"", false).starts_with("HTTP/1.1 400"));
    }
    assert_eq!(fs::read_dir(&inbox).unwrap().count(), 2);
    host.files.as_ref().unwrap().ready.store(false, Ordering::Release);
    assert!(send("refused.bin", b"", false).starts_with("HTTP/1.1 503"));
    assert!(!inbox.join("refused.bin").exists());
}
