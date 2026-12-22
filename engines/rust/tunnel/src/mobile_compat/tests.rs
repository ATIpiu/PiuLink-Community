use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rustls::{pki_types::PrivateKeyDer, StreamOwned};
use std::{
    io::{BufReader, ErrorKind, Read, Write},
    net::SocketAddr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

#[test]
fn classifies_legacy_owner_approval_disconnects() {
    for kind in [ErrorKind::UnexpectedEof, ErrorKind::ConnectionReset] {
        assert_eq!(
            owner_approval_wait_failure(kind, Duration::from_millis(23_999)),
            Some("ApprovalInterrupted")
        );
        assert_eq!(
            owner_approval_wait_failure(kind, Duration::from_secs(24)),
            Some("ApprovalTimedOut")
        );
    }
    assert_eq!(
        owner_approval_wait_failure(ErrorKind::TimedOut, Duration::from_secs(70)),
        Some("ApprovalTimedOut")
    );
    assert_eq!(
        owner_approval_wait_failure(ErrorKind::InvalidData, Duration::from_secs(60)),
        None
    );
}

fn windows_super_inventory(exclusive: bool) -> serde_json::Value {
    serde_json::json!({"exclusiveDisplay": exclusive, "supportsSessionDisplays": true, "supportsSessionOutputKeys": true,
        "managedVirtualDisplay": {"deviceId": WINDOWS_MANAGED_DISPLAY, "enabled": exclusive}})
}

fn windows_super_reply(exclusive: bool) -> serde_json::Value {
    let mut value = serde_json::json!({"createStatus": "managed", "encodedVideo": {"width": 1920, "height": 1200, "fps": 60},
        "outputs": [
            {"key": "a".repeat(64), "name": "Physical", "active": !exclusive, "capture": !exclusive, "virtual": false},
            {"key": "b".repeat(64), "name": "Super Screen", "active": exclusive, "capture": exclusive, "virtual": true},
        ]});
    if !exclusive {
        value["captureDesktop"] = serde_json::json!({"key": "a".repeat(64),
            "current": {"width": 1920,"height": 1200,"fps": 60},
            "modes": [{"width": 1920,"height": 1200,"fps": 60},{"width": 1600,"height": 900,"fps": 60}]});
    }
    value
}

#[test]
fn windows_super_screen_requires_a_managed_target_and_confirmed_topology() {
    assert_eq!(windows_display_capabilities(windows_super_inventory(false).to_string().as_bytes()).unwrap(), (false, true));
    assert!(windows_display_capabilities(br#"{"exclusiveDisplay":false}"#).is_err());
    assert_eq!(windows_display_capabilities(br#"{"exclusiveDisplay":false,"supportsSessionDisplays":true,"supportsSessionOutputKeys":true}"#).unwrap(), (false, false));
    let mut reply = windows_super_reply(true);
    assert!(decode_windows_super_screen(reply.to_string().as_bytes(), true, true).unwrap().enabled);
    reply["outputs"][0]["active"] = serde_json::json!(true);
    assert!(decode_windows_super_screen(reply.to_string().as_bytes(), true, true).is_err());
    let mut reply = windows_super_reply(false);
    reply["encodedVideo"]["width"] = serde_json::json!(1919);
    assert!(decode_windows_super_screen(reply.to_string().as_bytes(), false, false).is_err());
}

#[test]
fn paired_host_uses_reachable_address_after_a_refused_address() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let available = listener.local_addr().unwrap();
    let inactive = SocketAddr::from(([127, 0, 0, 2], available.port()));
    let client = connect_resolved(&[inactive, available], Duration::from_secs(3)).unwrap();
    assert_eq!(client.peer_addr().unwrap(), available);
}

#[test]
fn connect_resolved_prefers_ipv4_before_link_local_ipv6() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let ipv4 = listener.local_addr().unwrap();
    let link_local_v6 = SocketAddr::from(([0xfe80, 0, 0, 0, 0, 0, 0, 1], ipv4.port()));
    let client = connect_resolved(&[link_local_v6, ipv4], Duration::from_secs(3)).unwrap();
    assert_eq!(client.peer_addr().unwrap(), ipv4);
}

#[test]
fn matching_desktop_alone_does_not_confirm_video_resize() {
    let mode = WindowsDesktopMode { width: 1920, height: 1200, fps: 60 };
    let mut reply = windows_super_reply(false);
    let read = |body: &serde_json::Value| {
        decode_windows_super_screen(body.to_string().as_bytes(), false, false).unwrap()
    };
    assert!(read(&reply).confirms_video_size(mode));
    reply["encodedVideo"]["height"] = 1080.into();
    assert!(!read(&reply).confirms_video_size(mode));
    reply.as_object_mut().unwrap().remove("encodedVideo");
    let legacy = read(&reply);
    assert_eq!(legacy.video.height, 1200);
    assert!(!legacy.confirms_video_size(mode));
}

#[test]
fn windows_automatic_capture_does_not_infer_an_output_from_the_active_topology() {
    let mut reply = windows_super_reply(false);
    reply["outputs"][0]["capture"] = serde_json::json!(false);
    assert_eq!(
        decode_windows_super_screen(reply.to_string().as_bytes(), false, true).err().as_deref(),
        Some(WINDOWS_CAPTURE_UNIDENTIFIED)
    );
}

#[test]
fn desktop_preparation_waits_past_session_grace_only_for_host_approved_conflicts() {
    let at_grace = Duration::from_secs(12);
    for reason in ["stream_active", "display_recovering", "display_preparing"] {
        let conflict = desktop_prepare_conflict(409, reason);
        assert_eq!(conflict, Some(reason));
        assert!(retry_prepared_desktop(at_grace, conflict, true));
        assert!(!retry_prepared_desktop(at_grace, conflict, false));
        assert!(!retry_prepared_desktop(
            DESKTOP_PREPARE_RETRY_LIMIT,
            conflict,
            true,
        ));
    }
    for (status, reason) in [(409, "retained_application"), (403, "stream_active"), (200, "")] {
        assert!(!retry_prepared_desktop(
            at_grace,
            desktop_prepare_conflict(status, reason),
            true,
        ));
    }
}

fn mac_live_display_fixture(second: bool, capture_allowed: bool) -> serde_json::Value {
    serde_json::json!({
        "outputs":[
            {"key": "A".repeat(64), "name":"主显示器", "active":true, "virtual":false,
                "capture":!second, "captureAllowed":true, "removeAllowed":false},
            {"key": "b".repeat(64), "name":"显示器 2", "active":true, "virtual":false,
                "capture":second, "captureAllowed":capture_allowed, "removeAllowed":false}
        ],
        "virtualCount":null, "createStatus":"unsupported", "virtualDesktop":null, "captureDesktop":null,
        "encodedVideo":{"width":1280,"height":720,"fps":30},
    })
}

fn decode_mac_live_fixture(value: &serde_json::Value) -> Result<MacLiveDisplayState, String> {
    MacLiveDisplayState::decode(&serde_json::to_vec(value).unwrap())
}

#[test]
fn mac_capture_response_requires_explicit_capability_unique_keys_and_one_capture() {
    let fixture = mac_live_display_fixture(false, true);
    assert_eq!(decode_mac_live_fixture(&fixture).unwrap().current(), "a".repeat(64));
    let mut windows_like = fixture.clone();
    windows_like["outputs"][0].as_object_mut().unwrap().remove("captureAllowed");
    assert!(decode_mac_live_fixture(&windows_like).is_err());
    let mut duplicate_key = fixture.clone();
    duplicate_key["outputs"][1]["key"] = serde_json::json!("a".repeat(64));
    assert!(decode_mac_live_fixture(&duplicate_key).is_err());
    let mut duplicate_capture = fixture.clone();
    duplicate_capture["outputs"][1]["capture"] = serde_json::json!(true);
    assert!(decode_mac_live_fixture(&duplicate_capture).is_err());
    let mut inactive_capture = fixture;
    inactive_capture["outputs"][0]["active"] = serde_json::json!(false);
    assert!(decode_mac_live_fixture(&inactive_capture).is_err());
}

#[test]
fn mac_capture_checks_selection_and_same_encoded_mode_before_confirming() {
    let before = mac_live_display_fixture(false, true);
    let after = mac_live_display_fixture(true, true);
    let (current, target, unknown) = ("a".repeat(64), "b".repeat(64), "c".repeat(64));
    let reject_capture = |key: Option<&str>| match key {
        None => decode_mac_live_fixture(&before),
        Some(_) => panic!("Unexpected capture mutation for a stale or invalid selection"),
    };
    for selection in [
        (unknown.as_str(), target.as_str()),
        (current.as_str(), current.as_str()),
        (current.as_str(), unknown.as_str()),
    ] {
        assert!(mac_session_display_operation(reject_capture, Some(selection)).is_err());
    }
    assert!(mac_session_display_operation(
        |key| if key.is_none() {
            decode_mac_live_fixture(&mac_live_display_fixture(false, false))
        } else {
            panic!("Attempted disabled capture")
        },
        Some((&current, &target)),
    ).is_err());
    let mut resized = after.clone();
    resized["encodedVideo"]["width"] = serde_json::json!(1920);
    for incorrect in [&before, &resized] {
        assert!(mac_session_display_operation(
            |key| decode_mac_live_fixture(if key.is_some() { incorrect } else { &before }),
            Some((&current, &target)),
        ).is_err());
    }
    let switched = mac_session_display_operation(
        |key| match key {
            None => decode_mac_live_fixture(&before),
            Some(key) => {
                assert_eq!(key, target);
                decode_mac_live_fixture(&after)
            }
        },
        Some((&current, &target)),
    ).unwrap();
    assert!(switched.iter().any(|row| row.capture && row.key == target));
}

#[test]
fn mac_capture_rejects_invalid_session_or_address_before_transport() {
    let session = "12345678-1234-1234-1234-123456789abc";
    for (address, id) in [
        ("8.8.8.8", session),
        ("192.168.1.2:48011", session),
        ("public.example", session),
        ("192.168.1.2", "00000000-0000-0000-0000-000000000000"),
        ("192.168.1.2", "12345678123412341234123456789abc"),
    ] {
        let failed = mac_session_displays(address, 48011, "invalid pin", &[], &[], id, "", "");
        assert_eq!(failed.unwrap_err(), "invalid Mac Host session route or selection");
    }
    let failed = mac_session_displays("192.168.1.2", 48011, "invalid pin", &[], &[], session, "", "macos:2");
    assert_eq!(failed.unwrap_err(), "invalid Mac Host session route or selection");
}

#[test]
fn macos_rejections_keep_the_host_status_when_grant_fields_are_null() {
    for status in ["PasswordRequired", "Declined", "InviteRequired"] {
        let body = serde_json::json!({"status": status, "method": null, "launchPermit": null});
        let reply: AccessReply = serde_json::from_value(body).unwrap();
        assert_eq!(reply.status, status);
        assert_eq!(reply.method, None);
        assert_eq!(reply.launch_permit, None);
    }
}

#[test]
fn windows_authorization_accepts_pascal_case_and_omitted_rejection_fields() {
    let permit = "A".repeat(64);
    let body = serde_json::json!({"Status": "Authorized", "Method": "owner", "LaunchPermit": permit});
    let reply: AccessReply = serde_json::from_value(body).unwrap();
    assert_eq!(reply.status, "Authorized");
    assert_eq!(reply.method.as_deref(), Some("owner"));
    assert_eq!(reply.launch_permit.as_deref(), Some(permit.as_str()));

    let reply: AccessReply = serde_json::from_str(r#"{"Status":"PasswordRequired"}"#).unwrap();
    assert_eq!(reply.status, "PasswordRequired");
    assert_eq!(reply.method, None);
    assert_eq!(reply.launch_permit, None);
}

#[test]
fn parses_active_windows_and_mac_outputs_and_inactive_super_screen() {
    let inventory = decode_display_inventory(br#"{
        "exclusiveDisplay": false,
        "managedVirtualDisplay": {"deviceId":"2be77985-808d-4ab4-8d1a-4428aa45642c","enabled":true},
        "displays":[
            {"deviceId":"2be77985-808d-4ab4-8d1a-4428aa45642c","name":"Super Screen","isVirtual":true,"width":null,"height":null,"refreshRate":null,"bounds":null},
            {"deviceId":"{12345678-1234-1234-1234-123456789abc}","name":"Main","width":1600,"height":900,"refreshRate":60.0,"bounds":{"width":1600,"height":900}},
            {"deviceId":"macos:12","width":1440,"height":900,"isSelected":true},
            {"deviceId":"a2345678-1234-1234-1234-123456789abc","width":null,"height":null,"refreshRate":null,"bounds":null}
        ]
    }"#).unwrap();
    assert_eq!(inventory.selected_device_id, "macos:12");
    assert_eq!(inventory.displays.len(), 3);
    assert!(inventory.displays[0].managed_virtual);
    assert_eq!(inventory.displays[0].width, 0);
    assert_eq!(inventory.displays[1].refresh_rate, 60.0);
    assert_eq!(inventory.displays[2].width, 1440);
}

#[test]
fn pinned_requests_use_the_exact_custom_port_and_preserve_lease_id() {
    use std::io::BufRead;

    let host = rcgen::generate_simple_self_signed(vec!["piulink".into()]).unwrap();
    let client = rcgen::generate_simple_self_signed(vec!["client".into()]).unwrap();
    let pin = certificate_pin(host.cert.der().as_ref()).unwrap();
    let mut client_roots = rustls::RootCertStore::empty();
    client_roots.add(client.cert.der().clone()).unwrap();
    let authenticator = rustls::server::WebPkiClientVerifier::builder(Arc::new(client_roots))
        .build()
        .unwrap();
    let server_config = rustls::ServerConfig::builder()
        .with_client_cert_verifier(authenticator)
        .with_single_cert(
            vec![host.cert.der().clone()],
            PrivateKeyDer::try_from(host.signing_key.serialize_der()).unwrap(),
        )
        .unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = Arc::new(server_config);
    let request_id = "12345678-1234-1234-1234-123456789abc";
    let peer = std::thread::spawn(move || {
        let inventory = r#"{"exclusiveDisplay":false,"displays":[{"deviceId":"macos:12","width":1920,"height":1080}]}"#.to_string();
        let ready = format!(r#"{{"status":"ready","requestId":"{request_id}"}}"#);
        let info = format!(
            r#"<root status_code="200"><uniqueid>{request_id}</uniqueid><PiuLinkCompanionPort>{port}</PiuLinkCompanionPort></root>"#
        );
        let mut resized = windows_super_reply(false);
        resized["captureDesktop"]["current"] = serde_json::json!({"width": 1600, "height": 900, "fps": 60});
        resized["encodedVideo"] = resized["captureDesktop"]["current"].clone();
        let replies = [
            ("GET /serverinfo?uniqueid=0123456789ABCDEF HTTP/1.1", "200 OK", info),
            ("GET /v1/displays HTTP/1.1", "200 OK", inventory),
            (
                "POST /v1/displays/select HTTP/1.1",
                "409 Conflict",
                r#"{"error":"stream_active","retrySamePermit":true}"#.to_string(),
            ),
            ("POST /v1/displays/select HTTP/1.1", "200 OK", ready),
            (
                "POST /v1/displays/lease HTTP/1.1",
                "200 OK",
                r#"{"status":"accepted"}"#.to_string(),
            ),
            ("GET /v1/displays HTTP/1.1", "200 OK", windows_super_inventory(false).to_string()),
            ("POST /v1/displays/session HTTP/1.1", "200 OK", windows_super_reply(false).to_string()),
            ("POST /v1/displays/session HTTP/1.1", "200 OK", windows_super_reply(true).to_string()),
            ("GET /v1/displays HTTP/1.1", "200 OK", windows_super_inventory(true).to_string()),
            ("GET /v1/displays HTTP/1.1", "200 OK", windows_super_inventory(true).to_string()),
            ("POST /v1/displays/session HTTP/1.1", "200 OK", windows_super_reply(true).to_string()),
            ("POST /v1/displays/session HTTP/1.1", "200 OK", windows_super_reply(false).to_string()),
            ("GET /v1/displays HTTP/1.1", "200 OK", windows_super_inventory(false).to_string()),
            ("GET /v1/displays HTTP/1.1", "200 OK", windows_super_inventory(false).to_string()),
            ("POST /v1/displays/session HTTP/1.1", "200 OK", windows_super_reply(false).to_string()),
            ("POST /v1/displays/session HTTP/1.1", "200 OK", resized.to_string()),
            ("GET /v1/displays HTTP/1.1", "200 OK", windows_super_inventory(false).to_string()),
            ("POST /v1/displays/session HTTP/1.1", "200 OK", resized.to_string()),
        ];
        let mut windows_actions = ["list", "enter-super-screen", "list", "exit-super-screen", "list", "resize-display-stream", "list"].into_iter();
        for (expected, status, reply) in replies {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let tls = StreamOwned::new(
                rustls::ServerConnection::new(config.clone()).unwrap(),
                socket,
            );
            let mut input = BufReader::new(tls);
            let mut line = String::new();
            input.read_line(&mut line).unwrap();
            assert_eq!(line.trim_end(), expected);
            let mut host_header = false;
            let mut len = 0;
            loop {
                line.clear();
                assert!(input.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.strip_prefix("Host: ") {
                    assert_eq!(value.trim_end(), format!("127.0.0.1:{port}"));
                    host_header = true;
                }
                if let Some(value) = line.strip_prefix("Content-Length: ") {
                    len = value.trim().parse::<usize>().unwrap();
                }
            }
            assert!(host_header);
            if len != 0 {
                let mut body = vec![0; len];
                input.read_exact(&mut body).unwrap();
                let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
                if expected.contains("/session ") {
                    assert_eq!(json["sessionId"], request_id);
                    let action = windows_actions.next().unwrap();
                    assert_eq!(json["action"], action);
                    if action == "enter-super-screen" {
                        assert_eq!(json["key"], WINDOWS_MANAGED_DISPLAY);
                    } else if action == "resize-display-stream" {
                        assert_eq!(json["key"], "a".repeat(64));
                        assert_eq!(json["width"], 1600);
                        assert_eq!(json["height"], 900);
                        assert_eq!(json["fps"], 60);
                    } else {
                        assert!(json.get("key").is_none());
                    }
                } else if expected.contains("select") {
                    assert_eq!(json["requestId"], request_id);
                    assert_eq!(json["deviceId"], "macos:12");
                    assert_eq!(json["accessPermit"], "A".repeat(64));
                } else {
                    assert_eq!(json["requestId"], request_id);
                    assert_eq!(json["action"], "abort");
                }
            }
            write!(
                input.get_mut(),
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            )
            .unwrap();
            input.get_mut().conn.send_close_notify();
            input.get_mut().flush().unwrap();
        }

        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut opcode = [0u8; 1];
        socket.read_exact(&mut opcode).unwrap();
        assert_eq!(opcode, [1]);
        let mut tls = StreamOwned::new(rustls::ServerConnection::new(config.clone()).unwrap(), socket);
        let challenge = serde_json::to_vec(&serde_json::json!({"Nonce": "B".repeat(64)})).unwrap();
        tls.write_all(&(challenge.len() as u32).to_be_bytes()).unwrap();
        tls.write_all(&challenge).unwrap();
        tls.flush().unwrap();
        let proof: serde_json::Value = read_access_msg(&mut tls).unwrap();
        assert_eq!(proof["directAddress"], false);
        assert_eq!(proof["invitation"], STANDARD.encode([0xCC; 32]));
        let reply = serde_json::to_vec(&serde_json::json!({
            "Status": "Authorized", "Method": "once", "LaunchPermit": "A".repeat(64),
        })).unwrap();
        tls.write_all(&(reply.len() as u32).to_be_bytes()).unwrap();
        tls.write_all(&reply).unwrap();
        tls.flush().unwrap();

        // A pinned client rejects a mismatch during TLS before sending serverinfo.
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut tls = rustls::ServerConnection::new(config).unwrap();
        assert!(tls.complete_io(&mut socket).is_err());
    });
    let cert = client.cert.pem();
    let key = client.signing_key.serialize_pem();
    let (cert, key) = (cert.as_bytes(), key.as_bytes());
    let info = read_pinned_server_info("127.0.0.1", port, &pin, cert, key).unwrap();
    assert!(info.contains(&format!(
        "<PiuLinkCompanionPort>{port}</PiuLinkCompanionPort>"
    )));
    assert_eq!(
        read_display_inventory_at("127.0.0.1", port, &pin, cert, key)
            .unwrap()
            .displays[0]
            .device_id,
        "macos:12"
    );
    prepare_desktop_on_display_at(
        "127.0.0.1",
        port,
        &pin,
        cert,
        key,
        &"A".repeat(64),
        request_id,
        "macos:12",
        false,
    )
    .unwrap();
    abort_desktop_at("127.0.0.1", port, &pin, cert, key, request_id).unwrap();
    // Production restricts mutation to a private LAN or local P2P tunnel loopback.
    let enter = || Some(WindowsDisplayChange::SuperScreen(true));
    assert!(windows_super_screen("8.8.8.8", port, &pin, cert, key, request_id, enter()).is_err());
    let switched = windows_super_screen("127.0.0.1", port, &pin, cert, key, request_id, enter()).unwrap();
    assert!(switched.enabled && switched.virtual_capture);
    assert_eq!(switched.video.width, 1920);
    let restored = windows_super_screen_on_route("127.0.0.1", port, &pin, cert, key, request_id,
        Some(WindowsDisplayChange::SuperScreen(false))).unwrap();
    assert!(!restored.enabled && !restored.virtual_capture);
    let mode = WindowsDesktopMode { width: 1600, height: 900, fps: 60 };
    let resized = windows_super_screen_on_route("127.0.0.1", port, &pin, cert, key, request_id,
        Some(WindowsDisplayChange::PhysicalMode { key: &"a".repeat(64), mode })).unwrap();
    assert_eq!(resized.video.width, 1600);
    let stale = windows_super_screen_on_route("127.0.0.1", port, &pin, cert, key, request_id,
        Some(WindowsDisplayChange::PhysicalMode { key: &"c".repeat(64), mode }));
    assert_eq!(stale.err().as_deref(), Some("The selected display mode is no longer available"));
    let grant = authorize_device_at(
        "127.0.0.1", port, &pin, cert, key, &[1, 2, 3],
        |transcript| {
            assert!(transcript.starts_with(format!("piulink-device-access-v1\n{pin}\n").as_bytes()));
            Ok(vec![4, 5, 6])
        },
        "PiuLink test", "", &"C".repeat(64), true,
    ).unwrap();
    assert_eq!(grant.permit, "A".repeat(64));
    assert_eq!(grant.certificate, host.cert.der().as_ref());
    assert!(read_pinned_server_info("127.0.0.1", port, &"0".repeat(64), cert, key).is_err());
    peer.join().unwrap();
    let unavailable = authorize_device_at(
        "127.0.0.1", port, &pin, cert, key, &[1, 2, 3],
        |_| panic!("a closed authorization port must not request a signature"),
        "PiuLink test", "", "", false,
    );
    assert_eq!(unavailable.err().as_deref(), Some("device_access_unreachable"));
    assert!(connect_tcp("127.0.0.1", 0, Duration::from_secs(1)).is_err());
}

#[test]
fn validates_desktop_framing_and_rejects_ambiguous_routes() {
    assert_eq!(
        decode_desktop_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}", 2).unwrap(),
        (200, b"{}".to_vec())
    );
    assert!(
        decode_desktop_response(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\n{}", 4).is_err()
    );
    assert!(decode_desktop_response(
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
        4
    )
    .is_err());
    assert!(decode_display_inventory(br#"{"exclusiveDisplay":false,"displays":[{"deviceId":"macos:12"},{"deviceId":"macos:12"}]}"#).is_err());
    assert!(!desktop_id("macos:012"));
}

#[test]
fn parses_legacy_and_extended_access_invites() {
    let room = "a".repeat(64);
    let id = "12345678-1234-1234-1234-123456789abc";
    let short = format!("https://atipiu.org:8443/piulink/join#{room}.{id}");
    let parsed = parse_access_invite(&short).unwrap();
    assert_eq!(parsed.host_id, id);
    assert!(parsed.host_key.is_empty());
    assert!(!parsed.lan_only);

    let key = "B".repeat(64);
    let secret = "C".repeat(64);
    let full = format!("https://atipiu.org:8443/piulink/join#{room}.{id}.{key}.{secret}.192.168.1.8~100.70.102.126");
    let parsed2 = parse_access_invite(&full).unwrap();
    assert_eq!(parsed2.host_key, key);
    assert_eq!(parsed2.secret, secret);
    assert_eq!(parsed2.hints, "192.168.1.8~100.70.102.126");
    assert!(!parsed2.lan_only);
}

#[test]
fn extended_invite_addresses_keep_exact_ports_and_require_lan() {
    let room = "a".repeat(64);
    let key = "B".repeat(64);
    let secret = "C".repeat(64);
    let prefix = format!("https://atipiu.org:8443/piulink/join#{room}.12345678-1234-1234-1234-123456789abc.{key}.{secret}.");
    let hints = "192.168.1.8:45691~[fd00::8]:65514~100.70.102.126:1024~fd00::14";
    let invite = format!("{prefix}{hints}");
    let parsed = parse_access_invite(&invite).unwrap();
    assert_eq!(parsed.hints, hints);
    assert!(parsed.lan_only);
    assert_eq!(
        start_invite(&invite, b"", b"", b"").err().as_deref(),
        Some("This invitation is for a direct local connection only")
    );

    for hint in [
        "127.0.0.1:45691",
        "8.8.8.8:45691",
        "192.168.1.8:1023",
        "192.168.1.8:65515",
        "192.168.1.8:+45691",
        "192.168.1.8:45691/other",
        "192.168.1.8:45691~",
        "[fc00::8%0]:45691",
        "[2001:db8::8]:45691",
        "[::ffff:192.168.1.8]:45691",
        "[fd00::8]",
        "192.168.1.8~192.168.1.9~192.168.1.10~[fd00::8]:45691~192.168.1.12",
    ] {
        assert!(parse_access_invite(&format!("{prefix}{hint}")).is_err(), "{hint}");
    }
}

#[test]
fn read_access_pin_at_uses_supplied_companion_port() {
    use std::{io::Read as _, net::TcpListener};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let expected = "A".repeat(64);
    let reply = expected.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut op = [0u8; 1];
        stream.read_exact(&mut op).unwrap();
        assert_eq!(op[0], 2);
        stream.write_all(reply.as_bytes()).unwrap();
    });
    assert_eq!(read_access_pin_at("127.0.0.1", port).unwrap(), expected);
    server.join().unwrap();
}

#[test]
fn owner_approval_wait_has_no_fixed_timeout_and_cancels_promptly() {
    let host = rcgen::generate_simple_self_signed(vec!["piulink".into()]).unwrap();
    let client = rcgen::generate_simple_self_signed(vec!["client".into()]).unwrap();
    let pin = certificate_pin(host.cert.der().as_ref()).unwrap();
    let mut client_roots = rustls::RootCertStore::empty();
    client_roots.add(client.cert.der().clone()).unwrap();
    let authenticator = rustls::server::WebPkiClientVerifier::builder(Arc::new(client_roots))
        .build()
        .unwrap();
    let server_config = Arc::new(
        rustls::ServerConfig::builder()
            .with_client_cert_verifier(authenticator)
            .with_single_cert(
                vec![host.cert.der().clone()],
                PrivateKeyDer::try_from(host.signing_key.serialize_der()).unwrap(),
            )
            .unwrap(),
    );
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_trigger = Arc::clone(&cancel);
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut opcode = [0u8; 1];
        socket.read_exact(&mut opcode).unwrap();
        assert_eq!(opcode, [1]);
        let mut tls = StreamOwned::new(
            rustls::ServerConnection::new(server_config).unwrap(),
            socket,
        );
        let challenge = serde_json::to_vec(&serde_json::json!({"Nonce": "B".repeat(64)})).unwrap();
        tls.write_all(&(challenge.len() as u32).to_be_bytes()).unwrap();
        tls.write_all(&challenge).unwrap();
        tls.flush().unwrap();
        let proof: serde_json::Value = read_access_msg(&mut tls).unwrap();
        assert_eq!(proof["requestApproval"], true);
        // Hold the socket open past a couple of poll intervals, then cancel.
        std::thread::sleep(Duration::from_millis(250));
        cancel_trigger.store(true, Ordering::Relaxed);
        // Keep socket alive briefly so client aborts via cancel flag, not EOF.
        std::thread::sleep(Duration::from_millis(300));
    });
    let cert = client.cert.pem();
    let key = client.signing_key.serialize_pem();
    let started = Instant::now();
    let grant = authorize_device_at_cancellable(
        "127.0.0.1",
        port,
        &pin,
        cert.as_bytes(),
        key.as_bytes(),
        &[1, 2, 3],
        |_| Ok(vec![4, 5, 6]),
        "PiuLink iOS",
        "",
        "",
        true,
        Some(cancel),
    )
    .unwrap();
    assert_eq!(grant.status, "ApprovalCancelled");
    assert!(started.elapsed() >= Duration::from_millis(200));
    assert!(started.elapsed() < Duration::from_secs(2));
    peer.join().unwrap();
}
