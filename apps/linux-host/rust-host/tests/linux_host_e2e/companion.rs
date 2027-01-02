use crate::common::{temp_root, SAMPLE_XRANDR};
use piulink_client_app::CompanionInventory;
use piulink_linux_host::companion::{
    authorize_http_route, is_local, CompanionServer, CompanionServerConfig,
    MARKER_DISPLAY_INVENTORY, MARKER_FINGERPRINT,
};
use piulink_linux_host::display::{parse_xrandr_query, DisplayRestoreJournal};
use piulink_linux_host::host_state::{HostStateStore, PairedDevice, XdgPaths};
use piulink_linux_host::ssh_approval::SshApprovalManager;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

#[test]
fn companion_tcp_server_serves_marker_02_03_and_http() {
    let fp = "DE".repeat(32);
    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    let mut server = CompanionServer::start(
        "127.0.0.1:0".parse().unwrap(),
        CompanionServerConfig {
            host_fingerprint: fp.clone(),
            ssh_port: 2222,
            username: "linuxuser".to_string(),
            displays,
            allow_insecure_loopback: true,
            ..Default::default()
        },
    )
    .unwrap();
    let addr = server.local_addr();

    // 1. Marker 0x02: exact 64-byte ASCII fingerprint
    let mut s1 = TcpStream::connect(addr).unwrap();
    s1.write_all(&[MARKER_FINGERPRINT]).unwrap();
    let mut got_fp = [0u8; 64];
    s1.read_exact(&mut got_fp).unwrap();
    assert_eq!(std::str::from_utf8(&got_fp).unwrap(), fp);

    // 2. Marker 0x03: 4-byte BE length-prefixed CompanionInventory JSON
    let mut s2 = TcpStream::connect(addr).unwrap();
    s2.write_all(&[MARKER_DISPLAY_INVENTORY]).unwrap();
    let mut len_buf = [0u8; 4];
    s2.read_exact(&mut len_buf).unwrap();
    let len = u32::from_be_bytes(len_buf) as usize;
    let mut body = vec![0u8; len];
    s2.read_exact(&mut body).unwrap();
    let inv: CompanionInventory = serde_json::from_slice(&body).unwrap();
    assert_eq!(inv.displays.len(), 2);
    assert!(uuid::Uuid::parse_str(&inv.displays[0].device_id).is_ok());
    assert!(inv.displays[0].is_selected);

    // 3. HTTP GET /v1/ssh
    let mut s3 = TcpStream::connect(addr).unwrap();
    s3.write_all(b"GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut http_resp = String::new();
    s3.read_to_string(&mut http_resp).unwrap();
    assert!(http_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(http_resp.contains("\"username\":\"linuxuser\""));
    assert!(http_resp.contains("\"port\":2222"));

    // 4. HTTP POST /v1/displays/select
    let sel_body = r#"{"deviceId":"linux-x11-DP-0","exclusive":false,"width":2560,"height":1440}"#;
    let req = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        sel_body.len(),
        sel_body
    );
    let mut s4 = TcpStream::connect(addr).unwrap();
    s4.write_all(req.as_bytes()).unwrap();
    let mut sel_resp = String::new();
    s4.read_to_string(&mut sel_resp).unwrap();
    assert!(sel_resp.starts_with("HTTP/1.1 200 OK"));
    assert!(sel_resp.contains("\"status\":\"ready\""));

    server.stop();
}

#[test]
fn companion_rejects_unauthenticated_protected_routes_and_bad_http_framing() {
    let fp = "FE".repeat(32);
    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    let cfg = CompanionServerConfig {
        host_fingerprint: fp.clone(),
        ssh_port: 22,
        username: "linuxuser".to_string(),
        displays,
        allow_insecure_loopback: false,
        ..Default::default()
    };

    // Remote non-local peer is denied on /v1/ssh and /v1/displays without TLS
    let remote_peer: std::net::SocketAddr = "203.0.113.10:50000".parse().unwrap();
    assert!(!is_local(remote_peer));
    assert_eq!(
        authorize_http_route(remote_peer, false, "GET", "/v1/ssh", &cfg),
        Err((403, "Forbidden", "paired_tls_required"))
    );
    assert_eq!(
        authorize_http_route(remote_peer, false, "GET", "/v1/displays", &cfg),
        Err((403, "Forbidden", "paired_tls_required"))
    );
    // Authenticated TLS peer is allowed even from remote IP
    assert!(authorize_http_route(remote_peer, true, "GET", "/v1/displays", &cfg).is_ok());
    assert!(authorize_http_route(remote_peer, true, "GET", "/v1/ssh", &cfg).is_ok());

    // Live server with allow_insecure_loopback = false
    let mut server = CompanionServer::start("127.0.0.1:0".parse().unwrap(), cfg).unwrap();
    let addr = server.local_addr();
    assert!(server.is_alive());

    // Marker 0x02 remains public
    let mut s_fp = TcpStream::connect(addr).unwrap();
    s_fp.write_all(&[MARKER_FINGERPRINT]).unwrap();
    let mut got_fp = [0u8; 64];
    s_fp.read_exact(&mut got_fp).unwrap();
    assert_eq!(std::str::from_utf8(&got_fp).unwrap(), fp);

    // Marker 0x03 uses binary 4-byte BE length framing: when unauthorized, the host must
    // close cleanly (0 bytes) and NEVER emit raw "HTTP/1.1 403..." onto the binary stream.
    let mut s_m3 = TcpStream::connect(addr).unwrap();
    s_m3.write_all(&[MARKER_DISPLAY_INVENTORY]).unwrap();
    let mut m3_resp = Vec::new();
    s_m3.read_to_end(&mut m3_resp).unwrap();
    assert!(
        m3_resp.is_empty(),
        "unauthorized binary Marker 0x03 must close cleanly without HTTP framing, got {} bytes: {:?}",
        m3_resp.len(),
        String::from_utf8_lossy(&m3_resp)
    );

    // Plaintext /v1/displays, /v1/lock-state, /v1/displays/lease -> 403 paired_tls_required
    for req in [
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}",
    ] {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 403 Forbidden"), "got: {resp}");
        assert!(resp.contains("paired_tls_required"), "got: {resp}");
    }

    // Plaintext /v1/ssh is allowed from loopback (local peer)
    let mut s_ssh = TcpStream::connect(addr).unwrap();
    s_ssh
        .write_all(b"GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut ssh_resp = String::new();
    s_ssh.read_to_string(&mut ssh_resp).unwrap();
    assert!(ssh_resp.starts_with("HTTP/1.1 200 OK"), "got: {ssh_resp}");

    // Transfer-Encoding -> 400
    let mut s_te = TcpStream::connect(addr).unwrap();
    s_te.write_all(b"POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nTransfer-Encoding: chunked\r\n\r\n")
        .unwrap();
    let mut te_resp = String::new();
    s_te.read_to_string(&mut te_resp).unwrap();
    assert!(te_resp.starts_with("HTTP/1.1 400 Bad Request"), "got: {te_resp}");

    // Duplicate Content-Length -> 400
    let mut s_dup = TcpStream::connect(addr).unwrap();
    s_dup.write_all(b"POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}")
        .unwrap();
    let mut dup_resp = String::new();
    s_dup.read_to_string(&mut dup_resp).unwrap();
    assert!(dup_resp.starts_with("HTTP/1.1 400 Bad Request"), "got: {dup_resp}");

    // Content-Length > 8192 -> 413
    let mut s_big = TcpStream::connect(addr).unwrap();
    s_big.write_all(b"POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 9000\r\n\r\n")
        .unwrap();
    let mut big_resp = String::new();
    s_big.read_to_string(&mut big_resp).unwrap();
    assert!(big_resp.starts_with("HTTP/1.1 413 Payload Too Large"), "got: {big_resp}");

    // Oversized header (>8192 bytes without \r\n\r\n) -> 431
    let mut s_hdr = TcpStream::connect(addr).unwrap();
    let huge_hdr = format!("GET /v1/ssh HTTP/1.1\r\nX-Pad: {}\r\n\r\n", "A".repeat(8200));
    let _ = s_hdr.write_all(huge_hdr.as_bytes());
    let mut hdr_resp = String::new();
    let _ = s_hdr.read_to_string(&mut hdr_resp);
    assert!(
        hdr_resp.starts_with("HTTP/1.1 431 Request Header Fields Too Large"),
        "got: {hdr_resp}"
    );

    server.stop();
}

#[derive(Debug)]
struct PinnedHostSpkiVerifier {
    expected_spki_fp: String,
    provider: std::sync::Arc<rustls::crypto::CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for PinnedHostSpkiVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &rustls_pki_types::CertificateDer<'_>,
        _intermediates: &[rustls_pki_types::CertificateDer<'_>],
        _server_name: &rustls_pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls_pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let got_fp = piulink_linux_host::host_state::compute_spki_sha256_fingerprint(
            end_entity.as_ref(),
        )
        .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        if got_fp.eq_ignore_ascii_case(&self.expected_spki_fp) {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::NotValidForName,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls_pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn mtls_http_request(
    addr: std::net::SocketAddr,
    expected_host_fp: &str,
    client_cert_der: Vec<u8>,
    client_key_der: Vec<u8>,
    raw_http_request: &str,
) -> String {
    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let verifier = std::sync::Arc::new(PinnedHostSpkiVerifier {
        expected_spki_fp: expected_host_fp.to_string(),
        provider: provider.clone(),
    });
    let client_cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(
            vec![rustls_pki_types::CertificateDer::from(client_cert_der)],
            rustls_pki_types::PrivateKeyDer::Pkcs8(rustls_pki_types::PrivatePkcs8KeyDer::from(
                client_key_der,
            )),
        )
        .unwrap();

    let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let mut conn =
        rustls::ClientConnection::new(std::sync::Arc::new(client_cfg), server_name).unwrap();
    let mut tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(5))).unwrap();

    let mut tls = rustls::Stream::new(&mut conn, &mut tcp);
    tls.write_all(raw_http_request.as_bytes()).unwrap();
    tls.flush().unwrap();

    let mut resp = String::new();
    match tls.read_to_string(&mut resp) {
        Ok(_) => resp,
        Err(err)
            if matches!(
                err.kind(),
                std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
            ) && !resp.is_empty() =>
        {
            resp
        }
        Err(err) => panic!("mTLS read failed: {err} (partial: {resp})"),
    }
}

#[test]
fn companion_mtls_enforces_paired_client_certs_and_updates_display_state() {
    let root = temp_root("mtls");
    let paths = XdgPaths::from_root(root.clone());
    let mut store = HostStateStore::open(paths.clone()).unwrap();

    // Verify Host X.509 cert + key PEM persisted & fingerprint equals DER SPKI SHA-256
    assert!(paths.host_cert_file().exists());
    assert!(paths.host_key_file().exists());
    let expected_spki_fp = piulink_linux_host::host_state::compute_spki_sha256_fingerprint(
        &store.tls_identity().cert_der,
    )
    .unwrap();
    assert_eq!(store.host_fingerprint(), expected_spki_fp);

    // Generate real paired & unpaired client certificates with rcgen
    let paired_client = rcgen::generate_simple_self_signed(vec!["paired-client".into()]).unwrap();
    let paired_cert_der = paired_client.cert.der().to_vec();
    let paired_key_der = paired_client.signing_key.serialize_der();
    let paired_fp = piulink_linux_host::host_state::compute_cert_sha256_fingerprint(&paired_cert_der);

    let unpaired_client =
        rcgen::generate_simple_self_signed(vec!["unpaired-client".into()]).unwrap();
    let unpaired_cert_der = unpaired_client.cert.der().to_vec();
    let unpaired_key_der = unpaired_client.signing_key.serialize_der();

    // Pair only `paired_client` in HostStateStore (trusted requires host password)
    store.set_access_password_hash(Some("test-hash".to_string())).unwrap();
    store
        .upsert_device(PairedDevice {
            uuid: "client-mtls-1".to_string(),
            name: "Paired Client".to_string(),
            fingerprint: paired_fp,
            access_key_fingerprint: None,
            trusted: true,
            addresses: vec!["127.0.0.1".to_string()],
            transfer_token: None,
        })
        .unwrap();

    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);
    let journal_path = paths.display_journal_file();
    let ssh_pending_path = paths.ssh_pending_file();
    let auth_keys_path = root.join("authorized_keys");

    let mut server = CompanionServer::start(
        "127.0.0.1:0".parse().unwrap(),
        CompanionServerConfig {
            host_fingerprint: store.host_fingerprint().to_string(),
            ssh_port: 2222,
            username: "linuxuser".to_string(),
            displays,
            allow_insecure_loopback: false,
            host_cert_pem: Some(store.tls_identity().cert_pem.clone()),
            host_key_pem: Some(store.tls_identity().key_pem.clone()),
            paired_fingerprints: store.paired_fingerprints(),
            selected_display_id: None,
            display_journal_path: Some(journal_path.clone()),
            ssh_pending_path: Some(ssh_pending_path.clone()),
            ssh_authorized_keys_path: Some(auth_keys_path.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let addr = server.local_addr();

    // Marker 0x02 returns the canonical SPKI SHA-256 host fingerprint
    let mut s_fp = TcpStream::connect(addr).unwrap();
    s_fp.write_all(&[MARKER_FINGERPRINT]).unwrap();
    let mut got_fp = [0u8; 64];
    s_fp.read_exact(&mut got_fp).unwrap();
    let advertised_fp = std::str::from_utf8(&got_fp).unwrap();
    assert_eq!(advertised_fp, expected_spki_fp);

    // 1. Paired client cert -> GET /v1/displays returns 200 OK with real JSON inventory
    let resp_displays = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(
        resp_displays.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK, got: {resp_displays}"
    );
    let body_displays = resp_displays.split_once("\r\n\r\n").unwrap().1;
    let inv_before: CompanionInventory = serde_json::from_str(body_displays).unwrap();
    assert_eq!(inv_before.displays.len(), 2);
    assert!(inv_before.supports_session_displays);
    assert_eq!(inv_before.selected_display().unwrap(), &inv_before.displays[0]);
    for d in &inv_before.displays {
        assert!(uuid::Uuid::parse_str(&d.device_id).is_ok());
        let key = d.session_output_key.as_deref().unwrap();
        assert!(key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    // 2. Paired client cert -> POST /v1/displays/select updates live display state & writes DisplayRestoreJournal
    let select_payload =
        r#"{"deviceId":"linux-x11-DP-2","exclusive":false,"width":1920,"height":1080}"#;
    let select_req = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        select_payload.len(),
        select_payload
    );
    let resp_select = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        &select_req,
    );
    assert!(
        resp_select.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK, got: {resp_select}"
    );
    assert!(resp_select.contains("\"status\":\"ready\""));
    assert!(resp_select.contains("\"selectedDeviceId\":\"linux-x11-DP-2\""));
    assert!(resp_select.contains("\"journalWritten\":true"));
    assert_eq!(
        server.selected_display_id().as_deref(),
        Some("linux-x11-DP-2")
    );
    let journal = DisplayRestoreJournal::new(journal_path);
    assert!(journal.load_pending().is_some());

    // The session API must use the inventory's output keys. A paired TLS
    // identity alone cannot switch capture with a stale session identifier.
    let session_request = |payload: &str| {
        let request = format!(
            "POST /v1/displays/session HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            payload.len(), payload
        );
        mtls_http_request(
            addr, advertised_fp, paired_cert_der.clone(), paired_key_der.clone(), &request,
        )
    };
    let list = session_request(r#"{"action":"list"}"#);
    let rows: serde_json::Value = serde_json::from_str(list.split_once("\r\n\r\n").unwrap().1).unwrap();
    let outputs = rows["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 2);
    let active = outputs.iter().find(|row| row["capture"] == true).unwrap();
    assert_eq!(active["key"], inv_before.displays[1].session_output_key.as_deref().unwrap());
    let stale = session_request(r#"{"action":"capture","key":"linux-x11-DP-0","sessionId":"stale"}"#);
    assert!(stale.starts_with("HTTP/1.1 403"));
    assert_eq!(server.selected_display_id().as_deref(), Some("linux-x11-DP-2"));

    // Subsequent GET /v1/displays reflects the newly selected display
    let resp_displays_after = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    let body_after = resp_displays_after.split_once("\r\n\r\n").unwrap().1;
    let inv_after: CompanionInventory = serde_json::from_str(body_after).unwrap();
    assert_eq!(
        inv_after.selected_display().unwrap().device_id,
        inv_before.displays[1].device_id
    );

    // Paired client cert -> POST /v1/displays/lease, GET /v1/lock-state, GET /v1/ssh, POST /v1/ssh/authorize
    let resp_lease = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}",
    );
    assert!(resp_lease.starts_with("HTTP/1.1 200 OK"), "{resp_lease}");

    let resp_lock = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(resp_lock.starts_with("HTTP/1.1 200 OK"), "{resp_lock}");

    let resp_ssh = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der.clone(),
        paired_key_der.clone(),
        "GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(resp_ssh.starts_with("HTTP/1.1 200 OK"), "{resp_ssh}");
    assert!(resp_ssh.contains("\"username\":\"linuxuser\""));

    let ssh_auth_body = r#"{"publicKey":"ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl mtls@piulink","device":"Paired Client"}"#;
    let ssh_auth_req = format!(
        "POST /v1/ssh/authorize HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        ssh_auth_body.len(),
        ssh_auth_body
    );
    let resp_ssh_auth = mtls_http_request(
        addr,
        advertised_fp,
        paired_cert_der,
        paired_key_der,
        &ssh_auth_req,
    );
    assert!(
        resp_ssh_auth.starts_with("HTTP/1.1 200 OK"),
        "{resp_ssh_auth}"
    );
    assert!(resp_ssh_auth.contains("\"status\":\"pending\""));
    let ssh_mgr = SshApprovalManager::new(ssh_pending_path, auth_keys_path);
    assert!(ssh_mgr.pending().is_some());

    // 3. Unpaired client cert -> GET /v1/displays returns 403 paired_tls_required
    let resp_unpaired = mtls_http_request(
        addr,
        advertised_fp,
        unpaired_cert_der,
        unpaired_key_der,
        "GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n",
    );
    assert!(
        resp_unpaired.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 Forbidden, got: {resp_unpaired}"
    );
    assert!(resp_unpaired.contains("paired_tls_required"));

    // 4. Plaintext TCP without --allow-insecure-loopback -> GET /v1/displays returns 403 paired_tls_required
    let mut s_plain = TcpStream::connect(addr).unwrap();
    s_plain
        .write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .unwrap();
    let mut plain_resp = String::new();
    s_plain.read_to_string(&mut plain_resp).unwrap();
    assert!(
        plain_resp.starts_with("HTTP/1.1 403 Forbidden"),
        "expected 403 Forbidden, got: {plain_resp}"
    );
    assert!(plain_resp.contains("paired_tls_required"));

    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn companion_per_peer_limiter_null_exclusive_and_same_owner_lease_supersede() {
    use piulink_linux_host::companion::{
        PeerConnectionLimiter, MAX_CONNECTIONS_PER_PEER,
    };
    use piulink_linux_host::host_state::compute_cert_sha256_fingerprint;
    use std::net::IpAddr;

    // 1. Unit check PeerConnectionLimiter (IPv4 + IPv4-mapped IPv6 sharing one cap)
    let limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);
    let attacker: IpAddr = "192.0.2.10".parse().unwrap();
    let mapped: IpAddr = "::ffff:192.0.2.10".parse().unwrap();
    let other: IpAddr = "192.0.2.11".parse().unwrap();
    let mut guards = Vec::new();
    for _ in 0..MAX_CONNECTIONS_PER_PEER {
        guards.push(limiter.try_acquire(attacker).unwrap());
    }
    assert!(limiter.try_acquire(attacker).is_none());
    assert!(limiter.try_acquire(mapped).is_none());
    let other_guard = limiter.try_acquire(other).unwrap();
    drop(guards);
    assert_eq!(limiter.active_for(attacker), 0);
    drop(other_guard);

    // 2. Live mTLS test: explicit null exclusive, same-owner lease supersede, and other-owner 409 stream_active
    let root = temp_root("mtls-lease");
    let paths = XdgPaths::from_root(root.clone());
    let store = HostStateStore::open(paths).unwrap();
    let client_a = rcgen::generate_simple_self_signed(vec!["client-a".into()]).unwrap();
    let cert_a = client_a.cert.der().to_vec();
    let key_a = client_a.signing_key.serialize_der();
    let client_b = rcgen::generate_simple_self_signed(vec!["client-b".into()]).unwrap();
    let cert_b = client_b.cert.der().to_vec();
    let key_b = client_b.signing_key.serialize_der();
    let fp_a = compute_cert_sha256_fingerprint(&cert_a);
    let fp_b = compute_cert_sha256_fingerprint(&cert_b);
    let displays = parse_xrandr_query(SAMPLE_XRANDR, false);

    let mut server = CompanionServer::start(
        "127.0.0.1:0".parse().unwrap(),
        CompanionServerConfig {
            host_fingerprint: store.host_fingerprint().to_string(),
            ssh_port: 22,
            username: "linuxuser".to_string(),
            displays,
            allow_insecure_loopback: false,
            host_cert_pem: Some(store.tls_identity().cert_pem.clone()),
            host_key_pem: Some(store.tls_identity().key_pem.clone()),
            paired_fingerprints: vec![fp_a, fp_b],
            selected_display_id: None,
            display_journal_path: None,
            ssh_pending_path: None,
            ssh_authorized_keys_path: None,
            ..Default::default()
        },
    )
    .unwrap();
    let addr = server.local_addr();
    let host_fp = store.host_fingerprint();

    // Explicit `"exclusive": null` succeeds for owner A
    let body_null = r#"{"deviceId":"linux-x11-DP-2","exclusive":null,"width":1920,"height":1080}"#;
    let req_null = format!(
        "POST /v1/displays/select HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        body_null.len(),
        body_null
    );
    let r1 = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &req_null);
    assert!(r1.starts_with("HTTP/1.1 200 OK"), "{r1}");

    // Same owner A retrying supersedes its own stale lease
    let r2 = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &req_null);
    assert!(r2.starts_with("HTTP/1.1 200 OK"), "{r2}");

    // Different owner B gets 409 stream_active
    let r3 = mtls_http_request(addr, host_fp, cert_b.clone(), key_b.clone(), &req_null);
    assert!(r3.starts_with("HTTP/1.1 409 Conflict"), "{r3}");
    assert!(r3.contains("stream_active"), "{r3}");

    // Owner A keepalive extends TTL and keeps owner B blocked with 409
    let keepalive_body = r#"{"action":"keepalive"}"#;
    let keepalive_req = format!(
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        keepalive_body.len(),
        keepalive_body
    );
    let r_ka = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &keepalive_req);
    assert!(r_ka.starts_with("HTTP/1.1 200 OK"), "{r_ka}");
    let r_still_busy = mtls_http_request(addr, host_fp, cert_b.clone(), key_b.clone(), &req_null);
    assert!(r_still_busy.starts_with("HTTP/1.1 409 Conflict"), "{r_still_busy}");

    // Owner A releases lease ("release") -> owner B succeeds
    let release_body = r#"{"action":"release"}"#;
    let release_req = format!(
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        release_body.len(),
        release_body
    );
    let r_release = mtls_http_request(addr, host_fp, cert_a.clone(), key_a.clone(), &release_req);
    assert!(r_release.starts_with("HTTP/1.1 200 OK"), "{r_release}");

    let r4 = mtls_http_request(addr, host_fp, cert_b.clone(), key_b.clone(), &req_null);
    assert!(r4.starts_with("HTTP/1.1 200 OK"), "{r4}");

    // Owner B aborts lease ("abort") -> owner A succeeds
    let abort_body = r#"{"action":"abort"}"#;
    let abort_req = format!(
        "POST /v1/displays/lease HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
        abort_body.len(),
        abort_body
    );
    let r_abort = mtls_http_request(addr, host_fp, cert_b, key_b, &abort_req);
    assert!(r_abort.starts_with("HTTP/1.1 200 OK"), "{r_abort}");

    let r5 = mtls_http_request(addr, host_fp, cert_a, key_a, &req_null);
    assert!(r5.starts_with("HTTP/1.1 200 OK"), "{r5}");

    server.stop();
    let _ = std::fs::remove_dir_all(&root);
}
