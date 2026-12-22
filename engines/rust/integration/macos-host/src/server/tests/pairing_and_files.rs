use super::*;

#[test]
fn revoke_remembered_trust_keeps_the_pinned_client_and_clears_its_prepared_access() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("host");
    let identity = prepare_profile(&profile).unwrap();
    let client = prepare_profile(&directory.path().join("fixture-client")).unwrap();
    let certificate = crate::identity::certificate(&client.public_pem).unwrap();
    let owner = certificate_owner(certificate.as_ref());
    let fingerprint = "AB".repeat(32);
    // Materialize a remembered signing-key binding in a disposable profile.
    let authority = Authority::open(
        &profile,
        &enrollment_transport::host_spki(&identity).unwrap(),
    )
    .unwrap();
    authority.configure(true, None).unwrap();
    let state_path = profile.join("device-access.json");
    let mut state: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    state["devices"] = json!([{
        "key": fingerprint,
        "certificate": owner,
        "name": "Fixture client",
        "trusted": true
    }]);
    fs::write(state_path, serde_json::to_vec(&state).unwrap()).unwrap();

    let host = fixture_host(identity, &profile);
    host.identity
        .authorize_device_access(
            std::str::from_utf8(&client.public_pem).unwrap(),
            "Fixture client",
        )
        .unwrap();
    let loopback = network::loopback_v4();
    let channel = observed_channel(
        certificate.as_ref(),
        loopback,
        loopback,
        Protocol::Companion,
    );
    let request = Uuid::new_v4();
    let (sender, receiver) = mpsc::sync_channel(1);
    {
        let mut access = host.access.lock().unwrap();
        access.prepare(request, channel, 7);
        access.approval = Some(PendingApproval {
            id: Uuid::new_v4(),
            owner,
            can_trust: true,
            sender: Some(sender),
        });
    }
    assert_eq!(
        host.device_access_command("device-access", "").unwrap()["trustedDevices"],
        json!([{"fingerprint": fingerprint, "certFingerprint": hex::encode_upper(owner), "name": "Fixture client"}]),
    );
    let updated = host
        .device_access_command("device-access-revoke-trust", &fingerprint)
        .unwrap();
    assert_eq!(updated["trustedDevices"], json!([]));
    assert_eq!(updated["enabled"], true);
    assert!(host.admitted(certificate.as_ref()).unwrap());
    assert_eq!(host.paired_devices().unwrap().len(), 1);
    assert!(host.access.lock().unwrap().pending_display.is_none());
    assert!(matches!(
        receiver.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
    let launch = Query::from([
        ("appid".into(), "1".into()),
        ("piulinkprepared".into(), request.to_string()),
    ]);
    assert_eq!(
        host.launch(certificate.as_ref(), loopback, loopback, launch, false)
            .unwrap()
            .0,
        403
    );
}

#[test]
fn unpair_all_clears_both_pairing_modes_and_active_access() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("host");
    let host = fixture_host(prepare_profile(&profile).unwrap(), &profile);
    let legacy = prepare_profile(&directory.path().join("legacy")).unwrap();
    let protected = prepare_profile(&directory.path().join("protected")).unwrap();
    host.identity
        .authorize_named(std::str::from_utf8(&legacy.public_pem).unwrap(), "Legacy")
        .unwrap();
    host.identity
        .authorize_device_access(
            std::str::from_utf8(&protected.public_pem).unwrap(),
            "Protected",
        )
        .unwrap();
    host.authority.configure(true, None).unwrap();
    host.authority
        .mint_invitation(Ipv4Addr::LOCALHOST.into())
        .unwrap();

    let protected_cert = crate::identity::certificate(&protected.public_pem).unwrap();
    let address = network::loopback_v4();
    let channel = observed_channel(
        protected_cert.as_ref(),
        address,
        address,
        Protocol::Companion,
    );
    let request = Uuid::new_v4();
    host.access.lock().unwrap().prepare(request, channel, 12);
    let ended = crate::session::tests::start_prepared_fixture(
        &host.sessions,
        protected_cert.as_ref(),
        Preparation {
            request,
            channel,
            display: 12,
        },
    );
    let files = host.files.as_ref().unwrap();
    let pair: PairRequest = serde_json::from_value(json!({"deviceId":"fixture-peer"})).unwrap();
    let token = files
        .peers
        .bind(protected_cert.as_ref(), pair, None)
        .unwrap()
        .unwrap();
    let canceled = Arc::new(AtomicBool::new(false));
    files.jobs.lock().unwrap().insert(request, canceled.clone());

    assert!(host
        .device_command("unpair-all", ["extra"].into_iter())
        .is_err());
    assert_eq!(host.paired_devices().unwrap().len(), 2);
    assert!(host
        .device_command("unpair-all", std::iter::empty())
        .unwrap()
        .is_empty());
    assert!(host.paired_devices().unwrap().is_empty());
    assert!(host.authority.enabled());
    assert!(!host.authority.invitation_active());
    assert!(host.access.lock().unwrap().pending_display.is_none());
    assert!(canceled.load(Ordering::Acquire));
    assert_eq!(ended.recv_timeout(Duration::from_secs(1)), Ok(()));
    assert!(!files
        .peers
        .validate(protected_cert.as_ref(), "fixture-peer", token.as_str()));
    assert!(TransferPeers::open(&profile).unwrap().list().is_empty());
    assert!(!profile.join(BULK_UNPAIR_MARKER).exists());
    assert!(host
        .device_command("unpair-all", std::iter::empty())
        .unwrap()
        .is_empty());
}

