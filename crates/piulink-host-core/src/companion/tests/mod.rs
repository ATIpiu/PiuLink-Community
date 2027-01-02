mod routes_and_access;

use super::enumeration::*;
use super::inventory::*;
use super::server::{read_framed_json, write_framed_json};
use super::types::*;
use super::*;
use crate::access_authority::DeviceAccessAuthority;
use crate::display_topology::MANAGED_VIRTUAL_DISPLAY_ID;
use crate::tls_identity::HostTlsIdentity;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[test]
fn connection_guard_caps_at_max_concurrent_connections() {
    let active = Arc::new(AtomicUsize::new(0));
    let mut guards = Vec::new();
    for _ in 0..MAX_CONCURRENT_CONNECTIONS {
        guards.push(
            ConnectionGuard::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS)
                .expect("within limit"),
        );
    }
    assert!(ConnectionGuard::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS).is_none());
    guards.pop();
    assert!(ConnectionGuard::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS).is_some());
}

#[test]
fn peer_connection_limiter_caps_single_peer_including_ipv4_mapped_ipv6() {
    let limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);
    let attacker: IpAddr = "192.0.2.10".parse().unwrap();
    let mapped: IpAddr = "::ffff:192.0.2.10".parse().unwrap();
    let other: IpAddr = "192.0.2.11".parse().unwrap();

    let mut held = Vec::new();
    for _ in 0..MAX_CONNECTIONS_PER_PEER {
        held.push(limiter.try_acquire(attacker).expect("within per-peer cap"));
    }
    assert!(limiter.try_acquire(attacker).is_none());
    assert!(
        limiter.try_acquire(mapped).is_none(),
        "IPv4-mapped IPv6 must share the IPv4 per-peer budget"
    );
    assert_eq!(limiter.active_for(attacker), MAX_CONNECTIONS_PER_PEER);

    let other_guard = limiter
        .try_acquire(other)
        .expect("other peer must keep its own budget");
    drop(held);
    assert_eq!(limiter.active_for(attacker), 0);
    assert!(limiter.try_acquire(mapped).is_some());
    drop(other_guard);
    assert_eq!(limiter.active_for(other), 0);
}

#[test]
fn slowloris_single_peer_cannot_exhaust_companion_server() {
    let fp = "AB".repeat(32);
    let mut server =
        DisplayCompanionServer::start("127.0.0.1:0".parse().unwrap(), fp.clone()).unwrap();
    let addr = server.local_addr();

    // Open more idle connections than MAX_CONNECTIONS_PER_PEER from 127.0.0.1.
    let mut stalled = Vec::new();
    for _ in 0..(MAX_CONNECTIONS_PER_PEER + 4) {
        if let Ok(s) = TcpStream::connect(addr) {
            stalled.push(s);
        }
    }
    thread::sleep(Duration::from_millis(80));

    // After the 3s read timeout evicts the silent attacker sockets, 127.0.0.1 recovers cleanly.
    thread::sleep(Duration::from_millis(3300));
    drop(stalled);

    let mut probe = TcpStream::connect(addr).unwrap();
    probe.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    probe.write_all(&[2]).unwrap();
    let mut got = [0u8; 64];
    probe.read_exact(&mut got).unwrap();
    assert_eq!(std::str::from_utf8(&got).unwrap(), fp);

    server.stop();
}

#[test]
fn apply_stream_display_ids_maps_canonical_uuids_and_falls_back_to_valid_uuid() {
    let mut displays = vec![
        fallback_headless_display(),
        CompanionDisplay {
            capture_index: 1,
            device_id: r"\\?\DISPLAY#DELA1B2#5&1234#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".to_string(),
            name: "Second Display".to_string(),
            windows_name: r"\\.\DISPLAY2".to_string(),
            session_output_key: None,
            bounds: None,
            width: 2560,
            height: 1440,
            refresh_rate: 60,
            is_primary: false,
            is_virtual: false,
            scale_percent: None,
            scale_options: Vec::new(),
            modes: Vec::new(),
            is_selected: false,
        },
    ];
    let stream_displays = vec![crate::stream_admin::StreamAdminDisplay {
        device_id: "{aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee}".to_string(),
        display_name: r"\\.\DISPLAY1".to_string(),
        friendly_name: "Primary".to_string(),
        is_primary: true,
    }];
    apply_stream_display_ids(&mut displays, Some(&stream_displays));
    assert_eq!(displays[0].device_id, "{aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee}");
    assert!(uuid::Uuid::parse_str(&displays[1].device_id).is_ok());
}

