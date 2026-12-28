//! Real TCP 48011 Companion server for PiuLink Linux Host.
//!
//! Supports the pure-Rust binary Companion protocol, real `rustls` TLS/mTLS
//! interception on byte `0x16`, and HTTP/1.1 JSON routes:
//! - Marker `0x02`: Returns the exact 64-byte uppercase ASCII SHA-256 host fingerprint (public).
//! - Marker `0x03`: Returns a 4-byte big-endian length-prefixed JSON `CompanionInventory`
//!   aligned with `contracts/companion-v1.json` (requires paired TLS or `--allow-insecure-loopback` on loopback).
//! - Marker `0x16`: Prepends the peeked byte and terminates a real `rustls` TLS/mTLS handshake,
//!   verifying the client's certificate proof-of-possession and matching its SHA-256 fingerprint
//!   against `HostState` paired devices.
//! - HTTP/1.1 (`GET` / `POST`):
//!   - `GET /v1/ssh` -> requires local plaintext peer or paired TLS
//!   - `POST /v1/ssh/authorize` -> requires paired TLS (or `--allow-insecure-loopback` on loopback)
//!   - `GET /v1/displays` -> requires paired TLS (or `--allow-insecure-loopback` on loopback)
//!   - `POST /v1/displays/select` -> requires paired TLS (or `--allow-insecure-loopback` on loopback)
//!   - `POST /v1/displays/lease` -> requires paired TLS (or `--allow-insecure-loopback` on loopback)
//!   - `GET /v1/lock-state` -> requires paired TLS (or `--allow-insecure-loopback` on loopback)

mod approvals;
mod auth;
mod clipboard;
mod device_access;
mod files;
mod lease;
mod routes;
mod server;
mod sessions;
mod terminal;
mod transfer_server;
mod transport;

#[cfg(test)]
mod tests;

pub use approvals::{ApprovalDecision, PendingApprovalQueue, PendingApprovalSummary};
pub use auth::{authorize_http_route, is_local, is_paired_or_dev_loopback};
pub use routes::handle_http_request;
pub use server::{
    is_transient_accept_error, CompanionServer, PeerConnectionLimiter, PeerSlotGuard,
};

#[cfg(test)]
use lease::{acquire_display_lease, release_display_lease, renew_display_lease};
#[cfg(test)]
use server::handle_tls_connection;
#[cfg(test)]
use transport::build_tls_server_config;

use crate::auto_unlock::AutoUnlockController;
use crate::display::LinuxDisplay;
use lease::ActiveDisplayLease;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub const MARKER_DEVICE_ACCESS: u8 = 0x01;
pub const MARKER_FINGERPRINT: u8 = 0x02;
pub const MARKER_DISPLAY_INVENTORY: u8 = 0x03;
pub const MARKER_TLS_CLIENT_HELLO: u8 = 0x16;

pub const MAX_CONCURRENT_CONNECTIONS: usize = 24;
pub const MAX_CONNECTIONS_PER_PEER: usize = 6;
pub const PREAMBLE_DEADLINE: Duration = Duration::from_secs(3);
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
pub const DISPLAY_LEASE_TTL: Duration = Duration::from_secs(45);
pub const SESSION_AUTHORIZED_FINGERPRINT_TTL: Duration = Duration::from_secs(12 * 60 * 60);
pub const SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES: usize = 64;
pub const MAX_HEADER_BYTES: usize = 8192;
pub const MAX_BODY_BYTES: usize = 8192;