#[test]
fn interrupted_unpair_all_denies_existing_peers_and_recovers_before_startup() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("host");
    let host = fixture_host(prepare_profile(&profile).unwrap(), &profile);
    let client = prepare_profile(&directory.path().join("client")).unwrap();
    host.identity
        .authorize_named(std::str::from_utf8(&client.public_pem).unwrap(), "Client")
        .unwrap();
    let cert = crate::identity::certificate(&client.public_pem).unwrap();
    let peers = &host.files.as_ref().unwrap().peers;
    let pair: PairRequest = serde_json::from_value(json!({"deviceId":"fixture-peer"})).unwrap();
    peers.bind(cert.as_ref(), pair, None).unwrap().unwrap();

    let registry = profile.join("file-transfer-peers.json");
    let saved = profile.join("saved-registry");
    fs::rename(&registry, &saved).unwrap();
    fs::create_dir(&registry).unwrap();
    assert_eq!(
        host.revoke_all_clients().unwrap_err().to_string(),
        BULK_UNPAIR_PENDING
    );
    assert!(profile.join(BULK_UNPAIR_MARKER).is_file());
    assert_eq!(host.paired_devices().unwrap().len(), 1);
    assert!(!host.admitted(cert.as_ref()).unwrap());
    assert!(!host.transfer_authorized(cert.as_ref()));
    drop(host);

    fs::remove_dir(&registry).unwrap();
    fs::rename(&saved, &registry).unwrap();
    let identity = prepare_profile(&profile).unwrap();
    let authority = Authority::open(
        &profile,
        &enrollment_transport::host_spki(&identity).unwrap(),
    )
    .unwrap();
    recover_bulk_unpair(&profile, &identity, &authority).unwrap();
    assert!(!identity.authorized_for_mode(cert.as_ref(), true).unwrap());
    assert!(!identity.authorized_for_mode(cert.as_ref(), false).unwrap());
    assert!(TransferPeers::open(&profile).unwrap().list().is_empty());
    assert!(!profile.join(BULK_UNPAIR_MARKER).exists());
}

#[test]
#[ignore = "requires a private LAN interface with TCP 48012 and 48013 free"]
fn paired_lan_receiver_fallback_port_gets_the_file_and_acknowledges_it() {
    let address = *enrollment_transport::invitation_addresses(Ipv4Addr::UNSPECIFIED.into())
        .first()
        .expect("private LAN address");
    let _occupied = TcpListener::bind((address, transfer::PORT)).unwrap();
    let root = tempfile::tempdir().unwrap();
    let host_profile = root.path().join("host");
    let receiver_profile = root.path().join("receiver");
    let host = fixture_host(prepare_profile(&host_profile).unwrap(), &host_profile);
    let receiver = Arc::new(prepare_profile(&receiver_profile).unwrap());
    host.identity
        .authorize_named(
            std::str::from_utf8(&receiver.public_pem).unwrap(),
            "Windows fixture",
        )
        .unwrap();
    receiver
        .authorize_named(
            std::str::from_utf8(&host.identity.public_pem).unwrap(),
            "Mac fixture",
        )
        .unwrap();
    let receiver_cert = crate::identity::certificate(&receiver.public_pem).unwrap();
    let host_cert = crate::identity::certificate(&host.identity.public_pem).unwrap();
    let source = SocketAddr::from((address, 0)).into();
    let channel = observed_channel(receiver_cert.as_ref(), source, source, Protocol::Companion);
    let device = "windows-fixture";
    let request = CompanionRequest {
        method: "POST".into(),
        path: transfer_peers::PAIR_PATH.into(),
        body: Zeroizing::new(
            serde_json::to_vec(
                &json!({"deviceId":device,"transport":"tls-v2","receiverPort":48013}),
            )
            .unwrap(),
        ),
        microphone_session: None,
    };
    let (status, reply) = host
        .companion_response(&request, channel, receiver_cert.as_ref())
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(reply["receiverPort"], 48013);
    assert_eq!(reply["port"], 48012);
    let token = reply["token"].as_str().unwrap().to_owned();
    let peer = host
        .ready_file_transfers()
        .unwrap()
        .peers
        .get(&hex::encode(channel.owner))
        .unwrap();
    let inbox = receiver_profile.join("inbox");
    let accepted_certificate = host_cert.clone();
    let listener = Receiver::start(
        SocketAddr::from((address, 48013)),
        inbox.clone(),
        move || receiver.tls(),
        move |cert, id, presented| {
            cert == accepted_certificate.as_ref() && id == device && presented == token
        },
    )
    .unwrap();
    let targets: Vec<_> = peer.lan_addresses().map(SendEndpoint::lan).collect();
    let path = root.path().join("fixture.txt");
    let contents = b"paired alternate port receipt";
    fs::write(&path, contents).unwrap();
    transfer::send_file(
        &path,
        SendTarget {
            endpoints: &targets,
            fingerprint: channel.owner,
            device_id: device,
            token: &peer.token,
        },
        &TransferIdentity::load(&host_profile).unwrap(),
        |cert| host.transfer_authorized(cert),
        &AtomicBool::new(false),
        |_, _| {},
    )
    .unwrap();
    assert_eq!(fs::read(inbox.join("fixture.txt")).unwrap(), contents);
    drop(listener);
}

