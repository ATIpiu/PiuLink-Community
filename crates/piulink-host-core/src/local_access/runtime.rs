use super::shell::supported_languages;
use super::wire::{Languages, WireState};
use crate::access_authority::{DeviceAccessAuthority, DeviceOutcome};
use crate::config::{HostConfig, HostPreferences};
use crate::diagnostics::{detect_lan_ipv4, probe_tailscale};
use crate::file_transfer::FileTransferManager;
use crate::invite_bridge::PreloginInviteBridge;
use crate::models::ComponentState;
use crate::recovery::DisplayRecoveryJournal;
use crate::ssh::{SshManager, SshServerStatus};
use crate::virtual_devices::{VirtualDeviceManager, VirtualDeviceStatus};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub struct HostRuntimeState {
    pub config: HostConfig,
    pub preferences: HostPreferences,
    pub authority: Arc<Mutex<DeviceAccessAuthority>>,
    pub recovery: DisplayRecoveryJournal,
    pub virtual_devices: VirtualDeviceManager,
    pub ssh: SshManager,
    pub file_transfer: FileTransferManager,
    pub invite_bridge: Option<PreloginInviteBridge>,
    pub cached_vdev: VirtualDeviceStatus,
    pub cached_has_physical_display: bool,
    pub cached_ssh: SshServerStatus,
    pub cached_tailscale_ready: bool,
    pub cached_tailscale_ip: Option<String>,
    pub allow_shell_launch: bool,
    pub allow_registry_autostart: bool,
    pub companion_listening: bool,
    pub file_transfer_listening: bool,
    pub active_stream_count: u32,
    pub active_stream_fingerprints: Vec<String>,
    pub headless: bool,
    pub shutdown_requested: Arc<AtomicBool>,
    pub open_console_requested: Arc<AtomicBool>,
    /// Callback invoked immediately when a peer's trust is revoked or removed (`Some(fp)`),
    /// or when the host password is changed/cleared (`None`, meaning all peers).
    pub on_session_revoked: Option<Arc<dyn Fn(Option<&str>) + Send + Sync>>,
}

impl HostRuntimeState {
    pub fn new(
        config: HostConfig,
        authority: DeviceAccessAuthority,
        recovery: DisplayRecoveryJournal,
        shutdown_requested: Arc<AtomicBool>,
    ) -> Self {
        Self::new_shared(
            config,
            Arc::new(Mutex::new(authority)),
            recovery,
            shutdown_requested,
        )
    }

    pub fn new_shared(
        config: HostConfig,
        authority: Arc<Mutex<DeviceAccessAuthority>>,
        recovery: DisplayRecoveryJournal,
        shutdown_requested: Arc<AtomicBool>,
    ) -> Self {
        let root = config.root_dir.clone();
        let preferences = config.load_preferences();
        let virtual_devices = VirtualDeviceManager::new(
            root.join("virtual-devices-state.json"),
            vec![root.join("drivers")],
        );
        let ssh = SshManager::new(
            root.join("ssh").join("authorized_keys"),
            root.join("ssh").join("sshd_config"),
        );
        let file_transfer = FileTransferManager::new(
            root.join("file-transfer.json"),
            root.join("staging"),
        );
        let cached_vdev = VirtualDeviceStatus::default();
        let cached_ssh = SshServerStatus {
            installed: false,
            running: false,
            status: "Not probed".to_string(),
            username: std::env::var("USERNAME").unwrap_or_default(),
            port: crate::ssh::DEFAULT_SSH_PORT,
            authorized_keys_path: root
                .join("ssh")
                .join("authorized_keys")
                .display()
                .to_string(),
        };
        let cached_tailscale_ready = false;
        let cached_tailscale_ip = None;
        Self {
            config,
            preferences,
            authority,
            recovery,
            virtual_devices,
            ssh,
            file_transfer,
            invite_bridge: None,
            cached_vdev,
            cached_has_physical_display: crate::companion::has_active_physical_display(),
            cached_ssh,
            cached_tailscale_ready,
            cached_tailscale_ip,
            allow_shell_launch: false,
            allow_registry_autostart: false,
            companion_listening: false,
            file_transfer_listening: false,
            active_stream_count: 0,
            active_stream_fingerprints: Vec::new(),
            headless: true,
            shutdown_requested,
            open_console_requested: Arc::new(AtomicBool::new(false)),
            on_session_revoked: None,
        }
    }

    pub fn probe_tailscale_status() -> (bool, Option<String>) {
        let (ts_health, ts_ip) = probe_tailscale();
        (ts_health.state == ComponentState::Ready, ts_ip)
    }

