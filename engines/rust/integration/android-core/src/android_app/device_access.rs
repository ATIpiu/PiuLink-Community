//! Pure-Rust PiuLink Device Access challenge-response client (replaces Java `DeviceAccessClient`
//! and `DeviceAccessFlow.discoverKey`).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use base64::Engine;
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;

use crate::android_app::identity::{sha256_bytes, AndroidIdentity, ServerCertPin};

const MAX_MESSAGE: usize = 4096;
const LEGACY_APPROVAL_CLOSE_THRESHOLD_MS: u128 = 24_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAccessReply {
    pub status: String,
    pub launch_permit: Option<String>,
    pub method: String,
    pub host_cert_der_b64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAccessOpenResult {
    pub session_id: String,
    pub unavailable: bool,
    pub nonce: Option<String>,
    pub client_cert_sha256: String,
    pub host_cert_der_b64: Option<String>,
    pub local_lan_route: bool,
}

struct ActiveAccessSession {
    tls: rustls::StreamOwned<rustls::ClientConnection, TcpStream>,
    peer_cert_der: Vec<u8>,
}

#[derive(Default)]
struct AccessSessions {
    pending: HashMap<String, ActiveAccessSession>,
    approving: HashMap<String, TcpStream>,
}

// Keep a handle for cancellation while the worker owns TLS and blocks on host approval.
struct ApprovalGuard<'a>(&'a str);

impl Drop for ApprovalGuard<'_> {
    fn drop(&mut self) {
        sessions()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .approving
            .remove(self.0);
    }
}

fn sessions() -> &'static Mutex<AccessSessions> {
    static MAP: OnceLock<Mutex<AccessSessions>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(AccessSessions::default()))
}

fn next_session_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("da-{n}")
}

fn is_hex_64(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32]> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 {
        bail!("invalid 64-char hex host key");
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16)
            .context("invalid hex byte in host key")?;
    }
    Ok(out)
}

fn encode_hex_upper(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

fn is_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [b0, b1, _, _] = ip.octets();
    b0 == 10 || (b0 == 172 && (16..=31).contains(&b1)) || (b0 == 192 && b1 == 168)
}

fn same_private_lan_heuristic(local: IpAddr, peer: IpAddr) -> bool {
    match (local, peer) {
        (IpAddr::V4(l), IpAddr::V4(p)) => {
            if !is_private_ipv4(l) || !is_private_ipv4(p) {
                return false;
            }
            let lo = l.octets();
            let po = p.octets();
            lo[0] == po[0] && lo[1] == po[1] && lo[2] == po[2]
        }
        _ => false,
    }
}

fn read_framed_json<R: Read>(reader: &mut R) -> Result<serde_json::Value> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_MESSAGE {
        bail!("invalid device access message length: {len}");
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let val: serde_json::Value = serde_json::from_slice(&buf)?;
    Ok(val)
}

fn write_framed_json<W: Write>(writer: &mut W, val: &serde_json::Value) -> Result<()> {
    let bytes = serde_json::to_vec(val)?;
    if bytes.len() > MAX_MESSAGE {
        bail!("device access message too large");
    }
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

fn connect_first_reachable(addrs: &[SocketAddr], timeout: Duration) -> Result<TcpStream> {
    let mut last_err = None;
    for addr in addrs {
        match TcpStream::connect_timeout(addr, timeout) {
            Ok(s) => return Ok(s),
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("no reachable address")))
}

/// Discover the 64-char uppercase hex host public key fingerprint on companion port (byte `2`).
pub fn discover_key(host: &str, port: u16) -> Result<String> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        bail!("unable to resolve {host}:{port}");
    }
    let mut tcp = connect_first_reachable(&addrs, Duration::from_millis(1800))?;
    tcp.set_read_timeout(Some(Duration::from_millis(1800)))?;
    tcp.set_write_timeout(Some(Duration::from_millis(1800)))?;
    tcp.write_all(&[2u8])?;
    tcp.flush()?;
    let mut buf = [0u8; 64];
    tcp.read_exact(&mut buf)?;
    let key = String::from_utf8(buf.to_vec()).context("non-UTF8 identity response")?;
    if !is_hex_64(&key) {
        bail!("Invalid identity response");
    }
    Ok(key)
}

