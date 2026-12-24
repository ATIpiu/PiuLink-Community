use crate::identity::cert_sha256_hex;
use crate::HostState;
use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use rand::RngCore;
use rustls::{ServerConfig, ServerConnection, SignatureScheme};
use serde::Deserialize;
use serde_json::json;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use subtle::ConstantTimeEq;
use x509_parser::parse_x509_certificate;

const MAX_COMPANION_WORKERS: usize = 32;

struct WorkerSlot(Arc<AtomicUsize>);

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn try_acquire_worker(counter: &Arc<AtomicUsize>, limit: usize) -> Option<WorkerSlot> {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= limit {
            return None;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return Some(WorkerSlot(Arc::clone(counter))),
            Err(next) => cur = next,
        }
    }
}

pub const CMD_DEVICE_ACCESS: u8 = 0x01;
pub const CMD_FINGERPRINT: u8 = 0x02;
pub const CMD_DISPLAY_MANIFEST: u8 = 0x03;
pub const CMD_TLS_CLIENT_HELLO: u8 = 0x16;

struct PrefixedStream {
    prefix: Option<u8>,
    inner: TcpStream,
}

impl Read for PrefixedStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(b) = self.prefix.take() {
            buf[0] = b;
            return Ok(1);
        }
        self.inner.read(buf)
    }
}

impl Write for PrefixedStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

pub fn spawn_companion_server(
    listener: TcpListener,
    state: Arc<HostState>,
) -> Result<JoinHandle<()>> {
    let candidate_tls = state.identity.build_candidate_tls_server_config()?;
    let active_workers = Arc::new(AtomicUsize::new(0));
    listener.set_nonblocking(true)?;
    let handle = thread::Builder::new()
        .name("piulink-android-companion".into())
        .spawn(move || {
            while !state.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        let Some(slot) = try_acquire_worker(&active_workers, MAX_COMPANION_WORKERS)
                        else {
                            drop(stream);
                            continue;
                        };
                        let st = Arc::clone(&state);
                        let tls = Arc::clone(&candidate_tls);
                        let _ = thread::Builder::new()
                            .name("piulink-android-companion-conn".into())
                            .spawn(move || {
                                let _slot = slot;
                                let _ = handle_companion_client(stream, &st, &tls);
                            });
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        if state.stop.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                }
            }
        })?;
    Ok(handle)
}

fn build_display_inventory(state: &HostState) -> serde_json::Value {
    let (width, height, refresh_hz) = *state.screen.read().unwrap();
    json!({
        "os": "android",
        "hostId": state.identity.unique_id,
        "deviceName": state.config.device_name,
        "exclusiveDisplay": false,
        "supportsSessionDisplays": false,
        "supportsSessionOutputKeys": false,
        "supportsVirtualDesktopResize": false,
        "supportsWindowGathering": false,
        "supportsDisplayScaling": false,
        "virtualResolutions": [],
        "virtualRefreshRates": [],
        "displays": [
            {
                "captureIndex": 0,
                "deviceId": "android:0",
                "id": "android:0",
                "name": state.config.device_name,
                "windowsName": "ANDROID_DISPLAY_0",
                "sessionOutputKey": null,
                "bounds": { "x": 0, "y": 0, "width": width, "height": height },
                "isPrimary": true,
                "primary": true,
                "isVirtual": false,
                "width": width,
                "height": height,
                "refreshRate": refresh_hz,
                "refreshHz": refresh_hz,
                "scalePercent": null,
                "scaleOptions": [],
                "modes": [],
                "isSelected": true
            }
        ]
    })
}

fn handle_companion_client(
    mut stream: TcpStream,
    state: &HostState,
    candidate_tls: &Arc<ServerConfig>,
) -> Result<()> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut cmd = [0u8; 1];
    stream.read_exact(&mut cmd)?;

    match cmd[0] {
        CMD_DEVICE_ACCESS => {
            handle_device_access_v1(stream, state, candidate_tls)?;
            return Ok(());
        }
        CMD_FINGERPRINT => {
            stream.write_all(state.identity.fingerprint.as_bytes())?;
            stream.flush()?;
        }
        CMD_DISPLAY_MANIFEST => {
            let body = serde_json::to_vec(&build_display_inventory(state))?;
            stream.write_all(&body)?;
            stream.flush()?;
        }
        CMD_TLS_CLIENT_HELLO => {
            handle_tls_companion(stream, cmd[0], state, candidate_tls)?;
            return Ok(());
        }
        _ => {}
    }

    let _ = stream.shutdown(Shutdown::Write);
    Ok(())
}