#[test]
fn enumerate_displays_returns_real_live_display_on_windows() {
    let displays = enumerate_displays();
    assert!(!displays.is_empty(), "expected at least one display");
    assert!(
        displays.iter().any(|d| d.is_primary),
        "expected a primary display"
    );
    for d in &displays {
        assert!(d.width > 0 && d.height > 0, "display has zero resolution: {d:?}");
        assert!(d.refresh_rate > 0, "display has zero refresh rate: {d:?}");
        assert!(!d.device_id.is_empty());
        assert!(!d.windows_name.is_empty());
        assert!(!d.modes.is_empty());
    }
}

#[derive(Debug)]
struct AcceptAnyServerCert;

impl rustls::client::danger::ServerCertVerifier for AcceptAnyServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls_pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
    {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls_pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
    {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        #[allow(deprecated)]
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[test]
fn companion_mtls_enforces_paired_cert_and_serves_http_routes() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-mtls-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();

    let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth_path = dir.join("device-access.json");
    let mut auth = DeviceAccessAuthority::open(auth_path).unwrap();
    let host_fp = auth.host_fingerprint().to_string();
    auth.register_device(&client_id.fingerprint_sha256_upper, "Test Tablet", true)
        .unwrap();
    let shared_auth = Arc::new(Mutex::new(auth));

    let ctx = CompanionContext::new(host_fp.clone())
        .with_authority(shared_auth)
        .with_tls_identity(&host_id);
    let mut server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
            .unwrap();
    let addr = server.local_addr();

    // 1. Unauthenticated plaintext GET /v1/displays -> 403 paired_tls_required
    let mut plain = TcpStream::connect(addr).unwrap();
    plain
        .write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut plain_resp = String::new();
    plain.read_to_string(&mut plain_resp).unwrap();
    assert!(plain_resp.starts_with("HTTP/1.1 403"), "{plain_resp}");
    assert!(plain_resp.contains("paired_tls_required"), "{plain_resp}");

    // 2. Paired mTLS GET /v1/displays -> 200 with hostFingerprint
    let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let client_cfg = Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
            .with_client_auth_cert(certs, key)
            .unwrap(),
    );
    let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
    let tcp = TcpStream::connect(addr).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, tcp);
    tls.write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    tls.flush().unwrap();
    let mut tls_resp = String::new();
    let _ = tls.read_to_string(&mut tls_resp);
    assert!(tls_resp.starts_with("HTTP/1.1 200"), "{tls_resp}");
    assert!(tls_resp.contains(&host_fp), "{tls_resp}");

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn approved_once_peer_in_state_json_requires_live_ephemeral_grant() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-companion-approved-once-{}",
        uuid::Uuid::new_v4()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let auth_path = dir.join("device-access.json");
    let mut auth = DeviceAccessAuthority::open(auth_path.clone()).unwrap();
    // Simulate an approved-once device: registered in device-access.json with trusted=false.
    auth.register_device(
        &client_id.fingerprint_sha256_upper,
        "Approved Once Phone",
        false,
    )
    .unwrap();
    let state_path = dir.join("state.json");
    // Without state.json enrollment and without an ephemeral grant, trusted=false is rejected.
    let ctx_unpaired = CompanionContext::new(host_id.fingerprint_sha256_upper.clone())
        .with_authority(Arc::new(Mutex::new(
            DeviceAccessAuthority::open(auth_path.clone()).unwrap(),
        )))
        .with_paired_state_path(state_path.clone())
        .with_tls_identity(&host_id);
    let mut server_unpaired = DisplayCompanionServer::start_with_context(
        "127.0.0.1:0".parse().unwrap(),
        ctx_unpaired,
    )
    .unwrap();
    let (status_before, body_before) = send_mtls_http(
        server_unpaired.local_addr(),
        &client_id,
        "GET",
        "/v1/displays",
        None,
    );
    assert_eq!(status_before, 403, "{body_before}");
    server_unpaired.stop();

    let state_json = serde_json::json!({
        "root": {
            "named_devices": [{
                "name": "Approved Once Phone",
                "cert": client_id.cert_pem
            }]
        }
    });
    std::fs::write(&state_path, serde_json::to_string(&state_json).unwrap()).unwrap();

    // Trusted=false peers must NOT fall back to state.json after restart/expiry:
    // AllowOnce stays temporary and requires an active in-process grant.
    let ctx_without_grant = CompanionContext::new(host_id.fingerprint_sha256_upper.clone())
        .with_authority(Arc::new(Mutex::new(
            DeviceAccessAuthority::open(auth_path.clone()).unwrap(),
        )))
        .with_paired_state_path(state_path.clone())
        .with_tls_identity(&host_id);
    let mut server_without_grant = DisplayCompanionServer::start_with_context(
        "127.0.0.1:0".parse().unwrap(),
        ctx_without_grant,
    )
    .unwrap();
    let (status_without_grant, body_without_grant) = send_mtls_http(
        server_without_grant.local_addr(),
        &client_id,
        "GET",
        "/v1/displays",
        None,
    );
    assert_eq!(status_without_grant, 403, "{body_without_grant}");
    assert_eq!(body_without_grant["error"], "paired_tls_required");
    server_without_grant.stop();

    // With an active AllowOnce ephemeral grant in this Host process, access succeeds.
    let ctx_with_grant = CompanionContext::new(host_id.fingerprint_sha256_upper.clone())
        .with_authority(Arc::new(Mutex::new(
            DeviceAccessAuthority::open(auth_path).unwrap(),
        )))
        .with_paired_state_path(state_path)
        .with_tls_identity(&host_id);
    ctx_with_grant.authorize_peer(&client_id.fingerprint_sha256_upper);
    let mut server_with_grant = DisplayCompanionServer::start_with_context(
        "127.0.0.1:0".parse().unwrap(),
        ctx_with_grant,
    )
    .unwrap();
    let (status_with_grant, body_with_grant) = send_mtls_http(
        server_with_grant.local_addr(),
        &client_id,
        "GET",
        "/v1/displays",
        None,
    );
    assert_eq!(status_with_grant, 200, "{body_with_grant}");
    server_with_grant.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

