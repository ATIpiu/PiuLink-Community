//! Display Companion & Device Access TCP server (port 48011).
//!
//! Protocol markers:
//! - `0x02`: Returns the 64-byte uppercase ASCII SHA-256 host fingerprint
//!   (matches `apps/windows-client/rust-client/src/stream/access.rs:175`).
//! - `0x03`: Returns a 4-byte big-endian length-prefixed JSON `DisplayInventoryResponse`.

use crate::access_authority::DeviceAccessAuthority;
use crate::clipboard::{get_clipboard_text, set_clipboard_text};
use crate::display_topology::{
    activate_exclusive_display, active_session_output_keys, apply_display_selection,
    capture_desktop_mode, disable_display, ensure_physical_display_not_undersized,
    enter_super_screen_with_preexisting, finalize_physical_return, get_display_scale,
    has_available_mttvdd_target, has_available_virtual_target, prepare_physical_return,
    resize_display_mode, should_teardown_virtual_on_super_screen_exit,
    snapshot_physical_recovery_if_missing, validate_selection_request,
    DisplaySelectionRequest, MANAGED_VIRTUAL_DISPLAY_ID,
};
use crate::file_transfer::{FileTransferManager, FileTransferPairResponse};
use crate::microphone::{MicrophoneSlotGuard, RemoteMicrophoneOutput, FRAME_BYTES};
use crate::recovery::DisplayRecoveryJournal;
use crate::ssh::SshManager;
use crate::tls_identity::{compute_cert_sha256_upper, HostTlsIdentity};
use crate::virtual_devices::{create_vdd_output, inspect_vdd, set_vdd_enabled, set_vdd_monitor_count};
use anyhow::Result;
use base64::Engine as _;
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const MAX_CONCURRENT_CONNECTIONS: usize = 24;
pub const MAX_CONNECTIONS_PER_PEER: usize = 6;
const DISPLAY_LEASE_TTL: Duration = Duration::from_secs(45);
const MAX_HEADER_LINES: usize = 32;
const MAX_HEADER_LINE_BYTES: usize = 4096;
const MAX_HTTP_BODY_BYTES: usize = 8192;
const MAX_CLIPBOARD_UTF16_UNITS: usize = 32 * 1024;
const MAX_CLIPBOARD_BODY_BYTES: usize = MAX_CLIPBOARD_UTF16_UNITS * 6 + 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionResolution {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDisplayMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedVirtualDisplayInfo {
    pub device_id: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDisplay {
    pub capture_index: u32,
    pub device_id: String,
    pub name: String,
    #[serde(default)]
    pub windows_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_output_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<CompanionBounds>,
    pub width: u32,
    pub height: u32,
    #[serde(rename = "refreshRate", alias = "refreshHz")]
    pub refresh_rate: u32,
    pub is_primary: bool,
    pub is_virtual: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_percent: Option<u32>,
    #[serde(default)]
    pub scale_options: Vec<u32>,
    #[serde(default)]
    pub modes: Vec<CompanionDisplayMode>,
    #[serde(default)]
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInventoryResponse {
    pub version: u32,
    pub host_fingerprint: String,
    pub virtual_display_available: bool,
    #[serde(default)]
    pub exclusive_display: bool,
    #[serde(default)]
    pub supports_session_displays: bool,
    #[serde(default)]
    pub supports_session_output_keys: bool,
    #[serde(default)]
    pub supports_virtual_desktop_resize: bool,
    #[serde(default)]
    pub supports_window_gathering: bool,
    #[serde(default)]
    pub supports_display_scaling: bool,
    #[serde(default)]
    pub virtual_resolutions: Vec<CompanionResolution>,
    #[serde(default)]
    pub virtual_refresh_rates: Vec<u32>,
    #[serde(default)]
    pub observed_at: String,
    #[serde(default)]
    pub topology_epoch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_virtual_display: Option<ManagedVirtualDisplayInfo>,
    pub displays: Vec<CompanionDisplay>,
}

struct ConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ConnectionGuard {
    fn try_acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
        let mut cur = active.load(Ordering::Acquire);
        loop {
            if cur >= max {
                return None;
            }
            match active.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    return Some(Self {
                        active: active.clone(),
                    });
                }
                Err(next) => cur = next,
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
pub(crate) struct PeerConnectionLimiter {
    limit: usize,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

pub(crate) struct PeerSlotGuard {
    ip: IpAddr,
    active: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl PeerConnectionLimiter {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            active: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub(crate) fn try_acquire(&self, ip: IpAddr) -> Option<PeerSlotGuard> {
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

    #[cfg(test)]
    fn active_for(&self, ip: IpAddr) -> usize {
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

#[derive(Debug, Clone)]
struct ActiveDisplayLease {
    owner: String,
    expires_at: Instant,
}

#[derive(Debug, Clone)]
struct ClipboardSnapshotState {
    sequence: u32,
    text: Option<String>,
    updated_at: String,
}

impl Default for ClipboardSnapshotState {
    fn default() -> Self {
        Self {
            sequence: 1,
            text: None,
            updated_at: utc_rfc3339_plus_secs(0),
        }
    }
}

fn default_microphone_backends() -> Vec<String> {
    #[cfg(windows)]
    {
        vec!["wasapi".to_string()]
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardReadOutcome {
    Text(Option<String>),
    PrivacyBlocked,
}

#[cfg(windows)]
const CLIPBOARD_PRIVACY_FORMATS: &[&str] = &[
    "ExcludeClipboardContentFromMonitorProcessing",
    "CanIncludeInClipboardHistory",
    "Clipboard Viewer Ignore",
];

#[cfg(windows)]
fn is_windows_clipboard_privacy_blocked() -> bool {
    use windows_sys::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };

    for name in CLIPBOARD_PRIVACY_FORMATS {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let fmt = unsafe { RegisterClipboardFormatW(wide.as_ptr()) };
        if fmt != 0 && unsafe { IsClipboardFormatAvailable(fmt) } != 0 {
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
fn is_windows_clipboard_privacy_blocked() -> bool {
    false
}

fn read_os_clipboard_with_checker<P, R>(
    is_privacy_blocked: P,
    read_text: R,
) -> anyhow::Result<ClipboardReadOutcome>
where
    P: FnOnce() -> bool,
    R: FnOnce() -> anyhow::Result<Option<String>>,
{
    if is_privacy_blocked() {
        return Ok(ClipboardReadOutcome::PrivacyBlocked);
    }
    read_text().map(ClipboardReadOutcome::Text)
}

fn read_os_clipboard_with_privacy_check() -> anyhow::Result<ClipboardReadOutcome> {
    read_os_clipboard_with_checker(is_windows_clipboard_privacy_blocked, get_clipboard_text)
}

fn is_valid_clipboard_text(text: &str) -> bool {
    !text.contains('\0')
        && text
            .encode_utf16()
            .take(MAX_CLIPBOARD_UTF16_UNITS + 1)
            .count()
            <= MAX_CLIPBOARD_UTF16_UNITS
}

/// Owner's interactive approval decision for an untrusted client connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    /// Allow this connection and persist permanent device trust.
    Trust,
    /// Allow this single connection (issue a launch permit) without saving permanent trust.
    AllowOnce,
    /// Deny the connection.
    Deny,
}

/// Bidirectional stream passed to `/v1/terminal/*` handlers.
pub trait TerminalHttpStream: Read + Write {
    /// Configure the underlying socket for full-duplex low-latency binary framing.
    fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()>;
}

/// Parsed HTTP request forwarded to the `/v1/terminal/*` handler.
pub struct TerminalHttpRequest<'a> {
    pub method: &'a str,
    pub raw_target: &'a str,
    pub headers: &'a HashMap<String, String>,
    pub body: Vec<u8>,
    pub initial_stream_bytes: Vec<u8>,
}

pub type TerminalRouteHandler = Arc<
    dyn Fn(TerminalHttpRequest<'_>, &mut dyn TerminalHttpStream) -> std::io::Result<()>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct CompanionContext {
    pub host_fingerprint: String,
    pub authority: Option<Arc<Mutex<DeviceAccessAuthority>>>,
    pub paired_state_path: Option<std::path::PathBuf>,
    pub recovery: Option<DisplayRecoveryJournal>,
    pub file_transfer: Option<FileTransferManager>,
    pub ssh: Option<SshManager>,
    pub tls_config: Option<Arc<ServerConfig>>,
    pub allow_os_clipboard: bool,
    clipboard_reader:
        Option<Arc<dyn Fn() -> anyhow::Result<ClipboardReadOutcome> + Send + Sync>>,
    clipboard_writer: Option<Arc<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>>,
    clipboard_state: Arc<Mutex<ClipboardSnapshotState>>,
    display_enumerator: Option<Arc<dyn Fn() -> Vec<CompanionDisplay> + Send + Sync>>,
    display_disabler: Option<Arc<dyn Fn(&str) -> anyhow::Result<bool> + Send + Sync>>,
    terminal_handler: Option<TerminalRouteHandler>,
    pub approval_callback: Option<Arc<dyn Fn(&str, &str) -> ApprovalDecision + Send + Sync>>,
    pub approval_wait_timeout: Duration,
    pub last_input_status: Arc<Mutex<Option<serde_json::Value>>>,
    pub last_session_displays: Arc<Mutex<Option<serde_json::Value>>>,
    lease: Arc<Mutex<Option<ActiveDisplayLease>>>,
    selected_display_id: Arc<Mutex<Option<String>>>,
    exclusive_display: Arc<Mutex<bool>>,
    virtual_extension_active: Arc<Mutex<bool>>,
    super_screen_virtual_preexisting: Arc<Mutex<bool>>,
    session_displays_lock: Arc<Mutex<()>>,
    microphone_active: Arc<AtomicBool>,
    microphone_backends: Option<Vec<String>>,
    microphone_selected_backend: Arc<Mutex<Option<String>>>,
    authorized_peers: Arc<Mutex<HashMap<String, Instant>>>,
}

impl CompanionContext {
    pub fn new(host_fingerprint: impl Into<String>) -> Self {
        let tls_config = HostTlsIdentity::generate()
            .ok()
            .and_then(|id| id.build_server_config().ok());
        Self {
            host_fingerprint: host_fingerprint.into(),
            authority: None,
            paired_state_path: None,
            recovery: None,
            file_transfer: None,
            ssh: None,
            tls_config,
            allow_os_clipboard: false,
            clipboard_reader: None,
            clipboard_writer: None,
            clipboard_state: Arc::new(Mutex::new(ClipboardSnapshotState::default())),
            display_enumerator: None,
            display_disabler: None,
            terminal_handler: None,
            approval_callback: None,
            approval_wait_timeout: Duration::ZERO,
            last_input_status: Arc::new(Mutex::new(None)),
            last_session_displays: Arc::new(Mutex::new(None)),
            lease: Arc::new(Mutex::new(None)),
            selected_display_id: Arc::new(Mutex::new(None)),
            exclusive_display: Arc::new(Mutex::new(false)),
            virtual_extension_active: Arc::new(Mutex::new(false)),
            super_screen_virtual_preexisting: Arc::new(Mutex::new(false)),
            session_displays_lock: Arc::new(Mutex::new(())),
            microphone_active: Arc::new(AtomicBool::new(false)),
            microphone_backends: None,
            microphone_selected_backend: Arc::new(Mutex::new(None)),
            authorized_peers: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_os_clipboard(mut self, enabled: bool) -> Self {
        self.allow_os_clipboard = enabled;
        self
    }

    pub fn with_clipboard_reader<F>(mut self, reader: F) -> Self
    where
        F: Fn() -> anyhow::Result<ClipboardReadOutcome> + Send + Sync + 'static,
    {
        self.clipboard_reader = Some(Arc::new(reader));
        self
    }

    pub fn with_clipboard_writer<F>(mut self, writer: F) -> Self
    where
        F: Fn(&str) -> anyhow::Result<()> + Send + Sync + 'static,
    {
        self.clipboard_writer = Some(Arc::new(writer));
        self
    }

    pub fn with_display_enumerator<F>(mut self, enumerator: F) -> Self
    where
        F: Fn() -> Vec<CompanionDisplay> + Send + Sync + 'static,
    {
        self.display_enumerator = Some(Arc::new(enumerator));
        self
    }

    pub fn with_display_disabler<F>(mut self, disabler: F) -> Self
    where
        F: Fn(&str) -> anyhow::Result<bool> + Send + Sync + 'static,
    {
        self.display_disabler = Some(Arc::new(disabler));
        self
    }

    pub fn with_terminal_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(TerminalHttpRequest<'_>, &mut dyn TerminalHttpStream) -> std::io::Result<()>
            + Send
            + Sync
            + 'static,
    {
        self.terminal_handler = Some(Arc::new(handler));
        self
    }

    fn current_displays(&self) -> Vec<CompanionDisplay> {
        if let Some(enumerator) = &self.display_enumerator {
            enumerator()
        } else {
            enumerate_displays()
        }
    }

    pub fn with_microphone_backends(mut self, backends: Vec<String>) -> Self {
        self.microphone_backends = Some(backends);
        self
    }

    fn resolved_microphone_backends(&self) -> Vec<String> {
        self.microphone_backends
            .clone()
            .unwrap_or_else(default_microphone_backends)
    }

    fn microphone_capability_json(&self) -> serde_json::Value {
        let backends = self.resolved_microphone_backends();
        let supported = !backends.is_empty();
        let active = self.microphone_active.load(Ordering::Acquire);
        let selected = self
            .microphone_selected_backend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|b| backends.iter().any(|item| item == b))
            .or_else(|| backends.first().cloned());
        serde_json::json!({
            "supported": supported,
            "active": active,
            "backends": backends,
            "selectedBackend": selected,
            "backend": selected,
            "accepted": true,
            "status": "accepted",
        })
    }

    pub fn with_approval_callback<F>(mut self, cb: F) -> Self
    where
        F: Fn(&str, &str) -> ApprovalDecision + Send + Sync + 'static,
    {
        self.approval_callback = Some(Arc::new(cb));
        self
    }

    pub fn with_approval_wait_timeout(mut self, timeout: Duration) -> Self {
        self.approval_wait_timeout = timeout;
        self
    }

    pub fn with_authority(mut self, authority: Arc<Mutex<DeviceAccessAuthority>>) -> Self {
        self.authority = Some(authority);
        self
    }

    pub fn with_paired_state_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.paired_state_path = Some(path.into());
        self
    }

    pub fn with_recovery(mut self, recovery: DisplayRecoveryJournal) -> Self {
        self.recovery = Some(recovery);
        self
    }

    pub fn with_file_transfer(mut self, ft: FileTransferManager) -> Self {
        self.file_transfer = Some(ft);
        self
    }

    pub fn with_ssh(mut self, ssh: SshManager) -> Self {
        self.ssh = Some(ssh);
        self
    }

    pub fn with_tls_identity(mut self, identity: &HostTlsIdentity) -> Self {
        if let Ok(cfg) = identity.build_server_config() {
            self.tls_config = Some(cfg);
        }
        self
    }

    fn is_paired_in_state_json(&self, fingerprint: &str) -> bool {
        let Some(path) = &self.paired_state_path else {
            return false;
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return false;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return false;
        };
        let Some(devices) = json
            .get("root")
            .and_then(|r| r.get("named_devices"))
            .and_then(|d| d.as_array())
        else {
            return false;
        };
        for dev in devices {
            let Some(pem) = dev.get("cert").and_then(|c| c.as_str()) else {
                continue;
            };
            let mut cursor = std::io::Cursor::new(pem.as_bytes());
            let first_cert = rustls_pemfile::certs(&mut cursor).next();
            if let Some(Ok(cert)) = first_cert {
                if compute_cert_sha256_upper(&cert).eq_ignore_ascii_case(fingerprint) {
                    return true;
                }
            }
        }
        false
    }

    fn is_paired_peer(&self, fingerprint: &str) -> bool {
        let mut present_in_authority = false;
        if let Some(auth) = &self.authority {
            let mut guard = auth.lock().unwrap_or_else(|e| e.into_inner());
            guard.reload_from_disk();
            if let Some(existing) = guard
                .devices()
                .iter()
                .find(|d| d.fingerprint.eq_ignore_ascii_case(fingerprint))
            {
                present_in_authority = true;
                if existing.trusted {
                    return true;
                }
            }
        }
        // Devices that just passed password auth or AllowOnce approval in this Host process
        // (trusted = false) are authorized for companion display/session APIs until removed
        // from DeviceAccessAuthority or expired.
        if present_in_authority {
            let key = fingerprint.to_ascii_uppercase();
            let mut grants = self
                .authorized_peers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(&granted_at) = grants.get(&key) {
                if granted_at.elapsed() < Duration::from_secs(7200) {
                    return true;
                }
                grants.remove(&key);
            }
        }
        // Devices approved once (trusted = false) are still enrolled in state.json for the
        // active pairing; fall through so companion display/session APIs do not reject them
        // with 403 paired_tls_required while the stream host considers them paired.
        self.is_paired_in_state_json(fingerprint)
    }
}

pub struct DisplayCompanionServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DisplayCompanionServer {
    pub fn start(bind_addr: SocketAddr, host_fingerprint: String) -> Result<Self> {
        Self::start_with_context(bind_addr, CompanionContext::new(host_fingerprint))
    }

    pub fn start_with_context(bind_addr: SocketAddr, ctx: CompanionContext) -> Result<Self> {
        let listener = TcpListener::bind(bind_addr)?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let active_connections = Arc::new(AtomicUsize::new(0));
        let peer_limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);

        let thread = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        let Some(peer_guard) = peer_limiter.try_acquire(peer.ip()) else {
                            drop(stream);
                            continue;
                        };
                        let Some(guard) =
                            ConnectionGuard::try_acquire(&active_connections, MAX_CONCURRENT_CONNECTIONS)
                        else {
                            drop(peer_guard);
                            drop(stream);
                            continue;
                        };
                        let conn_ctx = ctx.clone();
                        let peer_ip = peer.ip();
                        if thread::Builder::new()
                            .name("companion-conn".to_string())
                            .spawn(move || {
                                let _peer_guard = peer_guard;
                                let _guard = guard;
                                let _ = handle_connection(stream, peer_ip, &conn_ctx);
                            })
                            .is_err()
                        {
                            // Guards are dropped here on spawn failure.
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(err) if is_transient_accept_error(&err) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => break,
                }
            }
        });

        Ok(Self {
            addr,
            stop,
            thread: Some(thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn is_transient_accept_error(err: &std::io::Error) -> bool {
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
        if matches!(code, 12 | 22 | 23 | 24 | 55 | 71 | 100 | 105) {
            return true;
        }
    }
    #[cfg(windows)]
    if let Some(code) = err.raw_os_error() {
        if matches!(
            code,
            10004 | 10022 | 10024 | 10035 | 10053 | 10054 | 10055 | 10060
        ) {
            return true;
        }
    }
    false
}

impl Drop for DisplayCompanionServer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct PrefixedStream {
    prefix: Option<u8>,
    inner: TcpStream,
}

impl Read for PrefixedStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if let Some(b) = self.prefix.take() {
            buf[0] = b;
            return Ok(1);
        }
        self.inner.read(buf)
    }
}

impl Write for PrefixedStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

impl TerminalHttpStream for PrefixedStream {
    fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
        let _ = self.inner.set_nodelay(true);
        self.inner.set_read_timeout(Some(Duration::from_millis(15)))?;
        self.inner.set_write_timeout(Some(Duration::from_secs(10)))?;
        Ok(())
    }
}

impl TerminalHttpStream for StreamOwned<ServerConnection, PrefixedStream> {
    fn set_terminal_streaming_mode(&mut self) -> std::io::Result<()> {
        self.sock.set_terminal_streaming_mode()
    }
}

fn handle_connection(
    mut stream: TcpStream,
    peer_ip: IpAddr,
    ctx: &CompanionContext,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;

    let mut marker = [0u8; 1];
    stream.read_exact(&mut marker)?;
    match marker[0] {
        1 => {
            let Some(tls_config) = &ctx.tls_config else {
                return Ok(());
            };
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            stream.set_write_timeout(Some(Duration::from_secs(10)))?;
            let conn = ServerConnection::new(tls_config.clone())
                .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
            let mut tls_stream = StreamOwned::new(conn, stream);
            while tls_stream.conn.is_handshaking() {
                tls_stream.conn.complete_io(&mut tls_stream.sock)?;
            }
            let _ = handle_device_access_tls(&mut tls_stream, peer_ip, ctx);
        }
        2 => {
            // Exact 64-byte ASCII fingerprint expected by rust-client `advertised_pin`.
            let bytes = ctx.host_fingerprint.as_bytes();
            if bytes.len() == 64 {
                stream.write_all(bytes)?;
                stream.flush()?;
            }
        }
        3 => {
            let inventory = build_inventory(&ctx.host_fingerprint, &[]);
            let payload = serde_json::to_vec(&inventory).unwrap_or_default();
            stream.write_all(&(payload.len() as u32).to_be_bytes())?;
            stream.write_all(&payload)?;
            stream.flush()?;
        }
        0x16 => {
            let Some(tls_config) = &ctx.tls_config else {
                return Ok(());
            };
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            stream.set_write_timeout(Some(Duration::from_secs(10)))?;
            let conn = ServerConnection::new(tls_config.clone())
                .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
            let prefixed = PrefixedStream {
                prefix: Some(0x16),
                inner: stream,
            };
            let mut tls_stream = StreamOwned::new(conn, prefixed);
            while tls_stream.conn.is_handshaking() {
                tls_stream.conn.complete_io(&mut tls_stream.sock)?;
            }
            let peer_fp = tls_stream
                .conn
                .peer_certificates()
                .and_then(|certs| certs.first())
                .map(compute_cert_sha256_upper);
            let paired = peer_fp.as_deref().is_some_and(|fp| ctx.is_paired_peer(fp));
            handle_http_request(&mut tls_stream, peer_ip, peer_fp.as_deref(), paired, ctx)?;
        }
        b'G' | b'P' | b'D' => {
            stream.set_read_timeout(Some(Duration::from_secs(10)))?;
            stream.set_write_timeout(Some(Duration::from_secs(10)))?;
            let mut prefixed = PrefixedStream {
                prefix: Some(marker[0]),
                inner: stream,
            };
            handle_http_request(&mut prefixed, peer_ip, None, false, ctx)?;
        }
        _ => {}
    }
    Ok(())
}

fn read_framed_json<R: Read>(reader: &mut R) -> std::io::Result<serde_json::Value> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > 4096 {
        return Err(std::io::Error::new(
            ErrorKind::InvalidData,
            "Invalid device access frame length",
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))
}

fn write_framed_json<W: Write>(writer: &mut W, value: &serde_json::Value) -> std::io::Result<()> {
    let payload = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    writer.write_all(&(payload.len() as u32).to_be_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

fn handle_device_access_tls(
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
        let _ = crate::stream_admin::enroll_stream_client(
            Some(&ctx.host_fingerprint),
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

fn capture_key_hex(windows_name: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(windows_name.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn curated_virtual_resolutions() -> Vec<CompanionResolution> {
    vec![
        CompanionResolution { width: 1280, height: 720 },
        CompanionResolution { width: 1920, height: 1080 },
        CompanionResolution { width: 1920, height: 1200 },
        CompanionResolution { width: 2560, height: 1440 },
        CompanionResolution { width: 2560, height: 1600 },
        CompanionResolution { width: 3840, height: 2160 },
    ]
}

fn curated_virtual_refresh_rates() -> Vec<u32> {
    vec![30, 60, 90, 120, 144, 165, 240]
}

fn curated_virtual_modes() -> Vec<CompanionDisplayMode> {
    let mut modes = Vec::new();
    for res in curated_virtual_resolutions() {
        for fps in curated_virtual_refresh_rates() {
            modes.push(CompanionDisplayMode {
                width: res.width,
                height: res.height,
                fps,
            });
        }
    }
    modes
}

fn utc_rfc3339_plus_secs(offset_secs: i64) -> String {
    let dt = time::OffsetDateTime::now_utc() + time::Duration::seconds(offset_secs);
    dt.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

fn topology_epoch_hex(displays: &[CompanionDisplay]) -> String {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(displays).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02X}"));
    }
    out
}

fn compute_virtual_compatibility(
    displays: &[CompanionDisplay],
) -> (Vec<CompanionResolution>, Vec<u32>) {
    let non_managed_virtuals: Vec<&CompanionDisplay> = displays
        .iter()
        .filter(|d| {
            d.is_virtual
                && !d.device_id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID)
                && !d.modes.is_empty()
        })
        .collect();
    if non_managed_virtuals.is_empty() {
        return (curated_virtual_resolutions(), curated_virtual_refresh_rates());
    }

    let mut common_modes: Vec<CompanionDisplayMode> = non_managed_virtuals[0].modes.clone();
    for d in &non_managed_virtuals[1..] {
        common_modes.retain(|m| d.modes.contains(m));
    }
    if common_modes.is_empty() {
        return (curated_virtual_resolutions(), curated_virtual_refresh_rates());
    }

    let mut resolutions: Vec<CompanionResolution> = Vec::new();
    for m in &common_modes {
        let r = CompanionResolution {
            width: m.width,
            height: m.height,
        };
        if !resolutions.contains(&r) {
            resolutions.push(r);
        }
    }
    let mut rates: Vec<u32> = Vec::new();
    for m in &common_modes {
        if !rates.contains(&m.fps) {
            rates.push(m.fps);
        }
    }
    rates.retain(|&rate| {
        resolutions.iter().all(|res| {
            common_modes
                .iter()
                .any(|m| m.width == res.width && m.height == res.height && m.fps == rate)
        })
    });
    if rates.is_empty() {
        rates = curated_virtual_refresh_rates();
    }
    (resolutions, rates)
}

fn build_inventory_inner(
    host_fingerprint: &str,
    selected_ids: &[String],
    exclusive_display: bool,
    managed_override: Option<crate::stream_admin::VirtualDisplayStatus>,
) -> DisplayInventoryResponse {
    let mut displays = enumerate_displays();

    let vdd = inspect_vdd(None);
    let managed_status = managed_override
        .or_else(|| crate::stream_admin::virtual_display_status(Some(host_fingerprint)).ok());
    let (managed_available, managed_enabled) = match managed_status {
        Some(st) => (st.available || vdd.installed, st.enabled || vdd.enabled),
        None => (vdd.installed, vdd.enabled),
    };

    if managed_available {
        if let Some(pos) = displays.iter().position(|d| d.is_virtual) {
            displays[pos].device_id = MANAGED_VIRTUAL_DISPLAY_ID.to_string();
            displays[pos].name = "Super Screen".to_string();
            if displays[pos].modes.is_empty() {
                displays[pos].modes = curated_virtual_modes();
            }
            let entry = displays.remove(pos);
            displays.insert(0, entry);
        } else {
            displays.insert(
                0,
                CompanionDisplay {
                    capture_index: 0,
                    device_id: MANAGED_VIRTUAL_DISPLAY_ID.to_string(),
                    name: "Super Screen".to_string(),
                    windows_name: String::new(),
                    session_output_key: None,
                    bounds: None,
                    width: 1920,
                    height: 1080,
                    refresh_rate: 60,
                    is_primary: false,
                    is_virtual: true,
                    scale_percent: None,
                    scale_options: Vec::new(),
                    modes: curated_virtual_modes(),
                    is_selected: false,
                },
            );
        }
        for (idx, d) in displays.iter_mut().enumerate() {
            d.capture_index = idx as u32;
        }
    }

    if !selected_ids.is_empty() {
        for d in &mut displays {
            d.is_selected = selected_ids.iter().any(|id| {
                id.eq_ignore_ascii_case(&d.device_id)
                    || (!d.windows_name.is_empty() && id.eq_ignore_ascii_case(&d.windows_name))
            });
        }
    }

    let virtual_display_available =
        managed_available || displays.iter().any(|d| d.is_virtual) || has_available_virtual_target();
    let (virtual_resolutions, virtual_refresh_rates) = compute_virtual_compatibility(&displays);
    let supports_session_output_keys =
        displays.iter().any(|d| d.session_output_key.is_some()) || cfg!(windows);
    let observed_at = utc_rfc3339_plus_secs(0);
    let topology_epoch = topology_epoch_hex(&displays);

    DisplayInventoryResponse {
        version: 1,
        host_fingerprint: host_fingerprint.to_string(),
        virtual_display_available,
        exclusive_display,
        supports_session_displays: true,
        supports_session_output_keys,
        supports_virtual_desktop_resize: true,
        supports_window_gathering: true,
        supports_display_scaling: true,
        virtual_resolutions,
        virtual_refresh_rates,
        observed_at,
        topology_epoch,
        managed_virtual_display: managed_available.then(|| ManagedVirtualDisplayInfo {
            device_id: MANAGED_VIRTUAL_DISPLAY_ID.to_string(),
            enabled: managed_enabled,
        }),
        displays,
    }
}

fn build_inventory(host_fingerprint: &str, selected_ids: &[String]) -> DisplayInventoryResponse {
    build_inventory_inner(host_fingerprint, selected_ids, false, None)
}

fn build_inventory_with_context(
    ctx: &CompanionContext,
    selected_override: Option<&str>,
) -> DisplayInventoryResponse {
    let selected_guard = ctx
        .selected_display_id
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut selected_ids: Vec<String> = Vec::new();
    if let Some(id) = selected_override {
        selected_ids.push(id.to_string());
    } else if let Some(id) = selected_guard.as_ref() {
        selected_ids.push(id.clone());
    }
    drop(selected_guard);

    let exclusive = *ctx
        .exclusive_display
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        || ctx
            .recovery
            .as_ref()
            .and_then(|r| r.load_pending())
            .is_some_and(|e| e.super_screen_active);

    build_inventory_inner(&ctx.host_fingerprint, &selected_ids, exclusive, None)
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> std::io::Result<String> {
    let mut buf = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => {
                if byte[0] == b'\n' {
                    break;
                }
                if byte[0] != b'\r' {
                    if buf.len() >= max_bytes {
                        return Err(std::io::Error::new(
                            ErrorKind::InvalidData,
                            "HTTP line too long",
                        ));
                    }
                    buf.push(byte[0]);
                }
            }
            Err(e) => return Err(e),
        }
    }
    String::from_utf8(buf).map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))
}

fn write_json_response<W: Write>(
    writer: &mut W,
    status: u16,
    body: &serde_json::Value,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let payload = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    writer.write_all(header.as_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()
}

fn handle_http_request<S: TerminalHttpStream>(
    stream: &mut S,
    peer_ip: IpAddr,
    peer_fp: Option<&str>,
    paired_tls: bool,
    ctx: &CompanionContext,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let request_line = read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES)?;
    if request_line.is_empty() {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("");
    if !(version == "HTTP/1.1" || version == "HTTP/1.0") {
        return write_json_response(
            reader.into_inner(),
            400,
            &serde_json::json!({"error": "invalid_request"}),
        );
    }

    let mut headers: HashMap<String, String> = HashMap::new();
    for _ in 0..MAX_HEADER_LINES {
        let line = read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES)?;
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);

    // /v1/displays* and /v1/terminal* require paired mTLS.
    if (path.starts_with("/v1/displays") || path.starts_with("/v1/terminal")) && !paired_tls {
        if content_length > 0 && content_length <= MAX_HTTP_BODY_BYTES {
            let mut drain = vec![0u8; content_length];
            let _ = reader.read_exact(&mut drain);
        }
        return write_json_response(
            reader.into_inner(),
            403,
            &serde_json::json!({"error": "paired_tls_required"}),
        );
    }

    if path.starts_with("/v1/terminal") {
        let Some(handler) = &ctx.terminal_handler else {
            return write_json_response(
                reader.into_inner(),
                404,
                &serde_json::json!({"error": "terminal_unavailable"}),
            );
        };
        if content_length > MAX_HTTP_BODY_BYTES {
            return write_json_response(
                reader.into_inner(),
                400,
                &serde_json::json!({"error": "invalid_request", "message": "Request body too large."}),
            );
        }
        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body)?;
        }
        let initial_stream_bytes = reader.buffer().to_vec();
        let req = TerminalHttpRequest {
            method,
            raw_target: path,
            headers: &headers,
            body,
            initial_stream_bytes,
        };
        return handler(req, reader.into_inner());
    }

    match (method, path) {
        ("GET", "/v1/displays") => {
            let inv = build_inventory_with_context(ctx, None);
            let body = serde_json::to_value(inv).unwrap_or_default();
            write_json_response(reader.into_inner(), 200, &body)
        }
        ("POST", "/v1/displays/select") => {
            if content_length < 2 || content_length > 4096 {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            let Ok(mut req) = serde_json::from_slice::<DisplaySelectionRequest>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_json"}),
                );
            };
            if let Err(err) = validate_selection_request(&req) {
                let msg = err.to_string();
                let code = if msg.contains("scale") {
                    "invalid_display_scale"
                } else if msg.contains("dimensions") || msg.contains("width and height") {
                    "invalid_resolution"
                } else {
                    "invalid_request"
                };
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": code, "detail": msg}),
                );
            }
            let exclusive = req.exclusive_display.unwrap_or(false);
            let device_id_trimmed = req
                .display_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if req.gather_windows.unwrap_or(false) && (exclusive || device_id_trimmed.is_none()) {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_window_target"}),
                );
            }
            if !exclusive
                && device_id_trimmed
                    .is_some_and(|id| id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID))
            {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_display"}),
                );
            }
            if exclusive && device_id_trimmed.is_none() {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "exclusive_requires_display"}),
                );
            }
            if req.scale_percent.is_some() && device_id_trimmed.is_none() {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_display_scale"}),
                );
            }
            if !exclusive && req.width.is_some() {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_resolution"}),
                );
            }

            let request_id = req
                .request_id
                .as_deref()
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .map(|u| u.to_string())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            req.request_id = Some(request_id.clone());

            let mode_str = match (req.width, req.height) {
                (Some(w), Some(h)) => Some(format!("{w}x{h}x{}", req.refresh_rate.unwrap_or(60))),
                _ => None,
            };

            let host_fp = Some(ctx.host_fingerprint.as_str());
            if let Some(fp) = peer_fp {
                let wants_managed_vdd = req.enable_virtual_display.unwrap_or(false)
                    || req
                        .display_id
                        .as_deref()
                        .is_some_and(|id| id.eq_ignore_ascii_case(MANAGED_VIRTUAL_DISPLAY_ID));
                let allow_shared = !req.exclusive_display.unwrap_or(false) && !wants_managed_vdd;
                let _ = crate::stream_admin::arm_stream_launch(host_fp, &request_id, fp, peer_ip);
                let mut joined_shared = false;
                match crate::stream_admin::prepare_display_lease_shared(
                    host_fp,
                    &request_id,
                    fp,
                    false,
                    None,
                    mode_str.as_deref(),
                    allow_shared,
                ) {
                    Ok(joined) => {
                        joined_shared = joined;
                    }
                    Err(err) => {
                        if err.to_string().contains("409") {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({"error": "stream_active", "retrySamePermit": true}),
                            );
                        }
                    }
                }
                if joined_shared {
                    let _ = crate::stream_admin::prepare_display_lease_shared(
                        host_fp,
                        &request_id,
                        fp,
                        true,
                        None,
                        mode_str.as_deref(),
                        true,
                    );
                    let selected_display_id = ctx
                        .selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone()
                        .unwrap_or_default();
                    let body = serde_json::json!({
                        "status": "ready",
                        "requestId": request_id,
                        "expiresAt": utc_rfc3339_plus_secs(45),
                        "selectedDisplayId": selected_display_id,
                        "joinedShared": true,
                    });
                    return write_json_response(reader.into_inner(), 200, &body);
                }
                if wants_managed_vdd {
                    let _ = crate::stream_admin::virtual_display_enable(host_fp, &request_id, fp);
                    if !has_available_mttvdd_target() {
                        for _ in 0..30 {
                            std::thread::sleep(Duration::from_millis(100));
                            if has_available_mttvdd_target() {
                                break;
                            }
                        }
                    }
                }
            }

            match apply_display_selection(&req, ctx.recovery.as_ref()) {
                Ok(outcome) => {
                    if let (Some(w), Some(h)) = (req.width, req.height) {
                        if let Some(selected) = outcome
                            .displays
                            .iter()
                            .find(|d| d.device_id == outcome.selected_display_id)
                        {
                            let _ = ensure_physical_display_not_undersized(
                                selected,
                                w,
                                h,
                                req.refresh_rate,
                            );
                        }
                    }
                    *ctx.selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        Some(outcome.selected_display_id.clone());
                    *ctx.exclusive_display
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) =
                        req.exclusive_display.unwrap_or(false);

                    if let Some(fp) = peer_fp {
                        if crate::stream_admin::prepare_display_lease(
                            host_fp,
                            &request_id,
                            fp,
                            true,
                            Some(&outcome.selected_display_id),
                            mode_str.as_deref(),
                        )
                        .is_err()
                        {
                            let _ = crate::stream_admin::prepare_display_lease(
                                host_fp,
                                &request_id,
                                fp,
                                true,
                                None,
                                mode_str.as_deref(),
                            );
                        }
                    }

                    let body = serde_json::json!({
                        "status": "ready",
                        "requestId": request_id,
                        "expiresAt": utc_rfc3339_plus_secs(45),
                        "selectedDisplayId": outcome.selected_display_id,
                    });
                    write_json_response(reader.into_inner(), 200, &body)
                }
                Err(err) => {
                    if let Some(fp) = peer_fp {
                        let _ =
                            crate::stream_admin::abort_stream_prepared(host_fp, &request_id, fp);
                    }
                    let detail = err.to_string();
                    let lower = detail.to_ascii_lowercase();
                    let (status_code, err_code) = if lower.contains("does not support")
                        || lower.contains("unsupported")
                    {
                        (409, "unsupported_display_mode")
                    } else if lower.contains("recovering") {
                        (409, "display_recovering")
                    } else if lower.contains("recovery") {
                        (409, "display_recovery_failed")
                    } else if lower.contains("retained") {
                        (409, "retained_application")
                    } else {
                        (503, "display_prepare_failed")
                    };
                    write_json_response(
                        reader.into_inner(),
                        status_code,
                        &serde_json::json!({"error": err_code, "detail": detail}),
                    )
                }
            }
        }
        ("POST", "/v1/displays/lease") => {
            if content_length < 2 || content_length > 1024 {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_lease"}),
                );
            }
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct LeaseReq {
                request_id: String,
                action: String,
            }
            let Ok(req) = serde_json::from_slice::<LeaseReq>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_lease"}),
                );
            };
            let owner = peer_fp.unwrap_or("unknown").to_string();
            let now = Instant::now();
            let mut guard = ctx.lease.lock().unwrap_or_else(|e| e.into_inner());
            let ok = match req.action.as_str() {
                "acquire" | "renew" | "switch" | "keepalive" | "commit" => {
                    let conflict = guard
                        .as_ref()
                        .is_some_and(|l| l.expires_at > now && l.owner != owner);
                    if conflict {
                        false
                    } else {
                        *guard = Some(ActiveDisplayLease {
                            owner: owner.clone(),
                            expires_at: now + DISPLAY_LEASE_TTL,
                        });
                        if let Some(fp) = peer_fp {
                            let _ = crate::stream_admin::arm_stream_launch(
                                Some(&ctx.host_fingerprint),
                                &req.request_id,
                                fp,
                                peer_ip,
                            );
                        }
                        true
                    }
                }
                "release" | "abort" => {
                    if guard.as_ref().is_some_and(|l| l.owner == owner) {
                        *guard = None;
                    }
                    if let Some(fp) = peer_fp {
                        let _ = crate::stream_admin::abort_stream_prepared(
                            Some(&ctx.host_fingerprint),
                            &req.request_id,
                            fp,
                        );
                    }
                    let active_streams = crate::stream_admin::get_stream_state(Some(&ctx.host_fingerprint))
                        .map(|s| s.active_streams > 0)
                        .unwrap_or(false);
                    if !active_streams {
                        if let Some(r) = ctx.recovery.as_ref() {
                            let _ = r.repair_desktop();
                        }
                    }
                    true
                }
                _ => {
                    let _ = req.request_id;
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_lease"}),
                    );
                }
            };
            write_json_response(
                reader.into_inner(),
                if ok { 200 } else { 409 },
                &serde_json::json!({"status": if ok { "accepted" } else { "conflict" }}),
            )
        }
        ("POST", "/v1/displays/session") => {
            if content_length < 2 || content_length > MAX_HTTP_BODY_BYTES {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct SessionDisplayCmd {
                session_id: String,
                action: String,
                #[serde(default)]
                key: Option<String>,
                #[serde(default)]
                expected_count: Option<i32>,
                #[serde(default)]
                width: Option<u32>,
                #[serde(default)]
                height: Option<u32>,
                #[serde(default)]
                fps: Option<u32>,
            }
            let Ok(cmd) = serde_json::from_slice::<SessionDisplayCmd>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            };
            if uuid::Uuid::parse_str(cmd.session_id.trim()).is_err() {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }

            let is_valid_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
            let valid_action_params = match cmd.action.as_str() {
                "list" | "extend-virtual" | "close-virtual-extension" => {
                    cmd.key.is_none()
                        && cmd.expected_count.is_none()
                        && cmd.width.is_none()
                        && cmd.height.is_none()
                        && cmd.fps.is_none()
                }
                "capture" => {
                    cmd.key.as_deref().is_some_and(|k| !k.trim().is_empty())
                        && cmd.expected_count.is_none()
                        && cmd.width.is_none()
                        && cmd.height.is_none()
                        && cmd.fps.is_none()
                }
                "enter-super-screen" | "exit-super-screen" => {
                    let dims_ok = match (cmd.width, cmd.height) {
                        (None, None) => true,
                        (Some(w), Some(h)) => {
                            (320..=8192).contains(&w)
                                && (320..=8192).contains(&h)
                                && w % 2 == 0
                                && h % 2 == 0
                        }
                        _ => false,
                    };
                    let fps_ok = cmd.fps.is_none_or(|f| (15..=480).contains(&f));
                    dims_ok && fps_ok && cmd.expected_count.is_none()
                }
                "stream-mode" => {
                    cmd.key.as_deref().is_some_and(is_valid_hex64)
                        && cmd.width.is_some_and(|w| (320..=8192).contains(&w) && w % 2 == 0)
                        && cmd.height.is_some_and(|h| (320..=8192).contains(&h) && h % 2 == 0)
                        && cmd.fps.is_some_and(|f| (15..=480).contains(&f))
                        && cmd.expected_count.is_none()
                }
                "resize" | "resize-stream" | "resize-display-stream" => {
                    cmd.key.as_deref().is_some_and(|k| !k.trim().is_empty())
                        && cmd.width.is_some_and(|w| w > 0)
                        && cmd.height.is_some_and(|h| h > 0)
                        && cmd.fps.is_none_or(|f| (15..=480).contains(&f))
                        && cmd.expected_count.is_none()
                }
                "enable" | "disable" => {
                    cmd.key.as_deref().is_some_and(is_valid_hex64)
                        && cmd.expected_count.is_none()
                        && cmd.width.is_none()
                        && cmd.height.is_none()
                        && cmd.fps.is_none()
                }
                "create" => {
                    cmd.key.is_none()
                        && cmd.expected_count.is_some_and(|c| (0..16).contains(&c))
                        && cmd.width.is_none()
                        && cmd.height.is_none()
                        && cmd.fps.is_none()
                }
                _ => false,
            };
            if !valid_action_params {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }

            let Ok(_gate_guard) = ctx.session_displays_lock.try_lock() else {
                return write_json_response(
                    reader.into_inner(),
                    409,
                    &serde_json::json!({"error": "outputs_changed"}),
                );
            };

            if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) {
                *ctx.last_session_displays
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(val);
            }

            let displays_now = ctx.current_displays();
            let selected_now = ctx
                .selected_display_id
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let display_key_for = |d: &CompanionDisplay| -> String {
                d.session_output_key
                    .clone()
                    .unwrap_or_else(|| capture_key_hex(&d.windows_name))
            };
            let target_by_key = cmd.key.as_deref().and_then(|k| {
                displays_now.iter().find(|d| {
                    d.device_id.eq_ignore_ascii_case(k)
                        || d.windows_name.eq_ignore_ascii_case(k)
                        || display_key_for(d).eq_ignore_ascii_case(k)
                        || capture_key_hex(&d.windows_name).eq_ignore_ascii_case(k)
                })
            });
            let mut active_display = target_by_key
                .or_else(|| {
                    selected_now.as_deref().and_then(|sel| {
                        displays_now.iter().find(|d| {
                            d.device_id.eq_ignore_ascii_case(sel)
                                || d.windows_name.eq_ignore_ascii_case(sel)
                        })
                    })
                })
                .or_else(|| displays_now.iter().find(|d| d.is_selected))
                .or_else(|| displays_now.iter().find(|d| d.is_primary))
                .or_else(|| displays_now.first())
                .cloned();

            let super_screen_active = *ctx
                .exclusive_display
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                || ctx
                    .recovery
                    .as_ref()
                    .and_then(|r| r.load_pending())
                    .is_some_and(|e| e.super_screen_active);

            let mut encoded_video: Option<(u32, u32, u32)> = None;
            let mut active_override: Option<(u32, u32, u32)> = None;
            let host_fp = Some(ctx.host_fingerprint.as_str());

            match cmd.action.as_str() {
                "list" => {
                    if let Some(fp) = peer_fp {
                        encoded_video = crate::stream_admin::live_video_mode(
                            host_fp,
                            &cmd.session_id,
                            fp,
                            None,
                        )
                        .ok();
                    }
                }
                "stream-mode" => {
                    let (Some(w), Some(h), Some(f)) = (cmd.width, cmd.height, cmd.fps) else {
                        return write_json_response(
                            reader.into_inner(),
                            400,
                            &serde_json::json!({"error": "invalid_request"}),
                        );
                    };
                    if let Some(target) = active_display.as_ref() {
                        if let Some(applied) =
                            ensure_physical_display_not_undersized(target, w, h, Some(f))
                        {
                            active_override = Some(applied);
                        }
                    }
                    if let Some(fp) = peer_fp {
                        match crate::stream_admin::live_video_mode(
                            host_fp,
                            &cmd.session_id,
                            fp,
                            Some((w, h, f)),
                        ) {
                            Ok(v) => encoded_video = Some(v),
                            Err(_) => {
                                return write_json_response(
                                    reader.into_inner(),
                                    409,
                                    &serde_json::json!({"error": "display_mode_unavailable"}),
                                );
                            }
                        }
                    }
                }
                "resize" | "resize-stream" | "resize-display-stream" => {
                    let (Some(w), Some(h)) = (cmd.width, cmd.height) else {
                        return write_json_response(
                            reader.into_inner(),
                            400,
                            &serde_json::json!({"error": "invalid_request"}),
                        );
                    };
                    let Some(target) = active_display.as_ref() else {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "output_unavailable"}),
                        );
                    };
                    let before = (target.width, target.height, target.refresh_rate);
                    if !target.is_virtual {
                        snapshot_physical_recovery_if_missing(ctx.recovery.as_ref());
                    }
                    let prev_video = peer_fp.and_then(|fp| {
                        crate::stream_admin::live_video_mode(host_fp, &cmd.session_id, fp, None)
                            .ok()
                    });
                    match resize_display_mode(&target.windows_name, w, h, cmd.fps) {
                        Ok(applied) => active_override = Some(applied),
                        Err(_) => {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({"error": "display_mode_unavailable"}),
                            );
                        }
                    }
                    if cmd.action != "resize" {
                        if let Some(fp) = peer_fp {
                            let target_fps = cmd
                                .fps
                                .unwrap_or(active_override.map(|a| a.2).unwrap_or(before.2));
                            match crate::stream_admin::live_video_mode(
                                host_fp,
                                &cmd.session_id,
                                fp,
                                Some((w, h, target_fps)),
                            ) {
                                Ok(v) => encoded_video = Some(v),
                                Err(_) => {
                                    let _ = resize_display_mode(
                                        &target.windows_name,
                                        before.0,
                                        before.1,
                                        Some(before.2),
                                    );
                                    if let Some(pv) = prev_video {
                                        let _ = crate::stream_admin::live_video_mode(
                                            host_fp,
                                            &cmd.session_id,
                                            fp,
                                            Some(pv),
                                        );
                                    }
                                    return write_json_response(
                                        reader.into_inner(),
                                        409,
                                        &serde_json::json!({"error": "display_mode_unavailable"}),
                                    );
                                }
                            }
                        }
                    }
                }
                "capture" => {
                    if super_screen_active {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "output_protected"}),
                        );
                    }
                    let Some(target) = active_display.as_ref() else {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "outputs_changed"}),
                        );
                    };
                    *ctx.selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(target.device_id.clone());
                    if let Some(fp) = peer_fp {
                        match crate::stream_admin::live_switch_capture(
                            host_fp,
                            &cmd.session_id,
                            fp,
                            &target.device_id,
                            None,
                        ) {
                            Ok(v) => encoded_video = Some(v),
                            Err(err) => {
                                if err.to_string().contains("failed with HTTP")
                                    || crate::stream_admin::get_stream_state(host_fp).is_ok()
                                {
                                    return write_json_response(
                                        reader.into_inner(),
                                        409,
                                        &serde_json::json!({
                                            "error": "outputs_changed",
                                            "detail": err.to_string(),
                                        }),
                                    );
                                }
                            }
                        }
                    }
                }
                "extend-virtual" => {
                    snapshot_physical_recovery_if_missing(ctx.recovery.as_ref());
                    let vdd = inspect_vdd(None);
                    let via_admin = peer_fp.is_some_and(|fp| {
                        crate::stream_admin::virtual_display_enable(host_fp, &cmd.session_id, fp)
                            .is_ok()
                    });
                    if !via_admin {
                        if vdd.installed && !vdd.enabled {
                            if set_vdd_enabled(true).is_err() {
                                return write_json_response(
                                    reader.into_inner(),
                                    409,
                                    &serde_json::json!({"error": "output_unavailable"}),
                                );
                            }
                        } else if !vdd.installed && !has_available_virtual_target() {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({"error": "output_unavailable"}),
                            );
                        }
                    }
                    if !has_available_mttvdd_target() && inspect_vdd(None).enabled {
                        let _ = set_vdd_monitor_count(1);
                    }
                    if !has_available_mttvdd_target() {
                        for _ in 0..15 {
                            std::thread::sleep(Duration::from_millis(100));
                            if has_available_mttvdd_target() {
                                break;
                            }
                        }
                    }
                    *ctx.virtual_extension_active
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = true;
                }
                "close-virtual-extension" => {
                    let pending_before_close =
                        ctx.recovery.as_ref().and_then(|r| r.load_pending());
                    let currently_capturing_virtual =
                        active_display.as_ref().is_some_and(|d| d.is_virtual);
                    let has_active_physical = displays_now.iter().any(|d| !d.is_virtual);

                    // 3-step zero-disconnect order when capture is on the virtual display
                    // or no physical display is currently active:
                    // 1. Wake physical display(s) WHILE keeping virtual display alive; pick physical target.
                    // 2. Live hot-switch capture onto the physical display FIRST.
                    // 3. ONLY AFTER live_switch_capture succeeds, detach/disable virtual display.
                    if currently_capturing_virtual || !has_active_physical {
                        let outcome = match prepare_physical_return(
                            None,
                            None,
                            None,
                            None,
                            ctx.recovery.as_ref(),
                        ) {
                            Ok(o) => o,
                            Err(err) => {
                                return write_json_response(
                                    reader.into_inner(),
                                    409,
                                    &serde_json::json!({
                                        "error": "output_restore_pending",
                                        "detail": err.to_string(),
                                    }),
                                );
                            }
                        };
                        if let Some(fp) = peer_fp {
                            match live_switch_capture_with_retry(
                                host_fp,
                                &cmd.session_id,
                                fp,
                                &outcome.active_display_id,
                                Some((outcome.width, outcome.height, outcome.fps)),
                            ) {
                                Ok(v) => encoded_video = Some(v),
                                Err(err) => {
                                    if err.to_string().contains("failed with HTTP")
                                        || crate::stream_admin::get_stream_state(host_fp).is_ok()
                                    {
                                        return write_json_response(
                                            reader.into_inner(),
                                            409,
                                            &serde_json::json!({
                                                "error": "outputs_changed",
                                                "detail": err.to_string(),
                                            }),
                                        );
                                    }
                                }
                            }
                        }
                        *ctx.selected_display_id
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) =
                            Some(outcome.active_display_id.clone());
                        active_display = outcome
                            .displays
                            .iter()
                            .find(|d| {
                                d.device_id == outcome.active_display_id
                                    || d.windows_name == outcome.windows_name
                            })
                            .cloned();
                        active_override = Some((outcome.width, outcome.height, outcome.fps));
                    }

                    *ctx.virtual_extension_active
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = false;
                    *ctx.exclusive_display
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = false;
                    *ctx.super_screen_virtual_preexisting
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = false;
                    finalize_physical_return(
                        host_fp,
                        true,
                        pending_before_close.as_ref(),
                        ctx.recovery.as_ref(),
                    );
                }
                "enter-super-screen" => {
                    let virtual_was_preexisting = detect_preexisting_virtual_display(
                        *ctx.virtual_extension_active
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()),
                        &ctx.current_displays(),
                        crate::stream_admin::virtual_display_status(host_fp)
                            .ok()
                            .is_some_and(|s| s.enabled),
                        inspect_vdd(None).enabled,
                    );
                    *ctx.super_screen_virtual_preexisting
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = virtual_was_preexisting;
                    let admin_enabled = peer_fp.is_some_and(|fp| {
                        crate::stream_admin::virtual_display_enable(
                            host_fp,
                            &cmd.session_id,
                            fp,
                        )
                        .is_ok()
                    });
                    if !admin_enabled && !has_available_mttvdd_target() {
                        let vdd = inspect_vdd(None);
                        if vdd.installed && !vdd.enabled {
                            let _ = set_vdd_enabled(true);
                        }
                    }
                    if !has_available_mttvdd_target() && inspect_vdd(None).enabled {
                        let _ = set_vdd_monitor_count(1);
                    }
                    // Wait briefly for Windows to attach the newly enabled MttVDD virtual display.
                    if !has_available_mttvdd_target() {
                        for _ in 0..30 {
                            std::thread::sleep(Duration::from_millis(100));
                            if has_available_mttvdd_target() {
                                break;
                            }
                        }
                    }
                    // Pre-switch live capture to the MttVDD virtual display BEFORE turning off
                    // physical monitors so DXGI never loses its active output mid-switch.
                    if let Some(fp) = peer_fp {
                        if let Some(pre_virt) = enumerate_displays()
                            .into_iter()
                            .find(|d| d.is_virtual)
                        {
                            let pre_mode = match (cmd.width, cmd.height) {
                                (Some(w), Some(h)) => Some((w, h, cmd.fps.unwrap_or(pre_virt.refresh_rate.max(60)))),
                                _ => None,
                            };
                            if let Ok(v) = live_switch_capture_with_retry(
                                host_fp,
                                &cmd.session_id,
                                fp,
                                &pre_virt.device_id,
                                pre_mode,
                            ) {
                                encoded_video = Some(v);
                            }
                        }
                    }
                    match enter_super_screen_with_preexisting(
                        cmd.width,
                        cmd.height,
                        cmd.fps,
                        None,
                        ctx.recovery.as_ref(),
                        Some(virtual_was_preexisting),
                    ) {
                        Ok(outcome) => {
                            *ctx.exclusive_display
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = true;
                            *ctx.selected_display_id
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) =
                                Some(outcome.active_display_id.clone());
                            active_display = outcome
                                .displays
                                .iter()
                                .find(|d| {
                                    d.device_id == outcome.active_display_id
                                        || d.windows_name == outcome.windows_name
                                })
                                .cloned();
                            active_override =
                                Some((outcome.width, outcome.height, outcome.fps));
                            if let Some(fp) = peer_fp {
                                match live_switch_capture_with_retry(
                                    host_fp,
                                    &cmd.session_id,
                                    fp,
                                    &outcome.active_display_id,
                                    Some((outcome.width, outcome.height, outcome.fps)),
                                ) {
                                    Ok(v) => encoded_video = Some(v),
                                    Err(err) => {
                                        if err.to_string().contains("failed with HTTP")
                                            || crate::stream_admin::get_stream_state(host_fp).is_ok()
                                        {
                                            return write_json_response(
                                                reader.into_inner(),
                                                409,
                                                &serde_json::json!({
                                                    "error": "outputs_changed",
                                                    "detail": err.to_string(),
                                                }),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({
                                    "error": "output_unavailable",
                                    "detail": err.to_string(),
                                }),
                            );
                        }
                    }
                }
                "exit-super-screen" => {
                    let pending_before_exit = ctx.recovery.as_ref().and_then(|r| r.load_pending());
                    let virtual_was_preexisting = *ctx
                        .super_screen_virtual_preexisting
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    // 3-step zero-disconnect order:
                    // 1. Activate physical display(s) WHILE keeping virtual display alive; pick physical target.
                    match prepare_physical_return(
                        cmd.key.as_deref(),
                        cmd.width,
                        cmd.height,
                        cmd.fps,
                        ctx.recovery.as_ref(),
                    ) {
                        Ok(mut outcome) => {
                            if let (Some(w), Some(h)) = (cmd.width, cmd.height) {
                                if outcome.width < w || outcome.height < h {
                                    if let Some(target) = outcome.displays.iter().find(|d| {
                                        d.device_id == outcome.active_display_id
                                            || d.windows_name == outcome.windows_name
                                    }) {
                                        if let Some((nw, nh, nfps)) =
                                            ensure_physical_display_not_undersized(
                                                target, w, h, cmd.fps,
                                            )
                                        {
                                            outcome.width = nw;
                                            outcome.height = nh;
                                            outcome.fps = nfps;
                                        }
                                    }
                                }
                            }
                            // 2. Live hot-switch capture onto the physical display FIRST
                            //    (with brief retry while DXGI enumerates newly woken outputs).
                            if let Some(fp) = peer_fp {
                                match live_switch_capture_with_retry(
                                    host_fp,
                                    &cmd.session_id,
                                    fp,
                                    &outcome.active_display_id,
                                    Some((outcome.width, outcome.height, outcome.fps)),
                                ) {
                                    Ok(v) => encoded_video = Some(v),
                                    Err(err) => {
                                        if err.to_string().contains("failed with HTTP")
                                            || crate::stream_admin::get_stream_state(host_fp).is_ok()
                                        {
                                            return write_json_response(
                                                reader.into_inner(),
                                                409,
                                                &serde_json::json!({
                                                    "error": "outputs_changed",
                                                    "detail": err.to_string(),
                                                }),
                                            );
                                        }
                                    }
                                }
                            }
                            // 3. ONLY AFTER live_switch_capture succeeds, detach/disable virtual
                            //    display (unless preexisting) and restore saved primary/DPI scales.
                            *ctx.exclusive_display
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = false;
                            *ctx.super_screen_virtual_preexisting
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) = false;
                            *ctx.selected_display_id
                                .lock()
                                .unwrap_or_else(|e| e.into_inner()) =
                                Some(outcome.active_display_id.clone());
                            active_display = outcome
                                .displays
                                .iter()
                                .find(|d| {
                                    d.device_id == outcome.active_display_id
                                        || d.windows_name == outcome.windows_name
                                })
                                .cloned();
                            active_override =
                                Some((outcome.width, outcome.height, outcome.fps));
                            let teardown_virtual = should_teardown_virtual_on_super_screen_exit(
                                virtual_was_preexisting,
                                pending_before_exit.as_ref(),
                            );
                            finalize_physical_return(
                                host_fp,
                                teardown_virtual,
                                pending_before_exit.as_ref(),
                                ctx.recovery.as_ref(),
                            );
                            if teardown_virtual {
                                *ctx.virtual_extension_active
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner()) = false;
                            }
                        }
                        Err(err) => {
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({
                                    "error": "output_restore_pending",
                                    "detail": err.to_string(),
                                }),
                            );
                        }
                    }
                }
                "enable" => {
                    if super_screen_active {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "output_protected"}),
                        );
                    }
                    let Some(target) = active_display.as_ref() else {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "output_unavailable"}),
                        );
                    };
                    if let Err(err) = activate_exclusive_display(&target.windows_name, false) {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "output_unavailable",
                                "detail": err.to_string(),
                            }),
                        );
                    }
                }
                "disable" => {
                    let Some(target) = target_by_key else {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "output_unavailable"}),
                        );
                    };
                    if displays_now.len() <= 1 {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({
                                "error": "output_protected",
                                "detail": "cannot disable the last remaining active display",
                            }),
                        );
                    }
                    if target.is_virtual && inspect_vdd(None).installed {
                        let _ = set_vdd_enabled(false);
                    } else {
                        let disable_res = if let Some(disabler) = &ctx.display_disabler {
                            disabler(&target.windows_name)
                        } else {
                            disable_display(&target.windows_name)
                        };
                        if let Err(err) = disable_res {
                            let err_msg = err.to_string();
                            let err_code = if err_msg.contains("output_protected") {
                                "output_protected"
                            } else {
                                "output_unavailable"
                            };
                            return write_json_response(
                                reader.into_inner(),
                                409,
                                &serde_json::json!({
                                    "error": err_code,
                                    "detail": err_msg,
                                }),
                            );
                        }
                    }
                    let mut sel_guard = ctx
                        .selected_display_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if sel_guard.as_deref().is_some_and(|sel| {
                        sel.eq_ignore_ascii_case(&target.device_id)
                            || sel.eq_ignore_ascii_case(&target.windows_name)
                    }) {
                        *sel_guard = None;
                    }
                }
                "create" => {
                    let vdd = inspect_vdd(None);
                    if vdd.installed {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "output_protected"}),
                        );
                    }
                    let expected = cmd.expected_count.unwrap_or(0) as u32;
                    let res = if expected == 0 {
                        create_vdd_output().map(|_| ())
                    } else {
                        set_vdd_monitor_count(expected + 1)
                    };
                    if res.is_err() {
                        return write_json_response(
                            reader.into_inner(),
                            409,
                            &serde_json::json!({"error": "creation_unconfirmed"}),
                        );
                    }
                }
                _ => {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_request"}),
                    );
                }
            }

            let updated_displays = ctx.current_displays();
            let inv = build_inventory_with_context(ctx, None);
            let capture_disp = active_display
                .as_ref()
                .and_then(|ad| {
                    updated_displays
                        .iter()
                        .find(|d| d.device_id == ad.device_id || d.windows_name == ad.windows_name)
                })
                .or_else(|| updated_displays.iter().find(|d| d.is_selected))
                .or_else(|| updated_displays.iter().find(|d| d.is_primary))
                .or_else(|| updated_displays.first());

            let capture_key = capture_disp.map(display_key_for);
            let outputs: Vec<serde_json::Value> = updated_displays
                .iter()
                .map(|d| {
                    let k = display_key_for(d);
                    let is_cap = capture_key.as_deref() == Some(k.as_str());
                    serde_json::json!({
                        "key": k,
                        "name": d.name,
                        "active": true,
                        "virtual": d.is_virtual,
                        "capture": is_cap,
                    })
                })
                .collect();

            let capture_desktop = capture_disp.map(|d| {
                let (cw, ch, cf, modes) = match capture_desktop_mode(&d.windows_name) {
                    Ok(snap) => {
                        let (w, h, f) = active_override.unwrap_or((snap.width, snap.height, snap.fps));
                        let ms: Vec<CompanionDisplayMode> = snap
                            .modes
                            .into_iter()
                            .map(|(mw, mh, mf)| CompanionDisplayMode {
                                width: mw,
                                height: mh,
                                fps: mf,
                            })
                            .collect();
                        (w, h, f, ms)
                    }
                    Err(_) => {
                        let (w, h, f) =
                            active_override.unwrap_or((d.width, d.height, d.refresh_rate));
                        (w, h, f, d.modes.clone())
                    }
                };
                serde_json::json!({
                    "key": display_key_for(d),
                    "current": { "width": cw, "height": ch, "fps": cf },
                    "modes": modes,
                })
            });
            let virtual_desktop = capture_disp
                .filter(|d| d.is_virtual)
                .and(capture_desktop.clone());
            let encoded_json = encoded_video
                .or_else(|| {
                    capture_disp.map(|d| {
                        active_override.unwrap_or((d.width, d.height, d.refresh_rate))
                    })
                })
                .map(|(w, h, f)| serde_json::json!({ "width": w, "height": h, "fps": f }));

            let vdd_managed = inv.managed_virtual_display.is_some();
            let super_screen_now = *ctx
                .exclusive_display
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                || ctx
                    .recovery
                    .as_ref()
                    .and_then(|r| r.load_pending())
                    .is_some_and(|e| e.super_screen_active);
            let virtual_ext_active = *ctx
                .virtual_extension_active
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                || (!super_screen_now && updated_displays.iter().any(|d| d.is_virtual))
                || updated_displays
                    .iter()
                    .any(|d| d.is_virtual && !capture_disp.is_some_and(|c| c.windows_name == d.windows_name));

            let mut resp = serde_json::json!({
                "status": "accepted",
                "outputs": outputs,
                "virtualCount": if vdd_managed { serde_json::Value::Null } else { serde_json::json!(updated_displays.iter().filter(|d| d.is_virtual).count()) },
                "createStatus": if vdd_managed { "managed" } else { "ready" },
                "virtualDesktop": virtual_desktop,
                "captureDesktop": capture_desktop,
                "encodedVideo": encoded_json,
                "displays": inv.displays,
                "virtualResolutions": inv.virtual_resolutions,
                "virtualRefreshRates": inv.virtual_refresh_rates,
            });
            if vdd_managed {
                if let Some(obj) = resp.as_object_mut() {
                    obj.insert(
                        "virtualExtension".to_string(),
                        serde_json::json!({
                            "available": true,
                            "active": virtual_ext_active,
                            "capture": capture_disp.is_some_and(|d| d.is_virtual),
                            "deviceId": MANAGED_VIRTUAL_DISPLAY_ID,
                        }),
                    );
                }
            }
            write_json_response(reader.into_inner(), 200, &resp)
        }
        ("POST", "/v1/displays/input-status") => {
            if content_length > MAX_HTTP_BODY_BYTES {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let parsed_val = if content_length > 0 {
                let mut buf = vec![0u8; content_length];
                reader.read_exact(&mut buf)?;
                let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_request"}),
                    );
                };
                Some(val)
            } else {
                None
            };

            let is_mic_probe = parsed_val
                .as_ref()
                .and_then(|v| v.get("action").and_then(|a| a.as_str()))
                == Some("virtualMicrophoneUse");
            if let Some(val) = parsed_val {
                *ctx.last_input_status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(val);
            }

            if is_mic_probe {
                write_json_response(reader.into_inner(), 200, &ctx.microphone_capability_json())
            } else {
                write_json_response(
                    reader.into_inner(),
                    200,
                    &serde_json::json!({"status": "accepted"}),
                )
            }
        }
        ("GET", "/v1/displays/microphone") | ("POST", "/v1/displays/microphone") => {
            if content_length > MAX_HTTP_BODY_BYTES {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            if method == "POST" && content_length > 0 {
                let mut buf = vec![0u8; content_length];
                reader.read_exact(&mut buf)?;
                let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_request"}),
                    );
                };
                let requested = val
                    .get("selectedBackend")
                    .or_else(|| val.get("backend"))
                    .and_then(|v| v.as_str());
                if let Some(backend) = requested {
                    if backend.is_empty() || backend == "auto" {
                        *ctx.microphone_selected_backend
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = None;
                    } else {
                        let supported_backends = ctx.resolved_microphone_backends();
                        if !supported_backends.iter().any(|b| b == backend) {
                            return write_json_response(
                                reader.into_inner(),
                                400,
                                &serde_json::json!({
                                    "error": "unsupported_microphone_backend",
                                    "supported": !supported_backends.is_empty(),
                                    "active": ctx.microphone_active.load(Ordering::Acquire),
                                    "backends": supported_backends,
                                    "selectedBackend": serde_json::Value::Null,
                                    "accepted": false,
                                }),
                            );
                        }
                        *ctx.microphone_selected_backend
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = Some(backend.to_string());
                    }
                }
            }
            write_json_response(reader.into_inner(), 200, &ctx.microphone_capability_json())
        }
        ("GET", "/v1/displays/clipboard") | ("POST", "/v1/displays/clipboard") => {
            if content_length > MAX_CLIPBOARD_BODY_BYTES {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_clipboard"}),
                );
            }
            let parsed_val = if method == "POST" && content_length > 0 {
                let mut buf = vec![0u8; content_length];
                reader.read_exact(&mut buf)?;
                let Ok(val) = serde_json::from_slice::<serde_json::Value>(&buf) else {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_clipboard"}),
                    );
                };
                Some(val)
            } else {
                None
            };

            let incoming_text = parsed_val
                .as_ref()
                .and_then(|v| v.get("text"))
                .and_then(|t| t.as_str());
            let expected_sequence = parsed_val
                .as_ref()
                .and_then(|v| v.get("sequence"))
                .and_then(|s| s.as_u64())
                .and_then(|s| u32::try_from(s).ok());

            if let Some(text) = incoming_text {
                if !is_valid_clipboard_text(text) {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "invalid_clipboard"}),
                    );
                }
            }

            let mut state = ctx
                .clipboard_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut available = true;
            let mut privacy_blocked = false;

            let read_outcome = if let Some(reader) = &ctx.clipboard_reader {
                Some(reader())
            } else if ctx.allow_os_clipboard {
                Some(read_os_clipboard_with_privacy_check())
            } else {
                None
            };

            if let Some(read_res) = read_outcome {
                match read_res {
                    Ok(ClipboardReadOutcome::PrivacyBlocked) => {
                        privacy_blocked = true;
                    }
                    Ok(ClipboardReadOutcome::Text(os_text)) => {
                        let filtered = os_text.filter(|t| is_valid_clipboard_text(t));
                        if filtered != state.text {
                            state.text = filtered;
                            state.sequence = state.sequence.saturating_add(1).max(1);
                            state.updated_at = utc_rfc3339_plus_secs(0);
                        }
                    }
                    Err(_) => {
                        available = false;
                    }
                }
            }

            if let Some(text) = incoming_text {
                let sequence_matches =
                    expected_sequence.is_none_or(|expected| expected == state.sequence);
                if sequence_matches {
                    let write_res = if let Some(writer) = &ctx.clipboard_writer {
                        writer(text)
                    } else if ctx.allow_os_clipboard {
                        set_clipboard_text(text)
                    } else {
                        Ok(())
                    };
                    if let Err(err) = write_res {
                        return write_json_response(
                            reader.into_inner(),
                            503,
                            &serde_json::json!({
                                "error": "clipboard_unavailable",
                                "detail": err.to_string(),
                                "available": false,
                                "applied": false,
                                "accepted": false,
                                "sequence": state.sequence,
                                "updatedAt": state.updated_at,
                            }),
                        );
                    }
                    state.text = Some(text.to_string());
                    state.sequence = state.sequence.saturating_add(1).max(1);
                    state.updated_at = utc_rfc3339_plus_secs(0);
                    return write_json_response(
                        reader.into_inner(),
                        200,
                        &serde_json::json!({
                            "status": "accepted",
                            "accepted": true,
                            "available": true,
                            "applied": true,
                            "privacyBlocked": false,
                            "sequence": state.sequence,
                            "text": serde_json::Value::Null,
                            "updatedAt": state.updated_at,
                        }),
                    );
                }
            }

            let response_text = if privacy_blocked {
                None
            } else {
                state.text.as_deref()
            };
            write_json_response(
                reader.into_inner(),
                200,
                &serde_json::json!({
                    "status": "accepted",
                    "accepted": true,
                    "available": available,
                    "applied": false,
                    "privacyBlocked": privacy_blocked,
                    "sequence": state.sequence,
                    "text": response_text,
                    "updatedAt": state.updated_at,
                }),
            )
        }
        ("GET", "/v1/microphone") => {
            if !paired_tls {
                return write_json_response(
                    reader.into_inner(),
                    403,
                    &serde_json::json!({"error": "paired_tls_required"}),
                );
            }
            let session_id = headers
                .get("x-piulink-session")
                .and_then(|v| uuid::Uuid::parse_str(v).ok());
            let upgrade_ok = headers
                .get("upgrade")
                .is_some_and(|v| v == "piulink-microphone-v1")
                && headers
                    .get("connection")
                    .is_some_and(|v| v.eq_ignore_ascii_case("Upgrade"))
                && session_id.is_some();
            if !upgrade_ok {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_microphone_request"}),
                );
            }
            if let Some(backend) = headers.get("x-piulink-microphone-backend") {
                if backend != "usbip" && backend != "wasapi" {
                    return write_json_response(
                        reader.into_inner(),
                        400,
                        &serde_json::json!({"error": "unsupported_microphone_backend"}),
                    );
                }
            }
            let Some(_slot) = MicrophoneSlotGuard::try_acquire(&ctx.microphone_active) else {
                return write_json_response(
                    reader.into_inner(),
                    409,
                    &serde_json::json!({"error": "microphone_busy"}),
                );
            };
            let output = match RemoteMicrophoneOutput::open() {
                Ok(out) => out,
                Err(_) => {
                    return write_json_response(
                        reader.into_inner(),
                        503,
                        &serde_json::json!({"error": "virtual_microphone_unavailable"}),
                    );
                }
            };
            let encoded_name = base64::engine::general_purpose::STANDARD
                .encode(output.recording_device_name().as_bytes());
            let upgrade_resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Connection: Upgrade\r\n\
                 Upgrade: piulink-microphone-v1\r\n\
                 X-PiuLink-Input: {encoded_name}\r\n\r\n"
            );
            if reader.get_mut().write_all(upgrade_resp.as_bytes()).is_err()
                || reader.get_mut().flush().is_err()
            {
                return Ok(());
            }
            let mut frame = [0u8; FRAME_BYTES];
            let mut frames_until_ack: u8 = 1;
            while reader.read_exact(&mut frame).is_ok() {
                if output.write_frame(&frame).is_err() {
                    break;
                }
                frames_until_ack -= 1;
                if frames_until_ack == 0 {
                    if reader.get_mut().write_all(&[1u8]).is_err()
                        || reader.get_mut().flush().is_err()
                    {
                        break;
                    }
                    frames_until_ack = 5;
                }
            }
            Ok(())
        }
        ("GET", "/v1/ssh") => {
            if !paired_tls && !canonical_peer_ip(peer_ip).is_loopback() {
                return write_json_response(
                    reader.into_inner(),
                    403,
                    &serde_json::json!({"error": "paired_tls_required"}),
                );
            }
            let port = ctx
                .ssh
                .as_ref()
                .map(SshManager::configured_port)
                .unwrap_or(22);
            let username = std::env::var("USERNAME")
                .or_else(|_| std::env::var("USER"))
                .unwrap_or_else(|_| "user".to_string());
            write_json_response(
                reader.into_inner(),
                200,
                &serde_json::json!({"username": username, "port": port, "platform": "windows"}),
            )
        }
        ("POST", "/v1/ssh/authorize") => {
            if !paired_tls && !canonical_peer_ip(peer_ip).is_loopback() {
                return write_json_response(
                    reader.into_inner(),
                    403,
                    &serde_json::json!({"error": "paired_tls_required"}),
                );
            }
            if content_length < 16 || content_length > 4096 {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct SshAuthReq {
                public_key: String,
                device_name: String,
            }
            let Ok(req) = serde_json::from_slice::<SshAuthReq>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            };
            let trimmed_name = req.device_name.trim();
            if trimmed_name.is_empty()
                || trimmed_name.len() > 80
                || trimmed_name.chars().any(char::is_control)
            {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let Some(ssh_mgr) = &ctx.ssh else {
                return write_json_response(
                    reader.into_inner(),
                    403,
                    &serde_json::json!({"error": "authorization_unavailable"}),
                );
            };
            match ssh_mgr.add_key(&req.public_key) {
                Ok(_) => {
                    let username = std::env::var("USERNAME")
                        .or_else(|_| std::env::var("USER"))
                        .unwrap_or_else(|_| "user".to_string());
                    write_json_response(
                        reader.into_inner(),
                        200,
                        &serde_json::json!({
                            "status": "authorized",
                            "username": username,
                            "port": ssh_mgr.configured_port(),
                            "platform": "windows"
                        }),
                    )
                }
                Err(_) => write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                ),
            }
        }
        ("POST", "/v1/transfer/pair") => {
            if !paired_tls {
                return write_json_response(
                    reader.into_inner(),
                    403,
                    &serde_json::json!({"error": "pairing_unavailable"}),
                );
            }
            if content_length < 20 || content_length > 4096 {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let mut buf = vec![0u8; content_length];
            reader.read_exact(&mut buf)?;
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct PairReq {
                transport: Option<String>,
                device_id: String,
                device_name: String,
                #[serde(default)]
                receiver_port: Option<i32>,
            }
            let Ok(req) = serde_json::from_slice::<PairReq>(&buf) else {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            };
            if req.transport.as_deref() != Some("tls-v2") {
                return write_json_response(
                    reader.into_inner(),
                    409,
                    &serde_json::json!({"error": "transfer_update_required"}),
                );
            }
            let name = req.device_name.trim();
            if req.device_id.trim().len() < 8
                || name.is_empty()
                || name.len() > 80
                || name.chars().any(char::is_control)
                || req.receiver_port.is_some_and(|p| !(1..=65535).contains(&p))
            {
                return write_json_response(
                    reader.into_inner(),
                    400,
                    &serde_json::json!({"error": "invalid_request"}),
                );
            }
            let Some(ft) = &ctx.file_transfer else {
                return write_json_response(
                    reader.into_inner(),
                    403,
                    &serde_json::json!({"error": "pairing_unavailable"}),
                );
            };
            match ft.load_or_create() {
                Ok(cfg) => {
                    let peer_ip_str = canonical_peer_ip(peer_ip).to_string();
                    let requested_port = req.receiver_port.map(|p| p as u16);
                    let (final_cfg, effective_port) = if let Some(fp) = peer_fp {
                        match ft.register_paired_peer(
                            req.device_id.trim().to_string(),
                            name.to_string(),
                            peer_ip_str,
                            requested_port,
                            fp.to_string(),
                            cfg.token.clone(),
                        ) {
                            Ok(res) => res,
                            Err(err) => {
                                return write_json_response(
                                    reader.into_inner(),
                                    503,
                                    &serde_json::json!({
                                        "error": "pairing_failed",
                                        "detail": err.to_string(),
                                    }),
                                );
                            }
                        }
                    } else {
                        (cfg, requested_port)
                    };
                    let response = FileTransferPairResponse::ready(
                        &final_cfg,
                        ctx.host_fingerprint.clone(),
                        effective_port,
                    );
                    let response_json = serde_json::to_value(&response).unwrap_or_default();
                    write_json_response(reader.into_inner(), 200, &response_json)
                }
                Err(err) => write_json_response(
                    reader.into_inner(),
                    503,
                    &serde_json::json!({
                        "error": "pairing_failed",
                        "detail": err.to_string(),
                    }),
                ),
            }
        }
        _ => write_json_response(
            reader.into_inner(),
            404,
            &serde_json::json!({"error": "not_found"}),
        ),
    }
}

