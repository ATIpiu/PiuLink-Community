use super::context::CompanionContext;
use super::server::{read_framed_json, write_framed_json};
use super::types::*;
use crate::tls_identity::compute_cert_sha256_upper;
use rustls::{ServerConnection, StreamOwned};
use std::io::{ErrorKind, Read};
use std::net::{IpAddr, TcpStream};
use std::time::{Duration, Instant};

pub(super) fn handle_device_access_tls(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    _peer_ip: IpAddr,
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
            let has_password = {
                let auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                auth.has_password()
            };
            if has_password && !password.is_empty() {
                let mut auth = auth_arc.lock().unwrap_or_else(|e| e.into_inner());
                if auth.verify_password(password) {
                    let _ = auth.clear_pending_approval_for_peer(&peer_fp);
                    // Password verification authorizes this connection without granting
                    // permanent trust; trust can only be enabled manually in Paired Devices.
                    match auth.register_device(&peer_fp, device_name, false) {
                        Ok(()) => ("Authorized", "password", Some(permit_hex)),
                        Err(err) => {
                            eprintln!(
                                "[piulink-companion] failed to persist password-authorized device {peer_fp}: {err:#}"
                            );
                            ("Unavailable", "password", None)
                        }
                    }
                } else {
                    ("PasswordRejected", "password", None)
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
                    let _ = tls.sock.set_read_timeout(Some(Duration::from_millis(100)));
                    let mut probe = [0u8; 1];
                    let mut decision = None;
                    loop {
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