pub(super) fn send_mtls_http(
    addr: SocketAddr,
    client_id: &HostTlsIdentity,
    method: &str,
    path: &str,
    body: Option<&serde_json::Value>,
) -> (u16, serde_json::Value) {
    let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let client_cfg = Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
            .with_client_auth_cert(certs, key)
            .unwrap(),
    );
    let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
    let tcp = TcpStream::connect(addr).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let payload = body.map(|v| serde_json::to_vec(v).unwrap());
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
    if let Some(ref p) = payload {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            p.len()
        ));
    }
    req.push_str("\r\n");
    tls.write_all(req.as_bytes()).unwrap();
    if let Some(ref p) = payload {
        tls.write_all(p).unwrap();
    }
    tls.flush().unwrap();

    let mut resp = String::new();
    let _ = tls.read_to_string(&mut resp);
    let status = resp
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body_str = resp
        .split_once("\r\n\r\n")
        .or_else(|| resp.split_once("\n\n"))
        .map(|(_, b)| b)
        .unwrap_or("{}");
    let json: serde_json::Value =
        serde_json::from_str(body_str).unwrap_or(serde_json::Value::Null);
    (status, json)
}

pub(super) fn start_paired_test_server() -> (
    std::path::PathBuf,
    HostTlsIdentity,
    String,
    DisplayCompanionServer,
) {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-parity-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let mut auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let host_fp = auth.host_fingerprint().to_string();
    auth.register_device(&client_id.fingerprint_sha256_upper, "Test Tablet", true)
        .unwrap();
    let mut ctx = CompanionContext::new(host_fp.clone())
        .with_authority(Arc::new(Mutex::new(auth)))
        .with_tls_identity(&host_id);
    ctx.test_arm_stream_launch = Some(Arc::new(|_, _, _| Ok(())));
    ctx.test_prepare_display_lease = Some(Arc::new(|_, _, _, _, _, _| Ok(false)));
    let server =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
            .unwrap();
    (dir, client_id, host_fp, server)
}

