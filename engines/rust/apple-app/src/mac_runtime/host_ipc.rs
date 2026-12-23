use super::awdl::{spawn_awdl_toggle, start_awdl_keep_down};
use super::paths::home_dir;
use super::MacRuntime;
use crate::state::PendingApproval;
use serde::Deserialize;
use std::fs;
use std::io::Write;
use std::process::{Child, ChildStdin};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

// --- PiuLinkHost IPC Types ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostTrustedDeviceJson {
    pub(super) fingerprint: String,
    #[serde(default)]
    pub(super) cert_fingerprint: String,
    pub(super) name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostAccessSettingsJson {
    pub(super) enabled: bool,
    pub(super) has_password: bool,
    pub(super) host_fingerprint: String,
    #[serde(default)]
    pub(super) trusted_devices: Vec<HostTrustedDeviceJson>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccessReplyJson {
    pub(super) ok: bool,
    pub(super) settings: Option<HostAccessSettingsJson>,
    pub(super) error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PasswordVerifyReplyJson {
    pub(super) ok: bool,
    pub(super) error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostInvitationJson {
    pub(super) id: String,
    pub(super) host_id: String,
    pub(super) host_fingerprint: String,
    #[serde(default)]
    pub(super) addresses: Vec<String>,
    #[serde(default)]
    pub(super) secret: Option<String>,
    #[serde(default)]
    pub(super) mode: Option<String>,
    #[serde(default)]
    pub(super) http_port: Option<u16>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InviteReplyJson {
    pub(super) ok: bool,
    #[serde(default)]
    pub(super) addresses: Vec<String>,
    pub(super) invitation: Option<HostInvitationJson>,
    pub(super) error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccessApprovalEventJson {
    pub(super) id: String,
    pub(super) name: String,
    #[serde(default)]
    pub(super) can_trust: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HostDeviceJson {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) enabled: bool,
    #[serde(default)]
    pub(super) fingerprint: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeviceReplyJson {
    pub(super) ok: bool,
    #[serde(default)]
    pub(super) devices: Vec<HostDeviceJson>,
    pub(super) error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CaptureDisplayJson {
    pub(super) id: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    #[serde(default)]
    pub(super) main: bool,
}

pub(super) struct PendingIpcRequest {
    pub(super) req_id: String,
    pub(super) prefix: String,
    pub(super) tx: mpsc::Sender<String>,
}

pub(super) struct HostShared {
    pub(super) child: Option<Child>,
    pub(super) stdin: Option<ChildStdin>,
    pub(super) ready: bool,
    pub(super) host_identity: Option<String>,
    pub(super) pending_reqs: Vec<PendingIpcRequest>,
    pub(super) pending_approval: Option<PendingApproval>,
    pub(super) pending_approval_can_trust: bool,
    pub(super) active_session_peer: Option<String>,
    pub(super) last_error: Option<String>,
    pub(super) logs: Vec<String>,
    pub(super) dirty: bool,
    pub(super) needs_device_refresh: bool,
    pub(super) awdl_suppress_enabled: bool,
    pub(super) awdl_paused: bool,
    pub(super) awdl_keep_down: Arc<AtomicBool>,
    pub(super) last_invite_renew: Instant,
    pub(super) approval_auth_result: Option<Result<super::stream::AccessAuthOutcome, String>>,
    pub(super) stream_last_error: Option<String>,
    pub(super) live_session_id: Option<String>,
    pub(super) live_telemetry: Option<crate::state::LiveTelemetry>,
    pub(super) active_stream_host: Option<String>,
    pub(super) active_stream_app: Option<String>,
    pub(super) super_screen_isolate: Option<bool>,
}

impl Default for HostShared {
    fn default() -> Self {
        Self {
            child: None,
            stdin: None,
            ready: false,
            host_identity: None,
            pending_reqs: Vec::new(),
            pending_approval: None,
            pending_approval_can_trust: false,
            active_session_peer: None,
            last_error: None,
            logs: Vec::new(),
            dirty: false,
            needs_device_refresh: false,
            awdl_suppress_enabled: false,
            awdl_paused: false,
            awdl_keep_down: Arc::new(AtomicBool::new(false)),
            last_invite_renew: Instant::now(),
            approval_auth_result: None,
            stream_last_error: None,
            live_session_id: None,
            live_telemetry: None,
            active_stream_host: None,
            active_stream_app: None,
            super_screen_isolate: None,
        }
    }
}

impl MacRuntime {
    pub(super) fn send_ipc(
        &self,
        reply_prefix: &str,
        cmd_builder: impl FnOnce(&str) -> String,
    ) -> Result<String, String> {
        let req_id = Uuid::new_v4().to_string();
        let line = cmd_builder(&req_id);
        let (tx, rx) = mpsc::channel();
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if g.stdin.is_none() {
                return Err("PiuLinkHost 未运行。".into());
            }
            g.pending_reqs.push(PendingIpcRequest {
                req_id: req_id.clone(),
                prefix: reply_prefix.to_owned(),
                tx,
            });
            let write_res = {
                let stdin = g.stdin.as_mut().expect("checked above");
                writeln!(stdin, "{line}").and_then(|_| stdin.flush())
            };
            if let Err(e) = write_res {
                g.pending_reqs.retain(|p| p.req_id != req_id);
                return Err(format!("发送指令到 PiuLinkHost 失败：{e}"));
            }
        }
        let res = rx
            .recv_timeout(Duration::from_secs(6))
            .map_err(|_| "PiuLinkHost 响应超时。".to_owned());
        if res.is_err() {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.pending_reqs.retain(|p| p.req_id != req_id);
        }
        res
    }
}

const MAX_DISK_LOG_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_DISK_LOG_BYTES: u64 = MAX_DISK_LOG_BYTES / 2;
static DISK_LOG_LOCK: Mutex<()> = Mutex::new(());

fn truncate_disk_log_keep_tail(path: &std::path::Path) {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = fs::File::open(path) else {
        return;
    };
    let Ok(len) = f.metadata().map(|m| m.len()) else {
        return;
    };
    if len <= MAX_DISK_LOG_BYTES {
        return;
    }
    let start = len.saturating_sub(KEEP_DISK_LOG_BYTES);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return;
    }
    let mut tail = Vec::with_capacity((len - start) as usize);
    if f.read_to_end(&mut tail).is_err() {
        return;
    }
    // Start at the next newline boundary; if none exists, skip any leading UTF-8 continuation bytes.
    let mut offset = match tail.iter().position(|&b| b == b'\n') {
        Some(pos) if pos + 1 < tail.len() => pos + 1,
        _ => 0,
    };
    while offset < tail.len() && (tail[offset] & 0xC0) == 0x80 {
        offset += 1;
    }
    let slice = &tail[offset..];
    let tmp = path.with_extension("log.tmp");
    if fs::write(&tmp, slice).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

pub(super) fn append_disk_log(file_name: &str, line: &str) {
    let _guard = DISK_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = home_dir().join("Library/Logs/PiuLink");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(file_name);
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > MAX_DISK_LOG_BYTES {
            truncate_disk_log_keep_tail(&path);
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

pub(super) fn handle_host_stdout_line(shared: &Arc<Mutex<HostShared>>, line: &str) {
    let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(id) = line.strip_prefix("Host identity ") {
        g.host_identity = Some(id.trim().to_owned());
        return;
    }
    if line.starts_with("Host ready:") {
        g.ready = true;
        g.dirty = true;
        return;
    }
    if let Some(flag) = line.strip_prefix("Super screen isolate: ") {
        if let Ok(enabled) = flag.trim().parse::<bool>() {
            g.super_screen_isolate = Some(enabled);
            g.dirty = true;
        }
        return;
    }
    if line.starts_with("Client paired: ") {
        g.needs_device_refresh = true;
        g.dirty = true;
        return;
    }
    if let Some(peer) = line.strip_prefix("Client session active: ") {
        g.active_session_peer = Some(peer.trim().to_owned());
        g.needs_device_refresh = true;
        if g.awdl_suppress_enabled && !g.awdl_paused {
            g.awdl_paused = true;
            start_awdl_keep_down(&g.awdl_keep_down);
        }
        g.dirty = true;
        return;
    }
    if line.starts_with("Streaming to ") {
        if g.awdl_suppress_enabled && !g.awdl_paused {
            g.awdl_paused = true;
            start_awdl_keep_down(&g.awdl_keep_down);
        }
        return;
    }
    if line.starts_with("Client pairing verified:") {
        g.needs_device_refresh = true;
        g.dirty = true;
        return;
    }
    if line.starts_with("Client session ended") || line.starts_with("Session guardian released ") {
        g.active_session_peer = None;
        if g.awdl_paused {
            g.awdl_paused = false;
            g.awdl_keep_down.store(false, Ordering::Release);
            spawn_awdl_toggle(true);
        }
        g.dirty = true;
        return;
    }
    if let Some(ended_id) = line.strip_prefix("Device access approval ended ") {
        if g.pending_approval
            .as_ref()
            .is_some_and(|p| p.id.eq_ignore_ascii_case(ended_id.trim()))
        {
            g.pending_approval = None;
        }
        g.needs_device_refresh = true;
        g.dirty = true;
        return;
    }
    if let Some(json_part) = line.strip_prefix("Device access approval ") {
        if let Ok(ev) = serde_json::from_str::<AccessApprovalEventJson>(json_part) {
            g.pending_approval = Some(PendingApproval {
                id: ev.id,
                device_name: ev.name,
            });
            g.pending_approval_can_trust = ev.can_trust;
            g.dirty = true;
        }
        return;
    }

    if let Some(idx) = g.pending_reqs.iter().position(|pending| {
        line.strip_prefix(&pending.prefix)
            .and_then(|rest| rest.split_once(' '))
            .is_some_and(|(req_id, _)| req_id.eq_ignore_ascii_case(&pending.req_id))
    }) {
        let pending = g.pending_reqs.swap_remove(idx);
        if let Some((_, json_payload)) = line
            .strip_prefix(&pending.prefix)
            .and_then(|rest| rest.split_once(' '))
        {
            let _ = pending.tx.send(json_payload.to_owned());
        }
        return;
    }

    if g.logs.len() >= 400 {
        g.logs.remove(0);
    }
    g.logs.push(line.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_ended_clears_pending_and_flags_device_refresh() {
        let shared = Arc::new(Mutex::new(HostShared::default()));
        {
            let mut g = shared.lock().unwrap();
            g.pending_approval = Some(PendingApproval {
                id: "req-123".into(),
                device_name: "Test Mac".into(),
            });
            g.needs_device_refresh = false;
        }
        handle_host_stdout_line(&shared, "Device access approval ended req-123");
        let g = shared.lock().unwrap();
        assert!(g.pending_approval.is_none());
        assert!(g.needs_device_refresh);
        assert!(g.dirty);
    }

    #[test]
    fn super_screen_isolate_stdout_event_updates_shared_state() {
        let shared = Arc::new(Mutex::new(HostShared::default()));
        handle_host_stdout_line(&shared, "Super screen isolate: false");
        {
            let g = shared.lock().unwrap();
            assert_eq!(g.super_screen_isolate, Some(false));
            assert!(g.dirty);
        }
        handle_host_stdout_line(&shared, "Super screen isolate: true");
        let g = shared.lock().unwrap();
        assert_eq!(g.super_screen_isolate, Some(true));
    }
}
