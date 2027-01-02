use super::*;

#[test]
fn live_stream_mode_requires_current_output_session_and_supported_mac_limits() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    let identity = prepare_profile(&profile).unwrap();
    let peer = prepare_profile(&root.path().join("peer")).unwrap();
    identity
        .authorize_named(
            std::str::from_utf8(&peer.public_pem).unwrap(),
            "Mode fixture",
        )
        .unwrap();
    let peer = crate::identity::certificate(&peer.public_pem).unwrap();
    let mut host = fixture_host(identity, &profile);
    let capture = root.path().join("capture-fixture");
    fs::write(
        &capture,
        "#!/bin/sh\nif [ \"$1\" = \"--display-modes\" ]; then\n  printf '%s\\n' '{\"displayId\":12,\"current\":{\"id\":1,\"width\":1920,\"height\":1080,\"pixelWidth\":1920,\"pixelHeight\":1080,\"refreshRate\":60.0},\"modes\":[{\"id\":1,\"width\":1920,\"height\":1080,\"pixelWidth\":1920,\"pixelHeight\":1080,\"refreshRate\":60.0}]}'\nelse\n  printf '%s\\n' '[{\"id\":12,\"width\":1920,\"height\":1080,\"main\":true}]'\nfi\n",
    )
    .unwrap();
    fs::set_permissions(&capture, fs::Permissions::from_mode(0o700)).unwrap();
    host.sessions = Sessions::new(
        capture,
        DEFAULT_GAMESTREAM_PORT,
        CodecSupport::AVC_ONLY,
        None,
    );
    let session = Uuid::new_v4();
    let address = network::loopback_v4();
    let channel = observed_channel(peer.as_ref(), address, address, Protocol::Companion);
    let drained = crate::session::tests::start_prepared_fixture(
        &host.sessions,
        peer.as_ref(),
        Preparation {
            request: session,
            channel,
            display: 12,
        },
    );
    let post = |body: Value, route| {
        let request = CompanionRequest {
            method: "POST".into(),
            path: displays::SESSION_PATH.into(),
            microphone_session: None,
            body: Zeroizing::new(serde_json::to_vec(&body).unwrap()),
        };
        host.companion_response(&request, route, peer.as_ref())
            .unwrap()
    };
    let (status, listing) = post(
        json!({"sessionId":session.to_string(),"action":"list"}),
        channel,
    );
    assert_eq!(status, 200);
    assert_eq!(listing["captureDesktop"], Value::Null);
    assert_eq!(listing["virtualDesktop"], Value::Null);
    let key = listing["outputs"][0]["key"].as_str().unwrap();
    assert_eq!(
        key,
        hex::encode(displays::output_key(&host.identity.id, 12))
    );
    let mode = |lease: Uuid, key: &str, width, fps| json!({"sessionId":lease.to_string(),"action":"stream-mode","key":key,"width":width,"height":1080,"fps":fps});
    for (command, route, status, error) in [
        (
            mode(session, "macos:12", 1920, 60),
            channel,
            400,
            "invalid_request",
        ),
        (
            mode(Uuid::new_v4(), key, 1920, 60),
            channel,
            403,
            "session_required",
        ),
        (
            mode(session, key, 1920, 60),
            Channel {
                remote: "127.0.0.2".parse().unwrap(),
                ..channel
            },
            403,
            "session_required",
        ),
        (
            mode(
                session,
                &hex::encode(displays::output_key(&host.identity.id, 13)),
                1920,
                60,
            ),
            channel,
            409,
            "outputs_changed",
        ),
        (
            mode(session, key, 8192, 60),
            channel,
            409,
            "outputs_changed",
        ),
        (
            mode(session, key, 8194, 60),
            channel,
            400,
            "invalid_request",
        ),
        (
            mode(session, key, 1920, 241),
            channel,
            400,
            "invalid_request",
        ),
    ] {
        assert_eq!(post(command, route), (status, json!({"error":error})));
    }
    host.sessions.shutdown();
    assert_eq!(drained.try_recv(), Ok(()));
}

