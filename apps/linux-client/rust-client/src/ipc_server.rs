//! Local loopback HTTP+JSON IPC server for the Matte Glass WebKit2GTK desktop UI.
//!
//! Binds `127.0.0.1:0` with a random 256-bit per-launch bearer token (`X-PiuLink-Token` / `?token=`)
//! so WebKit2GTK can load the Matte Glass SPA and execute every Rust backend action with zero
//! JSC ABI fragility. Also handles `--smoke-gui` IPC roundtrip verification.

use anyhow::{Context, Result};
use piulink_client_app::{
    prefs::ResolutionMode, AudioConfigPref, FramePacingPref, StreamPrefs, VideoCodecPref,
    DEFAULT_WOL_PORT,
};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex, OnceLock,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use subtle::ConstantTimeEq;
use uuid::Uuid;

use crate::{
    clipboard, companion, discovery, files, find_host_record, gamestream, invite, load_host_invites,
    load_prefs, load_registry, load_rendezvous_servers, local_host, p2p_tunnel,
    player::PlayerManager, remove_host_invite_url, rewrite_rtsp_url_for_tunnel, run_diagnostics,
    save_host_invite_url, save_host_record, save_prefs, save_registry, save_rendezvous_servers,
    ssh, ui_assets, ClientPaths, UiPrefs, DEFAULT_COMPANION_PORT,
};

const SELF_CONNECT_ERROR_MSG: &str =
    "不能连接本机作为远程主机：该地址指向当前这台电脑，请在另一台设备上使用「远程邀请」连接本机。";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SmokeAck {
    pub ready: bool,
    pub title: String,
    pub theme: String,
    pub language: String,
    pub tabs: usize,
    pub has_auth_button: bool,
    pub has_local_host_panel: bool,
    #[serde(default)]
    pub button_results: Option<Vec<Value>>,
}

pub struct IpcServerHandle {
    pub port: u16,
    pub token: String,
    pub url: String,
    shutdown: Arc<AtomicBool>,
    smoke_ack: Arc<Mutex<Option<SmokeAck>>>,
    on_smoke_ack: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
    thread: Option<JoinHandle<()>>,
}

impl IpcServerHandle {
    pub fn smoke_ack(&self) -> Option<SmokeAck> {
        self.smoke_ack.lock().ok().and_then(|g| g.clone())
    }

    pub fn set_on_smoke_ack<F: FnOnce() + Send + 'static>(&self, cb: F) {
        if let Ok(mut guard) = self.on_smoke_ack.lock() {
            *guard = Some(Box::new(cb));
        }
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // Poke listener to unblock accept()
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Default)]
struct FileQueueWorker {
    // Avoid a strong ServerState -> players -> handler -> ServerState cycle.
    server: std::sync::OnceLock<std::sync::Weak<ServerState>>,
    running: AtomicBool,
    store_lock: Mutex<()>,
}

impl FileQueueWorker {
    fn transfer_target(&self, uuid: &str) -> Result<(String, u16, [u8; 32], Option<u16>)> {
        let state = self.server.get().and_then(std::sync::Weak::upgrade)
            .ok_or_else(|| anyhow::anyhow!("client shutting down"))?;
        let (_, host, port, fp, override_port) =
            resolve_transfer_target(&state, &json!({"hostUuid": uuid}), "")?;
        Ok((host, port, fp, override_port))
    }

    fn mapped_transfer_port(&self, uuid: &str, reply_port: u16, dedicated: Option<u16>) -> u16 {
        dedicated.or_else(|| {
            self.server.get()?.upgrade().map(|state| state.map_tunnel_transfer_port(uuid, reply_port))
        }).unwrap_or(reply_port)
    }
}

#[derive(Debug, Default)]
struct PendingGlobalBitrateRetry {
    target_bitrate_kbps: u32,
    failed_session_ids: std::collections::HashSet<String>,
}

fn update_channel() -> &'static str {
    if std::env::current_exe().is_ok_and(|path| path.with_file_name("piulink-suite").is_file()) {
        "linux-suite"
    } else {
        // Standalone Linux archives in tools/update-release-catalog.py use this channel.
        "linux-universal"
    }
}

struct ServerState {
    paths: ClientPaths,
    token: String,
    smoke_mode: bool,
    verify_all_buttons: bool,
    players: Arc<PlayerManager>,
    active_p2p_tunnels: Mutex<HashMap<String, p2p_tunnel::P2pTunnelHandle>>,
    launch_permits: Mutex<HashMap<(String, String), (std::time::Instant, String)>>,
    file_queue: Arc<FileQueueWorker>,
    picker_tokens: Mutex<HashMap<String, PathBuf>>,
    pending_global_bitrate_retry: Mutex<PendingGlobalBitrateRetry>,
    smoke_ack: Arc<Mutex<Option<SmokeAck>>>,
    on_smoke_ack: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
}

fn build_set_displays_ipc_payload(
    inv: &piulink_client_app::CompanionInventory,
    active_device_id: Option<&str>,
    active_index_override: Option<i32>,
) -> Value {
    let mut sorted: Vec<_> = inv.displays.iter().collect();
    sorted.sort_by_key(|d| d.capture_index);
    let current_pos = active_index_override
        .and_then(|sel_idx| {
            sorted.iter().enumerate().position(|(pos, d)| {
                i32::try_from(d.capture_index).unwrap_or(pos as i32) == sel_idx
            })
        })
        .or_else(|| {
            active_device_id
                .filter(|s| !s.is_empty())
                .and_then(|sel_id| {
                    sorted
                        .iter()
                        .position(|d| d.device_id.eq_ignore_ascii_case(sel_id))
                })
        })
        .or_else(|| sorted.iter().position(|d| d.is_selected))
        .or_else(|| sorted.iter().position(|d| d.is_primary))
        .or_else(|| (!sorted.is_empty()).then_some(0));

    let items: Vec<Value> = sorted
        .iter()
        .enumerate()
        .map(|(pos, d)| {
            let idx = i32::try_from(d.capture_index).unwrap_or(pos as i32);
            let current = current_pos == Some(pos);
            json!({
                "index": idx,
                "title": d.name,
                "primary": d.is_primary,
                "current": current,
                "virtual": d.is_virtual,
                "width": d.width,
                "height": d.height,
            })
        })
        .collect();
    let mut payload = json!({
        "protocolVersion": 1,
        "command": "setDisplays",
        "displays": items,
    });
    if let Some(sel_idx) = active_index_override {
        payload["appliedDisplayIndex"] = json!(sel_idx);
    }
    payload
}

fn build_select_display_error_ipc_payload(display_index: i32, detail: &str) -> Value {
    json!({
        "protocolVersion": 1,
        "error": "control_failed",
        "command": "selectDisplay",
        "displayIndex": display_index,
        "detail": detail,
    })
}

fn next_display_select_seq(
    seq_map: &Mutex<HashMap<String, u64>>,
    session_id: &str,
) -> u64 {
    let mut guard = seq_map.lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(session_id.to_string()).or_insert(0);
    *entry = entry.wrapping_add(1);
    *entry
}

fn is_latest_display_select_seq(
    seq_map: &Mutex<HashMap<String, u64>>,
    session_id: &str,
    seq: u64,
) -> bool {
    let guard = seq_map.lock().unwrap_or_else(|e| e.into_inner());
    guard.get(session_id).copied() == Some(seq)
}

pub(crate) fn push_remote_displays_snapshot_async(
    players: Arc<PlayerManager>,
    session_id: String,
    host: String,
    companion_port: u16,
    identity: gamestream::ClientIdentity,
    pinned_fp: [u8; 32],
    active_device_id: Option<String>,
    active_index_override: Option<i32>,
) {
    thread::spawn(move || {
        let timeout = Duration::from_secs(15);
        let inv = companion::fetch_companion_displays_http_mtls(
            &host,
            companion_port,
            &identity,
            pinned_fp,
            timeout,
        )
        .or_else(|_| {
            companion::fetch_companion_displays_mtls(
                &host,
                companion_port,
                &identity,
                pinned_fp,
                timeout,
            )
        });
        let Ok(inv) = inv else {
            return;
        };
        let payload = build_set_displays_ipc_payload(
            &inv,
            active_device_id.as_deref(),
            active_index_override,
        );
        // Retry briefly while player connects its Unix IPC socket on startup
        for attempt in 0..8 {
            if players
                .send_stream_ipc_command(Some(&session_id), &payload)
                .is_ok()
            {
                break;
            }
            if attempt < 7 {
                thread::sleep(Duration::from_millis(120));
            }
        }
    });
}

fn ct_token_eq(provided: &str, expected: &str) -> bool {
    provided.len() == expected.len() && bool::from(provided.as_bytes().ct_eq(expected.as_bytes()))
}

fn trigger_file_queue_drainer(paths: ClientPaths, worker: Arc<FileQueueWorker>) {
    if worker
        .running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    thread::spawn(move || {
        loop {
            let next_item = {
                let _guard = worker.store_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut store =
                    files::FileTransferStore::load(&paths.files_file()).unwrap_or_default();
                let found = store
                    .items
                    .iter()
                    .find(|i| {
                        i.direction == files::TransferDirection::Send
                            && i.state == files::TransferState::Queued
                    })
                    .cloned();
                if let Some(ref item) = found {
                    store.mark_in_progress(&item.id);
                    let _ = store.save(&paths.files_file());
                }
                found
            };

            let Some(item) = next_item else {
                worker.running.store(false, Ordering::Release);
                // Guard against an item enqueued just before we released `running`.
                let has_more = {
                    let _guard = worker.store_lock.lock().unwrap_or_else(|e| e.into_inner());
                    files::FileTransferStore::load(&paths.files_file())
                        .ok()
                        .is_some_and(|s| {
                            s.items.iter().any(|i| {
                                i.direction == files::TransferDirection::Send
                                    && i.state == files::TransferState::Queued
                            })
                        })
                };
                if has_more
                    && worker
                        .running
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                {
                    continue;
                }
                break;
            };

            let upload_res: Result<u64> = (|| {
                let (host, companion_port, pinned_fp, dedicated) =
                    worker.transfer_target(&item.host_uuid)?;
                let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
                let uploaded = companion::upload_transfer_file_with_port_map(
                    &host,
                    companion_port,
                    &identity,
                    pinned_fp,
                    &PathBuf::from(&item.local_path),
                    Duration::from_secs(60),
                    |port| worker.mapped_transfer_port(&item.host_uuid, port, dedicated),
                )?;
                Ok(uploaded.size_bytes)
            })();

            {
                let _guard = worker.store_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut store =
                    files::FileTransferStore::load(&paths.files_file()).unwrap_or_default();
                let was_cancelled = store
                    .items
                    .iter()
                    .find(|i| i.id == item.id)
                    .is_some_and(|i| i.state == files::TransferState::Cancelled);
                if !was_cancelled {
                    match upload_res {
                        Ok(bytes) => store.mark_completed(&item.id, bytes),
                        Err(err) => {
                            crate::append_client_log(&format!(
                                "file-queue upload failed for {}: {err}",
                                item.local_path
                            ));
                            store.mark_failed(&item.id, err.to_string());
                        }
                    }
                    let _ = store.save(&paths.files_file());
                }
            }
        }
    });
}

struct LiveHostRoute {
    record: piulink_client_app::ComputerRecord,
    connect_host: String,
    http_port: u16,
    https_port: u16,
    companion_port: u16,
    transfer_port_override: Option<u16>,
    invite: Option<invite::ParsedHostInvite>,
    via_p2p: bool,
}

fn fp_bytes_to_upper_hex(fp: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in fp {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn is_synthetic_p2p_loopback(addr: &str) -> bool {
    let Ok(ip) = addr.trim().parse::<std::net::Ipv4Addr>() else {
        return false;
    };
    ip.octets()[0] == 127 && ip != std::net::Ipv4Addr::LOCALHOST
}

fn probe_verified_lan_hint(
    addr: &str,
    companion_port: u16,
    expected_fp_hex: Option<&str>,
) -> bool {
    if addr.trim().is_empty() || local_host::is_self_host_address(addr) {
        return false;
    }

    let Ok(probe) = companion::probe_companion_fingerprint(
        addr,
        companion_port,
        Duration::from_millis(700),
    ) else {
        return false;
    };
    if let Some(exp) = expected_fp_hex
        .map(str::trim)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        probe.fingerprint.eq_ignore_ascii_case(exp)
    } else {
        true
    }
}

impl ServerState {
    fn prune_dead_p2p_tunnels(tunnels: &mut HashMap<String, p2p_tunnel::P2pTunnelHandle>) {
        tunnels.retain(|_, handle| handle.session.alive());
    }

    fn cleanup_p2p_tunnels(&self) {
        if let Ok(mut tunnels) = self.active_p2p_tunnels.lock() {
            Self::prune_dead_p2p_tunnels(&mut tunnels);
        }
    }

    fn map_tunnel_tcp_port(&self, host_uuid: &str, virtual_port: u16) -> u16 {
        let key = host_uuid.trim().to_ascii_lowercase();
        if let Ok(tunnels) = self.active_p2p_tunnels.lock() {
            if let Some(handle) = tunnels.get(&key) {
                if handle.session.alive() {
                    return handle.session.local_tcp_port(virtual_port);
                }
            }
        }
        virtual_port
    }

    fn map_tunnel_transfer_port(&self, host_uuid: &str, pair_reply_port: u16) -> u16 {
        let key = host_uuid.trim().to_ascii_lowercase();
        if let Ok(tunnels) = self.active_p2p_tunnels.lock() {
            if let Some(handle) = tunnels.get(&key) {
                if handle.session.alive() {
                    let dedicated = handle.session.file_transfer_local_port();
                    if dedicated > 0 {
                        return dedicated;
                    }
                    return handle.session.local_tcp_port(pair_reply_port);
                }
            }
        }
        pair_reply_port
    }

    /// Resolves the live connection route for a saved host:
    /// 1. Reuses an already-open alive P2P `TunnelSession` if present;
    /// 2. For invite/remote-code hosts, tries `localHints` / LAN direct probe first (verifying
    ///    Companion `0x02` reachability and host fingerprint);
    /// 3. When `localHints` are unreachable across NAT, automatically opens a P2P tunnel via
    ///    `connect_p2p_invite_with_servers` and maps dynamic local TCP ports (`local_tcp_port`).
    fn resolve_live_host_route(
        &self,
        host_query: &str,
        invitation_override: Option<&str>,
    ) -> Result<LiveHostRoute> {
        let reg = load_registry(&self.paths)?;
        let record = find_host_record(&reg, host_query, true)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("host '{host_query}' not found"))?;
        let tunnel_key = record.uuid.trim().to_ascii_lowercase();
        let configured_servers = load_rendezvous_servers(&self.paths);

        let invite_opt = if let Some(raw) = invitation_override.map(str::trim).filter(|s| {
            s.contains("/join#") || piulink_tunnel::mobile_compat::normalize_remote_code(s).is_some()
        }) {
            let url = resolve_invite_or_remote_code(raw, &configured_servers)?;
            let parsed = invite::parse_invite_link(&url)?;
            if !parsed.host_id.eq_ignore_ascii_case(&record.uuid) {
                anyhow::bail!("invitation host does not match selected host");
            }
            Some(parsed)
        } else {
            load_host_invites(&self.paths).get_parsed(&record.uuid)
        };

        // 1. Reuse active alive P2P tunnel if already established for this host.
        if let Ok(mut tunnels) = self.active_p2p_tunnels.lock() {
            Self::prune_dead_p2p_tunnels(&mut tunnels);
            if let Some(handle) = tunnels.get(&tunnel_key) {
                let base_http = invite_opt
                    .as_ref()
                    .and_then(invite::best_local_hint)
                    .and_then(|(_, p)| p)
                    .unwrap_or(record.http_port);
                let base_https = base_http.saturating_sub(5);
                let base_comp = record.companion_port.unwrap_or(DEFAULT_COMPANION_PORT);
                let ft = handle.session.file_transfer_local_port();
                return Ok(LiveHostRoute {
                    connect_host: handle.local_address.to_string(),
                    http_port: handle.session.local_tcp_port(base_http),
                    https_port: handle.session.local_tcp_port(base_https),
                    companion_port: handle.session.local_tcp_port(base_comp),
                    transfer_port_override: (ft > 0).then_some(ft),
                    record,
                    invite: invite_opt,
                    via_p2p: true,
                });
            }
        }

        // 2. Pure LAN / manual host without an invite link.
        let Some(parsed_invite) = invite_opt else {
            let connect_host = record
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("host '{}' has no address", record.name))?
                .to_string();
            if local_host::is_self_host_address(&connect_host) {
                anyhow::bail!(SELF_CONNECT_ERROR_MSG);
            }
            return Ok(LiveHostRoute {
                connect_host,
                http_port: record.http_port,
                https_port: record.https_port,
                companion_port: record.companion_port.unwrap_or(DEFAULT_COMPANION_PORT),
                transfer_port_override: None,
                record,
                invite: None,
                via_p2p: false,
            });
        };

        if local_host::local_host_unique_id()
            .is_some_and(|uid| uid.eq_ignore_ascii_case(&parsed_invite.host_id))
        {
            anyhow::bail!(SELF_CONNECT_ERROR_MSG);
        }

        // 3. Invite host: try LAN `localHints` (and any saved non-tunnel LAN address) FIRST.
        let pinned_hex = crate::require_pinned_host_fp(&record)
            .ok()
            .map(|fp| fp_bytes_to_upper_hex(&fp))
            .or_else(|| parsed_invite.host_key.clone());
        let base_comp = record.companion_port.unwrap_or(DEFAULT_COMPANION_PORT);
        let mut lan_candidates: Vec<(String, Option<u16>)> =
            invite::all_local_hints(&parsed_invite);
        if let Some(saved_addr) = record
            .preferred_address()
            .map(str::trim)
            .filter(|a| !a.is_empty() && !is_synthetic_p2p_loopback(a))
        {
            if !lan_candidates
                .iter()
                .any(|(h, _)| h.eq_ignore_ascii_case(saved_addr))
            {
                lan_candidates.push((saved_addr.to_string(), Some(record.http_port)));
            }
        }
        for (cand_addr, cand_http_opt) in lan_candidates {
            if probe_verified_lan_hint(
                &cand_addr,
                base_comp,
                pinned_hex.as_deref(),
            ) {
                let eff_http = cand_http_opt.unwrap_or(record.http_port);
                let eff_https = if cand_http_opt.is_some() {
                    eff_http.saturating_sub(5)
                } else {
                    record.https_port
                };
                return Ok(LiveHostRoute {
                    connect_host: cand_addr,
                    http_port: eff_http,
                    https_port: eff_https,
                    companion_port: base_comp,
                    transfer_port_override: None,
                    record,
                    invite: Some(parsed_invite),
                    via_p2p: false,
                });
            }
        }

        // 4. Optional v1/resolve direct public IP fast-path before P2P hole-punching.
        if let Ok((_, presence)) =
            p2p_tunnel::resolve_presence_concurrent(&parsed_invite, &configured_servers)
        {
            for direct_ip in presence.addresses {
                if probe_verified_lan_hint(
                    &direct_ip,
                    base_comp,
                    pinned_hex.as_deref(),
                ) {
                    return Ok(LiveHostRoute {
                        connect_host: direct_ip,
                        http_port: record.http_port,
                        https_port: record.https_port,
                        companion_port: base_comp,
                        transfer_port_override: None,
                        record,
                        invite: Some(parsed_invite),
                        via_p2p: false,
                    });
                }
            }
        }

        // 5. LAN hints & direct presence unreachable -> establish encrypted P2P tunnel!
        let identity = gamestream::ClientIdentity::load_or_create(&self.paths.identity_dir())?;
        let tunnel = p2p_tunnel::connect_p2p_invite_with_servers(
            &parsed_invite,
            &identity,
            &configured_servers,
        )?;
        let connect_host = tunnel.local_address.to_string();
        let base_http = invite::best_local_hint(&parsed_invite)
            .and_then(|(_, p)| p)
            .unwrap_or(record.http_port);
        let base_https = base_http.saturating_sub(5);
        let http_port = tunnel.session.local_tcp_port(base_http);
        let https_port = tunnel.session.local_tcp_port(base_https);
        let companion_port = tunnel.session.local_tcp_port(base_comp);
        let ft = tunnel.session.file_transfer_local_port();
        if let Ok(mut tunnels) = self.active_p2p_tunnels.lock() {
            Self::prune_dead_p2p_tunnels(&mut tunnels);
            tunnels.insert(tunnel_key, tunnel);
        }
        Ok(LiveHostRoute {
            connect_host,
            http_port,
            https_port,
            companion_port,
            transfer_port_override: (ft > 0).then_some(ft),
            record,
            invite: Some(parsed_invite),
            via_p2p: true,
        })
    }
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn wire_standalone_player_handlers(players: &Arc<PlayerManager>, paths: ClientPaths) {
    wire_player_handlers(players, &paths, &Arc::new(FileQueueWorker::default()));
}

