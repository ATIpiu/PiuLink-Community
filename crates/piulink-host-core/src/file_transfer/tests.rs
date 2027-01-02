use super::*;
use crate::access_authority::DeviceAccessAuthority;
use crate::config::FILE_TRANSFER_PORT;
use crate::tls_identity::HostTlsIdentity;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "piulink-ft-{tag}-{}",
        Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn file_transfer_config_token_rotation_and_staging() {
    let dir = temp_dir("mgr");
    let mgr = FileTransferManager::new(dir.join("ft.json"), dir.join("staging"));

    let cfg1 = mgr.load_or_create().unwrap();
    assert_eq!(cfg1.token.len(), 48);
    assert_eq!(cfg1.listen_port, FILE_TRANSFER_PORT);

    let new_inbox = dir.join("my-inbox");
    let cfg2 = mgr.set_inbox_dir(&new_inbox).unwrap();
    assert!(new_inbox.is_dir());
    assert_eq!(cfg2.inbox_dir, new_inbox.to_string_lossy());

    let cfg3 = mgr.rotate_token().unwrap();
    assert_ne!(cfg3.token, cfg2.token);
    assert_eq!(cfg3.inbox_dir, cfg2.inbox_dir);

    // Stage a file and list it
    let src = dir.join("hello.txt");
    fs::write(&src, b"piulink-transfer-payload").unwrap();
    let staged = mgr.stage_file(&src).unwrap();
    assert_eq!(staged.name, "hello.txt");
    assert_eq!(staged.size_bytes, 24);

    let list = mgr.list_staged_files().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "hello.txt");

    // Re-staging the same filename must fail cleanly due to create_new
    assert!(mgr.stage_file(&src).is_err());

    // Reject relative, parent-traversal, and UNC inbox paths
    assert!(mgr.set_inbox_dir(Path::new("relative\\inbox")).is_err());
    assert!(mgr.set_inbox_dir(&dir.join("..").join("escape")).is_err());
    #[cfg(windows)]
    assert!(mgr.set_inbox_dir(Path::new(r"\\server\share\inbox")).is_err());

    // Enforce max_file_size_mb
    let mut small_cfg = mgr.load_or_create().unwrap();
    small_cfg.max_file_size_mb = 0;
    mgr.save(&small_cfg).unwrap();
    let src2 = dir.join("too-big.txt");
    fs::write(&src2, b"1").unwrap();
    assert!(mgr.stage_file(&src2).is_err());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn register_paired_peer_preserves_existing_receiver_port_and_reports_directory_v1_true() {
    let dir = temp_dir("pair-port");
    let mgr = FileTransferManager::new(dir.join("ft.json"), dir.join("staging"));
    let cfg0 = mgr.load_or_create().unwrap();

    let resp = FileTransferPairResponse::ready(&cfg0, "HOSTFP", Some(48013));
    assert!(resp.directory_v1);
    assert_eq!(resp.receiver_port, Some(48013));

    // First pair registers receiver port 48013.
    let (_, port1) = mgr
        .register_paired_peer(
            "dev-12345678".into(),
            "Desktop".into(),
            "192.168.1.50".into(),
            Some(48013),
            "FP-AAA".into(),
            cfg0.token.clone(),
        )
        .unwrap();
    assert_eq!(port1, Some(48013));

    // Subsequent send-only pair (receiver_port = None) must NOT overwrite 48013.
    let (cfg2, port2) = mgr
        .register_paired_peer(
            "dev-12345678".into(),
            "Desktop Renamed".into(),
            "192.168.1.51".into(),
            None,
            "fp-aaa".into(),
            cfg0.token.clone(),
        )
        .unwrap();
    assert_eq!(port2, Some(48013));
    assert_eq!(cfg2.peers.len(), 1);
    assert_eq!(cfg2.peers[0].port, 48013);
    assert_eq!(cfg2.peers[0].device_name, "Desktop Renamed");
    assert_eq!(cfg2.peers[0].address, "192.168.1.51");

    // New send-only peer without prior port stores port = 0 and returns None.
    let (cfg3, port3) = mgr
        .register_paired_peer(
            "dev-87654321".into(),
            "Phone".into(),
            "192.168.1.60".into(),
            None,
            "FP-BBB".into(),
            cfg0.token.clone(),
        )
        .unwrap();
    assert_eq!(port3, None);
    assert_eq!(cfg3.peers.len(), 2);
    let phone = cfg3.peers.iter().find(|p| p.device_id == "dev-87654321").unwrap();
    assert_eq!(phone.port, 0);

    let _ = fs::remove_dir_all(&dir);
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
fn reverse_route_delivers_to_the_live_pinned_receiver_only() {
    let dir = temp_dir("reverse");
    let inbox = dir.join("inbox");
    let receiver = FileTransferManager::new(dir.join("rx.json"), dir.join("rx-stage"));
    let token = receiver.set_inbox_dir(&inbox).unwrap().token;
    let sender = FileTransferManager::new(dir.join("tx.json"), dir.join("tx-stage"));
    let rx = HostTlsIdentity::generate().unwrap();
    let tx = HostTlsIdentity::load_or_create(&dir).unwrap();
    let mut auth = DeviceAccessAuthority::open(dir.join("access.json")).unwrap();
    auth.register_device(&tx.fingerprint_sha256_upper, "Host", true).unwrap();
    let mut server = FileTransferTlsServer::start("127.0.0.1:0".parse().unwrap(),
        receiver, Arc::new(Mutex::new(auth)), &rx).unwrap();
    sender.register_paired_peer("device-12345678".into(), "Client".into(),
        "::ffff:127.0.0.1".into(), Some(48013), rx.fingerprint_sha256_upper.clone(), token).unwrap();
    let cert = rustls_pemfile::certs(&mut std::io::Cursor::new(rx.cert_pem.as_bytes()))
        .next().unwrap().unwrap();
    let route = crate::direct_invite::test_reverse_route(cert.as_ref(), server.local_addr().port());
    let (sent, errors) = send_text_to_paired_peers(&sender, &dir, "text.txt", "routed");
    assert_eq!(sent, 1, "{errors:?}");
    assert_eq!(fs::read(inbox.join("text.txt")).unwrap(), b"routed");
    let source = dir.join("file.bin");
    fs::write(&source, b"payload").unwrap();
    assert_eq!(send_file_to_paired_peers(&sender, &dir, &source).0, 1);
    assert_eq!(fs::read(inbox.join("file.bin")).unwrap(), b"payload");
    drop(route);
    let (sent, errors) = send_text_to_paired_peers(&sender, &dir, "lost.txt", "expired");
    assert_eq!(sent, 0);
    assert_eq!(errors.len(), 1);
    assert!(!inbox.join("lost.txt").exists());
    server.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_transfer_tls_server_receives_and_verifies_token() {
    let dir = temp_dir("tls-rx");
    let inbox = dir.join("inbox");
    let mgr = FileTransferManager::new(dir.join("ft.json"), dir.join("staging"));
    let cfg = mgr.set_inbox_dir(&inbox).unwrap();

    let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let mut auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    auth.register_device(&client_id.fingerprint_sha256_upper, "Tablet", true)
        .unwrap();
    let shared_auth = Arc::new(Mutex::new(auth));

    let mut server = FileTransferTlsServer::start(
        "127.0.0.1:0".parse().unwrap(),
        mgr,
        shared_auth,
        &host_id,
    )
    .unwrap();
    let addr = server.local_addr();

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

    let dev_id = "device-12345678";
    let name = "demo.txt";
    let payload = b"hello-rust-file-transfer";
    let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
    let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
    let tcp = TcpStream::connect(addr).unwrap();
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    tls.write_all(TRANSFER_MAGIC_FILE).unwrap();
    tls.write_all(&(dev_id.len() as u16).to_be_bytes()).unwrap();
    tls.write_all(&(cfg.token.len() as u16).to_be_bytes()).unwrap();
    tls.write_all(&(name.len() as u16).to_be_bytes()).unwrap();
    tls.write_all(&(payload.len() as i64).to_be_bytes()).unwrap();
    tls.write_all(dev_id.as_bytes()).unwrap();
    tls.write_all(cfg.token.as_bytes()).unwrap();
    tls.write_all(name.as_bytes()).unwrap();
    tls.write_all(payload).unwrap();
    tls.flush().unwrap();

    let mut ack = [0u8; 1];
    tls.read_exact(&mut ack).unwrap();
    assert_eq!(ack[0], 1);
    assert_eq!(fs::read(inbox.join("demo.txt")).unwrap(), payload);

    server.stop();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn directory_piudir01_piutree1_roundtrip_and_collision_suffix() {
    let dir = temp_dir("dir-piutree1");
    let inbox = dir.join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    let mgr = FileTransferManager::new(dir.join("ft.json"), dir.join("staging"));
    let cfg = mgr.set_inbox_dir(&inbox).unwrap();

    let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
    let client_id = HostTlsIdentity::generate().unwrap();
    let mut auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
    auth.register_device(&client_id.fingerprint_sha256_upper, "Client", true)
        .unwrap();
    let authority = Arc::new(Mutex::new(auth));

    let mut server = FileTransferTlsServer::start(
        "127.0.0.1:0".parse().unwrap(),
        mgr.clone(),
        authority,
        &host_id,
    )
    .unwrap();
    let addr = server.local_addr();

    let build_archive = |content: &[u8]| {
        let mut out = Vec::new();
        out.extend_from_slice(TRANSFER_ARCHIVE_MAGIC_DIR);
        // Dir tag = 1
        let d = b"sub";
        out.push(1);
        out.extend_from_slice(&(d.len() as u16).to_be_bytes());
        out.extend_from_slice(d);
        // File tag = 2
        let f = b"sub/hello.txt";
        out.push(2);
        out.extend_from_slice(&(f.len() as u16).to_be_bytes());
        out.extend_from_slice(f);
        out.extend_from_slice(&(content.len() as u64).to_be_bytes());
        out.extend_from_slice(content);
        // End tag = 0
        out.push(0);
        out
    };

    let send_dir = |payload: &[u8], dir_name: &str| {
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
        let dev_id = "device-12345678";
        let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
        let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
        let tcp = TcpStream::connect(addr).unwrap();
        let mut tls = rustls::StreamOwned::new(conn, tcp);
        tls.write_all(TRANSFER_MAGIC_DIR).unwrap();
        tls.write_all(&(dev_id.len() as u16).to_be_bytes()).unwrap();
        tls.write_all(&(cfg.token.len() as u16).to_be_bytes()).unwrap();
        tls.write_all(&(dir_name.len() as u16).to_be_bytes()).unwrap();
        tls.write_all(&(payload.len() as i64).to_be_bytes()).unwrap();
        tls.write_all(dev_id.as_bytes()).unwrap();
        tls.write_all(cfg.token.as_bytes()).unwrap();
        tls.write_all(dir_name.as_bytes()).unwrap();
        tls.write_all(payload).unwrap();
        tls.flush().unwrap();
        let mut ack = [0u8; 1];
        tls.read_exact(&mut ack).unwrap();
        ack[0]
    };

    let archive1 = build_archive(b"first");
    assert_eq!(send_dir(&archive1, "folder"), 1);
    assert_eq!(fs::read(inbox.join("folder").join("sub").join("hello.txt")).unwrap(), b"first");

    let archive2 = build_archive(b"second");
    assert_eq!(send_dir(&archive2, "folder"), 1);
    assert_eq!(
        fs::read(inbox.join("folder (2)").join("sub").join("hello.txt")).unwrap(),
        b"second"
    );

    server.stop();
    let _ = fs::remove_dir_all(&dir);
}