#[test]
fn owner_virtual_commands_refuse_removing_a_prepared_or_streaming_display() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    let mut host = fixture_host(prepare_profile(&profile).unwrap(), &profile);
    host.virtual_displays = Arc::new(Mutex::new(crate::virtual_displays::tests::fixture(
        root.path(),
        true,
    )));
    let list = || host.virtual_display_command("virtual-list", std::iter::empty());
    assert_eq!(list(), json!({"ok":true,"available":true,"reason":null,"displays":[]}));
    let created =
        host.virtual_display_command("virtual-create", ["1280", "720", "60"].into_iter());
    assert_eq!(
        created,
        json!({"ok":true,"available":true,"reason":null,"displays":[{"id":1280,"width":1280,"height":720,"fps":60}]})
    );
    let request = Uuid::new_v4();
    let address = network::loopback_v4();
    let owner = b"virtual fixture";
    let channel = observed_channel(owner, address, address, Protocol::Companion);
    host.access.lock().unwrap().prepare(request, channel, 1280);
    let remove = || host.virtual_display_command("virtual-remove", ["1280"].into_iter());
    assert_eq!(remove()["error"], "display_in_use");
    let preparation = host
        .access
        .lock()
        .unwrap()
        .consume(request, channel)
        .unwrap();
    let drained =
        crate::session::tests::start_prepared_fixture(&host.sessions, owner, preparation);
    assert_eq!(remove()["error"], "display_in_use");
    host.sessions.shutdown();
    assert_eq!(drained.try_recv(), Ok(()));
    assert_eq!(remove(), json!({"ok":true,"available":true,"reason":null,"displays":[]}));
    assert!(root.path().join("released-1280").exists());
}

