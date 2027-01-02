//! Pure-Rust Android Application Engine.
//!
//! Owns client TLS identity, computer registry, preferences, mDNS discovery,
//! GameStream HTTP/mTLS, pairing / device access, app list, WOL, and unified
//! JSON-RPC dispatch for the thin Android shell.

pub mod companion_term;
pub mod device_access;
pub mod discovery;
pub mod gamestream;
pub mod identity;
pub mod input;
pub mod microphone;
pub mod policies;
pub mod ssh;
pub mod storage;
pub mod transfer;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jni::{
    objects::{JClass, JString},
    sys::jstring,
    JNIEnv,
};
use piulink_client_app::send_wol;
use serde_json::{json, Value};

use self::identity::AndroidIdentity;
use self::storage::{AndroidComputer, AndroidStorage, HostPairState, HostState};

pub struct AndroidAppEngine {
    pub data_dir: PathBuf,
    pub identity: AndroidIdentity,
    pub storage: Mutex<AndroidStorage>,
}

impl AndroidAppEngine {
    pub fn init(data_dir: PathBuf) -> anyhow::Result<Self> {
        let identity = AndroidIdentity::load_or_create(&data_dir)?;
        let storage = AndroidStorage::load(&data_dir);
        Ok(Self {
            data_dir,
            identity,
            storage: Mutex::new(storage),
        })
    }

    pub fn invoke(&self, method: &str, params: &Value) -> Value {
        match self.invoke_inner(method, params) {
            Ok(data) => json!({ "ok": true, "data": data }),
            Err(err) => json!({ "ok": false, "error": err.to_string() }),
        }
    }

