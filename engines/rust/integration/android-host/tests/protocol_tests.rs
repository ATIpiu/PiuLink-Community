use aes_gcm::aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes_gcm::aes::Aes128;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use piulink_android_host::companion::{CMD_DISPLAY_MANIFEST, CMD_FINGERPRINT};
use piulink_android_host::identity::{cert_sha256_hex, parse_single_cert_der, HostIdentity};
use piulink_android_host::rtsp_stream::parse_input_packet;
use piulink_android_host::{AndroidHostRuntime, HostConfig, HostEvent};
use piulink_client_core::{generate_client_identity, PinVerifier};
use piulink_wire::{keyboard, media_crypto, rtsp_record, video_cipher::VideoCipher};
use rsa::pkcs1v15::{Signature as RsaSignature, SigningKey, VerifyingKey};
use rsa::pkcs8::{DecodePrivateKey, DecodePublicKey};
use rsa::signature::{SignatureEncoding, Signer, Verifier};
use rsa::{RsaPrivateKey, RsaPublicKey};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rusty_enet::{EventNoRef, Host, HostSettings, Packet, PacketReceived, Socket, SocketOptions, MTU_MAX};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use x509_parser::parse_x509_certificate;

static NEXT_PORT: AtomicU16 = AtomicU16::new(51200);

fn alloc_base_port() -> u16 {
    NEXT_PORT.fetch_add(40, Ordering::SeqCst)
}

fn http_request(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect HTTP");
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let req = match body {
        Some(b) => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    };
    stream.write_all(req.as_bytes()).unwrap();
    stream.flush().unwrap();
    let mut raw = String::new();
    let _ = stream.read_to_string(&mut raw);
    parse_http_response(&raw)
}

fn https_request(
    port: u16,
    tls_cfg: Arc<ClientConfig>,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> (u16, String) {
    let tcp = TcpStream::connect(("127.0.0.1", port)).expect("connect HTTPS");
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let server_name = ServerName::try_from("localhost").unwrap();
    let conn = ClientConnection::new(tls_cfg, server_name).unwrap();
    let mut tls = StreamOwned::new(conn, tcp);
    let req = match body {
        Some(b) => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
        ),
    };
    tls.write_all(req.as_bytes()).unwrap();
    tls.flush().unwrap();
    let mut raw = String::new();
    let _ = tls.read_to_string(&mut raw);
    parse_http_response(&raw)
}

fn parse_http_response(raw: &str) -> (u16, String) {
    let (head, body) = raw.split_once("\r\n\r\n").expect("valid HTTP response");
    let status = head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u16>()
        .unwrap();
    (status, body.to_owned())
}

fn xml_text(xml: &str, tag: &str) -> String {
    let doc = roxmltree::Document::parse(xml).expect("valid XML");
    doc.descendants()
        .find(|n| n.has_tag_name(tag))
        .and_then(|n| n.text())
        .unwrap_or("")
        .to_owned()
}

fn aes_ecb_crypt(key: &[u8; 16], data: &[u8], encrypt: bool) -> Vec<u8> {
    let cipher = Aes128::new(key.into());
    let mut out = data.to_vec();
    for block in out.chunks_exact_mut(16) {
        if encrypt {
            cipher.encrypt_block(block.into());
        } else {
            cipher.decrypt_block(block.into());
        }
    }
    out
}

fn build_client_tls_config(
    client_cert_pem: &[u8],
    client_key_pem: &[u8],
    host_cert_pem: &[u8],
) -> Arc<ClientConfig> {
    let client_certs: Vec<CertificateDer<'static>> =
        rustls_pemfile::certs(&mut &client_cert_pem[..])
            .collect::<std::io::Result<Vec<_>>>()
            .unwrap();
    let client_key = rustls_pemfile::private_key(&mut &client_key_pem[..])
        .unwrap()
        .unwrap();
    let host_cert = rustls_pemfile::certs(&mut &host_cert_pem[..])
        .next()
        .unwrap()
        .unwrap();

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(PinVerifier::new(
        host_cert,
        provider.signature_verification_algorithms,
    ));
    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_client_auth_cert(client_certs, client_key)
        .unwrap();
    Arc::new(cfg)
}