/// Step 1 of DeviceAccess: connect TCP + mTLS, verify pinned host key, read server challenge nonce.
pub fn open_session(
    host: &str,
    port: u16,
    host_key_hex: &str,
    identity: &AndroidIdentity,
) -> Result<DeviceAccessOpenResult> {
    let expected_pin = decode_hex_32(host_key_hex)?;
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        bail!("unable to resolve {host}:{port}");
    }
    let mut tcp = connect_first_reachable(&addrs, Duration::from_secs(4))?;
    tcp.set_read_timeout(Some(Duration::from_secs(8)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(8)))?;
    tcp.set_nodelay(true)?;

    let local_lan_route = match (tcp.local_addr(), tcp.peer_addr()) {
        (Ok(l), Ok(p)) => same_private_lan_heuristic(l.ip(), p.ip()),
        _ => false,
    };

    // Pin the expected host key (cert DER or SPKI SHA-256) in the TLS verifier
    // BEFORE completing the mTLS handshake or reading any application payload.
    let tls_cfg = identity.build_tls_config_with_pin(ServerCertPin::CertOrSpkiSha256(expected_pin))?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("piulink.local".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;

    // Protocol selector byte 1 = DeviceAccess mTLS
    tcp.write_all(&[1u8])?;
    tcp.flush()?;

    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let challenge = read_framed_json(&mut tls)?;
    let peer_cert_der = tls
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec())
        .ok_or_else(|| anyhow::anyhow!("missing peer certificate"))?;

    let cert_sha = sha256_bytes(&peer_cert_der);
    let spki_matches = x509_parser::parse_x509_certificate(&peer_cert_der)
        .ok()
        .map(|(_, cert)| bool::from(sha256_bytes(cert.public_key().raw).ct_eq(&expected_pin)))
        .unwrap_or(false);
    if !bool::from(cert_sha.ct_eq(&expected_pin)) && !spki_matches {
        bail!("host public key pin mismatch");
    }

    let client_cert_sha256 = encode_hex_upper(&sha256_bytes(&identity.cert_der));
    let host_cert_der_b64 = Some(base64::engine::general_purpose::STANDARD.encode(&peer_cert_der));

    let nonce = match challenge.get("nonce").and_then(|v| v.as_str()) {
        Some(n) if is_hex_64(n) => n.to_string(),
        None => {
            return Ok(DeviceAccessOpenResult {
                session_id: String::new(),
                unavailable: true,
                nonce: None,
                client_cert_sha256,
                host_cert_der_b64,
                local_lan_route,
            });
        }
        Some(_) => bail!("Invalid device access challenge"),
    };

    let session_id = next_session_id();
    sessions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pending
        .insert(
            session_id.clone(),
            ActiveAccessSession { tls, peer_cert_der },
        );

    Ok(DeviceAccessOpenResult {
        session_id,
        unavailable: false,
        nonce: Some(nonce),
        client_cert_sha256,
        host_cert_der_b64,
        local_lan_route,
    })
}