#[derive(Debug, Clone, Default)]
pub struct CompanionServerConfig {
    pub host_fingerprint: String,
    pub ssh_port: u16,
    pub username: String,
    pub displays: Vec<LinuxDisplay>,
    pub allow_insecure_loopback: bool,
    pub host_cert_pem: Option<String>,
    pub host_key_pem: Option<String>,
    pub paired_fingerprints: Vec<String>,
    /// Fingerprints authorized in-memory during this host process (e.g. via temp/access password
    /// or one-time approval) mapped to their authorization timestamp, bounded by
    /// `SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES` and expiring after
    /// `SESSION_AUTHORIZED_FINGERPRINT_TTL` so disk-triggered `set_paired_fingerprints` reloads
    /// cannot evict active sessions while preventing unbounded lifetime or growth.
    pub session_authorized_fingerprints: HashMap<String, Instant>,
    pub selected_display_id: Option<String>,
    pub display_journal_path: Option<PathBuf>,
    pub ssh_pending_path: Option<PathBuf>,
    pub ssh_authorized_keys_path: Option<PathBuf>,
    pub microphone_state_path: Option<PathBuf>,
    pub host_state_path: Option<PathBuf>,
    pub sunshine_state_path: Option<PathBuf>,
    pub local_approval_token: Option<String>,
}

impl CompanionServerConfig {
    /// Removes all in-memory session-authorized fingerprints whose TTL has elapsed at `now`.
    pub fn prune_expired_session_fingerprints(&mut self, now: Instant) {
        self.session_authorized_fingerprints.retain(|_, granted_at| {
            now.saturating_duration_since(*granted_at) < SESSION_AUTHORIZED_FINGERPRINT_TTL
        });
    }

    /// Inserts or refreshes a single-session authorized fingerprint with TTL pruning and
    /// bounded capacity (`SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES`, oldest-entry eviction).
    pub fn insert_session_authorized_fingerprint(&mut self, fp: &str, now: Instant) {
        let normalized = fp.trim().to_ascii_uppercase();
        if normalized.is_empty() {
            return;
        }
        self.prune_expired_session_fingerprints(now);
        if !self.session_authorized_fingerprints.contains_key(&normalized) {
            while self.session_authorized_fingerprints.len()
                >= SESSION_AUTHORIZED_FINGERPRINT_MAX_ENTRIES
            {
                let Some(oldest_key) = self
                    .session_authorized_fingerprints
                    .iter()
                    .min_by(|(k1, t1), (k2, t2)| t1.cmp(t2).then_with(|| k1.cmp(k2)))
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                self.session_authorized_fingerprints.remove(&oldest_key);
            }
        }
        self.session_authorized_fingerprints.insert(normalized, now);
    }

    /// Removes a fingerprint (case-insensitively) from `session_authorized_fingerprints`.
    pub fn remove_session_authorized_fingerprint(&mut self, fp: &str) -> bool {
        let trimmed = fp.trim();
        let before = self.session_authorized_fingerprints.len();
        self.session_authorized_fingerprints
            .retain(|existing, _| !existing.eq_ignore_ascii_case(trimmed));
        self.session_authorized_fingerprints.len() < before
    }

    /// Returns all non-expired session-authorized fingerprints as of `now`.
    pub fn active_session_authorized_fingerprints(&self, now: Instant) -> Vec<String> {
        self.session_authorized_fingerprints
            .iter()
            .filter(|(_, granted_at)| {
                now.saturating_duration_since(**granted_at) < SESSION_AUTHORIZED_FINGERPRINT_TTL
            })
            .map(|(fp, _)| fp.clone())
            .collect()
    }
}

type LeaseCell = Arc<Mutex<Option<ActiveDisplayLease>>>;
type DisplayRefresher = Arc<dyn Fn() -> Vec<LinuxDisplay> + Send + Sync>;
type DisplayRefresherCell = Arc<RwLock<Option<DisplayRefresher>>>;
type LockStateProbe = Arc<dyn Fn() -> bool + Send + Sync>;
type LockStateProbeCell = Arc<RwLock<Option<LockStateProbe>>>;
type UnlockControllerCell = Arc<Mutex<AutoUnlockController>>;
type StreamDisconnectHandler = Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>;
type StreamDisconnectCell = Arc<RwLock<Option<StreamDisconnectHandler>>>;
