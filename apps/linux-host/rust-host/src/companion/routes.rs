use super::approvals::{ApprovalDecision, PendingApprovalQueue};
use super::auth::{authorize_http_route_with_transport, canonical_peer_ip};
use super::lease::{
    acquire_display_lease, release_display_lease, renew_display_lease, revoke_display_lease,
    ActiveDisplayLease,
};
use super::sessions::{ActiveSessionGuard, SessionKind};
use super::transport::{
    read_body_with_deadline, read_headers_with_deadline, write_http_json, CompanionIo,
};
use super::{
    CompanionServerConfig, DisplayRefresherCell, LeaseCell, LockStateProbeCell,
    StreamDisconnectCell, UnlockControllerCell, MAX_BODY_BYTES,
};
use crate::auto_unlock::{is_screen_locked, is_valid_credential, trigger_unlock, AutoUnlockController};
use crate::display::{
    build_companion_inventory, create_virtual_display, remove_virtual_display, validate_selection,
    virtual_display_status, DisplayRestoreJournal, LinuxDisplay,
};
use crate::host_state::{
    load_paired_fingerprints_from_file, HostStateData, PairedDevice, FILE_TRANSFER_PORT,
};
use crate::microphone::{
    LinuxMicrophoneOutput, LinuxMicrophoneSlotGuard, MicrophoneManager, MIC_PCM_FRAME_BYTES,
};
use crate::ssh_approval::{compute_openssh_fingerprint, SshApprovalManager};
use anyhow::Result;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use piulink_client_app::DisplaySelectionRequest;
use rand::RngCore;
use serde::Deserialize;
use std::io::BufReader;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

const DIAG_UPLOAD_MAX_INFLIGHT: usize = 2;
const DIAG_UPLOAD_COOLDOWN: Duration = Duration::from_secs(10);
static DIAG_UPLOAD_INFLIGHT: AtomicUsize = AtomicUsize::new(0);
static DIAG_UPLOAD_LAST_AT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

