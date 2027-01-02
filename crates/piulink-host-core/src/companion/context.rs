use super::enumeration::enumerate_displays;
use super::types::*;
use crate::access_authority::DeviceAccessAuthority;
use crate::file_transfer::FileTransferManager;
use crate::recovery::DisplayRecoveryJournal;
use crate::ssh::SshManager;
use crate::tls_identity::{compute_cert_sha256_upper, HostTlsIdentity};
use rustls::ServerConfig;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(super) struct LiveTlsState {
    fingerprint: String,
    tls_config: Option<Arc<ServerConfig>>,
}

#[derive(Debug, Clone)]
pub(super) struct SessionDisplayLease {
    pub peer_fp: Option<String>,
    pub exclusive_display: bool,
    pub virtual_extension_active: bool,
    pub selected_display_id: Option<String>,
    pub last_touched: Instant,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct AuthorizedPeerGrant {
    pub granted_at: Instant,
    pub password_epoch: u64,
    pub temp_password_epoch: u64,
    pub peer_revocation_epoch: u64,
}

const SESSION_DISPLAY_LEASE_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Clone)]
pub struct CompanionContext {
    pub host_fingerprint: String,
    pub host_version: String,
    pub authority: Option<Arc<Mutex<DeviceAccessAuthority>>>,
    pub paired_state_path: Option<std::path::PathBuf>,
    pub recovery: Option<DisplayRecoveryJournal>,
    pub file_transfer: Option<FileTransferManager>,
    pub shared_transfer_dirs: Vec<std::path::PathBuf>,
    pub ssh: Option<SshManager>,
    pub tls_config: Option<Arc<ServerConfig>>,
    pub(super) identity_dir: Option<std::path::PathBuf>,
    pub(super) live_tls: Arc<Mutex<LiveTlsState>>,
    pub allow_os_clipboard: bool,
    pub(super) clipboard_reader:
        Option<Arc<dyn Fn() -> anyhow::Result<ClipboardReadOutcome> + Send + Sync>>,
    pub(super) clipboard_writer: Option<Arc<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>>,
    pub(super) clipboard_state: Arc<Mutex<ClipboardSnapshotState>>,
    pub(super) clipboard_write_lock: Arc<Mutex<()>>,
    pub(super) display_enumerator: Option<Arc<dyn Fn() -> Vec<CompanionDisplay> + Send + Sync>>,
    pub(super) display_disabler: Option<Arc<dyn Fn(&str) -> anyhow::Result<bool> + Send + Sync>>,
    pub(super) exclusive_display_activator:
        Option<Arc<dyn Fn(&str, bool) -> anyhow::Result<bool> + Send + Sync>>,
    pub(super) virtual_display_disabler:
        Option<Arc<dyn Fn() -> anyhow::Result<()> + Send + Sync>>,
    pub(super) terminal_handler: Option<TerminalRouteHandler>,
    pub approval_callback: Option<Arc<dyn Fn(&str, &str) -> ApprovalDecision + Send + Sync>>,
    pub approval_wait_timeout: Duration,
    pub last_input_status: Arc<Mutex<Option<serde_json::Value>>>,
    pub last_session_displays: Arc<Mutex<Option<serde_json::Value>>>,
    pub(super) lease: Arc<Mutex<Option<ActiveDisplayLease>>>,
    pub(super) selected_display_id: Arc<Mutex<Option<String>>>,
    pub(super) exclusive_display: Arc<Mutex<bool>>,
    pub(super) virtual_extension_active: Arc<Mutex<bool>>,
    pub(super) super_screen_virtual_preexisting: Arc<Mutex<bool>>,
    pub(super) session_display_leases: Arc<Mutex<HashMap<String, SessionDisplayLease>>>,
    pub(super) session_displays_lock: Arc<Mutex<()>>,
    pub(super) resize_owner: Arc<Mutex<Option<super::auto_fit::ResizeOwnerLease>>>,
    pub(super) microphone_active: Arc<AtomicBool>,
    pub(super) microphone_backends: Option<Vec<String>>,
    pub(super) microphone_selected_backend: Arc<Mutex<Option<String>>>,
    pub(super) microphone_active_backend: Arc<Mutex<Option<String>>>,
    pub(super) microphone_active_usb_probe:
        Arc<Mutex<Option<Arc<dyn Fn() -> bool + Send + Sync>>>>,
    pub(super) microphone_in_use_probe: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub(super) text_focus_probe: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    pub(crate) authorized_peers: Arc<Mutex<HashMap<String, AuthorizedPeerGrant>>>,
    #[cfg(test)]
    pub(super) test_arm_stream_launch:
        Option<Arc<dyn Fn(&str, &str, std::net::IpAddr) -> anyhow::Result<()> + Send + Sync>>,
    #[cfg(test)]
    pub(super) test_prepare_display_lease: Option<
        Arc<
            dyn Fn(&str, &str, bool, Option<&str>, Option<&str>, bool) -> anyhow::Result<bool>
                + Send
                + Sync,
        >,
    >,
    #[cfg(test)]
    pub(super) test_get_stream_state:
        Option<Arc<dyn Fn() -> anyhow::Result<crate::stream_admin::StreamHostState> + Send + Sync>>,
}

