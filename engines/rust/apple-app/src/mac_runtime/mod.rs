#![cfg(target_os = "macos")]

mod awdl;
mod device_access;
mod discovery;
mod host_ipc;
mod host_lifecycle;
mod invite;
mod paths;
pub(crate) mod persistence;
mod stream;

use crate::client_companion::LiveStreamIpc;
use crate::p2p_rendezvous::P2pRendezvousRunner;
use crate::state::AppleAppState;
use host_ipc::HostShared;
use std::io::Write;
use std::process::Child;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;
use zeroize::Zeroizing;

pub use discovery::{
    discover_lan_hosts, discover_lan_hosts_with_port, extract_host_from_target, format_host_port,
    is_self_host_address, local_host_uniqueid, parse_serverinfo_xml, ServerInfo,
};
pub(crate) use host_ipc::append_disk_log;
pub use host_lifecycle::installed_app_version;
pub use paths::{
    app_support_dir, file_inbox_dir, host_profile_dir, hosts_json_path, local_machine_name,
    local_rfc1918_ipv4s, rendezvous_servers_json_path, HelperPaths,
};
pub use persistence::{
    load_custom_port, load_hosts_json, load_notices_state, load_rendezvous_servers,
    read_host_audio_sink, read_host_port, read_host_super_screen_isolate, save_custom_port,
    save_custom_shortcuts_json, save_hosts_json, save_notices_state, save_rendezvous_servers,
    write_host_audio_sink, write_host_port, write_host_super_screen_isolate,
};
pub use stream::AccessAuthOutcome;

pub fn is_enabled() -> bool {
    std::env::var("PIULINK_MAC_REAL_HOST").as_deref() == Ok("1")
}

pub struct MacRuntime {
    pub paths: HelperPaths,
    pub(super) shared: Arc<Mutex<HostShared>>,
    pub(super) active_invitation_id: Option<String>,
    pub(super) active_invite_secret: Option<Zeroizing<String>>,
    pub(super) active_p2p_owner: Option<String>,
    pub(super) active_p2p_servers: Vec<String>,
    pub(super) p2p_runner: Option<P2pRendezvousRunner>,
    pub(super) live_ipc: Option<LiveStreamIpc>,
    pub(super) p2p_client_child: Option<Child>,
    pub(super) approval_child: Option<Child>,
    pub(super) approval_cancel: Arc<AtomicBool>,
    pub(super) clipboard_cancel: Arc<AtomicBool>,
    pub(super) active_companion: Option<crate::client_companion::CompanionTarget>,
    pub stream_child: Option<Child>,
}

impl MacRuntime {
    pub fn new() -> Self {
        awdl::recover_awdl_if_stale();
        Self {
            paths: HelperPaths::locate(),
            shared: Arc::new(Mutex::new(HostShared::default())),
            active_invitation_id: None,
            active_invite_secret: None,
            active_p2p_owner: None,
            active_p2p_servers: Vec::new(),
            p2p_runner: None,
            live_ipc: None,
            p2p_client_child: None,
            approval_child: None,
            approval_cancel: Arc::new(AtomicBool::new(false)),
            clipboard_cancel: Arc::new(AtomicBool::new(false)),
            active_companion: None,
            stream_child: None,
        }
    }

    pub fn poll_dirty(&self) -> bool {
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        if g.ready {
            if let Some(ref inv_id) = self.active_invitation_id {
                if g.last_invite_renew.elapsed() >= Duration::from_secs(50) {
                    if let Some(ref mut stdin) = g.stdin {
                        let req_id = Uuid::new_v4();
                        let _ = writeln!(stdin, "invite-renew {req_id} {inv_id}");
                        let _ = stdin.flush();
                        g.last_invite_renew = Instant::now();
                    }
                }
            }
        }
        let was = g.dirty;
        g.dirty = false;
        was
    }

    pub fn sync_from_shared(&self, state: &mut AppleAppState) {
        let should_refresh = {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            // A manual check always wins over the startup job, including a failed check.
            if let Some(release) = g.startup_update.take() {
                let updates = &mut state.updates;
                if updates.status.is_none() && updates.error.is_none() && !updates.has_offered {
                    updates.has_offered = true;
                    updates.offered_version = Some(release.version);
                    updates.offered_tag = Some(release.tag);
                    updates.offered_sha256 = Some(release.sha256);
                }
            }
            state.host_settings.running = g.ready;
            if let Some(ref err) = g.last_error {
                state.host_summary.error = Some(err.clone());
            } else if g.ready {
                state.host_summary.error = None;
            }
            state.host_settings.pending_approval = g.pending_approval.clone();
            state.host_summary.pending_approval_can_trust =
                state.host_settings.has_password && g.pending_approval_can_trust;
            if g.ready {
                state.host_settings.active_session_peer = g.active_session_peer.clone();
                state.host_settings.active_stream_count =
                    usize::from(g.active_session_peer.is_some());
            } else {
                state.host_settings.active_session_peer = None;
                state.host_settings.active_stream_count = 0;
            }
            if !g.logs.is_empty() {
                state.logs_text = g.logs.join("\n") + "\n";
            }
            if let Some(ref sid) = g.live_session_id {
                state.live_stream.session_id = Some(sid.clone());
            }
            if let Some(ref telem) = g.live_telemetry {
                state.live_stream.telemetry = Some(telem.clone());
            }
            if let Some(avail) = g.live_mic_available {
                state.live_stream.mic_available = avail;
            }
            if let Some(ref mic_st) = g.live_mic_state {
                state.live_stream.mic_state = mic_st.clone();
            }
            if let Some(ref mic_det) = g.live_mic_detail {
                state.live_stream.mic_detail = mic_det.clone();
            }
            if let Some(isolate) = g.super_screen_isolate.take() {
                state.host_settings.super_screen_isolate = isolate;
                let _ = write_host_super_screen_isolate(&host_profile_dir(), isolate);
            }
            let refresh = g.ready && g.needs_device_refresh;
            g.needs_device_refresh = false;
            refresh
        };
        if should_refresh {
            if let Ok(access_json) = self.send_ipc("Device access reply ", |id| {
                format!("device-access {id}")
            }) {
                let _ = self.apply_access_reply(&access_json, state);
            }
            if let Ok(dev_json) = self.send_ipc("Device reply ", |id| format!("devices {id}")) {
                self.apply_device_reply(&dev_json, state);
            }
        }
    }

    pub fn refresh_on_wake(&mut self, state: &mut AppleAppState) {
        self.probe_helpers(state);
        self.sync_from_shared(state);
        state.host_settings.auto_start = self.has_auto_start();
        let local_ips = local_rfc1918_ipv4s();
        if !local_ips.is_empty() {
            let port = state.host_settings.port;
            state.host_settings.addresses = local_ips.iter().map(|ip| format!("{ip}:{port}")).collect();
        }
        if !state.host_settings.running && state.host_summary.can_start {
            let port = state.host_settings.port;
            let machine_name = state.machine_name.clone();
            if self.start_host(port, &machine_name).is_ok() {
                state.host_settings.running = true;
                state.host_summary.error = None;
            }
        }
        if state.host_settings.running {
            self.restore_host_access_and_p2p(state);
        }
    }
}

impl Drop for MacRuntime {
    fn drop(&mut self) {
        self.cancel_background_approval();
        self.stop_stream();
        self.stop_host();
        awdl::restore_awdl_sync_if_paused(&self.shared);
    }
}