fn wire_player_handlers(
    players: &Arc<PlayerManager>,
    paths: &ClientPaths,
    file_queue: &Arc<FileQueueWorker>,
) {
    let drop_paths = paths.clone();
    let drop_queue = Arc::clone(file_queue);
    players.set_drop_handler(Arc::new(move |ev| {
        let Ok(reg) = load_registry(&drop_paths) else {
            return;
        };
        let rec = ev
            .host_uuid
            .as_deref()
            .and_then(|uuid| reg.get_by_uuid(uuid))
            .or_else(|| {
                let raw = ev.endpoint.trim();
                let bare = raw
                    .rsplit_once(':')
                    .filter(|(_, port)| port.parse::<u16>().is_ok())
                    .map(|(h, _)| h.trim_matches(['[', ']']))
                    .unwrap_or(raw);
                reg.get_by_address(bare)
            });
        let Some(rec) = rec else {
            crate::append_client_log(&format!(
                "drop-upload[{}] rejected: no paired host record for {}",
                ev.session_id, ev.endpoint
            ));
            return;
        };
        let (host, companion_port, pinned_fp, dedicated) = if drop_queue.server.get().is_some() {
            let Ok(route) = drop_queue.transfer_target(&rec.uuid) else {
                crate::append_client_log("drop-upload rejected: no authorized route");
                return;
            };
            route
        } else {
            let Some(host) = rec.preferred_address().map(str::to_owned) else { return };
            if host.is_empty() || local_host::is_self_host_address(&host) { return; }
            let Ok(fp) = crate::require_pinned_host_fp(rec) else { return };
            (host, rec.companion_port.unwrap_or(DEFAULT_COMPANION_PORT), fp, None)
        };
        let Ok(identity) = gamestream::ClientIdentity::load_or_create(&drop_paths.identity_dir()) else {
            return;
        };
        let host_uuid = rec.uuid.clone();
        for raw_path in ev.paths {
            let local_path = PathBuf::from(&raw_path);
            let item_id = {
                let _guard = drop_queue.store_lock.lock().unwrap_or_else(|e| e.into_inner());
                let mut store =
                    files::FileTransferStore::load(&drop_paths.files_file()).unwrap_or_default();
                store.enqueue_send(&host_uuid, &local_path).ok().map(|item| {
                    store.mark_in_progress(&item.id);
                    let _ = store.save(&drop_paths.files_file());
                    item.id
                })
            };
            match companion::upload_dropped_transfer_file_with_port_map(
                &host,
                companion_port,
                &identity,
                pinned_fp,
                &local_path,
                ev.drop_nx,
                ev.drop_ny,
                Duration::from_secs(15),
                |port| drop_queue.mapped_transfer_port(&host_uuid, port, dedicated),
            ) {
                Ok(uploaded) => {
                    if let Some(id) = item_id {
                        let _guard = drop_queue.store_lock.lock().unwrap_or_else(|e| e.into_inner());
                        let mut store =
                            files::FileTransferStore::load(&drop_paths.files_file()).unwrap_or_default();
                        store.mark_completed(&id, uploaded.size_bytes);
                        let _ = store.save(&drop_paths.files_file());
                    }
                    crate::append_client_log(&format!(
                        "drop-upload[{}] ok: {} ({} bytes)",
                        ev.session_id, uploaded.file_name, uploaded.size_bytes
                    ));
                }
                Err(err) => {
                    if let Some(id) = item_id {
                        let _guard = drop_queue.store_lock.lock().unwrap_or_else(|e| e.into_inner());
                        let mut store =
                            files::FileTransferStore::load(&drop_paths.files_file()).unwrap_or_default();
                        store.mark_failed(&id, err.to_string());
                        let _ = store.save(&drop_paths.files_file());
                    }
                    crate::append_client_log(&format!(
                        "drop-upload[{}] failed for {}: {err}",
                        ev.session_id,
                        local_path.display()
                    ));
                }
            }
        }
    }));

    let display_paths = paths.clone();
    let display_players = Arc::downgrade(players);
    let display_select_seq: Arc<Mutex<HashMap<String, u64>>> =
        Arc::new(Mutex::new(HashMap::new()));
    players.set_display_select_handler(Arc::new(move |ev| {
        let Some(display_players) = display_players.upgrade() else { return; };
        let my_seq = next_display_select_seq(&display_select_seq, &ev.session_id);
        let Ok(reg) = load_registry(&display_paths) else {
            return;
        };
        let rec = ev
            .host_uuid
            .as_deref()
            .and_then(|uuid| reg.get_by_uuid(uuid))
            .or_else(|| {
                let raw = ev.endpoint.trim();
                let bare = raw
                    .rsplit_once(':')
                    .filter(|(_, port)| port.parse::<u16>().is_ok())
                    .map(|(h, _)| h.trim_matches(['[', ']']))
                    .unwrap_or(raw);
                reg.get_by_address(bare)
            });
        let Some(rec) = rec else {
            return;
        };
        let Some(host) = rec.preferred_address().map(str::to_owned) else {
            return;
        };
        if local_host::is_self_host_address(&host) {
            return;
        }
        let Ok(pinned_fp) = crate::require_pinned_host_fp(rec) else {
            return;
        };
        let Ok(identity) = gamestream::ClientIdentity::load_or_create(&display_paths.identity_dir()) else {
            return;
        };
        let companion_port = rec.companion_port.unwrap_or(DEFAULT_COMPANION_PORT);
        match companion::select_host_display_by_index(
            &host,
            companion_port,
            &identity,
            pinned_fp,
            ev.prepared_request_id.as_deref(),
            ev.display_index,
            Duration::from_secs(8),
        ) {
            Ok(selected_device_id) => {
                if !is_latest_display_select_seq(&display_select_seq, &ev.session_id, my_seq) {
                    return;
                }
                push_remote_displays_snapshot_async(
                    Arc::clone(&display_players),
                    ev.session_id.clone(),
                    host,
                    companion_port,
                    identity,
                    pinned_fp,
                    Some(selected_device_id),
                    Some(ev.display_index),
                );
            }
            Err(err) => {
                crate::append_client_log(&format!(
                    "display-select[{}] idx={} failed: {err}",
                    ev.session_id, ev.display_index
                ));
                if !is_latest_display_select_seq(&display_select_seq, &ev.session_id, my_seq) {
                    return;
                }
                let payload = build_select_display_error_ipc_payload(
                    ev.display_index,
                    "host declined display switch",
                );
                let _ = display_players.send_stream_ipc_command(Some(&ev.session_id), &payload);
            }
        }
    }));

}

pub fn start_ipc_server(
    paths: ClientPaths,
    language_override: Option<String>,
    theme_override: Option<String>,
    smoke_mode: bool,
) -> Result<IpcServerHandle> {
    start_ipc_server_with_options(paths, language_override, theme_override, smoke_mode, false)
}

pub fn start_ipc_server_with_options(
    paths: ClientPaths,
    language_override: Option<String>,
    theme_override: Option<String>,
    smoke_mode: bool,
    verify_all_buttons: bool,
) -> Result<IpcServerHandle> {
    if language_override.is_some() || theme_override.is_some() {
        let mut ui = crate::load_ui_prefs(&paths);
        if let Some(l) = language_override {
            ui.language = l;
        }
        if let Some(t) = theme_override {
            ui.theme = t;
        }
        let _ = crate::save_ui_prefs(&paths, &ui);
    }

    let listener = TcpListener::bind("127.0.0.1:0").context("bind loopback IPC HTTP server")?;
    let port = listener.local_addr()?.port();
    let token = generate_token();
    let shutdown = Arc::new(AtomicBool::new(false));
    let smoke_ack = Arc::new(Mutex::new(None));
    let on_smoke_ack: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>> = Arc::new(Mutex::new(None));

    let file_queue = Arc::new(FileQueueWorker::default());
    let players = Arc::new(PlayerManager::new());
    wire_player_handlers(&players, &paths, &file_queue);
    let state = Arc::new(ServerState {
        paths: paths.clone(),
        token: token.clone(),
        smoke_mode,
        verify_all_buttons,
        players,
        launch_permits: Mutex::new(HashMap::new()),
        active_p2p_tunnels: Mutex::new(HashMap::new()),
        file_queue: file_queue.clone(),
        picker_tokens: Mutex::new(HashMap::new()),
        pending_global_bitrate_retry: Mutex::new(PendingGlobalBitrateRetry::default()),
        smoke_ack: smoke_ack.clone(),
        on_smoke_ack: on_smoke_ack.clone(),
    });
    let _ = file_queue.server.set(Arc::downgrade(&state));
    if {
        let _guard = file_queue.store_lock.lock().unwrap_or_else(|e| e.into_inner());
        files::FileTransferStore::load(&paths.files_file())
            .ok()
            .is_some_and(|s| {
                s.items.iter().any(|i| {
                    i.direction == files::TransferDirection::Send
                        && i.state == files::TransferState::Queued
                })
            })
    } {
        trigger_file_queue_drainer(paths, file_queue);
    }
    let shutdown_clone = shutdown.clone();
    let url = format!("http://127.0.0.1:{port}/?token={token}");

    const IPC_WORKERS: usize = 12;
    const IPC_QUEUE_CAP: usize = 64;
    let (conn_tx, conn_rx) = mpsc::sync_channel::<TcpStream>(IPC_QUEUE_CAP);
    let shared_rx = Arc::new(Mutex::new(conn_rx));
    let mut workers = Vec::with_capacity(IPC_WORKERS);
    for idx in 0..IPC_WORKERS {
        let rx_clone = Arc::clone(&shared_rx);
        let st_clone = Arc::clone(&state);
        let stopping = Arc::clone(&shutdown);
        if let Ok(w) = thread::Builder::new()
            .name(format!("piulink-ipc-worker-{idx}"))
            .spawn(move || loop {
                let next_stream = {
                    let guard = rx_clone.lock().unwrap_or_else(|e| e.into_inner());
                    guard.recv()
                };
                let Ok(stream) = next_stream else {
                    break;
                };
                if stopping.load(Ordering::Acquire) { break; }
                let _ = handle_connection(stream, &st_clone);
            })
        {
            workers.push(w);
        }
    }

    let handle = thread::spawn(move || {
        for incoming in listener.incoming() {
            if shutdown_clone.load(Ordering::Acquire) {
                break;
            }
            let Ok(stream) = incoming else {
                // Back off briefly on transient accept errors (e.g. EMFILE) to avoid spinning a core.
                if !shutdown_clone.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(25));
                }
                continue;
            };
            if let Err(mpsc::TrySendError::Full(mut s) | mpsc::TrySendError::Disconnected(mut s)) =
                conn_tx.try_send(stream)
            {
                let _ = write_http(&mut s, 503, "text/plain", b"IPC server busy");
            }
        }
        drop(conn_tx);
        // A worker may be waiting for interactive authorization. Do not make
        // closing the window depend on a reply from the remote machine.
        state.players.stop_all();
        if let Ok(mut tunnels) = state.active_p2p_tunnels.try_lock() {
            tunnels.clear();
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        for w in workers {
            while !w.is_finished() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if w.is_finished() { let _ = w.join(); }
        }
    });

    Ok(IpcServerHandle {
        port,
        token,
        url,
        shutdown,
        smoke_ack,
        on_smoke_ack,
        thread: Some(handle),
    })
}

fn parse_http_headers(header_text: &str) -> Result<(&str, &str, usize, Option<String>), (u16, &'static [u8])> {
    let mut lines = header_text.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let target = parts.next().unwrap_or("/");
    let version = parts.next().unwrap_or("");
    if !version.starts_with("HTTP/1.") || parts.next().is_some() {
        return Err((400, b"Malformed HTTP request line"));
    }

    let mut content_length: Option<usize> = None;
    let mut x_token: Option<String> = None;
    let mut bearer_token: Option<String> = None;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err((400, b"Malformed HTTP header"));
        };
        let kl = k.trim().to_ascii_lowercase();
        let val = v.trim();
        if kl == "transfer-encoding" {
            return Err((400, b"Transfer-Encoding not supported"));
        } else if kl == "content-length" {
            if content_length.is_some() {
                return Err((400, b"Duplicate Content-Length header"));
            }
            if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
                return Err((400, b"Invalid Content-Length header"));
            }
            let parsed = val
                .parse::<usize>()
                .map_err(|_| (400u16, b"Invalid Content-Length header".as_slice()))?;
            if parsed > 2 * 1024 * 1024 {
                return Err((413, b"Body too large"));
            }
            content_length = Some(parsed);
        } else if kl == "x-piulink-token" {
            x_token = Some(val.to_string());
        } else if kl == "authorization" {
            if let Some(tok) = val
                .strip_prefix("Bearer ")
                .or_else(|| val.strip_prefix("bearer "))
            {
                bearer_token = Some(tok.trim().to_string());
            }
        }
    }

    Ok((method, target, content_length.unwrap_or(0), bearer_token.or(x_token)))
}

