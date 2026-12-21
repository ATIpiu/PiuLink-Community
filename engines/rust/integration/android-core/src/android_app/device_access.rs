//! Pure-Rust PiuLink Device Access challenge-response client (replaces Java `DeviceAccessClient`).

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};

use crate::android_app::identity::AndroidIdentity;

const MAX_MESSAGE: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceAccessReply {
    pub status: String,
    pub launch_permit: Option<String>,
    pub method: String,
    pub host_cert_der_b64: Option<String>,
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
    let expected_pin = decode_hex_32(host_key_hex)?;
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    if addrs.is_empty() {
        bail!("unable to resolve {host}:{port}");
    }
    let mut tcp = TcpStream::connect_timeout(&addrs[0], Duration::from_secs(6))?;
    tcp.set_read_timeout(Some(Duration::from_secs(8)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(8)))?;
    tcp.set_nodelay(true)?;

    // Protocol selector byte 1 = DeviceAccess mTLS
    tcp.write_all(&[1u8])?;
    tcp.flush()?;

    let tls_cfg = identity.build_tls_config(None)?;
    let server_name = ServerName::try_from(host.to_string())
        .or_else(|_| ServerName::try_from("piulink.local".to_string()))
        .map_err(|e| anyhow::anyhow!("invalid server name: {e}"))?;
    let conn = rustls::ClientConnection::new(tls_cfg, server_name)?;
    let mut tls = rustls::StreamOwned::new(conn, tcp);

    let challenge = read_framed_json(&mut tls)?;
    let peer_cert_der = tls
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec())
        .ok_or_else(|| anyhow::anyhow!("missing peer certificate"))?;

    // Verify SHA-256 of peer cert or SPKI matches host_key_hex
    let cert_sha = crate::android_app::identity::sha256_bytes(&peer_cert_der);
    let spki_matches = x509_parser::parse_x509_certificate(&peer_cert_der)
        .ok()
        .map(|(_, cert)| {
            crate::android_app::identity::sha256_bytes(cert.public_key().raw) == expected_pin
        })
        .unwrap_or(false);
    if cert_sha != expected_pin && !spki_matches {
        bail!("host public key pin mismatch");
    }

    if challenge.get("nonce").and_then(|v| v.as_str()).is_none() {
        return Ok(DeviceAccessReply {
            status: "Unavailable".into(),
            launch_permit: None,
            method: String::new(),
            host_cert_der_b64: None,
        });
    }

    let mut proof = serde_json::json!({
        "key": device_pub_key_b64,
        "signature": signature_b64,
        "name": device_name,
        "password": password,
    });
    if let Some(inv) = invitation_b64.filter(|s| !s.is_empty()) {
        proof["invitation"] = serde_json::Value::String(inv.to_string());
    }
    if ask_owner {
        proof["requestApproval"] = serde_json::Value::Bool(true);
    }
    if direct_address {
        proof["directAddress"] = serde_json::Value::Bool(true);
    }
    write_framed_json(&mut tls, &proof)?;

    if ask_owner {
        let _ = tls.sock.set_read_timeout(Some(Duration::from_secs(75)));
    }
    let reply = read_framed_json(&mut tls)?;
    let status = reply
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("Unavailable")
        .to_string();
    let launch_permit = reply
        .get("launchPermit")
        .and_then(|v| v.as_str())
        .map(String::from);
    let method = reply
        .get("method")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let host_cert_der_b64 = Some(
        base64::engine::general_purpose::STANDARD.encode(&peer_cert_der),
    );

    Ok(DeviceAccessReply {
        status,
        launch_permit,
        method,
        host_cert_der_b64,
    })
}