struct DiagUploadInflightGuard;
impl Drop for DiagUploadInflightGuard {
    fn drop(&mut self) {
        DIAG_UPLOAD_INFLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

fn is_valid_correlation_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
use uuid::Uuid;
use zeroize::Zeroize;

pub(super) fn refresh_displays_if_configured(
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
    let stream_disconnect: StreamDisconnectCell = Arc::new(RwLock::new(None));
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
        &stream_disconnect,
        deadline,
        deadline,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_http_request_io<S: CompanionIo>(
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
    stream_disconnect: &StreamDisconnectCell,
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
    let mut headers = std::collections::HashMap::<String, String>::new();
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
        headers.insert(key.to_ascii_lowercase(), val.to_string());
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
        headers.get("x-piulink-local-token").map(String::as_str),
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
        ("POST", "/v1/sessions/disconnect") => {
            let parsed = if body.is_empty() {
                Ok(serde_json::json!({ "scope": "all" }))
            } else {
                serde_json::from_slice::<serde_json::Value>(&body)
            };
            match parsed {
                Ok(val) => {
                    let scope = val
                        .get("scope")
                        .and_then(|v| v.as_str())
                        .unwrap_or("all")
                        .trim();
                    let peer_filter = if scope.eq_ignore_ascii_case("peer") {
                        let fp = val
                            .get("fingerprint")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        let Some(fp) = fp else {
                            let resp = serde_json::json!({ "error": "missing_fingerprint" });
                            return write_http_json(
                                stream,
                                400,
                                "Bad Request",
                                &serde_json::to_vec(&resp).unwrap(),
                            );
                        };
                        Some(fp.to_ascii_uppercase())
                    } else if scope.eq_ignore_ascii_case("all") {
                        None
                    } else {
                        let resp = serde_json::json!({ "error": "invalid_scope" });
                        return write_http_json(
                            stream,
                            400,
                            "Bad Request",
                            &serde_json::to_vec(&resp).unwrap(),
                        );
                    };

                    let filter_ref = peer_filter.as_deref();
                    let lease_released = revoke_display_lease(leases, filter_ref);
                    if lease_released || filter_ref.is_none() {
                        if let Some(ref journal_path) = snapshot.display_journal_path {
                            let journal = DisplayRestoreJournal::new(journal_path.clone());
                            let _ = journal.clear();
                        }
                    }
                    let mic_disconnected =
                        super::sessions::disconnect_sessions(SessionKind::Microphone, filter_ref);
                    if let Some(ref mic_path) = snapshot.microphone_state_path {
                        if let Ok(mut mgr) = MicrophoneManager::open(mic_path.clone()) {
                            let _ = mgr.revoke_leases(filter_ref);
                        }
                    }
                    let files_disconnected =
                        super::sessions::disconnect_sessions(SessionKind::FileTransfer, filter_ref);
                    let terminal_disconnected = super::terminal::disconnect_sessions(filter_ref);

                    if let Some(fp) = filter_ref {
                        if let Ok(mut guard) = state.write() {
                            guard
                                .paired_fingerprints
                                .retain(|existing| !existing.eq_ignore_ascii_case(fp));
                            guard.remove_session_authorized_fingerprint(fp);
                        }
                        approvals.deny_for_fingerprint(fp);
                    } else {
                        if let Ok(mut guard) = state.write() {
                            if let Some(ref hs_path) = snapshot.host_state_path {
                                if let Ok(fps) = load_paired_fingerprints_from_file(hs_path) {
                                    guard.paired_fingerprints = fps;
                                }
                            }
                            guard.session_authorized_fingerprints.clear();
                        }
                        approvals.deny_all();
                    }

                    let (has_stream_handler, stream_disconnected) = match stream_disconnect
                        .read()
                        .ok()
                        .and_then(|g| g.clone())
                    {
                        Some(cb) => (true, cb(filter_ref)),
                        None => (false, false),
                    };
                    let disconnected = !has_stream_handler || stream_disconnected;
                    let resp = serde_json::json!({
                        "ok": true,
                        "disconnected": disconnected,
                        "streamDisconnected": stream_disconnected,
                        "microphoneDisconnected": mic_disconnected,
                        "filesDisconnected": files_disconnected,
                        "terminalDisconnected": terminal_disconnected,
                        "leaseReleased": lease_released,
                    });
                    write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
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
                    if let Some(dec) = parsed_dec.filter(|_| !id.is_empty()) {
                        let resolved = approvals.decide(id, dec);
                        let resp = serde_json::json!({
                            "ok": true,
                            "resolved": resolved,
                            "id": id,
                            "decision": raw_dec
                        });
                        write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
                    } else {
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
        ("GET", "/v1/displays/virtual") => {
            let status = virtual_display_status();
            let payload = serde_json::to_vec(&status).unwrap_or_default();
            write_http_json(stream, 200, "OK", &payload)?;
        }
        ("POST", "/v1/displays/virtual/create") => {
            let parsed = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default();
            let width = parsed
                .get("width")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(1920);
            let height = parsed
                .get("height")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(1080);
            let fps = parsed
                .get("fps")
                .and_then(|v| v.as_u64())
                .map(|v| v as u32)
                .unwrap_or(60);
            match create_virtual_display(width, height, fps) {
                Ok(status) => {
                    let _ = refresh_displays_if_configured(state, refresher, &snapshot.displays);
                    let payload = serde_json::to_vec(&status).unwrap_or_default();
                    write_http_json(stream, 200, "OK", &payload)?;
                }
                Err(err) => {
                    let resp = serde_json::json!({ "error": err.to_string() });
                    write_http_json(
                        stream,
                        500,
                        "Internal Server Error",
                        &serde_json::to_vec(&resp).unwrap_or_default(),
                    )?;
                }
            }
        }
        ("POST", "/v1/displays/virtual/remove") => {
            match remove_virtual_display() {
                Ok(status) => {
                    let _ = refresh_displays_if_configured(state, refresher, &snapshot.displays);
                    let payload = serde_json::to_vec(&status).unwrap_or_default();
                    write_http_json(stream, 200, "OK", &payload)?;
                }
                Err(err) => {
                    let resp = serde_json::json!({ "error": err.to_string() });
                    write_http_json(
                        stream,
                        500,
                        "Internal Server Error",
                        &serde_json::to_vec(&resp).unwrap_or_default(),
                    )?;
                }
            }
        }
        ("POST", "/v1/displays/select") => {
            let parsed: Result<DisplaySelectionRequest, _> = serde_json::from_slice(&body);
            match parsed {
                Ok(sel) => {
                    let raw_json = serde_json::from_slice::<serde_json::Value>(&body).ok();
                    let smart_super_screen = raw_json.as_ref().and_then(|v| {
                        v.get("smartSuperScreen")
                            .or_else(|| v.get("smart_super_screen"))
                            .and_then(serde_json::Value::as_bool)
                    });
                    let explicit_device_id = sel
                        .device_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let displays =
                        refresh_displays_if_configured(state, refresher, &snapshot.displays);
                    let target = if let Some(id) = explicit_device_id {
                        displays.iter().find(|d| d.device_id == id)
                    } else if smart_super_screen == Some(true) {
                        displays
                            .iter()
                            .find(|d| d.is_virtual)
                            .or_else(|| displays.iter().find(|d| d.is_primary))
                    } else {
                        displays.iter().find(|d| d.is_primary)
                    }
                    .or_else(|| displays.first())
                    .cloned();
                    match target {
                        Some(disp) if validate_selection(&disp, &sel).is_ok() => {
                            let req_request_id = raw_json.as_ref().and_then(|v| {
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
                                let resp = serde_json::json!({
                                    "error": "stream_active",
                                    "retrySamePermit": true,
                                    "detail": "display lease is held by another session",
                                });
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
                                if let Some(smart) = smart_super_screen {
                                    resp["smartSuperScreen"] = serde_json::Value::Bool(smart);
                                    resp["selectedIsVirtual"] =
                                        serde_json::Value::Bool(disp.is_virtual);
                                    if smart {
                                        let fallback =
                                            explicit_device_id.is_none() && !disp.is_virtual;
                                        resp["virtualDisplayFallback"] =
                                            serde_json::Value::Bool(fallback);
                                        resp["displaySelectionMode"] = serde_json::Value::String(
                                            if explicit_device_id.is_some() {
                                                "explicit"
                                            } else if disp.is_virtual {
                                                "virtual"
                                            } else {
                                                "primary_fallback"
                                            }
                                            .to_string(),
                                        );
                                    }
                                }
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
                            let did_release = release_display_lease(
                                leases,
                                caller,
                                req_lease_id,
                                req_generation,
                                req_request_id,
                                now,
                            );
                            if did_release || leases.lock().map(|g| g.is_none()).unwrap_or(false) {
                                if let Ok(guard) = state.read() {
                                    if let Some(ref journal_path) = guard.display_journal_path {
                                        let journal =
                                            DisplayRestoreJournal::new(journal_path.clone());
                                        let _ = journal.repair_desktop();
                                    }
                                }
                            }
                            released = Some(did_release);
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
        ("POST", "/v1/diagnostics/upload") => {
            let parsed = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default();
            let correlation_id = parsed
                .get("correlationId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if !is_valid_correlation_id(&correlation_id) {
                let resp = serde_json::json!({ "error": "invalid_correlation_id" });
                write_http_json(
                    stream,
                    400,
                    "Bad Request",
                    &serde_json::to_vec(&resp).unwrap(),
                )?;
            } else if DIAG_UPLOAD_INFLIGHT
                .try_update(Ordering::AcqRel, Ordering::Acquire, |cur| {
                    (cur < DIAG_UPLOAD_MAX_INFLIGHT).then_some(cur + 1)
                })
                .is_err()
            {
                let resp = serde_json::json!({ "error": "too_many_requests" });
                write_http_json(
                    stream,
                    429,
                    "Too Many Requests",
                    &serde_json::to_vec(&resp).unwrap(),
                )?;
            } else {
                let inflight_guard = DiagUploadInflightGuard;
                let now = Instant::now();
                let last_lock = DIAG_UPLOAD_LAST_AT.get_or_init(|| Mutex::new(None));
                let rate_limited = {
                    let mut guard = last_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.is_some_and(|prev| now.duration_since(prev) < DIAG_UPLOAD_COOLDOWN) {
                        true
                    } else {
                        *guard = Some(now);
                        false
                    }
                };
                if rate_limited {
                    drop(inflight_guard);
                    let resp = serde_json::json!({ "error": "rate_limited" });
                    write_http_json(
                        stream,
                        429,
                        "Too Many Requests",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                } else {
                    let client_platform: String = parsed
                        .get("clientPlatform")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown")
                        .trim()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(64)
                        .collect();
                    let client_report_id: String = parsed
                        .get("clientReportId")
                        .and_then(|v| v.as_str())
                        .unwrap_or(&correlation_id)
                        .trim()
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(128)
                        .collect();
                    let corr_bg = correlation_id.clone();
                    let spawn_res = std::thread::Builder::new()
                        .name("piulink-host-joint-diag".into())
                        .spawn(move || {
                            let _guard = inflight_guard;
                            let now_sec = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0);
                            let mut events = vec![serde_json::json!({
                                "time": now_sec,
                                "code": "diag.snapshot",
                                "level": "info",
                                "detail": format!("joint_upload correlation={} client={} client_report={}", corr_bg, client_platform, client_report_id),
                            })];
                            let mut log_candidates: Vec<PathBuf> = Vec::new();
                            if let Some(state_home) = std::env::var_os("XDG_STATE_HOME") {
                                log_candidates.push(PathBuf::from(state_home).join("piulink").join("host.log"));
                            } else if let Some(home) = std::env::var_os("HOME") {
                                log_candidates.push(
                                    PathBuf::from(home)
                                        .join(".local")
                                        .join("state")
                                        .join("piulink")
                                        .join("host.log"),
                                );
                            }
                            log_candidates.push(PathBuf::from("/var/log/piulink-host.log"));
                            for path in log_candidates {
                                use std::io::{Read, Seek, SeekFrom};
                                let Ok(mut file) = std::fs::File::open(&path) else {
                                    continue;
                                };
                                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                                let start = len.saturating_sub(32 * 1024);
                                if start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
                                    continue;
                                }
                                let mut buf = Vec::new();
                                if file.read_to_end(&mut buf).is_err() {
                                    continue;
                                }
                                let text = String::from_utf8_lossy(&buf);
                                let mut lines: Vec<&str> = text.lines().collect();
                                if start > 0 && !lines.is_empty() {
                                    lines.remove(0);
                                }
                                let skip = lines.len().saturating_sub(64);
                                for line in lines.into_iter().skip(skip) {
                                    let trimmed = line.trim();
                                    if trimmed.is_empty() {
                                        continue;
                                    }
                                    let cleaned = redact_diagnostic_line(trimmed);
                                    let cleaned: String = cleaned.chars().take(320).collect();
                                    let lower = cleaned.to_ascii_lowercase();
                                    let level = if lower.contains("error") || lower.contains("panic") {
                                        "error"
                                    } else if lower.contains("warn") || lower.contains("fail") {
                                        "warn"
                                    } else {
                                        "info"
                                    };
                                    events.push(serde_json::json!({
                                        "time": now_sec,
                                        "code": "host.log",
                                        "level": level,
                                        "detail": cleaned,
                                    }));
                                }
                                break;
                            }
                            let payload = serde_json::json!({
                                "schema": 1,
                                "platform": "linux-host",
                                "version": env!("CARGO_PKG_VERSION"),
                                "description": format!("joint-upload correlation={} client={} clientReport={}", corr_bg, client_platform, client_report_id),
                                "events": events,
                            })
                            .to_string();
                            let agent = ureq::Agent::config_builder()
                                .timeout_global(Some(std::time::Duration::from_secs(10)))
                                .max_redirects(0)
                                .http_status_as_error(false)
                                .build()
                                .new_agent();
                            let endpoints = [
                                "https://piulink.atipiu.org:8443/piulink/v1/diagnostics",
                                "https://atipiu.org:8443/piulink/v1/diagnostics",
                            ];
                            let mut last_failure: Option<String> = None;
                            for endpoint in endpoints {
                                match agent
                                    .post(endpoint)
                                    .header("Content-Type", "application/json")
                                    .send(payload.as_bytes())
                                {
                                    Ok(resp) if (200..300).contains(&resp.status().as_u16()) => {
                                        last_failure = None;
                                        break;
                                    }
                                    Ok(resp) => {
                                        last_failure = Some(format!(
                                            "HTTP {} from {endpoint}",
                                            resp.status().as_u16()
                                        ));
                                    }
                                    Err(err) => {
                                        last_failure = Some(format!("{err} ({endpoint})"));
                                    }
                                }
                            }
                            if let Some(detail) = last_failure {
                                eprintln!(
                                    "[piulink-linux-host] joint diagnostics upload failed for correlation={corr_bg}: {detail}"
                                );
                            }
                        });
                    if spawn_res.is_err() {
                        let resp = serde_json::json!({ "error": "diag_upload_unavailable" });
                        write_http_json(
                            stream,
                            503,
                            "Service Unavailable",
                            &serde_json::to_vec(&resp).unwrap(),
                        )?;
                    } else {
                        let resp = serde_json::json!({
                            "ok": true,
                            "accepted": true,
                            "correlationId": correlation_id,
                            "hostPlatform": "linux-host",
                        });
                        write_http_json(stream, 200, "OK", &serde_json::to_vec(&resp).unwrap())?;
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
                                "transport": "tls-v2",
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
        ("GET", "/v1/transfer/roots") => {
            super::files::handle_roots(stream)?;
        }
        ("POST", "/v1/transfer/list") => {
            super::files::handle_list(stream, &body)?;
        }
        ("POST", "/v1/transfer/download") => {
            super::files::handle_download(stream, &headers, &body, owner)?;
        }
        ("POST", "/v1/displays/drag-out") => {
            super::clipboard::trigger_drag_out_copy();
            let mut files = Vec::new();
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(30));
                let raw = super::clipboard::read_files();
                if !raw.is_empty() {
                    files = super::files::authorize_clipboard_files(&raw);
                    if !files.is_empty() {
                        break;
                    }
                }
            }
            let resp = serde_json::json!({ "files": files });
            write_http_json(
                stream,
                200,
                "OK",
                &serde_json::to_vec(&resp).unwrap(),
            )?;
        }
        ("GET", "/v1/displays/clipboard") => {
            let raw_files = super::clipboard::read_files();
            let files = super::files::authorize_clipboard_files(&raw_files);
            let file_paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
            let file_seq = super::clipboard::bump_sequence_if_files_changed(&file_paths);
            match super::clipboard::read_text() {
                Ok((text, sequence)) => {
                    let resp = serde_json::json!({
                        "status": "accepted",
                        "accepted": true,
                        "available": true,
                        "applied": false,
                        "text": text,
                        "files": files,
                        "sequence": sequence.max(file_seq),
                    });
                    write_http_json(
                        stream,
                        200,
                        "OK",
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
                Err(code) => {
                    if !files.is_empty() {
                        let resp = serde_json::json!({
                            "status": "accepted",
                            "accepted": true,
                            "available": true,
                            "applied": false,
                            "text": serde_json::Value::Null,
                            "files": files,
                            "sequence": file_seq,
                        });
                        write_http_json(
                            stream,
                            200,
                            "OK",
                            &serde_json::to_vec(&resp).unwrap(),
                        )?;
                    } else {
                        let resp = if code == "clipboard_unavailable" {
                            serde_json::json!({
                                "error": code,
                                "hint": clipboard_unavailable_hint(),
                            })
                        } else {
                            serde_json::json!({ "error": code })
                        };
                        write_http_json(
                            stream,
                            503,
                            "Service Unavailable",
                            &serde_json::to_vec(&resp).unwrap(),
                        )?;
                    }
                }
            }
        }
        ("POST", "/v1/displays/clipboard") => {
            let parsed = serde_json::from_slice::<serde_json::Value>(&body);
            let expected_sequence = parsed
                .as_ref()
                .ok()
                .and_then(|v| v.get("sequence"))
                .and_then(|s| s.as_u64());
            match parsed.as_ref().ok().and_then(|v| v.get("text").and_then(|t| t.as_str())) {
                Some(text) => {
                    let raw_files = super::clipboard::read_files();
                    let files = super::files::authorize_clipboard_files(&raw_files);
                    let file_paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
                    let file_seq = super::clipboard::bump_sequence_if_files_changed(&file_paths);
                    let (live_text, live_seq, live_available) = match super::clipboard::read_text() {
                        Ok((t, seq)) => (Some(t), seq.max(file_seq), true),
                        Err(_) => (None, file_seq, !files.is_empty()),
                    };
                    let (status, reason, resp) = handle_clipboard_post_cas(
                        expected_sequence,
                        text,
                        live_seq,
                        live_text,
                        serde_json::json!(files),
                        live_available,
                        super::clipboard::write_text,
                    );
                    write_http_json(
                        stream,
                        status,
                        reason,
                        &serde_json::to_vec(&resp).unwrap(),
                    )?;
                }
                None if parsed.is_ok() => {
                    let raw_files = super::clipboard::read_files();
                    let files = super::files::authorize_clipboard_files(&raw_files);
                    let file_paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
                    let file_seq = super::clipboard::bump_sequence_if_files_changed(&file_paths);
                    match super::clipboard::read_text() {
                        Ok((text, sequence)) => {
                            let resp = serde_json::json!({
                                "status": "accepted",
                                "accepted": true,
                                "available": true,
                                "applied": false,
                                "sequence": sequence.max(file_seq),
                                "text": text,
                                "files": files,
                            });
                            write_http_json(
                                stream,
                                200,
                                "OK",
                                &serde_json::to_vec(&resp).unwrap(),
                            )?;
                        }
                        Err(_) => {
                            let resp = serde_json::json!({
                                "status": "accepted",
                                "accepted": true,
                                "available": !files.is_empty(),
                                "applied": false,
                                "sequence": file_seq,
                                "text": serde_json::Value::Null,
                                "files": files,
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
                None => {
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
        ("GET", "/v1/displays/microphone") | ("POST", "/v1/displays/microphone") => {
            let requested = if method == "POST" {
                serde_json::from_slice::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| v.get("backend").and_then(|b| b.as_str()).map(|s| s.trim().to_ascii_lowercase()))
            } else {
                None
            };
            if let Some(ref b) = requested {
                if !matches!(b.as_str(), "auto" | "pipewire" | "pulse" | "pulseaudio") {
                    let resp = serde_json::json!({
                        "error": "unsupported_microphone_backend",
                        "requested": b,
                    });
                    return write_http_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap(),
                    );
                }
            }
            let active = requested.unwrap_or_else(|| "auto".to_string());
            let resp = serde_json::json!({
                "available": true,
                "backend": active,
                "supportedBackends": ["auto", "pipewire", "pulseaudio"],
            });
            write_http_json(
                stream,
                200,
                "OK",
                &serde_json::to_vec(&resp).unwrap(),
            )?;
        }
        ("POST", "/v1/displays/session") => {
            let parsed = serde_json::from_slice::<serde_json::Value>(&body);
            match parsed {
                Ok(val) => {
                    let action = val.get("action").and_then(|v| v.as_str()).unwrap_or("status");
                    match action {
                        "status" | "inventory" | "list" => {
                            let fresh = refresh_displays_if_configured(state, refresher, &snapshot.displays);
                            let inv = build_companion_inventory(&fresh, snapshot.selected_display_id.as_deref());
                            let resp = serde_json::json!({
                                "status": "ok",
                                "inventory": inv,
                            });
                            write_http_json(
                                stream,
                                200,
                                "OK",
                                &serde_json::to_vec(&resp).unwrap(),
                            )?;
                        }
                        "virtualCreate" => {
                            let width = val.get("width").and_then(|v| v.as_u64()).map(|v| v as u32).unwrap_or(1920);
                            let height = val.get("height").and_then(|v| v.as_u64()).map(|v| v as u32).unwrap_or(1080);
                            let fps = val.get("fps").and_then(|v| v.as_u64()).map(|v| v as u32).unwrap_or(60);
                            match create_virtual_display(width, height, fps) {
                                Ok(status) => {
                                    let _ = refresh_displays_if_configured(state, refresher, &snapshot.displays);
                                    write_http_json(stream, 200, "OK", &serde_json::to_vec(&status).unwrap())?;
                                }
                                Err(err) => {
                                    let resp = serde_json::json!({ "error": err.to_string() });
                                    write_http_json(stream, 500, "Internal Server Error", &serde_json::to_vec(&resp).unwrap())?;
                                }
                            }
                        }
                        "virtualRemove" => match remove_virtual_display() {
                            Ok(status) => {
                                let _ = refresh_displays_if_configured(state, refresher, &snapshot.displays);
                                write_http_json(stream, 200, "OK", &serde_json::to_vec(&status).unwrap())?;
                            }
                            Err(err) => {
                                let resp = serde_json::json!({ "error": err.to_string() });
                                write_http_json(stream, 500, "Internal Server Error", &serde_json::to_vec(&resp).unwrap())?;
                            }
                        },
                        other => {
                            let resp = serde_json::json!({
                                "error": "unsupported_session_action",
                                "action": other,
                            });
                            write_http_json(stream, 400, "Bad Request", &serde_json::to_vec(&resp).unwrap())?;
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::json!({ "error": "invalid_request" });
                    write_http_json(stream, 400, "Bad Request", &serde_json::to_vec(&resp).unwrap())?;
                }
            }
        }
        ("GET", "/v1/displays/input-status") | ("POST", "/v1/displays/input-status") => {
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
                Ok(val)
                    if val.get("action").and_then(|v| v.as_str()) == Some("textFocus") =>
                {
                    // When the Linux screen is locked (GDM/SDDM/LightDM/swaylock/hyprlock),
                    // desktop accessibility probes cannot read the greeter password field;
                    // report textFocus active so mobile/tablet clients open the soft keyboard.
                    let active = probe_lock_state(lock_probe);
                    let resp = serde_json::json!({ "active": active });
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
        ("GET", "/v1/microphone") => {
            if !authenticated_tls && !snapshot.allow_insecure_loopback {
                let resp = serde_json::json!({ "error": "paired_tls_required" });
                return write_http_json(
                    stream,
                    403,
                    "Forbidden",
                    &serde_json::to_vec(&resp).unwrap(),
                );
            }
            let session_valid = headers
                .get("x-piulink-session")
                .and_then(|v| Uuid::parse_str(v).ok())
                .is_some();
            let upgrade_ok = headers
                .get("upgrade")
                .is_some_and(|v| v == "piulink-microphone-v1")
                && headers.get("connection").is_some_and(|v| {
                    v.split(',')
                        .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
                })
                && session_valid;
            if !upgrade_ok {
                let resp = serde_json::json!({ "error": "invalid_microphone_request" });
                return write_http_json(
                    stream,
                    400,
                    "Bad Request",
                    &serde_json::to_vec(&resp).unwrap(),
                );
            }
            if let Some(backend) = headers
                .get("x-piulink-microphone-backend")
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
            {
                let lowered = backend.to_ascii_lowercase();
                if !matches!(lowered.as_str(), "auto" | "pipewire" | "pulse" | "pulseaudio") {
                    let resp = serde_json::json!({
                        "error": "unsupported_microphone_backend",
                        "requested": backend,
                    });
                    return write_http_json(
                        stream,
                        400,
                        "Bad Request",
                        &serde_json::to_vec(&resp).unwrap(),
                    );
                }
            }
            let Some(_slot) = LinuxMicrophoneSlotGuard::try_acquire() else {
                let resp = serde_json::json!({ "error": "microphone_busy" });
                return write_http_json(
                    stream,
                    409,
                    "Conflict",
                    &serde_json::to_vec(&resp).unwrap(),
                );
            };
            let mgr = snapshot
                .microphone_state_path
                .as_ref()
                .and_then(|p| MicrophoneManager::open(p.clone()).ok())
                .or_else(|| MicrophoneManager::open(PathBuf::from("microphone-state.json")).ok());
            let Some(mgr) = mgr else {
                let resp = serde_json::json!({ "error": "virtual_microphone_unavailable" });
                return write_http_json(
                    stream,
                    503,
                    "Service Unavailable",
                    &serde_json::to_vec(&resp).unwrap(),
                );
            };
            let mut output = match LinuxMicrophoneOutput::open(&mgr) {
                Ok(out) => out,
                Err(err) => {
                    eprintln!("[piulink-linux-host] virtual microphone open failed: {err}");
                    let resp = serde_json::json!({
                        "error": "virtual_microphone_unavailable",
                        "detail": err.to_string(),
                    });
                    return write_http_json(
                        stream,
                        503,
                        "Service Unavailable",
                        &serde_json::to_vec(&resp).unwrap(),
                    );
                }
            };
            let encoded_name =
                BASE64_STANDARD.encode(output.recording_device_name().as_bytes());
            let upgrade_resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Connection: Upgrade\r\n\
                 Upgrade: piulink-microphone-v1\r\n\
                 X-PiuLink-Input: {encoded_name}\r\n\r\n"
            );
            if stream.write_all(upgrade_resp.as_bytes()).is_err() || stream.flush().is_err() {
                return Ok(());
            }
            let mic_session = ActiveSessionGuard::register(SessionKind::Microphone, owner);
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(250)));
            let mut frame = [0u8; MIC_PCM_FRAME_BYTES];
            let mut filled = 0usize;
            let mut last_rx = Instant::now();
            let mut frames_until_ack: u8 = 1;
            loop {
                if mic_session.is_cancelled() {
                    break;
                }
                match stream.read(&mut frame[filled..]) {
                    Ok(0) => break,
                    Ok(n) => {
                        filled += n;
                        last_rx = Instant::now();
                        if filled == MIC_PCM_FRAME_BYTES {
                            filled = 0;
                            if let Err(err) = output.write_frame(&frame) {
                                eprintln!(
                                    "[piulink-linux-host] virtual microphone write failed: {err}"
                                );
                                break;
                            }
                            frames_until_ack -= 1;
                            if frames_until_ack == 0 {
                                if stream.write_all(&[1u8]).is_err() || stream.flush().is_err() {
                                    break;
                                }
                                frames_until_ack = 5;
                            }
                        }
                    }
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        if mic_session.is_cancelled()
                            || last_rx.elapsed() >= std::time::Duration::from_secs(5)
                        {
                            break;
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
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
        ("GET", p) | ("POST", p) | ("DELETE", p) if p.starts_with("/v1/terminal") => {
            super::terminal::handle_terminal_http(stream, method, p, &body, owner)?;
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
        if let Err(err) = crate::host_state::write_atomic_private(path, &bytes) {
            eprintln!("[piulink-linux-host] transfer pair state write failed: {err}");
        }
    }
    token
}

fn redact_diagnostic_line(line: &str) -> String {
    let mut cleaned: String = line
        .chars()
        .map(|c| {
            if c.is_control() && c != '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();

    const REDACTED: &str = "<redacted>";
    for key in [
        "bearer ",
        "\"token\":\"",
        "\"token\": \"",
        "\"secret\":\"",
        "\"secret\": \"",
        "\"password\":\"",
        "\"password\": \"",
        "\"invite\":\"",
        "\"invite\": \"",
        "\"accesspermit\":\"",
        "\"accesspermit\": \"",
        "\"launchpermit\":\"",
        "\"launchpermit\": \"",
        "\"private_key\":\"",
        "\"private_key\": \"",
        "\"rikey\":\"",
        "\"rikey\": \"",
        "token=",
        "secret=",
        "password=",
        "invite=",
        "rikey=",
        "accesspermit=",
        "launchpermit=",
        "auth=",
        "-----begin ",
    ] {
        let mut cursor = 0usize;
        while cursor < cleaned.len() {
            let lower = cleaned.to_ascii_lowercase();
            let Some(rel) = lower[cursor..].find(key) else {
                break;
            };
            let pos = cursor + rel;
            let val_start = pos + key.len();
            if val_start >= cleaned.len() {
                break;
            }
            let quoted = key.ends_with('"');
            let rest = &cleaned[val_start..];
            let val_len = if quoted {
                rest.find('"').unwrap_or(rest.len())
            } else if key == "-----begin " {
                rest.len()
            } else {
                rest.find(|c: char| c.is_whitespace() || matches!(c, '&' | ';' | ',' | '"'))
                    .unwrap_or(rest.len())
            };
            cleaned.replace_range(val_start..val_start + val_len, REDACTED);
            cursor = val_start + REDACTED.len();
        }
    }
    cleaned
}

fn handle_clipboard_post_cas<W>(
    expected_sequence: Option<u64>,
    incoming_text: &str,
    live_seq: u64,
    live_text: Option<String>,
    live_files: serde_json::Value,
    live_available: bool,
    write_fn: W,
) -> (u16, &'static str, serde_json::Value)
where
    W: FnOnce(&str) -> Result<u64, &'static str>,
{
    let sequence_matches = expected_sequence.is_none_or(|expected| expected == live_seq);
    if !sequence_matches {
        return (
            200,
            "OK",
            serde_json::json!({
                "status": "accepted",
                "accepted": true,
                "available": live_available,
                "applied": false,
                "sequence": live_seq,
                "text": live_text,
                "files": live_files,
            }),
        );
    }

    match write_fn(incoming_text) {
        Ok(sequence) => (
            200,
            "OK",
            serde_json::json!({
                "status": "accepted",
                "accepted": true,
                "available": true,
                "applied": true,
                "sequence": sequence,
                "text": serde_json::Value::Null,
            }),
        ),
        Err(code) => {
            let status = if code == "clipboard_too_large" { 413 } else { 503 };
            let reason = if code == "clipboard_too_large" {
                "Payload Too Large"
            } else {
                "Service Unavailable"
            };
            let resp = if code == "clipboard_unavailable" {
                serde_json::json!({
                    "error": code,
                    "hint": clipboard_unavailable_hint(),
                })
            } else {
                serde_json::json!({ "error": code })
            };
            (status, reason, resp)
        }
    }
}

fn clipboard_unavailable_hint_for_env(is_wayland: bool) -> &'static str {
    if is_wayland {
        "Install wl-clipboard on the Linux host (sudo apt install wl-clipboard)."
    } else {
        "Install xclip on the Linux host (sudo apt install xclip)."
    }
}

fn clipboard_unavailable_hint() -> &'static str {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    clipboard_unavailable_hint_for_env(is_wayland)
}

#[cfg(test)]
mod tests {
    use super::{
        clipboard_unavailable_hint_for_env, handle_clipboard_post_cas, redact_diagnostic_line,
    };

    #[test]
    fn clipboard_post_cas_skips_overwrite_on_stale_sequence_and_applies_on_match() {
        // Stale sequence must not invoke write_fn and must return applied=false + current live snapshot.
        let mut called = false;
        let (st, _, resp) = handle_clipboard_post_cas(
            Some(3),
            "stale-client-text",
            5,
            Some("newer-host-text".to_string()),
            serde_json::json!([]),
            true,
            |_| {
                called = true;
                Ok(6)
            },
        );
        assert_eq!(st, 200);
        assert!(!called, "stale CAS must not touch OS clipboard");
        assert_eq!(resp["applied"], false);
        assert_eq!(resp["sequence"], 5);
        assert_eq!(resp["text"], "newer-host-text");

        // Matching sequence invokes write_fn and returns applied=true + bumped sequence.
        let mut written = None;
        let (st2, _, resp2) = handle_clipboard_post_cas(
            Some(5),
            "fresh-client-text",
            5,
            Some("newer-host-text".to_string()),
            serde_json::json!([]),
            true,
            |text| {
                written = Some(text.to_string());
                Ok(6)
            },
        );
        assert_eq!(st2, 200);
        assert_eq!(written.as_deref(), Some("fresh-client-text"));
        assert_eq!(resp2["applied"], true);
        assert_eq!(resp2["sequence"], 6);
        assert!(resp2["text"].is_null());

        // Missing sequence (None) applies unconditionally.
        let (st3, _, resp3) = handle_clipboard_post_cas(
            None,
            "unconditional",
            6,
            None,
            serde_json::json!([]),
            true,
            |_| Ok(7),
        );
        assert_eq!(st3, 200);
        assert_eq!(resp3["applied"], true);
        assert_eq!(resp3["sequence"], 7);
    }

    #[test]
    fn clipboard_unavailable_hint_matches_session_type() {
        assert!(clipboard_unavailable_hint_for_env(true).contains("sudo apt install wl-clipboard"));
        assert!(clipboard_unavailable_hint_for_env(false).contains("sudo apt install xclip"));
    }

    #[test]
    fn redacts_multiple_occurrences_and_spaced_json_secrets() {
        let line = "Bearer abc123 token=xyz&rikey=deadbeef \"secret\": \"s1\" \"token\":\"s2\" accessPermit=p1 -----BEGIN PRIVATE KEY----- MIIEv";
        let out = redact_diagnostic_line(line);
        assert!(!out.contains("abc123"));
        assert!(!out.contains("xyz"));
        assert!(!out.contains("deadbeef"));
        assert!(!out.contains("s1"));
        assert!(!out.contains("s2"));
        assert!(!out.contains("p1"));
        assert!(!out.contains("MIIEv"));
        assert!(out.contains("<redacted>"));
    }

    #[test]
    fn redact_diagnostic_line_handles_multibyte_utf8_whitespace() {
        let line = "token=\u{3000}abc bearer \u{3000}xyz 中文secret=我的密码";
        let out = redact_diagnostic_line(line);
        assert!(!out.contains("我的密码"));
        assert!(out.contains("<redacted>"));
    }
}