    pub fn refresh_probes(&mut self) {
        self.cached_vdev = self.virtual_devices.probe();
        self.cached_has_physical_display = crate::companion::has_active_physical_display();
        self.cached_ssh = self.ssh.probe_status();
        let (ts_health, ts_ip) = probe_tailscale();
        self.cached_tailscale_ready = ts_health.state == ComponentState::Ready;
        self.cached_tailscale_ip = ts_ip;
        self.refresh_active_stream_count();
    }

    pub(super) fn refresh_active_stream_count(&mut self) {
        if !self.allow_shell_launch {
            return;
        }
        let admin_port = self.config.derived_ports().admin;
        let host_fp = self.lock_authority().host_fingerprint().to_string();
        match crate::stream_admin::get_stream_state_on_port(admin_port, Some(host_fp.as_str())) {
            Ok(st) => self.active_stream_count = st.active_streams,
            Err(_) => self.active_stream_count = 0,
        }
    }

    pub(super) fn lock_authority(&self) -> std::sync::MutexGuard<'_, DeviceAccessAuthority> {
        self.authority.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn sync_invite_bridge(&self) {
        if let Some(bridge) = &self.invite_bridge {
            let auth = self.lock_authority();
            let _ = bridge.publish(
                &auth.host_id().to_string(),
                auth.host_fingerprint(),
                auth.invite_link(),
            );
        }
    }

    /// Requires a host password to be configured AND explicitly supplied and verified.
    /// Used when granting permanent device trust (`trustDevice`, `registerDevice(trusted=true)`).
    pub(super) fn require_verified_password(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if !auth.has_password() {
            return Err("Host password is required for this operation.".to_string());
        }
        let Some(pwd) = provided.filter(|p| !p.is_empty()) else {
            return Err("Host password is required for this operation.".to_string());
        };
        auth.verify_password_checked(pwd)
    }

    /// Requires a host password to be configured before exposing the host via
    /// public/P2P invite or granting trust to a device. If a password is supplied
    /// in the request, it is also verified against the configured host password.
    pub(super) fn require_password_for_remote_exposure(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if !auth.has_password() {
            return Err("Host password is required for this operation.".to_string());
        }
        if let Some(pwd) = provided.filter(|p| !p.is_empty()) {
            auth.verify_password_checked(pwd)?;
        }
        Ok(())
    }

    /// For local same-user settings and actions: never blocks when no host password
    /// is configured or when invoked locally without a password, but still rejects
    /// an explicitly supplied wrong password.
    pub(super) fn verify_optional_local_password(
        &self,
        provided: Option<&str>,
    ) -> std::result::Result<(), String> {
        let auth = self.lock_authority();
        if auth.has_password() {
            if let Some(pwd) = provided.filter(|p| !p.is_empty()) {
                auth.verify_password_checked(pwd)?;
            }
        }
        Ok(())
    }

