use super::approvals::{ApprovalDecision, PendingApprovalQueue};
use super::auth::canonical_peer_ip;
use super::CompanionServerConfig;
use crate::host_state::{
    compute_cert_sha256_fingerprint, generate_temp_password, HostStateData, PairedDevice,
    PasswordMatchKind,
};
use anyhow::{Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use rand::RngCore;
use rustls::{ServerConfig, ServerConnection, SignatureScheme};
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

fn temp_password_consume_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}
use std::time::{Duration, Instant};
use uuid::Uuid;

pub(super) const PASSWORD_RATE_LIMIT_MAX_PER_PEER: usize = 12;
pub(super) const PASSWORD_RATE_LIMIT_MAX_GLOBAL: usize = 60;
pub(super) const PASSWORD_RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
pub(super) const PASSWORD_RATE_LIMIT_MAX_PEERS: usize = 1024;

#[derive(Default)]
struct PasswordRateLimitState {
    per_peer: HashMap<String, VecDeque<Instant>>,
    global: VecDeque<Instant>,
}

/// Sliding-window password failure rate limiter enforcing both per-peer
/// (12 failures / 60s) and global (60 failures / 60s) caps with bounded
/// peer tracking (1024 peers max, LRU eviction).
#[derive(Default)]
pub(super) struct PasswordFailureRateLimiter {
    inner: Mutex<PasswordRateLimitState>,
}

impl PasswordFailureRateLimiter {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn peer_key(peer_ip: IpAddr, client_fp: &str) -> String {
        let canonical = canonical_peer_ip(peer_ip);
        if canonical.is_loopback() {
            format!("fp:{}", client_fp.trim().to_ascii_uppercase())
        } else {
            format!("ip:{canonical}")
        }
    }

    fn prune_expired(queue: &mut VecDeque<Instant>, now: Instant) {
        while let Some(&ts) = queue.front() {
            if now.saturating_duration_since(ts) >= PASSWORD_RATE_LIMIT_WINDOW {
                queue.pop_front();
            } else {
                break;
            }
        }
    }

    /// Atomically reserves a password-attempt slot BEFORE running password verification
    /// so concurrent brute-force requests share the exact burst quota without TOCTOU races.
    /// Returns `Some(reserved_at)` when allowed, or `None` when per-peer or global limits
    /// are exceeded.
    pub(super) fn try_reserve(&self, peer_key: &str) -> Option<Instant> {
        self.try_reserve_at(peer_key, Instant::now())
    }