#[test]
fn disabling_a_device_preserves_its_id_but_revokes_tls_trust_until_enabled() {
    let directory = tempfile::tempdir().unwrap();
    let host_profile = directory.path().join("host");
    let identity = prepare_profile(&host_profile).unwrap();
    let client = prepare_profile(&directory.path().join("client")).unwrap();
    let client_pem = std::str::from_utf8(&client.public_pem).unwrap();
    let client_cert = crate::identity::certificate(&client.public_pem).unwrap();
    identity.authorize_named(client_pem, "Test device").unwrap();
    let mut host = fixture_host(identity, &host_profile);
    assert_eq!(
        host.microphone_status(),
        json!({
            "ok":true,"enabled":false,"deviceId":null,"deviceName":null,"active":false
        })
    );
    let address = network::loopback_v4();
    let channel = observed_channel(client_cert.as_ref(), address, address, Protocol::Companion);
    let loopback = host.server_info(address, address, true);
    assert!(loopback.contains("<PairStatus>1</PairStatus>"));
    assert!(loopback.contains("<PiuLinkCompanionPort>48011</PiuLinkCompanionPort>"));
    host.port = 45689;
    host.companion_port = 45711;
    assert!(
        host.server_info(address, address, false)
            .contains("<PiuLinkCompanionPort>45711</PiuLinkCompanionPort>")
    );
    host.port = DEFAULT_GAMESTREAM_PORT;
    let mac_tag = loopback
        .split_once("<mac>")
        .and_then(|(_, rest)| rest.split_once("</mac>"))
        .map(|(m, _)| m)
        .unwrap_or("");
    assert_eq!(mac_tag.len(), 17, "expected 17-char MAC in <mac>{mac_tag}</mac>");
    for body in [
        json!({"sessionId":Uuid::new_v4().to_string(),"action":"list"}),
        json!({"sessionId":Uuid::new_v4().to_string(),"action":"capture","key":"macos:12"}),
        json!({"sessionId":Uuid::new_v4().to_string(),"action":"capture","key":"macos:12","exclusive":true}),
        json!({"sessionId":Uuid::new_v4().to_string(),"action":"create","expectedCount":0}),
    ] {
        let session_display = CompanionRequest {
            method: "POST".into(),
            path: displays::SESSION_PATH.into(),
            body: Zeroizing::new(serde_json::to_vec(&body).unwrap()),
            microphone_session: None,
        };
        assert_eq!(
            host.companion_response(&session_display, channel, client_cert.as_ref())
                .unwrap(),
            (403, json!({"error": "session_required"})),
        );
    }
    let asset = |host: &Host, suffix: &str, owner: Option<&[u8]>| {
        let bytes = format!("GET /appasset{suffix} HTTP/1.1\r\n\r\n").into_bytes();
        let request_len = bytes.len();
        let mut stream = io::Cursor::new(bytes);
        host.request(
            &mut stream,
            address,
            address,
            owner,
            Instant::now() + REQUEST_TIMEOUT,
        )
        .unwrap();
        stream.into_inner().split_off(request_len)
    };
    let desktop = asset(&host, "?appid=1", Some(client_cert.as_ref()));
    assert!(desktop.starts_with(b"HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n"));
    assert!(desktop.ends_with(DESKTOP_ART));
    let path = directory.path().join("No cover.app");
    fs::create_dir_all(path.join("Contents")).unwrap();
    fs::write(path.join("Contents/Info.plist"), "<plist><dict/></plist>").unwrap();
    let published = host
        .catalog
        .publish(&json!({"name":"No cover","path":path}).to_string())
        .unwrap();
    let missing_cover = format!("?appid={}", published[1].id);
    for suffix in ["", "?appid=unknown", "?appid=20260824", &missing_cover] {
        let response = asset(&host, suffix, Some(client_cert.as_ref()));
        assert!(response.ends_with(b"<root status_code=\"404\"></root>"));
    }
    assert!(asset(&host, "?appid=1", None).ends_with(b"<root status_code=\"403\"></root>"));
    for (action, status, error) in [
        ("textFocus", 403, "session_required"),
        ("viewportPointer", 403, "session_required"),
        ("viewportCaret", 403, "session_required"),
        ("virtualMicrophoneUse", 403, "session_required"),
    ] {
        let input_status = CompanionRequest {
            method: "POST".into(),
            path: INPUT_STATUS_PATH.into(),
            body: Zeroizing::new(
                serde_json::to_vec(
                    &json!({"sessionId": Uuid::new_v4().to_string(), "action": action}),
                )
                .unwrap(),
            ),
            microphone_session: None,
        };
        assert_eq!(
            host.companion_response(&input_status, channel, client_cert.as_ref())
                .unwrap(),
            (status, json!({"error":error})),
        );
    }
    let probe = CompanionRequest {
        method: "POST".into(),
        path: clipboard::PATH.into(),
        body: Zeroizing::new(
            serde_json::to_vec(&json!({"sessionId": Uuid::new_v4().to_string()})).unwrap(),
        ),
        microphone_session: None,
    };
    assert_eq!(
        host.companion_response(&probe, channel, client_cert.as_ref())
            .unwrap(),
        (404, json!({"error":"unsupported"}))
    );
    // No actual clipboard process is called for an inactive session.
    host.clipboard = Some(directory.path().join("missing fixture helper"));
    assert_eq!(
        host.companion_response(&probe, channel, client_cert.as_ref())
            .unwrap(),
        (403, json!({"error":"session_required"}))
    );
    let mut file_request = CompanionRequest {
        method: "POST".into(),
        path: transfer_peers::PAIR_PATH.into(),
        body: Zeroizing::new(
            br#"{"deviceId":"android-12345678","deviceName":"Test phone"}"#.to_vec(),
        ),
        microphone_session: None,
    };
    assert_eq!(
        host.companion_response(&file_request, channel, client_cert.as_ref())
            .unwrap(),
        (409, json!({"error":"transfer_update_required"})),
    );
    file_request.body = Zeroizing::new(
        br#"{"deviceId":"android-12345678","deviceName":"Test phone","transport":"tls-v2","refreshOnly":true}"#.to_vec()
    );
    let (status, file_pair) = host
        .companion_response(&file_request, channel, client_cert.as_ref())
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(file_pair["status"], "ready");
    assert_eq!(file_pair["transport"], "tls-v2");
    assert_eq!(file_pair["port"], transfer::PORT);
    assert!(file_pair.get("receiverPort").is_none());
    let token = file_pair["token"].as_str().unwrap();
    let windows_binding = |port| CompanionRequest {
        method: "POST".into(),
        path: transfer_peers::PAIR_PATH.into(),
        body: Zeroizing::new(
            serde_json::to_vec(&json!({
                "deviceId":"android-12345678","deviceName":"Test phone","transport":"tls-v2",
                "receiverPort":port,
            }))
            .unwrap(),
        ),
        microphone_session: None,
    };
    let (status, alternately_bound) = host
        .companion_response(&windows_binding(48013), channel, client_cert.as_ref())
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(alternately_bound["receiverPort"], 48013);
    assert_eq!(alternately_bound["port"], transfer::PORT);
    assert_eq!(alternately_bound["token"], token);
    assert_eq!(
        host.companion_response(&windows_binding(48014), channel, client_cert.as_ref())
            .unwrap(),
        (400, json!({"error":"invalid_request"})),
    );
    assert!(host.files.as_ref().unwrap().peers.validate(
        client_cert.as_ref(),
        "android-12345678",
        token
    ));
    let device = host
        .device_command("devices", std::iter::empty())
        .unwrap()
        .remove(0);
    let id = device["id"].as_str().unwrap();
    assert!(host
        .device_command("device-enabled", [id, "False"].into_iter())
        .is_err());
    assert_eq!(host.identity.tls().unwrap().1, [client_cert.clone()]);
    host.access
        .lock()
        .unwrap()
        .prepare(Uuid::new_v4(), channel, 12);

    let disabled = host
        .device_command("device-enabled", [id, "false"].into_iter())
        .unwrap();
    assert_eq!(
        disabled,
        [json!({"id": id, "name": "Test device", "enabled": false, "fingerprint": device["fingerprint"]})]
    );
    assert!(!host.identity.authorized(client_cert.as_ref()).unwrap());
    assert!(asset(&host, "?appid=1", Some(client_cert.as_ref()))
        .ends_with(b"<root status_code=\"403\"></root>"));
    assert!(host.identity.tls().is_err());
    assert_eq!(
        host.companion_response(&file_request, channel, client_cert.as_ref())
            .unwrap(),
        (403, json!({"error":"device_not_paired"})),
    );
    assert!(!host.files.as_ref().unwrap().peers.validate(
        client_cert.as_ref(),
        "android-12345678",
        token
    ));
    assert!(host.access.lock().unwrap().pending_display.is_none());
    drop(host);

    let identity = prepare_profile(&host_profile).unwrap();
    assert!(!identity.authorized(client_cert.as_ref()).unwrap());
    let host = fixture_host(identity, &host_profile);
    assert_eq!(
        host.device_command("devices", std::iter::empty()).unwrap(),
        disabled
    );
    assert_eq!(
        host.device_command("device-enabled", [id, "true"].into_iter())
            .unwrap(),
        [device]
    );
    assert_eq!(host.identity.tls().unwrap().1, [client_cert.clone()]);
    let (status, repaired) = host
        .companion_response(&file_request, channel, client_cert.as_ref())
        .unwrap();
    assert_eq!(status, 200);
    assert_ne!(repaired["token"], file_pair["token"]);
}