fn handle_connection(mut stream: TcpStream, state: &ServerState) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;

    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos;
            break;
        }
        if buf.len() > 64 * 1024 {
            write_http(&mut stream, 431, "text/plain", b"Headers too large")?;
            return Ok(());
        }
    }

    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let (method, target, content_length, header_token) = match parse_http_headers(&header_text) {
        Ok(parsed) => parsed,
        Err((status, msg)) => {
            write_http(&mut stream, status, "text/plain", msg)?;
            return Ok(());
        }
    };

    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            write_http(&mut stream, 400, "text/plain", b"Truncated HTTP request body")?;
            return Ok(());
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query_token = query.split('&').find_map(|kv| kv.strip_prefix("token="));

    // Static assets (index requires header or launch query token with constant-time verify)
    if method == "GET" && path == "/theme.css" {
        let css = ui_assets::app_stylesheet();
        write_http(&mut stream, 200, "text/css; charset=utf-8", css.as_bytes())?;
        return Ok(());
    }
    if method == "GET" && path == "/" {
        let authed = header_token
            .as_deref()
            .is_some_and(|t| ct_token_eq(t, &state.token))
            || query_token.is_some_and(|t| ct_token_eq(t, &state.token));
        if !authed {
            write_http(&mut stream, 403, "text/plain", b"Forbidden")?;
            return Ok(());
        }
        let ui = crate::load_ui_prefs(&state.paths);
        let html = ui_assets::render_app_html(
            &ui.language,
            &ui.theme,
            Some(&state.token),
            state.smoke_mode,
            state.verify_all_buttons,
        );
        write_http(&mut stream, 200, "text/html; charset=utf-8", html.as_bytes())?;
        return Ok(());
    }

    if let Some(api_path) = path.strip_prefix("/api/") {
        if !header_token
            .as_deref()
            .is_some_and(|t| ct_token_eq(t, &state.token))
        {
            write_json(&mut stream, 403, &json!({ "error": "unauthorized IPC token" }))?;
            return Ok(());
        }
        let payload: Value = if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&body).unwrap_or(Value::Null)
        };
        match dispatch_api(method, api_path, query, &payload, state) {
            Ok(resp) => write_json(&mut stream, 200, &resp)?,
            Err(err) => {
                crate::append_client_log(&format!("ipc error {api_path}: {err}"));
                write_json(&mut stream, 400, &json!({ "error": err.to_string() }))?;
            }
        }
        return Ok(());
    }

    write_http(&mut stream, 404, "text/plain", b"Not Found")?;
    Ok(())
}

fn parse_valid_port(value: Option<&Value>, field: &str) -> Result<Option<u16>> {
    let Some(v) = value else {
        return Ok(None);
    };
    if v.is_null() {
        return Ok(None);
    }
    let Some(p) = v.as_u64() else {
        anyhow::bail!("{field} must be an integer between 1 and 65535");
    };
    if p == 0 || p > u16::MAX as u64 {
        anyhow::bail!("{field} must be between 1 and 65535");
    }
    Ok(Some(p as u16))
}