    fn invoke_inner(&self, method: &str, params: &Value) -> anyhow::Result<Value> {
        match method {
            "sshGenerateKeypair" => {
                let comment = params
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .unwrap_or("PiuLink-Android");
                let pair = ssh::generate_ed25519_keypair(comment)?;
                Ok(serde_json::to_value(pair)?)
            }

            "sshPublicKeyFromPrivate" => {
                let pem = req_str(params, "privatePem")?;
                let comment = params
                    .get("comment")
                    .and_then(|v| v.as_str())
                    .unwrap_or("PiuLink-Android");
                let pub_key = ssh::public_key_from_private_pem(pem, comment)?;
                Ok(json!({ "publicOpenssh": pub_key }))
            }

            "sshBeginConnect" => {
                let host = req_str(params, "host")?;
                let port = params.get("port").and_then(|v| v.as_u64()).unwrap_or(22) as u16;
                let user = req_str(params, "user")?;
                let private_pem = req_str(params, "privatePem")?;
                let expected_host_key_b64 = params
                    .get("expectedHostKeyB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u32;
                let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u32;
                let step = ssh::begin_connect_with_terminal(
                    host,
                    port,
                    user,
                    private_pem,
                    expected_host_key_b64,
                    cols,
                    rows,
                    params.get("initialCommand").and_then(|v| v.as_str()).map(str::to_owned),
                )?;
                Ok(serde_json::to_value(step)?)
            }

            "sshCompleteTrust" => {
                let pending_id = req_str(params, "pendingId")?;
                let accepted = params
                    .get("accepted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let (session_id, host_key, fp) = ssh::complete_connect_trust(pending_id, accepted)?;
                Ok(json!({
                    "sessionId": session_id,
                    "hostKeyB64": host_key,
                    "fingerprint": fp,
                }))
            }

            "sshConnect" => {
                let host = req_str(params, "host")?;
                let port = params.get("port").and_then(|v| v.as_u64()).unwrap_or(22) as u16;
                let user = req_str(params, "user")?;
                let private_pem = req_str(params, "privatePem")?;
                let expected_host_key_b64 = params
                    .get("expectedHostKeyB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u32;
                let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u32;
                let (session_id, host_key, fp) = ssh::connect_shell(
                    host,
                    port,
                    user,
                    private_pem,
                    expected_host_key_b64,
                    cols,
                    rows,
                )?;
                Ok(json!({
                    "sessionId": session_id,
                    "hostKeyB64": host_key,
                    "fingerprint": fp,
                }))
            }

            "sshSend" => {
                let session_id = req_str(params, "sessionId")?;
                let data_b64 = req_str(params, "dataB64")?;
                let bytes = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    data_b64,
                )?;
                ssh::send_input(session_id, &bytes)?;
                Ok(json!({ "ok": true }))
            }

            "sshResize" => {
                let session_id = req_str(params, "sessionId")?;
                let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u32;
                let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u32;
                ssh::resize_pty(session_id, cols, rows)?;
                Ok(json!({ "ok": true }))
            }

            "sshPoll" => {
                let session_id = req_str(params, "sessionId")?;
                let (bytes, closed) = ssh::poll_output(session_id)?;
                Ok(json!({
                    "dataB64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &bytes),
                    "closed": closed,
                }))
            }

            "sshClose" => {
                let session_id = req_str(params, "sessionId")?;
                ssh::close_session(session_id);
                Ok(json!({ "ok": true }))
            }

            "deviceAccessAuthorize" => {
                let host = req_str(params, "host")?;
                let port = params
                    .get("port")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(48011) as u16;
                let host_key = req_str(params, "hostKey")?;
                let pub_key = req_str(params, "devicePubKeyB64")?;
                let sig = req_str(params, "signatureB64")?;
                let device_name = params
                    .get("deviceName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("PiuLink Android");
                let password = params
                    .get("password")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let invitation = params.get("invitationB64").and_then(|v| v.as_str());
                let ask_owner = params
                    .get("askOwner")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let direct = params
                    .get("directAddress")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let reply = device_access::authorize(
                    host,
                    port,
                    host_key,
                    &self.identity,
                    pub_key,
                    sig,
                    device_name,
                    password,
                    invitation,
                    ask_owner,
                    direct,
                )?;
                Ok(serde_json::to_value(reply)?)
            }

            "deviceAccessDiscoverKey" => {
                let host = req_str(params, "host")?;
                let port = params.get("port").and_then(|v| v.as_u64()).unwrap_or(48011) as u16;
                let key = device_access::discover_key(host, port)?;
                Ok(json!({ "hostKey": key }))
            }

            "deviceAccessOpen" => {
                let host = req_str(params, "host")?;
                let port = params.get("port").and_then(|v| v.as_u64()).unwrap_or(48011) as u16;
                let host_key = req_str(params, "hostKey")?;
                let opened = device_access::open_session(host, port, host_key, &self.identity)?;
                Ok(serde_json::to_value(opened)?)
            }

            "deviceAccessFinish" => {
                let session_id = req_str(params, "sessionId")?;
                let pub_key = req_str(params, "devicePubKeyB64")?;
                let sig = req_str(params, "signatureB64")?;
                let device_name = params
                    .get("deviceName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("PiuLink Android");
                let password = params.get("password").and_then(|v| v.as_str());
                let invitation = params.get("invitationB64").and_then(|v| v.as_str());
                let ask_owner = params
                    .get("askOwner")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let direct = params
                    .get("directAddress")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let reply = device_access::finish_session(
                    session_id,
                    pub_key,
                    sig,
                    device_name,
                    password,
                    invitation,
                    ask_owner,
                    direct,
                )?;
                Ok(serde_json::to_value(reply)?)
            }

            "deviceAccessCancel" => {
                let session_id = req_str(params, "sessionId")?;
                device_access::cancel_session(session_id);
                Ok(json!({ "ok": true }))
            }

            "transferSendFile" => {
                let host = req_str(params, "host")?;
                let port = params.get("port").and_then(|v| v.as_u64()).unwrap_or(48012) as u16;
                let cert_b64 = req_str(params, "serverCertDerB64")?;
                let cert_der = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    cert_b64,
                )?;
                let device_id = req_str(params, "deviceId")?;
                let token = req_str(params, "token")?;
                let filename = req_str(params, "filename")?;
                let local_path = req_str(params, "localPath")?;
                let sent = transfer::send_file(
                    host,
                    port,
                    &cert_der,
                    &self.identity,
                    device_id,
                    token,
                    filename,
                    local_path,
                )?;
                Ok(json!({ "bytesSent": sent }))
            }

            "micStart" => {
                let host = req_str(params, "host")?.to_string();
                let port = params.get("port").and_then(|v| v.as_u64()).unwrap_or(48011) as u16;
                let session_uuid = req_str(params, "session")?.to_string();
                let cert_b64 = req_str(params, "serverCertDerB64")?;
                let cert_der = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    cert_b64,
                )?;
                let backend = params
                    .get("requestedBackend")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let preferred_input_device_id = params
                    .get("preferredInputDeviceId")
                    .and_then(|v| v.as_i64())
                    .filter(|&id| id > 0)
                    .map(|id| id as i32);
                let use_voice_comm = params
                    .get("useVoiceCommunication")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let id = microphone::start_session(
                    host,
                    port,
                    session_uuid,
                    cert_der,
                    self.identity.clone(),
                    backend,
                    preferred_input_device_id,
                    use_voice_comm,
                );
                Ok(json!({ "sessionId": id }))
            }

            "micPoll" => {
                let id = req_str(params, "sessionId")?;
                match microphone::poll_session(id) {
                    Some(st) => Ok(serde_json::to_value(st)?),
                    None => Ok(json!({ "state": "stopped", "stopReason": "connection_lost" })),
                }
            }

            "micStop" => {
                let id = req_str(params, "sessionId")?;
                microphone::stop_session(id);
                Ok(json!({ "ok": true }))
            }

            "companionTermConnect" => {
                let host = req_str(params, "host")?;
                let port = params.get("port").and_then(|v| v.as_u64()).unwrap_or(48011) as u16;
                let session_id = req_str(params, "sessionId")?;
                let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u16;
                let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
                let cert_b64 = req_str(params, "serverCertDerB64")?;
                let cert_der = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    cert_b64,
                )?;
                let conn_id = companion_term::connect(
                    host,
                    port,
                    session_id,
                    cols,
                    rows,
                    &cert_der,
                    &self.identity,
                )?;
                Ok(json!({ "connId": conn_id }))
            }

            "companionTermSend" => {
                let conn_id = req_str(params, "connId")?;
                let data_b64 = req_str(params, "dataB64")?;
                let bytes = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    data_b64,
                )?;
                companion_term::send_input(conn_id, bytes)?;
                Ok(json!({ "ok": true }))
            }

            "companionTermResize" => {
                let conn_id = req_str(params, "connId")?;
                let cols = params.get("cols").and_then(|v| v.as_u64()).unwrap_or(80) as u16;
                let rows = params.get("rows").and_then(|v| v.as_u64()).unwrap_or(24) as u16;
                companion_term::resize(conn_id, cols, rows)?;
                Ok(json!({ "ok": true }))
            }

            "companionTermPoll" => {
                let conn_id = req_str(params, "connId")?;
                Ok(serde_json::to_value(companion_term::poll(conn_id))?)
            }

            "companionTermClose" => {
                let conn_id = req_str(params, "connId")?;
                companion_term::close(conn_id);
                Ok(json!({ "ok": true }))
            }

            "getMatteThemeCss" => Ok(json!({
                "css": piulink_matte_ui::full_theme_css(),
            })),

            "evalPreferAv1" => {
                let host = params.get("host").and_then(|v| v.as_str()).unwrap_or("");
                let width = params.get("width").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let height = params.get("height").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let metered = params
                    .get("meteredNetwork")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                Ok(json!({
                    "preferAv1": policies::prefer_av1(host, width, height, metered),
                    "isTailscale": policies::is_tailscale_address(host),
                }))
            }

            "evalPhysicalMode" => {
                let route = params.get("route").and_then(|v| v.as_str()).unwrap_or("local");
                let width = params.get("width").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let height = params.get("height").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                let fps = params.get("fps").and_then(|v| v.as_i64()).unwrap_or(60) as i32;
                let automatic = params
                    .get("automatic")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let pref = params
                    .get("preference")
                    .and_then(|v| v.as_str())
                    .unwrap_or("balanced");
                let save_data = params
                    .get("saveData")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let mode = policies::physical_mode(route, width, height, fps, automatic, pref, save_data);
                Ok(serde_json::to_value(mode)?)
            }

            "getIdentity" => Ok(json!({
                "uniqueId": self.identity.unique_id,
                "fingerprint": self.identity.fingerprint_sha256,
            })),

            "listComputers" => {
                let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                Ok(json!({ "computers": guard.computers_matte_json() }))
            }

            "importLegacyComputers" => {
                let arr = params
                    .get("computers")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                let mut imported = 0usize;
                for item in arr {
                    if let Ok(pc) = serde_json::from_value::<AndroidComputer>(item) {
                        if !pc.uuid.trim().is_empty() {
                            guard.upsert_computer(pc)?;
                            imported += 1;
                        }
                    }
                }
                Ok(json!({
                    "imported": imported,
                    "computers": guard.computers_matte_json(),
                }))
            }

            "importLegacyPrefs" => {
                let map = params
                    .get("prefs")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                for (k, v) in map {
                    let s = match v {
                        Value::String(s) => s,
                        Value::Bool(b) => b.to_string(),
                        Value::Number(n) => n.to_string(),
                        other => other.to_string(),
                    };
                    guard.state.prefs.insert(k, s);
                }
                guard.save()?;
                Ok(json!({ "count": guard.state.prefs.len() }))
            }

            "getSettingsJson" => {
                let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                Ok(serde_json::to_value(&guard.state.prefs)?)
            }

            "setPref" => {
                let key = params
                    .get("key")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing key"))?;
                let val = params
                    .get("value")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| anyhow::anyhow!("missing value"))?;
                {
                    let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                    guard.set_pref(key, val)?;
                }
                if key == "checkbox_aaudio_enabled" {
                    crate::bridge::set_aaudio_enabled(val == "true" || val == "1");
                }
                Ok(json!({ "key": key, "value": val }))
            }

            "setRemark" => {
                let uuid = req_str(params, "uuid")?;
                let remark = params.get("remark").and_then(|v| v.as_str()).unwrap_or("");
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                guard.set_remark(uuid, remark)?;
                Ok(json!({ "computers": guard.computers_matte_json() }))
            }

            "removeComputer" => {
                let uuid = req_str(params, "uuid")?;
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                let removed = guard.remove_computer(uuid)?;
                Ok(json!({
                    "removed": removed,
                    "computers": guard.computers_matte_json(),
                }))
            }

            "saveAutoUnlock" => {
                let uuid = req_str(params, "uuid")?;
                let cred = req_str(params, "credential")?;
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                guard.save_auto_unlock(uuid, cred)?;
                Ok(json!({ "computers": guard.computers_matte_json() }))
            }

            "clearAutoUnlock" => {
                let uuid = req_str(params, "uuid")?;
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                guard.clear_auto_unlock(uuid)?;
                Ok(json!({ "computers": guard.computers_matte_json() }))
            }

            "wakeComputer" => {
                let uuid = req_str(params, "uuid")?;
                let (mac, addr) = {
                    let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                    let pc = guard
                        .find_computer(uuid)
                        .ok_or_else(|| anyhow::anyhow!("computer not found"))?;
                    (
                        pc.mac_address
                            .clone()
                            .ok_or_else(|| anyhow::anyhow!("missing MAC address"))?,
                        pc.preferred_address()
                            .unwrap_or("255.255.255.255")
                            .to_string(),
                    )
                };
                let bytes = send_wol(&mac, &addr, 9)?;
                Ok(json!({ "bytesSent": bytes, "mac": mac, "target": addr }))
            }

            "scanLanHosts" => {
                let duration_ms = params
                    .get("durationMs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1200)
                    .clamp(300, 4000);
                let hosts: Vec<Value> = discovery::scan_lan_hosts(Duration::from_millis(duration_ms))
                    .into_iter()
                    .map(|h| {
                        json!({
                            "ip": h.ip,
                            "port": h.port,
                            "hostname": h.hostname,
                        })
                    })
                    .collect();
                Ok(json!({ "hosts": hosts }))
            }

            "refreshDiscovery" => {
                let duration_ms = params
                    .get("durationMs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1400)
                    .clamp(300, 4000);
                let discovered = discovery::scan_lan_hosts(Duration::from_millis(duration_ms));
                let mut probed = Vec::new();

                for host in discovered {
                    if let Ok(info) = gamestream::fetch_server_info(
                        &host.ip,
                        host.port,
                        host.port.saturating_sub(5),
                        &self.identity,
                        None,
                    ) {
                        let cert_b64 = info.server_cert_der.as_ref().map(|d| {
                            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, d)
                        });
                        let pc = AndroidComputer {
                            uuid: info.unique_id.clone(),
                            name: info.hostname.clone(),
                            local_address: Some(host.ip.clone()),
                            active_address: Some(host.ip.clone()),
                            http_port: host.port,
                            https_port: info.https_port,
                            companion_port: info.companion_port,
                            mac_address: info.mac.clone(),
                            server_cert_der_b64: cert_b64,
                            pair_state: if info.paired {
                                HostPairState::Paired
                            } else {
                                HostPairState::NotPaired
                            },
                            state: HostState::Online,
                            running_game_id: info.current_game,
                            server_codec_modes: info.server_codec_modes,
                            app_version: info.app_version.clone(),
                            ..Default::default()
                        };
                        probed.push(pc);
                    }
                }

                // Also poll known saved computers
                let saved: Vec<AndroidComputer> = {
                    let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                    guard.state.computers.clone()
                };
                for mut pc in saved {
                    if probed.iter().any(|p| p.uuid.eq_ignore_ascii_case(&pc.uuid)) {
                        continue;
                    }
                    if let Some(addr) = pc.preferred_address().map(String::from) {
                        let cert = pc.server_cert_der();
                        match gamestream::fetch_server_info(
                            &addr,
                            pc.http_port,
                            pc.https_port,
                            &self.identity,
                            cert.as_deref(),
                        ) {
                            Ok(info) => {
                                pc.name = info.hostname;
                                pc.https_port = info.https_port;
                                pc.companion_port = info.companion_port;
                                pc.pair_state = if info.paired {
                                    HostPairState::Paired
                                } else {
                                    HostPairState::NotPaired
                                };
                                pc.state = HostState::Online;
                                pc.running_game_id = info.current_game;
                                pc.server_codec_modes = info.server_codec_modes;
                                if let Some(mac) = info.mac {
                                    pc.mac_address = Some(mac);
                                }
                                probed.push(pc);
                            }
                            Err(_) => {
                                pc.state = HostState::Offline;
                                probed.push(pc);
                            }
                        }
                    }
                }

                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                for pc in probed {
                    guard.upsert_computer(pc)?;
                }
                Ok(json!({ "computers": guard.computers_matte_json() }))
            }

            "addManual" => {
                let raw = req_str(params, "address")?.trim().to_string();
                if raw.is_empty() {
                    anyhow::bail!("empty address");
                }
                let (host, port) = parse_host_port(&raw, 47989);
                let info = gamestream::fetch_server_info(
                    &host,
                    port,
                    port.saturating_sub(5),
                    &self.identity,
                    None,
                )?;
                let cert_b64 = info.server_cert_der.as_ref().map(|d| {
                    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, d)
                });
                let pc = AndroidComputer {
                    uuid: info.unique_id.clone(),
                    name: info.hostname.clone(),
                    manual_address: Some(host.clone()),
                    active_address: Some(host),
                    http_port: port,
                    https_port: info.https_port,
                    companion_port: info.companion_port,
                    mac_address: info.mac.clone(),
                    server_cert_der_b64: cert_b64,
                    pair_state: if info.paired {
                        HostPairState::Paired
                    } else {
                        HostPairState::NotPaired
                    },
                    state: HostState::Online,
                    running_game_id: info.current_game,
                    server_codec_modes: info.server_codec_modes,
                    app_version: info.app_version,
                    ..Default::default()
                };
                let uuid = pc.uuid.clone();
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                guard.upsert_computer(pc)?;
                Ok(json!({
                    "uuid": uuid,
                    "computers": guard.computers_matte_json(),
                }))
            }

            "publicHttpsRequest" => {
                let url = req_str(params, "url")?;
                let http_method = params
                    .get("method")
                    .and_then(|v| v.as_str())
                    .unwrap_or("GET");
                let body_str = params.get("body").and_then(|v| v.as_str());
                let content_type = params
                    .get("contentType")
                    .and_then(|v| v.as_str())
                    .unwrap_or("application/json");
                let timeout_ms = params
                    .get("timeoutMs")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(7000)
                    .clamp(1000, 30000);
                let follow_redirects = params
                    .get("followRedirects")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let cfg = ureq::Agent::config_builder()
                    .timeout_global(Some(Duration::from_millis(timeout_ms)))
                    .max_redirects(if follow_redirects { 5 } else { 0 })
                    .http_status_as_error(false)
                    .proxy(None)
                    .build();
                let agent = ureq::Agent::new_with_config(cfg);

                let auth_header = params.get("authorization").and_then(|v| v.as_str());

                let mut resp = if http_method.eq_ignore_ascii_case("POST") {
                    let mut req = agent
                        .post(url)
                        .header("Content-Type", content_type)
                        .header("User-Agent", "PiuLink-Android-Rust");
                    if let Some(auth) = auth_header.filter(|s| !s.is_empty()) {
                        req = req.header("Authorization", auth);
                    }
                    req.send(body_str.unwrap_or(""))
                        .map_err(|e| anyhow::anyhow!("public POST failed: {e}"))?
                } else {
                    let mut req = agent
                        .get(url)
                        .header("Cache-Control", "no-cache")
                        .header("User-Agent", "PiuLink-Android-Rust");
                    if let Some(auth) = auth_header.filter(|s| !s.is_empty()) {
                        req = req.header("Authorization", auth);
                    }
                    req.call()
                        .map_err(|e| anyhow::anyhow!("public GET failed: {e}"))?
                };
                let status = resp.status().as_u16();
                let date_header = resp
                    .headers()
                    .get("Date")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let body = resp
                    .body_mut()
                    .read_to_string()
                    .unwrap_or_default();
                Ok(json!({
                    "status": status,
                    "dateHeader": date_header,
                    "body": body,
                }))
            }

            "rawGameStreamBytes" => {
                let scheme = params
                    .get("scheme")
                    .and_then(|v| v.as_str())
                    .unwrap_or("https");
                let host = req_str(params, "host")?;
                let port = params
                    .get("port")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(if scheme == "https" { 48984 } else { 48989 }) as u16;
                let path = req_str(params, "path")?;
                let server_cert = params
                    .get("serverCertDerB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .and_then(|b64| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).ok()
                    });
                let io_timeout = params
                    .get("timeoutMs")
                    .and_then(|v| v.as_u64())
                    .map(|ms| Duration::from_millis(ms.clamp(2_000, 130_000)))
                    .unwrap_or(Duration::from_secs(20));

                let result = if scheme.eq_ignore_ascii_case("https") {
                    gamestream::https_request_with_timeout(
                        host,
                        port,
                        "GET",
                        path,
                        None,
                        None,
                        &self.identity,
                        server_cert.as_deref(),
                        io_timeout,
                    )
                    .map(|(st, body, _)| (st, body))
                } else {
                    gamestream::http_get_with_timeout(host, port, path, io_timeout)
                };
                match result {
                    Ok((status, body)) => Ok(json!({
                        "status": status,
                        "bodyB64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &body),
                    })),
                    Err(e) => Ok(json!({
                        "status": 0,
                        "error": e.to_string(),
                    })),
                }
            }

