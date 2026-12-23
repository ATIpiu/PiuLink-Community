use super::{
    connect_tcp, decode_hex, hex_upper, pinned_tls_config, valid_pin, AccessGrant,
    DeadlineStream, DEFAULT_COMPANION_PORT,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rustls::{pki_types::ServerName, ClientConnection, StreamOwned};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{ErrorKind, Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub(super) const LEGACY_APPROVAL_CLOSE_THRESHOLD: Duration = Duration::from_secs(24);


pub fn read_access_pin(host: &str) -> Result<String, String> {
    read_access_pin_at(host, DEFAULT_COMPANION_PORT)
}

pub fn read_access_pin_at(host: &str, companion_port: u16) -> Result<String, String> {
    let port = if companion_port == 0 {
        DEFAULT_COMPANION_PORT
    } else {
        companion_port
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let sock = connect_tcp(host, port, deadline.saturating_duration_since(Instant::now()))?;
    let mut stream = DeadlineStream::new(sock, deadline);
    stream.write_all(&[2]).map_err(|e| e.to_string())?;
    read_access_pin_from(&mut stream)
}

fn read_access_pin_from<R: Read>(reader: &mut R) -> Result<String, String> {
    let mut buf = Vec::with_capacity(68);
    reader
        .take(68)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read Host key: {e}"))?;
    let raw = std::str::from_utf8(&buf)
        .map_err(|_| "invalid Host key: non-UTF-8 response".to_string())?;
    let trimmed = raw.trim();
    if trimmed.len() != 64
        || !trimmed.bytes().all(|b| b.is_ascii_hexdigit())
        || !valid_pin(trimmed)
    {
        return Err(format!(
            "invalid Host key: expected 64 ASCII hex digits, got {} bytes",
            trimmed.len()
        ));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn read_access_msg<T: DeserializeOwned, R: Read>(r: &mut R) -> Result<T, std::io::Error> {
    let mut len_bytes = [0u8; 4];
    r.read_exact(&mut len_bytes)?;
    let len = u32::from_be_bytes(len_bytes) as usize;
    if len == 0 || len > 4096 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid access message length",
        ));
    }
    let mut data = Zeroizing::new(vec![0u8; len]);
    r.read_exact(&mut data)?;
    serde_json::from_slice(&data)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(super) struct AccessReply {
    #[serde(alias = "status", default)]
    pub(super) status: String,
    #[serde(alias = "method")]
    pub(super) method: Option<String>,
    #[serde(alias = "launchPermit")]
    pub(super) launch_permit: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub fn authorize_device(
    host: &str,
    pin: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
    pub_key: &[u8],
    sign_fn: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    name: &str,
    password: &str,
    secret: &str,
    once: bool,
) -> Result<AccessGrant, String> {
    authorize_device_at(
        host,
        DEFAULT_COMPANION_PORT,
        pin,
        cert_pem,
        key_pem,
        pub_key,
        sign_fn,
        name,
        password,
        secret,
        once,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn authorize_device_at(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
    pub_key: &[u8],
    sign_fn: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    name: &str,
    password: &str,
    secret: &str,
    once: bool,
) -> Result<AccessGrant, String> {
    authorize_device_at_cancellable(
        host,
        companion_port,
        pin,
        cert_pem,
        key_pem,
        pub_key,
        sign_fn,
        name,
        password,
        secret,
        once,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn authorize_device_at_cancellable(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
    pub_key: &[u8],
    sign_fn: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    name: &str,
    password: &str,
    secret: &str,
    once: bool,
    cancel: Option<Arc<AtomicBool>>,
) -> Result<AccessGrant, String> {
    let is_cancelled = || {
        cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
    };
    if is_cancelled() {
        return Ok(AccessGrant {
            status: "ApprovalCancelled".into(),
            method: String::new(),
            certificate: Vec::new(),
            permit: String::new(),
        });
    }
    let (tls_cfg, client_cert_der) = pinned_tls_config(pin, cert_pem, key_pem)?;
    let invite_bytes = if !secret.is_empty() {
        if !valid_pin(secret) {
            return Err("invalid device invitation".into());
        }
        Zeroizing::new(decode_hex(secret).ok_or_else(|| "invalid device invitation".to_string())?)
    } else {
        Zeroizing::new(Vec::new())
    };
    // Stable error carried by the mobile C ABI before any authorization exchange.
    let sock = connect_tcp(host, companion_port, Duration::from_secs(5))
        .map_err(|_| "device_access_unreachable".to_owned())?;
    let handshake_timeout = Duration::from_secs(8);
    let mut stream = DeadlineStream::with_cancel(
        sock,
        Some(Instant::now() + handshake_timeout),
        cancel.clone(),
    );
    stream.write_all(&[1]).map_err(|e| e.to_string())?;

    let server_name = ServerName::try_from("piulink").unwrap();
    let conn = ClientConnection::new(tls_cfg, server_name).map_err(|e| e.to_string())?;
    let mut tls = StreamOwned::new(conn, stream);

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Challenge {
        #[serde(alias = "nonce", default)]
        nonce: Option<String>,
    }
    let challenge: Challenge = match read_access_msg(&mut tls) {
        Ok(c) => c,
        Err(_) if is_cancelled() => {
            return Ok(AccessGrant {
                status: "ApprovalCancelled".into(),
                method: String::new(),
                certificate: Vec::new(),
                permit: String::new(),
            });
        }
        Err(e) => return Err(e.to_string()),
    };
    let Some(nonce) = challenge.nonce else {
        return Ok(AccessGrant {
            status: "Unavailable".into(),
            method: String::new(),
            certificate: Vec::new(),
            permit: String::new(),
        });
    };
    if !valid_pin(&nonce) {
        return Err("Host has no active device challenge".into());
    }
    let transcript = format!(
        "piulink-device-access-v1\n{pin}\n{nonce}\n{}",
        hex_upper(&Sha256::digest(&client_cert_der))
    );
    let sig = sign_fn(transcript.as_bytes())?;
    let key_b64 = STANDARD.encode(pub_key);
    let sig_b64 = STANDARD.encode(&sig);
    let invite_b64 = if invite_bytes.is_empty() {
        None
    } else {
        Some(Zeroizing::new(STANDARD.encode(&*invite_bytes)))
    };
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct AccessProof<'a> {
        key: &'a str,
        signature: &'a str,
        name: &'a str,
        invitation: Option<&'a str>,
        request_approval: bool,
        direct_address: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        password: Option<&'a str>,
    }
    let proof = AccessProof {
        key: &key_b64,
        signature: &sig_b64,
        name,
        invitation: invite_b64.as_deref().map(String::as_str),
        request_approval: once,
        direct_address: invite_bytes.is_empty(),
        password: (!password.is_empty()).then_some(password),
    };
    let payload = Zeroizing::new(serde_json::to_vec(&proof).map_err(|e| e.to_string())?);
    if payload.len() > 4096 {
        return Err("device proof is too large".into());
    }
    tls.write_all(&(payload.len() as u32).to_be_bytes())
        .map_err(|e| e.to_string())?;
    tls.write_all(&payload).map_err(|e| e.to_string())?;
    tls.flush().map_err(|e| e.to_string())?;

    if once {
        // Wait indefinitely until the Host replies, the socket closes, or the caller cancels.
        tls.sock.deadline = None;
    }
    let wait_start = Instant::now();
    match read_access_msg::<AccessReply, _>(&mut tls) {
        Ok(reply) => {
            let permit = reply.launch_permit.unwrap_or_default();
            let mut grant = AccessGrant {
                status: reply.status,
                method: reply.method.unwrap_or_default(),
                certificate: Vec::new(),
                permit: String::new(),
            };
            if grant.status == "Authorized" {
                if !valid_pin(&permit) {
                    return Err("invalid Host permit".into());
                }
                let peer_certs = tls
                    .conn
                    .peer_certificates()
                    .ok_or_else(|| "missing Host certificate".to_string())?;
                grant.permit = permit;
                grant.certificate = peer_certs[0].as_ref().to_vec();
            } else if !permit.is_empty() {
                return Err("unexpected Host permit".into());
            }
            Ok(grant)
        }
        Err(err) => {
            if is_cancelled() || err.kind() == ErrorKind::ConnectionAborted {
                return Ok(AccessGrant {
                    status: "ApprovalCancelled".into(),
                    method: String::new(),
                    certificate: Vec::new(),
                    permit: String::new(),
                });
            }
            if once {
                if let Some(status) = owner_approval_wait_failure(err.kind(), wait_start.elapsed())
                {
                    return Ok(AccessGrant {
                        status: status.into(),
                        method: String::new(),
                        certificate: Vec::new(),
                        permit: String::new(),
                    });
                }
            }
            Err(err.to_string())
        }
    }
}

pub(super) fn owner_approval_wait_failure(kind: ErrorKind, elapsed: Duration) -> Option<&'static str> {
    match kind {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => Some("ApprovalTimedOut"),
        // Older hosts may close TLS without writing an explicit result.
        ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset => {
            Some(if elapsed >= LEGACY_APPROVAL_CLOSE_THRESHOLD {
                "ApprovalTimedOut"
            } else {
                "ApprovalInterrupted"
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::read_access_pin_from;
    use std::io::Cursor;

    #[test]
    fn read_access_pin_validates_exact_64_ascii_hex_digits() {
        let valid = "0123456789ABCDEF".repeat(4);
        assert_eq!(
            read_access_pin_from(&mut Cursor::new(valid.as_bytes())).unwrap(),
            valid
        );
        let with_crlf = format!("{valid}\r\n");
        assert_eq!(
            read_access_pin_from(&mut Cursor::new(with_crlf.as_bytes())).unwrap(),
            valid
        );

        // Reject partial read
        assert!(read_access_pin_from(&mut Cursor::new(&valid.as_bytes()[..63])).is_err());
        // Reject trailing junk
        let with_junk = format!("{valid}Z");
        assert!(read_access_pin_from(&mut Cursor::new(with_junk.as_bytes())).is_err());
        // Reject trailing junk after newline
        let with_nl_junk = format!("{valid}\n!");
        assert!(read_access_pin_from(&mut Cursor::new(with_nl_junk.as_bytes())).is_err());
        // Reject non-hex
        let non_hex = "G".repeat(64);
        assert!(read_access_pin_from(&mut Cursor::new(non_hex.as_bytes())).is_err());
        // Reject lowercase hex (valid_pin requires uppercase A-F)
        let lower = "a".repeat(64);
        assert!(read_access_pin_from(&mut Cursor::new(lower.as_bytes())).is_err());
        // Reject non-UTF-8
        assert!(read_access_pin_from(&mut Cursor::new(vec![0xFFu8; 64])).is_err());
    }
}