    pub fn snapshot_state(
        &self,
        include_languages: bool,
        include_devices: bool,
        device_outcome: Option<DeviceOutcome>,
        reveal_password: bool,
    ) -> WireState {
        let (
            enabled,
            link,
            devices,
            current_password,
            approval,
            invitation_presentations,
            has_password,
            host_fingerprint,
            authorized_device_count,
            rendezvous_servers,
            remote_code,
            temp_password,
            temp_password_rotation_mode,
            temp_password_rotation_minutes,
            temp_password_updated_at_epoch_secs,
        ) = {
            let mut auth = self.lock_authority();
            let _ = auth.maybe_rotate_expired_temp_password();
            let enabled = auth.invite_enabled();
            let link = if enabled {
                auth.invite_link().map(ToOwned::to_owned)
            } else {
                None
            };
            let devices = if include_devices {
                Some(auth.devices().to_vec())
            } else {
                None
            };
            let current_password = if reveal_password {
                auth.reveal_password().map(|z| (*z).clone())
            } else {
                None
            };
            (
                enabled,
                link,
                devices,
                current_password,
                auth.pending_approval(),
                auth.invitation_presentations(),
                auth.has_password(),
                Some(auth.host_fingerprint().to_string()),
                Some(auth.devices().len() as u32),
                auth.rendezvous_servers(),
                auth.remote_code(),
                auth.temp_password(),
                auth.temp_password_rotation_mode().as_str().to_string(),
                auth.temp_password_rotation_minutes(),
                auth.temp_password_updated_at_epoch_secs(),
            )
        };
        let languages = if include_languages {
            Some(Languages {
                selected: self.preferences.language.clone(),
                options: supported_languages(),
            })
        } else {
            None
        };

        let vdd_enabled = self.cached_vdev.vdd_enabled;
        let vdd_status = self.cached_vdev.vdd_status.clone();
        let mic_ready = self.cached_vdev.mic_ready;
        let mic_status = self.cached_vdev.mic_status.clone();
        let ssh_running = self.cached_ssh.running;
        let ssh_status = self.cached_ssh.status.clone();

        let display_ready = crate::companion::is_host_display_ready(
            self.cached_has_physical_display,
            self.cached_vdev.vdd_installed,
        );

        let host_port = self.config.get_configured_http_port();
        let (stream_service_running, stream_service_state, stream_port_listening, stream_engine_issue) =
            if self.allow_shell_launch {
                let snap = crate::service_control::guardian_check();
                let expected_host_id = self.config.read_host_unique_id();
                let probe = crate::service_control::probe_local_stream_engine(
                    host_port,
                    expected_host_id.as_deref(),
                );
                let issue = probe.conflict_detail.or_else(|| {
                    if snap.installed
                        && snap.state == crate::service_control::ServiceRunState::Running
                        && !probe.verified
                        && !probe.worker_process_running
                    {
                        Some("串流引擎进程 piulink-stream-host.exe 未启动".to_string())
                    } else {
                        None
                    }
                });
                if snap.installed {
                    let running = snap.state == crate::service_control::ServiceRunState::Running;
                    let label = format!("{:?}", snap.state);
                    (running, Some(label), probe.verified, issue)
                } else {
                    (false, Some("NotInstalled".to_string()), probe.verified, issue)
                }
            } else {
                (true, None, true, None)
            };
        let service_stopped = !stream_service_running
            && stream_service_state.as_deref() == Some("Stopped");

        let effective_auto_start = if self.allow_registry_autostart {
            self.preferences.auto_start
                && (super::shell::query_windows_autostart(super::shell::CLIENT_AUTOSTART_VALUE_NAME)
                    .unwrap_or(false)
                    || super::shell::query_windows_autostart(super::shell::AUTOSTART_VALUE_NAME)
                        .unwrap_or(false))
        } else {
            self.preferences.auto_start
        };

        WireState {
            ready: display_ready && stream_service_running && stream_port_listening,
            enabled,
            link,
            approval,
            invitation_presentations,
            languages,
            devices,
            device_outcome,
            has_password,
            current_password,
            public_enabled: self.preferences.public_enabled,
            host_port,
            addresses: detect_lan_ipv4(),
            host_fingerprint,
            authorized_device_count,
            auto_start: effective_auto_start,
            silent_start: self.preferences.silent_start,
            recover_windows: self.preferences.recover_windows,
            exclusive_display: self.preferences.exclusive_display,
            smart_display: self.preferences.smart_display,
            static_low_hz: self.preferences.static_low_hz,
            session_guardian: self.preferences.session_guardian,
            auto_unlock_enabled: self.preferences.auto_unlock_enabled,
            vdd_installed: self.cached_vdev.vdd_installed,
            vdd_enabled,
            vdd_status,
            has_physical_display: self.cached_has_physical_display,
            display_ready,
            mic_ready,
            mic_has_package: self.cached_vdev.mic_has_package,
            mic_status,
            speaker_ready: self.cached_vdev.speaker_ready,
            speaker_has_package: self.cached_vdev.speaker_has_package,
            speaker_status: self.cached_vdev.speaker_status.clone(),
            vigembus_installed: self.cached_vdev.vigembus_installed,
            tailscale_ready: self.cached_tailscale_ready,
            tailscale_ip: self.cached_tailscale_ip.clone(),
            ssh_running,
            ssh_status,
            ssh_username: self.cached_ssh.username.clone(),
            ssh_port: self.cached_ssh.port,
            stream_service_running,
            stream_service_state,
            stream_port_listening,
            stream_engine_issue,
            service_stopped,
            active_stream_count: self.active_stream_count,
            active_stream_fingerprints: self.active_stream_fingerprints.clone(),
            companion_listening: self.companion_listening,
            file_transfer_listening: self.file_transfer_listening,
            file_inbox: self.preferences.file_inbox.clone(),
            rendezvous_servers,
            remote_code,
            temp_password,
            temp_password_rotation_mode,
            temp_password_rotation_minutes,
            temp_password_updated_at_epoch_secs,
        }
    }

}