impl CompanionContext {
    pub fn new(host_fingerprint: impl Into<String>) -> Self {
        let host_fingerprint = host_fingerprint.into();
        let tls_config = HostTlsIdentity::generate()
            .ok()
            .and_then(|id| id.build_server_config().ok());
        let live_tls = Arc::new(Mutex::new(LiveTlsState {
            fingerprint: host_fingerprint.clone(),
            tls_config: tls_config.clone(),
        }));
        Self {
            host_fingerprint,
            host_version: env!("CARGO_PKG_VERSION").to_string(),
            authority: None,
            paired_state_path: None,
            recovery: None,
            file_transfer: None,
            shared_transfer_dirs: Vec::new(),
            ssh: None,
            tls_config,
            identity_dir: None,
            live_tls,
            allow_os_clipboard: false,
            clipboard_reader: None,
            clipboard_writer: None,
            clipboard_state: Arc::new(Mutex::new(ClipboardSnapshotState::default())),
            clipboard_write_lock: Arc::new(Mutex::new(())),
            display_enumerator: None,
            display_disabler: None,
            exclusive_display_activator: None,
            virtual_display_disabler: None,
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
            session_display_leases: Arc::new(Mutex::new(HashMap::new())),
            session_displays_lock: Arc::new(Mutex::new(())),
            resize_owner: Arc::new(Mutex::new(None)),
            microphone_active: Arc::new(AtomicBool::new(false)),
            microphone_backends: None,
            microphone_selected_backend: Arc::new(Mutex::new(None)),
            microphone_active_backend: Arc::new(Mutex::new(None)),
            microphone_active_usb_probe: Arc::new(Mutex::new(None)),
            microphone_in_use_probe: None,
            text_focus_probe: None,
            authorized_peers: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            test_arm_stream_launch: None,
            #[cfg(test)]
            test_prepare_display_lease: None,
            #[cfg(test)]
            test_get_stream_state: None,
        }
    }