    pub(super) fn try_reserve_at(&self, peer_key: &str, now: Instant) -> Option<Instant> {
        let key = {
            let trimmed = peer_key.trim();
            if trimmed.is_empty() {
                "local".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_expired(&mut state.global, now);
        if state.global.len() >= PASSWORD_RATE_LIMIT_MAX_GLOBAL {
            return None;
        }
        if let Some(attempts) = state.per_peer.get_mut(&key) {
            Self::prune_expired(attempts, now);
            if attempts.len() >= PASSWORD_RATE_LIMIT_MAX_PER_PEER {
                return None;
            }
        }
        if !state.per_peer.contains_key(&key)
            && state.per_peer.len() >= PASSWORD_RATE_LIMIT_MAX_PEERS
        {
            state.per_peer.retain(|_, attempts| {
                Self::prune_expired(attempts, now);
                !attempts.is_empty()
            });
            if state.per_peer.len() >= PASSWORD_RATE_LIMIT_MAX_PEERS {
                if let Some(oldest_key) = state
                    .per_peer
                    .iter()
                    .min_by_key(|(_, attempts)| attempts.back().copied())
                    .map(|(k, _)| k.clone())
                {
                    state.per_peer.remove(&oldest_key);
                }
            }
        }
        let attempts = state.per_peer.entry(key).or_default();
        Self::prune_expired(attempts, now);
        attempts.push_back(now);
        state.global.push_back(now);
        Some(now)
    }

    /// Clears the peer's failure history and refunds the reserved global slot on successful
    /// password verification.
    pub(super) fn record_success(&self, peer_key: &str, reserved_at: Instant) {
        let key = {
            let trimmed = peer_key.trim();
            if trimmed.is_empty() {
                "local"
            } else {
                trimmed
            }
        };
        let mut state = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        state.per_peer.remove(key);
        if let Some(pos) = state.global.iter().rposition(|&ts| ts == reserved_at) {
            state.global.remove(pos);
        }
    }
}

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

pub(super) fn record_authorized_fingerprint(
    config: &mut CompanionServerConfig,
    client_fp: &str,
    keep_trusted: bool,
    now: Instant,
) {
    let normalized = client_fp.trim().to_ascii_uppercase();
    if normalized.is_empty() {
        return;
    }
    if keep_trusted {
        if !config
            .paired_fingerprints
            .iter()
            .any(|fp| fp.eq_ignore_ascii_case(&normalized))
        {
            config.paired_fingerprints.push(normalized);
        }
    } else {
        config.insert_session_authorized_fingerprint(&normalized, now);
    }
}

pub(super) fn revoke_replaced_fingerprint(config: &mut CompanionServerConfig, old_fp: &str) {
    config
        .paired_fingerprints
        .retain(|fp| !fp.eq_ignore_ascii_case(old_fp));
    config.remove_session_authorized_fingerprint(old_fp);
}

/// Implements PiuLink Device Access v1 (Marker `0x01`) wire-compatible with
/// Windows Client (`apps/windows-client/rust-client/src/stream/access.rs`) and Android.
pub(super) fn handle_device_access_v1(
    stream: TcpStream,
    peer: SocketAddr,
    state: &Arc<RwLock<CompanionServerConfig>>,
    approvals: &PendingApprovalQueue,
    password_limiter: &Arc<PasswordFailureRateLimiter>,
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
        .is_some_and(|st| st.has_any_password());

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
        let rate_key = PasswordFailureRateLimiter::peer_key(peer.ip(), &client_fp);
        if let Some(reserved_at) = password_limiter.try_reserve(&rate_key) {
            // Serialize temp-password check + rotation so a one-time temp password can never
            // be consumed twice by concurrent connections.
            let _consume_guard = temp_password_consume_lock()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(hs_path) = snapshot.host_state_path.as_ref() {
                if let Ok(raw) = std::fs::read_to_string(hs_path) {
                    if let Ok(fresh) = serde_json::from_str::<HostStateData>(&raw) {
                        disk_state = Some(fresh);
                    }
                }
            }
            if let Some(st) = disk_state.as_mut() {
                if st.maybe_rotate_expired_temp_password() {
                    if let (Some(hs_path), Ok(json_bytes)) = (
                        snapshot.host_state_path.as_ref(),
                        serde_json::to_vec_pretty(st),
                    ) {
                        let _ = crate::host_state::write_atomic_private(hs_path, &json_bytes);
                    }
                }
            }
            let match_kind = disk_state
                .as_ref()
                .filter(|st| st.has_any_password())
                .and_then(|st| st.verify_access_password_kind(pw));
            if let Some(kind) = match_kind {
                if kind == PasswordMatchKind::Temporary
                    && disk_state
                        .as_ref()
                        .is_some_and(|st| st.should_rotate_temp_password_after_use())
                {
                    if let Some(st) = disk_state.as_mut() {
                        let prev = st.temp_password.as_deref().unwrap_or("");
                        let mut next = generate_temp_password();
                        while next.eq_ignore_ascii_case(prev) {
                            next = generate_temp_password();
                        }
                        st.temp_password = Some(next);
                        st.temp_password_updated_at_epoch_secs =
                            crate::host_state::now_epoch_secs();
                        st.updated_at_epoch_secs = st.temp_password_updated_at_epoch_secs;
                        if let (Some(hs_path), Ok(json_bytes)) = (
                            snapshot.host_state_path.as_ref(),
                            serde_json::to_vec_pretty(st),
                        ) {
                            let _ = crate::host_state::write_atomic_private(hs_path, &json_bytes);
                        }
                    }
                }
                password_limiter.record_success(&rate_key, reserved_at);
                // Auto-cancel any pending interactive approval from this same peer on password success.
                approvals.cancel_for_fingerprint(&client_fp);
                "Authorized"
            } else {
                "PasswordRejected"
            }
        } else {
            "RateLimited"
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

        // Grant the authorized client live Companion session access (display inventory,
        // display selection, session routes) while persisting `trusted: keep_trusted`
        // in host-state.json so one-time authorizations still require re-auth after restart.
        // Single-session authorizations (`keep_trusted == false`) are stored only in
        // `session_authorized_fingerprints` (with TTL + capacity cap) so they do not pollute
        // `paired_fingerprints` and survive the 1s host-state.json reload loop in main.rs.
        if let Ok(mut guard) = state.write() {
            record_authorized_fingerprint(&mut guard, &client_fp, keep_trusted, Instant::now());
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
                // Never revoke an existing paired device merely because a new client
                // advertises the same human-readable device name.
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
                revoke_replaced_fingerprint(&mut guard, old_fp);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_rate_limiter_locks_out_after_12_failures_and_respects_global_and_window() {
        let limiter = PasswordFailureRateLimiter::new();
        let t0 = Instant::now();

        // 12 failed attempts for peer-a are allowed to be evaluated.
        for i in 0..PASSWORD_RATE_LIMIT_MAX_PER_PEER {
            assert!(
                limiter.try_reserve_at("ip:192.168.1.50", t0).is_some(),
                "attempt {} should be allowed",
                i + 1
            );
        }
        // 13th attempt within 60s window must be rate-limited.
        assert!(
            limiter.try_reserve_at("ip:192.168.1.50", t0 + Duration::from_secs(10)).is_none(),
            "13th attempt within 60s must be locked out"
        );

        // Another peer is not affected by peer-a's per-peer lockout, and a successful login
        // clears its failure state and refunds the global slot.
        let reserved = limiter
            .try_reserve_at("ip:192.168.1.51", t0 + Duration::from_secs(10))
            .expect("independent peer should still be allowed");
        limiter.record_success("ip:192.168.1.51", reserved);

        // Once the 60s sliding window expires, peer-a can attempt again.
        assert!(
            limiter
                .try_reserve_at("ip:192.168.1.50", t0 + PASSWORD_RATE_LIMIT_WINDOW)
                .is_some(),
            "peer-a should be unlocked after 60s sliding window"
        );

        // Global cap: 60 failures across distinct peers within a window locks out subsequent peers.
        let global_limiter = PasswordFailureRateLimiter::new();
        for idx in 0..PASSWORD_RATE_LIMIT_MAX_GLOBAL {
            let key = format!("ip:10.0.{}.{}", idx / 256, idx % 256);
            assert!(
                global_limiter.try_reserve_at(&key, t0).is_some(),
                "global attempt {} should be allowed",
                idx + 1
            );
        }
        assert!(
            global_limiter.try_reserve_at("ip:10.1.0.1", t0).is_none(),
            "61st global failure within 60s must be rate-limited"
        );
    }

    #[test]
    fn single_session_authorization_does_not_pollute_paired_fingerprints() {
        let mut cfg = CompanionServerConfig::default();
        let t0 = Instant::now();
        let session_fp = "a".repeat(64);
        let trusted_fp = "b".repeat(64);

        // keep_trusted == false -> only session_authorized_fingerprints, never paired_fingerprints
        record_authorized_fingerprint(&mut cfg, &session_fp, false, t0);
        assert!(
            cfg.paired_fingerprints.is_empty(),
            "keep_trusted == false must not pollute paired_fingerprints"
        );
        assert_eq!(
            cfg.active_session_authorized_fingerprints(t0),
            vec![session_fp.to_ascii_uppercase()]
        );

        // keep_trusted == true -> paired_fingerprints only, does not consume session cap
        record_authorized_fingerprint(&mut cfg, &trusted_fp, true, t0);
        assert_eq!(cfg.paired_fingerprints, vec![trusted_fp.to_ascii_uppercase()]);
        assert_eq!(cfg.session_authorized_fingerprints.len(), 1);
        assert!(
            !cfg.session_authorized_fingerprints
                .contains_key(&trusted_fp.to_ascii_uppercase())
        );
    }

    #[test]
    fn replaced_cert_fp_rotation_removes_old_fingerprint_from_both_sets() {
        let mut cfg = CompanionServerConfig::default();
        let t0 = Instant::now();
        let old_fp = "1".repeat(64);
        let new_fp = "2".repeat(64);

        cfg.paired_fingerprints.push(old_fp.clone());
        cfg.insert_session_authorized_fingerprint(&old_fp, t0);
        record_authorized_fingerprint(&mut cfg, &new_fp, false, t0);

        revoke_replaced_fingerprint(&mut cfg, &old_fp.to_ascii_lowercase());

        assert!(
            !cfg.paired_fingerprints
                .iter()
                .any(|fp| fp.eq_ignore_ascii_case(&old_fp)),
            "old fingerprint must be removed from paired_fingerprints"
        );
        assert!(
            !cfg.session_authorized_fingerprints.contains_key(&old_fp),
            "old fingerprint must be removed from session_authorized_fingerprints"
        );
        assert!(
            cfg.session_authorized_fingerprints.contains_key(&new_fp),
            "new fingerprint must remain authorized"
        );
    }

    #[test]
    fn session_authorized_fingerprints_enforce_ttl_and_capacity_eviction() {
        use super::super::{
            SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES, SESSION_AUTHORIZED_FINGERPRINT_TTL,
        };

        let mut cfg = CompanionServerConfig::default();
        let t0 = Instant::now();

        // Fill to capacity with strictly increasing timestamps.
        for i in 0..SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES {
            let fp = format!("{i:064X}");
            cfg.insert_session_authorized_fingerprint(&fp, t0 + Duration::from_secs(i as u64));
        }
        assert_eq!(
            cfg.session_authorized_fingerprints.len(),
            SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES
        );

        // Refreshing an existing entry updates its timestamp without evicting anything.
        let fp_0 = format!("{:064X}", 0usize);
        let fp_1 = format!("{:064X}", 1usize);
        cfg.insert_session_authorized_fingerprint(
            &fp_0,
            t0 + Duration::from_secs(SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES as u64),
        );
        assert_eq!(
            cfg.session_authorized_fingerprints.len(),
            SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES
        );
        assert!(cfg.session_authorized_fingerprints.contains_key(&fp_0));
        assert!(cfg.session_authorized_fingerprints.contains_key(&fp_1));

        // Inserting one more unique entry evicts the oldest entry (fp_1, since fp_0 was refreshed).
        let fp_extra = format!("{:064X}", 999usize);
        let t_extra = t0 + Duration::from_secs(SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES as u64 + 1);
        cfg.insert_session_authorized_fingerprint(&fp_extra, t_extra);
        assert_eq!(
            cfg.session_authorized_fingerprints.len(),
            SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES
        );
        assert!(
            !cfg.session_authorized_fingerprints.contains_key(&fp_1),
            "oldest entry fp_1 must be evicted on capacity overflow"
        );
        assert!(cfg.session_authorized_fingerprints.contains_key(&fp_0));
        assert!(cfg.session_authorized_fingerprints.contains_key(&fp_extra));

        // Just before TTL expires for fp_extra, fp_extra is still active while older entries expire.
        let t_partial = t0 + SESSION_AUTHORIZED_FINGERPRINT_TTL + Duration::from_secs(5);
        let active_partial = cfg.active_session_authorized_fingerprints(t_partial);
        assert!(active_partial.contains(&fp_extra));
        assert!(!active_partial.contains(&format!("{:064X}", 2usize)));

        // After TTL expires for all entries, active list is empty and prune clears the map.
        let t_expired = t_extra + SESSION_AUTHORIZED_FINGERPRINT_TTL;
        assert!(cfg.active_session_authorized_fingerprints(t_expired).is_empty());
        cfg.prune_expired_session_fingerprints(t_expired);
        assert!(cfg.session_authorized_fingerprints.is_empty());
    }
}