#[test]
fn file_tunnel_scopes_both_directions_to_the_live_offer_and_paired_certificate() {
    let root = tempfile::tempdir().unwrap();
    let host_profile = root.path().join("host");
    let first_profile = root.path().join("first-phone");
    let second_profile = root.path().join("second-phone");
    let identity = prepare_profile(&host_profile).unwrap();
    let host_cert = crate::identity::certificate(&identity.public_pem).unwrap();
    let host_owner = certificate_owner(host_cert.as_ref());
    let first = prepare_profile(&first_profile).unwrap();
    let second = prepare_profile(&second_profile).unwrap();
    first
        .authorize_named(std::str::from_utf8(&identity.public_pem).unwrap(), "Host")
        .unwrap();
    let host = Arc::new(fixture_host(identity, &host_profile));
    host.authority.configure(true, None).unwrap();
    let invite = Uuid::new_v4();
    host.authority.mint_tunnel_invitation().unwrap();
    host.access.lock().unwrap().invitation = Some(ActiveInvitation {
        id: invite,
        address: None,
        expires_at_unix_seconds: invitations_expiry().unwrap(),
    });
    let first_cert = crate::identity::certificate(&first.public_pem).unwrap();
    let first_owner = certificate_owner(first_cert.as_ref());
    let second_cert = crate::identity::certificate(&second.public_pem).unwrap();
    let second_owner = certificate_owner(second_cert.as_ref());
    let first_route = Uuid::new_v4();
    let second_route = Uuid::new_v4();
    let command = |name: &str, owner: [u8; 32], route: Uuid, port: Option<u16>| {
        let mut payload = json!({
            "inviteId": invite.to_string(),
            "routeId": route.to_string(),
            "peerFingerprint": hex::encode(owner),
        });
        if let Some(port) = port {
            payload["port"] = json!(port);
        }
        host.file_tunnel_command(name, &payload.to_string())
    };
    let first_port = command("file-tunnel-open", first_owner, first_route, None)
        .unwrap()
        .unwrap();
    let second_port = command("file-tunnel-open", second_owner, second_route, None)
        .unwrap()
        .unwrap();
    assert_ne!(first_port, second_port);
    assert_ne!(first_port, transfer::PORT);
    let pair = CompanionRequest {
        method: "POST".into(),
        path: transfer_peers::PAIR_PATH.into(),
        body: Zeroizing::new(
            br#"{"deviceId":"phone-fixture","deviceName":"Phone","transport":"tls-v2","receiverPort":48013,"directoryV1":true}"#
                .to_vec(),
        ),
        microphone_session: None,
    };
    let channel = |cert| {
        observed_channel(
            cert,
            network::loopback_v4(),
            network::loopback_v4(),
            Protocol::TunnelCompanion,
        )
    };
    assert_eq!(
        host.companion_response(&pair, channel(first_cert.as_ref()), first_cert.as_ref())
            .unwrap()
            .0,
        403
    );

    let first_transfer = TransferIdentity::load(&first_profile).unwrap();
    let inbound = root.path().join("inbound.txt");
    fs::write(&inbound, b"over a private ingress").unwrap();
    let upload = |port, token: &str| {
        let endpoints = [SendEndpoint::lan(SocketAddr::from((
            Ipv4Addr::LOCALHOST,
            port,
        )))];
        transfer::send_file(
            &inbound,
            SendTarget {
                endpoints: &endpoints,
                fingerprint: host_owner,
                device_id: "phone-fixture",
                token,
            },
            &first_transfer,
            |cert| cert == host_cert.as_ref(),
            &AtomicBool::new(false),
            |_, _| {},
        )
    };
    assert!(upload(first_port, &"X".repeat(44)).is_err());
    for peer in [&first, &second] {
        host.identity
            .authorize_device_access(
                &String::from_utf8(peer.public_pem.clone()).unwrap(),
                "Phone",
            )
            .unwrap();
    }
    let (status, pairing) = host
        .companion_response(&pair, channel(first_cert.as_ref()), first_cert.as_ref())
        .unwrap();
    assert_eq!(status, 200);
    assert_eq!(pairing["port"], transfer::PORT);
    assert_eq!(pairing["directoryV1"], true);
    assert!(pairing.get("receiverPort").is_none());
    {
        let access = host.access.lock().unwrap();
        assert!(access.file_tunnels[&first_route]
            .directory_v1
            .load(Ordering::Acquire));
        assert!(!access.file_tunnels[&second_route]
            .directory_v1
            .load(Ordering::Acquire));
    }
    let token = pairing["token"].as_str().unwrap();
    let files = host.ready_file_transfers().unwrap();
    assert!(files
        .peers
        .get(&hex::encode(first_owner))
        .unwrap()
        .lan_addresses()
        .next()
        .is_none());
    assert!(
        upload(second_port, token).is_err(),
        "other offer accepted the first cert"
    );
    assert!(
        upload(first_port, &"X".repeat(44)).is_err(),
        "wrong token was accepted"
    );
    upload(first_port, token).unwrap();
    assert_eq!(
        fs::read(files.inbox.join("inbound.txt")).unwrap(),
        b"over a private ingress"
    );

    let phone_inbox = root.path().join("phone-inbox");
    let reverse_token = token.to_owned();
    let reverse = Receiver::start(
        SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        phone_inbox.clone(),
        move || first.tls(),
        move |cert, id, token| {
            certificate_owner(cert) == host_owner
                && id == "phone-fixture"
                && token == reverse_token
        },
    )
    .unwrap();
    let reverse_port = reverse.local_addr().port();
    assert_eq!(
        command(
            "file-tunnel-register",
            first_owner,
            first_route,
            Some(first_port)
        ),
        Err("route_conflict")
    );
    assert_eq!(
        command(
            "file-tunnel-register",
            second_owner,
            first_route,
            Some(reverse_port)
        ),
        Err("route_inactive")
    );
    command(
        "file-tunnel-register",
        first_owner,
        first_route,
        Some(reverse_port),
    )
    .unwrap();
    command("file-tunnel-remove", second_owner, first_route, None).unwrap();
    let outbound = root.path().join("outbound.txt");
    fs::write(&outbound, b"over a paired reverse route").unwrap();
    let args = json!({ "peerId": hex::encode(first_owner), "path": outbound });
    let job = Uuid::new_v4();
    host.start_file_send(job, &args.to_string()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while files.jobs.lock().unwrap().contains_key(&job) {
        assert!(Instant::now() < deadline, "reverse transfer timeout");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fs::read(phone_inbox.join("outbound.txt")).unwrap(),
        b"over a paired reverse route"
    );

    let folder = root.path().join("outbound-folder");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("nested.txt"), b"folder over the reverse route").unwrap();
    let args = json!({ "peerId": hex::encode(first_owner), "path": folder, "directory": true });
    let job = Uuid::new_v4();
    host.start_file_send(job, &args.to_string()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while files.jobs.lock().unwrap().contains_key(&job) {
        assert!(
            Instant::now() < deadline,
            "reverse directory transfer timeout"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        fs::read(phone_inbox.join("outbound-folder/nested.txt")).unwrap(),
        b"folder over the reverse route"
    );

    let closed = host.access.lock().unwrap().file_tunnels[&first_route]
        .receiver
        .stop_token();
    command("file-tunnel-remove", first_owner, first_route, None).unwrap();
    assert!(closed.load(Ordering::Acquire));
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, first_port)).is_err());
    assert_eq!(
        host.start_file_send(Uuid::new_v4(), &args.to_string()),
        Err("directory_unsupported")
    );
    assert_eq!(
        host.companion_response(&pair, channel(first_cert.as_ref()), first_cert.as_ref())
            .unwrap()
            .0,
        403
    );
    assert!(host
        .access
        .lock()
        .unwrap()
        .file_tunnels
        .contains_key(&second_route));
    host.invitation_command("invite-revoke", &invite.to_string())
        .unwrap();
    host.reap_file_tunnels();
    assert!(host.access.lock().unwrap().file_tunnels.is_empty());
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, second_port)).is_err());
    assert_eq!(
        command("file-tunnel-open", first_owner, Uuid::new_v4(), None),
        Err("invitation_inactive")
    );
}