#[test]
fn identity_persists_and_manages_peers() {
    let dir = tempfile::tempdir().unwrap();
    let id1 = HostIdentity::open_or_create(dir.path()).unwrap();
    assert_eq!(id1.fingerprint.len(), 64);
    assert!(id1.fingerprint.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(id1.paired_count(), 0);

    let client = generate_client_identity(None, None).unwrap();
    let client_pem = String::from_utf8(client.cert_pem).unwrap();
    let peer_uuid = id1.add_peer(&client_pem, "My Laptop").unwrap();
    assert_eq!(id1.paired_count(), 1);

    // Reload from disk and verify identical identity + persisted peer.
    let id2 = HostIdentity::open_or_create(dir.path()).unwrap();
    assert_eq!(id2.unique_id, id1.unique_id);
    assert_eq!(id2.fingerprint, id1.fingerprint);
    assert_eq!(id2.cert_pem, id1.cert_pem);
    assert_eq!(id2.paired_count(), 1);
    let peers = id2.list_peers();
    assert_eq!(peers["status"], true);
    assert_eq!(peers["named_certs"].as_array().unwrap().len(), 1);
    assert_eq!(peers["named_certs"][0]["name"], "My Laptop");

    assert!(id2.remove_peer(&peer_uuid).unwrap());
    assert_eq!(id2.paired_count(), 0);
}

#[test]
fn serverinfo_xml_and_companion_endpoints() {
    let dir = tempfile::tempdir().unwrap();
    let base_port = alloc_base_port();
    let mut runtime = AndroidHostRuntime::start(HostConfig {
        data_dir: dir.path().to_path_buf(),
        device_name: "Pixel 9 Pro".to_owned(),
        base_port,
        screen_width: 1280,
        screen_height: 2856,
        refresh_hz: 120,
    })
    .unwrap();

    let status = runtime.status();
    assert!(status.running);
    assert_eq!(status.http_port, base_port);
    assert_eq!(status.https_port, base_port - 5);
    assert_eq!(status.rtsp_port, base_port + 21);
    assert_eq!(status.companion_port, base_port + 22);

    // 1. HTTP /serverinfo
    let (code, body) = http_request(base_port, "GET", "/serverinfo?uniqueid=testclient", None);
    assert_eq!(code, 200);
    assert_eq!(xml_text(&body, "hostname"), "Pixel 9 Pro");
    assert_eq!(xml_text(&body, "uniqueid"), status.host_id);
    assert_eq!(xml_text(&body, "HttpsPort"), (base_port - 5).to_string());
    assert_eq!(xml_text(&body, "ExternalPort"), base_port.to_string());
    assert_eq!(xml_text(&body, "PairStatus"), "0");
    assert_eq!(xml_text(&body, "PiuLinkHostOs"), "android");
    assert_eq!(xml_text(&body, "Width"), "1280");
    assert_eq!(xml_text(&body, "Height"), "2856");
    assert_eq!(xml_text(&body, "RefreshRate"), "120");
    assert_eq!(xml_text(&body, "state"), "SUNSHINE_SERVER_FREE");

    // 2. Companion 0x02 fingerprint
    {
        let mut s = TcpStream::connect(("127.0.0.1", base_port + 22)).unwrap();
        s.write_all(&[CMD_FINGERPRINT]).unwrap();
        let mut fp = [0u8; 64];
        s.read_exact(&mut fp).unwrap();
        assert_eq!(std::str::from_utf8(&fp).unwrap(), status.fingerprint);
    }

    // 3. Companion 0x03 display manifest (and update_screen reflection)
    runtime.update_screen(1080, 2400, 90);
    {
        let mut s = TcpStream::connect(("127.0.0.1", base_port + 22)).unwrap();
        s.write_all(&[CMD_DISPLAY_MANIFEST]).unwrap();
        let mut json_bytes = Vec::new();
        s.read_to_end(&mut json_bytes).unwrap();
        let manifest: Value = serde_json::from_slice(&json_bytes).unwrap();
        assert_eq!(manifest["os"], "android");
        assert_eq!(manifest["hostId"], status.host_id);
        let display = &manifest["displays"][0];
        assert_eq!(display["width"], 1080);
        assert_eq!(display["height"], 2400);
        assert_eq!(display["refreshHz"], 90);
        assert_eq!(display["primary"], true);
    }

    let stopped = runtime.stop();
    assert!(!stopped.running);
}

#[test]
fn full_four_stage_pin_pairing_mtls_launch_clipboard_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let base_port = alloc_base_port();
    let runtime = Arc::new(
        AndroidHostRuntime::start(HostConfig {
            data_dir: dir.path().to_path_buf(),
            device_name: "Android Host Test".to_owned(),
            base_port,
            screen_width: 1080,
            screen_height: 1920,
            refresh_hz: 60,
        })
        .unwrap(),
    );

    let client_id = generate_client_identity(None, None).unwrap();
    let client_cert_pem = client_id.cert_pem.clone();
    let client_key_pem = client_id.pkcs8_pem.to_vec();
    let client_cert_der = rustls_pemfile::certs(&mut &client_cert_pem[..])
        .next()
        .unwrap()
        .unwrap();
    let (_, client_x509) = parse_x509_certificate(client_cert_der.as_ref()).unwrap();
    let client_cert_sig = client_x509.signature_value.data.to_vec();
    let client_rsa_key =
        RsaPrivateKey::from_pkcs8_pem(std::str::from_utf8(&client_key_pem).unwrap()).unwrap();

    let salt = [0x11u8; 16];
    let pin = "4829";
    let unique_id = "0123456789abcdef";

    // Derive AES-128 key = SHA-256(salt || pin)[..16]
    let aes_key: [u8; 16] = Sha256::new()
        .chain_update(salt)
        .chain_update(pin.as_bytes())
        .finalize()[..16]
        .try_into()
        .unwrap();

    // Stage 1: getservercert (blocks until UI calls submit_pin)
    let rt_pin = Arc::clone(&runtime);
    let pin_thread = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let events = rt_pin.poll_events(16);
            if events.iter().any(|e| matches!(e, HostEvent::PinRequested { .. })) {
                rt_pin.submit_pin(pin).unwrap();
                break;
            }
            assert!(Instant::now() < deadline, "timed out waiting for PinRequested");
            thread::sleep(Duration::from_millis(10));
        }
    });

    let stage1_path = format!(
        "/pair?uniqueid={unique_id}&devicename=TestPC&phrase=getservercert&salt={}&clientcert={}",
        hex::encode(salt),
        hex::encode(&client_cert_pem)
    );
    let (code1, body1) = http_request(base_port, "GET", &stage1_path, None);
    pin_thread.join().unwrap();
    assert_eq!(code1, 200);
    assert_eq!(xml_text(&body1, "paired"), "1");
    let server_cert_pem = hex::decode(xml_text(&body1, "plaincert")).unwrap();
    let server_cert_der = rustls_pemfile::certs(&mut &server_cert_pem[..])
        .next()
        .unwrap()
        .unwrap();
    let (_, server_x509) = parse_x509_certificate(server_cert_der.as_ref()).unwrap();
    let server_cert_sig = server_x509.signature_value.data.to_vec();
    let server_pub_key =
        RsaPublicKey::from_public_key_der(server_x509.tbs_certificate.subject_pki.raw).unwrap();

    // Stage 2: clientchallenge
    let client_challenge = [0x22u8; 16];
    let enc_challenge = aes_ecb_crypt(&aes_key, &client_challenge, true);
    let (code2, body2) = http_request(
        base_port,
        "GET",
        &format!(
            "/pair?uniqueid={unique_id}&clientchallenge={}",
            hex::encode(&enc_challenge)
        ),
        None,
    );
    assert_eq!(code2, 200);
    assert_eq!(xml_text(&body2, "paired"), "1");
    let enc_resp = hex::decode(xml_text(&body2, "challengeresponse")).unwrap();
    assert_eq!(enc_resp.len(), 48);
    let clear_resp = aes_ecb_crypt(&aes_key, &enc_resp, false);
    let server_response_hash = &clear_resp[..32];
    let server_challenge = &clear_resp[32..48];

    // Stage 3: serverchallengeresp
    let client_secret = [0x33u8; 16];
    let client_hash = Sha256::new()
        .chain_update(server_challenge)
        .chain_update(&client_cert_sig)
        .chain_update(client_secret)
        .finalize();
    let enc_proof = aes_ecb_crypt(&aes_key, &client_hash, true);
    let (code3, body3) = http_request(
        base_port,
        "GET",
        &format!(
            "/pair?uniqueid={unique_id}&serverchallengeresp={}",
            hex::encode(&enc_proof)
        ),
        None,
    );
    assert_eq!(code3, 200);
    assert_eq!(xml_text(&body3, "paired"), "1");
    let pairing_secret = hex::decode(xml_text(&body3, "pairingsecret")).unwrap();
    assert!(pairing_secret.len() > 16);
    let server_secret = &pairing_secret[..16];
    let server_sig = RsaSignature::try_from(&pairing_secret[16..]).unwrap();
    VerifyingKey::<Sha256>::new(server_pub_key)
        .verify(server_secret, &server_sig)
        .expect("server RSA signature over server_secret");

    let expected_server_hash = Sha256::new()
        .chain_update(client_challenge)
        .chain_update(&server_cert_sig)
        .chain_update(server_secret)
        .finalize();
    assert_eq!(expected_server_hash.as_slice(), server_response_hash);

    // Stage 4: clientpairingsecret
    let client_sig = SigningKey::<Sha256>::new(client_rsa_key)
        .sign(&client_secret)
        .to_bytes();
    let mut client_pairing_secret = Vec::new();
    client_pairing_secret.extend_from_slice(&client_secret);
    client_pairing_secret.extend_from_slice(&client_sig);
    let (code4, body4) = http_request(
        base_port,
        "GET",
        &format!(
            "/pair?uniqueid={unique_id}&clientpairingsecret={}",
            hex::encode(&client_pairing_secret)
        ),
        None,
    );
    assert_eq!(code4, 200);
    assert_eq!(xml_text(&body4, "paired"), "1");
    assert_eq!(runtime.status().paired_count, 1);

    // Stage 5 + mTLS endpoints
    let tls_cfg = build_client_tls_config(&client_cert_pem, &client_key_pem, &server_cert_pem);
    let https_port = base_port - 5;

    let (c_pc, b_pc) = https_request(
        https_port,
        Arc::clone(&tls_cfg),
        "GET",
        &format!("/pair?uniqueid={unique_id}&phrase=pairchallenge"),
        None,
    );
    assert_eq!(c_pc, 200);
    assert_eq!(xml_text(&b_pc, "paired"), "1");

    let (c_si, b_si) = https_request(https_port, Arc::clone(&tls_cfg), "GET", "/serverinfo", None);
    assert_eq!(c_si, 200);
    assert_eq!(xml_text(&b_si, "PairStatus"), "1");

    let (c_app, b_app) = https_request(https_port, Arc::clone(&tls_cfg), "GET", "/applist", None);
    assert_eq!(c_app, 200);
    assert_eq!(xml_text(&b_app, "AppTitle"), "Phone Screen");
    assert_eq!(xml_text(&b_app, "ID"), "1");

    // /launch
    let rikey = "0102030405060708090a0b0c0d0e0f10";
    let (c_launch, b_launch) = https_request(
        https_port,
        Arc::clone(&tls_cfg),
        "GET",
        &format!("/launch?appid=1&mode=1080x1920x60&rikey={rikey}&rikeyid=42&additionalStates=1"),
        None,
    );
    assert_eq!(c_launch, 200);
    assert_eq!(xml_text(&b_launch, "gamesession"), "1");
    let session_url = xml_text(&b_launch, "sessionUrl0");
    assert!(session_url.starts_with("rtspenc://"));
    assert!(session_url.contains(&format!(":{}", base_port + 21)));
    assert!(runtime.status().active_session);

    // Clipboard POST + GET
    let (c_cp_post, b_cp_post) = https_request(
        https_port,
        Arc::clone(&tls_cfg),
        "POST",
        "/v1/clipboard",
        Some(r#"{"text":"hello from PC"}"#),
    );
    assert_eq!(c_cp_post, 200);
    let cp_res: Value = serde_json::from_str(&b_cp_post).unwrap();
    assert_eq!(cp_res["ok"], true);
    let events = runtime.poll_events(16);
    assert!(events.contains(&HostEvent::ClipboardText {
        text: "hello from PC".to_owned()
    }));

    runtime.set_clipboard("hello from Android".to_owned());
    let (c_cp_get, b_cp_get) =
        https_request(https_port, Arc::clone(&tls_cfg), "GET", "/v1/clipboard", None);
    assert_eq!(c_cp_get, 200);
    let cp_get: Value = serde_json::from_str(&b_cp_get).unwrap();
    assert_eq!(cp_get["text"], "hello from Android");

    // /cancel
    let (c_cancel, b_cancel) =
        https_request(https_port, Arc::clone(&tls_cfg), "GET", "/cancel", None);
    assert_eq!(c_cancel, 200);
    assert_eq!(xml_text(&b_cancel, "cancel"), "1");
    assert!(!runtime.status().active_session);
    assert!(runtime.poll_events(16).contains(&HostEvent::StopCapture));
}