            "rawGameStreamRequest" => {
                let scheme = params
                    .get("scheme")
                    .and_then(|v| v.as_str())
                    .unwrap_or("http");
                let host = req_str(params, "host")?;
                let port = params
                    .get("port")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(if scheme == "https" { 48984 } else { 48989 }) as u16;
                let path = req_str(params, "path")?;
                let server_cert = params
                    .get("serverCertDerB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .and_then(|b64| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).ok()
                    });

                let io_timeout = params
                    .get("timeoutMs")
                    .and_then(|v| v.as_u64())
                    .map(|ms| Duration::from_millis(ms.clamp(2_000, 130_000)))
                    .unwrap_or(Duration::from_secs(20));

                let result = if scheme.eq_ignore_ascii_case("https") {
                    gamestream::https_request_with_timeout(
                        host,
                        port,
                        "GET",
                        path,
                        None,
                        None,
                        &self.identity,
                        server_cert.as_deref(),
                        io_timeout,
                    )
                    .map(|(st, body, _)| (st, body))
                } else {
                    gamestream::http_get_with_timeout(host, port, path, io_timeout)
                };

                match result {
                    Ok((status, body)) => Ok(json!({
                        "status": status,
                        "body": String::from_utf8_lossy(&body),
                    })),
                    Err(e) => {
                        let msg = e.to_string();
                        let cert_mismatch = msg.contains("certificate fingerprint mismatch");
                        Ok(json!({
                            "status": 0,
                            "error": msg,
                            "certMismatch": cert_mismatch,
                        }))
                    }
                }
            }

            "companionHttpsRequest" => {
                let host = req_str(params, "host")?;
                let port = params
                    .get("port")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(48011) as u16;
                let http_method = params
                    .get("method")
                    .and_then(|v| v.as_str())
                    .unwrap_or("GET");
                let path = req_str(params, "path")?;
                let body_str = params.get("body").and_then(|v| v.as_str());
                let content_type = params.get("contentType").and_then(|v| v.as_str());
                let server_cert = params
                    .get("serverCertDerB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .and_then(|b64| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).ok()
                    });
                let io_timeout = params
                    .get("timeoutMs")
                    .and_then(|v| v.as_u64())
                    .map(|ms| Duration::from_millis(ms.clamp(2_000, 130_000)))
                    .unwrap_or(Duration::from_secs(25));
                let (status, resp_body, peer_cert) = gamestream::https_request_with_timeout(
                    host,
                    port,
                    http_method,
                    path,
                    body_str.map(str::as_bytes),
                    content_type,
                    &self.identity,
                    server_cert.as_deref(),
                    io_timeout,
                )?;
                let body_utf8 = String::from_utf8_lossy(&resp_body).into_owned();
                let peer_cert_b64 = peer_cert.map(|d| {
                    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, d)
                });
                Ok(json!({
                    "status": status,
                    "body": body_utf8,
                    "peerCertDerB64": peer_cert_b64,
                }))
            }

            "loadAppsDirect" => {
                let host = req_str(params, "host")?;
                let https_port = params
                    .get("httpsPort")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(47984) as u16;
                let server_cert = params
                    .get("serverCertDerB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .and_then(|b64| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).ok()
                    });
                let apps = gamestream::fetch_app_list(
                    host,
                    https_port,
                    &self.identity,
                    server_cert.as_deref(),
                )?;
                Ok(json!({ "apps": apps }))
            }

            "quitAppDirect" => {
                let host = req_str(params, "host")?;
                let https_port = params
                    .get("httpsPort")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(47984) as u16;
                let server_cert = params
                    .get("serverCertDerB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .and_then(|b64| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).ok()
                    });
                gamestream::quit_app(host, https_port, &self.identity, server_cert.as_deref())?;
                Ok(json!({ "ok": true }))
            }

            "serverInfoDirect" => {
                let host = req_str(params, "host")?;
                let http_port = params
                    .get("httpPort")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(47989) as u16;
                let https_port = params
                    .get("httpsPort")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(http_port.saturating_sub(5) as u64) as u16;
                let server_cert = params
                    .get("serverCertDerB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .and_then(|b64| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).ok()
                    });
                let info = gamestream::fetch_server_info(
                    host,
                    http_port,
                    https_port,
                    &self.identity,
                    server_cert.as_deref(),
                )?;
                Ok(serde_json::to_value(info)?)
            }

            "loadApps" => {
                let uuid = req_str(params, "uuid")?;
                let pc = {
                    let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .find_computer(uuid)
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("computer not found"))?
                };
                let host = pc
                    .preferred_address()
                    .ok_or_else(|| anyhow::anyhow!("no host address"))?;
                let cert = pc.server_cert_der();
                let apps = gamestream::fetch_app_list(
                    host,
                    pc.https_port,
                    &self.identity,
                    cert.as_deref(),
                )?;
                Ok(json!({
                    "uuid": pc.uuid,
                    "runningGameId": pc.running_game_id,
                    "apps": apps,
                }))
            }

            "quitRunningApp" => {
                let uuid = req_str(params, "uuid")?;
                let pc = {
                    let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .find_computer(uuid)
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("computer not found"))?
                };
                let host = pc
                    .preferred_address()
                    .ok_or_else(|| anyhow::anyhow!("no host address"))?;
                let cert = pc.server_cert_der();
                gamestream::quit_app(host, pc.https_port, &self.identity, cert.as_deref())?;
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(c) = guard.find_computer_mut(uuid) {
                    c.running_game_id = 0;
                    guard.save()?;
                }
                Ok(json!({ "computers": guard.computers_matte_json() }))
            }

            "requestDeviceAccess" => {
                let uuid = req_str(params, "uuid")?;
                let device_name = params
                    .get("deviceName")
                    .and_then(|v| v.as_str())
                    .unwrap_or("PiuLink Android");
                let password = params.get("password").and_then(|v| v.as_str());
                let pc = {
                    let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .find_computer(uuid)
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("computer not found"))?
                };
                let host = pc
                    .preferred_address()
                    .ok_or_else(|| anyhow::anyhow!("no host address"))?;
                let expected_cert = params
                    .get("serverCertDerB64")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .and_then(|b64| {
                        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64).ok()
                    })
                    .or_else(|| pc.server_cert_der())
                    .filter(|d| !d.is_empty())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "pinned server certificate is required for requestDeviceAccess"
                        )
                    })?;
                let status = gamestream::request_device_access(
                    host,
                    pc.companion_port,
                    &self.identity,
                    device_name,
                    password,
                    &expected_cert,
                )?;
                if status.approved {
                    let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(c) = guard.find_computer_mut(uuid) {
                        c.pair_state = HostPairState::Paired;
                        if let Some(cert_b64) = &status.server_cert_der_b64 {
                            c.server_cert_der_b64 = Some(cert_b64.clone());
                        }
                        guard.save()?;
                    }
                }
                Ok(serde_json::to_value(status)?)
            }

            "getHistory" => {
                let guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                Ok(json!({ "history": guard.state.history }))
            }

            "recordConnection" => {
                let uuid = req_str(params, "uuid")?;
                let route = params
                    .get("route")
                    .and_then(|v| v.as_str())
                    .unwrap_or("lan");
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64)
                    .unwrap_or(0);
                let mut guard = self.storage.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(pc) = guard.find_computer_mut(uuid) {
                    pc.last_connected_ms = now_ms;
                    let entry = storage::HistoryEntry {
                        uuid: pc.uuid.clone(),
                        name: pc.display_name().to_string(),
                        address: pc.preferred_address().unwrap_or("").to_string(),
                        route: route.to_string(),
                        timestamp_ms: now_ms,
                    };
                    guard.push_history(entry)?;
                }
                Ok(json!({ "ok": true }))
            }

            other => anyhow::bail!("unknown Rust RPC method: {other}"),
        }
    }
}

