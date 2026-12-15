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

use crate::auto_unlock::{
    is_screen_locked, is_valid_credential, trigger_unlock, AutoUnlockController,
};
use crate::direct_invite::is_clash_fake_ipv4;
use crate::display::{
    build_companion_inventory, validate_selection, DisplayRestoreJournal, LinuxDisplay,
};
use crate::host_state::{
    compute_cert_sha256_fingerprint, compute_spki_sha256_fingerprint, generate_host_tls_identity,
    HostStateData, PairedDevice, FILE_TRANSFER_PORT,
};
use crate::microphone::MicrophoneManager;
use crate::ssh_approval::{compute_openssh_fingerprint, SshApprovalManager};
use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use piulink_client_app::DisplaySelectionRequest;
use rand::RngCore;
use zeroize::Zeroize;
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::CryptoProvider;
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName, ServerConfig, ServerConnection, SignatureScheme};
use rustls_pki_types::{CertificateDer, UnixTime};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use uuid::Uuid;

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

static NEXT_DISPLAY_LEASE_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct ActiveDisplayLease {
    lease_id: String,
    request_id: Option<String>,
    generation: u64,
    owner: String,
    expires_at: Instant,
}

impl ActiveDisplayLease {
    fn new(owner: &str, request_id: Option<&str>, now: Instant) -> Self {
        let generation = NEXT_DISPLAY_LEASE_GENERATION.fetch_add(1, Ordering::Relaxed);
        Self {
            lease_id: Uuid::new_v4().to_string(),
            request_id: request_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            generation,
            owner: owner.to_string(),
            expires_at: now + DISPLAY_LEASE_TTL,
        }
    }

    fn matches_caller(
        &self,
        caller: &str,
        lease_id: Option<&str>,
        generation: Option<u64>,
        request_id: Option<&str>,
    ) -> bool {
        if self.owner != caller {
            return false;
        }
        if let Some(id) = lease_id {
            if self.lease_id != id {
                return false;
            }
        }
        if let Some(gen) = generation {
            if self.generation != gen {
                return false;
            }
        }
        if let Some(req_id) = request_id {
            let matches_request =
                self.request_id.as_deref() == Some(req_id) || self.lease_id == req_id;
            if !matches_request {
                return false;
            }
        }
        true
    }
}

fn acquire_display_lease(
    leases: &LeaseCell,
    caller: &str,
    request_id: Option<&str>,
    now: Instant,
) -> Option<ActiveDisplayLease> {
    let mut lease_guard = leases.lock().unwrap_or_else(|e| e.into_inner());
    if lease_guard
        .as_ref()
        .is_some_and(|l| l.expires_at <= now)
    {
        *lease_guard = None;
    }
    if lease_guard
        .as_ref()
        .is_some_and(|l| l.owner != caller)
    {
        return None;
    }
    // Same owner supersedes its own stale lease with a fresh lease_id & generation.
    let next = ActiveDisplayLease::new(caller, request_id, now);
    *lease_guard = Some(next.clone());
    Some(next)
}

fn release_display_lease(
    leases: &LeaseCell,
    caller: &str,
    lease_id: Option<&str>,
    generation: Option<u64>,
    request_id: Option<&str>,
    now: Instant,
) -> bool {
    let mut lease_guard = leases.lock().unwrap_or_else(|e| e.into_inner());
    if lease_guard
        .as_ref()
        .is_some_and(|l| l.expires_at <= now)
    {
        *lease_guard = None;
        return false;
    }
    if lease_guard
        .as_ref()
        .is_some_and(|l| l.matches_caller(caller, lease_id, generation, request_id))
    {
        *lease_guard = None;
        true
    } else {
        false
    }
}

fn renew_display_lease(
    leases: &LeaseCell,
    caller: &str,
    lease_id: Option<&str>,
    generation: Option<u64>,
    request_id: Option<&str>,
    now: Instant,
) -> bool {
    let mut lease_guard = leases.lock().unwrap_or_else(|e| e.into_inner());
    if lease_guard
        .as_ref()
        .is_some_and(|l| l.expires_at <= now)
    {
        *lease_guard = None;
        return false;
    }
    if let Some(lease) = lease_guard
        .as_mut()
        .filter(|l| l.matches_caller(caller, lease_id, generation, request_id))
    {
        lease.expires_at = now + DISPLAY_LEASE_TTL;
        true
    } else {
        false
    }
}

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
    pub selected_display_id: Option<String>,
    pub display_journal_path: Option<PathBuf>,
    pub ssh_pending_path: Option<PathBuf>,
    pub ssh_authorized_keys_path: Option<PathBuf>,
    pub microphone_state_path: Option<PathBuf>,
    pub host_state_path: Option<PathBuf>,
    pub sunshine_state_path: Option<PathBuf>,
}

type LeaseCell = Arc<Mutex<Option<ActiveDisplayLease>>>;
type DisplayRefresher = Arc<dyn Fn() -> Vec<LinuxDisplay> + Send + Sync>;
type DisplayRefresherCell = Arc<RwLock<Option<DisplayRefresher>>>;
type LockStateProbe = Arc<dyn Fn() -> bool + Send + Sync>;
type LockStateProbeCell = Arc<RwLock<Option<LockStateProbe>>>;
type UnlockControllerCell = Arc<Mutex<AutoUnlockController>>;

/// Owner decision for a pending interactive device-access approval.
/// Permanent trust is intentionally NOT an approval option; trust can only be
/// toggled explicitly on Paired Devices when a host access password is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    AllowOnce,
    Deny,
    CancelledByPassword,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApprovalSummary {
    pub id: String,
    pub device_name: String,
    pub client_fingerprint: String,
    pub peer_ip: String,
    pub created_at_epoch_secs: u64,
}

struct PendingApprovalEntry {
    summary: PendingApprovalSummary,
    decision: Arc<(Mutex<Option<ApprovalDecision>>, Condvar)>,
}

#[derive(Clone, Default)]
pub struct PendingApprovalQueue {
    entries: Arc<Mutex<Vec<PendingApprovalEntry>>>,
}

impl PendingApprovalQueue {
    pub fn enqueue(
        &self,
        device_name: String,
        client_fingerprint: String,
        peer_ip: String,
    ) -> (String, Arc<(Mutex<Option<ApprovalDecision>>, Condvar)>) {
        let id = Uuid::new_v4().to_string();
        let cell = Arc::new((Mutex::new(None), Condvar::new()));
        let entry = PendingApprovalEntry {
            summary: PendingApprovalSummary {
                id: id.clone(),
                device_name,
                client_fingerprint,
                peer_ip,
                created_at_epoch_secs: crate::host_state::now_epoch_secs(),
            },
            decision: cell.clone(),
        };
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.push(entry);
        (id, cell)
    }

    pub fn list(&self) -> Vec<PendingApprovalSummary> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|e| e.summary.clone())
            .collect()
    }

    pub fn decide(&self, id: &str, decision: ApprovalDecision) -> bool {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = guard.iter().position(|e| e.summary.id == id) else {
            return false;
        };
        let entry = guard.remove(pos);
        drop(guard);
        let (lock, cv) = &*entry.decision;
        let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(decision);
        cv.notify_all();
        true
    }

    pub fn cancel_for_fingerprint(&self, client_fingerprint: &str) -> usize {
        let mut cancelled = Vec::new();
        {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            let mut i = 0;
            while i < guard.len() {
                if guard[i]
                    .summary
                    .client_fingerprint
                    .eq_ignore_ascii_case(client_fingerprint)
                {
                    cancelled.push(guard.remove(i));
                } else {
                    i += 1;
                }
            }
        }
        let count = cancelled.len();
        for entry in cancelled {
            let (lock, cv) = &*entry.decision;
            let mut slot = lock.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(ApprovalDecision::CancelledByPassword);
            cv.notify_all();
        }
        count
    }

    pub fn remove(&self, id: &str) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|e| e.summary.id != id);
    }

    pub fn notify_all_shutdown(&self) {
        let entries: Vec<PendingApprovalEntry> = {
            let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for entry in entries {
            let (_, cv) = &*entry.decision;
            cv.notify_all();
        }
    }
}