#[test]
fn rtsp_handshake_video_audio_push_and_enet_control() {
    let dir = tempfile::tempdir().unwrap();
    let base_port = alloc_base_port();
    let runtime = AndroidHostRuntime::start(HostConfig {
        data_dir: dir.path().to_path_buf(),
        device_name: "RTSP Test Phone".to_owned(),
        base_port,
        screen_width: 1280,
        screen_height: 720,
        refresh_hz: 60,
    })
    .unwrap();

    // Prepare an active session directly via state (equivalent to /launch).
    let key = [0x42u8; 16];
    let key_id = 77u32;
    runtime.state().rtsp_manager.prepare_session(
        key,
        key_id,
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        "TestPeer".to_owned(),
        1280,
        720,
        60,
    );

    // Connect to RTSP over encrypted framing (rtspenc://).
    let mut rtsp = TcpStream::connect(("127.0.0.1", base_port + 21)).unwrap();
    rtsp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();

    let send_enc_rtsp = |sock: &mut TcpStream, seq: u32, req: &str| -> String {
        let mut record = vec![0u8; rtsp_record::HEADER];
        record.extend_from_slice(req.as_bytes());
        assert!(rtsp_record::seal(&key, false, seq, &mut record));
        sock.write_all(&record).unwrap();
        sock.flush().unwrap();

        let mut hdr = [0u8; rtsp_record::HEADER];
        sock.read_exact(&mut hdr).unwrap();
        let len = rtsp_record::encrypted_payload_length(hdr[..4].try_into().unwrap()).unwrap();
        let mut resp = hdr.to_vec();
        resp.resize(rtsp_record::HEADER + len as usize, 0);
        sock.read_exact(&mut resp[rtsp_record::HEADER..]).unwrap();
        assert!(rtsp_record::open(&key, true, &mut resp));
        String::from_utf8(resp[rtsp_record::HEADER..].to_vec()).unwrap()
    };

    let r1 = send_enc_rtsp(&mut rtsp, 1, "OPTIONS rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 1\r\n\r\n");
    assert!(r1.starts_with("RTSP/1.0 200 OK"), "{r1}");

    let r2 = send_enc_rtsp(&mut rtsp, 2, "DESCRIBE rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 2\r\n\r\n");
    assert!(r2.starts_with("RTSP/1.0 200 OK"), "{r2}");
    assert!(r2.contains("encryptionSupported:7"));

    let r3 = send_enc_rtsp(
        &mut rtsp,
        3,
        "SETUP streamid=video/0/0 RTSP/1.0\r\nCSeq: 3\r\n\r\n",
    );
    assert!(r3.starts_with("RTSP/1.0 200 OK"), "{r3}");
    let ping_payload = r3
        .lines()
        .find_map(|l| l.strip_prefix("X-SS-Ping-Payload: "))
        .unwrap()
        .trim()
        .to_owned();
    let session_id = r3
        .lines()
        .find_map(|l| l.strip_prefix("Session: "))
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_owned();

    let r4 = send_enc_rtsp(
        &mut rtsp,
        4,
        &format!("SETUP streamid=audio/0/0 RTSP/1.0\r\nCSeq: 4\r\nSession: {session_id}\r\n\r\n"),
    );
    assert!(r4.starts_with("RTSP/1.0 200 OK"), "{r4}");

    let r5 = send_enc_rtsp(
        &mut rtsp,
        5,
        &format!(
            "SETUP streamid=control/13/0 RTSP/1.0\r\nCSeq: 5\r\nSession: {session_id}\r\n\r\n"
        ),
    );
    assert!(r5.starts_with("RTSP/1.0 200 OK"), "{r5}");
    let connect_token: u32 = r5
        .lines()
        .find_map(|l| l.strip_prefix("X-SS-Connect-Data: "))
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    let sdp = concat!(
        "a=x-nv-video[0].clientViewportWd:1280\r\n",
        "a=x-nv-video[0].clientViewportHt:720\r\n",
        "a=x-nv-video[0].maxFPS:60\r\n",
        "a=x-nv-video[0].packetSize:1024\r\n",
        "a=x-nv-video[0].videoEncoderSlicesPerFrame:1\r\n",
        "a=x-nv-video[0].maxNumReferenceFrames:1\r\n",
        "a=x-nv-vqos[0].bitStreamFormat:0\r\n",
        "a=x-nv-vqos[0].bw.maximumBitrateKbps:12000\r\n",
        "a=x-nv-vqos[0].fec.minRequiredFecPackets:1\r\n",
        "a=x-nv-video[0].dynamicRangeMode:0\r\n",
        "a=x-ss-video[0].chromaSamplingType:0\r\n",
        "a=x-nv-audio.surround.numChannels:2\r\n",
        "a=x-nv-audio.surround.channelMask:3\r\n",
        "a=x-nv-audio.surround.AudioQuality:0\r\n",
        "a=x-nv-aqos.packetDuration:5\r\n",
        "a=x-ss-general.encryptionEnabled:7\r\n",
        "a=x-nv-general.featureFlags:167\r\n",
        "a=x-nv-general.useReliableUdp:13\r\n",
    );
    let r6 = send_enc_rtsp(
        &mut rtsp,
        6,
        &format!(
            "ANNOUNCE rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 6\r\nSession: {session_id}\r\nContent-Length: {}\r\n\r\n{sdp}",
            sdp.len()
        ),
    );
    assert!(r6.starts_with("RTSP/1.0 200 OK"), "{r6}");

    let r7 = send_enc_rtsp(
        &mut rtsp,
        7,
        &format!("PLAY rtsp://127.0.0.1/ RTSP/1.0\r\nCSeq: 7\r\nSession: {session_id}\r\n\r\n"),
    );
    assert!(r7.starts_with("RTSP/1.0 200 OK"), "{r7}");

    // Verify StartCapture event emitted on PLAY
    let events = runtime.poll_events(16);
    assert!(events.contains(&HostEvent::StartCapture {
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_kbps: 12000,
        codec: "h264".to_owned(),
    }));

    // Send UDP video ping and push an Annex-B IDR frame
    let video_client = UdpSocket::bind("127.0.0.1:0").unwrap();
    video_client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut ping = [0u8; 20];
    ping[..16].copy_from_slice(ping_payload.as_bytes());
    video_client
        .send_to(&ping, ("127.0.0.1", base_port + 9))
        .unwrap();
    thread::sleep(Duration::from_millis(50));

    let mut idr_au = vec![0, 0, 0, 1, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65];
    idr_au.extend_from_slice(&[0x5A; 600]);
    assert!(runtime.push_video_access_unit(&idr_au, true, 16_667));
    assert_eq!(runtime.status().video_frames_sent, 1);

    let mut pkt = [0u8; 2048];
    let (n, _) = video_client.recv_from(&mut pkt).unwrap();
    let receiver_cipher = VideoCipher::new(&key).unwrap();
    assert!(receiver_cipher.open(&mut pkt[..n]));
    assert_eq!(pkt[67], 2, "decrypted video packet must mark IDR frame");

    // Send UDP audio ping and push an Opus frame
    let audio_client = UdpSocket::bind("127.0.0.1:0").unwrap();
    audio_client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    audio_client
        .send_to(&ping, ("127.0.0.1", base_port + 11))
        .unwrap();
    thread::sleep(Duration::from_millis(50));
    assert!(runtime.push_audio_opus(&[0xFC, 0xFF, 0xFE, 0x11, 0x22, 0x33]));
    assert_eq!(runtime.status().audio_frames_sent, 1);
    let (an, _) = audio_client.recv_from(&mut pkt).unwrap();
    assert!(an > 12);
    assert_eq!(&pkt[..2], &[0x80, 97]);

    // End-to-end ENet control channel: connect + send IDR request + send mouse rel
    struct ClientUdp(UdpSocket);
    impl Socket for ClientUdp {
        type Address = SocketAddr;
        type Error = io::Error;
        fn init(&mut self, _: SocketOptions) -> io::Result<()> {
            self.0.set_nonblocking(true)
        }
        fn send(&mut self, addr: SocketAddr, data: &[u8]) -> io::Result<usize> {
            self.0.send_to(data, addr)
        }
        fn receive(&mut self, buf: &mut [u8; MTU_MAX]) -> io::Result<Option<(SocketAddr, PacketReceived)>> {
            match self.0.recv_from(buf) {
                Ok((n, a)) => Ok(Some((a, PacketReceived::Complete(n)))),
                Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(None),
                Err(e) => Err(e),
            }
        }
    }

    let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut enet_client = Host::new(ClientUdp(client_sock), HostSettings::default()).unwrap();
    let server_addr: SocketAddr = format!("127.0.0.1:{}", base_port + 10).parse().unwrap();
    let peer_id = enet_client.connect(server_addr, 1, connect_token).unwrap().id();

    let mut connected = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !connected {
        if let Ok(Some(ev)) = enet_client.service() {
            if matches!(ev.no_ref(), EventNoRef::Connect { .. }) {
                connected = true;
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(connected, "ENet control handshake failed");

    let make_control_record = |seq: u32, kind: u16, payload: &[u8]| -> Vec<u8> {
        let mut rec = vec![0u8; 28 + payload.len()];
        rec[24..26].copy_from_slice(&kind.to_le_bytes());
        rec[26..28].copy_from_slice(&(payload.len() as u16).to_le_bytes());
        rec[28..].copy_from_slice(payload);
        assert!(media_crypto::control_packet(&key, true, false, true, seq, &mut rec));
        rec
    };

    // Send IDR request (0x0302)
    let idr_rec = make_control_record(1, 0x0302, &[]);
    enet_client
        .peer_mut(peer_id)
        .send(0, &Packet::reliable(&idr_rec[..]))
        .unwrap();

    // Send relative mouse move (kind=7, dx=15, dy=-8)
    let mut rel = [0u8; 12];
    rel[..4].copy_from_slice(&8u32.to_be_bytes());
    rel[4..8].copy_from_slice(&7u32.to_le_bytes());
    rel[8..10].copy_from_slice(&15i16.to_be_bytes());
    rel[10..12].copy_from_slice(&(-8i16).to_be_bytes());
    let rel_rec = make_control_record(2, 0x0206, &rel);
    enet_client
        .peer_mut(peer_id)
        .send(0, &Packet::reliable(&rel_rec[..]))
        .unwrap();

    // Send PIULINK_EXT (0x55a0) live bitrate SET (op=1u32, 24500u32 kbps)
    let mut ext_set = [0u8; 8];
    ext_set[..4].copy_from_slice(&1u32.to_le_bytes());
    ext_set[4..8].copy_from_slice(&24_500u32.to_le_bytes());
    let ext_rec = make_control_record(3, 0x55a0, &ext_set);
    enet_client
        .peer_mut(peer_id)
        .send(0, &Packet::reliable(&ext_rec[..]))
        .unwrap();
    enet_client.flush();

    let mut got_idr = false;
    let mut got_rel = false;
    let mut got_bitrate = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline && !(got_idr && got_rel && got_bitrate) {
        let _ = enet_client.service();
        for ev in runtime.poll_events(16) {
            if ev == HostEvent::RequestIdr {
                got_idr = true;
            }
            if ev == (HostEvent::InputMouseRel { dx: 15, dy: -8 }) {
                got_rel = true;
            }
            if ev == (HostEvent::UpdateBitrate { bitrate_kbps: 24_500 }) {
                got_bitrate = true;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(got_idr, "did not receive RequestIdr event");
    assert!(got_rel, "did not receive InputMouseRel event");
    assert!(got_bitrate, "did not receive UpdateBitrate event");
    assert_eq!(runtime.status().input_events_received, 1);
}

#[test]
fn input_packet_parser_covers_all_event_types() {
    let mut scroll_acc = 0i32;

    // Keyboard down + up
    let mut key_pkt = [0u8; 14];
    keyboard::pl_write_key(&mut key_pkt, 0x41, 3, 0x01, 0, true);
    assert_eq!(
        parse_input_packet(&key_pkt, &mut scroll_acc),
        Some(HostEvent::InputKey {
            vk_code: 0x41,
            down: true,
            modifiers: 0x01,
        })
    );

    // Mouse abs
    let mut abs = [0u8; 18];
    abs[..4].copy_from_slice(&14u32.to_be_bytes());
    abs[4..8].copy_from_slice(&5u32.to_le_bytes());
    abs[8..10].copy_from_slice(&320i16.to_be_bytes());
    abs[10..12].copy_from_slice(&480i16.to_be_bytes());
    abs[14..16].copy_from_slice(&1080i16.to_be_bytes());
    abs[16..18].copy_from_slice(&1920i16.to_be_bytes());
    assert_eq!(
        parse_input_packet(&abs, &mut scroll_acc),
        Some(HostEvent::InputMouseAbs {
            x: 320,
            y: 480,
            ref_w: 1080,
            ref_h: 1920,
        })
    );

    // Mouse button down / up
    let mut btn = [0u8; 9];
    btn[..4].copy_from_slice(&5u32.to_be_bytes());
    btn[4..8].copy_from_slice(&8u32.to_le_bytes());
    btn[8] = 1;
    assert_eq!(
        parse_input_packet(&btn, &mut scroll_acc),
        Some(HostEvent::InputMouseButton {
            down: true,
            button: 1,
        })
    );

    // Mouse scroll (120 units = 1 click)
    let mut scr = [0u8; 14];
    scr[..4].copy_from_slice(&10u32.to_be_bytes());
    scr[4..8].copy_from_slice(&10u32.to_le_bytes());
    scr[8..10].copy_from_slice(&(-240i16).to_be_bytes());
    assert_eq!(
        parse_input_packet(&scr, &mut scroll_acc),
        Some(HostEvent::InputMouseScroll { clicks: -2 })
    );

    // UTF-8 text
    let text = "你好PiuLink";
    let mut txt = vec![0u8; 8 + text.len()];
    txt[..4].copy_from_slice(&((4 + text.len()) as u32).to_be_bytes());
    txt[4..8].copy_from_slice(&0x17u32.to_le_bytes());
    txt[8..].copy_from_slice(text.as_bytes());
    assert_eq!(
        parse_input_packet(&txt, &mut scroll_acc),
        Some(HostEvent::InputText {
            text: text.to_owned(),
        })
    );

    // Touch event (0x55000002, len 36)
    let mut touch = [0u8; 36];
    touch[..4].copy_from_slice(&32u32.to_be_bytes());
    touch[4..8].copy_from_slice(&0x55000002u32.to_le_bytes());
    touch[8] = 1; // Down
    touch[12..16].copy_from_slice(&7u32.to_le_bytes()); // pointer_id = 7
    touch[16..20].copy_from_slice(&0.25f32.to_bits().to_le_bytes());
    touch[20..24].copy_from_slice(&0.75f32.to_bits().to_le_bytes());
    assert_eq!(
        parse_input_packet(&touch, &mut scroll_acc),
        Some(HostEvent::InputTouch {
            pointer_id: 7,
            event_type: 1,
            x: 0.25,
            y: 0.75,
        })
    );
}

#[test]
fn companion_device_access_v1_password_enrolls_peer_and_serves_tls_clipboard() {
    let dir = tempfile::tempdir().unwrap();
    let base_port = alloc_base_port();
    let mut runtime = AndroidHostRuntime::start(HostConfig {
        data_dir: dir.path().to_path_buf(),
        device_name: "Companion Access Phone".to_owned(),
        base_port,
        screen_width: 1080,
        screen_height: 2400,
        refresh_hz: 60,
    })
    .unwrap();

    let status = runtime.status();
    assert_eq!(status.paired_count, 0);
    let companion_port = status.companion_port;
    let https_port = status.https_port;
    let password = status.access_password.clone();

    let client_id = generate_client_identity(None, None).unwrap();
    let client_cert_pem = client_id.cert_pem.clone();
    let client_key_pem = client_id.pkcs8_pem.to_vec();
    let host_cert_pem = HostIdentity::open_or_create(dir.path()).unwrap().cert_pem;
    let tls_cfg = build_client_tls_config(&client_cert_pem, &client_key_pem, &host_cert_pem);

    // 1a. Device Access v1 (marker 0x01) without signature must be rejected
    {
        let mut tcp = TcpStream::connect(("127.0.0.1", companion_port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tcp.write_all(&[0x01]).unwrap();

        let server_name = ServerName::try_from("piulink-device-access").unwrap();
        let conn = ClientConnection::new(Arc::clone(&tls_cfg), server_name).unwrap();
        let mut tls = StreamOwned::new(conn, tcp);

        let mut len_buf = [0u8; 4];
        tls.read_exact(&mut len_buf).unwrap();
        let challenge_len = u32::from_be_bytes(len_buf) as usize;
        let mut challenge_bytes = vec![0u8; challenge_len];
        tls.read_exact(&mut challenge_bytes).unwrap();

        let unsigned_proof = serde_json::to_vec(&serde_json::json!({
            "name": "Windows-Test-Client",
            "password": password,
            "requestApproval": false,
        }))
        .unwrap();
        tls.write_all(&(unsigned_proof.len() as u32).to_be_bytes())
            .unwrap();
        tls.write_all(&unsigned_proof).unwrap();
        tls.flush().unwrap();

        tls.read_exact(&mut len_buf).unwrap();
        let reply_len = u32::from_be_bytes(len_buf) as usize;
        let mut reply_bytes = vec![0u8; reply_len];
        tls.read_exact(&mut reply_bytes).unwrap();
        let reply: Value = serde_json::from_slice(&reply_bytes).unwrap();
        assert_eq!(reply["status"], "ProofRejected");
    }
    assert_eq!(runtime.status().paired_count, 0);

    // 1b. Device Access v1 (marker 0x01) with valid transcript signature and password enrollment
    {
        let mut tcp = TcpStream::connect(("127.0.0.1", companion_port)).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        tcp.write_all(&[0x01]).unwrap();

        let server_name = ServerName::try_from("piulink-device-access").unwrap();
        let conn = ClientConnection::new(Arc::clone(&tls_cfg), server_name).unwrap();
        let mut tls = StreamOwned::new(conn, tcp);

        let mut len_buf = [0u8; 4];
        tls.read_exact(&mut len_buf).unwrap();
        let challenge_len = u32::from_be_bytes(len_buf) as usize;
        let mut challenge_bytes = vec![0u8; challenge_len];
        tls.read_exact(&mut challenge_bytes).unwrap();
        let challenge: Value = serde_json::from_slice(&challenge_bytes).unwrap();
        let nonce = challenge["nonce"].as_str().unwrap();
        assert_eq!(nonce.len(), 64);

        let client_der = parse_single_cert_der(&client_cert_pem).unwrap();
        let client_fp = cert_sha256_hex(client_der.as_ref());
        let transcript = format!(
            "piulink-device-access-v1\n{}\n{nonce}\n{client_fp}",
            status.fingerprint
        );
        let client_priv =
            RsaPrivateKey::from_pkcs8_pem(std::str::from_utf8(&client_key_pem).unwrap()).unwrap();
        let signing_key = SigningKey::<Sha256>::new(client_priv);
        let signature = signing_key.sign(transcript.as_bytes());
        let sig_b64 = BASE64_STANDARD.encode(signature.to_bytes());

        let proof = serde_json::to_vec(&serde_json::json!({
            "name": "Windows-Test-Client",
            "password": password,
            "signature": sig_b64,
            "requestApproval": false,
        }))
        .unwrap();
        tls.write_all(&(proof.len() as u32).to_be_bytes()).unwrap();
        tls.write_all(&proof).unwrap();
        tls.flush().unwrap();

        tls.read_exact(&mut len_buf).unwrap();
        let reply_len = u32::from_be_bytes(len_buf) as usize;
        let mut reply_bytes = vec![0u8; reply_len];
        tls.read_exact(&mut reply_bytes).unwrap();
        let reply: Value = serde_json::from_slice(&reply_bytes).unwrap();
        assert_eq!(reply["status"], "Authorized");
        assert_eq!(reply["launchPermit"].as_str().unwrap().len(), 64);
    }

    assert_eq!(runtime.status().paired_count, 1);

    // 2. Enrolled peer can immediately access HTTPS mTLS /applist and Companion TLS /v1/displays/clipboard
    let (code_apps, body_apps) =
        https_request(https_port, Arc::clone(&tls_cfg), "GET", "/applist", None);
    assert_eq!(code_apps, 200);
    assert_eq!(xml_text(&body_apps, "AppTitle"), "Phone Screen");

    let (code_clip_post, _) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "POST",
        "/v1/displays/clipboard",
        Some(r#"{"text":"companion-clip"}"#),
    );
    assert_eq!(code_clip_post, 200);

    let (code_clip_get, body_clip_get) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "GET",
        "/v1/displays/clipboard",
        None,
    );
    assert_eq!(code_clip_get, 200);
    let clip_json: Value = serde_json::from_str(&body_clip_get).unwrap();
    assert_eq!(clip_json["text"], "companion-clip");

    // 3. Companion textFocus state tracking
    runtime.set_text_focus(true);
    let (code_tf, body_tf) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "POST",
        "/v1/displays/input-status",
        Some(r#"{"action":"textFocus"}"#),
    );
    assert_eq!(code_tf, 200);
    let tf_json: Value = serde_json::from_str(&body_tf).unwrap();
    assert_eq!(tf_json["active"], true);

    // 4. Companion File Transfer: roots -> upload -> list -> range download -> traversal rejection
    let (code_roots, body_roots) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "GET",
        "/v1/transfer/roots",
        None,
    );
    assert_eq!(code_roots, 200);
    let roots_json: Value = serde_json::from_str(&body_roots).unwrap();
    let inbox_path = roots_json["roots"][0]["path"].as_str().unwrap().to_owned();

    let (code_up, body_up) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "POST",
        "/v1/transfer/upload?name=hello.txt",
        Some("ABCDEF012345"),
    );
    assert_eq!(code_up, 200);
    let up_json: Value = serde_json::from_str(&body_up).unwrap();
    assert_eq!(up_json["ok"], true);
    assert_eq!(up_json["fileName"], "hello.txt");
    let saved_path = up_json["savedPath"].as_str().unwrap().to_owned();

    let list_req = serde_json::json!({ "path": inbox_path }).to_string();
    let (code_list, body_list) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "POST",
        "/v1/transfer/list",
        Some(&list_req),
    );
    assert_eq!(code_list, 200);
    let list_json: Value = serde_json::from_str(&body_list).unwrap();
    assert_eq!(list_json["entries"][0]["name"], "hello.txt");
    assert_eq!(list_json["entries"][0]["size"], 12);

    let dl_req = serde_json::json!({ "path": saved_path }).to_string();
    let (code_dl, body_dl) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "POST",
        "/v1/transfer/download",
        Some(&dl_req),
    );
    assert_eq!(code_dl, 200);
    assert_eq!(body_dl, "ABCDEF012345");

    // Outside sandbox path must be rejected with 403
    let outside = dir.path().join("android-host").join("identity.json");
    let outside_req = serde_json::json!({ "path": outside.to_string_lossy() }).to_string();
    let (code_deny, _) = https_request(
        companion_port,
        Arc::clone(&tls_cfg),
        "POST",
        "/v1/transfer/download",
        Some(&outside_req),
    );
    assert_eq!(code_deny, 403);

    // Unpaired peer must be rejected with 403 on Companion TLS routes
    let stranger_id = generate_client_identity(None, None).unwrap();
    let stranger_tls = build_client_tls_config(
        &stranger_id.cert_pem,
        &stranger_id.pkcs8_pem,
        &host_cert_pem,
    );
    let (code_unpaired, _) = https_request(
        companion_port,
        stranger_tls,
        "GET",
        "/v1/transfer/roots",
        None,
    );
    assert_eq!(code_unpaired, 403);

    // 5. Access password rotation updates status and persists to disk
    let new_pw = runtime.rotate_access_password().unwrap();
    assert_eq!(new_pw.len(), 6);
    assert_ne!(new_pw, password);
    assert_eq!(runtime.status().access_password, new_pw);

    runtime.stop();
    let reloaded = HostIdentity::open_or_create(dir.path()).unwrap();
    assert_eq!(reloaded.access_password(), new_pw);
}