fn req_str<'a>(params: &'a Value, key: &str) -> anyhow::Result<&'a str> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("missing string parameter '{key}'"))
}

fn parse_host_port(raw: &str, default_port: u16) -> (String, u16) {
    let trimmed = raw
        .trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let host_part = trimmed.split('/').next().unwrap_or(trimmed);
    if let Some((h, p)) = host_part.rsplit_once(':') {
        if let Ok(port) = p.parse::<u16>() {
            return (h.trim_matches(['[', ']']).to_string(), port);
        }
    }
    (host_part.trim_matches(['[', ']']).to_string(), default_port)
}

static ENGINE: OnceLock<Mutex<Option<Arc<AndroidAppEngine>>>> = OnceLock::new();

fn engine_slot() -> &'static Mutex<Option<Arc<AndroidAppEngine>>> {
    ENGINE.get_or_init(|| Mutex::new(None))
}

fn jstr(env: &mut JNIEnv<'_>, s: &JString<'_>) -> Option<String> {
    if s.is_null() {
        return None;
    }
    match env.get_string(s) {
        Ok(val) => Some(val.into()),
        Err(_) => {
            let _ = env.exception_clear();
            None
        }
    }
}

fn ret_str(env: &mut JNIEnv<'_>, text: &str) -> jstring {
    env.new_string(text)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeInitApp<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    data_dir: JString<'local>,
) -> jstring {
    let Some(dir) = jstr(&mut env, &data_dir).filter(|s| !s.trim().is_empty()) else {
        return ret_str(&mut env, r#"{"ok":false,"error":"empty data_dir"}"#);
    };
    let res = match AndroidAppEngine::init(PathBuf::from(dir)) {
        Ok(engine) => {
            let fp = engine.identity.fingerprint_sha256.clone();
            let uid = engine.identity.unique_id.clone();
            let mut slot = engine_slot().lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(Arc::new(engine));
            json!({ "ok": true, "uniqueId": uid, "fingerprint": fp })
        }
        Err(err) => json!({ "ok": false, "error": err.to_string() }),
    };
    ret_str(&mut env, &res.to_string())
}

#[no_mangle]
pub extern "system" fn Java_com_limelight_piulink_PiuLinkRustBridge_nativeInvoke<'local>(
    mut env: JNIEnv<'local>,
    _clazz: JClass<'local>,
    method: JString<'local>,
    params_json: JString<'local>,
) -> jstring {
    let Some(method_str) = jstr(&mut env, &method) else {
        return ret_str(&mut env, r#"{"ok":false,"error":"null method"}"#);
    };
    let params_str = jstr(&mut env, &params_json).unwrap_or_else(|| "{}".to_string());
    let params: Value = serde_json::from_str(&params_str).unwrap_or_else(|_| json!({}));

    let engine = {
        let slot = engine_slot().lock().unwrap_or_else(|e| e.into_inner());
        slot.clone()
    };
    let out = match engine {
        Some(eng) => eng.invoke(&method_str, &params),
        None => json!({ "ok": false, "error": "AndroidAppEngine not initialized" }),
    };
    ret_str(&mut env, &out.to_string())
}