fn resolve_transfer_target(
    state: &ServerState,
    body: &Value,
    query: &str,
) -> Result<(String, String, u16, [u8; 32], Option<u16>)> {
    let query_uuid = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("hostUuid="))
        .filter(|s| !s.is_empty());
    let target_key = body
        .get("hostUuid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(query_uuid)
        .or_else(|| {
            body.get("host")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string)
        .or_else(|| {
            load_registry(&state.paths)
                .ok()
                .and_then(|reg| reg.list().first().map(|r| r.uuid.clone()))
        })
        .ok_or_else(|| anyhow::anyhow!("no saved host available for file transfer"))?;

    let route = state.resolve_live_host_route(&target_key, None)?;
    let pinned_fp = crate::require_pinned_host_fp(&route.record)?;
    let companion_port = if route.via_p2p {
        route.companion_port
    } else {
        parse_valid_port(body.get("companionPort"), "companionPort")?
            .unwrap_or(route.companion_port)
    };
    Ok((
        route.record.uuid,
        route.connect_host,
        companion_port,
        pinned_fp,
        route.transfer_port_override,
    ))
}

fn resolve_invite_or_remote_code(raw: &str, servers: &[String]) -> Result<String> {
    let trimmed = raw.trim();
    if let Some(code) = piulink_tunnel::mobile_compat::normalize_remote_code(trimmed) {
        let resolved = piulink_tunnel::mobile_compat::resolve_remote_code(servers, &code)
            .map_err(|e| anyhow::anyhow!(e))?;
        return Ok(resolved.invite_url);
    }
    Ok(trimmed.to_string())
}

fn dispatch_api(
    method: &str,
    path: &str,
    query: &str,
    body: &Value,
    state: &ServerState,
) -> Result<Value> {
    match path {
        "smoke-ack" => {
            let ack: SmokeAck = serde_json::from_value(body.clone())?;
            if let Ok(mut slot) = state.smoke_ack.lock() {
                *slot = Some(ack.clone());
            }
            if let Ok(mut cb_slot) = state.on_smoke_ack.lock() {
                if let Some(cb) = cb_slot.take() {
                    cb();
                }
            }
            Ok(json!({ "ok": true, "ack": ack }))
        }
        "ui-prefs" => {
            let mut ui = crate::load_ui_prefs(&state.paths);
            if let Some(t) = body.get("theme").and_then(Value::as_str) {
                ui.theme = t.to_string();
            }
            if let Some(l) = body.get("language").and_then(Value::as_str) {
                ui.language = l.to_string();
            }
            if let Some(arr) = body.get("rendezvousServers").and_then(Value::as_array) {
                let list: Vec<String> = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                ui.rendezvous_servers = invite::normalize_rendezvous_servers_list(&list);
            }
            if let Some(v) = body.get("smartSuperScreen").and_then(Value::as_bool) {
                ui.smart_super_screen = v;
            }
            if let Some(v) = body.get("privacyScreen").and_then(Value::as_bool) {
                ui.privacy_screen = v;
            }
            if let Some(v) = body.get("lockOnDisconnect").and_then(Value::as_bool) {
                ui.lock_on_disconnect = v;
            }
            if let Some(v) = body.get("syncClipboard").and_then(Value::as_bool) {
                ui.sync_clipboard = v;
            }
            if let Some(v) = body.get("captureSystemKeys").and_then(Value::as_bool) {
                ui.capture_system_keys = v;
            }
            if let Some(v) = body.get("cursorScalePercent").and_then(Value::as_u64) {
                ui.cursor_scale_percent =
                    crate::clamp_cursor_scale_percent(v.min(u16::MAX as u64) as u16);
            }
            let host_scope = body
                .get("hostUuid")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let preset_update = body
                .get("keyMapPreset")
                .and_then(Value::as_str)
                .map(piulink_client_app::key_mapping::KeyMapPreset::parse);
            let rules_update = if let Some(arr) = body.get("keyMappings").and_then(Value::as_array)
            {
                let mut parsed = Vec::with_capacity(arr.len());
                for (idx, item) in arr.iter().enumerate() {
                    let from_u64 = item
                        .get("from")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| anyhow::anyhow!("keyMappings[{idx}].from must be an integer 1..=255"))?;
                    let to_u64 = item
                        .get("to")
                        .and_then(Value::as_u64)
                        .ok_or_else(|| anyhow::anyhow!("keyMappings[{idx}].to must be an integer 1..=255"))?;
                    let from = u8::try_from(from_u64)
                        .ok()
                        .filter(|v| *v != 0)
                        .ok_or_else(|| anyhow::anyhow!("keyMappings[{idx}].from must be 1..=255"))?;
                    let to = u8::try_from(to_u64)
                        .ok()
                        .filter(|v| *v != 0)
                        .ok_or_else(|| anyhow::anyhow!("keyMappings[{idx}].to must be 1..=255"))?;
                    if from == to {
                        anyhow::bail!("keyMappings[{idx}]: self-mapping ({from}->{to}) is not allowed");
                    }
                    parsed.push(piulink_client_app::key_mapping::KeyMappingRule { from, to });
                }
                Some(parsed)
            } else if let Some(spec) = body.get("keyMap").and_then(Value::as_str) {
                Some(
                    piulink_client_app::key_mapping::parse_key_mapping_spec_strict(spec)
                        .map_err(|e| anyhow::anyhow!("invalid keyMap: {e}"))?,
                )
            } else {
                None
            };
            if preset_update.is_some() || rules_update.is_some() {
                if let Some(host_uuid) = host_scope {
                    let entry = ui.host_key_maps.entry(host_uuid).or_default();
                    if let Some(p) = preset_update {
                        entry.key_map_preset = Some(p);
                    }
                    if let Some(r) = rules_update {
                        entry.key_mappings = Some(r);
                    }
                } else {
                    if let Some(p) = preset_update {
                        ui.key_map_preset = p;
                    }
                    if let Some(r) = rules_update {
                        ui.key_mappings = r;
                    }
                }
            }
            crate::save_ui_prefs(&state.paths, &ui)?;
            let mut ipc_notes: Vec<String> = Vec::new();
            if let Some(enabled) = body.get("privacyScreen").and_then(Value::as_bool) {
                if let Err(err) = state.players.send_stream_ipc_command(
                    None,
                    &json!({
                        "protocolVersion": 1,
                        "command": "setPrivacyScreen",
                        "enabled": enabled,
                    }),
                ) {
                    ipc_notes.push(format!("privacyScreen: {err}"));
                }
            }
            if let Some(enabled) = body.get("lockOnDisconnect").and_then(Value::as_bool) {
                if let Err(err) = state.players.send_stream_ipc_command(
                    None,
                    &json!({
                        "protocolVersion": 1,
                        "command": "setLockOnDisconnect",
                        "enabled": enabled,
                    }),
                ) {
                    ipc_notes.push(format!("lockOnDisconnect: {err}"));
                }
            }
            let mut out = serde_json::to_value(ui)?;
            if !ipc_notes.is_empty() {
                if let Some(obj) = out.as_object_mut() {
                    obj.insert("ipcDeferred".into(), json!(true));
                    obj.insert("ipcNote".into(), json!(ipc_notes.join("; ")));
                }
            }
            Ok(out)
        }
        "onboarding/status" => {
            let pending = if state.smoke_mode || state.verify_all_buttons {
                false
            } else {
                crate::evaluate_host_onboarding_first_install(&state.paths)
            };
            Ok(json!({ "firstInstallPending": pending }))
        }
        "onboarding/complete" => {
            crate::write_host_onboarding_completed(&state.paths, true)?;
            Ok(json!({ "ok": true }))
        }
        "rendezvous-servers" => {
            let defaults = invite::default_rendezvous_servers();
            if body.is_null() {
                let servers = load_rendezvous_servers(&state.paths);
                return Ok(json!({ "servers": servers, "defaults": defaults }));
            }
            let reset = body
                .get("reset")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let next_servers = if reset {
                defaults.clone()
            } else if let Some(raw) = body.get("raw").and_then(Value::as_str) {
                invite::normalize_rendezvous_servers_text(raw)?
            } else if let Some(arr) = body.get("servers").and_then(Value::as_array) {
                let raw_joined = arr
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join("\n");
                invite::normalize_rendezvous_servers_text(&raw_joined)?
            } else {
                load_rendezvous_servers(&state.paths)
            };
            let saved = save_rendezvous_servers(&state.paths, next_servers)?;
            // Best-effort sync to local host invite service list so host publishes & polls
            // the same rendezvous servers concurrently.
            let sync_arg = if reset {
                "official".to_string()
            } else {
                saved.join(",")
            };
            let _ = local_host::local_host_invite_action("service", Some(&sync_arg));
            Ok(json!({ "servers": saved, "defaults": defaults }))
        }
        "hosts" => {
            let reg = load_registry(&state.paths)?;
            Ok(serde_json::to_value(reg.list())?)
        }
        "hosts/discover" => {
            let port = parse_valid_port(body.get("port"), "port")?.unwrap_or(48989);
            let timeout_ms = body
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .unwrap_or(1500)
                .clamp(250, 10_000);
            let save_found = body
                .get("save")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let reg = load_registry(&state.paths).ok();
            let found = discovery::discover_lan_hosts(
                &discovery::DiscoverOptions {
                    port,
                    timeout: Duration::from_millis(timeout_ms),
                    include_self: false,
                },
                reg.as_ref(),
            );
            if save_found {
                for h in &found {
                    let _ = crate::merge_host_record(
                        &state.paths,
                        &h.uuid,
                        &h.name,
                        &h.address,
                        Some(h.http_port),
                        h.mac_address.clone(),
                        false,
                    );
                }
            }
            Ok(json!({
                "count": found.len(),
                "saved": save_found,
                "hosts": found,
            }))
        }
        "hosts/save" => {
            let name = body["name"].as_str().unwrap_or("").trim();
            let address = body["address"].as_str().unwrap_or("").trim();
            if address.is_empty() {
                anyhow::bail!("host address is required");
            }
            if piulink_tunnel::mobile_compat::normalize_remote_code(address).is_some()
                || address.contains("/join#")
            {
                let imported = dispatch_api(method, "hosts/import-invite", query,
                    &json!({"url": address, "name": name}), state)?;
                let mut rec = imported["host"].clone();
                rec["routeMode"] = imported["routeMode"].clone();
                return Ok(rec);
            }

            let (clean_address, inline_port) = companion::parse_host_and_optional_port(address)?;
            if local_host::is_self_host_address(&clean_address) {
                anyhow::bail!(SELF_CONNECT_ERROR_MSG);
            }
            let port = parse_valid_port(body.get("port"), "port")?.or(inline_port);
            let existing_rec = load_registry(&state.paths)
                .ok()
                .and_then(|reg| find_host_record(&reg, &clean_address, true).cloned());
            let probed_info = if name.is_empty() {
                gamestream::fetch_server_info(
                    &clean_address,
                    port.unwrap_or(48989),
                    Duration::from_millis(650),
                )
                .ok()
            } else {
                None
            };
            let effective_name = if !name.is_empty() {
                name.to_string()
            } else if let Some(hostname) = probed_info
                .as_ref()
                .and_then(|i| i.hostname.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                hostname.to_string()
            } else if let Some(prev_name) = existing_rec
                .as_ref()
                .map(|r| r.name.trim())
                .filter(|s| !s.is_empty())
            {
                prev_name.to_string()
            } else {
                format!("Host-{clean_address}")
            };
            let uuid = body["uuid"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| existing_rec.map(|r| r.uuid))
                .or_else(|| {
                    probed_info
                        .as_ref()
                        .map(|i| i.unique_id.trim())
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let mac = body["mac"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let rec = save_host_record(
                &state.paths,
                &uuid,
                &effective_name,
                &clean_address,
                port,
                mac,
            )?;
            Ok(serde_json::to_value(rec)?)
        }
        "hosts/import-invite" => {
            let url = body["url"].as_str().unwrap_or("");
            let configured_servers = load_rendezvous_servers(&state.paths);
            let effective_url = resolve_invite_or_remote_code(url, &configured_servers)?;
            let parsed = invite::parse_invite_link(&effective_url)?;
            if local_host::local_host_unique_id()
                .is_some_and(|uid| uid.eq_ignore_ascii_case(&parsed.host_id))
            {
                anyhow::bail!(SELF_CONNECT_ERROR_MSG);
            }
            save_host_invite_url(&state.paths, &parsed.host_id, &effective_url)?;
            let name = body["name"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Host-{}", &parsed.host_id[..8]));
            let verified_lan = invite::all_local_hints(&parsed).into_iter().find(|(h, _)| {
                probe_verified_lan_hint(
                    h,
                    DEFAULT_COMPANION_PORT,
                    parsed.host_key.as_deref(),
                )
            });
            let route_mode = if verified_lan.is_some() { "lan" } else { "p2p" };
            let (addr, port) = verified_lan.unwrap_or_default();
            let rec = save_host_record(&state.paths, &parsed.host_id, &name, &addr, port, None)?;
            Ok(json!({
                "host": rec,
                "routeMode": route_mode,
                "p2pInviteSaved": true,
            }))
        }
        "hosts/p2p-resolve" => {
            state.cleanup_p2p_tunnels();
            let url = body["url"].as_str().unwrap_or("");
            let configured_servers = load_rendezvous_servers(&state.paths);
            let effective_url = resolve_invite_or_remote_code(url, &configured_servers)?;
            let parsed = invite::parse_invite_link(&effective_url)?;
            let (winner, presence) =
                p2p_tunnel::resolve_presence_concurrent(&parsed, &configured_servers)?;
            Ok(json!({
                "server": winner,
                "presence": presence,
            }))
        }
        "hosts/p2p-open" => {
            state.cleanup_p2p_tunnels();
            let configured_servers = load_rendezvous_servers(&state.paths);
            let uuid = body["uuid"].as_str().unwrap_or("").trim();
            let parsed = if let Some(url) = body["url"].as_str() {
                invite::parse_invite_link(&resolve_invite_or_remote_code(url, &configured_servers)?)?
            } else {
                load_host_invites(&state.paths).get_parsed(uuid)
                    .ok_or_else(|| anyhow::anyhow!("no saved invitation"))?
            };
            if !uuid.is_empty() && !parsed.host_id.eq_ignore_ascii_case(uuid) {
                anyhow::bail!("invitation host does not match selected host");
            }
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let tunnel =
                p2p_tunnel::connect_p2p_invite_with_servers(&parsed, &identity, &configured_servers)?;
            let local_address = tunnel.local_address.to_string();
            let lease_id = tunnel.lease_id.clone();
            let server = tunnel.service_base.clone();
            let host_id = tunnel.host_id.clone();
            let alive = tunnel.session.alive();
            let tunnel_key = body["uuid"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&host_id)
                .to_ascii_lowercase();
            if let Ok(mut tunnels) = state.active_p2p_tunnels.lock() {
                // Keep the opened TunnelSession alive after the HTTP handler returns;
                // prune any dead tunnels and replace any prior tunnel for the same host.
                ServerState::prune_dead_p2p_tunnels(&mut tunnels);
                tunnels.insert(tunnel_key, tunnel);
            }
            Ok(json!({
                "server": server,
                "hostId": host_id,
                "leaseId": lease_id,
                "localAddress": local_address,
                "alive": alive,
            }))
        }
        "hosts/rename" => {
            let uuid = body["uuid"]
                .as_str()
                .or_else(|| body["id"].as_str())
                .unwrap_or("")
                .trim();
            let name = body["name"].as_str().map(str::trim).filter(|s| !s.is_empty());
            let remark = body["remark"].as_str().map(str::trim);
            if uuid.is_empty() {
                return Err(anyhow::anyhow!("missing host uuid"));
            }
            if name.is_none() && remark.is_none() {
                return Err(anyhow::anyhow!("name or remark must be provided"));
            }
            let mut reg = load_registry(&state.paths)?;
            let Some(entry) = reg.get_by_uuid_mut(uuid) else {
                return Err(anyhow::anyhow!("host not found: {uuid}"));
            };
            if let Some(new_name) = name {
                entry.name = new_name.chars().take(64).collect();
            }
            if let Some(new_remark) = remark {
                entry.remark = if new_remark.is_empty() {
                    None
                } else {
                    Some(new_remark.chars().take(64).collect())
                };
            }
            let updated_name = entry.name.clone();
            let updated_remark = entry.remark.clone();
            save_registry(&state.paths, &reg)?;
            Ok(json!({
                "uuid": uuid,
                "name": updated_name,
                "remark": updated_remark,
            }))
        }
        "hosts/remove" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let uuid_lower = uuid.to_ascii_lowercase();
            let mut reg = load_registry(&state.paths)?;
            let removed_entry = reg.remove(uuid);
            if removed_entry.is_some() {
                save_registry(&state.paths, &reg)?;
            }
            remove_host_invite_url(&state.paths, uuid);
            if let Ok(mut tunnels) = state.active_p2p_tunnels.lock() {
                ServerState::prune_dead_p2p_tunnels(&mut tunnels);
                tunnels.remove(&uuid_lower);
                if let Some(entry) = removed_entry.as_ref() {
                    let addrs: Vec<&str> = [
                        entry.manual_address.as_deref(),
                        entry.remote_address.as_deref(),
                        entry.local_address.as_deref(),
                    ]
                    .into_iter()
                    .flatten()
                    .collect();
                    tunnels.retain(|_, handle| {
                        let local = handle.local_address.to_string();
                        !addrs.iter().any(|a| a.eq_ignore_ascii_case(&local))
                    });
                }
            }
            Ok(json!({ "uuid": uuid, "removed": removed_entry.is_some() }))
        }
        "hosts/authorize" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let explicit_port = parse_valid_port(body.get("port"), "port")?;
            let explicit_password = body.get("password").and_then(Value::as_str);
            let remember_password = body.get("rememberPassword").and_then(Value::as_bool);
            let invitation = body.get("invitation").and_then(Value::as_str);
            let request_approval = body
                .get("requestApproval")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let route = state.resolve_live_host_route(uuid, invitation)?;
            let companion_port = if route.via_p2p {
                route.companion_port
            } else {
                explicit_port.unwrap_or(route.companion_port)
            };
            let expected_hk = route
                .invite
                .as_ref()
                .and_then(|inv| inv.host_key.as_deref());
            let canonical_uuid = route.record.uuid.as_str();
            let id_dir = state.paths.identity_dir();
            let pwd_store_dir = id_dir.parent().unwrap_or(&id_dir);

            // If no explicit password was supplied, try a remembered password once first.
            if explicit_password.is_none() {
                if let Some(saved_pwd) =
                    crate::remembered_passwords::load_password(pwd_store_dir, canonical_uuid)
                {
                    let auto_res = crate::authorize_and_connect_host_at_endpoint(
                        &state.paths,
                        canonical_uuid,
                        Some(&route.connect_host),
                        companion_port,
                        expected_hk,
                        Some(&saved_pwd),
                        invitation,
                        false,
                        Duration::from_secs(15),
                    );
                    if let Ok(ref res) = auto_res {
                        if res.ready_for_app_list
                            || res.status == "Authorized"
                            || res.status == "AlreadyAuthorized"
                        {
                            return Ok(serde_json::to_value(res)?);
                        }
                        if res.status == "RateLimited" {
                            return Ok(serde_json::to_value(res)?);
                        }
                        if res.status == "PasswordRejected" || res.status == "InvalidPassword" {
                            crate::remembered_passwords::remove_password(
                                pwd_store_dir,
                                canonical_uuid,
                            );
                        }
                    }
                }
            }

            let auth_timeout = if explicit_password.is_none() && request_approval {
                // No short timeout while waiting for interactive host owner approval.
                Duration::from_secs(3600)
            } else {
                Duration::from_secs(15)
            };
            let mut res = crate::authorize_and_connect_host_at_endpoint(
                &state.paths,
                canonical_uuid,
                Some(&route.connect_host),
                companion_port,
                expected_hk,
                explicit_password,
                invitation,
                request_approval,
                auth_timeout,
            )?;
            {
                let mut permits = state.launch_permits.lock().unwrap_or_else(|e| e.into_inner());
                permits.retain(|(id, _), (at, _)| {
                    id != &res.uuid && at.elapsed() < Duration::from_secs(30)
                });
                if let Some(permit) = res.launch_permit.take() {
                    permits.insert(
                        (res.uuid.clone(), res.fingerprint.to_ascii_uppercase()),
                        (std::time::Instant::now(), permit),
                    );
                }
            }
            if let Some(pwd) = explicit_password {
                if res.ready_for_app_list
                    || res.status == "Authorized"
                    || res.status == "AlreadyAuthorized"
                {
                    if remember_password == Some(true) {
                        let _ = crate::remembered_passwords::save_password(
                            pwd_store_dir,
                            canonical_uuid,
                            pwd,
                        );
                    } else if remember_password == Some(false) {
                        crate::remembered_passwords::remove_password(pwd_store_dir, canonical_uuid);
                    }
                } else if res.status == "PasswordRejected" || res.status == "InvalidPassword" {
                    crate::remembered_passwords::remove_password(pwd_store_dir, canonical_uuid);
                }
            }
            Ok(serde_json::to_value(res)?)
        }
        "hosts/wake" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let reg = load_registry(&state.paths)?;
            let mac = find_host_record(&reg, uuid, true)
                .and_then(|h| h.mac_address.clone())
                .ok_or_else(|| anyhow::anyhow!("no MAC address saved for host '{uuid}'"))?;
            let bytes = piulink_client_app::send_wol(&mac, "255.255.255.255", DEFAULT_WOL_PORT)?;
            Ok(json!({ "mac": mac, "bytesSent": bytes }))
        }
        "hosts/apps" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let route = state.resolve_live_host_route(uuid, None)?;
            crate::guard_app_list_fetch(&route.record)?;
            let pinned_fp = crate::require_pinned_host_fp(&route.record)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let apps = gamestream::fetch_app_list(
                &route.connect_host,
                route.http_port,
                route.https_port,
                &identity,
                Some(pinned_fp),
                Duration::from_secs(6),
            )?;
            Ok(json!({ "apps": apps }))
        }
        "hosts/displays" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let route = state.resolve_live_host_route(uuid, None)?;
            let pinned_fp = crate::require_pinned_host_fp(&route.record)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let inv = companion::fetch_companion_displays_prefer_http_mtls(
                &route.connect_host,
                route.companion_port,
                &identity,
                pinned_fp,
                Duration::from_secs(5),
            )?;
            Ok(serde_json::to_value(inv)?)
        }
        "stream/launch" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let app_id = body["appId"].as_u64().unwrap_or(0) as u32;
            let app_title = body["appTitle"].as_str().unwrap_or("Desktop");
            let route = state.resolve_live_host_route(uuid, None)?;
            let rec = &route.record;
            let pinned_fp = crate::require_pinned_host_fp(rec)?;
            let host = route.connect_host.as_str();
            let companion_port = route.companion_port;
            let global_prefs = load_prefs(&state.paths)?;
            let prefs = rec.effective_stream_prefs(&global_prefs);
            let ui_prefs = crate::load_ui_prefs(&state.paths);
            let smart_super_screen = rec
                .smart_super_screen
                .unwrap_or(ui_prefs.smart_super_screen);
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let permit = state.launch_permits.lock().unwrap_or_else(|e| e.into_inner())
                .remove(&(rec.uuid.clone(), companion::fp_bytes_to_hex(&pinned_fp).to_ascii_uppercase()))
                .filter(|(at, _)| at.elapsed() < Duration::from_secs(30));
            let prepared_id = if let Some((_, permit)) = permit {
                companion::prepare_display_with_permit(
                    host, companion_port, &identity, pinned_fp, prefs.preferred_display_id.as_deref(),
                    smart_super_screen, &permit, Duration::from_secs(10),
                )?
            } else {
                let dev_key = crate::device_access::DeviceKey::load_or_create(&state.paths.identity_dir())?;
                companion::prepare_host_display_select(
                    host, companion_port, &identity, pinned_fp, &dev_key,
                    prefs.preferred_display_id.as_deref(), smart_super_screen, None,
                    Duration::from_secs(10),
                )?
            };
            let live_client_size = body
                .get("clientWidth")
                .and_then(Value::as_u64)
                .zip(body.get("clientHeight").and_then(Value::as_u64))
                .and_then(|(w, h)| {
                    Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?))
                });
            let mut cfg = gamestream::negotiate_stream_launch_with_client_size(
                host,
                route.http_port,
                route.https_port,
                app_id,
                app_title,
                &prefs,
                live_client_size,
                &identity,
                Some(pinned_fp),
                prepared_id.as_deref(),
                Duration::from_secs(10),
            )?;
            if route.via_p2p {
                cfg.rtsp_url = rewrite_rtsp_url_for_tunnel(&cfg.rtsp_url, host, |p| {
                    state.map_tunnel_tcp_port(&rec.uuid, p)
                });
            }
            cfg.smart_super_screen = smart_super_screen;
            cfg.privacy_screen = rec.privacy_screen.unwrap_or(ui_prefs.privacy_screen);
            cfg.lock_on_disconnect = rec
                .lock_on_disconnect
                .unwrap_or(ui_prefs.lock_on_disconnect);
            cfg.capture_system_keys = rec
                .capture_system_keys
                .unwrap_or(ui_prefs.capture_system_keys);
            cfg.cursor_scale_percent = body
                .get("cursorScalePercent")
                .and_then(Value::as_u64)
                .map(|v| crate::clamp_cursor_scale_percent(v.min(u16::MAX as u64) as u16))
                .unwrap_or_else(|| crate::clamp_cursor_scale_percent(ui_prefs.cursor_scale_percent));
            let req_key_map = body
                .get("keyMap")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let req_key_map_preset = body
                .get("keyMapPreset")
                .and_then(Value::as_str)
                .map(piulink_client_app::key_mapping::KeyMapPreset::parse);
            let remote_is_macos = body
                .get("remoteIsMacos")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| {
                    crate::infer_remote_is_macos(&rec.name, cfg.app_version.as_deref())
                });
            cfg.key_map = crate::resolve_effective_key_map_spec(
                &ui_prefs,
                Some(&rec.uuid),
                remote_is_macos,
                req_key_map_preset,
                req_key_map,
            );
            if let Some(raw_range) = body
                .get("colorRange")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let normalized = raw_range.to_ascii_lowercase();
                if matches!(normalized.as_str(), "auto" | "limited" | "full") {
                    cfg.color_range = normalized;
                } else {
                    anyhow::bail!("invalid colorRange '{raw_range}', expected auto|limited|full");
                }
            } else if let Ok(env_range) = std::env::var("PIULINK_COLOR_RANGE") {
                let normalized = env_range.trim().to_ascii_lowercase();
                if matches!(normalized.as_str(), "auto" | "limited" | "full") {
                    cfg.color_range = normalized;
                }
            }
            let session = state
                .players
                .launch_for_prepared_host(&cfg, Some(rec.uuid.clone()), prepared_id)?;
            if ui_prefs.sync_clipboard {
                clipboard::sync_active_session(
                    Arc::downgrade(&state.players), session.session_id.clone(), state.paths.clone(),
                    host.to_owned(), companion_port, identity.clone(), pinned_fp,
                );
            }
            push_remote_displays_snapshot_async(
                Arc::clone(&state.players),
                session.session_id.clone(),
                host.to_string(),
                companion_port,
                identity,
                pinned_fp,
                prefs.preferred_display_id.clone(),
                None,
            );
            Ok(serde_json::to_value(session)?)
        }
        "stream/sessions" => {
            let sessions = enrich_sessions_with_effective_prefs(&state.paths, state.players.list());
            Ok(serde_json::to_value(sessions)?)
        }
        "stream/stop" => {
            let id = body["sessionId"].as_str().unwrap_or("");
            let stopped = state.players.stop(id)?;
            Ok(json!({ "sessionId": id, "stopped": stopped }))
        }
        "stream/control" => {
            let session_id = body
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty());
            let command = body
                .get("command")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("stream control command is required"))?;
            match command {
                "setPrivacyScreen"
                | "setLockOnDisconnect"
                | "sendKeyChord"
                | "sendCtrlAltDel"
                | "setBitrateKbps"
                | "setDisplay"
                | "setViewportZoom"
                | "setZoom"
                | "zoomIn"
                | "zoomOut"
                | "zoomReset"
                | "cycleViewportZoom"
                | "toggleMute"
                | "toggleViewOnly"
                | "toggleStats"
                | "toggleFullscreen"
                | "stop" => {}
                other => anyhow::bail!("unsupported stream control command: {other}"),
            }
            let mut msg = serde_json::Map::new();
            msg.insert("protocolVersion".to_string(), json!(1));
            msg.insert("command".to_string(), json!(command));
            if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                msg.insert("enabled".to_string(), json!(enabled));
            }
            if let Some(value) = body.get("value").and_then(Value::as_i64) {
                msg.insert("value".to_string(), json!(value));
            }
            if let Some(vk) = body.get("vk").and_then(Value::as_u64) {
                msg.insert("vk".to_string(), json!(vk));
            }
            if let Some(modifiers) = body.get("modifiers").and_then(Value::as_u64) {
                msg.insert("modifiers".to_string(), json!(modifiers));
            }
            let ipc_payload = Value::Object(msg);
            let send_res = state
                .players
                .send_stream_ipc_command(session_id, &ipc_payload);
            if command == "stop" {
                if let Some(id) = session_id {
                    let _ = state.players.stop(id);
                } else if let Some(first) = state.players.list().into_iter().find(|s| s.running) {
                    let _ = state.players.stop(&first.session_id);
                }
                return Ok(json!({ "ok": true, "command": command }));
            }
            send_res?;
            let sessions = state.players.list();
            let target_session = if let Some(sid) = session_id {
                sessions.into_iter().find(|s| s.session_id == sid)
            } else {
                sessions.into_iter().find(|s| s.running)
            };
            if let Some(ref sess) = target_session {
                let live_bitrate = if command == "setBitrateKbps" {
                    body.get("value")
                        .and_then(Value::as_i64)
                        .and_then(|v| u32::try_from(v).ok())
                        .filter(|v| *v > 0)
                } else {
                    None
                };
                let live_privacy = if command == "setPrivacyScreen" {
                    body.get("enabled").and_then(Value::as_bool)
                } else {
                    None
                };
                let live_lock = if command == "setLockOnDisconnect" {
                    body.get("enabled").and_then(Value::as_bool)
                } else {
                    None
                };
                state.players.update_session_control_state(
                    &sess.session_id,
                    live_bitrate,
                    live_privacy,
                    live_lock,
                );
            }
            let host_uuid = body
                .get("hostUuid")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .or_else(|| target_session.and_then(|s| s.host_uuid));
            persist_stream_control_pref_for_host(
                &state.paths,
                host_uuid.as_deref(),
                command,
                body,
            )?;
            Ok(json!({ "ok": true, "command": command }))
        }
        "shortcuts" => handle_shortcuts_api(&state.paths, method, body),
        "local-host/status" => Ok(serde_json::to_value(local_host::inspect_local_host())?),
        "local-host/start" => local_host::start_local_host_service(),
        "local-host/stop" => local_host::stop_local_host_service(),
        "local-host/mode" => {
            let mode = body["mode"].as_str().unwrap_or("desktop");
            local_host::set_local_host_mode(mode)
        }
        "local-host/invite" => {
            let action = body["action"].as_str().unwrap_or("status");
            let arg = body.get("arg").and_then(Value::as_str);
            local_host::local_host_invite_action(action, arg)
        }
        "local-host/access-password" => {
            let action = body["action"].as_str().unwrap_or("status");
            let pw = body.get("password").and_then(Value::as_str);
            local_host::local_host_access_password(action, pw)
        }
        "local-host/rotate-temp-password" => local_host::rotate_local_host_temp_password(),
        "local-host/set-temp-password" => {
            let pw = body.get("password").and_then(Value::as_str).unwrap_or("");
            local_host::set_local_host_temp_password(pw)
        }
        "local-host/set-temp-password-rotation" => {
            let mode = body.get("mode").and_then(Value::as_str).unwrap_or("afterUse");
            let mins = body.get("minutes").and_then(Value::as_u64).map(|n| n as u32);
            local_host::set_local_host_temp_password_rotation(mode, mins)
        }
        "local-host/ssh-approve" => {
            let id = body["id"].as_str().unwrap_or("");
            let fp = body["fingerprint"].as_str().unwrap_or("");
            local_host::local_host_approve_ssh(id, fp)
        }
        "local-host/approval-decide" => {
            let id = body["id"].as_str().unwrap_or("");
            let decision = body["decision"].as_str().unwrap_or("");
            local_host::local_host_decide_approval(id, decision)
        }
        "local-host/peer-trust" => {
            let fp = body["fingerprint"].as_str().unwrap_or("");
            let trusted = body["trusted"].as_bool().unwrap_or(false);
            local_host::local_host_set_peer_trust(fp, trusted)
        }
        "local-host/virtual-display" => {
            let action = body["action"].as_str().unwrap_or("status");
            let resolution = body.get("resolution").and_then(Value::as_str);
            local_host::local_host_virtual_display(action, resolution)
        }
        "ssh/list" => {
            let store = ssh::SshStore::load(&state.paths.ssh_file())?;
            Ok(serde_json::to_value(store)?)
        }
        "ssh/save" => {
            let mut store = ssh::SshStore::load(&state.paths.ssh_file())?;
            let ssh_port = parse_valid_port(body.get("port"), "port")?.unwrap_or(22);
            let prof = store.upsert(
                body.get("id").and_then(Value::as_str).map(str::to_string),
                body["name"].as_str().unwrap_or("").to_string(),
                body["host"].as_str().unwrap_or("").to_string(),
                ssh_port,
                body["username"].as_str().unwrap_or("").to_string(),
                body.get("identityFile")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )?;
            store.save(&state.paths.ssh_file())?;
            Ok(serde_json::to_value(prof)?)
        }
        "ssh/remove" => {
            let id = body["id"].as_str().unwrap_or("");
            let mut store = ssh::SshStore::load(&state.paths.ssh_file())?;
            let removed = store.remove(id);
            if removed {
                store.save(&state.paths.ssh_file())?;
            }
            Ok(json!({ "id": id, "removed": removed }))
        }
        "ssh/probe-host-key" => {
            let id = body["id"].as_str().unwrap_or("");
            let store = ssh::SshStore::load(&state.paths.ssh_file())?;
            let prof = store
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("SSH profile '{id}' not found"))?;
            let info = ssh::probe_ssh_host_key(&prof.host, prof.port)?;
            Ok(serde_json::to_value(info)?)
        }
        "ssh/trust-host-key" => {
            let id = body["id"].as_str().unwrap_or("");
            let fp = body["fingerprint"].as_str().unwrap_or("");
            let mut store = ssh::SshStore::load(&state.paths.ssh_file())?;
            let prof = store
                .get_mut(id)
                .ok_or_else(|| anyhow::anyhow!("SSH profile '{id}' not found"))?;
            let info = ssh::confirm_and_pin_host_key(
                prof,
                &state.paths.ssh_known_hosts_file(),
                fp,
            )?;
            store.save(&state.paths.ssh_file())?;
            Ok(serde_json::to_value(info)?)
        }
        "ssh/exec" => {
            let id = body["id"].as_str().unwrap_or("");
            let action = body.get("action").and_then(Value::as_str);
            let raw_cmd = body.get("command").and_then(Value::as_str).unwrap_or("");
            let store = ssh::SshStore::load(&state.paths.ssh_file())?;
            let prof = store
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("SSH profile '{id}' not found"))?;
            let effective_cmd = resolve_ipc_ssh_command(prof, action, raw_cmd)?;
            let res = ssh::run_ssh_command_pinned(
                prof,
                &effective_cmd,
                &state.paths.ssh_known_hosts_file(),
            )?;
            Ok(serde_json::to_value(res)?)
        }
        "files/roots" => {
            let (host_uuid, host, companion_port, pinned_fp, _) =
                resolve_transfer_target(state, body, query)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let roots = companion::fetch_transfer_roots(
                &host,
                companion_port,
                &identity,
                pinned_fp,
                Duration::from_secs(10),
            )?;
            Ok(json!({
                "hostUuid": host_uuid,
                "host": host,
                "roots": roots,
            }))
        }
        "files/queue" => {
            let _guard = state
                .file_queue
                .store_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let store = files::FileTransferStore::load(&state.paths.files_file())?;
            Ok(serde_json::to_value(store)?)
        }
        "files/list" => {
            if method == "POST"
                && body
                    .get("path")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .is_some_and(|p| !p.is_empty())
            {
                let remote_path = body["path"].as_str().unwrap_or("").trim();
                let (host_uuid, host, companion_port, pinned_fp, _) =
                    resolve_transfer_target(state, body, query)?;
                let identity =
                    gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
                let listed = companion::fetch_transfer_list(
                    &host,
                    companion_port,
                    &identity,
                    pinned_fp,
                    remote_path,
                    Duration::from_secs(10),
                )?;
                return Ok(json!({
                    "hostUuid": host_uuid,
                    "host": host,
                    "path": listed.path,
                    "parent": listed.parent,
                    "entries": listed.entries,
                    "truncated": listed.truncated,
                }));
            }
            let _guard = state
                .file_queue
                .store_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let store = files::FileTransferStore::load(&state.paths.files_file())?;
            Ok(serde_json::to_value(store)?)
        }
        "files/pick" => {
            let picked = pick_local_upload_file_os_dialog()?;
            let token = Uuid::new_v4().to_string();
            if let Ok(mut map) = state.picker_tokens.lock() {
                if map.len() > 128 {
                    map.clear();
                }
                map.insert(token.clone(), picked.clone());
            }
            Ok(json!({
                "ok": true,
                "pathToken": token,
                "localPath": picked.to_string_lossy().to_string(),
            }))
        }
        "files/download" => {
            let remote_path = body
                .get("remotePath")
                .or_else(|| body.get("path"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("remotePath is required"))?;
            let (host_uuid, host, companion_port, pinned_fp, _) =
                resolve_transfer_target(state, body, query)?;
            let dest_dir = resolve_safe_download_dest_dir(
                body.get("destDir").and_then(Value::as_str),
            )?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let downloaded = companion::download_transfer_file(
                &host,
                companion_port,
                &identity,
                pinned_fp,
                remote_path,
                &dest_dir,
                Duration::from_secs(15),
            )?;
            let item = {
                let _guard = state
                    .file_queue
                    .store_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
                let item = store.record_receive(
                    &host_uuid,
                    &downloaded.file_name,
                    &PathBuf::from(&downloaded.local_path),
                    downloaded.size_bytes,
                )?;
                if let Err(err) = store.save(&state.paths.files_file()) {
                    crate::append_client_log(&format!(
                        "[WARN] files/download store save failed: {err}"
                    ));
                }
                item
            };
            Ok(json!({
                "ok": true,
                "download": downloaded,
                "item": item,
            }))
        }
        "files/upload" => {
            let local_path_str = body
                .get("localPath")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("localPath is required"))?;
            let path_token = body.get("pathToken").and_then(Value::as_str);
            let local_path = validate_ipc_upload_path(
                &PathBuf::from(local_path_str),
                path_token,
                &state.picker_tokens,
            )?;
            let (host_uuid, host, companion_port, pinned_fp, ft_override) =
                resolve_transfer_target(state, body, query)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let item = {
                let _guard = state
                    .file_queue
                    .store_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
                let item = store.enqueue_send(&host_uuid, &local_path)?;
                store.mark_in_progress(&item.id);
                if let Err(err) = store.save(&state.paths.files_file()) {
                    crate::append_client_log(&format!(
                        "[WARN] files/upload store save failed: {err}"
                    ));
                }
                item
            };

            match companion::upload_transfer_file_with_port_map(
                &host,
                companion_port,
                &identity,
                pinned_fp,
                &local_path,
                Duration::from_secs(15),
                |reply_port| {
                    ft_override
                        .unwrap_or_else(|| state.map_tunnel_transfer_port(&host_uuid, reply_port))
                },
            ) {
                Ok(uploaded) => {
                    let updated = {
                        let _guard = state
                            .file_queue
                            .store_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
                        store.mark_completed(&item.id, uploaded.size_bytes);
                        if let Err(err) = store.save(&state.paths.files_file()) {
                            crate::append_client_log(&format!(
                                "[WARN] files/upload completion save failed: {err}"
                            ));
                        }
                        store
                            .items
                            .iter()
                            .find(|i| i.id == item.id)
                            .cloned()
                            .unwrap_or(item)
                    };
                    Ok(json!({
                        "ok": true,
                        "upload": uploaded,
                        "item": updated,
                    }))
                }
                Err(err) => {
                    let _guard = state
                        .file_queue
                        .store_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Ok(mut store) = files::FileTransferStore::load(&state.paths.files_file())
                    {
                        store.mark_failed(&item.id, err.to_string());
                        if let Err(save_err) = store.save(&state.paths.files_file()) {
                            crate::append_client_log(&format!(
                                "[WARN] files/upload failure save failed: {save_err}"
                            ));
                        }
                    }
                    Err(err)
                }
            }
        }
        "files/drop-upload" => {
            let paths: Vec<PathBuf> = body
                .get("paths")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default();
            if paths.is_empty() {
                anyhow::bail!("paths is required");
            }
            let drop_nx = body
                .get("dropNx")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0))
                .unwrap_or(-1.0);
            let drop_ny = body
                .get("dropNy")
                .and_then(Value::as_f64)
                .map(|v| (v as f32).clamp(0.0, 1.0))
                .unwrap_or(-1.0);
            let (host_uuid, host, companion_port, pinned_fp, dedicated) =
                resolve_transfer_target(state, body, query)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let mut uploads = Vec::new();
            for raw_local_path in paths {
                let local_path =
                    validate_ipc_upload_path(&raw_local_path, None, &state.picker_tokens)?;
                let item = {
                    let _guard = state
                        .file_queue
                        .store_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
                    let item = store.enqueue_send(&host_uuid, &local_path)?;
                    store.mark_in_progress(&item.id);
                    if let Err(err) = store.save(&state.paths.files_file()) {
                        crate::append_client_log(&format!(
                            "[WARN] files/drop-upload store save failed: {err}"
                        ));
                    }
                    item
                };
                match companion::upload_dropped_transfer_file_with_port_map(
                    &host,
                    companion_port,
                    &identity,
                    pinned_fp,
                    &local_path,
                    drop_nx,
                    drop_ny,
                    Duration::from_secs(15),
                    |port| dedicated.unwrap_or_else(|| state.map_tunnel_transfer_port(&host_uuid, port)),
                ) {
                    Ok(uploaded) => {
                        let _guard = state
                            .file_queue
                            .store_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if let Ok(mut store) =
                            files::FileTransferStore::load(&state.paths.files_file())
                        {
                            store.mark_completed(&item.id, uploaded.size_bytes);
                            if let Err(err) = store.save(&state.paths.files_file()) {
                                crate::append_client_log(&format!(
                                    "[WARN] files/drop-upload completion save failed: {err}"
                                ));
                            }
                        }
                        uploads.push(uploaded);
                    }
                    Err(err) => {
                        let _guard = state
                            .file_queue
                            .store_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if let Ok(mut store) =
                            files::FileTransferStore::load(&state.paths.files_file())
                        {
                            store.mark_failed(&item.id, err.to_string());
                            if let Err(save_err) = store.save(&state.paths.files_file()) {
                                crate::append_client_log(&format!(
                                    "[WARN] files/drop-upload failure save failed: {save_err}"
                                ));
                            }
                        }
                        return Err(err);
                    }
                }
            }
            Ok(json!({
                "ok": true,
                "uploads": uploads,
            }))
        }
        "files/enqueue" => {
            let host_uuid = body["hostUuid"].as_str().unwrap_or("");
            let local_path_raw = PathBuf::from(body["localPath"].as_str().unwrap_or(""));
            let path_token = body.get("pathToken").and_then(Value::as_str);
            let local_path = validate_ipc_upload_path(
                &local_path_raw,
                path_token,
                &state.picker_tokens,
            )?;
            let item = {
                let _guard = state
                    .file_queue
                    .store_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
                let item = store.enqueue_send(host_uuid, &local_path)?;
                store.save(&state.paths.files_file())?;
                item
            };
            trigger_file_queue_drainer(state.paths.clone(), state.file_queue.clone());
            Ok(serde_json::to_value(item)?)
        }
        "files/cancel" => {
            let id = body["id"].as_str().unwrap_or("");
            let _guard = state
                .file_queue
                .store_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
            let ok = store.cancel(id);
            store.save(&state.paths.files_file())?;
            Ok(json!({ "id": id, "cancelled": ok }))
        }
        "files/clear" => {
            let _guard = state
                .file_queue
                .store_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
            let removed = store.clear_finished();
            store.save(&state.paths.files_file())?;
            Ok(json!({ "cleared": removed }))
        }
        "clipboard/read" => Ok(json!({
            "text": clipboard::read_clipboard_text()
                .or_else(|_| crate::gtk_webview::get_clipboard_text())?
        })),
        "clipboard/write" => {
            let text = body["text"].as_str().unwrap_or("");
            clipboard::write_clipboard_text(text)
                .or_else(|_| crate::gtk_webview::set_clipboard_text(text))?;
            Ok(json!({ "ok": true }))
        }
        "prefs" => {
            let mut out = serde_json::to_value(load_prefs(&state.paths)?)?;
            let ui = crate::load_ui_prefs(&state.paths);
            if let Some(obj) = out.as_object_mut() {
                obj.insert(
                    "cursorScalePercent".to_string(),
                    json!(crate::clamp_cursor_scale_percent(ui.cursor_scale_percent)),
                );
            }
            Ok(out)
        }
        "prefs/save" => {
            let mut prefs = load_prefs(&state.paths)?;
            let prev_bitrate = prefs.bitrate_kbps;
            if let Some(v) = body.get("width").and_then(Value::as_u64) {
                prefs.width =
                    u32::try_from(v).map_err(|_| anyhow::anyhow!("width out of range"))?;
            }
            if let Some(v) = body.get("height").and_then(Value::as_u64) {
                prefs.height =
                    u32::try_from(v).map_err(|_| anyhow::anyhow!("height out of range"))?;
            }
            if let Some(v) = body.get("resolutionMode").and_then(Value::as_str) {
                prefs.resolution_mode = match v.to_ascii_lowercase().as_str() {
                    "match_client" | "match-client" | "matchclient" => ResolutionMode::MatchClient,
                    "match_host" | "match-host" | "matchhost" => ResolutionMode::MatchHost,
                    _ => ResolutionMode::Fixed,
                };
            }
            if let Some(v) = body.get("fps").and_then(Value::as_u64) {
                prefs.fps = v as u32;
            }
            if let Some(v) = body.get("bitrateKbps").and_then(Value::as_u64) {
                prefs.bitrate_kbps = v as u32;
            }
            if let Some(v) = body.get("hdrEnabled").and_then(Value::as_bool) {
                prefs.hdr_enabled = v;
            }
            if let Some(v) = body.get("codec").and_then(Value::as_str) {
                let normalized: String = v
                    .chars()
                    .filter(|c| !matches!(c, '.' | '-' | '_' | ' ' | '\t'))
                    .map(|c| c.to_ascii_lowercase())
                    .collect();
                prefs.codec = match normalized.as_str() {
                    "h264" | "avc" => VideoCodecPref::H264,
                    "hevc" | "h265" => VideoCodecPref::Hevc,
                    "av1" => VideoCodecPref::Av1,
                    _ => VideoCodecPref::Auto,
                };
            }
            if let Some(v) = body.get("audioConfig").and_then(Value::as_str) {
                prefs.audio_config = match v.to_ascii_lowercase().as_str() {
                    "surround51" | "5.1" => AudioConfigPref::Surround51,
                    "surround71" | "7.1" => AudioConfigPref::Surround71,
                    _ => AudioConfigPref::Stereo,
                };
            }
            if let Some(v) = body.get("framePacing").and_then(Value::as_str) {
                prefs.frame_pacing = match v.to_ascii_lowercase().as_str() {
                    "lowest_latency" | "lowest-latency" => FramePacingPref::LowestLatency,
                    "smoothest_video" | "smoothest" => FramePacingPref::SmoothestVideo,
                    _ => FramePacingPref::Balanced,
                };
            }
            save_prefs(&state.paths, &prefs)?;
            let mut ui = crate::load_ui_prefs(&state.paths);
            if let Some(v) = body.get("cursorScalePercent").and_then(Value::as_u64) {
                ui.cursor_scale_percent =
                    crate::clamp_cursor_scale_percent(v.min(u16::MAX as u64) as u16);
                crate::save_ui_prefs(&state.paths, &ui)?;
            }
            let mut out = serde_json::to_value(&prefs)?;
            if let Some(obj) = out.as_object_mut() {
                obj.insert(
                    "cursorScalePercent".to_string(),
                    json!(crate::clamp_cursor_scale_percent(ui.cursor_scale_percent)),
                );
            }
            let bitrate_changed = prefs.bitrate_kbps != prev_bitrate;
            let retry_targets: Option<std::collections::HashSet<String>> = {
                let mut pending = state
                    .pending_global_bitrate_retry
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if bitrate_changed {
                    None
                } else if pending.target_bitrate_kbps == prefs.bitrate_kbps
                    && !pending.failed_session_ids.is_empty()
                {
                    Some(pending.failed_session_ids.clone())
                } else {
                    if pending.target_bitrate_kbps != prefs.bitrate_kbps {
                        pending.failed_session_ids.clear();
                    }
                    None
                }
            };
            if bitrate_changed || retry_targets.is_some() {
                let sessions = state.players.list();
                let target_sessions: Vec<_> = match retry_targets.as_ref() {
                    Some(only_ids) => sessions
                        .into_iter()
                        .filter(|s| s.running && only_ids.contains(&s.session_id))
                        .collect(),
                    None => sessions,
                };
                let (reg_opt, reg_err) = match load_registry(&state.paths) {
                    Ok(reg) => (Some(reg), None),
                    Err(err) => {
                        crate::append_client_log(&format!(
                            "[WARN] prefs/save failed to load host registry for live bitrate sync: {err}"
                        ));
                        (None, Some(err.to_string()))
                    }
                };
                let cmd = json!({
                    "protocolVersion": 1,
                    "command": "setBitrateKbps",
                    "value": prefs.bitrate_kbps,
                });
                let report = apply_global_bitrate_to_sessions(
                    &target_sessions,
                    reg_opt.as_ref(),
                    reg_err.as_deref(),
                    |sid| {
                        state.players.send_stream_ipc_command(Some(sid), &cmd)?;
                        state.players.update_session_control_state(
                            sid,
                            Some(prefs.bitrate_kbps),
                            None,
                            None,
                        );
                        Ok(())
                    },
                );
                {
                    let mut pending = state
                        .pending_global_bitrate_retry
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    pending.target_bitrate_kbps = prefs.bitrate_kbps;
                    pending.failed_session_ids = report
                        .failed_sessions
                        .iter()
                        .map(|f| f.session_id.clone())
                        .collect();
                }
                for fail in &report.failed_sessions {
                    crate::append_client_log(&format!(
                        "[WARN] prefs/save live bitrate sync failed for session {}: {}",
                        fail.session_id, fail.error
                    ));
                }
                if let Some(obj) = out.as_object_mut() {
                    obj.insert("liveBitrateSync".into(), serde_json::to_value(&report)?);
                    if !report.failed_sessions.is_empty() {
                        obj.insert("ipcDeferred".into(), json!(true));
                        let note = report
                            .failed_sessions
                            .iter()
                            .map(|f| format!("{}: {}", f.session_id, f.error))
                            .collect::<Vec<_>>()
                            .join("; ");
                        obj.insert("ipcNote".into(), json!(note));
                    }
                }
            }
            Ok(out)
        }
        "diagnose" => Ok(serde_json::to_value(run_diagnostics(&state.paths)?)?),
        "notices/fetch" => {
            let lang = body
                .get("lang")
                .and_then(Value::as_str)
                .unwrap_or("zh-CN");
            let notices_path = state.paths.data_dir.join("notices-state.json");
            let saved: Value = std::fs::read_to_string(&notices_path)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| json!({}));
            let skipped = saved
                .get("skippedUpdateVersion")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let dismissed: Vec<String> = saved
                .get("dismissedAnnouncementIds")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let announcements: Vec<Value> = piulink_tunnel::updates::fetch_announcements(lang)
                .unwrap_or_default()
                .into_iter()
                .filter(|it| !dismissed.contains(&it.id))
                .map(|it| json!({ "id": it.id, "title": it.title, "body": it.body }))
                .collect();
            let current_ver = env!("CARGO_PKG_VERSION");
            let cache = std::path::absolute(state.paths.data_dir.join("updates"))?;
            let cache = cache.to_str().context("non-UTF-8 update cache path")?;
            let update = match piulink_tunnel::updates::check_with_cache(update_channel(), current_ver, cache) {
                Ok(Some(rel)) if !rel.version.eq_ignore_ascii_case(&skipped) => json!({
                    "version": rel.version,
                    "currentVersion": current_ver,
                    "sha256": rel.sha256,
                    "tag": rel.tag,
                    "bytes": rel.bytes,
                    "url": format!("https://github.com/ATIpiu/PiuLink-Community/releases/tag/{}", rel.tag),
                }),
                _ => Value::Null,
            };
            Ok(json!({
                "announcements": announcements,
                "update": update,
            }))
        }
        "notices/download-update" => {
            let version = body["version"].as_str().context("missing update version")?;
            let sha = body["sha256"].as_str().context("missing update digest")?;
            let cache = std::path::absolute(state.paths.data_dir.join("updates"))?;
            let cache = cache.to_str().context("non-UTF-8 update cache path")?;
            let result = piulink_tunnel::updates::prepare_confirmed(
                update_channel(), env!("CARGO_PKG_VERSION"), cache, "", version, sha,
            ).map_err(anyhow::Error::msg)?;
            Ok(serde_json::to_value(result)?)
        }
        "notices/dismiss" => {
            let id = body
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if !id.is_empty() {
                let _guard = notices_state_lock().lock().unwrap_or_else(|e| e.into_inner());
                let notices_path = state.paths.data_dir.join("notices-state.json");
                let mut saved: Value = match std::fs::read_to_string(&notices_path) {
                    Ok(s) => serde_json::from_str(&s)?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
                    Err(e) => return Err(e.into()),
                };
                let mut dismissed: Vec<String> = saved
                    .get("dismissedAnnouncementIds")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(ToString::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if !dismissed.contains(&id) {
                    dismissed.push(id);
                }
                saved["dismissedAnnouncementIds"] = json!(dismissed);
                write_notices_state_atomic(&notices_path, &saved)?;
            }
            Ok(json!({ "ok": true }))
        }
        "notices/skip-update" => {
            let version = body
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if !version.is_empty() {
                let _guard = notices_state_lock().lock().unwrap_or_else(|e| e.into_inner());
                let notices_path = state.paths.data_dir.join("notices-state.json");
                let mut saved: Value = match std::fs::read_to_string(&notices_path) {
                    Ok(s) => serde_json::from_str(&s)?,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
                    Err(e) => return Err(e.into()),
                };
                saved["skippedUpdateVersion"] = json!(version);
                write_notices_state_atomic(&notices_path, &saved)?;
            }
            Ok(json!({ "ok": true }))
        }
        other => anyhow::bail!("unknown IPC endpoint: {other}"),
    }
}