#[test]
fn get_displays_exposes_full_parity_inventory_fields() {
    let (dir, client_id, host_fp, mut server) = start_paired_test_server();
    let (status, json) = send_mtls_http(server.local_addr(), &client_id, "GET", "/v1/displays", None);
    assert_eq!(status, 200, "{json}");
    assert_eq!(json["hostFingerprint"], host_fp);
    assert!(json["virtualDisplayAvailable"].is_boolean());
    assert!(json["exclusiveDisplay"].is_boolean());
    assert_eq!(json["supportsSessionDisplays"], true);
    assert!(json["supportsSessionOutputKeys"].is_boolean());
    assert_eq!(json["supportsVirtualDesktopResize"], true);
    assert_eq!(json["supportsWindowGathering"], true);
    assert_eq!(json["supportsDisplayScaling"], true);
    assert!(json["virtualResolutions"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(json["virtualRefreshRates"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(json["observedAt"].as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(json["topologyEpoch"].as_str().map(str::len), Some(64));
    let displays = json["displays"].as_array().unwrap();
    assert!(!displays.is_empty());
    assert!(displays[0]["modes"].is_array());
    assert!(displays[0]["isVirtual"].is_boolean());
    assert!(displays[0]["isSelected"].is_boolean());

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn post_displays_select_validates_parity_rules_and_selects_primary() {
    let (dir, client_id, _, mut server) = start_paired_test_server();
    let addr = server.local_addr();

    // 1. exclusive: true without deviceId -> 400 exclusive_requires_display
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({ "exclusive": true })),
    );
    assert_eq!(st, 400);
    assert_eq!(j["error"], "exclusive_requires_display");

    // 2. exclusive: false with managed virtual display -> 400 invalid_display
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({
            "exclusive": false,
            "deviceId": MANAGED_VIRTUAL_DISPLAY_ID
        })),
    );
    assert_eq!(st, 400);
    assert_eq!(j["error"], "invalid_display");

    // 3. gatherWindows with exclusive: true -> 400 invalid_window_target
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({
            "exclusive": true,
            "deviceId": "11111111-1111-4111-8111-111111111111",
            "gatherWindows": true
        })),
    );
    assert_eq!(st, 400);
    assert_eq!(j["error"], "invalid_window_target");

    // 4. invalid scalePercent -> 400 invalid_display_scale
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({
            "exclusive": false,
            "deviceId": "11111111-1111-4111-8111-111111111111",
            "scalePercent": 123
        })),
    );
    assert_eq!(st, 400);
    assert_eq!(j["error"], "invalid_display_scale");

    // 5. width/height with exclusive: false -> 400 invalid_resolution
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({
            "exclusive": false,
            "width": 1920,
            "height": 1080
        })),
    );
    assert_eq!(st, 400);
    assert_eq!(j["error"], "invalid_resolution");

    // 6. valid non-exclusive selection -> 200 ready
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({
            "exclusive": false,
            "requestId": "22222222-2222-4222-8222-222222222222"
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(j["status"], "ready");
    assert_eq!(j["requestId"], "22222222-2222-4222-8222-222222222222");
    assert!(j["expiresAt"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(j["selectedDisplayId"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(j.get("displays").is_none());
    assert!(serde_json::to_vec(&j).unwrap().len() <= 4096);

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn post_displays_select_propagates_arm_and_prepare_errors_and_never_drops_specific_monitor() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-select-err-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let mut auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    let host_fp = auth.host_fingerprint().to_string();
    auth.register_device(&client_id.fingerprint_sha256_upper, "Test Tablet", true)
        .unwrap();
    let shared_auth = Arc::new(Mutex::new(auth));

    // 1. arm_stream_launch failure -> 503 stream_launch_arm_failed (never 200 ready)
    let mut ctx_arm_fail = CompanionContext::new(host_fp.clone())
        .with_authority(shared_auth.clone())
        .with_tls_identity(&host_id);
    ctx_arm_fail.test_arm_stream_launch =
        Some(Arc::new(|_, _, _| Err(anyhow::anyhow!("admin unreachable"))));
    let mut srv_arm =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_arm_fail)
            .unwrap();
    let (st, j) = send_mtls_http(
        srv_arm.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({ "exclusive": false })),
    );
    assert_eq!(st, 503, "{j}");
    assert_eq!(j["error"], "stream_launch_arm_failed");
    srv_arm.stop();

    // 2. prepare_display_lease_shared non-409 error -> 503 display_lease_prepare_failed
    let mut ctx_prep_fail = CompanionContext::new(host_fp.clone())
        .with_authority(shared_auth.clone())
        .with_tls_identity(&host_id);
    ctx_prep_fail.test_arm_stream_launch = Some(Arc::new(|_, _, _| Ok(())));
    ctx_prep_fail.test_prepare_display_lease =
        Some(Arc::new(|_, _, _, _, _, _| Err(anyhow::anyhow!("connection refused"))));
    let mut srv_prep =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_prep_fail)
            .unwrap();
    let (st, j) = send_mtls_http(
        srv_prep.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({ "exclusive": false })),
    );
    assert_eq!(st, 503, "{j}");
    assert_eq!(j["error"], "display_lease_prepare_failed");
    srv_prep.stop();

    // 3. Specific monitor requested + final prepare_display_lease fails with HTTP 400 ->
    //    must NOT silently fall back to output=None; returns 409 display_output_unavailable.
    let active_display_id = crate::companion::enumerate_displays()
        .into_iter()
        .find(|d| !d.is_virtual)
        .or_else(|| crate::companion::enumerate_displays().into_iter().next())
        .map(|d| d.device_id)
        .unwrap_or_else(|| "headless-fallback".to_string());
    let saw_none_fallback = Arc::new(AtomicBool::new(false));
    let saw_none_flag = saw_none_fallback.clone();
    let mut ctx_specific = CompanionContext::new(host_fp.clone())
        .with_authority(shared_auth.clone())
        .with_tls_identity(&host_id);
    ctx_specific.test_arm_stream_launch = Some(Arc::new(|_, _, _| Ok(())));
    ctx_specific.test_prepare_display_lease = Some(Arc::new(move |_, _, ready, output, _, _| {
        if !ready {
            return Ok(false);
        }
        if output.is_none() {
            saw_none_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            return Ok(false);
        }
        Err(anyhow::anyhow!("Stream admin /api/piulink/prepared failed with HTTP 400"))
    }));
    let mut srv_specific =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_specific)
            .unwrap();
    let (st, j) = send_mtls_http(
        srv_specific.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/select",
        Some(&serde_json::json!({
            "exclusive": false,
            "deviceId": active_display_id,
        })),
    );
    assert_eq!(st, 409, "{j}");
    assert_eq!(j["error"], "display_output_unavailable");
    assert_eq!(j["reselectDisplay"], true);
    assert!(
        !saw_none_fallback.load(std::sync::atomic::Ordering::SeqCst),
        "must not silently fall back to output=None when specific monitor was requested"
    );
    srv_specific.stop();

    // 4. /v1/displays/lease release when admin state poll errors must defer desktop repair.
    let recovery = crate::recovery::DisplayRecoveryJournal::new(dir.join("display-recovery.json"));
    recovery
        .begin_session(vec![r"\\.\DISPLAY1".to_string()], true, vec![])
        .unwrap();
    let mut ctx_lease = CompanionContext::new(host_fp)
        .with_authority(shared_auth)
        .with_tls_identity(&host_id)
        .with_recovery(recovery.clone());
    ctx_lease.test_get_stream_state =
        Some(Arc::new(|| Err(anyhow::anyhow!("admin poll timeout"))));
    let mut srv_lease =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_lease)
            .unwrap();
    let (st, j) = send_mtls_http(
        srv_lease.local_addr(),
        &client_id,
        "POST",
        "/v1/displays/lease",
        Some(&serde_json::json!({
            "requestId": "44444444-4444-4444-8444-444444444444",
            "action": "release"
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert!(
        recovery.load_pending().is_some(),
        "lease release must NOT repair/clear recovery journal when admin poll fails"
    );
    srv_lease.stop();

    // 5. /v1/displays/session rejects live FPS > 480 (unified with live_capture.rs).
    let (dir2, client_id2, _, mut srv_fps) = start_paired_test_server();
    let (st, j) = send_mtls_http(
        srv_fps.local_addr(),
        &client_id2,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": "55555555-5555-4555-8555-555555555555",
            "action": "enter-super-screen",
            "width": 1920,
            "height": 1080,
            "fps": 500
        })),
    );
    assert_eq!(st, 400, "{j}");
    assert_eq!(j["error"], "invalid_request");
    srv_fps.stop();
    let _ = std::fs::remove_dir_all(&dir2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn post_displays_session_supports_all_actions_and_returns_parity_schema() {
    let (dir, client_id, _, mut server) = start_paired_test_server();
    let addr = server.local_addr();
    let sid = "33333333-3333-4333-8333-333333333333";

    // 1. list -> 200 with outputs, captureDesktop, encodedVideo, displays
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({ "sessionId": sid, "action": "list" })),
    );
    assert_eq!(st, 200, "{j}");
    assert_eq!(j["status"], "accepted");
    assert!(j["outputs"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(j["captureDesktop"]["key"].is_string());
    assert!(j["captureDesktop"]["current"]["width"].as_u64().unwrap_or(0) > 0);
    assert!(j["encodedVideo"]["width"].as_u64().unwrap_or(0) > 0);
    assert!(j["displays"].as_array().is_some_and(|a| !a.is_empty()));

    // 2. stream-mode validation (odd width -> 400)
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "stream-mode",
            "key": "a".repeat(64),
            "width": 1921,
            "height": 1080,
            "fps": 60
        })),
    );
    assert_eq!(st, 400);
    assert_eq!(j["error"], "invalid_request");

    // 3. resize / resize-stream / resize-display-stream validation
    for act in ["resize", "resize-stream", "resize-display-stream"] {
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": act,
                "key": "a".repeat(64)
            })),
        );
        assert_eq!(st, 400, "action {act} without width/height");
        assert_eq!(j["error"], "invalid_request");
    }

    // 4. capture -> 200 with active primary display
    let displays = enumerate_displays();
    let primary_id = displays[0].device_id.clone();
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "capture",
            "key": primary_id
        })),
    );
    assert_eq!(st, 200, "{j}");
    assert!(j["outputs"].is_array());

    // 5. enter-super-screen odd width validation -> 400
    let (st, _) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enter-super-screen",
            "width": 1921,
            "height": 1080
        })),
    );
    assert_eq!(st, 400);

    // 6. enable / disable / create validation
    let (st, _) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "enable",
            "key": "not-64-hex"
        })),
    );
    assert_eq!(st, 400);

    let (st, _) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "disable",
            "key": "not-64-hex"
        })),
    );
    assert_eq!(st, 400);

    let (st, _) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "create",
            "expectedCount": 16
        })),
    );
    assert_eq!(st, 400);

    // 7. unknown action -> 400
    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/session",
        Some(&serde_json::json!({
            "sessionId": sid,
            "action": "unknown-action"
        })),
    );
    assert_eq!(st, 400);
    assert_eq!(j["error"], "invalid_request");

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn post_displays_lease_and_aux_routes_work_over_mtls() {
    let (dir, client_id, _, mut server) = start_paired_test_server();
    let addr = server.local_addr();
    let req_id = "44444444-4444-4444-8444-444444444444";

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/lease",
        Some(&serde_json::json!({ "requestId": req_id, "action": "acquire" })),
    );
    assert_eq!(st, 200);
    assert_eq!(j["status"], "accepted");

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/lease",
        Some(&serde_json::json!({ "requestId": req_id, "action": "release" })),
    );
    assert_eq!(st, 200);
    assert_eq!(j["status"], "accepted");

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/input-status",
        Some(&serde_json::json!({ "sessionId": req_id, "action": "textFocus" })),
    );
    assert_eq!(st, 200);
    assert!(j.get("active").and_then(|v| v.as_bool()).is_some(), "expected active bool: {j}");

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/input-status",
        Some(&serde_json::json!({ "sessionId": req_id, "action": "viewportPointer" })),
    );
    assert_eq!(st, 200);
    assert!(j.get("pointer").is_some() && j.get("caret").is_some(), "expected pointer/caret keys: {j}");

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/input-status",
        Some(&serde_json::json!({ "sessionId": req_id, "action": "viewportCaret" })),
    );
    assert_eq!(st, 200);
    assert!(j.get("pointer").is_some() && j.get("caret").is_some(), "expected pointer/caret keys: {j}");

    let (st, j) = send_mtls_http(
        addr,
        &client_id,
        "POST",
        "/v1/displays/clipboard",
        Some(&serde_json::json!({ "sessionId": req_id, "sequence": 1, "text": "hi" })),
    );
    assert_eq!(st, 200);
    assert_eq!(j["status"], "accepted");

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