fn fallback_headless_display() -> CompanionDisplay {
    CompanionDisplay {
        capture_index: 0,
        device_id: "headless-fallback".to_string(),
        name: "Headless Fallback Display".to_string(),
        windows_name: r"\\.\DISPLAY1".to_string(),
        session_output_key: None,
        bounds: Some(CompanionBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }),
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        is_primary: true,
        is_virtual: false,
        scale_percent: Some(100),
        scale_options: vec![100, 125, 150, 175, 200],
        modes: vec![CompanionDisplayMode {
            width: 1920,
            height: 1080,
            fps: 60,
        }],
        is_selected: true,
    }
}

fn deterministic_display_uuid(seed: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(seed.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes).hyphenated().to_string()
}

fn apply_stream_display_ids(
    displays: &mut [CompanionDisplay],
    stream_displays: Option<&[crate::stream_admin::StreamAdminDisplay]>,
) {
    for d in displays.iter_mut() {
        if let Some(sd) = stream_displays.and_then(|list| {
            list.iter()
                .find(|s| !s.display_name.is_empty() && s.display_name.eq_ignore_ascii_case(&d.windows_name))
        }) {
            d.device_id = sd.device_id.clone();
        } else if uuid::Uuid::parse_str(&d.device_id).is_err() {
            let seed = format!("{}|{}", d.windows_name, d.device_id);
            d.device_id = deterministic_display_uuid(&seed);
        }
    }
}

