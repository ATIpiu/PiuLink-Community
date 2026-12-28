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
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

pub const MARKER_DEVICE_ACCESS: u8 = 0x01;
pub const MARKER_FINGERPRINT: u8 = 0x02;
pub const MARKER_DISPLAY_INVENTORY: u8 = 0x03;
pub const MARKER_TLS_CLIENT_HELLO: u8 = 0x16;

pub const MAX_CONCURRENT_CONNECTIONS: usize = 24;
pub const MAX_CONNECTIONS_PER_PEER: usize = 6;
pub const PREAMBLE_DEADLINE: Duration = Duration::from_secs(3);
pub const REQUEST_DEADLINE: Duration = Duration::from_secs(10);
pub const DISPLAY_LEASE_TTL: Duration = Duration::from_secs(45);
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
    /// or one-time approval) so disk-triggered `set_paired_fingerprints` reloads cannot evict them.
    pub session_authorized_fingerprints: Vec<String>,
    pub selected_display_id: Option<String>,
    pub display_journal_path: Option<PathBuf>,
    pub ssh_pending_path: Option<PathBuf>,
    pub ssh_authorized_keys_path: Option<PathBuf>,
    pub microphone_state_path: Option<PathBuf>,
    pub host_state_path: Option<PathBuf>,
    pub sunshine_state_path: Option<PathBuf>,
    pub local_approval_token: Option<String>,
}

type LeaseCell = Arc<Mutex<Option<ActiveDisplayLease>>>;
type DisplayRefresher = Arc<dyn Fn() -> Vec<LinuxDisplay> + Send + Sync>;
type DisplayRefresherCell = Arc<RwLock<Option<DisplayRefresher>>>;
type LockStateProbe = Arc<dyn Fn() -> bool + Send + Sync>;
type LockStateProbeCell = Arc<RwLock<Option<LockStateProbe>>>;
type UnlockControllerCell = Arc<Mutex<AutoUnlockController>>;
type StreamDisconnectHandler = Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>;
type StreamDisconnectCell = Arc<RwLock<Option<StreamDisconnectHandler>>>;