/// Returns `true` for transient `TcpListener::accept()` errors that must be retried
/// rather than terminating the Companion daemon accept loop.
pub fn is_transient_accept_error(err: &std::io::Error) -> bool {
    if matches!(
        err.kind(),
        ErrorKind::WouldBlock
            | ErrorKind::Interrupted
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
            | ErrorKind::TimedOut
            | ErrorKind::InvalidInput
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(code) = err.raw_os_error() {
        if matches!(
            code,
            libc::EINVAL
                | libc::EPROTO
                | libc::EMFILE
                | libc::ENFILE
                | libc::ENOBUFS
                | libc::ENOMEM
                | libc::ECONNABORTED
                | libc::EAGAIN
        ) {
            return true;
        }
    }
    #[cfg(not(unix))]
    if let Some(code) = err.raw_os_error() {
        // Common POSIX errno values for cross-platform unit tests.
        if matches!(code, 22 | 71 | 24 | 23 | 105 | 12) {
            return true;
        }
    }
    false
}

/// Custom `rustls` client certificate verifier that requests an optional client
/// certificate, verifies that any presented certificate is valid X.509 DER and
/// proves private-key possession via TLS handshake signature verification, and
/// leaves fingerprint allowlist authorization to the Companion route handler.
#[derive(Debug)]
struct OptionalPinnedClientCertVerifier {
    provider: Arc<CryptoProvider>,
}

impl ClientCertVerifier for OptionalPinnedClientCertVerifier {
    fn offer_client_auth(&self) -> bool {
        true
    }

    fn client_auth_mandatory(&self) -> bool {
        false
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        let (rem, _) = x509_parser::parse_x509_certificate(end_entity.as_ref())
            .map_err(|_| rustls::Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        if !rem.is_empty() {
            return Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::BadEncoding,
            ));
        }
        Ok(ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn build_tls_server_config(cert_pem: &str, key_pem: &str) -> Result<Arc<ServerConfig>> {
    let mut cert_reader = std::io::Cursor::new(cert_pem.as_bytes());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<std::result::Result<Vec<_>, _>>()
        .context("parse Companion server certificate PEM")?;
    if certs.is_empty() {
        return Err(anyhow!("Companion server certificate PEM is empty"));
    }

    let mut key_reader = std::io::Cursor::new(key_pem.as_bytes());
    let key = rustls_pemfile::private_key(&mut key_reader)
        .context("parse Companion server private key PEM")?
        .ok_or_else(|| anyhow!("Companion server private key PEM is empty"))?;

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = Arc::new(OptionalPinnedClientCertVerifier {
        provider: provider.clone(),
    });
    let server_config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .context("configure TLS protocol versions")?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs, key)
        .context("configure Companion TLS server certificate")?;
    Ok(Arc::new(server_config))
}

struct PrefixedStream<S> {
    prefix: Option<u8>,
    deadline: std::cell::Cell<Option<Instant>>,
    inner: S,
}

impl<S> PrefixedStream<S> {
    fn new(first_byte: u8, inner: S, deadline: Instant) -> Self {
        Self {
            prefix: Some(first_byte),
            deadline: std::cell::Cell::new(Some(deadline)),
            inner,
        }
    }

    fn set_deadline(&self, deadline: Instant) {
        self.deadline.set(Some(deadline));
    }
}

impl<S: Read + CompanionIo> Read for PrefixedStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(byte) = self.prefix.take() {
            buf[0] = byte;
            return Ok(1);
        }
        if let Some(deadline) = self.deadline.get() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    ErrorKind::TimedOut,
                    "request deadline exceeded",
                ));
            }
            self.inner.set_read_timeout(Some(remaining))?;
        }
        self.inner.read(buf)
    }
}

impl<S: Write> Write for PrefixedStream<S> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

trait CompanionIo: Read + Write {
    fn set_read_timeout(&self, dur: Option<Duration>) -> std::io::Result<()>;

    fn set_read_deadline(&self, deadline: Instant) -> std::io::Result<()> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "request deadline exceeded",
            ));
        }
        self.set_read_timeout(Some(remaining))
    }
}

impl CompanionIo for TcpStream {
    fn set_read_timeout(&self, dur: Option<Duration>) -> std::io::Result<()> {
        TcpStream::set_read_timeout(self, dur)
    }
}

impl CompanionIo for rustls::Stream<'_, ServerConnection, PrefixedStream<TcpStream>> {
    fn set_read_timeout(&self, dur: Option<Duration>) -> std::io::Result<()> {
        self.sock.inner.set_read_timeout(dur)
    }

    fn set_read_deadline(&self, deadline: Instant) -> std::io::Result<()> {
        self.sock.set_deadline(deadline);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "request deadline exceeded",
            ));
        }
        self.sock.inner.set_read_timeout(Some(remaining))
    }
}

struct ConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ConnectionGuard {
    fn try_acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut curr = active.load(Ordering::Acquire);
        loop {
            if curr >= max {
                return None;
            }
            match active.compare_exchange_weak(
                curr,
                curr + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Some(Self {
                        active: active.clone(),
                    });
                }
                Err(next) => curr = next,
            }
        }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

fn canonical_peer_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}

#[derive(Clone)]
pub struct PeerConnectionLimiter {
    limit: usize,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

pub struct PeerSlotGuard {
    ip: IpAddr,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl PeerConnectionLimiter {
    pub fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn try_acquire(&self, ip: IpAddr) -> Option<PeerSlotGuard> {
        let ip = canonical_peer_ip(ip);
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let count = map.entry(ip).or_insert(0);
        if *count >= self.limit {
            return None;
        }
        *count += 1;
        Some(PeerSlotGuard {
            ip,
            active: self.active.clone(),
        })
    }

    pub fn active_for(&self, ip: IpAddr) -> usize {
        let ip = canonical_peer_ip(ip);
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&ip)
            .copied()
            .unwrap_or(0)
    }
}

impl Drop for PeerSlotGuard {
    fn drop(&mut self) {
        let mut map = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = map.get_mut(&self.ip) {
            *count -= 1;
            if *count == 0 {
                map.remove(&self.ip);
            }
        }
    }
}

struct AliveGuard {
    alive: Arc<AtomicBool>,
}

impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

pub struct CompanionServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    active_connections: Arc<AtomicUsize>,
    state: Arc<RwLock<CompanionServerConfig>>,
    approvals: PendingApprovalQueue,
    display_refresher: DisplayRefresherCell,
    lock_state_probe: LockStateProbeCell,
    thread: Option<JoinHandle<()>>,
}