fn notices_state_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

fn write_notices_state_atomic(path: &std::path::Path, saved: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(saved)?;
    piulink_client_app::write_file_atomic(path, json.as_bytes())?;
    Ok(())
}

fn safe_ssh_ops_command(action_or_cmd: &str) -> Option<&'static str> {
    match action_or_cmd.trim() {
        "systemInfo" | "uname" | "uname -a" => Some("uname -a"),
        "hostname" => Some("hostname"),
        "uptime" => Some("uptime"),
        "diskUsage" | "df" | "df -h" => Some("df -h"),
        "memory" | "free" | "free -h" => Some("free -h"),
        "serviceStatus" | "systemctl --user status piulink-host.service" => {
            Some("systemctl --user status piulink-host.service")
        }
        "listDir" | "ls -la" => Some("ls -la"),
        _ => None,
    }
}

fn confirm_ssh_command_os_dialog(profile: &ssh::SshProfile, command: &str) -> Result<()> {
    let prompt = format!(
        "Allow executing remote SSH command on {}@{}:{}?\n\nCommand:\n{}",
        profile.username, profile.host, profile.port, command
    );
    if let Ok(status) = std::process::Command::new("zenity")
        .args(["--question", "--title=PiuLink SSH Confirmation", "--no-markup", "--text", &prompt])
        .status()
    {
        if status.success() {
            return Ok(());
        }
        anyhow::bail!("SSH command rejected by user confirmation dialog");
    }
    if let Ok(status) = std::process::Command::new("kdialog")
        .args(["--title", "PiuLink SSH Confirmation", "--yesno", &prompt])
        .status()
    {
        if status.success() {
            return Ok(());
        }
        anyhow::bail!("SSH command rejected by user confirmation dialog");
    }
    anyhow::bail!("arbitrary SSH commands over IPC require a native OS confirmation dialog (zenity or kdialog) or a predefined safe ops action")
}