fn handle_tls_companion(
    stream: TcpStream,
    first_byte: u8,
    state: &HostState,
    candidate_tls: &Arc<ServerConfig>,
) -> Result<()> {
    let prefixed = PrefixedStream {
        prefix: Some(first_byte),
        inner: stream,
    };
    let server_conn = ServerConnection::new(Arc::clone(candidate_tls))?;
    let mut tls = rustls::StreamOwned::new(server_conn, prefixed);
    while tls.conn.is_handshaking() {
        if let Err(err) = tls.conn.complete_io(&mut tls.sock) {
            if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
    }

    let mut inner_first = [0u8; 1];
    if tls.read_exact(&mut inner_first).is_err() {
        return Ok(());
    }
    match inner_first[0] {
        CMD_FINGERPRINT => {
            tls.write_all(state.identity.fingerprint.as_bytes())?;
            tls.flush()?;
        }
        CMD_DISPLAY_MANIFEST => {
            let body = serde_json::to_vec(&build_display_inventory(state))?;
            tls.write_all(&body)?;
            tls.flush()?;
        }
        _ => {
            // Read full HTTP request headers (+ bounded body) over Companion TLS
            let mut buf = vec![inner_first[0]];
            let mut tmp = [0u8; 2048];
            let _ = tls.sock.inner.set_read_timeout(Some(Duration::from_secs(2)));
            let mut header_end = None;
            while buf.len() < 16384 {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos + 4);
                    break;
                }
                match tls.read(&mut tmp) {
                    Ok(0) => break,
                    Ok(n) => buf.extend_from_slice(&tmp[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => break,
                    Err(_) => break,
                }
            }
            if let Some(hend) = header_end {
                let headers_str = String::from_utf8_lossy(&buf[..hend]);
                let content_len: usize = headers_str
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0)
                    .min(16384);
                while buf.len() < hend + content_len {
                    match tls.read(&mut tmp) {
                        Ok(0) => break,
                        Ok(n) => buf.extend_from_slice(&tmp[..n]),
                        Err(_) => break,
                    }
                }
            }
            let first_line = String::from_utf8_lossy(&buf)
                .lines()
                .next()
                .unwrap_or("")
                .to_owned();
            let body = if first_line.contains("/lock") {
                serde_json::to_vec(&json!({ "locked": false, "supported": false }))?
            } else if first_line.contains("/displays/select")
                || first_line.contains("/displays/renew")
                || first_line.contains("/displays/release")
                || first_line.starts_with("POST ")
            {
                serde_json::to_vec(&json!({
                    "status": "ready",
                    "deviceId": "android:0",
                    "exclusive": false,
                    "ok": true
                }))?
            } else {
                serde_json::to_vec(&build_display_inventory(state))?
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            tls.write_all(resp.as_bytes())?;
            tls.write_all(&body)?;
            tls.flush()?;
        }
    }
    Ok(())
}

fn write_framed_json(tls: &mut impl Write, val: &serde_json::Value) -> Result<()> {
    let bytes = serde_json::to_vec(val)?;
    tls.write_all(&(bytes.len() as u32).to_be_bytes())?;
    tls.write_all(&bytes)?;
    tls.flush()?;
    Ok(())
}

/// PiuLink Device Access v1 (Marker `0x01`), wire-compatible with Windows/Android/macOS/Linux clients.
fn handle_device_access_v1(
    stream: TcpStream,
    state: &HostState,
    candidate_tls: &Arc<ServerConfig>,
) -> Result<()> {
    let server_conn =
        ServerConnection::new(Arc::clone(candidate_tls)).context("create Device Access TLS")?;
    let mut tls = rustls::StreamOwned::new(server_conn, stream);

    while tls.conn.is_handshaking() {
        if let Err(err) = tls.conn.complete_io(&mut tls.sock) {
            if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
    }

    let Some(client_der) = tls
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec())
    else {
        return Ok(());
    };
    let client_fp = cert_sha256_hex(&client_der);

    let mut nonce_bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = hex::encode_upper(nonce_bytes);
    write_framed_json(&mut tls, &json!({ "nonce": nonce }))?;

    let mut len_buf = [0u8; 4];
    tls.read_exact(&mut len_buf)?;
    let body_len = u32::from_be_bytes(len_buf) as usize;
    if body_len == 0 || body_len > 4096 {
        return Ok(());
    }
    let mut body = vec![0u8; body_len];
    tls.read_exact(&mut body)?;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct DeviceAccessProof {
        key: String,
        signature: String,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        request_approval: bool,
    }

    let proof: DeviceAccessProof = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(_) => {
            let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
            return Ok(());
        }
    };

    let pub_spki = match BASE64_STANDARD.decode(proof.key.trim()) {
        Ok(b) if !b.is_empty() => b,
        _ => {
            let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
            return Ok(());
        }
    };
    let sig_bytes = match BASE64_STANDARD.decode(proof.signature.trim()) {
        Ok(b) if !b.is_empty() => b,
        _ => {
            let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
            return Ok(());
        }
    };
    let Ok((_, client_x509)) = parse_x509_certificate(&client_der) else {
        let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
        return Ok(());
    };
    let cert_spki = client_x509.tbs_certificate.subject_pki.raw;
    let cert_key_bytes = client_x509
        .tbs_certificate
        .subject_pki
        .subject_public_key
        .data
        .as_ref();
    let spki_matches =
        pub_spki.len() == cert_spki.len() && bool::from(pub_spki.ct_eq(cert_spki));
    if !spki_matches {
        let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
        return Ok(());
    }
    let transcript = format!(
        "piulink-device-access-v1\n{}\n{nonce}\n{client_fp}",
        state.identity.fingerprint
    );
    #[allow(deprecated)]
    let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;
    let verified = cert_key_bytes.len() == 65
        && cert_key_bytes[0] == 0x04
        && algorithms
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == SignatureScheme::ECDSA_NISTP256_SHA256)
            .is_some_and(|(_, algs)| {
                algs.iter().any(|alg| {
                    alg.verify_signature(cert_key_bytes, transcript.as_bytes(), &sig_bytes)
                        .is_ok()
                })
            });
    if !verified {
        let _ = write_framed_json(&mut tls, &json!({ "status": "ProofRejected" }));
        return Ok(());
    }

    let dev_name = proof
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("PiuLink-Client")
        .to_owned();

    let already_paired = state.identity.is_cert_paired(&client_der);
    let peer_key = tls
        .sock
        .peer_addr()
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| client_fp.clone());
    let decision = if already_paired {
        "Authorized"
    } else if let Some(pw) = proof.password.as_deref().filter(|s| !s.is_empty()) {
        if state.identity.verify_access_password(&peer_key, pw) {
            state.approval_gate.cancel();
            "Authorized"
        } else {
            "PasswordRejected"
        }
    } else if proof.request_approval {
        match state
            .approval_gate
            .request_approval(&dev_name, &client_fp, state)
        {
            Some(true) => "Authorized",
            _ => "Declined",
        }
    } else {
        "PasswordRequired"
    };

    let _ = tls.sock.set_write_timeout(Some(Duration::from_secs(5)));
    if decision == "Authorized" {
        if !already_paired {
            let _ = state.identity.add_peer_der(&dev_name, &client_der);
        }
        let mut permit_bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut permit_bytes);
        let permit = hex::encode_upper(permit_bytes);
        write_framed_json(
            &mut tls,
            &json!({
                "status": "Authorized",
                "launchPermit": permit,
            }),
        )?;
    } else {
        write_framed_json(&mut tls, &json!({ "status": decision }))?;
    }
    Ok(())
}