    pub fn has_active_lease(&self) -> bool {
        let now = Instant::now();
        self.lease
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|l| l.expires_at > now)
    }

    fn sync_aggregate_display_flags(&self, leases: &HashMap<String, SessionDisplayLease>) {
        let any_excl = leases.values().any(|l| l.exclusive_display);
        let any_virt = leases.values().any(|l| l.virtual_extension_active);
        *self.exclusive_display.lock().unwrap_or_else(|e| e.into_inner()) = any_excl;
        *self
            .virtual_extension_active
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = any_virt;
    }

    fn prune_stale_display_leases_locked(leases: &mut HashMap<String, SessionDisplayLease>) -> bool {
        let before = leases.len();
        let now = Instant::now();
        leases.retain(|_, lease| now.saturating_duration_since(lease.last_touched) < SESSION_DISPLAY_LEASE_TTL);
        leases.len() != before
    }

    /// Refreshes `last_touched` for an active `session_id` display lease if present,
    /// pruning any expired leases and keeping aggregate flags in sync.
    pub(super) fn touch_session_display_lease(&self, session_id: &str) {
        let mut leases = self
            .session_display_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let pruned = Self::prune_stale_display_leases_locked(&mut leases);
        let key = session_id.trim().to_ascii_lowercase();
        if let Some(entry) = leases.get_mut(&key) {
            entry.last_touched = Instant::now();
        }
        if pruned {
            self.sync_aggregate_display_flags(&leases);
        }
    }

    /// Returns `Some(other_session_id)` if a different active session currently holds an
    /// exclusive display lease (Super Screen or exclusive output focus).
    pub(super) fn other_session_holds_exclusive(&self, session_id: &str) -> Option<String> {
        let mut leases = self
            .session_display_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if Self::prune_stale_display_leases_locked(&mut leases) {
            self.sync_aggregate_display_flags(&leases);
        }
        leases
            .iter()
            .find(|(sid, lease)| !sid.eq_ignore_ascii_case(session_id) && lease.exclusive_display)
            .map(|(sid, _)| sid.clone())
    }

    /// Returns `true` if another active session currently relies on a virtual display
    /// (either via `extend-virtual` or `exclusive_display` / Super Screen).
    pub(super) fn other_session_holds_virtual(&self, session_id: &str) -> bool {
        let mut leases = self
            .session_display_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if Self::prune_stale_display_leases_locked(&mut leases) {
            self.sync_aggregate_display_flags(&leases);
        }
        leases.iter().any(|(sid, lease)| {
            !sid.eq_ignore_ascii_case(session_id)
                && (lease.virtual_extension_active || lease.exclusive_display)
        })
    }

    /// Returns the number of distinct active sessions currently holding a virtual display lease.
    pub(super) fn active_virtual_lease_count(&self) -> usize {
        let mut leases = self
            .session_display_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if Self::prune_stale_display_leases_locked(&mut leases) {
            self.sync_aggregate_display_flags(&leases);
        }
        leases
            .values()
            .filter(|lease| lease.virtual_extension_active || lease.exclusive_display)
            .count()
    }

    /// Updates or inserts the per-session display lease for `session_id` and recalculates
    /// aggregate `exclusive_display` / `virtual_extension_active` flags.
    pub(super) fn upsert_session_display_lease(
        &self,
        session_id: &str,
        peer_fp: Option<&str>,
        exclusive: Option<bool>,
        virtual_ext: Option<bool>,
        selected_display: Option<Option<String>>,
    ) {
        let mut leases = self
            .session_display_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Self::prune_stale_display_leases_locked(&mut leases);
        let key = session_id.trim().to_ascii_lowercase();
        let entry = leases.entry(key.clone()).or_insert_with(|| SessionDisplayLease {
            peer_fp: peer_fp.map(str::to_string),
            exclusive_display: false,
            virtual_extension_active: false,
            selected_display_id: None,
            last_touched: Instant::now(),
        });
        if let Some(fp) = peer_fp {
            entry.peer_fp = Some(fp.to_string());
        }
        if let Some(ex) = exclusive {
            entry.exclusive_display = ex;
        }
        if let Some(ve) = virtual_ext {
            entry.virtual_extension_active = ve;
        }
        if let Some(sel) = selected_display {
            entry.selected_display_id = sel;
        }
        entry.last_touched = Instant::now();
        if !entry.exclusive_display && !entry.virtual_extension_active && entry.selected_display_id.is_none() {
            leases.remove(&key);
        }
        self.sync_aggregate_display_flags(&leases);
    }

    /// Releases the display lease owned by `session_id` and recalculates aggregate flags.
    pub(super) fn release_session_display_lease(&self, session_id: &str) {
        let mut leases = self
            .session_display_leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Self::prune_stale_display_leases_locked(&mut leases);
        leases.remove(&session_id.trim().to_ascii_lowercase());
        self.sync_aggregate_display_flags(&leases);
    }

    pub(super) fn arm_stream_launch(
        &self,
        request_id: &str,
        peer_fp: &str,
        peer_ip: std::net::IpAddr,
    ) -> anyhow::Result<()> {
        #[cfg(test)]
        if let Some(hook) = &self.test_arm_stream_launch {
            return hook(request_id, peer_fp, peer_ip);
        }
        crate::stream_admin::arm_stream_launch(
            Some(self.host_fingerprint.as_str()),
            request_id,
            peer_fp,
            peer_ip,
        )
    }

    pub(super) fn prepare_display_lease_shared(
        &self,
        request_id: &str,
        peer_fp: &str,
        ready: bool,
        output_name: Option<&str>,
        mode: Option<&str>,
        shared: bool,
    ) -> anyhow::Result<bool> {
        #[cfg(test)]
        if let Some(hook) = &self.test_prepare_display_lease {
            return hook(request_id, peer_fp, ready, output_name, mode, shared);
        }
        crate::stream_admin::prepare_display_lease_shared(
            Some(self.host_fingerprint.as_str()),
            request_id,
            peer_fp,
            ready,
            output_name,
            mode,
            shared,
        )
    }

    pub(super) fn get_stream_state(&self) -> anyhow::Result<crate::stream_admin::StreamHostState> {
        #[cfg(test)]
        if let Some(hook) = &self.test_get_stream_state {
            return hook();
        }
        crate::stream_admin::get_stream_state(Some(self.host_fingerprint.as_str()))
    }

    pub fn with_host_version(mut self, version: impl Into<String>) -> Self {
        let trimmed = version.into();
        if !trimmed.trim().is_empty() {
            self.host_version = trimmed;
        }
        self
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

    pub fn with_exclusive_display_activator<F>(mut self, activator: F) -> Self
    where
        F: Fn(&str, bool) -> anyhow::Result<bool> + Send + Sync + 'static,
    {
        self.exclusive_display_activator = Some(Arc::new(activator));
        self
    }

    pub fn with_virtual_display_disabler<F>(mut self, disabler: F) -> Self
    where
        F: Fn() -> anyhow::Result<()> + Send + Sync + 'static,
    {
        self.virtual_display_disabler = Some(Arc::new(disabler));
        self
    }

    #[cfg(test)]
    pub(crate) fn with_virtual_extension_active(self, active: bool) -> Self {
        *self
            .virtual_extension_active
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = active;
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

    pub(super) fn current_displays(&self) -> Vec<CompanionDisplay> {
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

    pub fn with_microphone_in_use_probe<F>(mut self, probe: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.microphone_in_use_probe = Some(Arc::new(probe));
        self
    }

    pub fn with_text_focus_probe<F>(mut self, probe: F) -> Self
    where
        F: Fn() -> bool + Send + Sync + 'static,
    {
        self.text_focus_probe = Some(Arc::new(probe));
        self
    }

    pub(super) fn resolved_microphone_backends(&self) -> Vec<String> {
        self.microphone_backends
            .clone()
            .unwrap_or_else(default_microphone_backends)
    }

    pub(super) fn microphone_capability_json(&self) -> serde_json::Value {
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

    pub(super) fn microphone_input_status_json(&self, capabilities_only: bool) -> serde_json::Value {
        let backends = self.resolved_microphone_backends();
        let supported = !backends.is_empty();
        let active_backend = self
            .microphone_active_backend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let selected = self
            .microphone_selected_backend
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .filter(|b| backends.iter().any(|item| item == b))
            .or_else(|| backends.first().cloned());
        let active = if capabilities_only || !supported {
            false
        } else if let Some(usb_probe) = self
            .microphone_active_usb_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            usb_probe()
        } else if let Some(probe) = &self.microphone_in_use_probe {
            probe()
        } else if backends.iter().any(|b| b == "wasapi") {
            crate::microphone::is_wasapi_virtual_microphone_in_use()
        } else {
            false
        };
        serde_json::json!({
            "supported": supported,
            "active": active,
            "backends": backends,
            "selectedBackend": selected,
            "backend": active_backend.or(selected),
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
            self.tls_config = Some(cfg.clone());
            if let Ok(mut live) = self.live_tls.lock() {
                live.fingerprint = identity.spki_fingerprint_sha256_upper.clone();
                live.tls_config = Some(cfg);
            }
        }
        self
    }

    pub fn with_identity_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.identity_dir = Some(dir.into());
        self
    }

    /// Returns the active TLS server config and SPKI fingerprint, hot-reloading
    /// `host.pem` / `host-key.pem` if `piulink-stream-host` created or rotated it
    /// after `DisplayCompanionServer` started.
    pub fn live_tls_and_fingerprint(&self) -> (Option<Arc<ServerConfig>>, String) {
        let Some(dir) = &self.identity_dir else {
            return (self.tls_config.clone(), self.host_fingerprint.clone());
        };
        if let Some(stream_id) = HostTlsIdentity::load_stream_cert(dir) {
            let mut live = self.live_tls.lock().unwrap_or_else(|e| e.into_inner());
            if live.fingerprint != stream_id.spki_fingerprint_sha256_upper || live.tls_config.is_none()
            {
                if let Ok(cfg) = stream_id.build_server_config() {
                    live.fingerprint = stream_id.spki_fingerprint_sha256_upper;
                    live.tls_config = Some(cfg);
                    if let Some(authority) = &self.authority {
                        if let Ok(mut auth) = authority.lock() {
                            let _ = auth.set_host_fingerprint(&live.fingerprint);
                        }
                    }
                }
            }
            return (live.tls_config.clone(), live.fingerprint.clone());
        }
        let live = self.live_tls.lock().unwrap_or_else(|e| e.into_inner());
        (live.tls_config.clone(), live.fingerprint.clone())
    }

    pub(super) fn is_paired_in_state_json(&self, fingerprint: &str) -> bool {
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

    /// Records an ephemeral 2-hour Companion authorization grant for `fingerprint`,
    /// bound to the current `password_epoch`, `temp_password_epoch`, and `peer_revocation_epoch`.
    pub fn authorize_peer(&self, fingerprint: &str) {
        let key = fingerprint.trim().to_ascii_uppercase();
        if key.is_empty() {
            return;
        }
        let (password_epoch, temp_password_epoch, peer_revocation_epoch) =
            if let Some(auth) = &self.authority {
                let guard = auth.lock().unwrap_or_else(|e| e.into_inner());
                guard.current_auth_epochs(&key)
            } else {
                (0, 0, 0)
            };
        let mut grants = self
            .authorized_peers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        grants.insert(
            key,
            AuthorizedPeerGrant {
                granted_at: Instant::now(),
                password_epoch,
                temp_password_epoch,
                peer_revocation_epoch,
            },
        );
    }

    /// Immediately invalidates ephemeral Companion authorization grants for `peer_fingerprint`
    /// (`None` clears all ephemeral grants, e.g. on permanent/temporary password change).
    pub fn invalidate_authorized_peers(&self, peer_fingerprint: Option<&str>) {
        let mut grants = self
            .authorized_peers
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match peer_fingerprint.map(str::trim).filter(|s| !s.is_empty()) {
            Some(fp) => {
                grants.remove(&fp.to_ascii_uppercase());
            }
            None => {
                grants.clear();
            }
        }
    }

    pub(super) fn is_paired_peer(&self, fingerprint: &str) -> bool {
        let mut present_in_authority = false;
        let mut cur_epochs = (0u64, 0u64, 0u64);
        if let Some(auth) = &self.authority {
            let mut guard = auth.lock().unwrap_or_else(|e| e.into_inner());
            guard.reload_from_disk();
            let _ = guard.maybe_rotate_expired_temp_password();
            cur_epochs = guard.current_auth_epochs(fingerprint);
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
        // (trusted = false) are authorized for companion display/session APIs only while their
        // ephemeral 2-hour grant is active AND no password rotation / trust revocation occurred.
        // Once expired, rotated, revoked, or after a host restart, do NOT fall through to
        // state.json, which would silently turn AllowOnce/old-password into permanent access.
        if present_in_authority {
            let key = fingerprint.to_ascii_uppercase();
            let mut grants = self
                .authorized_peers
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(&grant) = grants.get(&key) {
                if grant.granted_at.elapsed() < Duration::from_secs(7200)
                    && grant.password_epoch == cur_epochs.0
                    && grant.temp_password_epoch == cur_epochs.1
                    && grant.peer_revocation_epoch == cur_epochs.2
                {
                    return true;
                }
                grants.remove(&key);
            }
            return false;
        }
        if cur_epochs.2 > 0 {
            return false;
        }
        self.is_paired_in_state_json(fingerprint)
    }
}

#[cfg(test)]
mod session_display_lease_tests {
    use super::*;

    #[test]
    fn per_session_leases_prevent_multi_client_clobbering() {
        let ctx = CompanionContext::new("HOSTFP");
        let s1 = "11111111-1111-1111-1111-111111111111";
        let s2 = "22222222-2222-2222-2222-222222222222";

        // Session 1 takes exclusive display lease.
        ctx.upsert_session_display_lease(s1, Some("PEER1"), Some(true), None, Some(Some("VDD1".into())));
        assert!(ctx.other_session_holds_exclusive(s2).is_some());
        assert!(ctx.other_session_holds_exclusive(s1).is_none());
        assert!(ctx.other_session_holds_virtual(s2));
        assert_eq!(ctx.active_virtual_lease_count(), 1);
        assert!(*ctx.exclusive_display.lock().unwrap());

        // Session 2 adds a virtual extension lease.
        ctx.upsert_session_display_lease(s2, Some("PEER2"), None, Some(true), None);
        assert_eq!(ctx.active_virtual_lease_count(), 2);
        assert!(ctx.other_session_holds_virtual(s1));
        assert!(ctx.other_session_holds_virtual(s2));

        // Releasing Session 1 clears exclusive flag, but Session 2 still holds virtual extension.
        ctx.release_session_display_lease(s1);
        assert!(!*ctx.exclusive_display.lock().unwrap());
        assert!(*ctx.virtual_extension_active.lock().unwrap());
        assert_eq!(ctx.active_virtual_lease_count(), 1);
        assert!(!ctx.other_session_holds_virtual(s2));

        // Releasing Session 2 clears aggregate virtual flag too.
        ctx.release_session_display_lease(s2);
        assert!(!*ctx.virtual_extension_active.lock().unwrap());
        assert_eq!(ctx.active_virtual_lease_count(), 0);
    }

    #[test]
    fn expired_session_display_lease_prunes_and_resets_aggregate_flags() {
        let ctx = CompanionContext::new("HOSTFP");
        let s1 = "11111111-1111-1111-1111-111111111111";
        let s2 = "22222222-2222-2222-2222-222222222222";
        ctx.upsert_session_display_lease(s1, Some("PEER1"), Some(true), Some(true), None);
        assert!(*ctx.exclusive_display.lock().unwrap());
        assert!(*ctx.virtual_extension_active.lock().unwrap());

        // Backdate `last_touched` beyond `SESSION_DISPLAY_LEASE_TTL` (10 min).
        {
            let mut guard = ctx.session_display_leases.lock().unwrap();
            guard.get_mut(s1).unwrap().last_touched =
                Instant::now() - SESSION_DISPLAY_LEASE_TTL - Duration::from_secs(1);
        }
        assert!(ctx.other_session_holds_exclusive(s2).is_none());
        assert!(!*ctx.exclusive_display.lock().unwrap());
        assert!(!*ctx.virtual_extension_active.lock().unwrap());
    }
}