fn resolve_ipc_ssh_command(
    profile: &ssh::SshProfile,
    action: Option<&str>,
    raw_cmd: &str,
) -> Result<String> {
    if let Some(act) = action.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(fixed) = safe_ssh_ops_command(act) {
            return Ok(fixed.to_string());
        }
        anyhow::bail!("unknown safe SSH ops action '{act}'");
    }
    let trimmed = raw_cmd.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        anyhow::bail!("SSH command must be non-empty and free of NUL bytes");
    }
    if let Some(fixed) = safe_ssh_ops_command(trimmed) {
        return Ok(fixed.to_string());
    }
    confirm_ssh_command_os_dialog(profile, trimmed)?;
    Ok(trimmed.to_string())
}

fn is_sensitive_client_path(path: &Path) -> bool {
    let raw_str = path.to_string_lossy();
    if raw_str.contains('\0') {
        return true;
    }
    let normalized = raw_str
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return true;
        }
        if let Component::Normal(seg) = comp {
            if seg.to_str() == Some("..") {
                return true;
            }
        }
    }
    if normalized
        .split('/')
        .any(|seg| seg == "..")
    {
        return true;
    }
    const SENSITIVE_PREFIXES: &[&str] = &[
        "/etc/shadow",
        "/etc/gshadow",
        "/etc/sudoers",
        "/etc/ssh",
        "/proc",
        "/sys",
        "/dev",
        "/root",
    ];
    if SENSITIVE_PREFIXES.iter().any(|p| {
        normalized == *p || normalized.starts_with(&format!("{p}/"))
    }) {
        return true;
    }
    const SENSITIVE_SEGMENTS: &[&str] = &[
        "/.ssh",
        "/.gnupg",
        "/.aws",
        "/.kube",
        "/.docker",
        "/.config/gcloud",
        "/.azure",
        "/.cargo/credentials",
        "/.cargo/credentials.toml",
        "/.git-credentials",
        "/.netrc",
        "/.npmrc",
        "/.pypirc",
        "/.pki",
        "/.local/share/keyrings",
        "/.local/share/kwalletd",
        "/.config/piulink",
        "/.config/google-chrome",
        "/.config/chromium",
        "/.config/bravesoftware",
        "/.config/microsoft-edge",
        "/.mozilla",
        "/.bashrc",
        "/.bash_profile",
        "/.bash_logout",
        "/.bash_history",
        "/.zshrc",
        "/.zprofile",
        "/.zsh_history",
        "/.profile",
        "/.xauthority",
        "/.iceauthority",
    ];
    SENSITIVE_SEGMENTS.iter().any(|s| {
        normalized == *s
            || normalized.ends_with(s)
            || normalized.contains(&format!("{s}/"))
    })
}

fn safe_client_upload_roots() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
    else {
        return Vec::new();
    };
    ["Desktop", "Documents", "Downloads", "Pictures", "Videos", "Public"]
        .into_iter()
        .map(|sub| home.join(sub))
        .filter(|p| p.is_dir())
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .collect()
}

fn resolve_safe_download_dest_dir(requested: Option<&str>) -> Result<PathBuf> {
    let default_dir = files::default_download_dir();
    std::fs::create_dir_all(&default_dir)?;
    let canonical_default = std::fs::canonicalize(&default_dir)?;
    let Some(raw) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(canonical_default);
    };
    let req_path = PathBuf::from(raw);
    if !req_path.is_absolute() || is_sensitive_client_path(&req_path) {
        anyhow::bail!("destDir must be inside default download directory {}", canonical_default.display());
    }
    if req_path.exists() {
        let meta = std::fs::symlink_metadata(&req_path)?;
        if meta.file_type().is_symlink() {
            anyhow::bail!("destDir must not be a symlink");
        }
        let canon = std::fs::canonicalize(&req_path)?;
        if !canon.starts_with(&canonical_default) {
            anyhow::bail!("destDir must stay inside {}", canonical_default.display());
        }
        return Ok(canon);
    }
    if let Some(parent) = req_path.parent() {
        if parent.exists() {
            let canon_parent = std::fs::canonicalize(parent)?;
            if canon_parent.starts_with(&canonical_default) {
                if let Some(name) = req_path.file_name() {
                    let name_str = name.to_string_lossy();
                    if name_str != "." && name_str != ".." {
                        let candidate = canon_parent.join(name);
                        if !is_sensitive_client_path(&candidate) {
                            return Ok(candidate);
                        }
                    }
                }
            }
        }
    }
    anyhow::bail!("destDir must stay inside {}", canonical_default.display());
}

fn validate_ipc_upload_path(
    raw_path: &Path,
    path_token: Option<&str>,
    picker_tokens: &Mutex<HashMap<String, PathBuf>>,
) -> Result<PathBuf> {
    if let Some(tok) = path_token.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(mut map) = picker_tokens.lock() {
            if let Some(approved_path) = map.remove(tok) {
                if is_sensitive_client_path(&approved_path) {
                    anyhow::bail!("refusing to upload sensitive path");
                }
                let meta = std::fs::symlink_metadata(&approved_path)?;
                if meta.file_type().is_symlink() || !meta.is_file() {
                    anyhow::bail!("selected path is not a regular file");
                }
                return Ok(approved_path);
            }
        }
        anyhow::bail!("invalid or expired upload pathToken");
    }
    if !raw_path.is_absolute() || is_sensitive_client_path(raw_path) {
        anyhow::bail!(
            "upload path '{}' is outside allowed shared directories or points to a sensitive path; use native file picker",
            raw_path.display()
        );
    }
    let meta = std::fs::symlink_metadata(raw_path)
        .with_context(|| format!("stat upload file {}", raw_path.display()))?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        anyhow::bail!("upload path must be a regular non-symlink file");
    }
    let canon = std::fs::canonicalize(raw_path)?;
    if is_sensitive_client_path(&canon) {
        anyhow::bail!("refusing to upload sensitive path");
    }
    let allowed_roots = safe_client_upload_roots();
    if !allowed_roots.iter().any(|r| canon.starts_with(r)) {
        anyhow::bail!(
            "upload path must be inside Desktop/Documents/Downloads/Pictures/Videos/Public or selected via native file picker"
        );
    }
    Ok(canon)
}

fn pick_local_upload_file_os_dialog() -> Result<PathBuf> {
    if let Ok(out) = std::process::Command::new("zenity")
        .args(["--file-selection", "--title=Select File to Upload"])
        .output()
    {
        if out.status.success() {
            let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
            if p.is_file() {
                return Ok(p);
            }
        }
        anyhow::bail!("file picker cancelled");
    }
    if let Ok(out) = std::process::Command::new("kdialog")
        .args(["--getopenfilename", "."])
        .output()
    {
        if out.status.success() {
            let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
            if p.is_file() {
                return Ok(p);
            }
        }
        anyhow::bail!("file picker cancelled");
    }
    anyhow::bail!("native file picker requires zenity or kdialog")
}

fn write_json(stream: &mut TcpStream, status: u16, val: &Value) -> Result<()> {
    let body = serde_json::to_vec(val)?;
    write_http(stream, status, "application/json; charset=utf-8", &body)
}