/// Enumerates live active Windows displays using Win32 `EnumDisplayDevicesW` and
/// `EnumDisplaySettingsW(ENUM_CURRENT_SETTINGS)`. Falls back gracefully to a single
/// headless placeholder display only if no active displays exist (e.g. headless / Session 0).
pub fn enumerate_displays() -> Vec<CompanionDisplay> {
    #[cfg(windows)]
    {
        let mut live = enumerate_windows_displays();
        if !live.is_empty() {
            let stream_displays = crate::stream_admin::get_stream_state(None)
                .ok()
                .map(|st| st.displays);
            apply_stream_display_ids(&mut live, stream_displays.as_deref());
            return live;
        }
    }
    vec![fallback_headless_display()]
}

#[cfg(windows)]
fn wide_buf_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_string()
}

fn live_switch_capture_with_retry(
    host_fp: Option<&str>,
    session_id: &str,
    peer_fp: &str,
    output_id: &str,
    desired: Option<(u32, u32, u32)>,
) -> Result<(u32, u32, u32)> {
    let mut last_err = anyhow::anyhow!("not_attempted");
    for attempt in 0..10 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(200));
        }
        match crate::stream_admin::live_switch_capture(
            host_fp,
            session_id,
            peer_fp,
            output_id,
            desired,
        ) {
            Ok(v) => return Ok(v),
            Err(err) => {
                let retryable = err.to_string().contains("failed with HTTP")
                    || crate::stream_admin::get_stream_state(host_fp).is_ok();
                last_err = err;
                if !retryable {
                    break;
                }
            }
        }
    }
    Err(last_err)
}