#[cfg(unix)]
fn bind_dual_stack_ipv6(port: u16) -> std::io::Result<TcpListener> {
    use std::os::unix::io::FromRawFd;
    unsafe {
        let fd = libc::socket(libc::AF_INET6, libc::SOCK_STREAM, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let reuse: libc::c_int = 1;
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_REUSEADDR,
            (&reuse as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        );
        let v6only: libc::c_int = 0;
        if libc::setsockopt(
            fd,
            libc::IPPROTO_IPV6,
            libc::IPV6_V6ONLY,
            (&v6only as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        ) != 0
        {
            let err = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        let mut addr: libc::sockaddr_in6 = std::mem::zeroed();
        addr.sin6_family = libc::AF_INET6 as libc::sa_family_t;
        addr.sin6_port = port.to_be();
        if libc::bind(
            fd,
            (&addr as *const libc::sockaddr_in6).cast(),
            std::mem::size_of::<libc::sockaddr_in6>() as libc::socklen_t,
        ) != 0
        {
            let err = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        if libc::listen(fd, 128) != 0 {
            let err = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(err);
        }
        Ok(TcpListener::from_raw_fd(fd))
    }
}

#[cfg(windows)]
fn bind_dual_stack_ipv6(port: u16) -> std::io::Result<TcpListener> {
    use std::os::windows::io::{FromRawSocket, RawSocket};
    #[repr(C)]
    struct SockAddrIn6 {
        sin6_family: u16,
        sin6_port: u16,
        sin6_flowinfo: u32,
        sin6_addr: [u8; 16],
        sin6_scope_id: u32,
    }
    #[link(name = "ws2_32")]
    extern "system" {
        fn socket(af: i32, sock_type: i32, protocol: i32) -> RawSocket;
        fn setsockopt(
            s: RawSocket,
            level: i32,
            optname: i32,
            optval: *const u8,
            optlen: i32,
        ) -> i32;
        fn bind(s: RawSocket, name: *const SockAddrIn6, namelen: i32) -> i32;
        fn listen(s: RawSocket, backlog: i32) -> i32;
        fn closesocket(s: RawSocket) -> i32;
    }
    const AF_INET6: i32 = 23;
    const SOCK_STREAM: i32 = 1;
    const IPPROTO_IPV6: i32 = 41;
    const IPV6_V6ONLY: i32 = 27;
    const INVALID_SOCKET: RawSocket = !0;

    // Ensure Winsock is initialized via std before calling raw ws2_32 functions.
    let _ = std::net::UdpSocket::bind("127.0.0.1:0");

    unsafe {
        let sock = socket(AF_INET6, SOCK_STREAM, 0);
        if sock == INVALID_SOCKET {
            return Err(std::io::Error::last_os_error());
        }
        let v6only: i32 = 0;
        if setsockopt(
            sock,
            IPPROTO_IPV6,
            IPV6_V6ONLY,
            (&v6only as *const i32).cast(),
            std::mem::size_of::<i32>() as i32,
        ) != 0
        {
            let err = std::io::Error::last_os_error();
            closesocket(sock);
            return Err(err);
        }
        let addr = SockAddrIn6 {
            sin6_family: AF_INET6 as u16,
            sin6_port: port.to_be(),
            sin6_flowinfo: 0,
            sin6_addr: [0u8; 16],
            sin6_scope_id: 0,
        };
        if bind(sock, &addr, std::mem::size_of::<SockAddrIn6>() as i32) != 0 {
            let err = std::io::Error::last_os_error();
            closesocket(sock);
            return Err(err);
        }
        if listen(sock, 128) != 0 {
            let err = std::io::Error::last_os_error();
            closesocket(sock);
            return Err(err);
        }
        Ok(TcpListener::from_raw_socket(sock))
    }
}

fn bind_companion_listener(bind_addr: SocketAddr) -> Result<TcpListener> {
    if bind_addr.is_ipv6() && bind_addr.ip().is_unspecified() {
        return match bind_dual_stack_ipv6(bind_addr.port()) {
            Ok(listener) => Ok(listener),
            Err(v6_err) => {
                let fallback =
                    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), bind_addr.port());
                TcpListener::bind(fallback).with_context(|| {
                    format!(
                        "bind Companion TCP server on {bind_addr} ({v6_err}) and IPv4 fallback {fallback}"
                    )
                })
            }
        };
    }
    TcpListener::bind(bind_addr)
        .with_context(|| format!("bind Companion TCP server on {bind_addr}"))
}

impl CompanionServer {
    pub fn start(bind_addr: SocketAddr, mut config: CompanionServerConfig) -> Result<Self> {
        let (cert_pem, key_pem) = match (&config.host_cert_pem, &config.host_key_pem) {
            (Some(c), Some(k)) => (c.clone(), k.clone()),
            _ => {
                let id = generate_host_tls_identity()?;
                if config.host_fingerprint.is_empty() {
                    config.host_fingerprint = id.fingerprint;
                }
                config.host_cert_pem = Some(id.cert_pem.clone());
                config.host_key_pem = Some(id.key_pem.clone());
                (id.cert_pem, id.key_pem)
            }
        };
        let tls_config = build_tls_server_config(&cert_pem, &key_pem)?;

        let listener = bind_companion_listener(bind_addr)?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let alive = Arc::new(AtomicBool::new(true));
        let alive_flag = alive.clone();
        let active_connections = Arc::new(AtomicUsize::new(0));
        let active_ref = active_connections.clone();
        let peer_limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);
        let lease_cell: LeaseCell = Arc::new(Mutex::new(None));
        let state = Arc::new(RwLock::new(config));
        let state_ref = state.clone();
        let approvals = PendingApprovalQueue::default();
        let approvals_ref = approvals.clone();
        let display_refresher: DisplayRefresherCell = Arc::new(RwLock::new(None));
        let refresher_ref = display_refresher.clone();
        let lock_state_probe: LockStateProbeCell = Arc::new(RwLock::new(None));
        let lock_probe_ref = lock_state_probe.clone();
        let unlock_controller: UnlockControllerCell =
            Arc::new(Mutex::new(AutoUnlockController::default()));

        let thread = thread::spawn(move || {
            let _alive_guard = AliveGuard { alive: alive_flag };
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        let Some(peer_guard) = peer_limiter.try_acquire(peer.ip()) else {
                            drop(stream);
                            continue;
                        };
                        let Some(conn_guard) =
                            ConnectionGuard::try_acquire(&active_ref, MAX_CONCURRENT_CONNECTIONS)
                        else {
                            drop(peer_guard);
                            drop(stream);
                            continue;
                        };
                        let st = state_ref.clone();
                        let tls = tls_config.clone();
                        let leases = lease_cell.clone();
                        let app_q = approvals_ref.clone();
                        let stop_conn = stop_flag.clone();
                        let refresher = refresher_ref.clone();
                        let lock_probe = lock_probe_ref.clone();
                        let unlock_ctrl = unlock_controller.clone();
                        if thread::Builder::new()
                            .name("companion-conn".to_string())
                            .spawn(move || {
                                let _peer_guard = peer_guard;
                                let _guard = conn_guard;
                                let _ = handle_connection(
                                    stream,
                                    peer,
                                    &st,
                                    &leases,
                                    &app_q,
                                    &stop_conn,
                                    &tls,
                                    &refresher,
                                    &lock_probe,
                                    &unlock_ctrl,
                                );
                            })
                            .is_err()
                        {
                            // peer_guard and conn_guard are dropped here if spawn fails.
                        }
                    }
                    Err(err) if err.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(err) if is_transient_accept_error(&err) => {
                        eprintln!("Companion accept transient error (retrying): {err}");
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(err) => {
                        eprintln!("Companion accept fatal error: {err}");
                        break;
                    }
                }
            }
        });

        Ok(Self {
            addr,
            stop,
            alive,
            active_connections,
            state,
            approvals,
            display_refresher,
            lock_state_probe,
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    pub fn active_connections(&self) -> usize {
        self.active_connections.load(Ordering::Acquire)
    }

    pub fn update_displays(&self, displays: Vec<LinuxDisplay>) {
        if let Ok(mut guard) = self.state.write() {
            guard.displays = displays;
        }
    }

    pub fn set_display_refresher(
        &self,
        refresher: impl Fn() -> Vec<LinuxDisplay> + Send + Sync + 'static,
    ) {
        if let Ok(mut guard) = self.display_refresher.write() {
            *guard = Some(Arc::new(refresher));
        }
    }

    pub fn set_lock_state_probe(&self, probe: impl Fn() -> bool + Send + Sync + 'static) {
        if let Ok(mut guard) = self.lock_state_probe.write() {
            *guard = Some(Arc::new(probe));
        }
    }

    pub fn set_paired_fingerprints(&self, fps: Vec<String>) {
        if let Ok(mut guard) = self.state.write() {
            guard.paired_fingerprints = fps
                .into_iter()
                .map(|fp| fp.trim().to_ascii_uppercase())
                .collect();
        }
    }

    pub fn selected_display_id(&self) -> Option<String> {
        self.state
            .read()
            .ok()
            .and_then(|guard| guard.selected_display_id.clone())
    }

    pub fn host_cert_pem(&self) -> Option<String> {
        self.state
            .read()
            .ok()
            .and_then(|guard| guard.host_cert_pem.clone())
    }

    pub fn pending_approvals(&self) -> Vec<PendingApprovalSummary> {
        self.approvals.list()
    }

    pub fn decide_approval(&self, id: &str, decision: ApprovalDecision) -> bool {
        self.approvals.decide(id, decision)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.approvals.notify_all_shutdown();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for CompanionServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Returns `true` if `peer` is loopback, RFC 1918 private, link-local, CGNAT/Tailscale,
/// or IPv6 ULA/link-local.
pub fn is_local(peer: SocketAddr) -> bool {
    match peer.ip() {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                is_local_v4(v4)
            } else {
                v6.is_loopback()
                    || (v6.segments()[0] & 0xfe00) == 0xfc00
                    || (v6.segments()[0] & 0xffc0) == 0xfe80
            }
        }
    }
}

fn is_local_v4(v4: Ipv4Addr) -> bool {
    if is_clash_fake_ipv4(v4) {
        return false;
    }
    let octets = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || (octets[0] == 100 && (64..=127).contains(&octets[1]))
}

pub fn is_paired_or_dev_loopback(
    peer: SocketAddr,
    authenticated_tls: bool,
    snapshot: &CompanionServerConfig,
) -> bool {
    authenticated_tls || (snapshot.allow_insecure_loopback && peer.ip().is_loopback())
}

/// Authorizes an HTTP route given the peer address, TLS authentication state, and config.
pub fn authorize_http_route(
    peer: SocketAddr,
    authenticated_tls: bool,
    method: &str,
    path: &str,
    snapshot: &CompanionServerConfig,
) -> std::result::Result<(), (u16, &'static str, &'static str)> {
    authorize_http_route_with_transport(peer, false, authenticated_tls, method, path, snapshot)
}

fn authorize_http_route_with_transport(
    peer: SocketAddr,
    is_tls: bool,
    authenticated_tls: bool,
    method: &str,
    path: &str,
    snapshot: &CompanionServerConfig,
) -> std::result::Result<(), (u16, &'static str, &'static str)> {
    match (method, path) {
        ("GET", "/v1/ssh") => {
            if authenticated_tls || (!is_tls && is_local(peer)) {
                Ok(())
            } else {
                Err((403, "Forbidden", "paired_tls_required"))
            }
        }
        ("GET", "/v1/approvals/pending") | ("POST", "/v1/approvals/decide") => {
            if !is_tls && canonical_peer_ip(peer.ip()).is_loopback() {
                Ok(())
            } else {
                Err((403, "Forbidden", "loopback_only"))
            }
        }
        ("GET", "/v1/displays")
        | ("POST", "/v1/displays/select")
        | ("POST", "/v1/displays/lease")
        | ("POST", "/v1/displays/input-status")
        | ("POST", "/v1/transfer/pair")
        | ("GET", "/v1/lock-state")
        | ("POST", "/piulink/auto-unlock")
        | ("POST", "/v1/ssh/authorize") => {
            if authenticated_tls || (!is_tls && is_paired_or_dev_loopback(peer, false, snapshot)) {
                Ok(())
            } else {
                Err((403, "Forbidden", "paired_tls_required"))
            }
        }
        _ => Ok(()),
    }
}

fn match_paired_client_cert(
    cert_der: &[u8],
    paired_fingerprints: &[String],
) -> Option<String> {
    let cert_fp = compute_cert_sha256_fingerprint(cert_der);
    let spki_fp = compute_spki_sha256_fingerprint(cert_der).ok();
    paired_fingerprints
        .iter()
        .find(|fp| {
            fp.eq_ignore_ascii_case(&cert_fp)
                || spki_fp
                    .as_deref()
                    .map(|spki| fp.eq_ignore_ascii_case(spki))
                    .unwrap_or(false)
        })
        .map(|fp| fp.to_ascii_uppercase())
}

fn refresh_displays_if_configured(
    state: &Arc<RwLock<CompanionServerConfig>>,
    refresher: &DisplayRefresherCell,
    fallback: &[LinuxDisplay],
) -> Vec<LinuxDisplay> {
    let cb = refresher.read().ok().and_then(|g| g.clone());
    let Some(cb) = cb else {
        return fallback.to_vec();
    };
    let fresh = cb();
    if let Ok(mut guard) = state.write() {
        guard.displays = fresh.clone();
    }
    fresh
}

#[allow(clippy::too_many_arguments)]
fn handle_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: &Arc<RwLock<CompanionServerConfig>>,
    leases: &LeaseCell,
    approvals: &PendingApprovalQueue,
    stop: &Arc<AtomicBool>,
    tls_config: &Arc<ServerConfig>,
    refresher: &DisplayRefresherCell,
    lock_probe: &LockStateProbeCell,
    unlock_ctrl: &UnlockControllerCell,
) -> std::io::Result<()> {
    let now = Instant::now();
    let deadline = now + REQUEST_DEADLINE;
    let preamble_deadline = now + PREAMBLE_DEADLINE;
    stream.set_nonblocking(false)?;
    set_remaining_read_timeout(&stream, preamble_deadline)?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;

    let mut first = [0u8; 1];
    stream.read_exact(&mut first)?;

    let snapshot = match state.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return Ok(()),
    };

    match first[0] {
        MARKER_DEVICE_ACCESS => {
            handle_device_access_v1(
                stream,
                peer,
                state,
                approvals,
                stop,
                Some(tls_config),
                deadline,
            )
            .map_err(std::io::Error::other)?;
        }
        MARKER_FINGERPRINT => {
            let bytes = snapshot.host_fingerprint.as_bytes();
            if bytes.len() == 64 {
                stream.write_all(bytes)?;
                stream.flush()?;
            }
        }
        MARKER_DISPLAY_INVENTORY => {
            if !is_paired_or_dev_loopback(peer, false, &snapshot) {
                let resp = serde_json::json!({ "error": "paired_tls_required" });
                write_http_json(
                    &mut stream,
                    403,
                    "Forbidden",
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                )?;
                return Ok(());
            }
            let displays = refresh_displays_if_configured(state, refresher, &snapshot.displays);
            let inv = build_companion_inventory(
                &displays,
                snapshot.selected_display_id.as_deref(),
            );
            let payload = serde_json::to_vec(&inv).unwrap_or_default();
            stream.write_all(&(payload.len() as u32).to_be_bytes())?;
            stream.write_all(&payload)?;
            stream.flush()?;
        }
        MARKER_TLS_CLIENT_HELLO => {
            handle_tls_connection(
                stream,
                first[0],
                peer,
                state,
                leases,
                approvals,
                tls_config,
                refresher,
                lock_probe,
                unlock_ctrl,
                preamble_deadline,
                deadline,
            )?;
        }
        b'G' | b'P' | b'H' | b'D' | b'O' => {
            handle_http_request_io(
                &mut stream,
                first[0],
                peer,
                false,
                None,
                state,
                leases,
                approvals,
                refresher,
                lock_probe,
                unlock_ctrl,
                preamble_deadline,
                deadline,
            )?;
        }
        _ => {}
    }
    Ok(())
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

/// Implements PiuLink Device Access v1 (Marker `0x01`) wire-compatible with
/// Windows Client (`apps/windows-client/rust-client/src/stream/access.rs`) and Android.
fn handle_device_access_v1(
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

#[allow(clippy::too_many_arguments)]
fn handle_tls_connection(
    stream: TcpStream,
    first_byte: u8,
    peer: SocketAddr,
    state: &Arc<RwLock<CompanionServerConfig>>,
    leases: &LeaseCell,
    approvals: &PendingApprovalQueue,
    tls_config: &Arc<ServerConfig>,
    refresher: &DisplayRefresherCell,
    lock_probe: &LockStateProbeCell,
    unlock_ctrl: &UnlockControllerCell,
    preamble_deadline: Instant,
    deadline: Instant,
) -> std::io::Result<()> {
    let mut prefixed = PrefixedStream::new(first_byte, stream, preamble_deadline);
    let mut conn = ServerConnection::new(tls_config.clone())
        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;

    while conn.is_handshaking() {
        prefixed.set_deadline(preamble_deadline);
        set_remaining_read_timeout(&prefixed.inner, preamble_deadline)?;
        conn.complete_io(&mut prefixed)?;
    }

    let snapshot = match state.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return Ok(()),
    };

    let owner = conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .and_then(|cert| match_paired_client_cert(cert.as_ref(), &snapshot.paired_fingerprints));

    let mut tls_stream = rustls::Stream::new(&mut conn, &mut prefixed);
    set_remaining_read_timeout(&tls_stream, preamble_deadline)?;

    let mut inner_first = [0u8; 1];
    if let Err(err) = tls_stream.read_exact(&mut inner_first) {
        if matches!(err.kind(), ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset) {
            return Ok(());
        }
        return Err(err);
    }

    match inner_first[0] {
        MARKER_FINGERPRINT => {
            let bytes = snapshot.host_fingerprint.as_bytes();
            if bytes.len() == 64 {
                tls_stream.write_all(bytes)?;
                tls_stream.flush()?;
            }
        }
        MARKER_DISPLAY_INVENTORY => {
            if owner.is_none() {
                let resp = serde_json::json!({ "error": "paired_tls_required" });
                write_http_json(
                    &mut tls_stream,
                    403,
                    "Forbidden",
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                )?;
                return Ok(());
            }
            let displays = refresh_displays_if_configured(state, refresher, &snapshot.displays);
            let inv = build_companion_inventory(
                &displays,
                snapshot.selected_display_id.as_deref(),
            );
            let payload = serde_json::to_vec(&inv).unwrap_or_default();
            tls_stream.write_all(&(payload.len() as u32).to_be_bytes())?;
            tls_stream.write_all(&payload)?;
            tls_stream.flush()?;
        }
        b'G' | b'P' | b'H' | b'D' | b'O' => {
            handle_http_request_io(
                &mut tls_stream,
                inner_first[0],
                peer,
                true,
                owner.as_deref(),
                state,
                leases,
                approvals,
                refresher,
                lock_probe,
                unlock_ctrl,
                preamble_deadline,
                deadline,
            )?;
        }
        _ => {}
    }

    let _ = tls_stream.conn.send_close_notify();
    let _ = tls_stream.flush();
    Ok(())
}

fn set_remaining_read_timeout<S: CompanionIo>(
    stream: &S,
    deadline: Instant,
) -> std::io::Result<()> {
    stream.set_read_deadline(deadline)
}

fn read_headers_with_deadline<S: CompanionIo>(
    reader: &mut BufReader<&mut S>,
    first_byte: u8,
    deadline: Instant,
) -> std::result::Result<Vec<u8>, (u16, &'static str, &'static str)> {
    let mut header_bytes = Vec::with_capacity(512);
    header_bytes.push(first_byte);

    loop {
        if let Some(pos) = find_header_end(&header_bytes) {
            header_bytes.truncate(pos);
            return Ok(header_bytes);
        }
        if header_bytes.len() >= MAX_HEADER_BYTES {
            return Err((431, "Request Header Fields Too Large", "headers_too_large"));
        }
        if set_remaining_read_timeout(*reader.get_ref(), deadline).is_err() {
            return Err((408, "Request Timeout", "request_timeout"));
        }
        let buf = match reader.fill_buf() {
            Ok([]) => {
                return Err((400, "Bad Request", "malformed_request"));
            }
            Ok(b) => b,
            Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err((408, "Request Timeout", "request_timeout"));
            }
            Err(_) => {
                return Err((400, "Bad Request", "malformed_request"));
            }
        };

        let mut consumed = 0;
        let mut found_end = false;
        for &byte in buf {
            header_bytes.push(byte);
            consumed += 1;
            if header_bytes.ends_with(b"\r\n\r\n") {
                found_end = true;
                break;
            }
            if header_bytes.len() >= MAX_HEADER_BYTES {
                reader.consume(consumed);
                return Err((431, "Request Header Fields Too Large", "headers_too_large"));
            }
        }
        reader.consume(consumed);
        if found_end {
            return Ok(header_bytes);
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| i + 4)
}

fn read_body_with_deadline<S: CompanionIo>(
    reader: &mut BufReader<&mut S>,
    len: usize,
    deadline: Instant,
) -> std::result::Result<Vec<u8>, (u16, &'static str, &'static str)> {
    let mut body = vec![0u8; len];
    let mut offset = 0;
    while offset < len {
        if set_remaining_read_timeout(*reader.get_ref(), deadline).is_err() {
            return Err((408, "Request Timeout", "request_timeout"));
        }
        match reader.read(&mut body[offset..]) {
            Ok(0) => return Err((400, "Bad Request", "truncated_body")),
            Ok(n) => offset += n,
            Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err((408, "Request Timeout", "request_timeout"));
            }
            Err(_) => return Err((400, "Bad Request", "malformed_body")),
        }
    }
    Ok(body)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SshAuthorizeBody {
    #[serde(alias = "key")]
    public_key: String,
    #[serde(default)]
    device: Option<String>,
}

pub fn handle_http_request(
    stream: &mut TcpStream,
    first_byte: u8,
    peer: SocketAddr,
    authenticated_tls: bool,
    snapshot: &CompanionServerConfig,
    deadline: Instant,
) -> std::io::Result<()> {
    let state = Arc::new(RwLock::new(snapshot.clone()));
    let owner = if authenticated_tls {
        Some("authenticated-tls")
    } else {
        None
    };
    let leases: LeaseCell = Arc::new(Mutex::new(None));
    let approvals = PendingApprovalQueue::default();
    let refresher: DisplayRefresherCell = Arc::new(RwLock::new(None));
    let lock_probe: LockStateProbeCell = Arc::new(RwLock::new(None));
    let unlock_ctrl: UnlockControllerCell =
        Arc::new(Mutex::new(AutoUnlockController::default()));
    handle_http_request_io(
        stream,
        first_byte,
        peer,
        authenticated_tls,
        owner,
        &state,
        &leases,
        &approvals,
        &refresher,
        &lock_probe,
        &unlock_ctrl,
        deadline,
        deadline,
    )
}

#[allow(clippy::too_many_arguments)]
fn handle_http_request_io<S: CompanionIo>(
    stream: &mut S,
    first_byte: u8,
    peer: SocketAddr,
    is_tls: bool,
    owner: Option<&str>,
    state: &Arc<RwLock<CompanionServerConfig>>,
    leases: &LeaseCell,
    approvals: &PendingApprovalQueue,
    refresher: &DisplayRefresherCell,
    lock_probe: &LockStateProbeCell,
    unlock_ctrl: &UnlockControllerCell,
    header_deadline: Instant,
    deadline: Instant,
) -> std::io::Result<()> {
    let authenticated_tls = owner.is_some();
    let mut reader = BufReader::new(stream);
    let header_bytes = match read_headers_with_deadline(&mut reader, first_byte, header_deadline) {
        Ok(bytes) => bytes,
        Err((status, reason, code)) => {
            let resp = serde_json::json!({ "error": code });
            return write_http_json(
                reader.into_inner(),
                status,
                reason,
                &serde_json::to_vec(&resp).unwrap_or_default(),
            );
        }
    };

    let Ok(header_text) = std::str::from_utf8(&header_bytes) else {
        let resp = serde_json::json!({ "error": "invalid_utf8_headers" });
        return write_http_json(
            reader.into_inner(),
            400,
            "Bad Request",
            &serde_json::to_vec(&resp).unwrap_or_default(),
        );
    };

    let header_block = header_text.strip_suffix("\r\n\r\n").unwrap_or(header_text);
    let mut lines = header_block.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let req_parts: Vec<&str> = request_line.split_whitespace().collect();
    if req_parts.len() != 3 || !req_parts[2].starts_with("HTTP/1.") {
        let resp = serde_json::json!({ "error": "malformed_request_line" });
        return write_http_json(
            reader.into_inner(),
            400,
            "Bad Request",
            &serde_json::to_vec(&resp).unwrap_or_default(),
        );
    }
    let method = req_parts[0];
    let path = req_parts[1];

    let mut content_length: Option<usize> = None;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            let resp = serde_json::json!({ "error": "malformed_header" });
            return write_http_json(
                reader.into_inner(),
                400,
                "Bad Request",
                &serde_json::to_vec(&resp).unwrap_or_default(),
            );
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("Transfer-Encoding") {
            let resp = serde_json::json!({ "error": "transfer_encoding_not_supported" });
            return write_http_json(
                reader.into_inner(),
                400,
                "Bad Request",
                &serde_json::to_vec(&resp).unwrap_or_default(),
            );
        }
        if key.eq_ignore_ascii_case("Content-Length") {
            if content_length.is_some() {
                let resp = serde_json::json!({ "error": "duplicate_content_length" });
                return write_http_json(
                    reader.into_inner(),
                    400,
                    "Bad Request",
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                );
            }
            if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                let resp = serde_json::json!({ "error": "invalid_content_length" });
                return write_http_json(
                    reader.into_inner(),
                    400,
                    "Bad Request",
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                );
            }
            let parsed = match val.parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    let resp = serde_json::json!({ "error": "invalid_content_length" });
                    return write_http_json(
                        reader.into_inner(),
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap_or_default(),
                    );
                }
            };
            if parsed > MAX_BODY_BYTES {
                let resp = serde_json::json!({ "error": "payload_too_large" });
                return write_http_json(
                    reader.into_inner(),
                    413,
                    "Payload Too Large",
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                );
            }
            content_length = Some(parsed);
        }
    }

    let snapshot = match state.read() {
        Ok(guard) => guard.clone(),
        Err(_) => return Ok(()),
    };

    if let Err((status, reason, code)) = authorize_http_route_with_transport(
        peer,
        is_tls,
        authenticated_tls,
        method,
        path,
        &snapshot,
    ) {
        let resp = serde_json::json!({ "error": code });
        return write_http_json(
            reader.into_inner(),
            status,
            reason,
            &serde_json::to_vec(&resp).unwrap_or_default(),
        );
    }

    let body_len = content_length.unwrap_or(0);
    let body = if body_len > 0 {
        match read_body_with_deadline(&mut reader, body_len, deadline) {
            Ok(b) => b,
            Err((status, reason, code)) => {
                let resp = serde_json::json!({ "error": code });
                return write_http_json(
                    reader.into_inner(),
                    status,
                    reason,
                    &serde_json::to_vec(&resp).unwrap_or_default(),
                );
            }
        }
    } else {
        Vec::new()
    };

    let stream = reader.into_inner();
    match (method, path) {
        ("GET", "/v1/approvals/pending") => {
            let pending = approvals.list();
            let resp = serde_json::json!({ "pending": pending });
            write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
        }
        ("POST", "/v1/approvals/decide") => {
            match serde_json::from_slice::<serde_json::Value>(&body) {
                Ok(val) => {
                    let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                    let raw_dec = val
                        .get("decision")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let parsed_dec = match raw_dec {
                        "allowOnce" | "allow_once" | "allow" => Some(ApprovalDecision::AllowOnce),
                        "deny" | "reject" => Some(ApprovalDecision::Deny),
                        _ => None,
                    };
                    if id.is_empty() || parsed_dec.is_none() {
                        let resp = serde_json::json!({
                            "error": "invalid_approval_decision",
                            "allowed": ["allowOnce", "deny"]
                        });
                        write_http_json(
                            stream,
                            400,
                            "Bad Request",
                            &serde_json::to_vec(&resp).unwrap(),
                        )?;
                    } else {
                        let resolved = approvals.decide(id, parsed_dec.unwrap());
                        let resp = serde_json::json!({
                            "ok": true,
                            "resolved": resolved,
                            "id": id,
                            "decision": raw_dec
                        });
                        write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
                    }
                }
                Err(_) => {
                    let resp = serde_json::json!({ "error": "invalid_request" });
                    write_http_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
            }
        }
        ("GET", "/v1/displays") => {
            let displays = refresh_displays_if_configured(state, refresher, &snapshot.displays);
            let inv = build_companion_inventory(
                &displays,
                snapshot.selected_display_id.as_deref(),
            );
            let payload = serde_json::to_vec(&inv).unwrap_or_default();
            write_http_json(stream, 200, "OK", &payload)?;
        }
        ("POST", "/v1/displays/select") => {
            let parsed: Result<DisplaySelectionRequest, _> = serde_json::from_slice(&body);
            match parsed {
                Ok(sel) => {
                    let displays =
                        refresh_displays_if_configured(state, refresher, &snapshot.displays);
                    let target = displays
                        .iter()
                        .find(|d| {
                            sel.device_id
                                .as_deref()
                                .map(|id| d.device_id == id)
                                .unwrap_or(d.is_primary)
                        })
                        .or_else(|| displays.first())
                        .cloned();
                    match target {
                        Some(disp) if validate_selection(&disp, &sel).is_ok() => {
                            let req_request_id = serde_json::from_slice::<serde_json::Value>(&body)
                                .ok()
                                .and_then(|v| {
                                    v.get("requestId")
                                        .or_else(|| v.get("request_id"))
                                        .and_then(|id| id.as_str())
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string)
                                });
                            let mut journal_written = false;
                            let mut conflict = false;
                            let mut acquired_lease: Option<ActiveDisplayLease> = None;
                            if let Some(caller) = owner {
                                match acquire_display_lease(
                                    leases,
                                    caller,
                                    req_request_id.as_deref(),
                                    Instant::now(),
                                ) {
                                    Some(lease) => acquired_lease = Some(lease),
                                    None => conflict = true,
                                }
                            }
                            if !conflict {
                                if let Ok(mut guard) = state.write() {
                                    let prev_displays = guard.displays.clone();
                                    guard.selected_display_id = Some(disp.device_id.clone());
                                    if let Some(ref journal_path) = guard.display_journal_path {
                                        let journal =
                                            DisplayRestoreJournal::new(journal_path.clone());
                                        if journal
                                            .begin_session(disp.backend, prev_displays)
                                            .is_ok()
                                        {
                                            journal_written = true;
                                        }
                                    }
                                }
                            }
                            if conflict {
                                let resp = serde_json::json!({ "error": "stream_active" });
                                write_http_json(
                                    stream,
                                    409,
                                    "Conflict",
                                    &serde_json::to_vec(&resp).unwrap(),
                                )?;
                            } else {
                                let mut resp = serde_json::json!({
                                    "status": "ready",
                                    "selectedDeviceId": disp.device_id,
                                    "journalWritten": journal_written,
                                });
                                if let Some(lease) = acquired_lease {
                                    resp["leaseId"] = serde_json::Value::String(lease.lease_id);
                                    resp["leaseGeneration"] =
                                        serde_json::Value::Number(lease.generation.into());
                                    if let Some(req_id) = lease.request_id {
                                        resp["requestId"] = serde_json::Value::String(req_id);
                                    }
                                }
                                write_http_json(
                                    stream,
                                    200,
                                    "OK",
                                    &serde_json::to_vec(&resp).unwrap(),
                                )?;
                            }
                        }
                        Some(_) => {
                            let resp = serde_json::json!({ "error": "display_mode_unavailable" });
                            write_http_json(
                                stream,
                                409,
                                "Conflict",
                                &serde_json::to_vec(&resp).unwrap(),
                            )?;
                        }
                        None => {
                            let resp = serde_json::json!({ "error": "display_unavailable" });
                            write_http_json(
                                stream,
                                503,
                                "Service Unavailable",
                                &serde_json::to_vec(&resp).unwrap(),
                            )?;
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::json!({ "error": "invalid_request" });
                    write_http_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
            }
        }
        ("POST", "/v1/displays/lease") => {
            let mut released: Option<bool> = None;
            let mut renewed: Option<bool> = None;
            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&body) {
                if let Some(caller) = owner {
                    let req_lease_id = val
                        .get("leaseId")
                        .or_else(|| val.get("lease_id"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let req_generation = val
                        .get("leaseGeneration")
                        .or_else(|| val.get("generation"))
                        .and_then(|v| v.as_u64());
                    let req_request_id = val
                        .get("requestId")
                        .or_else(|| val.get("request_id"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let now = Instant::now();
                    match val.get("action").and_then(|v| v.as_str()) {
                        Some("release") | Some("abort") => {
                            released = Some(release_display_lease(
                                leases,
                                caller,
                                req_lease_id,
                                req_generation,
                                req_request_id,
                                now,
                            ));
                        }
                        Some("keepalive") | Some("renew") => {
                            renewed = Some(renew_display_lease(
                                leases,
                                caller,
                                req_lease_id,
                                req_generation,
                                req_request_id,
                                now,
                            ));
                        }
                        _ => {}
                    }
                }
            }
            let mut resp = serde_json::json!({ "status": "accepted" });
            if let Some(did_release) = released {
                resp["released"] = serde_json::Value::Bool(did_release);
            }
            if let Some(did_renew) = renewed {
                resp["renewed"] = serde_json::Value::Bool(did_renew);
            }
            write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
        }
        ("GET", "/v1/lock-state") => {
            let locked = probe_lock_state(lock_probe);
            let resp = serde_json::json!({ "locked": locked });
            write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
        }
        ("POST", "/piulink/auto-unlock") => {
            const MAX_UNLOCK_BODY: usize = 1024;
            let mut body_copy = body;
            if body_copy.is_empty() || body_copy.len() > MAX_UNLOCK_BODY {
                body_copy.zeroize();
                let resp = serde_json::json!({ "status": "invalid" });
                write_http_json(stream, 400, "Bad Request", &serde_json::to_vec(&resp).unwrap())?;
            } else {
                let credential = serde_json::from_slice::<serde_json::Value>(&body_copy)
                    .ok()
                    .and_then(|v| v.get("credential").and_then(|c| c.as_str()).map(str::to_string));
                body_copy.zeroize();
                match credential {
                    Some(mut cred) if is_valid_credential(&cred) => {
                        let locked = probe_lock_state(lock_probe);
                        let status = trigger_unlock(unlock_ctrl, &cred, Some(locked));
                        cred.zeroize();
                        let resp = serde_json::json!({ "status": status.as_str() });
                        write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
                    }
                    other => {
                        if let Some(mut cred) = other {
                            cred.zeroize();
                        }
                        let resp = serde_json::json!({ "status": "invalid" });
                        write_http_json(
                            stream,
                            400,
                            "Bad Request",
                            &serde_json::to_vec(&resp).unwrap(),
                        )?;
                    }
                }
            }
        }
        ("POST", "/v1/transfer/pair") => {
            let parsed = serde_json::from_slice::<serde_json::Value>(&body);
            match parsed {
                Ok(val) => {
                    let transport = val.get("transport").and_then(|v| v.as_str()).unwrap_or("");
                    if transport != "tls-v2" {
                        let resp = serde_json::json!({ "error": "transfer_update_required" });
                        write_http_json(
                            stream,
                            409,
                            "Conflict",
                            &serde_json::to_vec(&resp).unwrap(),
                        )?;
                    } else {
                        let device_id =
                            val.get("deviceId").and_then(|v| v.as_str()).unwrap_or("").trim();
                        let device_name = val
                            .get("deviceName")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim();
                        let valid_id = (8..=128).contains(&device_id.len())
                            && device_id
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
                        let valid_name = (1..=80).contains(&device_name.len())
                            && !device_name.chars().any(|c| c.is_control());
                        if !valid_id || !valid_name {
                            let resp = serde_json::json!({ "error": "invalid_request" });
                            write_http_json(
                                stream,
                                400,
                                "Bad Request",
                                &serde_json::to_vec(&resp).unwrap(),
                            )?;
                        } else {
                            let token = pair_transfer_peer(
                                snapshot.host_state_path.as_deref(),
                                owner.unwrap_or(device_id),
                                device_id,
                                device_name,
                                canonical_peer_ip(peer.ip()),
                            );
                            let resp = serde_json::json!({
                                "status": "ready",
                                "token": token,
                                "port": FILE_TRANSFER_PORT,
                            });
                            write_http_json(
                                stream,
                                200,
                                "OK",
                                &serde_json::to_vec(&resp).unwrap(),
                            )?;
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::json!({ "error": "invalid_request" });
                    write_http_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
            }
        }
        ("POST", "/v1/displays/input-status") => {
            let parsed = serde_json::from_slice::<serde_json::Value>(&body);
            match parsed {
                Ok(val)
                    if val.get("action").and_then(|v| v.as_str())
                        == Some("virtualMicrophoneUse")
                        && val
                            .get("sessionId")
                            .and_then(|v| v.as_str())
                            .and_then(|s| Uuid::parse_str(s).ok())
                            .is_some() =>
                {
                    let status = snapshot
                        .microphone_state_path
                        .as_ref()
                        .and_then(|p| MicrophoneManager::open(p.clone()).ok())
                        .map(|mgr| mgr.query_live_status())
                        .unwrap_or_else(|| {
                            MicrophoneManager::open(PathBuf::from("microphone-state.json"))
                                .map(|mgr| mgr.query_live_status())
                                .unwrap_or(crate::microphone::MicrophoneStatus {
                                    supported: false,
                                    in_use: false,
                                    sink: crate::microphone::DEFAULT_MIC_SINK.to_string(),
                                    source: crate::microphone::DEFAULT_MIC_SOURCE.to_string(),
                                })
                        });
                    let resp = serde_json::json!({
                        "supported": status.supported,
                        "active": status.in_use,
                    });
                    write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
                }
                Ok(_) => {
                    let resp = serde_json::json!({ "error": "feature_unavailable" });
                    write_http_json(
                        stream,
                        501,
                        "Not Implemented",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
                Err(_) => {
                    let resp = serde_json::json!({ "error": "invalid_request" });
                    write_http_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
            }
        }
        ("GET", "/v1/ssh") => {
            let resp = serde_json::json!({
                "username": snapshot.username,
                "port": snapshot.ssh_port,
                "platform": "linux"
            });
            write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
        }
        ("POST", "/v1/ssh/authorize") => {
            let parsed: Result<SshAuthorizeBody, _> = serde_json::from_slice(&body);
            match parsed {
                Ok(req_body) => {
                    let device_name = req_body
                        .device
                        .as_deref()
                        .filter(|d| !d.trim().is_empty())
                        .or(owner)
                        .unwrap_or("paired-client");
                    if let (Some(pending_path), Some(auth_keys_path)) = (
                        snapshot.ssh_pending_path.as_ref(),
                        snapshot.ssh_authorized_keys_path.as_ref(),
                    ) {
                        let mgr = SshApprovalManager::new(
                            pending_path.clone(),
                            auth_keys_path.clone(),
                        );
                        match mgr.create_request(
                            &req_body.public_key,
                            device_name,
                            &peer.ip().to_string(),
                        ) {
                            Ok(pending) => {
                                let resp = serde_json::json!({
                                    "status": "pending",
                                    "id": pending.id,
                                    "fingerprint": pending.fingerprint,
                                    "expiresAtEpochSecs": pending.expires_at_epoch_secs,
                                });
                                write_http_json(
                                    stream,
                                    200,
                                    "OK",
                                    &serde_json::to_vec(&resp).unwrap(),
                                )?;
                            }
                            Err(_) => {
                                let resp = serde_json::json!({ "error": "invalid_ssh_key" });
                                write_http_json(
                                    stream,
                                    400,
                                    "Bad Request",
                                    &serde_json::to_vec(&resp).unwrap(),
                                )?;
                            }
                        }
                    } else {
                        match compute_openssh_fingerprint(&req_body.public_key) {
                            Ok(fp) => {
                                let resp = serde_json::json!({
                                    "status": "pending",
                                    "fingerprint": fp,
                                });
                                write_http_json(
                                    stream,
                                    200,
                                    "OK",
                                    &serde_json::to_vec(&resp).unwrap(),
                                )?;
                            }
                            Err(_) => {
                                let resp = serde_json::json!({ "error": "invalid_ssh_key" });
                                write_http_json(
                                    stream,
                                    400,
                                    "Bad Request",
                                    &serde_json::to_vec(&resp).unwrap(),
                                )?;
                            }
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::json!({ "error": "invalid_request" });
                    write_http_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
            }
        }
        _ => {
            let resp = serde_json::json!({ "error": "not_found" });
            write_http_json(
                stream,
                404,
                "Not Found",
                &serde_json::to_vec(&resp).unwrap(),
            )?;
        }
    }
    Ok(())
}

fn probe_lock_state(lock_probe: &LockStateProbeCell) -> bool {
    if let Some(cb) = lock_probe.read().ok().and_then(|g| g.clone()) {
        return cb();
    }
    is_screen_locked()
}

fn pair_transfer_peer(
    host_state_path: Option<&std::path::Path>,
    owner_fingerprint: &str,
    device_id: &str,
    device_name: &str,
    peer_ip: IpAddr,
) -> String {
    let mut raw_token = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut raw_token);
    let fresh_token = BASE64_STANDARD.encode(raw_token);
    let peer_addr = peer_ip.to_string();

    let Some(path) = host_state_path else {
        return fresh_token;
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return fresh_token;
    };
    let Ok(mut data) = serde_json::from_str::<HostStateData>(&raw) else {
        return fresh_token;
    };

    let fp_upper = owner_fingerprint.trim().to_ascii_uppercase();
    let token = if let Some(existing) = data
        .devices
        .iter_mut()
        .find(|d| d.fingerprint.eq_ignore_ascii_case(&fp_upper))
    {
        let tok = existing
            .transfer_token
            .clone()
            .filter(|t| t.len() >= 32)
            .unwrap_or_else(|| fresh_token.clone());
        existing.uuid = device_id.to_string();
        existing.name = device_name.to_string();
        existing.transfer_token = Some(tok.clone());
        if !existing.addresses.iter().any(|a| a == &peer_addr) {
            existing.addresses.insert(0, peer_addr);
            existing.addresses.truncate(8);
        }
        tok
    } else {
        data.devices.push(PairedDevice {
            uuid: device_id.to_string(),
            name: device_name.to_string(),
            fingerprint: fp_upper,
            access_key_fingerprint: None,
            trusted: false,
            addresses: vec![peer_addr],
            transfer_token: Some(fresh_token.clone()),
        });
        fresh_token
    };

    if let Ok(bytes) = serde_json::to_vec_pretty(&data) {
        let _ = crate::host_state::write_atomic_private(path, &bytes);
    }
    token
}

fn write_http_json<W: Write>(
    stream: &mut W,
    status: u16,
    reason: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::DisplayBackend;
    use piulink_client_app::{DisplayBounds, DisplayMode};

    #[test]
    fn tls_slowloris_one_byte_drip_times_out_at_preamble_deadline() {
        let id = generate_host_tls_identity().unwrap();
        let tls_config = build_tls_server_config(&id.cert_pem, &id.key_pem).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let client = thread::spawn(move || {
            let mut sock = TcpStream::connect(addr).unwrap();
            // Send 5-byte TLS ClientHello header claiming a 16 KiB record (0x4000 bytes),
            // then drip 1 byte every 80ms so per-syscall SO_RCVTIMEO would never fire if
            // PrefixedStream did not enforce the cumulative deadline.
            let _ = sock.write_all(&[0x16, 0x03, 0x01, 0x40, 0x00]);
            for _ in 0..20 {
                thread::sleep(Duration::from_millis(80));
                if sock.write_all(&[0x00]).is_err() {
                    break;
                }
            }
        });

        let (mut server_stream, peer) = listener.accept().unwrap();
        let mut first = [0u8; 1];
        server_stream.read_exact(&mut first).unwrap();
        assert_eq!(first[0], MARKER_TLS_CLIENT_HELLO);

        let state = Arc::new(RwLock::new(CompanionServerConfig::default()));
        let leases: LeaseCell = Arc::new(Mutex::new(None));
        let approvals = PendingApprovalQueue::default();
        let refresher: DisplayRefresherCell = Arc::new(RwLock::new(None));
        let lock_probe: LockStateProbeCell = Arc::new(RwLock::new(None));
        let unlock_ctrl: UnlockControllerCell =
            Arc::new(Mutex::new(AutoUnlockController::default()));
        let started = Instant::now();
        let preamble_deadline = started + Duration::from_millis(350);
        let req_deadline = started + Duration::from_secs(5);

        let err = handle_tls_connection(
            server_stream,
            first[0],
            peer,
            &state,
            &leases,
            &approvals,
            &tls_config,
            &refresher,
            &lock_probe,
            &unlock_ctrl,
            preamble_deadline,
            req_deadline,
        )
        .unwrap_err();
        let elapsed = started.elapsed();
        assert!(
            matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock),
            "expected TimedOut/WouldBlock, got {err:?}"
        );
        assert!(
            elapsed < Duration::from_millis(1200),
            "Slowloris dripper bypassed preamble deadline: elapsed={elapsed:?}"
        );

        let _ = client.join();
    }

    #[test]
    fn display_refresher_updates_inventory_dynamically() {
        let mut server = CompanionServer::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            CompanionServerConfig {
                host_fingerprint: "A".repeat(64),
                ssh_port: 22,
                username: "tester".to_string(),
                allow_insecure_loopback: true,
                ..Default::default()
            },
        )
        .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = calls.clone();
        server.set_display_refresher(move || {
            let n = calls_ref.fetch_add(1, Ordering::SeqCst);
            vec![LinuxDisplay {
                capture_index: 0,
                capture_output: format!("DP-{n}"),
                device_id: format!("DP-{n}"),
                name: format!("Monitor {n}"),
                connector: format!("DP-{n}"),
                backend: DisplayBackend::X11,
                is_primary: true,
                is_virtual: false,
                width: 1920,
                height: 1080,
                refresh_rate: 60,
                bounds: DisplayBounds {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
                modes: vec![DisplayMode {
                    width: 1920,
                    height: 1080,
                    fps: 60,
                }],
            }]
        });

        let fetch = |addr: SocketAddr| -> String {
            let mut s = TcpStream::connect(addr).unwrap();
            s.write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            let mut resp = String::new();
            s.read_to_string(&mut resp).unwrap();
            resp
        };

        let first = fetch(server.local_addr());
        let second = fetch(server.local_addr());
        assert!(first.contains("\"DP-0\""), "first={first}");
        assert!(second.contains("\"DP-1\""), "second={second}");
        server.stop();
    }

    #[test]
    fn dual_stack_ipv6_listener_accepts_ipv4_loopback_client() {
        let fp = "B".repeat(64);
        let mut server = CompanionServer::start(
            SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0),
            CompanionServerConfig {
                host_fingerprint: fp.clone(),
                ssh_port: 22,
                username: "tester".to_string(),
                ..Default::default()
            },
        )
        .unwrap();
        let port = server.local_addr().port();

        let mut v4_client =
            TcpStream::connect(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)).unwrap();
        v4_client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        v4_client.write_all(&[MARKER_FINGERPRINT]).unwrap();
        let mut reply = [0u8; 64];
        v4_client.read_exact(&mut reply).unwrap();
        assert_eq!(std::str::from_utf8(&reply).unwrap(), fp);

        server.stop();
    }

    #[test]
    fn stale_session_release_never_clears_newer_display_lease() {
        let leases: LeaseCell = Arc::new(Mutex::new(None));
        let now = Instant::now();

        let lease1 = acquire_display_lease(&leases, "owner-a", None, now).expect("lease 1");
        let lease2 =
            acquire_display_lease(&leases, "owner-a", None, now + Duration::from_secs(1))
                .expect("lease 2 supersedes lease 1");
        assert_ne!(lease1.lease_id, lease2.lease_id);
        assert!(lease2.generation > lease1.generation);

        // Old session releasing by its stale lease_id must NOT release the newer active lease.
        assert!(!release_display_lease(
            &leases,
            "owner-a",
            Some(&lease1.lease_id),
            None,
            None,
            now + Duration::from_secs(2),
        ));
        // Old session releasing by its stale generation must NOT release the newer active lease.
        assert!(!release_display_lease(
            &leases,
            "owner-a",
            None,
            Some(lease1.generation),
            None,
            now + Duration::from_secs(2),
        ));
        // Old session renewing by its stale lease_id must NOT match the newer lease.
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            Some(&lease1.lease_id),
            None,
            None,
            now + Duration::from_secs(2),
        ));
        // Newer lease is still active, so another owner is blocked.
        assert!(acquire_display_lease(&leases, "owner-b", None, now + Duration::from_secs(2)).is_none());

        // Different owner with lease2's id still cannot release owner-a's lease.
        assert!(!release_display_lease(
            &leases,
            "owner-b",
            Some(&lease2.lease_id),
            Some(lease2.generation),
            None,
            now + Duration::from_secs(2),
        ));

        // Active session releasing with matching lease_id & generation clears the lease.
        assert!(release_display_lease(
            &leases,
            "owner-a",
            Some(&lease2.lease_id),
            Some(lease2.generation),
            None,
            now + Duration::from_secs(2),
        ));
        assert!(acquire_display_lease(&leases, "owner-b", None, now + Duration::from_secs(3)).is_some());
    }

    #[test]
    fn legacy_request_id_only_renew_and_release_are_scoped_to_matching_lease() {
        let leases: LeaseCell = Arc::new(Mutex::new(None));
        let t0 = Instant::now();

        let lease1 = acquire_display_lease(&leases, "owner-a", Some("req-1"), t0)
            .expect("acquire with legacy requestId");
        assert_eq!(lease1.request_id.as_deref(), Some("req-1"));

        // Matching legacy requestId-only renew succeeds before expiry.
        let t1 = t0 + Duration::from_secs(10);
        assert!(renew_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            Some("req-1"),
            t1,
        ));
        // Non-matching requestId cannot renew or release.
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            Some("req-other"),
            t1 + Duration::from_secs(1),
        ));
        assert!(!release_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            Some("req-other"),
            t1 + Duration::from_secs(1),
        ));

        // Same owner supersedes with req-2; stale req-1 must NOT release or renew req-2.
        let lease2 = acquire_display_lease(&leases, "owner-a", Some("req-2"), t1 + Duration::from_secs(2))
            .expect("supersede with req-2");
        assert_eq!(lease2.request_id.as_deref(), Some("req-2"));
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            Some("req-1"),
            t1 + Duration::from_secs(3),
        ));
        assert!(!release_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            Some("req-1"),
            t1 + Duration::from_secs(3),
        ));

        // Active req-2 release clears the lease.
        assert!(release_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            Some("req-2"),
            t1 + Duration::from_secs(4),
        ));
        assert!(acquire_display_lease(&leases, "owner-b", Some("req-3"), t1 + Duration::from_secs(5)).is_some());
    }

    #[test]
    fn post_expiry_renewal_is_rejected_and_cannot_hijack_newer_session_or_owner() {
        let leases: LeaseCell = Arc::new(Mutex::new(None));
        let t0 = Instant::now();

        let lease1 = acquire_display_lease(&leases, "owner-a", Some("req-expired"), t0)
            .expect("acquire lease 1");
        let after_expiry = t0 + DISPLAY_LEASE_TTL + Duration::from_secs(1);

        // Renewing an already-expired lease fails and clears it instead of resurrecting it.
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            Some(&lease1.lease_id),
            Some(lease1.generation),
            Some("req-expired"),
            after_expiry,
        ));
        assert!(leases.lock().unwrap().is_none());

        // Another owner can acquire the display cleanly after expiry.
        let lease_b = acquire_display_lease(&leases, "owner-b", Some("req-b"), after_expiry)
            .expect("owner-b acquires after expiry");
        let b_expiry = lease_b.expires_at;

        // Stale owner-a renewal attempts (with or without IDs) cannot hijack owner-b's active lease.
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            Some(&lease1.lease_id),
            Some(lease1.generation),
            Some("req-expired"),
            after_expiry + Duration::from_secs(5),
        ));
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            None,
            after_expiry + Duration::from_secs(5),
        ));
        assert_eq!(leases.lock().unwrap().as_ref().unwrap().owner, "owner-b");
        assert_eq!(leases.lock().unwrap().as_ref().unwrap().expires_at, b_expiry);

        // Even when owner-a later acquires a new generation, the expired lease1 cannot renew it.
        let after_b_expiry = after_expiry + DISPLAY_LEASE_TTL + Duration::from_secs(1);
        let lease2 = acquire_display_lease(&leases, "owner-a", Some("req-new"), after_b_expiry)
            .expect("owner-a acquires lease 2");
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            Some(&lease1.lease_id),
            None,
            None,
            after_b_expiry + Duration::from_secs(5),
        ));
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            None,
            Some(lease1.generation),
            None,
            after_b_expiry + Duration::from_secs(5),
        ));
        assert!(!renew_display_lease(
            &leases,
            "owner-a",
            None,
            None,
            Some("req-expired"),
            after_b_expiry + Duration::from_secs(5),
        ));
        assert_eq!(leases.lock().unwrap().as_ref().unwrap().lease_id, lease2.lease_id);
        assert_eq!(leases.lock().unwrap().as_ref().unwrap().expires_at, lease2.expires_at);
    }

    #[test]
    fn lock_state_auto_unlock_transfer_pair_input_status_and_clash_filter() {
        assert!(!is_local("198.18.0.1:48011".parse().unwrap()));
        assert!(!is_local("198.19.255.254:48011".parse().unwrap()));
        assert!(!is_local("[::ffff:198.18.1.5]:48011".parse().unwrap()));

        let dir = std::env::temp_dir().join(format!("piulink-companion-routes-{}", Uuid::new_v4()));
        let paths = crate::host_state::XdgPaths::from_root(dir.clone());
        let _store = crate::host_state::HostStateStore::open(paths.clone()).unwrap();

        let mut server = CompanionServer::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            CompanionServerConfig {
                host_fingerprint: "C".repeat(64),
                ssh_port: 22,
                username: "tester".to_string(),
                allow_insecure_loopback: true,
                host_state_path: Some(paths.host_state_file()),
                microphone_state_path: Some(paths.microphone_state_file()),
                ..Default::default()
            },
        )
        .unwrap();

        let locked_flag = Arc::new(AtomicBool::new(true));
        let flag_ref = locked_flag.clone();
        server.set_lock_state_probe(move || flag_ref.load(Ordering::Acquire));

        let send_req = |addr: SocketAddr, req: &str| -> String {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            s.read_to_string(&mut resp).unwrap();
            resp
        };

        // GET /v1/lock-state reflects live probe (true -> false)
        let r1 = send_req(
            server.local_addr(),
            "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(r1.starts_with("HTTP/1.1 200 OK"), "r1={r1}");
        assert!(r1.contains("\"locked\":true"), "r1={r1}");

        locked_flag.store(false, Ordering::Release);
        let r2 = send_req(
            server.local_addr(),
            "GET /v1/lock-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(r2.contains("\"locked\":false"), "r2={r2}");

        // POST /piulink/auto-unlock -> already_unlocked when unlocked, invalid on empty credential
        let unlock_body = r#"{"credential":"secret-pass"}"#;
        let r3 = send_req(
            server.local_addr(),
            &format!(
                "POST /piulink/auto-unlock HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                unlock_body.len(),
                unlock_body
            ),
        );
        assert!(r3.starts_with("HTTP/1.1 200 OK"), "r3={r3}");
        assert!(r3.contains("\"status\":\"already_unlocked\""), "r3={r3}");

        let bad_unlock = r#"{"credential":""}"#;
        let r4 = send_req(
            server.local_addr(),
            &format!(
                "POST /piulink/auto-unlock HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                bad_unlock.len(),
                bad_unlock
            ),
        );
        assert!(r4.starts_with("HTTP/1.1 400 Bad Request"), "r4={r4}");

        // POST /v1/transfer/pair rejects non-tls-v2 with 409, accepts tls-v2 and returns stable token
        let old_tp = r#"{"transport":"plain","deviceId":"device-12345678","deviceName":"Tab"}"#;
        let r5 = send_req(
            server.local_addr(),
            &format!(
                "POST /v1/transfer/pair HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                old_tp.len(),
                old_tp
            ),
        );
        assert!(r5.starts_with("HTTP/1.1 409 Conflict"), "r5={r5}");

        let good_tp = r#"{"transport":"tls-v2","deviceId":"device-12345678","deviceName":"Tab"}"#;
        let r6 = send_req(
            server.local_addr(),
            &format!(
                "POST /v1/transfer/pair HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                good_tp.len(),
                good_tp
            ),
        );
        assert!(r6.starts_with("HTTP/1.1 200 OK"), "r6={r6}");
        assert!(r6.contains("\"status\":\"ready\""), "r6={r6}");
        assert!(r6.contains("\"port\":48012"), "r6={r6}");

        // POST /v1/displays/input-status -> 200 for virtualMicrophoneUse, 501 for unknown action
        let mic_body = format!(
            r#"{{"action":"virtualMicrophoneUse","sessionId":"{}"}}"#,
            Uuid::new_v4()
        );
        let r7 = send_req(
            server.local_addr(),
            &format!(
                "POST /v1/displays/input-status HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                mic_body.len(),
                mic_body
            ),
        );
        assert!(r7.starts_with("HTTP/1.1 200 OK"), "r7={r7}");
        assert!(r7.contains("\"supported\":"), "r7={r7}");

        let unknown_in = r#"{"action":"other"}"#;
        let r8 = send_req(
            server.local_addr(),
            &format!(
                "POST /v1/displays/input-status HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                unknown_in.len(),
                unknown_in
            ),
        );
        assert!(r8.starts_with("HTTP/1.1 501 Not Implemented"), "r8={r8}");

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transient_accept_errors_are_classified_for_retry() {
        for kind in [
            ErrorKind::WouldBlock,
            ErrorKind::Interrupted,
            ErrorKind::ConnectionAborted,
            ErrorKind::ConnectionReset,
            ErrorKind::TimedOut,
            ErrorKind::InvalidInput,
        ] {
            let err = std::io::Error::new(kind, "transient");
            assert!(is_transient_accept_error(&err), "expected transient: {kind:?}");
        }
        // Synthetic POSIX errno (EINVAL=22, EPROTO=71, EMFILE=24, ENFILE=23, ENOBUFS=105, ENOMEM=12)
        for code in [22, 71, 24, 23, 105, 12] {
            let err = std::io::Error::from_raw_os_error(code);
            assert!(is_transient_accept_error(&err), "expected transient errno {code}");
        }
        let fatal = std::io::Error::new(ErrorKind::PermissionDenied, "fatal");
        assert!(!is_transient_accept_error(&fatal));
    }

    #[test]
    fn pending_approval_queue_allows_once_denies_cancels_on_password_and_rejects_direct_trust() {
        let queue = PendingApprovalQueue::default();
        let fp = "F".repeat(64);
        let (id1, cell1) = queue.enqueue("Client-1".into(), fp.clone(), "127.0.0.1".into());
        assert_eq!(queue.list().len(), 1);
        assert!(queue.decide(&id1, ApprovalDecision::AllowOnce));
        assert_eq!(*cell1.0.lock().unwrap(), Some(ApprovalDecision::AllowOnce));
        assert!(queue.list().is_empty());

        // Concurrent password verification auto-cancels pending approval for the same fingerprint.
        let (_id2, cell2) = queue.enqueue("Client-1".into(), fp.clone(), "127.0.0.1".into());
        assert_eq!(queue.cancel_for_fingerprint(&fp), 1);
        assert_eq!(
            *cell2.0.lock().unwrap(),
            Some(ApprovalDecision::CancelledByPassword)
        );
        assert!(queue.list().is_empty());

        // HTTP /v1/approvals/decide must reject "trust" (only allowOnce / deny are permitted).
        let mut server = CompanionServer::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            CompanionServerConfig {
                host_fingerprint: "D".repeat(64),
                ..Default::default()
            },
        )
        .unwrap();

        let bad_body = r#"{"id":"req-1","decision":"trust"}"#;
        let mut s = TcpStream::connect(server.local_addr()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let req = format!(
            "POST /v1/approvals/decide HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
            bad_body.len(),
            bad_body
        );
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 400 Bad Request"), "resp={resp}");
        assert!(resp.contains("invalid_approval_decision"), "resp={resp}");
        server.stop();
    }
}