fn write_http(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct GlobalBitrateSyncReport {
    applied_session_ids: Vec<String>,
    skipped_overridden_session_ids: Vec<String>,
    failed_sessions: Vec<GlobalBitrateSyncFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct GlobalBitrateSyncFailure {
    session_id: String,
    error: String,
}

/// Applies a global bitrate update to all running sessions whose host does NOT have an explicit
/// per-host bitrate override. Sessions with a host override are skipped; send errors are recorded
/// rather than discarded.
fn apply_global_bitrate_to_sessions<F>(
    sessions: &[crate::player::ActiveStreamSession],
    registry: Option<&piulink_client_app::ComputerRegistry>,
    registry_err: Option<&str>,
    mut send_to_session: F,
) -> GlobalBitrateSyncReport
where
    F: FnMut(&str) -> Result<()>,
{
    let mut report = GlobalBitrateSyncReport::default();
    for session in sessions.iter().filter(|s| s.running) {
        if let Some(host_uuid) = session
            .host_uuid
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
        {
            match registry {
                Some(reg) => {
                    if let Some(rec) = reg.get_by_uuid(host_uuid) {
                        if rec.has_bitrate_override() {
                            report
                                .skipped_overridden_session_ids
                                .push(session.session_id.clone());
                            continue;
                        }
                    }
                }
                None => {
                    let reason = registry_err.unwrap_or("host registry unavailable");
                    report.failed_sessions.push(GlobalBitrateSyncFailure {
                        session_id: session.session_id.clone(),
                        error: format!(
                            "skipped live sync because host override could not be verified ({reason})"
                        ),
                    });
                    continue;
                }
            }
        }
        match send_to_session(&session.session_id) {
            Ok(()) => report.applied_session_ids.push(session.session_id.clone()),
            Err(err) => report.failed_sessions.push(GlobalBitrateSyncFailure {
                session_id: session.session_id.clone(),
                error: err.to_string(),
            }),
        }
    }
    report
}

/// Enriches active stream sessions with each host's effective bitrate and override status so the
/// stream control panel displays the session's own effective settings instead of global defaults.
fn enrich_sessions_with_effective_prefs(
    paths: &ClientPaths,
    mut sessions: Vec<crate::player::ActiveStreamSession>,
) -> Vec<crate::player::ActiveStreamSession> {
    let global_prefs = load_prefs(paths).unwrap_or_default();
    let reg = load_registry(paths).ok();
    for session in &mut sessions {
        let host_rec = session
            .host_uuid
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .and_then(|uuid| reg.as_ref().and_then(|r| r.get_by_uuid(uuid)));
        if let Some(rec) = host_rec {
            session.has_bitrate_override = rec.has_bitrate_override();
            if session.bitrate_kbps == 0 {
                session.bitrate_kbps = rec.effective_stream_prefs(&global_prefs).bitrate_kbps;
            }
        } else {
            session.has_bitrate_override = false;
            if session.bitrate_kbps == 0 {
                session.bitrate_kbps = global_prefs.bitrate_kbps;
            }
        }
    }
    sessions
}

/// Persists in-stream control changes. When a `host_uuid` is present, updates ONLY that host's
/// per-host settings override so live adjustments never bleed across hosts or clobber global
/// defaults — and if the registry cannot be loaded or the host record is missing, returns an error
/// without mutating global prefs. Falls back to global prefs ONLY when `host_uuid` is `None`/empty.
fn persist_stream_control_pref_for_host(
    paths: &ClientPaths,
    host_uuid: Option<&str>,
    command: &str,
    body: &Value,
) -> Result<()> {
    let Some(uuid) = host_uuid.map(str::trim).filter(|u| !u.is_empty()) else {
        return persist_stream_control_pref(paths, command, body);
    };
    if !matches!(
        command,
        "setBitrateKbps" | "setPrivacyScreen" | "setLockOnDisconnect"
    ) {
        return Ok(());
    }
    let mut reg = load_registry(paths).with_context(|| {
        format!(
            "failed to load host registry while persisting {command} for host '{uuid}'; global defaults unchanged"
        )
    })?;
    let Some(rec) = reg.get_by_uuid_mut(uuid) else {
        anyhow::bail!(
            "host '{uuid}' not found in registry while persisting {command}; global defaults unchanged"
        );
    };
    match command {
        "setBitrateKbps" => {
            if let Some(v) = body.get("value").and_then(Value::as_i64) {
                if v <= 0 {
                    anyhow::bail!("bitrateKbps must be positive");
                }
                let kbps = u32::try_from(v)
                    .map_err(|_| anyhow::anyhow!("bitrateKbps out of range"))?;
                rec.set_bitrate_override(kbps)?;
                save_registry(paths, &reg)?;
            }
            Ok(())
        }
        "setPrivacyScreen" => {
            if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                rec.privacy_screen = Some(enabled);
                save_registry(paths, &reg)?;
            }
            Ok(())
        }
        "setLockOnDisconnect" => {
            if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                rec.lock_on_disconnect = Some(enabled);
                save_registry(paths, &reg)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Persists global fallback stream control changes when no per-host session UUID is available.
fn persist_stream_control_pref(paths: &ClientPaths, command: &str, body: &Value) -> Result<()> {
    match command {
        "setBitrateKbps" => {
            if let Some(v) = body.get("value").and_then(Value::as_i64) {
                if v <= 0 {
                    anyhow::bail!("bitrateKbps must be positive");
                }
                let mut prefs = load_prefs(paths)?;
                prefs.bitrate_kbps = u32::try_from(v)
                    .map_err(|_| anyhow::anyhow!("bitrateKbps out of range"))?;
                save_prefs(paths, &prefs)?;
            }
        }
        "setPrivacyScreen" => {
            if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                let mut ui = crate::load_ui_prefs(paths);
                ui.privacy_screen = enabled;
                crate::save_ui_prefs(paths, &ui)?;
            }
        }
        "setLockOnDisconnect" => {
            if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                let mut ui = crate::load_ui_prefs(paths);
                ui.lock_on_disconnect = enabled;
                crate::save_ui_prefs(paths, &ui)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn custom_shortcuts_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn handle_shortcuts_api(paths: &ClientPaths, method: &str, body: &Value) -> Result<Value> {
    let _guard = custom_shortcuts_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if method == "GET" || body.is_null() {
        let shortcuts = crate::load_custom_shortcuts(paths)?;
        return Ok(json!({ "shortcuts": shortcuts }));
    }
    if let Some(arr) = body.get("shortcuts") {
        // Verify existing file is readable/valid before overwriting so corrupted/unreadable files are preserved.
        let _ = crate::load_custom_shortcuts(paths)?;
        let list: Vec<crate::CustomShortcut> = serde_json::from_value(arr.clone())?;
        crate::save_custom_shortcuts(paths, &list)?;
        return Ok(json!({ "shortcuts": list }));
    }
    let action = body
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or("add");
    let mut shortcuts = crate::load_custom_shortcuts(paths)?;
    match action {
        "add" => {
            let label = body["label"].as_str().unwrap_or("").trim();
            let vk = body["vk"].as_u64().unwrap_or(0) as u16;
            let modifiers = body["modifiers"].as_u64().unwrap_or(0) as u8;
            let key_name = body
                .get("keyName")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if label.is_empty() || vk == 0 {
                anyhow::bail!("shortcut label and key (vk) are required");
            }
            shortcuts.push(crate::CustomShortcut {
                id: Uuid::new_v4().to_string(),
                label: label.to_string(),
                vk,
                modifiers,
                key_name,
            });
            crate::save_custom_shortcuts(paths, &shortcuts)?;
        }
        "delete" | "remove" => {
            let id = body["id"].as_str().unwrap_or("");
            shortcuts.retain(|s| s.id != id);
            crate::save_custom_shortcuts(paths, &shortcuts)?;
        }
        other => anyhow::bail!("unknown shortcuts action: {other}"),
    }
    Ok(json!({ "shortcuts": shortcuts }))
}

/// Ensure `UiPrefs` type is used in serde checks.
#[allow(dead_code)]
fn _ui_prefs_marker(_: &UiPrefs, _: &StreamPrefs) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_paths(tag: &str) -> ClientPaths {
        let dir = std::env::temp_dir().join(format!(
            "piulink-linux-ipc-settings-{tag}-{}",
            Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        ClientPaths::resolve(Some(dir))
    }

    #[test]
    fn stream_control_persists_to_authoritative_prefs_stores() {
        let paths = test_paths("ctrl-persist");

        persist_stream_control_pref(&paths, "setBitrateKbps", &json!({ "value": 35000 })).unwrap();
        assert_eq!(load_prefs(&paths).unwrap().bitrate_kbps, 35000);

        persist_stream_control_pref(&paths, "setPrivacyScreen", &json!({ "enabled": true }))
            .unwrap();
        assert!(crate::load_ui_prefs(&paths).privacy_screen);

        persist_stream_control_pref(&paths, "setLockOnDisconnect", &json!({ "enabled": true }))
            .unwrap();
        assert!(crate::load_ui_prefs(&paths).lock_on_disconnect);

        assert!(persist_stream_control_pref(&paths, "setBitrateKbps", &json!({ "value": 0 })).is_err());

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn prefs_save_persists_resolution_mode_and_preserves_untouched_fields() {
        let paths = test_paths("prefs-save-mode");
        let mut initial = StreamPrefs::default();
        initial.preferred_display_id = Some("DP-1".to_string());
        initial.play_audio_on_host = true;
        save_prefs(&paths, &initial).unwrap();

        let state = ServerState {
            paths: paths.clone(),
            token: "test-token".to_string(),
            smoke_mode: false,
            verify_all_buttons: false,
            players: Arc::new(PlayerManager::new()),
            launch_permits: Mutex::new(HashMap::new()),
        active_p2p_tunnels: Mutex::new(HashMap::new()),
            file_queue: Arc::new(FileQueueWorker::default()),
            picker_tokens: Mutex::new(HashMap::new()),
            pending_global_bitrate_retry: Mutex::new(PendingGlobalBitrateRetry::default()),
            smoke_ack: Arc::new(Mutex::new(None)),
            on_smoke_ack: Arc::new(Mutex::new(None)),
        };

        dispatch_api(
            "POST",
            "prefs/save",
            "",
            &json!({
                "width": 2560,
                "height": 1440,
                "resolutionMode": "match_client",
                "bitrateKbps": 45000
            }),
            &state,
        )
        .unwrap();

        let reloaded = load_prefs(&paths).unwrap();
        assert_eq!(reloaded.width, 2560);
        assert_eq!(reloaded.height, 1440);
        assert_eq!(reloaded.resolution_mode, ResolutionMode::MatchClient);
        assert_eq!(reloaded.bitrate_kbps, 45000);
        assert_eq!(reloaded.preferred_display_id.as_deref(), Some("DP-1"));
        assert!(reloaded.play_audio_on_host);

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn stream_control_for_host_isolates_per_host_without_polluting_globals() {
        use piulink_client_app::{ComputerRecord, ComputerRegistry};
        let paths = test_paths("per-host-isolation");
        let mut reg = ComputerRegistry::new();
        reg.upsert(ComputerRecord::new("host-a", "Host A", "192.168.1.10"))
            .unwrap();
        reg.upsert(ComputerRecord::new("host-b", "Host B", "192.168.1.20"))
            .unwrap();
        save_registry(&paths, &reg).unwrap();

        let global_before = load_prefs(&paths).unwrap();
        let ui_before = crate::load_ui_prefs(&paths);

        persist_stream_control_pref_for_host(
            &paths,
            Some("host-b"),
            "setBitrateKbps",
            &json!({ "value": 12000 }),
        )
        .unwrap();
        persist_stream_control_pref_for_host(
            &paths,
            Some("host-b"),
            "setPrivacyScreen",
            &json!({ "enabled": true }),
        )
        .unwrap();
        persist_stream_control_pref_for_host(
            &paths,
            Some("host-b"),
            "setLockOnDisconnect",
            &json!({ "enabled": true }),
        )
        .unwrap();

        // Global defaults must remain untouched.
        assert_eq!(load_prefs(&paths).unwrap().bitrate_kbps, global_before.bitrate_kbps);
        assert_eq!(crate::load_ui_prefs(&paths).privacy_screen, ui_before.privacy_screen);
        assert_eq!(crate::load_ui_prefs(&paths).lock_on_disconnect, ui_before.lock_on_disconnect);

        // Host B has its isolated per-field overrides; Host A remains clean.
        let reloaded = load_registry(&paths).unwrap();
        let a = reloaded.get_by_uuid("host-a").unwrap();
        let b = reloaded.get_by_uuid("host-b").unwrap();
        assert!(a.stream_prefs.is_none());
        assert!(!a.has_bitrate_override());
        assert!(a.privacy_screen.is_none());
        assert!(a.lock_on_disconnect.is_none());
        assert!(
            b.stream_prefs.is_none(),
            "per-host bitrate adjustment must not snapshot full stream_prefs"
        );
        assert!(b.has_bitrate_override());
        assert_eq!(
            b.stream_prefs_overrides.as_ref().and_then(|o| o.bitrate_kbps),
            Some(12000)
        );
        assert_eq!(b.privacy_screen, Some(true));
        assert_eq!(b.lock_on_disconnect, Some(true));

        // Subsequent global changes (width, fps, codec) must still be inherited by Host B
        // while Host B keeps its 12000 kbps bitrate override.
        let mut updated_global = load_prefs(&paths).unwrap();
        updated_global.width = 2560;
        updated_global.height = 1440;
        updated_global.fps = 120;
        updated_global.codec = VideoCodecPref::Hevc;
        updated_global.bitrate_kbps = 45000;
        save_prefs(&paths, &updated_global).unwrap();

        let effective_b = b.effective_stream_prefs(&updated_global);
        assert_eq!(effective_b.bitrate_kbps, 12000);
        assert_eq!(effective_b.width, 2560);
        assert_eq!(effective_b.height, 1440);
        assert_eq!(effective_b.fps, 120);
        assert_eq!(effective_b.codec, VideoCodecPref::Hevc);

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn stream_control_with_known_host_never_falls_back_to_global_when_missing_or_unreadable() {
        use piulink_client_app::{ComputerRecord, ComputerRegistry};
        let paths = test_paths("known-host-no-global-fallback");
        let mut reg = ComputerRegistry::new();
        reg.upsert(ComputerRecord::new("host-a", "Host A", "192.168.1.10"))
            .unwrap();
        save_registry(&paths, &reg).unwrap();

        let global_before = load_prefs(&paths).unwrap();
        let ui_before = crate::load_ui_prefs(&paths);

        // 1. Known host UUID that is missing from hosts.json must error and NOT touch globals.
        assert!(persist_stream_control_pref_for_host(
            &paths,
            Some("host-missing"),
            "setBitrateKbps",
            &json!({ "value": 9000 }),
        )
        .is_err());
        assert!(persist_stream_control_pref_for_host(
            &paths,
            Some("host-missing"),
            "setPrivacyScreen",
            &json!({ "enabled": true }),
        )
        .is_err());
        assert_eq!(
            load_prefs(&paths).unwrap().bitrate_kbps,
            global_before.bitrate_kbps
        );
        assert_eq!(
            crate::load_ui_prefs(&paths).privacy_screen,
            ui_before.privacy_screen
        );

        // 2. Corrupt/unreadable hosts.json with known host UUID must error and NOT touch globals.
        std::fs::write(paths.registry_file(), "{not-valid-json").unwrap();
        assert!(persist_stream_control_pref_for_host(
            &paths,
            Some("host-a"),
            "setBitrateKbps",
            &json!({ "value": 8000 }),
        )
        .is_err());
        assert!(persist_stream_control_pref_for_host(
            &paths,
            Some("host-a"),
            "setLockOnDisconnect",
            &json!({ "enabled": true }),
        )
        .is_err());
        assert_eq!(
            load_prefs(&paths).unwrap().bitrate_kbps,
            global_before.bitrate_kbps
        );
        assert_eq!(
            crate::load_ui_prefs(&paths).lock_on_disconnect,
            ui_before.lock_on_disconnect
        );

        // 3. Genuine None host context falls back to global prefs.
        persist_stream_control_pref_for_host(
            &paths,
            None,
            "setBitrateKbps",
            &json!({ "value": 32000 }),
        )
        .unwrap();
        assert_eq!(load_prefs(&paths).unwrap().bitrate_kbps, 32000);

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn global_bitrate_sync_targets_only_non_overridden_running_sessions_and_tracks_errors() {
        use piulink_client_app::{ComputerRecord, ComputerRegistry};

        let mut reg = ComputerRegistry::new();
        reg.upsert(ComputerRecord::new("host-inherit-1", "H1", "192.168.1.11"))
            .unwrap();
        let mut host_override = ComputerRecord::new("host-override", "H2", "192.168.1.12");
        host_override.set_bitrate_override(12000).unwrap();
        reg.upsert(host_override).unwrap();
        let mut host_legacy = ComputerRecord::new("host-legacy", "H3", "192.168.1.13");
        host_legacy.stream_prefs = Some(StreamPrefs::default());
        reg.upsert(host_legacy).unwrap();
        reg.upsert(ComputerRecord::new("host-fail", "H4", "192.168.1.14"))
            .unwrap();

        let mk_session = |sid: &str, host_uuid: Option<&str>, running: bool| {
            crate::player::ActiveStreamSession {
                session_id: sid.to_string(),
                host_uuid: host_uuid.map(str::to_string),
                pid: 100,
                endpoint: "192.168.1.10".to_string(),
                title: sid.to_string(),
                width: 1920,
                height: 1080,
                fps: 60,
                codec: "hevc".to_string(),
                bitrate_kbps: 20000,
                has_bitrate_override: false,
                privacy_screen: false,
                lock_on_disconnect: false,
                running,
                ipc_socket: None,
                exit_code: None,
                last_error: None,
                telemetry: None,
                should_reconnect: false,
            }
        };

        let sessions = vec![
            mk_session("s-inherit-1", Some("host-inherit-1"), true),
            mk_session("s-override", Some("host-override"), true),
            mk_session("s-legacy", Some("host-legacy"), true),
            mk_session("s-fail", Some("host-fail"), true),
            mk_session("s-anon", None, true),
            mk_session("s-stopped", Some("host-inherit-1"), false),
        ];

        let mut sent = Vec::new();
        let report = apply_global_bitrate_to_sessions(&sessions, Some(&reg), None, |sid| {
            sent.push(sid.to_string());
            if sid == "s-fail" {
                anyhow::bail!("ipc pipe broken");
            }
            Ok(())
        });

        assert_eq!(sent, vec!["s-inherit-1", "s-fail", "s-anon"]);
        assert_eq!(report.applied_session_ids, vec!["s-inherit-1", "s-anon"]);
        assert_eq!(
            report.skipped_overridden_session_ids,
            vec!["s-override", "s-legacy"]
        );
        assert_eq!(report.failed_sessions.len(), 1);
        assert_eq!(report.failed_sessions[0].session_id, "s-fail");
        assert!(report.failed_sessions[0].error.contains("ipc pipe broken"));

        // When registry is unavailable, host-scoped sessions are not clobbered; errors recorded.
        let mut sent_no_reg = Vec::new();
        let report_no_reg = apply_global_bitrate_to_sessions(
            &sessions,
            None,
            Some("disk read error"),
            |sid| {
                sent_no_reg.push(sid.to_string());
                Ok(())
            },
        );
        assert_eq!(sent_no_reg, vec!["s-anon"]);
        assert_eq!(report_no_reg.applied_session_ids, vec!["s-anon"]);
        assert_eq!(report_no_reg.failed_sessions.len(), 4);
    }

    #[test]
    fn enrich_sessions_and_ui_script_preserve_per_session_bitrate_and_dirty_guard() {
        use piulink_client_app::{ComputerRecord, ComputerRegistry};

        let paths = test_paths("enrich-sessions");
        let mut global = StreamPrefs::default();
        global.bitrate_kbps = 35000;
        save_prefs(&paths, &global).unwrap();

        let mut reg = ComputerRegistry::new();
        let mut host_b = ComputerRecord::new("host-b", "Host B", "192.168.1.20");
        host_b.set_bitrate_override(12000).unwrap();
        reg.upsert(host_b).unwrap();
        reg.upsert(ComputerRecord::new("host-a", "Host A", "192.168.1.10"))
            .unwrap();
        save_registry(&paths, &reg).unwrap();

        let enriched = enrich_sessions_with_effective_prefs(
            &paths,
            vec![
                crate::player::ActiveStreamSession {
                    session_id: "s-b".into(),
                    host_uuid: Some("host-b".into()),
                    pid: 1,
                    endpoint: "192.168.1.20".into(),
                    title: "Host B".into(),
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    codec: "hevc".into(),
                    bitrate_kbps: 0,
                    has_bitrate_override: false,
                    privacy_screen: false,
                    lock_on_disconnect: false,
                    running: true,
                    ipc_socket: None,
                    exit_code: None,
                    last_error: None,
                    telemetry: None,
                    should_reconnect: false,
                },
                crate::player::ActiveStreamSession {
                    session_id: "s-a".into(),
                    host_uuid: Some("host-a".into()),
                    pid: 2,
                    endpoint: "192.168.1.10".into(),
                    title: "Host A".into(),
                    width: 1920,
                    height: 1080,
                    fps: 60,
                    codec: "hevc".into(),
                    bitrate_kbps: 0,
                    has_bitrate_override: false,
                    privacy_screen: false,
                    lock_on_disconnect: false,
                    running: true,
                    ipc_socket: None,
                    exit_code: None,
                    last_error: None,
                    telemetry: None,
                    should_reconnect: false,
                },
            ],
        );

        assert_eq!(enriched[0].bitrate_kbps, 12000);
        assert!(enriched[0].has_bitrate_override);
        assert_eq!(enriched[1].bitrate_kbps, 35000);
        assert!(!enriched[1].has_bitrate_override);

        // Verify generated UI script uses session bitrate + dirty guard and does not clobber
        // ctrl-bitrate-select from global refreshPrefs().
        let html = ui_assets::render_app_html("zh-CN", "dark", Some("tok"), false, false);
        assert!(html.contains("function syncInStreamControlsFromSession(session, force)"));
        assert!(html.contains("CTRL_BITRATE_DIRTY"));
        assert!(html.contains("syncInStreamControlsFromSession(activeControlSession(), sessionChanged)"));
        assert!(!html.contains("syncInStreamControlsFromPrefs(p, ui)"));

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }

    #[test]
    fn http_header_parser_rejects_duplicate_content_length_and_chunked_encoding() {
        assert!(parse_http_headers(
            "POST /api/hosts HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n"
        )
        .is_err());
        assert!(parse_http_headers(
            "POST /api/hosts HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n"
        )
        .is_err());
        assert!(parse_http_headers(
            "POST /api/hosts HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: abc\r\n"
        )
        .is_err());
        let ok = parse_http_headers(
            "POST /api/hosts HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer tok123\r\nContent-Length: 5\r\n"
        )
        .unwrap();
        assert_eq!(ok.2, 5);
        assert_eq!(ok.3.as_deref(), Some("tok123"));
    }

    #[test]
    fn ipc_ssh_and_file_security_boundaries_reject_arbitrary_exec_and_sensitive_paths() {
        let prof = ssh::SshProfile {
            id: "1".into(),
            name: "s".into(),
            host: "10.0.0.5".into(),
            port: 22,
            username: "u".into(),
            identity_file: None,
            host_key_fingerprint: None,
        };
        assert_eq!(
            resolve_ipc_ssh_command(&prof, Some("systemInfo"), "").unwrap(),
            "uname -a"
        );
        assert!(resolve_ipc_ssh_command(&prof, Some("rmRf"), "").is_err());
        assert!(is_sensitive_client_path(Path::new("/home/alice/.ssh/id_ed25519")));
        assert!(is_sensitive_client_path(Path::new("/home/alice/.kube/config")));
        assert!(is_sensitive_client_path(Path::new("/home/alice/.gnupg/private-keys-v1.d")));
        assert!(is_sensitive_client_path(Path::new("/home/alice/.config/piulink/hosts.json")));
        assert!(is_sensitive_client_path(Path::new("/etc/shadow")));
        assert!(is_sensitive_client_path(Path::new("/home/alice/Downloads/../.ssh/id_rsa")));
        assert!(is_sensitive_client_path(Path::new("../outside.txt")));
        // Legitimate dot-prefixed project directories/files must NOT be over-blocked
        assert!(!is_sensitive_client_path(Path::new("/home/alice/Documents/repo/.github/workflows/ci.yml")));
        assert!(!is_sensitive_client_path(Path::new("/home/alice/Documents/repo/.gitignore")));
        assert!(!is_sensitive_client_path(Path::new("/home/alice/Downloads/.clang-format")));
        assert!(resolve_safe_download_dest_dir(Some("/etc")).is_err());
        assert!(resolve_safe_download_dest_dir(None).is_ok());

        let tokens = Mutex::new(HashMap::new());
        assert!(validate_ipc_upload_path(
            Path::new("/etc/shadow"),
            None,
            &tokens
        )
        .is_err());
    }

    #[test]
    fn set_displays_ipc_payload_marks_single_current_display_and_distinguishes_switch_vs_refresh() {
        use piulink_client_app::CompanionInventory;

        // Display 0 is non-primary, Display 1 is primary, neither is marked selected:
        // fallback must mark ONLY the primary display (index 1) as current, not both!
        let inv = CompanionInventory::from_json(
            r#"{
                "displays": [
                    {
                        "captureIndex": 0,
                        "deviceId": "DISP-0",
                        "name": "Secondary",
                        "isPrimary": false,
                        "isSelected": false,
                        "isVirtual": false,
                        "width": 1920,
                        "height": 1080,
                        "refreshRate": 60
                    },
                    {
                        "captureIndex": 1,
                        "deviceId": "DISP-1",
                        "name": "Primary",
                        "isPrimary": true,
                        "isSelected": false,
                        "isVirtual": false,
                        "width": 2560,
                        "height": 1440,
                        "refreshRate": 120
                    }
                ]
            }"#,
        )
        .unwrap();

        let refresh_payload = build_set_displays_ipc_payload(&inv, None, None);
        assert!(refresh_payload.get("appliedDisplayIndex").is_none());
        let displays = refresh_payload["displays"].as_array().unwrap();
        let current_count = displays
            .iter()
            .filter(|d| d["current"].as_bool() == Some(true))
            .count();
        assert_eq!(current_count, 1, "exactly one display must be current");
        assert_eq!(displays[0]["current"], json!(false));
        assert_eq!(displays[1]["current"], json!(true));

        let switch_payload = build_set_displays_ipc_payload(&inv, Some("DISP-0"), Some(0));
        assert_eq!(switch_payload["appliedDisplayIndex"], json!(0));
        let sw_displays = switch_payload["displays"].as_array().unwrap();
        assert_eq!(sw_displays[0]["current"], json!(true));
        assert_eq!(sw_displays[1]["current"], json!(false));
    }

    #[test]
    fn select_display_error_payload_binds_target_index_and_tracks_latest_seq() {
        let err_payload =
            build_select_display_error_ipc_payload(2, "host declined display switch");
        assert_eq!(err_payload["protocolVersion"], json!(1));
        assert_eq!(err_payload["error"], json!("control_failed"));
        assert_eq!(err_payload["command"], json!("selectDisplay"));
        assert_eq!(err_payload["displayIndex"], json!(2));
        assert_eq!(err_payload["detail"], json!("host declined display switch"));

        let seqs: Mutex<HashMap<String, u64>> = Mutex::new(HashMap::new());
        let first = next_display_select_seq(&seqs, "sess-1");
        assert!(is_latest_display_select_seq(&seqs, "sess-1", first));
        let second = next_display_select_seq(&seqs, "sess-1");
        assert!(!is_latest_display_select_seq(&seqs, "sess-1", first));
        assert!(is_latest_display_select_seq(&seqs, "sess-1", second));
        // Independent session does not supersede sess-1.
        let other = next_display_select_seq(&seqs, "sess-2");
        assert!(is_latest_display_select_seq(&seqs, "sess-1", second));
        assert!(is_latest_display_select_seq(&seqs, "sess-2", other));
    }

    #[test]
    fn shortcuts_api_preserves_corrupted_file_and_serializes_concurrent_mutations() {
        // B491-01: corrupted JSON file must error on GET/add/delete/save and preserve original bytes.
        let corrupt_paths = test_paths("shortcuts-corrupt");
        let corrupt_raw = "{not valid json";
        std::fs::write(corrupt_paths.shortcuts_file(), corrupt_raw).unwrap();

        assert!(handle_shortcuts_api(&corrupt_paths, "GET", &Value::Null).is_err());
        assert!(handle_shortcuts_api(
            &corrupt_paths,
            "POST",
            &json!({ "action": "add", "label": "Copy", "vk": 67, "modifiers": 2, "keyName": "C" })
        )
        .is_err());
        assert!(handle_shortcuts_api(
            &corrupt_paths,
            "POST",
            &json!({ "action": "delete", "id": "any" })
        )
        .is_err());
        assert!(handle_shortcuts_api(
            &corrupt_paths,
            "POST",
            &json!({ "shortcuts": [] })
        )
        .is_err());
        assert_eq!(
            std::fs::read_to_string(corrupt_paths.shortcuts_file()).unwrap(),
            corrupt_raw,
            "corrupted shortcuts file must not be overwritten"
        );
        let _ = std::fs::remove_dir_all(&corrupt_paths.data_dir);

        // B491-01: read error (path is a directory) must also error without clobbering.
        let dir_err_paths = test_paths("shortcuts-dir-err");
        std::fs::create_dir_all(dir_err_paths.shortcuts_file()).unwrap();
        assert!(handle_shortcuts_api(&dir_err_paths, "GET", &Value::Null).is_err());
        assert!(handle_shortcuts_api(
            &dir_err_paths,
            "POST",
            &json!({ "action": "add", "label": "Copy", "vk": 67, "modifiers": 2 })
        )
        .is_err());
        assert!(dir_err_paths.shortcuts_file().is_dir());
        let _ = std::fs::remove_dir_all(&dir_err_paths.data_dir);

        // B491-02: concurrent add + delete across 12 worker threads must not lose updates or resurrect deleted items.
        let conc_paths = test_paths("shortcuts-concurrent");
        // Seed 6 items to be concurrently deleted while 6 new items are concurrently added.
        let mut to_delete_ids = Vec::new();
        for i in 0..6 {
            let res = handle_shortcuts_api(
                &conc_paths,
                "POST",
                &json!({
                    "action": "add",
                    "label": format!("seed-{i}"),
                    "vk": 65 + i,
                    "modifiers": 2,
                    "keyName": "A"
                }),
            )
            .unwrap();
            let arr = res["shortcuts"].as_array().unwrap();
            to_delete_ids.push(arr.last().unwrap()["id"].as_str().unwrap().to_string());
        }

        let barrier = Arc::new(std::sync::Barrier::new(12));
        let mut handles = Vec::new();
        for i in 0..6 {
            let p = conc_paths.clone();
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                b.wait();
                handle_shortcuts_api(
                    &p,
                    "POST",
                    &json!({
                        "action": "add",
                        "label": format!("added-{i}"),
                        "vk": 75 + i,
                        "modifiers": 2,
                        "keyName": "K"
                    }),
                )
                .unwrap();
            }));
        }
        for id in to_delete_ids {
            let p = conc_paths.clone();
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                b.wait();
                handle_shortcuts_api(&p, "POST", &json!({ "action": "delete", "id": id })).unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let final_list = crate::load_custom_shortcuts(&conc_paths).unwrap();
        let mut labels: Vec<String> = final_list.into_iter().map(|s| s.label).collect();
        labels.sort();
        assert_eq!(
            labels,
            vec![
                "added-0", "added-1", "added-2", "added-3", "added-4", "added-5"
            ]
        );
        let _ = std::fs::remove_dir_all(&conc_paths.data_dir);

        // B491-03 & B491-04: verify rendered UI JS has sequence guard, non-destructive error handling,
        // and conditional sc-label clear guard.
        let html = ui_assets::render_app_html("zh-CN", "dark", Some("tok"), false, false);
        assert!(html.contains("CUSTOM_SHORTCUTS_REQ_SEQ"));
        assert!(!html.contains("api('shortcuts').catch(() => ({ shortcuts: [] }))"));
        assert!(html.contains("if (labelInput && labelInput.value === submittedRawLabel)"));
    }

    #[test]
    fn hosts_save_accepts_empty_name_for_lan_ip_and_import_invite_persists_p2p_credentials() {
        let paths = test_paths("hero-lan-and-p2p-invite");
        let state = ServerState {
            paths: paths.clone(),
            token: "test-token".to_string(),
            smoke_mode: false,
            verify_all_buttons: false,
            players: Arc::new(PlayerManager::new()),
            launch_permits: Mutex::new(HashMap::new()),
        active_p2p_tunnels: Mutex::new(HashMap::new()),
            file_queue: Arc::new(FileQueueWorker::default()),
            picker_tokens: Mutex::new(HashMap::new()),
            pending_global_bitrate_retry: Mutex::new(PendingGlobalBitrateRetry::default()),
            smoke_ack: Arc::new(Mutex::new(None)),
            on_smoke_ack: Arc::new(Mutex::new(None)),
        };

        // The home screen supplies only an address.
        let saved = dispatch_api(
            "POST",
            "hosts/save",
            "",
            &json!({ "address": "192.0.2.46", "name": "" }),
            &state,
        )
        .expect("hosts/save with empty name must succeed");
        assert_eq!(saved["localAddress"], "192.0.2.46");
        assert_eq!(saved["name"], "Host-192.0.2.46");

        // A loopback hint is not a usable remote LAN route. Keep the invite for P2P.
        let invite_url = format!(
            "https://example.invalid/piulink/join#{}.11111111-2222-3333-4444-555555555555.{}.{}.127.0.0.1:48989",
            "a".repeat(64),
            "B".repeat(64),
            "C".repeat(64),
        );
        let imported = dispatch_api(
            "POST",
            "hosts/import-invite",
            "",
            &json!({ "name": "", "url": invite_url }),
            &state,
        )
        .expect("hosts/import-invite cross-NAT must succeed");
        assert_eq!(imported["routeMode"], "p2p");
        assert_eq!(imported["p2pInviteSaved"], true);
        assert!(
            imported["host"]["localAddress"].is_null(),
            "unreachable cross-NAT localHints must not be saved as direct localAddress: {imported}"
        );
        assert_eq!(
            load_host_invites(&paths).get("11111111-2222-3333-4444-555555555555"),
            Some(invite_url.as_str())
        );

        assert!(!imported.to_string().contains(&"C".repeat(64)));
        let uuid = imported["host"]["uuid"].as_str().unwrap();
        let different = invite_url.replace("11111111-", "22222222-");
        assert!(state.resolve_live_host_route(uuid, Some(&different)).is_err());
        assert!(dispatch_api(
            "POST", "hosts/p2p-open", "", &json!({"uuid": uuid, "url": different}), &state,
        ).is_err());
        dispatch_api("POST", "hosts/remove", "", &json!({"uuid": uuid}), &state).unwrap();
        assert!(load_host_invites(&paths).get(uuid).is_none());

        let html = ui_assets::render_app_html("zh-CN", "light", Some("tok"), false, false);
        assert!(html.contains("escapeHtml(linuxHistoryBadge(item.kind))"));
        assert!(!html.contains("esc(display)"), "undefined history escaping aborts the home connection before hosts/save");
        assert!(html.contains("hosts/p2p-open"), "UI must wire hosts/p2p-open for cross-NAT P2P connections");
        assert!(html.contains("hosts/discover"), "UI must wire hosts/discover for LAN host scanning");

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }
}
