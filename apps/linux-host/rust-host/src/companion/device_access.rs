use super::approvals::{ApprovalDecision, PendingApprovalQueue};
use super::CompanionServerConfig;
use crate::host_state::{compute_cert_sha256_fingerprint, HostStateData, PairedDevice};
use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use rand::RngCore;
use rustls::{ServerConfig, ServerConnection, SignatureScheme};
use serde::Deserialize;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Probes whether the client TCP socket has disconnected (EOF or reset) while waiting
/// for interactive host-owner approval, without consuming any buffered data.
fn is_peer_disconnected(sock: &TcpStream) -> bool {
    let _ = sock.set_read_timeout(Some(Duration::from_millis(10)));
    let mut probe = [0u8; 1];
    match sock.peek(&mut probe) {
        Ok(0) => true,
        Ok(_) => false,
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
            ) =>
        {
            false
        }
        Err(_) => true,
    }
}

/// Implements PiuLink Device Access v1 (Marker `0x01`) wire-compatible with
/// Windows Client (`apps/windows-client/rust-client/src/stream/access.rs`) and Android.
pub(super) fn handle_device_access_v1(
    stream: TcpStream,
    peer: SocketAddr,
    state: &Arc<RwLock<CompanionServerConfig>>,
    approvals: &PendingApprovalQueue,
    stop: &Arc<AtomicBool>,
    tls_config: Option<&Arc<ServerConfig>>,
    deadline: Instant,
) -> Result<()> {
    let Some(cfg) = tls_config else {
        return Ok(());
    };
    let _ = stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())));
    let _ = stream.set_write_timeout(Some(deadline.saturating_duration_since(Instant::now())));

    let server_conn = ServerConnection::new(cfg.clone())
        .context("create TLS connection for Marker 0x01 device access")?;
    let mut tls = rustls::StreamOwned::new(server_conn, stream);

    // Complete TLS handshake so peer client certificate is available
    while tls.conn.is_handshaking() {
        if let Err(err) = tls.conn.complete_io(&mut tls.sock) {
            if err.kind() == ErrorKind::WouldBlock || err.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(err.into());
        }
    }

    let client_cert_der = tls
        .conn
        .peer_certificates()
        .and_then(|c| c.first())
        .map(|c| c.as_ref().to_vec());
    let Some(client_der) = client_cert_der else {
        return Ok(());
    };
    let client_fp = compute_cert_sha256_fingerprint(&client_der);

    // Generate 32-byte random nonce (64 uppercase hex)
    let mut nonce_bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let mut nonce = String::with_capacity(64);
    for b in nonce_bytes {
        use std::fmt::Write as _;
        let _ = write!(nonce, "{b:02X}");
    }

    // Send Challenge frame (4-byte BE length + JSON)
    let challenge_bytes = serde_json::to_vec(&serde_json::json!({ "nonce": nonce }))?;
    tls.write_all(&(challenge_bytes.len() as u32).to_be_bytes())?;
    tls.write_all(&challenge_bytes)?;
    tls.flush()?;

    // Read Proof frame (4-byte BE length + JSON, bounded at 4096 bytes)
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
        invitation: Option<String>,
        #[serde(default)]
        request_approval: bool,
        #[serde(default)]
        #[allow(dead_code)]
        direct_address: bool,
    }

    let proof: DeviceAccessProof = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(_) => {
            let reply = serde_json::to_vec(&serde_json::json!({ "status": "ProofRejected" }))?;
            let _ = tls.write_all(&(reply.len() as u32).to_be_bytes());
            let _ = tls.write_all(&reply);
            let _ = tls.flush();
            return Ok(());
        }
    };

    let snapshot = match state.read() {
        Ok(g) => g.clone(),
        Err(_) => return Ok(()),
    };

    // Verify ECDSA P-256 signature over `piulink-device-access-v1\n{host_fp}\n{nonce}\n{client_fp}`
    let pub_spki = match BASE64_STANDARD.decode(proof.key.trim()) {
        Ok(b) if b.len() >= 65 => b,
        _ => {
            let reply = serde_json::to_vec(&serde_json::json!({ "status": "ProofRejected" }))?;
            let _ = tls.write_all(&(reply.len() as u32).to_be_bytes());
            let _ = tls.write_all(&reply);
            let _ = tls.flush();
            return Ok(());
        }
    };
    let sig_bytes = match BASE64_STANDARD.decode(proof.signature.trim()) {
        Ok(b) if !b.is_empty() => b,
        _ => {
            let reply = serde_json::to_vec(&serde_json::json!({ "status": "ProofRejected" }))?;
            let _ = tls.write_all(&(reply.len() as u32).to_be_bytes());
            let _ = tls.write_all(&reply);
            let _ = tls.flush();
            return Ok(());
        }
    };
    let point = &pub_spki[pub_spki.len() - 65..];
    let transcript = format!(
        "piulink-device-access-v1\n{}\n{nonce}\n{client_fp}",
        snapshot.host_fingerprint
    );
    #[allow(deprecated)]
    let algorithms = rustls::crypto::ring::default_provider().signature_verification_algorithms;
    let verified = point[0] == 0x04
        && algorithms
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == SignatureScheme::ECDSA_NISTP256_SHA256)
            .is_some_and(|(_, algs)| {
                algs.iter()
                    .any(|alg| alg.verify_signature(point, transcript.as_bytes(), &sig_bytes).is_ok())
            });

    if !verified {
        let reply = serde_json::to_vec(&serde_json::json!({ "status": "ProofRejected" }))?;
        let _ = tls.write_all(&(reply.len() as u32).to_be_bytes());
        let _ = tls.write_all(&reply);
        let _ = tls.flush();
        return Ok(());
    }
    let access_key_fp = compute_cert_sha256_fingerprint(&pub_spki);

    // Reload live HostStateData if host_state_path is configured
    let mut disk_state: Option<HostStateData> = snapshot
        .host_state_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<HostStateData>(&raw).ok());

    let has_password_configured = disk_state
        .as_ref()
        .is_some_and(|st| st.access_password_sha256.is_some());

    let already_paired = has_password_configured
        && disk_state.as_ref().is_some_and(|st| {
            st.devices.iter().any(|d| {
                d.trusted
                    && d.fingerprint.eq_ignore_ascii_case(&client_fp)
                    && d.access_key_fingerprint
                        .as_deref()
                        .is_none_or(|k| k.eq_ignore_ascii_case(&access_key_fp))
            })
        });

    let dev_name = proof
        .name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("PiuLink-Client")
        .to_string();

    let mut from_approval = false;
    let decision: &'static str = if already_paired {
        "Authorized"
    } else if let Some(pw) = proof.password.as_deref().filter(|s| !s.is_empty()) {
        if has_password_configured && disk_state.as_ref().is_some_and(|st| st.verify_access_password(pw)) {
            // Auto-cancel any pending interactive approval from this same peer on password success.
            approvals.cancel_for_fingerprint(&client_fp);
            "Authorized"
        } else {
            "PasswordRejected"
        }
    } else if proof.request_approval {
        // Never auto-authorize from `proof.invitation` alone: always require either host password
        // (above) or explicit interactive owner approval. If an invitation secret was supplied while
        // public-direct is disabled or secret mismatched, still allow owner approval rather than
        // blocking or bypassing authorization.
        // Real interactive approval queue: NO loopback auto-authorize shortcut and NO short 10s deadline.
        // Wait until owner decides (AllowOnce / Deny), concurrent password cancels, server stops, or client disconnects.
        let (approval_id, cell) =
            approvals.enqueue(dev_name.clone(), client_fp.clone(), peer.ip().to_string());
        let (lock, cv) = &*cell;
        let outcome = loop {
            if stop.load(Ordering::Acquire) {
                approvals.remove(&approval_id);
                return Ok(());
            }
            {
                let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(dec) = *guard {
                    break dec;
                }
                let (guard, _) = cv
                    .wait_timeout(guard, Duration::from_millis(250))
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(dec) = *guard {
                    break dec;
                }
            }
            if is_peer_disconnected(&tls.sock) {
                approvals.remove(&approval_id);
                return Ok(());
            }
        };
        match outcome {
            ApprovalDecision::AllowOnce => {
                from_approval = true;
                "Authorized"
            }
            ApprovalDecision::Deny => "Declined",
            ApprovalDecision::CancelledByPassword => "Cancelled",
        }
    } else {
        "PasswordRequired"
    };

    // Restore write timeout before sending the reply frame (may have been waiting for owner approval).
    let _ = tls.sock.set_write_timeout(Some(Duration::from_secs(5)));

    if decision == "Authorized" {
        let dev_uuid = Uuid::new_v4().to_string();

        // Never persist `trusted: true` when `!has_password_configured` or from incoming approval
        // (`AllowOnce` registers `trusted: false`). Permanent trust can only be toggled explicitly
        // on Paired Devices when `has_password_configured == true`.
        let keep_trusted = already_paired && has_password_configured && !from_approval;

        if keep_trusted {
            if let Ok(mut guard) = state.write() {
                if !guard
                    .paired_fingerprints
                    .iter()
                    .any(|fp| fp.eq_ignore_ascii_case(&client_fp))
                {
                    guard.paired_fingerprints.push(client_fp.clone());
                }
            }
        } else if let Ok(mut guard) = state.write() {
            guard
                .paired_fingerprints
                .retain(|fp| !fp.eq_ignore_ascii_case(&client_fp));
        }

        let mut replaced_cert_fp: Option<String> = None;
        if let (Some(hs_path), Some(st)) = (snapshot.host_state_path.as_ref(), disk_state.as_mut())
        {
            if let Some(existing) = st.devices.iter_mut().find(|d| {
                d.fingerprint.eq_ignore_ascii_case(&client_fp)
                    || d.access_key_fingerprint
                        .as_deref()
                        .is_some_and(|k| k.eq_ignore_ascii_case(&access_key_fp))
            }) {
                if !existing.fingerprint.eq_ignore_ascii_case(&client_fp) {
                    replaced_cert_fp = Some(existing.fingerprint.clone());
                    existing.fingerprint = client_fp.clone();
                }
                existing.access_key_fingerprint = Some(access_key_fp.clone());
                if !has_password_configured {
                    existing.trusted = false;
                }
                existing.name = dev_name.clone();
                let peer_ip_str = peer.ip().to_string();
                if !existing.addresses.iter().any(|a| a == &peer_ip_str) {
                    existing.addresses.insert(0, peer_ip_str);
                    existing.addresses.truncate(8);
                }
            } else {
                let trimmed = dev_name.trim();
                let is_generic = trimmed.is_empty()
                    || trimmed.eq_ignore_ascii_case("remote device")
                    || trimmed.eq_ignore_ascii_case("piulink")
                    || trimmed.eq_ignore_ascii_case("unknown")
                    || trimmed == "未知设备";
                if !is_generic {
                    st.devices
                        .retain(|d| !d.name.trim().eq_ignore_ascii_case(trimmed));
                }
                st.devices.push(PairedDevice {
                    uuid: dev_uuid.clone(),
                    name: dev_name.clone(),
                    fingerprint: client_fp.clone(),
                    access_key_fingerprint: Some(access_key_fp.clone()),
                    trusted: false,
                    addresses: vec![peer.ip().to_string()],
                    transfer_token: None,
                });
            }
            st.updated_at_epoch_secs = crate::host_state::now_epoch_secs();
            if let Ok(json_bytes) = serde_json::to_vec_pretty(st) {
                let _ = crate::host_state::write_atomic_private(hs_path, &json_bytes);
            }
        }
        if let Some(ref old_fp) = replaced_cert_fp {
            if let Ok(mut guard) = state.write() {
                guard
                    .paired_fingerprints
                    .retain(|fp| !fp.eq_ignore_ascii_case(old_fp));
            }
        }

        if let Some(ss_path) = snapshot.sunshine_state_path.as_ref() {
            if let Some(ref old_fp) = replaced_cert_fp {
                let _ = crate::host_state::remove_sunshine_paired_cert(ss_path, old_fp);
            }
            let b64 = BASE64_STANDARD.encode(&client_der);
            let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
            for chunk in b64.as_bytes().chunks(64) {
                pem.push_str(std::str::from_utf8(chunk).unwrap_or(""));
                pem.push('\n');
            }
            pem.push_str("-----END CERTIFICATE-----\n");
            let host_id = disk_state
                .as_ref()
                .map(|st| st.host_id.as_str())
                .unwrap_or("");
            let _ = crate::host_state::enroll_sunshine_paired_cert(
                ss_path, host_id, &dev_uuid, &dev_name, &pem,
            );
        }

        let mut permit_bytes = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut permit_bytes);
        let mut permit = String::with_capacity(64);
        for b in permit_bytes {
            use std::fmt::Write as _;
            let _ = write!(permit, "{b:02X}");
        }
        let reply = serde_json::to_vec(&serde_json::json!({
            "status": "Authorized",
            "launchPermit": permit,
        }))?;
        tls.write_all(&(reply.len() as u32).to_be_bytes())?;
        tls.write_all(&reply)?;
        tls.flush()?;
    } else {
        let reply = serde_json::to_vec(&serde_json::json!({ "status": decision }))?;
        tls.write_all(&(reply.len() as u32).to_be_bytes())?;
        tls.write_all(&reply)?;
        tls.flush()?;
    }
    Ok(())
}