/// Step 2 of DeviceAccess: write signed proof JSON and read host authorization reply.
#[allow(clippy::too_many_arguments)]
pub fn finish_session(
    session_id: &str,
    device_pub_key_b64: &str,
    signature_b64: &str,
    device_name: &str,
    password: Option<&str>,
    invitation_b64: Option<&str>,
    ask_owner: bool,
    direct_address: bool,
) -> Result<DeviceAccessReply> {
    let mut session = {
        let mut registry = sessions().lock().unwrap_or_else(|e| e.into_inner());
        let pending = registry
            .pending
            .remove(session_id)
            .ok_or_else(|| anyhow::anyhow!("device access session not found or cancelled"))?;
        registry
            .approving
            .insert(session_id.to_owned(), pending.tls.sock.try_clone()?);
        pending
    };
    let _guard = ApprovalGuard(session_id);

    let mut proof = serde_json::json!({
        "key": device_pub_key_b64,
        "signature": signature_b64,
        "name": device_name,
    });
    if let Some(pwd) = password {
        proof["password"] = serde_json::Value::String(pwd.to_string());
    }
    if let Some(inv) = invitation_b64.filter(|s| !s.is_empty()) {
        proof["invitation"] = serde_json::Value::String(inv.to_string());
    }
    if ask_owner {
        proof["requestApproval"] = serde_json::Value::Bool(true);
    }
    if direct_address {
        proof["directAddress"] = serde_json::Value::Bool(true);
    }
    write_framed_json(&mut session.tls, &proof)?;

    if ask_owner {
        let _ = session.tls.sock.set_read_timeout(None);
    }
    let wait_started = Instant::now();
    let reply = match read_framed_json(&mut session.tls) {
        Ok(val) => val,
        Err(err) => {
            if !ask_owner {
                return Err(err);
            }
            let expired = wait_started.elapsed().as_millis() >= LEGACY_APPROVAL_CLOSE_THRESHOLD_MS;
            return Ok(DeviceAccessReply {
                status: if expired {
                    "ApprovalTimedOut".into()
                } else {
                    "ApprovalInterrupted".into()
                },
                launch_permit: None,
                method: String::new(),
                host_cert_der_b64: None,
            });
        }
    };

    let status = reply
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("Unavailable")
        .to_string();
    let launch_permit = reply
        .get("launchPermit")
        .and_then(|v| v.as_str())
        .map(String::from);
    if status == "Authorized" {
        if !launch_permit.as_deref().map(is_hex_64).unwrap_or(false) {
            bail!("Invalid device access reply");
        }
    } else if launch_permit.is_some() {
        bail!("Invalid device access reply");
    }
    let method = reply
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let host_cert_der_b64 = Some(
        base64::engine::general_purpose::STANDARD.encode(&session.peer_cert_der),
    );

    Ok(DeviceAccessReply {
        status,
        launch_permit,
        method,
        host_cert_der_b64,
    })
}

pub fn cancel_session(session_id: &str) {
    let socket = {
        let mut registry = sessions().lock().unwrap_or_else(|e| e.into_inner());
        registry
            .pending
            .remove(session_id)
            .map(|pending| pending.tls.sock)
            .or_else(|| registry.approving.remove(session_id))
    };
    if let Some(socket) = socket {
        let _ = socket.shutdown(std::net::Shutdown::Both);
    }
}

/// Single-shot helper (kept for backwards compatibility with callers that pre-sign).
#[allow(clippy::too_many_arguments)]
pub fn authorize(
    host: &str,
    port: u16,
    host_key_hex: &str,
    identity: &AndroidIdentity,
    device_pub_key_b64: &str,
    signature_b64: &str,
    device_name: &str,
    password: &str,
    invitation_b64: Option<&str>,
    ask_owner: bool,
    direct_address: bool,
) -> Result<DeviceAccessReply> {
    let opened = open_session(host, port, host_key_hex, identity)?;
    if opened.unavailable {
        return Ok(DeviceAccessReply {
            status: "Unavailable".into(),
            launch_permit: None,
            method: String::new(),
            host_cert_der_b64: None,
        });
    }
    finish_session(
        &opened.session_id,
        device_pub_key_b64,
        signature_b64,
        device_name,
        if password.is_empty() { None } else { Some(password) },
        invitation_b64,
        ask_owner,
        direct_address,
    )
}

#[test]
fn cancel_unblocks_pending_approval_read() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _server = listener.accept().unwrap();
    let id = next_session_id();
    let guard = ApprovalGuard(&id);
    sessions()
        .lock()
        .unwrap()
        .approving
        .insert(id.clone(), client.try_clone().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let _ = tx.send(read_framed_json(&mut client).is_err());
    });
    cancel_session(&id);
    assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap());
    reader.join().unwrap();
    drop(guard);
    assert!(!sessions().lock().unwrap().approving.contains_key(&id));
}
