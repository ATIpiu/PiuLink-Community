use super::inventory::utc_rfc3339_plus_secs;
use crate::clipboard::get_clipboard_text;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_CONCURRENT_CONNECTIONS: usize = 24;
pub const MAX_CONNECTIONS_PER_PEER: usize = 6;
pub(super) const DISPLAY_LEASE_TTL: Duration = Duration::from_secs(45);
pub(super) const MAX_HEADER_LINES: usize = 32;
pub(super) const MAX_HEADER_LINE_BYTES: usize = 4096;
pub(super) const MAX_HTTP_BODY_BYTES: usize = 8192;
pub(super) const MAX_CLIPBOARD_UTF16_UNITS: usize = 32 * 1024;
pub(super) const MAX_CLIPBOARD_BODY_BYTES: usize = MAX_CLIPBOARD_UTF16_UNITS * 6 + 256;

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

pub(super) struct ConnectionGuard {
    active: Arc<AtomicUsize>,
}

impl ConnectionGuard {
    pub(super) fn try_acquire(active: &Arc<AtomicUsize>, max: usize) -> Option<Self> {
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

pub(super) fn canonical_peer_ip(ip: IpAddr) -> IpAddr {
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
    pub(super) fn active_for(&self, ip: IpAddr) -> usize {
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
pub(super) struct ActiveDisplayLease {
    pub(super) owner: String,
    pub(super) expires_at: Instant,
}

#[derive(Debug, Clone)]
pub(super) struct ClipboardSnapshotState {
    pub(super) sequence: u32,
    pub(super) text: Option<String>,
    pub(super) updated_at: String,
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

pub(super) fn default_microphone_backends() -> Vec<String> {
    crate::microphone::available_microphone_backends()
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

pub(super) fn read_os_clipboard_with_checker<P, R>(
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

pub(super) fn read_os_clipboard_with_privacy_check() -> anyhow::Result<ClipboardReadOutcome> {
    read_os_clipboard_with_checker(is_windows_clipboard_privacy_blocked, get_clipboard_text)
}

pub(super) fn is_valid_clipboard_text(text: &str) -> bool {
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

    /// Configure the underlying socket for low-latency microphone PCM framing.
    fn set_microphone_streaming_mode(&mut self) -> std::io::Result<()> {
        Ok(())
    }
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