#[cfg(windows)]
fn detect_preexisting_virtual_display(
    virtual_extension_active: bool,
    displays: &[CompanionDisplay],
    managed_vdd_active: bool,
    _vdd_enabled: bool,
) -> bool {
    // An idle-enabled MttVDD PnP device (SETDISPLAYCOUNT 0) is NOT an attached
    // virtual desktop display; only treat it as preexisting when a virtual
    // monitor is actually active or extension mode is explicitly on.
    virtual_extension_active
        || managed_vdd_active
        || displays.iter().any(|d| d.is_virtual)
}

fn is_virtual_display_descriptor(adapter: &str, monitor: &str, device_id: &str) -> bool {
    let combined = format!(
        "{} {} {}",
        adapter.to_ascii_lowercase(),
        monitor.to_ascii_lowercase(),
        device_id.to_ascii_lowercase()
    );
    [
        "virtual",
        "mttvdd",
        "vdd",
        "idd",
        "indirect display",
        "parsec",
        "spacedesk",
        "sudoscreen",
        "gameviewer",
    ]
    .iter()
    .any(|kw| combined.contains(kw))
}

#[cfg(windows)]
fn enumerate_windows_displays() -> Vec<CompanionDisplay> {
    use std::collections::BTreeSet;
    use std::mem::size_of;
    use std::ptr::null;
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplayDevicesW, EnumDisplaySettingsW, DEVMODEW, DISPLAY_DEVICEW,
        DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_MIRRORING_DRIVER, DISPLAY_DEVICE_PRIMARY_DEVICE,
        ENUM_CURRENT_SETTINGS,
    };

    let output_keys = active_session_output_keys();
    let mut displays = Vec::new();
    let mut dev_num: u32 = 0;

    loop {
        let mut dd: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        dd.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        let ok = unsafe { EnumDisplayDevicesW(null(), dev_num, &mut dd, 0) };
        if ok == 0 {
            break;
        }
        dev_num = dev_num.saturating_add(1);

        let flags = dd.StateFlags;
        if (flags & DISPLAY_DEVICE_ACTIVE) == 0 || (flags & DISPLAY_DEVICE_MIRRORING_DRIVER) != 0 {
            continue;
        }

        let windows_name = wide_buf_to_string(&dd.DeviceName);
        if windows_name.is_empty() {
            continue;
        }
        let adapter_name = wide_buf_to_string(&dd.DeviceString);
        let adapter_device_id = wide_buf_to_string(&dd.DeviceID);

        let mut devmode: DEVMODEW = unsafe { std::mem::zeroed() };
        devmode.dmSize = size_of::<DEVMODEW>() as u16;
        let mode_ok = unsafe {
            EnumDisplaySettingsW(dd.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut devmode)
        };
        if mode_ok == 0 || devmode.dmPelsWidth == 0 || devmode.dmPelsHeight == 0 {
            continue;
        }

        let width = devmode.dmPelsWidth;
        let height = devmode.dmPelsHeight;
        let refresh_rate = if devmode.dmDisplayFrequency <= 1 {
            60
        } else {
            devmode.dmDisplayFrequency
        };

        // Query attached monitor descriptor (index 0) for friendly name & hardware DeviceID.
        let mut monitor: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        monitor.cb = size_of::<DISPLAY_DEVICEW>() as u32;
        let has_monitor =
            unsafe { EnumDisplayDevicesW(dd.DeviceName.as_ptr(), 0, &mut monitor, 0) } != 0;
        let monitor_name = if has_monitor {
            wide_buf_to_string(&monitor.DeviceString)
        } else {
            String::new()
        };
        let monitor_device_id = if has_monitor {
            wide_buf_to_string(&monitor.DeviceID)
        } else {
            String::new()
        };

        let device_id = if !monitor_device_id.is_empty() {
            monitor_device_id
        } else if !adapter_device_id.is_empty() {
            adapter_device_id
        } else {
            windows_name.clone()
        };

        let short_win_name = windows_name.trim_start_matches(r"\\.\");
        let name = if !monitor_name.is_empty()
            && !monitor_name.eq_ignore_ascii_case("Generic PnP Monitor")
        {
            monitor_name.clone()
        } else if !adapter_name.is_empty() {
            format!("{short_win_name} ({adapter_name})")
        } else {
            short_win_name.to_string()
        };

        let is_primary = (flags & DISPLAY_DEVICE_PRIMARY_DEVICE) != 0;
        let is_virtual = is_virtual_display_descriptor(&adapter_name, &monitor_name, &device_id);

        // Enumerate unique supported modes (deduplicated, capped at 32, always including current).
        let mut mode_set: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
        mode_set.insert((width, height, refresh_rate));
        let mut mode_idx: u32 = 0;
        while mode_idx < 512 {
            let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
            dm.dmSize = size_of::<DEVMODEW>() as u16;
            if unsafe { EnumDisplaySettingsW(dd.DeviceName.as_ptr(), mode_idx, &mut dm) } == 0 {
                break;
            }
            mode_idx += 1;
            if dm.dmPelsWidth >= 640 && dm.dmPelsHeight >= 480 && dm.dmDisplayFrequency >= 30 {
                mode_set.insert((dm.dmPelsWidth, dm.dmPelsHeight, dm.dmDisplayFrequency));
            }
        }
        let mut modes: Vec<CompanionDisplayMode> = mode_set
            .into_iter()
            .rev()
            .take(32)
            .map(|(w, h, fps)| CompanionDisplayMode {
                width: w,
                height: h,
                fps,
            })
            .collect();
        if !modes
            .iter()
            .any(|m| m.width == width && m.height == height && m.fps == refresh_rate)
        {
            modes.insert(
                0,
                CompanionDisplayMode {
                    width,
                    height,
                    fps: refresh_rate,
                },
            );
        }

        let pos = unsafe { devmode.Anonymous1.Anonymous2.dmPosition };
        let bounds = Some(CompanionBounds {
            x: pos.x,
            y: pos.y,
            width,
            height,
        });
        let session_output_key = output_keys
            .iter()
            .find(|(wname, _)| wname.eq_ignore_ascii_case(&windows_name))
            .map(|(_, key)| key.clone());
        let scale_info = get_display_scale(&windows_name);
        let scale_percent = scale_info.as_ref().map(|s| s.current_percent);
        let scale_options = scale_info
            .map(|s| s.supported_percents)
            .unwrap_or_default();

        let capture_index = displays.len() as u32;
        displays.push(CompanionDisplay {
            capture_index,
            device_id,
            name,
            windows_name,
            session_output_key,
            bounds,
            width,
            height,
            refresh_rate,
            is_primary,
            is_virtual,
            scale_percent,
            scale_options,
            modes,
            is_selected: is_primary,
        });
    }

    if !displays.is_empty() && !displays.iter().any(|d| d.is_primary) {
        displays[0].is_primary = true;
        displays[0].is_selected = true;
    }

    displays
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_guard_caps_at_max_concurrent_connections() {
        let active = Arc::new(AtomicUsize::new(0));
        let mut guards = Vec::new();
        for _ in 0..MAX_CONCURRENT_CONNECTIONS {
            guards.push(
                ConnectionGuard::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS)
                    .expect("within limit"),
            );
        }
        assert!(ConnectionGuard::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS).is_none());
        guards.pop();
        assert!(ConnectionGuard::try_acquire(&active, MAX_CONCURRENT_CONNECTIONS).is_some());
    }

    #[test]
    fn peer_connection_limiter_caps_single_peer_including_ipv4_mapped_ipv6() {
        let limiter = PeerConnectionLimiter::new(MAX_CONNECTIONS_PER_PEER);
        let attacker: IpAddr = "192.0.2.10".parse().unwrap();
        let mapped: IpAddr = "::ffff:192.0.2.10".parse().unwrap();
        let other: IpAddr = "192.0.2.11".parse().unwrap();

        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS_PER_PEER {
            held.push(limiter.try_acquire(attacker).expect("within per-peer cap"));
        }
        assert!(limiter.try_acquire(attacker).is_none());
        assert!(
            limiter.try_acquire(mapped).is_none(),
            "IPv4-mapped IPv6 must share the IPv4 per-peer budget"
        );
        assert_eq!(limiter.active_for(attacker), MAX_CONNECTIONS_PER_PEER);

        let other_guard = limiter
            .try_acquire(other)
            .expect("other peer must keep its own budget");
        drop(held);
        assert_eq!(limiter.active_for(attacker), 0);
        assert!(limiter.try_acquire(mapped).is_some());
        drop(other_guard);
        assert_eq!(limiter.active_for(other), 0);
    }

    #[test]
    fn slowloris_single_peer_cannot_exhaust_companion_server() {
        let fp = "AB".repeat(32);
        let mut server =
            DisplayCompanionServer::start("127.0.0.1:0".parse().unwrap(), fp.clone()).unwrap();
        let addr = server.local_addr();

        // Open more idle connections than MAX_CONNECTIONS_PER_PEER from 127.0.0.1.
        let mut stalled = Vec::new();
        for _ in 0..(MAX_CONNECTIONS_PER_PEER + 4) {
            if let Ok(s) = TcpStream::connect(addr) {
                stalled.push(s);
            }
        }
        thread::sleep(Duration::from_millis(80));

        // After the 3s read timeout evicts the silent attacker sockets, 127.0.0.1 recovers cleanly.
        thread::sleep(Duration::from_millis(3300));
        drop(stalled);

        let mut probe = TcpStream::connect(addr).unwrap();
        probe.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        probe.write_all(&[2]).unwrap();
        let mut got = [0u8; 64];
        probe.read_exact(&mut got).unwrap();
        assert_eq!(std::str::from_utf8(&got).unwrap(), fp);

        server.stop();
    }

    #[test]
    fn apply_stream_display_ids_maps_canonical_uuids_and_falls_back_to_valid_uuid() {
        let mut displays = vec![
            fallback_headless_display(),
            CompanionDisplay {
                capture_index: 1,
                device_id: r"\\?\DISPLAY#DELA1B2#5&1234#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}".to_string(),
                name: "Second Display".to_string(),
                windows_name: r"\\.\DISPLAY2".to_string(),
                session_output_key: None,
                bounds: None,
                width: 2560,
                height: 1440,
                refresh_rate: 60,
                is_primary: false,
                is_virtual: false,
                scale_percent: None,
                scale_options: Vec::new(),
                modes: Vec::new(),
                is_selected: false,
            },
        ];
        let stream_displays = vec![crate::stream_admin::StreamAdminDisplay {
            device_id: "{aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee}".to_string(),
            display_name: r"\\.\DISPLAY1".to_string(),
            friendly_name: "Primary".to_string(),
            is_primary: true,
        }];
        apply_stream_display_ids(&mut displays, Some(&stream_displays));
        assert_eq!(displays[0].device_id, "{aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee}");
        assert!(uuid::Uuid::parse_str(&displays[1].device_id).is_ok());
    }

    #[test]
    fn enumerate_displays_returns_real_live_display_on_windows() {
        let displays = enumerate_displays();
        assert!(!displays.is_empty(), "expected at least one display");
        assert!(
            displays.iter().any(|d| d.is_primary),
            "expected a primary display"
        );
        for d in &displays {
            assert!(d.width > 0 && d.height > 0, "display has zero resolution: {d:?}");
            assert!(d.refresh_rate > 0, "display has zero refresh rate: {d:?}");
            assert!(!d.device_id.is_empty());
            assert!(!d.windows_name.is_empty());
            assert!(!d.modes.is_empty());
        }
    }

    #[derive(Debug)]
    struct AcceptAnyServerCert;

    impl rustls::client::danger::ServerCertVerifier for AcceptAnyServerCert {
        fn verify_server_cert(
            &self,
            _end_entity: &rustls_pki_types::CertificateDer<'_>,
            _intermediates: &[rustls_pki_types::CertificateDer<'_>],
            _server_name: &rustls_pki_types::ServerName<'_>,
            _ocsp: &[u8],
            _now: rustls_pki_types::UnixTime,
        ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &rustls_pki_types::CertificateDer<'_>,
            _dss: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
        {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(
            &self,
            _message: &[u8],
            _cert: &rustls_pki_types::CertificateDer<'_>,
            _dss: &rustls::DigitallySignedStruct,
        ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error>
        {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            #[allow(deprecated)]
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    #[test]
    fn companion_mtls_enforces_paired_cert_and_serves_http_routes() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-mtls-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let auth_path = dir.join("device-access.json");
        let mut auth = DeviceAccessAuthority::open(auth_path).unwrap();
        let host_fp = auth.host_fingerprint().to_string();
        auth.register_device(&client_id.fingerprint_sha256_upper, "Test Tablet", true)
            .unwrap();
        let shared_auth = Arc::new(Mutex::new(auth));

        let ctx = CompanionContext::new(host_fp.clone())
            .with_authority(shared_auth)
            .with_tls_identity(&host_id);
        let mut server =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
                .unwrap();
        let addr = server.local_addr();

        // 1. Unauthenticated plaintext GET /v1/displays -> 403 paired_tls_required
        let mut plain = TcpStream::connect(addr).unwrap();
        plain
            .write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        let mut plain_resp = String::new();
        plain.read_to_string(&mut plain_resp).unwrap();
        assert!(plain_resp.starts_with("HTTP/1.1 403"), "{plain_resp}");
        assert!(plain_resp.contains("paired_tls_required"), "{plain_resp}");

        // 2. Paired mTLS GET /v1/displays -> 200 with hostFingerprint
        let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
        let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
                .with_client_auth_cert(certs, key)
                .unwrap(),
        );
        let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
        let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
        let tcp = TcpStream::connect(addr).unwrap();
        let mut tls = rustls::StreamOwned::new(conn, tcp);
        tls.write_all(b"GET /v1/displays HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .unwrap();
        tls.flush().unwrap();
        let mut tls_resp = String::new();
        let _ = tls.read_to_string(&mut tls_resp);
        assert!(tls_resp.starts_with("HTTP/1.1 200"), "{tls_resp}");
        assert!(tls_resp.contains(&host_fp), "{tls_resp}");

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn approved_once_peer_in_state_json_can_read_displays() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-companion-approved-once-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let auth_path = dir.join("device-access.json");
        let mut auth = DeviceAccessAuthority::open(auth_path.clone()).unwrap();
        // Simulate an approved-once device: registered in device-access.json with trusted=false.
        auth.register_device(
            &client_id.fingerprint_sha256_upper,
            "Approved Once Phone",
            false,
        )
        .unwrap();
        let state_path = dir.join("state.json");
        // Without state.json enrollment, trusted=false must still be rejected with 403.
        let ctx_unpaired = CompanionContext::new(host_id.fingerprint_sha256_upper.clone())
            .with_authority(Arc::new(Mutex::new(
                DeviceAccessAuthority::open(auth_path.clone()).unwrap(),
            )))
            .with_paired_state_path(state_path.clone())
            .with_tls_identity(&host_id);
        let mut server_unpaired = DisplayCompanionServer::start_with_context(
            "127.0.0.1:0".parse().unwrap(),
            ctx_unpaired,
        )
        .unwrap();
        let (status_before, body_before) = send_mtls_http(
            server_unpaired.local_addr(),
            &client_id,
            "GET",
            "/v1/displays",
            None,
        );
        assert_eq!(status_before, 403, "{body_before}");
        server_unpaired.stop();

        // Once enrolled in state.json (as done on approval), GET /v1/displays must succeed (200).
        let state_json = serde_json::json!({
            "root": {
                "named_devices": [{
                    "name": "Approved Once Phone",
                    "cert": client_id.cert_pem
                }]
            }
        });
        std::fs::write(&state_path, serde_json::to_string(&state_json).unwrap()).unwrap();
        let ctx_paired = CompanionContext::new(host_id.fingerprint_sha256_upper.clone())
            .with_authority(Arc::new(Mutex::new(
                DeviceAccessAuthority::open(auth_path).unwrap(),
            )))
            .with_paired_state_path(state_path)
            .with_tls_identity(&host_id);
        let mut server_paired =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_paired)
                .unwrap();
        let (status_after, body_after) = send_mtls_http(
            server_paired.local_addr(),
            &client_id,
            "GET",
            "/v1/displays",
            None,
        );
        assert_eq!(status_after, 200, "{body_after}");
        server_paired.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn send_mtls_http(
        addr: SocketAddr,
        client_id: &HostTlsIdentity,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
        let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
                .with_client_auth_cert(certs, key)
                .unwrap(),
        );
        let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
        let conn = rustls::ClientConnection::new(client_cfg, server_name).unwrap();
        let tcp = TcpStream::connect(addr).unwrap();
        let mut tls = rustls::StreamOwned::new(conn, tcp);

        let payload = body.map(|v| serde_json::to_vec(v).unwrap());
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
        if let Some(ref p) = payload {
            req.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                p.len()
            ));
        }
        req.push_str("\r\n");
        tls.write_all(req.as_bytes()).unwrap();
        if let Some(ref p) = payload {
            tls.write_all(p).unwrap();
        }
        tls.flush().unwrap();

        let mut resp = String::new();
        let _ = tls.read_to_string(&mut resp);
        let status = resp
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        let body_str = resp
            .split_once("\r\n\r\n")
            .or_else(|| resp.split_once("\n\n"))
            .map(|(_, b)| b)
            .unwrap_or("{}");
        let json: serde_json::Value =
            serde_json::from_str(body_str).unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    fn start_paired_test_server() -> (
        std::path::PathBuf,
        HostTlsIdentity,
        String,
        DisplayCompanionServer,
    ) {
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-parity-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::load_or_create(&dir).unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let mut auth = DeviceAccessAuthority::open(dir.join("device-access.json")).unwrap();
        let host_fp = auth.host_fingerprint().to_string();
        auth.register_device(&client_id.fingerprint_sha256_upper, "Test Tablet", true)
            .unwrap();
        let ctx = CompanionContext::new(host_fp.clone())
            .with_authority(Arc::new(Mutex::new(auth)))
            .with_tls_identity(&host_id);
        let server =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
                .unwrap();
        (dir, client_id, host_fp, server)
    }

    #[test]
    fn get_displays_exposes_full_parity_inventory_fields() {
        let (dir, client_id, host_fp, mut server) = start_paired_test_server();
        let (status, json) = send_mtls_http(server.local_addr(), &client_id, "GET", "/v1/displays", None);
        assert_eq!(status, 200, "{json}");
        assert_eq!(json["hostFingerprint"], host_fp);
        assert!(json["virtualDisplayAvailable"].is_boolean());
        assert!(json["exclusiveDisplay"].is_boolean());
        assert_eq!(json["supportsSessionDisplays"], true);
        assert!(json["supportsSessionOutputKeys"].is_boolean());
        assert_eq!(json["supportsVirtualDesktopResize"], true);
        assert_eq!(json["supportsWindowGathering"], true);
        assert_eq!(json["supportsDisplayScaling"], true);
        assert!(json["virtualResolutions"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(json["virtualRefreshRates"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(json["observedAt"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(json["topologyEpoch"].as_str().map(str::len), Some(64));
        let displays = json["displays"].as_array().unwrap();
        assert!(!displays.is_empty());
        assert!(displays[0]["modes"].is_array());
        assert!(displays[0]["isVirtual"].is_boolean());
        assert!(displays[0]["isSelected"].is_boolean());

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn post_displays_select_validates_parity_rules_and_selects_primary() {
        let (dir, client_id, _, mut server) = start_paired_test_server();
        let addr = server.local_addr();

        // 1. exclusive: true without deviceId -> 400 exclusive_requires_display
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/select",
            Some(&serde_json::json!({ "exclusive": true })),
        );
        assert_eq!(st, 400);
        assert_eq!(j["error"], "exclusive_requires_display");

        // 2. exclusive: false with managed virtual display -> 400 invalid_display
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/select",
            Some(&serde_json::json!({
                "exclusive": false,
                "deviceId": MANAGED_VIRTUAL_DISPLAY_ID
            })),
        );
        assert_eq!(st, 400);
        assert_eq!(j["error"], "invalid_display");

        // 3. gatherWindows with exclusive: true -> 400 invalid_window_target
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/select",
            Some(&serde_json::json!({
                "exclusive": true,
                "deviceId": "11111111-1111-4111-8111-111111111111",
                "gatherWindows": true
            })),
        );
        assert_eq!(st, 400);
        assert_eq!(j["error"], "invalid_window_target");

        // 4. invalid scalePercent -> 400 invalid_display_scale
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/select",
            Some(&serde_json::json!({
                "exclusive": false,
                "deviceId": "11111111-1111-4111-8111-111111111111",
                "scalePercent": 123
            })),
        );
        assert_eq!(st, 400);
        assert_eq!(j["error"], "invalid_display_scale");

        // 5. width/height with exclusive: false -> 400 invalid_resolution
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/select",
            Some(&serde_json::json!({
                "exclusive": false,
                "width": 1920,
                "height": 1080
            })),
        );
        assert_eq!(st, 400);
        assert_eq!(j["error"], "invalid_resolution");

        // 6. valid non-exclusive selection -> 200 ready
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/select",
            Some(&serde_json::json!({
                "exclusive": false,
                "requestId": "22222222-2222-4222-8222-222222222222"
            })),
        );
        assert_eq!(st, 200, "{j}");
        assert_eq!(j["status"], "ready");
        assert_eq!(j["requestId"], "22222222-2222-4222-8222-222222222222");
        assert!(j["expiresAt"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(j["selectedDisplayId"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(j.get("displays").is_none());
        assert!(serde_json::to_vec(&j).unwrap().len() <= 4096);

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn post_displays_session_supports_all_actions_and_returns_parity_schema() {
        let (dir, client_id, _, mut server) = start_paired_test_server();
        let addr = server.local_addr();
        let sid = "33333333-3333-4333-8333-333333333333";

        // 1. list -> 200 with outputs, captureDesktop, encodedVideo, displays
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({ "sessionId": sid, "action": "list" })),
        );
        assert_eq!(st, 200, "{j}");
        assert_eq!(j["status"], "accepted");
        assert!(j["outputs"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(j["captureDesktop"]["key"].is_string());
        assert!(j["captureDesktop"]["current"]["width"].as_u64().unwrap_or(0) > 0);
        assert!(j["encodedVideo"]["width"].as_u64().unwrap_or(0) > 0);
        assert!(j["displays"].as_array().is_some_and(|a| !a.is_empty()));

        // 2. stream-mode validation (odd width -> 400)
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "stream-mode",
                "key": "a".repeat(64),
                "width": 1921,
                "height": 1080,
                "fps": 60
            })),
        );
        assert_eq!(st, 400);
        assert_eq!(j["error"], "invalid_request");

        // 3. resize / resize-stream / resize-display-stream validation
        for act in ["resize", "resize-stream", "resize-display-stream"] {
            let (st, j) = send_mtls_http(
                addr,
                &client_id,
                "POST",
                "/v1/displays/session",
                Some(&serde_json::json!({
                    "sessionId": sid,
                    "action": act,
                    "key": "a".repeat(64)
                })),
            );
            assert_eq!(st, 400, "action {act} without width/height");
            assert_eq!(j["error"], "invalid_request");
        }

        // 4. capture -> 200 with active primary display
        let displays = enumerate_displays();
        let primary_id = displays[0].device_id.clone();
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "capture",
                "key": primary_id
            })),
        );
        assert_eq!(st, 200, "{j}");
        assert!(j["outputs"].is_array());

        // 5. enter-super-screen odd width validation -> 400
        let (st, _) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "enter-super-screen",
                "width": 1921,
                "height": 1080
            })),
        );
        assert_eq!(st, 400);

        // 6. enable / disable / create validation
        let (st, _) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "enable",
                "key": "not-64-hex"
            })),
        );
        assert_eq!(st, 400);

        let (st, _) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "disable",
                "key": "not-64-hex"
            })),
        );
        assert_eq!(st, 400);

        let (st, _) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "create",
                "expectedCount": 16
            })),
        );
        assert_eq!(st, 400);

        // 7. unknown action -> 400
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "unknown-action"
            })),
        );
        assert_eq!(st, 400);
        assert_eq!(j["error"], "invalid_request");

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn post_displays_lease_and_aux_routes_work_over_mtls() {
        let (dir, client_id, _, mut server) = start_paired_test_server();
        let addr = server.local_addr();
        let req_id = "44444444-4444-4444-8444-444444444444";

        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/lease",
            Some(&serde_json::json!({ "requestId": req_id, "action": "acquire" })),
        );
        assert_eq!(st, 200);
        assert_eq!(j["status"], "accepted");

        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/lease",
            Some(&serde_json::json!({ "requestId": req_id, "action": "release" })),
        );
        assert_eq!(st, 200);
        assert_eq!(j["status"], "accepted");

        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/input-status",
            Some(&serde_json::json!({ "sessionId": req_id, "action": "viewportPointer" })),
        );
        assert_eq!(st, 200);
        assert_eq!(j["status"], "accepted");

        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/clipboard",
            Some(&serde_json::json!({ "sessionId": req_id, "sequence": 1, "text": "hi" })),
        );
        assert_eq!(st, 200);
        assert_eq!(j["status"], "accepted");

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn send_device_access_tls_proof(
        addr: SocketAddr,
        client_id: &HostTlsIdentity,
        proof: &serde_json::Value,
    ) -> serde_json::Value {
        let mut cert_reader = std::io::Cursor::new(client_id.cert_pem.as_bytes());
        let certs: Vec<_> = rustls_pemfile::certs(&mut cert_reader)
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        let mut key_reader = std::io::Cursor::new(client_id.key_pem.as_bytes());
        let key = rustls_pemfile::private_key(&mut key_reader).unwrap().unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyServerCert))
                .with_client_auth_cert(certs, key)
                .unwrap(),
        );
        let tcp = std::net::TcpStream::connect(addr).unwrap();
        let mut tcp_mut = tcp;
        tcp_mut.write_all(&[0x01]).unwrap();
        tcp_mut.flush().unwrap();
        let server_name = rustls_pki_types::ServerName::try_from("localhost").unwrap();
        let conn = rustls::ClientConnection::new(cfg, server_name).unwrap();
        let mut tls = rustls::StreamOwned::new(conn, tcp_mut);
        let nonce_msg = read_framed_json(&mut tls).unwrap();
        assert!(nonce_msg.get("nonce").and_then(|v| v.as_str()).is_some());
        write_framed_json(&mut tls, proof).unwrap();
        read_framed_json(&mut tls).unwrap()
    }

    #[test]
    fn device_access_owner_approval_never_auto_trusts_without_ui_or_callback() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-approval-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::generate().unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();

        // 1. No callback & no wait timeout -> Declined (never auto-trusts).
        let auth1 = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da1.json")).unwrap(),
        ));
        let ctx1 = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth1.clone())
            .with_tls_identity(&host_id);
        let mut srv1 = DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx1)
            .unwrap();
        let resp1 = send_device_access_tls_proof(
            srv1.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Test Phone", "requestApproval": true }),
        );
        assert_eq!(resp1["status"], "Declined");
        assert!(resp1["launchPermit"].is_null());
        assert!(auth1.lock().unwrap().devices().is_empty());

        // 1b. Without password and without requestApproval -> requires owner approval (never auto-allows "open").
        let resp_no_pw = send_device_access_tls_proof(
            srv1.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Unprompted Phone" }),
        );
        assert_eq!(resp_no_pw["status"], "PasswordRequired");
        assert_eq!(resp_no_pw["method"], "approval");
        assert!(resp_no_pw["launchPermit"].is_null());
        assert!(auth1.lock().unwrap().devices().is_empty());
        srv1.stop();

        // 2. Callback returns Deny -> Declined.
        let auth2 = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da2.json")).unwrap(),
        ));
        let ctx2 = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth2.clone())
            .with_tls_identity(&host_id)
            .with_approval_callback(|_, _| ApprovalDecision::Deny);
        let mut srv2 = DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx2)
            .unwrap();
        let resp2 = send_device_access_tls_proof(
            srv2.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Test Phone", "requestApproval": true }),
        );
        assert_eq!(resp2["status"], "Declined");
        assert!(auth2.lock().unwrap().devices().is_empty());
        srv2.stop();

        // 3. Callback returns AllowOnce -> Authorized with permit, NO persistent trust saved.
        let auth_once = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-once.json")).unwrap(),
        ));
        let ctx_once = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth_once.clone())
            .with_tls_identity(&host_id)
            .with_approval_callback(|_, _| ApprovalDecision::AllowOnce);
        let mut srv_once =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_once)
                .unwrap();
        let resp_once = send_device_access_tls_proof(
            srv_once.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Guest Phone", "requestApproval": true }),
        );
        assert_eq!(resp_once["status"], "Authorized");
        assert_eq!(resp_once["method"], "approval");
        assert!(resp_once["launchPermit"].as_str().is_some());
        assert_eq!(auth_once.lock().unwrap().devices().len(), 1);
        assert!(
            !auth_once.lock().unwrap().devices()[0].trusted,
            "AllowOnce must register with trusted=false and not persist permanent trust"
        );
        srv_once.stop();

        // 4. Callback returns Trust without password -> Authorized, but trusted=false (no auto-trust without password).
        let auth3 = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da3.json")).unwrap(),
        ));
        let ctx3 = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth3.clone())
            .with_tls_identity(&host_id)
            .with_approval_callback(|name, _| {
                if name == "Test Phone" {
                    ApprovalDecision::Trust
                } else {
                    ApprovalDecision::Deny
                }
            });
        let mut srv3 = DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx3)
            .unwrap();
        let resp3 = send_device_access_tls_proof(
            srv3.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Test Phone", "requestApproval": true }),
        );
        assert_eq!(resp3["status"], "Authorized");
        assert_eq!(resp3["method"], "approval");
        assert!(resp3["launchPermit"].as_str().is_some());
        assert_eq!(auth3.lock().unwrap().devices().len(), 1);
        assert!(
            !auth3.lock().unwrap().devices()[0].trusted,
            "Must not persist trusted=true when no host password is set"
        );
        srv3.stop();

        // 5. Approval wait has no timeout: slow owner click still succeeds (AllowOnce).
        let auth_slow = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-slow.json")).unwrap(),
        ));
        let ctx_slow = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth_slow.clone())
            .with_tls_identity(&host_id)
            .with_approval_wait_timeout(Duration::from_millis(40))
            .with_approval_callback(|_, _| {
                std::thread::sleep(Duration::from_millis(90));
                ApprovalDecision::AllowOnce
            });
        let mut srv_slow =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_slow)
                .unwrap();
        let resp_slow = send_device_access_tls_proof(
            srv_slow.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Slow Phone", "requestApproval": true }),
        );
        assert_eq!(resp_slow["status"], "Authorized");
        assert!(resp_slow["launchPermit"].as_str().is_some());
        assert_eq!(auth_slow.lock().unwrap().devices().len(), 1);
        assert!(
            !auth_slow.lock().unwrap().devices()[0].trusted,
            "AllowOnce must register with trusted=false and not persist permanent trust"
        );
        srv_slow.stop();

        // 6. IPC polling approval allows once (trusted = false), and password verification
        // concurrently cancels any pending approval for the same peer.
        let mut auth_ipc_inner =
            DeviceAccessAuthority::open(dir.join("da-ipc.json")).unwrap();
        auth_ipc_inner.set_password(None, "SecretPass123").unwrap();
        let auth_ipc = Arc::new(Mutex::new(auth_ipc_inner));
        let ctx_ipc = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth_ipc.clone())
            .with_tls_identity(&host_id)
            .with_approval_wait_timeout(Duration::from_secs(1));
        let mut srv_ipc =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_ipc)
                .unwrap();
        let ipc_addr = srv_ipc.local_addr();
        let auth_ipc_approver = auth_ipc.clone();
        let approver = std::thread::spawn(move || {
            for _ in 0..40 {
                let pending = auth_ipc_approver.lock().unwrap().pending_approval();
                if let Some(req) = pending {
                    assert!(auth_ipc_approver.lock().unwrap().approve(req.id));
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            panic!("timed out waiting for pending approval");
        });
        let resp_ipc = send_device_access_tls_proof(
            ipc_addr,
            &client_id,
            &serde_json::json!({ "name": "IPC Phone", "requestApproval": true }),
        );
        approver.join().unwrap();
        assert_eq!(resp_ipc["status"], "Authorized");
        assert_eq!(auth_ipc.lock().unwrap().devices().len(), 1);
        assert!(
            !auth_ipc.lock().unwrap().devices()[0].trusted,
            "IPC approval must register with trusted=false"
        );

        // Now start a pending approval and concurrently authenticate with password -> pending approval dismissed!
        let client_id2 = Arc::new(HostTlsIdentity::generate().unwrap());
        let client_id2_clone = client_id2.clone();
        let wait_handle = std::thread::spawn(move || {
            send_device_access_tls_proof(
                ipc_addr,
                &client_id2_clone,
                &serde_json::json!({ "name": "Concurrent Phone", "requestApproval": true }),
            )
        });
        let mut saw_pending = false;
        for _ in 0..40 {
            if auth_ipc.lock().unwrap().pending_approval().is_some() {
                saw_pending = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(saw_pending, "expected pending approval to be registered");
        let resp_pw = send_device_access_tls_proof(
            ipc_addr,
            &client_id2,
            &serde_json::json!({ "name": "Concurrent Phone", "password": "SecretPass123" }),
        );
        assert_eq!(resp_pw["status"], "Authorized");
        assert_eq!(resp_pw["method"], "password");
        assert!(
            auth_ipc.lock().unwrap().pending_approval().is_none(),
            "successful password verification must clear pending approval for the same peer"
        );
        assert!(
            !auth_ipc
                .lock()
                .unwrap()
                .devices()
                .iter()
                .find(|d| d.fingerprint == client_id2.fingerprint_sha256_upper)
                .expect("password-authorized device should be registered")
                .trusted,
            "password verification must NOT auto-grant permanent trust"
        );
        let resp_wait = wait_handle.join().unwrap();
        assert_eq!(resp_wait["status"], "Declined");
        srv_ipc.stop();

        // 7. A removed device whose cert still exists in state.json must NOT be resurrected
        // or auto-trusted on reconnect (neither on Marker 0x01 nor on mTLS HTTP).
        let state_json_path = dir.join("state.json");
        std::fs::write(
            &state_json_path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "root": {
                    "uniqueid": "11111111-2222-3333-4444-555555555555",
                    "named_devices": [{
                        "uuid": "legacy-dev",
                        "name": "Stale Android",
                        "cert": client_id.cert_pem
                    }]
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let mut auth_stale_inner =
            DeviceAccessAuthority::open(dir.join("da-stale.json")).unwrap();
        auth_stale_inner.set_password(None, "SecretPass123").unwrap();
        let auth_stale = Arc::new(Mutex::new(auth_stale_inner));
        let ctx_stale = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth_stale.clone())
            .with_paired_state_path(state_json_path)
            .with_tls_identity(&host_id);
        let mut srv_stale = DisplayCompanionServer::start_with_context(
            "127.0.0.1:0".parse().unwrap(),
            ctx_stale,
        )
        .unwrap();
        let resp_stale = send_device_access_tls_proof(
            srv_stale.local_addr(),
            &client_id,
            &serde_json::json!({ "name": "Stale Android" }),
        );
        assert_eq!(resp_stale["status"], "PasswordRequired");
        assert!(
            auth_stale.lock().unwrap().devices().is_empty(),
            "removed device must not be resurrected from state.json"
        );
        srv_stale.stop();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_preexisting_virtual_display_checks_all_sources() {
        let physical = CompanionDisplay {
            capture_index: 0,
            device_id: "DISP1".to_string(),
            windows_name: r"\\.\DISPLAY1".to_string(),
            session_output_key: None,
            bounds: None,
            name: "Main Monitor".to_string(),
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            is_primary: true,
            is_virtual: false,
            scale_percent: None,
            scale_options: Vec::new(),
            modes: Vec::new(),
            is_selected: true,
        };
        let virtual_disp = CompanionDisplay {
            capture_index: 1,
            device_id: MANAGED_VIRTUAL_DISPLAY_ID.to_string(),
            windows_name: r"\\.\DISPLAY2".to_string(),
            session_output_key: None,
            bounds: None,
            name: "Virtual Display Driver".to_string(),
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            is_primary: false,
            is_virtual: true,
            scale_percent: None,
            scale_options: Vec::new(),
            modes: Vec::new(),
            is_selected: false,
        };
        assert!(!detect_preexisting_virtual_display(
            false,
            std::slice::from_ref(&physical),
            false,
            false
        ));
        assert!(detect_preexisting_virtual_display(
            true,
            std::slice::from_ref(&physical),
            false,
            false
        ));
        assert!(detect_preexisting_virtual_display(
            false,
            &[physical.clone(), virtual_disp],
            false,
            false
        ));
        assert!(detect_preexisting_virtual_display(
            false,
            std::slice::from_ref(&physical),
            true,
            false
        ));
        // Idle-enabled MttVDD PnP driver with no attached virtual display must NOT
        // be treated as a preexisting virtual monitor.
        assert!(!detect_preexisting_virtual_display(
            false,
            std::slice::from_ref(&physical),
            false,
            true
        ));
    }

    #[test]
    fn device_access_register_failure_returns_failure_instead_of_authorized() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-regfail-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::generate().unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        // Device name > 80 UTF-16 code units causes `register_device` to fail.
        let invalid_name = "A".repeat(81);

        // 1. Approval path returns failure (Unavailable) when register_device fails.
        let auth_approval = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-approval.json")).unwrap(),
        ));
        let ctx_approval = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth_approval.clone())
            .with_tls_identity(&host_id)
            .with_approval_callback(|_, _| ApprovalDecision::Trust);
        let mut srv_approval = DisplayCompanionServer::start_with_context(
            "127.0.0.1:0".parse().unwrap(),
            ctx_approval,
        )
        .unwrap();
        let resp_approval = send_device_access_tls_proof(
            srv_approval.local_addr(),
            &client_id,
            &serde_json::json!({ "name": invalid_name, "requestApproval": true }),
        );
        assert_eq!(resp_approval["status"], "Unavailable");
        assert_eq!(resp_approval["method"], "approval");
        assert!(resp_approval["launchPermit"].is_null());
        assert!(auth_approval.lock().unwrap().devices().is_empty());
        srv_approval.stop();

        // 2. Password path returns failure (Unavailable) when register_device fails.
        let mut auth_pw_inner =
            DeviceAccessAuthority::open(dir.join("da-password.json")).unwrap();
        auth_pw_inner.set_password(None, "secret-pass-123").unwrap();
        let auth_pw = Arc::new(Mutex::new(auth_pw_inner));
        let ctx_pw = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth_pw.clone())
            .with_tls_identity(&host_id);
        let mut srv_pw =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_pw)
                .unwrap();
        let resp_pw = send_device_access_tls_proof(
            srv_pw.local_addr(),
            &client_id,
            &serde_json::json!({ "name": invalid_name, "password": "secret-pass-123" }),
        );
        assert_eq!(resp_pw["status"], "Unavailable");
        assert_eq!(resp_pw["method"], "password");
        assert!(resp_pw["launchPermit"].is_null());
        assert!(auth_pw.lock().unwrap().devices().is_empty());
        srv_pw.stop();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_snapshot_round_trip_monotonic_sequence_and_write_error_propagation() {
        let (dir, client_id, _, mut server) = start_paired_test_server();
        let addr = server.local_addr();
        let req_id = "55555555-5555-4555-8555-555555555555";

        // 1. Initial GET returns structured snapshot with sequence 1.
        let (st, initial) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
        assert_eq!(st, 200);
        assert_eq!(initial["sequence"], 1);
        assert!(initial["text"].is_null());
        assert_eq!(initial["applied"], false);
        assert_eq!(initial["available"], true);
        assert_eq!(initial["accepted"], true);
        assert!(initial["updatedAt"].as_str().is_some_and(|s| !s.is_empty()));

        // 2. Matching POST writes clipboard, bumps sequence to 2, sets applied=true and text=null.
        let (st, pushed) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/clipboard",
            Some(&serde_json::json!({
                "sessionId": req_id,
                "sequence": 1,
                "text": "hello-piulink"
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(pushed["sequence"], 2);
        assert_eq!(pushed["applied"], true);
        assert!(pushed["text"].is_null());
        assert_eq!(pushed["available"], true);
        assert_eq!(pushed["accepted"], true);

        // 3. Stale sequence POST does not overwrite and returns current host text with applied=false.
        let (st, conflict) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/clipboard",
            Some(&serde_json::json!({
                "sessionId": req_id,
                "sequence": 1,
                "text": "stale-overwrite"
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(conflict["sequence"], 2);
        assert_eq!(conflict["applied"], false);
        assert_eq!(conflict["text"], "hello-piulink");

        // 4. Subsequent GET returns persisted text and monotonic sequence 2.
        let (st, readback) =
            send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
        assert_eq!(st, 200);
        assert_eq!(readback["sequence"], 2);
        assert_eq!(readback["text"], "hello-piulink");
        assert_eq!(readback["applied"], false);

        server.stop();

        // 5. Write error propagates as HTTP 503 instead of silently returning 200 accepted.
        let host_id = HostTlsIdentity::generate().unwrap();
        let auth = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-clip-err.json")).unwrap(),
        ));
        auth.lock()
            .unwrap()
            .register_device(&client_id.fingerprint_sha256_upper, "ClipClient", true)
            .unwrap();
        let ctx_err = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth)
            .with_tls_identity(&host_id)
            .with_clipboard_writer(|_| anyhow::bail!("clipboard locked by another app"));
        let mut srv_err =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_err)
                .unwrap();
        let (st, err_body) = send_mtls_http(
            srv_err.local_addr(),
            &client_id,
            "POST",
            "/v1/displays/clipboard",
            Some(&serde_json::json!({
                "sessionId": req_id,
                "sequence": 1,
                "text": "fail-write"
            })),
        );
        assert_eq!(st, 503);
        assert_eq!(err_body["error"], "clipboard_unavailable");
        assert_eq!(err_body["applied"], false);
        assert_eq!(err_body["accepted"], false);
        srv_err.stop();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn microphone_capability_get_post_and_input_status_return_structured_json() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-mic-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::generate().unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let auth = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-mic.json")).unwrap(),
        ));
        auth.lock()
            .unwrap()
            .register_device(&client_id.fingerprint_sha256_upper, "MicClient", true)
            .unwrap();
        let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth)
            .with_tls_identity(&host_id)
            .with_microphone_backends(vec!["wasapi".to_string(), "usbip".to_string()]);
        let mut server =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
                .unwrap();
        let addr = server.local_addr();

        let (st, get_cap) =
            send_mtls_http(addr, &client_id, "GET", "/v1/displays/microphone", None);
        assert_eq!(st, 200);
        assert_eq!(get_cap["supported"], true);
        assert_eq!(get_cap["active"], false);
        assert_eq!(get_cap["backends"], serde_json::json!(["wasapi", "usbip"]));
        assert_eq!(get_cap["selectedBackend"], "wasapi");
        assert_eq!(get_cap["accepted"], true);

        let (st, post_cap) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/microphone",
            Some(&serde_json::json!({ "selectedBackend": "usbip" })),
        );
        assert_eq!(st, 200);
        assert_eq!(post_cap["supported"], true);
        assert_eq!(post_cap["selectedBackend"], "usbip");
        assert_eq!(post_cap["accepted"], true);

        let (st, bad_cap) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/microphone",
            Some(&serde_json::json!({ "selectedBackend": "invalid-backend" })),
        );
        assert_eq!(st, 400);
        assert_eq!(bad_cap["error"], "unsupported_microphone_backend");

        let (st, probe) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/input-status",
            Some(&serde_json::json!({
                "sessionId": "66666666-6666-4666-8666-666666666666",
                "action": "virtualMicrophoneUse",
                "capabilitiesOnly": true
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(probe["supported"], true);
        assert_eq!(probe["backends"], serde_json::json!(["wasapi", "usbip"]));
        assert_eq!(probe["selectedBackend"], "usbip");

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_transfer_pair_response_includes_transport_and_client_fields() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-ft-pair-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::generate().unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let auth = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-ft.json")).unwrap(),
        ));
        auth.lock()
            .unwrap()
            .register_device(&client_id.fingerprint_sha256_upper, "TransferClient", true)
            .unwrap();
        let ft = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"));
        let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth)
            .with_tls_identity(&host_id)
            .with_file_transfer(ft);
        let mut server =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
                .unwrap();

        let (st, resp) = send_mtls_http(
            server.local_addr(),
            &client_id,
            "POST",
            "/v1/transfer/pair",
            Some(&serde_json::json!({
                "deviceId": "windows-0123456789abcdef",
                "deviceName": "Test Desktop",
                "transport": "tls-v2",
                "receiverPort": 48013
            })),
        );
        assert_eq!(st, 200);
        assert_eq!(resp["status"], "ready");
        assert_eq!(resp["transport"], "tls-v2");
        assert_eq!(resp["protocol"], "tls-v2");
        assert_eq!(resp["tls"], true);
        assert_eq!(resp["port"], crate::config::FILE_TRANSFER_PORT);
        assert_eq!(resp["receiverPort"], 48013);
        assert_eq!(resp["directoryV1"], false);
        assert_eq!(resp["paired"], true);
        assert_eq!(
            resp["hostFingerprint"],
            host_id.spki_fingerprint_sha256_upper
        );
        let token = resp["token"].as_str().expect("token string");
        assert!((32..=128).contains(&token.len()));

        // Send-only pair omitting receiverPort must preserve previously registered 48013.
        let (st2, resp2) = send_mtls_http(
            server.local_addr(),
            &client_id,
            "POST",
            "/v1/transfer/pair",
            Some(&serde_json::json!({
                "deviceId": "windows-0123456789abcdef",
                "deviceName": "Test Desktop",
                "transport": "tls-v2"
            })),
        );
        assert_eq!(st2, 200);
        assert_eq!(resp2["status"], "ready");
        assert_eq!(resp2["directoryV1"], false);
        assert_eq!(resp2["receiverPort"], 48013);
        let peers = FileTransferManager::new(dir.join("file-transfer.json"), dir.join("staging"))
            .list_peers()
            .unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].port, 48013);

        server.stop();

        // Persistence failure during peer registration must return 503 pairing_failed, never "ready".
        let bad_cfg_dir = dir.join("unwritable-config-dir");
        std::fs::create_dir_all(&bad_cfg_dir).unwrap();
        let ft_bad = FileTransferManager::new(bad_cfg_dir, dir.join("staging-bad"));
        let auth_bad = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-ft-bad.json")).unwrap(),
        ));
        auth_bad
            .lock()
            .unwrap()
            .register_device(&client_id.fingerprint_sha256_upper, "TransferClient", true)
            .unwrap();
        let ctx_bad = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth_bad)
            .with_tls_identity(&host_id)
            .with_file_transfer(ft_bad);
        let mut srv_bad =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx_bad)
                .unwrap();
        let (st_err, err_resp) = send_mtls_http(
            srv_bad.local_addr(),
            &client_id,
            "POST",
            "/v1/transfer/pair",
            Some(&serde_json::json!({
                "deviceId": "windows-0123456789abcdef",
                "deviceName": "Test Desktop",
                "transport": "tls-v2",
                "receiverPort": 48013
            })),
        );
        assert_eq!(st_err, 503);
        assert_eq!(err_resp["error"], "pairing_failed");
        assert_ne!(err_resp["status"], "ready");
        srv_bad.stop();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_privacy_blocked_reads_do_not_leak_sensitive_text() {
        // 1. Unit check: lock-free privacy checker short-circuits before OS clipboard read.
        let reader_called = Arc::new(AtomicBool::new(false));
        let called_clone = reader_called.clone();
        let outcome = read_os_clipboard_with_checker(
            || true,
            move || {
                called_clone.store(true, Ordering::SeqCst);
                Ok(Some("super-secret-password".to_string()))
            },
        )
        .unwrap();
        assert_eq!(outcome, ClipboardReadOutcome::PrivacyBlocked);
        assert!(!reader_called.load(Ordering::SeqCst));

        // 2. Endpoint check: GET/POST /v1/displays/clipboard returns text=null, privacyBlocked=true
        //    and never leaks sensitive text into ClipboardSnapshotState.
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-clip-priv-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::generate().unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let auth = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-clip-priv.json")).unwrap(),
        ));
        auth.lock()
            .unwrap()
            .register_device(&client_id.fingerprint_sha256_upper, "ClipPrivClient", true)
            .unwrap();

        let blocked = Arc::new(AtomicBool::new(true));
        let blocked_for_reader = blocked.clone();
        let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth)
            .with_tls_identity(&host_id)
            .with_clipboard_reader(move || {
                if blocked_for_reader.load(Ordering::SeqCst) {
                    Ok(ClipboardReadOutcome::PrivacyBlocked)
                } else {
                    Ok(ClipboardReadOutcome::Text(Some("public-note".to_string())))
                }
            });
        let clip_state_ref = ctx.clipboard_state.clone();
        let mut server =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
                .unwrap();
        let addr = server.local_addr();

        let (st, resp) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
        assert_eq!(st, 200);
        assert!(resp["text"].is_null());
        assert_eq!(resp["privacyBlocked"], true);
        assert_eq!(resp["available"], true);
        assert!(clip_state_ref.lock().unwrap().text.is_none());

        // Once privacy marker clears, normal text sync resumes.
        blocked.store(false, Ordering::SeqCst);
        let (st2, resp2) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
        assert_eq!(st2, 200);
        assert_eq!(resp2["text"], "public-note");
        assert_eq!(resp2["privacyBlocked"], false);
        assert_eq!(resp2["sequence"], 2);

        // If privacy marker returns later, cached text is still withheld with text=null, privacyBlocked=true.
        blocked.store(true, Ordering::SeqCst);
        let (st3, resp3) = send_mtls_http(addr, &client_id, "GET", "/v1/displays/clipboard", None);
        assert_eq!(st3, 200);
        assert!(resp3["text"].is_null());
        assert_eq!(resp3["privacyBlocked"], true);

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_disable_physical_secondary_monitor_disables_only_target_and_refuses_last() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-comp-disable-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host_id = HostTlsIdentity::generate().unwrap();
        let client_id = HostTlsIdentity::generate().unwrap();
        let auth = Arc::new(Mutex::new(
            DeviceAccessAuthority::open(dir.join("da-disp-dis.json")).unwrap(),
        ));
        auth.lock()
            .unwrap()
            .register_device(&client_id.fingerprint_sha256_upper, "AndroidClient", true)
            .unwrap();

        let key1 = capture_key_hex(r"\\.\DISPLAY1");
        let key2 = capture_key_hex(r"\\.\DISPLAY2");
        let displays_state = Arc::new(Mutex::new(vec![
            CompanionDisplay {
                capture_index: 0,
                device_id: "phys-1".to_string(),
                name: "Primary Monitor".to_string(),
                windows_name: r"\\.\DISPLAY1".to_string(),
                session_output_key: Some(key1.clone()),
                bounds: Some(CompanionBounds {
                    x: 0,
                    y: 0,
                    width: 2560,
                    height: 1440,
                }),
                width: 2560,
                height: 1440,
                refresh_rate: 144,
                is_primary: true,
                is_virtual: false,
                is_selected: true,
                scale_percent: Some(100),
                scale_options: vec![100, 125, 150],
                modes: Vec::new(),
            },
            CompanionDisplay {
                capture_index: 1,
                device_id: "phys-2".to_string(),
                name: "Secondary Monitor".to_string(),
                windows_name: r"\\.\DISPLAY2".to_string(),
                session_output_key: Some(key2.clone()),
                bounds: Some(CompanionBounds {
                    x: 2560,
                    y: 0,
                    width: 1920,
                    height: 1080,
                }),
                width: 1920,
                height: 1080,
                refresh_rate: 60,
                is_primary: false,
                is_virtual: false,
                is_selected: false,
                scale_percent: Some(100),
                scale_options: vec![100, 125, 150],
                modes: Vec::new(),
            },
        ]));
        let disabled_targets: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        let enum_state = displays_state.clone();
        let dis_state = displays_state.clone();
        let dis_log = disabled_targets.clone();

        let ctx = CompanionContext::new(host_id.spki_fingerprint_sha256_upper.clone())
            .with_authority(auth)
            .with_tls_identity(&host_id)
            .with_display_enumerator(move || enum_state.lock().unwrap().clone())
            .with_display_disabler(move |win_name| {
                dis_log.lock().unwrap().push(win_name.to_string());
                let mut guard = dis_state.lock().unwrap();
                let remaining = crate::display_topology::plan_disable_display(
                    guard.clone(),
                    win_name,
                    |d| d.windows_name.clone(),
                )?;
                *guard = remaining;
                Ok(true)
            });
        let mut server =
            DisplayCompanionServer::start_with_context("127.0.0.1:0".parse().unwrap(), ctx)
                .unwrap();
        let addr = server.local_addr();
        let sid = "77777777-7777-4777-8777-777777777777";

        // 1. Disabling unknown key returns 409 output_unavailable without touching any monitor.
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "disable",
                "key": "f".repeat(64)
            })),
        );
        assert_eq!(st, 409);
        assert_eq!(j["error"], "output_unavailable");
        assert!(disabled_targets.lock().unwrap().is_empty());

        // 2. Disabling secondary physical monitor disables ONLY \\.\DISPLAY2 and keeps \\.\DISPLAY1 active.
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "disable",
                "key": key2
            })),
        );
        assert_eq!(st, 200, "{j}");
        assert_eq!(*disabled_targets.lock().unwrap(), vec![r"\\.\DISPLAY2".to_string()]);
        let outputs = j["outputs"].as_array().expect("outputs array");
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0]["key"], key1);
        assert_eq!(outputs[0]["name"], "Primary Monitor");

        // 3. Attempting to disable the last remaining active monitor must be refused with 409 output_protected.
        let (st, j) = send_mtls_http(
            addr,
            &client_id,
            "POST",
            "/v1/displays/session",
            Some(&serde_json::json!({
                "sessionId": sid,
                "action": "disable",
                "key": key1
            })),
        );
        assert_eq!(st, 409);
        assert_eq!(j["error"], "output_protected");
        assert_eq!(disabled_targets.lock().unwrap().len(), 1);

        server.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