#[test]
fn protected_enrollment_is_not_a_legacy_pin_pairing() {
    let directory = tempfile::tempdir().unwrap();
    let host_profile = directory.path().join("host");
    let identity = prepare_profile(&host_profile).unwrap();
    let protected = prepare_profile(&directory.path().join("protected")).unwrap();
    let legacy = prepare_profile(&directory.path().join("legacy")).unwrap();
    let protected_pem = std::str::from_utf8(&protected.public_pem).unwrap();
    let legacy_pem = std::str::from_utf8(&legacy.public_pem).unwrap();
    let protected_cert = crate::identity::certificate(&protected.public_pem).unwrap();
    let legacy_cert = crate::identity::certificate(&legacy.public_pem).unwrap();

    identity
        .authorize_device_access(protected_pem, "Protected device")
        .unwrap();
    identity
        .authorize_named(legacy_pem, "Legacy device")
        .unwrap();
    identity
        .authorize_device_access(legacy_pem, "Keep legacy admission")
        .unwrap();
    drop(identity);

    let mut identity = None;
    for _ in 0..20 {
        match prepare_profile(&host_profile) {
            Ok(reopened) => {
                identity = Some(reopened);
                break;
            }
            Err(err) if err.to_string().contains("os error 35") => {
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(err) => panic!("prepare_profile failed: {err:#}"),
        }
    }
    let identity = identity.expect("reopen host profile after dropping identity");
    assert_eq!(
        identity.tls_for_mode(false).unwrap().1,
        [legacy_cert.clone()]
    );
    assert_eq!(
        identity.tls_for_mode(true).unwrap().1,
        [protected_cert.clone(), legacy_cert]
    );
    assert!(!identity
        .authorized_for_mode(protected_cert.as_ref(), false)
        .unwrap());
    assert!(identity
        .authorized_for_mode(protected_cert.as_ref(), true)
        .unwrap());

    identity
        .authorize_named(protected_pem, "An explicitly PIN-paired device")
        .unwrap();
    assert!(identity
        .authorized_for_mode(protected_cert.as_ref(), false)
        .unwrap());
}

#[test]
fn display_option_is_an_explicit_nonzero_u32() {
    let helper = std::env::current_exe().unwrap();
    let parse = |display: Option<&str>| {
        let mut args = vec![
            "--profile".into(),
            "profile".into(),
            "--capture".into(),
            helper.to_string_lossy().into_owned(),
        ];
        if let Some(value) = display {
            args.extend(["--display-id".into(), value.into()]);
        }
        Options::parse(args)
    };
    assert_eq!(parse(None).unwrap().display, None);
    assert_eq!(parse(Some("4294967295")).unwrap().display, Some(u32::MAX));
    for invalid in ["0", "-1", "4294967296", "unknown"] {
        assert!(parse(Some(invalid)).is_err());
    }
}

#[test]
fn managed_ports_follow_profile_without_moving_companion_or_file_transfer() {
    let profile = tempfile::tempdir().unwrap();
    let helper = env::current_exe().unwrap();
    let inbox = profile.path().join("inbox");
    let parse = |extra: &[&str]| {
        Options::parse(
            [
                "--profile", profile.path().to_str().unwrap(),
                "--capture", helper.to_str().unwrap(),
                "--file-inbox", inbox.to_str().unwrap(),
            ]
            .into_iter()
            .chain(extra.iter().copied())
            .map(str::to_string),
        )
        .unwrap()
    };
    let ports = |options: Options| (options.port, options.companion_port, options.file_port);
    assert_eq!(ports(parse(&[])), (48989, 48011, Some(48012)));
    fs::write(profile.path().join("host.conf"),
        "\u{feff}# port = 45600\nPORT = 48011\nport = 49989\n").unwrap();
    assert_eq!(ports(parse(&[])), (49989, 48011, Some(48012)));
    assert_eq!(ports(parse(&["--port", "47989", "--managed-ports"])), (47989, 48011, Some(48012)));
    assert_eq!(ports(parse(&["--port", "49180"])), (49180, 49202, Some(49203)));
    assert!(valid_managed_port(65514));
    assert!(!valid_managed_port(65515));
    assert!(!valid_managed_port(47990)); // RTSP overlaps the Companion listener.
    assert!(!valid_managed_port(48018)); // TLS overlaps the private Companion listener.
}

#[test]
fn headless_capture_requires_isolated_loopback_and_private_fixture_profile() {
    let temp = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let profile = temp.path().join("profile");
    let helper = env::current_exe().unwrap();
    let parse = |bind: Option<&str>, port: &str, profile: &Path, extra: &[&str]| {
        let mut args = vec![
            "--headless-capture".into(),
            "--profile".into(),
            profile.to_string_lossy().into_owned(),
            "--capture".into(),
            helper.to_string_lossy().into_owned(),
            "--port".into(),
            port.into(),
        ];
        if let Some(bind) = bind {
            args.extend(["--bind".into(), bind.into()]);
        }
        args.extend(extra.iter().map(|value| (*value).to_owned()));
        Options::parse(args)
    };
    let localhost = Some("127.0.0.1");
    assert!(
        parse(localhost, "49180", &profile, &[])
            .unwrap()
            .headless_capture
    );
    assert!(
        parse(Some("::1"), "49180", &profile, &[])
            .unwrap()
            .headless_capture
    );
    assert!(parse(Some("::"), "49180", &profile, &[]).is_err());
    assert!(parse(Some("::1%1"), "49180", &profile, &[]).is_err());
    assert!(parse(None, "49180", &profile, &[]).is_err());
    assert!(parse(Some("0.0.0.0"), "49180", &profile, &[]).is_err());
    assert!(parse(localhost, "47989", &profile, &[]).is_err());
    assert!(parse(localhost, "48989", &profile, &[]).is_err());
    assert!(parse(localhost, "49180", &profile, &["--managed-ports"]).is_err());
    assert!(parse(localhost, "49180", Path::new("profile"), &[]).is_err());
    assert!(parse(localhost, "49180", &profile, &["--display-id", "10"]).is_err());
    assert!(parse(localhost, "49180", &profile, &["--clipboard", "true"]).is_err());
    fs::create_dir(&profile).unwrap();
    assert!(parse(localhost, "49180", &profile, &[]).is_err());
    fs::remove_dir(&profile).unwrap();
    std::os::unix::fs::symlink(temp.path().join("absent"), &profile).unwrap();
    assert!(parse(localhost, "49180", &profile, &[]).is_err());
    fs::remove_file(&profile).unwrap();
    fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(parse(localhost, "49180", &profile, &[]).is_err());
}

#[test]
fn capture_probe_enables_only_verified_codec_profiles() {
    for output in [
        b"".as_slice(),
        b"h264",
        b"hevc",
        b"h264 HEVC HDR",
        b"h264 hevc-main10",
        b"av1",
        b"h264 av1-main10",
        b"h264 AV1",
    ] {
        assert_eq!(codec_support(output), CodecSupport::AVC_ONLY);
    }
    let support = codec_support(b"h264 hevc\n");
    assert_eq!(support.flags(), 0x101);
    assert_eq!(codec_support(b"h264 hevc hevc-main10\n").flags(), 0x301);
    assert_eq!(
        codec_support(b"h264 hevc hevc-main10 hevc-444").flags(),
        0x80301
    );
    assert_eq!(
        codec_support(b"h264 hevc hevc-main10 hevc-444-main10").flags(),
        0x100301
    );
    let mut description = String::new();
    support.describe(&mut description);
    assert_eq!(description, "sprop-parameter-sets=AAAAAU\n");
    // Software AV1 is disabled by default on macOS (unless PIULINK_MACOS_ENABLE_SW_AV1=1).
    let av1 = codec_support(b"h264 av1\n");
    assert_eq!(av1.flags(), 0x1);
    assert_eq!(
        codec_support(b"h264 hevc hevc-main10 av1\n").flags(),
        0x301
    );
    assert_eq!(av1.max_hevc_luma(), 0);
    description.clear();
    av1.describe(&mut description);
    assert_eq!(description, "");
}

#[test]
fn prepare_profile_recovers_empty_or_partial_identity_without_state() {
    let root = tempfile::tempdir().unwrap();

    let empty_profile = root.path().join("empty-cert");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&empty_profile)
        .unwrap();
    fs::write(empty_profile.join("host.pem"), b"").unwrap();
    let host = prepare_profile(&empty_profile).unwrap();
    assert!(!host.public_pem.is_empty());
    assert!(!host.id.is_empty());
    assert!(non_empty_file(&empty_profile.join("host.pem")).unwrap());
    assert!(non_empty_file(&empty_profile.join("host-key.pem")).unwrap());

    let partial_profile = root.path().join("partial-cert");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&partial_profile)
        .unwrap();
    fs::write(partial_profile.join("host.pem"), b"partial").unwrap();
    let host = prepare_profile(&partial_profile).unwrap();
    assert!(!host.public_pem.is_empty());
    assert!(!host.id.is_empty());
    assert!(non_empty_file(&partial_profile.join("host.pem")).unwrap());
    assert!(non_empty_file(&partial_profile.join("host-key.pem")).unwrap());
}

#[test]
fn prepare_profile_refuses_to_rotate_when_state_exists_and_key_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("state-without-key");
    fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
    fs::write(
        profile.join("state.json"),
        br#"{"root":{"uniqueid":"11111111-1111-1111-1111-111111111111","named_devices":[]}}"#,
    )
    .unwrap();
    fs::write(profile.join("host.pem"), b"partial").unwrap();

    let err = prepare_profile(&profile).err().unwrap();
    assert!(
        err.to_string()
            .contains("Host certificate and private key must both exist"),
        "unexpected error: {err:#}"
    );
    assert_eq!(fs::read(profile.join("host.pem")).unwrap(), b"partial");
    assert!(!profile.join("host-key.pem").try_exists().unwrap());
}

#[test]
fn parse_configured_port_uses_last_valid_entry() {
    assert_eq!(
        parse_configured_port("port = 49100\nport = 49989\n"),
        Some(49989)
    );
}
