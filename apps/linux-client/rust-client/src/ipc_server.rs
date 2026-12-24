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
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use uuid::Uuid;

use crate::{
    clipboard, companion, files, gamestream, invite, load_prefs, load_registry,
    load_rendezvous_servers, local_host, p2p_tunnel, player::PlayerManager, run_diagnostics,
    save_host_record, save_prefs, save_registry, save_rendezvous_servers, ssh, ui_assets,
    ClientPaths, UiPrefs, DEFAULT_COMPANION_PORT,
};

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
    running: AtomicBool,
    store_lock: Mutex<()>,
}

struct ServerState {
    paths: ClientPaths,
    token: String,
    smoke_mode: bool,
    verify_all_buttons: bool,
    players: PlayerManager,
    active_p2p_tunnels: Mutex<HashMap<String, p2p_tunnel::P2pTunnelHandle>>,
    file_queue: Arc<FileQueueWorker>,
    smoke_ack: Arc<Mutex<Option<SmokeAck>>>,
    on_smoke_ack: Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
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
                let reg = load_registry(&paths)?;
                let (host, companion_port) = if let Some(rec) = reg.get_by_uuid(&item.host_uuid) {
                    let h = rec
                        .preferred_address()
                        .ok_or_else(|| anyhow::anyhow!("host '{}' has no address", rec.name))?;
                    (
                        h.to_string(),
                        rec.companion_port.unwrap_or(DEFAULT_COMPANION_PORT),
                    )
                } else {
                    (item.host_uuid.clone(), DEFAULT_COMPANION_PORT)
                };
                if local_host::is_self_host_address(&host) {
                    anyhow::bail!("不能连接本机作为远程主机。");
                }
                let identity = gamestream::ClientIdentity::load_or_create(&paths.identity_dir())?;
                let uploaded = companion::upload_transfer_file(
                    &host,
                    companion_port,
                    &identity,
                    &PathBuf::from(&item.local_path),
                    Duration::from_secs(60),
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

impl ServerState {
    fn prune_dead_p2p_tunnels(tunnels: &mut HashMap<String, p2p_tunnel::P2pTunnelHandle>) {
        tunnels.retain(|_, handle| handle.session.alive());
    }

    fn cleanup_p2p_tunnels(&self) {
        if let Ok(mut tunnels) = self.active_p2p_tunnels.lock() {
            Self::prune_dead_p2p_tunnels(&mut tunnels);
        }
    }
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

    let players = PlayerManager::new();
    let drop_paths = paths.clone();
    players.set_drop_handler(Arc::new(move |ev| {
        let host = ev
            .host_uuid
            .as_deref()
            .and_then(|uuid| {
                load_registry(&drop_paths)
                    .ok()
                    .and_then(|reg| reg.get_by_uuid(uuid).and_then(|r| r.preferred_address().map(str::to_owned)))
            })
            .unwrap_or_else(|| {
                let raw = ev.endpoint.trim();
                raw.rsplit_once(':')
                    .filter(|(_, port)| port.parse::<u16>().is_ok())
                    .map(|(h, _)| h.trim_matches(['[', ']']).to_owned())
                    .unwrap_or_else(|| raw.to_owned())
            });
        if host.is_empty() || local_host::is_self_host_address(&host) {
            return;
        }
        let Ok(identity) = gamestream::ClientIdentity::load_or_create(&drop_paths.identity_dir()) else {
            return;
        };
        let host_uuid = ev.host_uuid.unwrap_or_else(|| host.clone());
        for raw_path in ev.paths {
            let local_path = PathBuf::from(&raw_path);
            let mut store = files::FileTransferStore::load(&drop_paths.files_file()).unwrap_or_default();
            let item_id = store.enqueue_send(&host_uuid, &local_path).ok().map(|item| {
                store.mark_in_progress(&item.id);
                let _ = store.save(&drop_paths.files_file());
                item.id
            });
            match companion::upload_dropped_transfer_file(
                &host,
                DEFAULT_COMPANION_PORT,
                &identity,
                &local_path,
                ev.drop_nx,
                ev.drop_ny,
                Duration::from_secs(15),
            ) {
                Ok(uploaded) => {
                    if let Some(id) = item_id {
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

    let file_queue = Arc::new(FileQueueWorker::default());
    let state = Arc::new(ServerState {
        paths: paths.clone(),
        token: token.clone(),
        smoke_mode,
        verify_all_buttons,
        players,
        active_p2p_tunnels: Mutex::new(HashMap::new()),
        file_queue: file_queue.clone(),
        smoke_ack: smoke_ack.clone(),
        on_smoke_ack: on_smoke_ack.clone(),
    });
    if files::FileTransferStore::load(&paths.files_file())
        .ok()
        .is_some_and(|s| {
            s.items.iter().any(|i| {
                i.direction == files::TransferDirection::Send
                    && i.state == files::TransferState::Queued
            })
        })
    {
        trigger_file_queue_drainer(paths, file_queue);
    }
    let shutdown_clone = shutdown.clone();
    let url = format!("http://127.0.0.1:{port}/?token={token}");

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
            let st = state.clone();
            thread::spawn(move || {
                let _ = handle_connection(stream, &st);
            });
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

fn handle_connection(mut stream: TcpStream, state: &ServerState) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;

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
    let mut lines = header_text.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let target = parts.next().unwrap_or("/");

    let mut content_length: usize = 0;
    let mut header_token: Option<String> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if kl == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if kl == "x-piulink-token" {
                header_token = Some(val.to_string());
            }
        }
    }

    let mut body = buf[header_end + 4..].to_vec();
    if content_length > 2 * 1024 * 1024 {
        write_http(&mut stream, 413, "text/plain", b"Body too large")?;
        return Ok(());
    }
    while body.len() < content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query_token = query.split('&').find_map(|kv| kv.strip_prefix("token="));

    // Static assets (index requires query token; theme.css is public on loopback)
    if method == "GET" && path == "/theme.css" {
        let css = ui_assets::app_stylesheet();
        write_http(&mut stream, 200, "text/css; charset=utf-8", css.as_bytes())?;
        return Ok(());
    }
    if method == "GET" && path == "/" {
        if query_token != Some(state.token.as_str()) {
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
        if header_token.as_deref() != Some(state.token.as_str()) {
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
) -> Result<(String, String, u16)> {
    let companion_port =
        parse_valid_port(body.get("companionPort"), "companionPort")?.unwrap_or(DEFAULT_COMPANION_PORT);

    if let Some(direct_host) = body
        .get("host")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if local_host::is_self_host_address(direct_host) {
            anyhow::bail!("不能连接本机作为远程主机。");
        }
        let uuid = body
            .get("hostUuid")
            .and_then(Value::as_str)
            .unwrap_or(direct_host)
            .to_string();
        return Ok((uuid, direct_host.to_string(), companion_port));
    }

    let query_uuid = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("hostUuid="))
        .filter(|s| !s.is_empty());
    let host_uuid = body
        .get("hostUuid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(query_uuid);

    let reg = load_registry(&state.paths)?;
    let rec = if let Some(uuid) = host_uuid {
        reg.get_by_uuid(uuid)
            .ok_or_else(|| anyhow::anyhow!("host '{uuid}' not found"))?
    } else {
        reg.list()
            .into_iter()
            .next()
            .ok_or_else(|| anyhow::anyhow!("no saved host available for file transfer"))?
    };
    let host = rec
        .preferred_address()
        .ok_or_else(|| anyhow::anyhow!("host '{}' has no address", rec.name))?;
    if local_host::is_self_host_address(host) {
        anyhow::bail!("不能连接本机作为远程主机。");
    }
    Ok((rec.uuid.clone(), host.to_string(), companion_port))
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
            if let Some(v) = body.get("captureSystemKeys").and_then(Value::as_bool) {
                ui.capture_system_keys = v;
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
        "hosts/save" => {
            let name = body["name"].as_str().unwrap_or("").trim();
            let address = body["address"].as_str().unwrap_or("").trim();
            if name.is_empty() || address.is_empty() {
                anyhow::bail!("host name and address are required");
            }
            if local_host::is_self_host_address(address) {
                anyhow::bail!("不能连接本机作为远程主机。");
            }
            let uuid = body["uuid"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    load_registry(&state.paths)
                        .ok()
                        .and_then(|reg| reg.get_by_address(address).map(|r| r.uuid.clone()))
                })
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let port = parse_valid_port(body.get("port"), "port")?;
            let mac = body["mac"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let rec = save_host_record(&state.paths, &uuid, name, address, port, mac)?;
            Ok(serde_json::to_value(rec)?)
        }
        "hosts/import-invite" => {
            let url = body["url"].as_str().unwrap_or("");
            let parsed = invite::parse_invite_link(url)?;
            let name = body["name"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Host-{}", &parsed.host_id[..8]));
            let configured_servers = load_rendezvous_servers(&state.paths);
            let (addr, port, resolved_server, resolved_addresses) =
                if let Some((hint_addr, hint_port)) = invite::best_local_hint(&parsed) {
                    (hint_addr, hint_port, None, Vec::new())
                } else {
                    match p2p_tunnel::resolve_presence_concurrent(&parsed, &configured_servers) {
                        Ok((winner, presence)) => {
                            let best_ip = presence.addresses.first().cloned().unwrap_or_default();
                            if best_ip.trim().is_empty() {
                                anyhow::bail!("邀请链接未解析到可用主机地址，请确认被控端在线或改用局域网地址");
                            }
                            (best_ip, None, Some(winner), presence.addresses)
                        }
                        Err(err) => {
                            anyhow::bail!("邀请链接解析失败，未能获取主机地址: {err}");
                        }
                    }
                };
            let rec = save_host_record(&state.paths, &parsed.host_id, &name, &addr, port, None)?;
            Ok(json!({
                "host": rec,
                "invite": parsed,
                "resolvedServer": resolved_server,
                "resolvedAddresses": resolved_addresses,
            }))
        }
        "hosts/p2p-resolve" => {
            state.cleanup_p2p_tunnels();
            let url = body["url"].as_str().unwrap_or("");
            let parsed = invite::parse_invite_link(url)?;
            let configured_servers = load_rendezvous_servers(&state.paths);
            let (winner, presence) =
                p2p_tunnel::resolve_presence_concurrent(&parsed, &configured_servers)?;
            Ok(json!({
                "server": winner,
                "presence": presence,
            }))
        }
        "hosts/p2p-open" => {
            state.cleanup_p2p_tunnels();
            let url = body["url"].as_str().unwrap_or("");
            let parsed = invite::parse_invite_link(url)?;
            let configured_servers = load_rendezvous_servers(&state.paths);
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
            let port =
                parse_valid_port(body.get("port"), "port")?.unwrap_or(DEFAULT_COMPANION_PORT);
            let password = body.get("password").and_then(Value::as_str);
            let invitation = body.get("invitation").and_then(Value::as_str);
            let request_approval = body
                .get("requestApproval")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let auth_timeout = if password.is_none() && request_approval {
                // No short timeout while waiting for interactive host owner approval.
                Duration::from_secs(3600)
            } else {
                Duration::from_secs(15)
            };
            let res = crate::authorize_and_connect_host_with_options(
                &state.paths,
                uuid,
                port,
                password,
                invitation,
                request_approval,
                auth_timeout,
            )?;
            Ok(serde_json::to_value(res)?)
        }
        "hosts/wake" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let reg = load_registry(&state.paths)?;
            let mac = reg
                .get_by_uuid(uuid)
                .and_then(|h| h.mac_address.clone())
                .ok_or_else(|| anyhow::anyhow!("no MAC address saved for host '{uuid}'"))?;
            let bytes = piulink_client_app::send_wol(&mac, "255.255.255.255", DEFAULT_WOL_PORT)?;
            Ok(json!({ "mac": mac, "bytesSent": bytes }))
        }
        "hosts/apps" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let reg = load_registry(&state.paths)?;
            let rec = reg
                .get_by_uuid(uuid)
                .ok_or_else(|| anyhow::anyhow!("host '{uuid}' not found"))?;
            crate::guard_app_list_fetch(rec)?;
            let host = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("host has no address"))?;
            if local_host::is_self_host_address(host) {
                anyhow::bail!("不能连接本机作为远程主机。");
            }
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let pinned_fp = rec
                .server_cert_pem
                .as_deref()
                .and_then(gamestream::cert_pem_fingerprint_bytes);
            let apps = gamestream::fetch_app_list(
                host,
                rec.http_port,
                rec.https_port,
                &identity,
                pinned_fp,
                Duration::from_secs(5),
            )?;
            Ok(json!({ "apps": apps }))
        }
        "hosts/displays" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let reg = load_registry(&state.paths)?;
            let rec = reg
                .get_by_uuid(uuid)
                .ok_or_else(|| anyhow::anyhow!("host '{uuid}' not found"))?;
            let host = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("host has no address"))?;
            if local_host::is_self_host_address(host) {
                anyhow::bail!("不能连接本机作为远程主机。");
            }
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let inv = companion::fetch_companion_displays_mtls(
                host,
                DEFAULT_COMPANION_PORT,
                &identity,
                Duration::from_secs(5),
            )
            .or_else(|_| {
                companion::fetch_companion_displays(
                    host,
                    DEFAULT_COMPANION_PORT,
                    Duration::from_secs(5),
                )
            })?;
            Ok(serde_json::to_value(inv)?)
        }
        "stream/launch" => {
            let uuid = body["uuid"].as_str().unwrap_or("");
            let app_id = body["appId"].as_u64().unwrap_or(0) as u32;
            let app_title = body["appTitle"].as_str().unwrap_or("Desktop");
            let reg = load_registry(&state.paths)?;
            let rec = reg
                .get_by_uuid(uuid)
                .ok_or_else(|| anyhow::anyhow!("host '{uuid}' not found"))?;
            let host = rec
                .preferred_address()
                .ok_or_else(|| anyhow::anyhow!("host has no address"))?;
            if local_host::is_self_host_address(host) {
                anyhow::bail!("不能连接本机作为远程主机。");
            }
            let global_prefs = load_prefs(&state.paths)?;
            let prefs = rec.effective_stream_prefs(&global_prefs);
            let ui_prefs = crate::load_ui_prefs(&state.paths);
            let smart_super_screen = rec
                .smart_super_screen
                .unwrap_or(ui_prefs.smart_super_screen);
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let pinned_fp = rec
                .server_cert_pem
                .as_deref()
                .and_then(gamestream::cert_pem_fingerprint_bytes);
            let companion_port = rec.companion_port.unwrap_or(DEFAULT_COMPANION_PORT);
            let prepared_id =
                crate::device_access::DeviceKey::load_or_create(&state.paths.identity_dir())
                    .ok()
                    .and_then(|dev_key| {
                        companion::prepare_host_display_select(
                            host,
                            companion_port,
                            &identity,
                            &dev_key,
                            prefs.preferred_display_id.as_deref(),
                            smart_super_screen,
                            None,
                            Duration::from_secs(10),
                        )
                        .ok()
                        .flatten()
                    });
            let live_client_size = body
                .get("clientWidth")
                .and_then(Value::as_u64)
                .zip(body.get("clientHeight").and_then(Value::as_u64))
                .and_then(|(w, h)| {
                    Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?))
                });
            let mut cfg = gamestream::negotiate_stream_launch_with_client_size(
                host,
                rec.http_port,
                rec.https_port,
                app_id,
                app_title,
                &prefs,
                live_client_size,
                &identity,
                pinned_fp,
                prepared_id.as_deref(),
                Duration::from_secs(8),
            )?;
            cfg.smart_super_screen = smart_super_screen;
            cfg.privacy_screen = rec.privacy_screen.unwrap_or(ui_prefs.privacy_screen);
            cfg.lock_on_disconnect = rec
                .lock_on_disconnect
                .unwrap_or(ui_prefs.lock_on_disconnect);
            cfg.capture_system_keys = rec
                .capture_system_keys
                .unwrap_or(ui_prefs.capture_system_keys);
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
                .launch_for_host(&cfg, Some(uuid.to_string()))?;
            Ok(serde_json::to_value(session)?)
        }
        "stream/sessions" => Ok(serde_json::to_value(state.players.list())?),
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
            let host_uuid = body
                .get("hostUuid")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .or_else(|| {
                    let sessions = state.players.list();
                    if let Some(sid) = session_id {
                        sessions
                            .into_iter()
                            .find(|s| s.session_id == sid)
                            .and_then(|s| s.host_uuid)
                    } else {
                        sessions
                            .into_iter()
                            .find(|s| s.running)
                            .and_then(|s| s.host_uuid)
                    }
                });
            persist_stream_control_pref_for_host(
                &state.paths,
                host_uuid.as_deref(),
                command,
                body,
            )?;
            Ok(json!({ "ok": true, "command": command }))
        }
        "shortcuts" => {
            if method == "GET" || body.is_null() {
                let shortcuts = crate::load_custom_shortcuts(&state.paths);
                return Ok(json!({ "shortcuts": shortcuts }));
            }
            if let Some(arr) = body.get("shortcuts") {
                let list: Vec<crate::CustomShortcut> = serde_json::from_value(arr.clone())?;
                crate::save_custom_shortcuts(&state.paths, &list)?;
                return Ok(json!({ "shortcuts": list }));
            }
            let action = body
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("add");
            let mut shortcuts = crate::load_custom_shortcuts(&state.paths);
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
                    crate::save_custom_shortcuts(&state.paths, &shortcuts)?;
                }
                "delete" | "remove" => {
                    let id = body["id"].as_str().unwrap_or("");
                    shortcuts.retain(|s| s.id != id);
                    crate::save_custom_shortcuts(&state.paths, &shortcuts)?;
                }
                other => anyhow::bail!("unknown shortcuts action: {other}"),
            }
            Ok(json!({ "shortcuts": shortcuts }))
        }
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
        "ssh/exec" => {
            let id = body["id"].as_str().unwrap_or("");
            let cmd = body["command"].as_str().unwrap_or("");
            let store = ssh::SshStore::load(&state.paths.ssh_file())?;
            let prof = store
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("SSH profile '{id}' not found"))?;
            let res = ssh::run_ssh_command(prof, cmd)?;
            Ok(serde_json::to_value(res)?)
        }
        "files/roots" => {
            let (host_uuid, host, companion_port) = resolve_transfer_target(state, body, query)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let roots = companion::fetch_transfer_roots(
                &host,
                companion_port,
                &identity,
                Duration::from_secs(10),
            )?;
            Ok(json!({
                "hostUuid": host_uuid,
                "host": host,
                "roots": roots,
            }))
        }
        "files/queue" => {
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
                let (host_uuid, host, companion_port) =
                    resolve_transfer_target(state, body, query)?;
                let identity =
                    gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
                let listed = companion::fetch_transfer_list(
                    &host,
                    companion_port,
                    &identity,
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
            let store = files::FileTransferStore::load(&state.paths.files_file())?;
            Ok(serde_json::to_value(store)?)
        }
        "files/download" => {
            let remote_path = body
                .get("remotePath")
                .or_else(|| body.get("path"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("remotePath is required"))?;
            let (host_uuid, host, companion_port) = resolve_transfer_target(state, body, query)?;
            let dest_dir = body
                .get("destDir")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(files::default_download_dir);
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let downloaded = companion::download_transfer_file(
                &host,
                companion_port,
                &identity,
                remote_path,
                &dest_dir,
                Duration::from_secs(15),
            )?;
            let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
            let item = store.record_receive(
                &host_uuid,
                &downloaded.file_name,
                &PathBuf::from(&downloaded.local_path),
                downloaded.size_bytes,
            );
            if let Err(err) = store.save(&state.paths.files_file()) {
                crate::append_client_log(&format!("[WARN] files/download store save failed: {err}"));
            }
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
            let local_path = PathBuf::from(local_path_str);
            let (host_uuid, host, companion_port) = resolve_transfer_target(state, body, query)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
            let item = store.enqueue_send(&host_uuid, &local_path)?;
            store.mark_in_progress(&item.id);
            if let Err(err) = store.save(&state.paths.files_file()) {
                crate::append_client_log(&format!("[WARN] files/upload store save failed: {err}"));
            }

            match companion::upload_transfer_file(
                &host,
                companion_port,
                &identity,
                &local_path,
                Duration::from_secs(15),
            ) {
                Ok(uploaded) => {
                    store.mark_completed(&item.id, uploaded.size_bytes);
                    if let Err(err) = store.save(&state.paths.files_file()) {
                        crate::append_client_log(&format!("[WARN] files/upload completion save failed: {err}"));
                    }
                    let updated = store
                        .items
                        .iter()
                        .find(|i| i.id == item.id)
                        .cloned()
                        .unwrap_or(item);
                    Ok(json!({
                        "ok": true,
                        "upload": uploaded,
                        "item": updated,
                    }))
                }
                Err(err) => {
                    store.mark_failed(&item.id, err.to_string());
                    if let Err(save_err) = store.save(&state.paths.files_file()) {
                        crate::append_client_log(&format!("[WARN] files/upload failure save failed: {save_err}"));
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
            let (host_uuid, host, companion_port) = resolve_transfer_target(state, body, query)?;
            let identity = gamestream::ClientIdentity::load_or_create(&state.paths.identity_dir())?;
            let mut store = files::FileTransferStore::load(&state.paths.files_file())?;
            let mut uploads = Vec::new();
            for local_path in paths {
                let item = store.enqueue_send(&host_uuid, &local_path)?;
                store.mark_in_progress(&item.id);
                if let Err(err) = store.save(&state.paths.files_file()) {
                    crate::append_client_log(&format!("[WARN] files/drop-upload store save failed: {err}"));
                }
                match companion::upload_dropped_transfer_file(
                    &host,
                    companion_port,
                    &identity,
                    &local_path,
                    drop_nx,
                    drop_ny,
                    Duration::from_secs(15),
                ) {
                    Ok(uploaded) => {
                        store.mark_completed(&item.id, uploaded.size_bytes);
                        if let Err(err) = store.save(&state.paths.files_file()) {
                            crate::append_client_log(&format!("[WARN] files/drop-upload completion save failed: {err}"));
                        }
                        uploads.push(uploaded);
                    }
                    Err(err) => {
                        store.mark_failed(&item.id, err.to_string());
                        if let Err(save_err) = store.save(&state.paths.files_file()) {
                            crate::append_client_log(&format!("[WARN] files/drop-upload failure save failed: {save_err}"));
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
            let local_path = PathBuf::from(body["localPath"].as_str().unwrap_or(""));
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
        "clipboard/read" => Ok(json!({ "text": clipboard::read_clipboard_text()? })),
        "clipboard/write" => {
            let text = body["text"].as_str().unwrap_or("");
            clipboard::write_clipboard_text(text)
                .or_else(|_| crate::gtk_webview::set_clipboard_text(text))?;
            Ok(json!({ "ok": true }))
        }
        "prefs" => Ok(serde_json::to_value(load_prefs(&state.paths)?)?),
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
                prefs.codec = match v.to_ascii_lowercase().as_str() {
                    "h264" => VideoCodecPref::H264,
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
            if prefs.bitrate_kbps != prev_bitrate {
                let _ = state.players.send_stream_ipc_command(
                    None,
                    &json!({
                        "protocolVersion": 1,
                        "command": "setBitrateKbps",
                        "value": prefs.bitrate_kbps,
                    }),
                );
            }
            Ok(serde_json::to_value(prefs)?)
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
            let update = match piulink_tunnel::updates::check("linux-suite", current_ver) {
                Ok(Some(rel)) if !rel.version.eq_ignore_ascii_case(&skipped) => json!({
                    "version": rel.version,
                    "currentVersion": current_ver,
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
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    Ok(())
}

/// Persists in-stream control changes. When a `host_uuid` is present and registered in
/// `hosts.json`, updates ONLY that host's per-host settings override so live adjustments never
/// bleed across hosts or clobber global defaults. Falls back to global prefs only when no host
/// context is available.
fn persist_stream_control_pref_for_host(
    paths: &ClientPaths,
    host_uuid: Option<&str>,
    command: &str,
    body: &Value,
) -> Result<()> {
    if let Some(uuid) = host_uuid.filter(|u| !u.trim().is_empty()) {
        if let Ok(mut reg) = load_registry(paths) {
            if let Some(rec) = reg.get_by_uuid_mut(uuid) {
                match command {
                    "setBitrateKbps" => {
                        if let Some(v) = body.get("value").and_then(Value::as_i64) {
                            if v <= 0 {
                                anyhow::bail!("bitrateKbps must be positive");
                            }
                            let mut prefs = match rec.stream_prefs.clone() {
                                Some(existing) => existing,
                                None => load_prefs(paths)?,
                            };
                            prefs.bitrate_kbps = u32::try_from(v)
                                .map_err(|_| anyhow::anyhow!("bitrateKbps out of range"))?;
                            prefs.validate()?;
                            rec.stream_prefs = Some(prefs);
                            save_registry(paths, &reg)?;
                        }
                        return Ok(());
                    }
                    "setPrivacyScreen" => {
                        if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                            rec.privacy_screen = Some(enabled);
                            save_registry(paths, &reg)?;
                        }
                        return Ok(());
                    }
                    "setLockOnDisconnect" => {
                        if let Some(enabled) = body.get("enabled").and_then(Value::as_bool) {
                            rec.lock_on_disconnect = Some(enabled);
                            save_registry(paths, &reg)?;
                        }
                        return Ok(());
                    }
                    _ => return Ok(()),
                }
            }
        }
    }
    persist_stream_control_pref(paths, command, body)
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
            players: PlayerManager::new(),
            active_p2p_tunnels: Mutex::new(HashMap::new()),
            file_queue: Arc::new(FileQueueWorker::default()),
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

        // Host B has its isolated overrides; Host A remains clean.
        let reloaded = load_registry(&paths).unwrap();
        let a = reloaded.get_by_uuid("host-a").unwrap();
        let b = reloaded.get_by_uuid("host-b").unwrap();
        assert!(a.stream_prefs.is_none());
        assert!(a.privacy_screen.is_none());
        assert!(a.lock_on_disconnect.is_none());
        assert_eq!(b.stream_prefs.as_ref().unwrap().bitrate_kbps, 12000);
        assert_eq!(b.privacy_screen, Some(true));
        assert_eq!(b.lock_on_disconnect, Some(true));

        let _ = std::fs::remove_dir_all(&paths.data_dir);
    }
}
