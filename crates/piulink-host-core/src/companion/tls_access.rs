use super::context::CompanionContext;
use super::server::{read_framed_json, write_framed_json};
use super::types::*;
use crate::access_authority::{PasswordMatchKind, PasswordVerifyError};
use crate::tls_identity::compute_cert_sha256_upper;
use base64::Engine as _;
use rustls::{ServerConnection, StreamOwned};
use std::io::{ErrorKind, Read};
use std::net::{IpAddr, TcpStream};
use std::time::{Duration, Instant};

const P256_SPKI_PREFIX: &[u8] = &[
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08,
    0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];

fn verify_optional_nonce_proof(
    proof: &serde_json::Value,
    peer_cert: &[u8],
    host_fp: &str,
    peer_fp: &str,
    nonce: &str,
) -> bool {
    if let Some(echoed) = proof.get("nonce").and_then(|v| v.as_str()) {
        if !echoed.eq_ignore_ascii_case(nonce) {
            return false;
        }
    }
    let Some(sig_b64) = proof
        .get("signature")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        // Mutual TLS CertificateVerify already authenticated peer key possession for this session.
        return true;
    };
    let Ok(sig_bytes) = base64::engine::general_purpose::STANDARD.decode(sig_b64) else {
        return false;
    };
    let v1_msg = format!("piulink-device-access-v1\n{host_fp}\n{nonce}\n{peer_fp}");
    let algs = rustls::crypto::ring::default_provider()
        .signature_verification_algorithms;
    // Clients use a dedicated ECDSA P-256 DeviceAccessKey (separate from the mTLS streaming cert).
    // Strictly validate canonical DER SPKI encoding and bind the signature to the exact v1
    // transcript (host_fp + nonce + mTLS peer_fp) using ECDSA_NISTP256_SHA256 only.
    if let Some(key_b64) = proof
        .get("key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let Ok(pub_spki) = base64::engine::general_purpose::STANDARD.decode(key_b64) else {
            return false;
        };
        if pub_spki.len() != P256_SPKI_PREFIX.len() + 65
            || !pub_spki.starts_with(P256_SPKI_PREFIX)
        {
            return false;
        }
        let point = &pub_spki[P256_SPKI_PREFIX.len()..];
        if point[0] != 0x04 {
            return false;
        }
        return algs
            .mapping
            .iter()
            .find(|(scheme, _)| *scheme == rustls::SignatureScheme::ECDSA_NISTP256_SHA256)
            .is_some_and(|(_, p256_algs)| {
                p256_algs
                    .iter()
                    .any(|alg| alg.verify_signature(point, v1_msg.as_bytes(), &sig_bytes).is_ok())
            });
    }
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(peer_cert) else {
        return false;
    };
    let spki_key = cert.tbs_certificate.subject_pki.subject_public_key.data.as_ref();
    algs.all
        .iter()
        .any(|alg| alg.verify_signature(spki_key, v1_msg.as_bytes(), &sig_bytes).is_ok())
}