pub(super) fn send_device_access_tls_proof(
    addr: SocketAddr,
    client_id: &HostTlsIdentity,
    proof: &serde_json::Value,
) -> serde_json::Value {
    let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let cfg = Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
            .with_client_auth_cert(certs, key)
            .unwrap(),
    );
    let tcp = std::net::TcpStream::connect(addr).unwrap();
    let mut tcp_mut = tcp;
    tcp_mut.write_all(&[0x01]).unwrap();
    tcp_mut.flush().unwrap();
    let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let conn = rustls::ClientConnection::new(cfg, server_name).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, tcp_mut);
    let nonce_msg = read_framed_json(&mut tls).unwrap();
    assert!(nonce_msg.get("nonce").and_then(|v| v.as_str()).is_some());
    write_framed_json(&mut tls, proof).unwrap();
    read_framed_json(&mut tls).unwrap()
}

#[test]
fn companion_hot_reloads_stream_host_cert_when_created_after_startup() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-hot-reload-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let initial = HostTlsIdentity::load_or_create(&dir).unwrap();
    let authority = Arc::new(Mutex::new(
        DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap(),
    ));
    let ctx = CompanionContext::new(&initial.spki_fingerprint_sha256_upper)
        .with_identity_dir(&dir)
        .with_authority(authority.clone())
        .with_tls_identity(&initial);

    let (_, fp_before) = ctx.live_tls_and_fingerprint();
    assert_eq!(fp_before, initial.spki_fingerprint_sha256_upper);

    // Simulate piulink-stream-host generating host.pem / host-key.pem 1s after PiuLink.Host started.
    let stream_cert = HostTlsIdentity::generate().unwrap();
    std::fs::write(dir.join("host.pem"), &stream_cert.cert_pem).unwrap();
    std::fs::write(dir.join("host-key.pem"), &stream_cert.key_pem).unwrap();

    let (cfg_after, fp_after) = ctx.live_tls_and_fingerprint();
    assert!(cfg_after.is_some());
    assert_eq!(fp_after, stream_cert.spki_fingerprint_sha256_upper);
    assert_ne!(fp_after, fp_before);
    assert_eq!(
        authority.lock().unwrap().host_fingerprint(),
        stream_cert.spki_fingerprint_sha256_upper
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn password_rotation_and_trust_revocation_immediately_invalidate_companion_grants_and_state_json() {
    let dir = std::env::temp_dir().join(format!(
        "piulink-comp-revoke-epochs-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
    let guest_client = HostTlsIdentity::generate().unwrap();
    let trusted_client = HostTlsIdentity::generate().unwrap();

    let auth_path = dir.join("device-access.json");
    let state_path = dir.join("state.json");
    let mut auth = DeviceAccessAuthority::open(auth_path).unwrap();
    auth.set_password_local("InitialPass123!").unwrap();
    auth.register_device(&guest_client.fingerprint_sha256_upper, "Temp Guest", false)
        .unwrap();
    auth.register_device(&trusted_client.fingerprint_sha256_upper, "Trusted PC", true)
        .unwrap();

    let write_both_to_state_json = || {
        let state_json = serde_json::json!({
            "root": {
                "named_devices": [
                    { "name": "Temp Guest", "cert": guest_client.cert_pem },
                    { "name": "Trusted PC", "cert": trusted_client.cert_pem }
                ]
            }
        });
        std::fs::write(&state_path, serde_json::to_string(&state_json).unwrap()).unwrap();
    };
    write_both_to_state_json();

    let shared_auth = Arc::new(Mutex::new(auth));
    let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
        .with_identity_dir(&dir)
        .with_authority(shared_auth.clone())
        .with_paired_state_path(state_path.clone())
        .with_tls_identity(&host_id)
        .with_clipboard_reader(|| Ok(ClipboardReadOutcome::Text(Some("SECRET_TOKEN".into()))))
        .with_terminal_handler(|_req, stream| {
            super::http::write_json_response(stream, 200, &serde_json::json!({"ok": true}))
        });
    ctx.authorize_peer(&guest_client.fingerprint_sha256_upper);
    ctx.authorize_peer(&trusted_client.fingerprint_sha256_upper);

    let mut srv =
        DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx.clone())
            .unwrap();
    let addr = srv.local_addr();

    // 1. Ephemeral guest (trusted=false) has valid grant for /v1/displays,
    //    but MUST be rejected with 403 permanent_trust_required on /v1/terminal* and /v1/transfer/roots,
    //    and POST /v1/transfer/list with JSON body must drain cleanly and return 403 JSON (no EOF/RST).
    let (st_disp, _) = send_mtls_http(addr, &guest_client, "GET", "/v1/displays", None);
    assert_eq!(st_disp, 200);

    let (st_term, j_term) = send_mtls_http(
        addr,
        &guest_client,
        "POST",
        "/v1/terminal/sessions",
        Some(&serde_json::json!({"shell": "cmd", "openLocalWindow": false})),
    );
    assert_eq!(st_term, 403, "{j_term}");
    assert_eq!(j_term["error"], "permanent_trust_required");

    let (st_roots, j_roots) =
        send_mtls_http(addr, &guest_client, "GET", "/v1/transfer/roots", None);
    assert_eq!(st_roots, 403, "{j_roots}");
    assert_eq!(j_roots["error"], "permanent_trust_required");

    let (st_list, j_list) = send_mtls_http(
        addr,
        &guest_client,
        "POST",
        "/v1/transfer/list",
        Some(&serde_json::json!({"path": dir.to_string_lossy()})),
    );
    assert_eq!(st_list, 403, "POST /v1/transfer/list must return clean 403 JSON: {j_list}");
    assert_eq!(j_list["error"], "permanent_trust_required");

    let (st_term_tr, _) = send_mtls_http(addr, &trusted_client, "GET", "/v1/terminal/sessions", None);
    assert_eq!(st_term_tr, 200);
    let (st_roots_tr, _) = send_mtls_http(addr, &trusted_client, "GET", "/v1/transfer/roots", None);
    assert_eq!(st_roots_tr, 200);

    // 2. Rotating temp password immediately invalidates guest_client's 2h memory grant AND prunes guest from state.json,
    //    while keeping permanently trusted_client intact.
    shared_auth.lock().unwrap().rotate_temp_password();
    let (st_after_temp, j_after_temp) =
        send_mtls_http(addr, &guest_client, "GET", "/v1/displays", None);
    assert_eq!(st_after_temp, 403, "{j_after_temp}");
    assert_eq!(j_after_temp["error"], "paired_tls_required");
    assert!(!ctx.is_paired_in_state_json(&guest_client.fingerprint_sha256_upper));
    assert!(ctx.is_paired_in_state_json(&trusted_client.fingerprint_sha256_upper));
    let (st_tr_still_ok, _) = send_mtls_http(addr, &trusted_client, "GET", "/v1/displays", None);
    assert_eq!(st_tr_still_ok, 200);

    // 3. Re-grant guest, then revokeDeviceTrust on trusted_client -> trusted_client loses trust,
    //    its 2h memory grant is invalidated via peer_revocation_epoch, and its cert is pruned from state.json!
    write_both_to_state_json();
    ctx.authorize_peer(&guest_client.fingerprint_sha256_upper);
    shared_auth
        .lock()
        .unwrap()
        .trust_device(&trusted_client.fingerprint_sha256_upper, false)
        .unwrap();
    let (st_revoked_disp, j_revoked_disp) =
        send_mtls_http(addr, &trusted_client, "GET", "/v1/displays", None);
    assert_eq!(st_revoked_disp, 403, "{j_revoked_disp}");
    assert_eq!(j_revoked_disp["error"], "paired_tls_required");
    let (st_revoked_term, j_revoked_term) =
        send_mtls_http(addr, &trusted_client, "POST", "/v1/terminal/sessions", None);
    assert_eq!(st_revoked_term, 403, "{j_revoked_term}");
    assert!(!ctx.is_paired_in_state_json(&trusted_client.fingerprint_sha256_upper));

    // 4. Changing host password immediately invalidates guest_client's re-issued 2h grant too.
    shared_auth
        .lock()
        .unwrap()
        .set_password_local("BrandNewPass999!")
        .unwrap();
    let (st_after_pwd, j_after_pwd) =
        send_mtls_http(addr, &guest_client, "GET", "/v1/displays/clipboard", None);
    assert_eq!(st_after_pwd, 403, "{j_after_pwd}");
    assert_eq!(j_after_pwd["error"], "paired_tls_required");

    srv.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn loopback_plaintext_display_marker_is_rejected() {
    let (dir, _, _, mut server) = start_paired_test_server();
    let mut tcp = TcpStream::connect(server.local_addr()).unwrap();
    tcp.set_read_timeout(Some(std::time::Duration::from_secs(2))).unwrap();
    tcp.write_all(&[0x03]).unwrap();
    match tcp.read(&mut [0u8; 4]) {
        Ok(0) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => {}
        other => panic!("expected plaintext request rejection: {other:?}"),
    }
    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn paired_mtls_marker_0x03_returns_framed_display_inventory() {
    let (dir, client_id, host_fp, mut server) = start_paired_test_server();
    let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
    let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let client_cfg = Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
            .with_client_auth_cert(certs, key)
            .unwrap(),
    );
    let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let fingerprint_conn = rustls::ClientConnection::new(client_cfg.clone(), server_name.clone()).unwrap();
    let fingerprint_tcp = TcpStream::connect(server.local_addr()).unwrap();
    fingerprint_tcp.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
    let mut probe = rustls::StreamOwned::new(fingerprint_conn, fingerprint_tcp);
    probe.write_all(&[0x02]).unwrap();
    probe.flush().unwrap();
    let mut fingerprint = [0; 64];
    probe.read_exact(&mut fingerprint).unwrap();
    assert_eq!(fingerprint.as_slice(), host_fp.as_bytes());
    drop(probe);

    let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
    let tcp = TcpStream::connect(server.local_addr()).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    tls.write_all(&[0x03]).unwrap();
    tls.flush().unwrap();

    let mut len_buf = [0u8; 4];
    tls.read_exact(&mut len_buf).unwrap();
    let len = u32::from_be_bytes(len_buf) as usize;
    assert!(len > 16 && len < 256 * 1024, "unexpected framed len: {len}");
    let mut json_buf = vec![0u8; len];
    tls.read_exact(&mut json_buf).unwrap();
    let inv: serde_json::Value = serde_json::from_slice(&json_buf).unwrap();
    assert_eq!(inv["hostFingerprint"], host_fp);
    assert!(inv["displays"].as_array().is_some_and(|a| !a.is_empty()));

    server.stop();
    let _ = std::fs::remove_dir_all(&dir);
}