pub(super) fn handle_device_access_tls(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    peer_ip: IpAddr,
    ctx: &CompanionContext,
) -> std::io::Result<()> {
    let Some(peer_cert) = tls.conn.peer_certificates().and_then(|c| c.first()).cloned() else {
        return write_framed_json(tls, &serde_json::json!({"nonce": null}));
    };
    let peer_fp = compute_cert_sha256_upper(&peer_cert);

    // Generate 32-byte random nonce (64 uppercase hex chars).
    let mut nonce_bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce_bytes);
    let mut nonce = String::with_capacity(64);
    for b in nonce_bytes {
        use std::fmt::Write;
        let _ = write!(nonce, "{b:02X}");
    }
    write_framed_json(tls, &serde_json::json!({ "nonce": nonce }))?;

    let proof = read_framed_json(tls)?;
    let (_, live_fp) = ctx.live_tls_and_fingerprint();
    if !verify_optional_nonce_proof(&proof, peer_cert.as_ref(), &live_fp, &peer_fp, &nonce) {
        return write_framed_json(
            tls,
            &serde_json::json!({
                "status": "ProofRejected",
                "method": "signature",
                "launchPermit": serde_json::Value::Null,
            }),
        );
    }
    let device_name = proof
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Android device");
    let password = proof.get("password").and_then(|v| v.as_str()).unwrap_or("");
    let request_approval = proof
        .get("requestApproval")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    let mut permit_bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut permit_bytes);
    let mut permit_hex = String::with_capacity(64);
    for b in permit_bytes {
        use std::fmt::Write;
        let _ = write!(permit_hex, "{b:02X}");
    }

    let (status, method, launch_permit) = if let Some(auth_arc) = &ctx.authority {
        let already_trusted = {
            let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
            auth.reload_from_disk();
            auth.has_password()
                && auth
                    .devices()
                    .iter()
                    .find(|d| d.fingerprint.eq_ignore_ascii_case(&peer_fp))
                    .is_some_and(|existing| existing.trusted)
        };
        if already_trusted {
            ("Authorized", "trusted", Some(permit_hex))
        } else {
            let (has_password, has_any_password) = {
                let auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                (auth.has_password(), auth.has_any_password())
            };
            if has_any_password && !password.is_empty() {
                let peer_key = if peer_ip.is_loopback() {
                    format!("fp:{peer_fp}")
                } else {
                    format!("ip:{peer_ip}")
                };
                let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                let _ = auth.maybe_rotate_expired_temp_password();
                match auth.verify_password_for_peer_kind(&peer_key, password) {
                    Ok(match_kind) => {
                        let _ = auth.clear_pending_approval_for_peer(&peer_fp);
                        // Password verification authorizes this connection without granting
                        // permanent trust; trust can only be enabled manually in Paired Devices.
                        match auth.register_device(&peer_fp, device_name, false) {
                            Ok(()) => {
                                // Rotate immediately after use only when policy is AfterUse.
                                if match_kind == PasswordMatchKind::Temporary
                                    && auth.should_rotate_temp_password_after_use()
                                {
                                    let _ = auth.rotate_temp_password();
                                }
                                ("Authorized", "password", Some(permit_hex))
                            }
                            Err(err) => {
                                eprintln!(
                                    "[piulink-companion] failed to persist password-authorized device {peer_fp}: {err:#}"
                                );
                                ("Unavailable", "password", None)
                            }
                        }
                    }
                    Err(PasswordVerifyError::RateLimited) => ("RateLimited", "password", None),
                    Err(_) => ("PasswordRejected", "password", None),
                }
            } else if request_approval {
                if let Some(cb) = &ctx.approval_callback {
                    let decision = cb(device_name, &peer_fp);
                    match decision {
                        ApprovalDecision::Trust => {
                            let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                            // Never persist permanent trust when no host password is configured.
                            let persist_trusted = auth.has_password();
                            match auth.register_device(&peer_fp, device_name, persist_trusted) {
                                Ok(()) => ("Authorized", "approval", Some(permit_hex)),
                                Err(err) => {
                                    eprintln!(
                                        "[piulink-companion] failed to persist approved device {peer_fp}: {err:#}"
                                    );
                                    ("Unavailable", "approval", None)
                                }
                            }
                        }
                        ApprovalDecision::AllowOnce => {
                            let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                            match auth.register_device(&peer_fp, device_name, false) {
                                Ok(()) => ("Authorized", "approval", Some(permit_hex)),
                                Err(err) => {
                                    eprintln!(
                                        "[piulink-companion] failed to persist allow-once device {peer_fp}: {err:#}"
                                    );
                                    ("Unavailable", "approval", None)
                                }
                            }
                        }
                        ApprovalDecision::Deny => ("Declined", "approval", None),
                    }
                } else if !ctx.approval_wait_timeout.is_zero() {
                    let short_fp = &peer_fp[..12.min(peer_fp.len())];
                    let req = {
                        let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                        auth.set_pending_approval_for_peer(
                            format!("{device_name} ({short_fp})"),
                            &peer_fp,
                        )
                    };
                    let deadline = Instant::now() + ctx.approval_wait_timeout;
                    let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(100)));
                    let mut probe = [0u8; 1];
                    let mut decision = None;
                    loop {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        let _ = tls
                            .sock
                            .set_read_timeout(Some(remaining.min(Duration::from_millis(100))));
                        {
                            let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(decided) = auth.take_approval_decision(req.id) {
                                decision = Some(decided);
                                break;
                            }
                            if auth.pending_approval().map(|p| p.id) != Some(req.id) {
                                // Pending approval was cancelled or replaced (e.g. password verified).
                                break;
                            }
                        }
                        match tls.read(&mut probe) {
                            Err(err)
                                if matches!(
                                    err.kind(),
                                    ErrorKind::WouldBlock
                                        | ErrorKind::TimedOut
                                        | ErrorKind::Interrupted
                                ) => {}
                            // Client closed socket or cancelled: end pending approval cleanly.
                            _ => break,
                        }
                    }
                    let _ = tls.sock.set_read_timeout(Some(Duration::from_secs(10)));
                    match decision {
                        Some(true) => {
                            // Approving an incoming request allows once (trusted = false), never direct Trust.
                            let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                            match auth.register_device(&peer_fp, device_name, false) {
                                Ok(()) => ("Authorized", "approval", Some(permit_hex)),
                                Err(err) => {
                                    eprintln!(
                                        "[piulink-companion] failed to persist approved device {peer_fp}: {err:#}"
                                    );
                                    ("Unavailable", "approval", None)
                                }
                            }
                        }
                        Some(false) => ("Declined", "approval", None),
                        None => {
                            let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                            let _ = auth.cancel_pending_approval(req.id);
                            let _ = auth.take_approval_decision(req.id);
                            ("ApprovalInterrupted", "approval", None)
                        }
                    }
                } else {
                    // No approval UI or callback is available: fail closed instead of auto-trusting.
                    ("Declined", "approval", None)
                }
            } else if has_password {
                ("PasswordRequired", "password", None)
            } else {
                // No host password configured and interactive approval not requested:
                // require owner approval instead of auto-allowing without consent.
                ("PasswordRequired", "approval", None)
            }
        }
    } else {
        ("Unavailable", "", None)
    };

    if status == "Authorized" {
        let (_, live_fp) = ctx.live_tls_and_fingerprint();
        let _ = crate::stream_admin::enroll_stream_client(
            Some(&live_fp),
            device_name,
            peer_cert.as_ref(),
            &peer_fp,
        );
    }

    if status == "Authorized" {
        let mut grants = ctx
            .authorized_peers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        grants.insert(peer_fp.to_ascii_uppercase(), Instant::now());
    }

    write_framed_json(
        tls,
        &serde_json::json!({
            "status": status,
            "method": method,
            "launchPermit": launch_permit,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::super::server::DisplayCompanionServer;
    use super::super::tests::send_device_access_tls_proof;
    use super::*;
    use crate::access_authority::DeviceAccessAuthority;
    use crate::tls_identity::HostTlsIdentity;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "piulink-tls-access-test-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn approval_wait_loop_times_out_at_deadline_and_clears_pending() {
        let dir = temp_dir("approval-deadline");
        let host_id = HostTlsIdentity::generate().unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let auth = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-deadline.json")).unwrap(),
        ));
        let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth.clone())
            .with_tls_identity(&host_id)
            .with_approval_wait_timeout(Duration::from_millis(50));
        let mut srv =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
                .unwrap();

        let started = Instant::now();
        let resp = send_device_access_tls_proof(
            srv.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Deadline Phone", "requestApproval": true }),
        );
        let elapsed = started.elapsed();

        assert_eq!(resp["status"], "ApprovalInterrupted");
        assert_eq!(resp["method"], "approval");
        assert!(resp["launchPermit"].is_null());
        assert!(
            elapsed < Duration::from_secs(2),
            "approval wait exceeded expected deadline bound: {elapsed:?}"
        );
        assert!(
            auth.lock().unwrap().pending_approval().is_none(),
            "pending approval should be cancelled after deadline timeout"
        );

        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

