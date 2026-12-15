#![cfg(target_os = "macos")]

use crate::client_companion::{
    self, fetch_applist_via_stream, request_companion_lease, resolve_p2p_invite_client,
    LiveStreamIpc,
};
use crate::p2p_rendezvous::P2pRendezvousRunner;
use crate::qr::encode_qr_svg_path;
use crate::state::{
    AppleAppState, AuthorizedDevice, DeviceEntry, DiscoveredHost, PendingApproval, RouteEntry,
    StreamSettingsState,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;

pub fn is_enabled() -> bool {
    std::env::var("PIULINK_MAC_REAL_HOST").as_deref() == Ok("1")
}

#[derive(Clone, Debug)]
pub struct HelperPaths {
    pub host_dir: PathBuf,
    pub host_bin: PathBuf,
    pub capture_bin: PathBuf,
    pub virtual_display_bin: PathBuf,
    pub microphone_bin: PathBuf,
    pub stream_bin: PathBuf,
    pub directory_transfer_bin: PathBuf,
    pub signer_bin: PathBuf,
    pub direct_bin: Option<PathBuf>,
}

impl HelperPaths {
    pub fn locate() -> Self {
        let exe_helpers = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .and_then(|d| {
                let up = d.join("../Helpers");
                if up.join("PiuLinkHost.app/Contents/MacOS/PiuLinkHost").exists() {
                    Some(up)
                } else {
                    let sub = d.join("Helpers");
                    if sub.join("PiuLinkHost.app/Contents/MacOS/PiuLinkHost").exists() {
                        Some(sub)
                    } else {
                        None
                    }
                }
            });

        let fallback_helpers = PathBuf::from("/Applications/PiuLink.app/Contents/Helpers");
        let helpers_root = exe_helpers.unwrap_or(fallback_helpers);

        let host_dir = {
            let local = helpers_root.join("PiuLinkHost.app/Contents/MacOS");
            if local.join("PiuLinkHost").exists() {
                local
            } else {
                PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkHost.app/Contents/MacOS")
            }
        };

        let stream_bin = {
            let local = helpers_root.join("PiuLinkStream.app/Contents/MacOS/PiuLinkStream");
            if local.exists() {
                local
            } else {
                PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkStream.app/Contents/MacOS/PiuLinkStream")
            }
        };

        let direct_bin = [
            helpers_root.join("../MacOS/piulink-direct"),
            helpers_root.join("piulink-direct"),
            helpers_root.join("../Resources/managed/piulink-direct"),
            PathBuf::from("/Applications/PiuLink.app/Contents/Resources/managed/piulink-direct"),
        ]
        .into_iter()
        .find(|p| p.exists());

        let signer_bin = {
            let local = helpers_root.join("PiuLinkDeviceSigner");
            if local.exists() {
                local
            } else {
                PathBuf::from("/Applications/PiuLink.app/Contents/Helpers/PiuLinkDeviceSigner")
            }
        };

        Self {
            host_bin: host_dir.join("PiuLinkHost"),
            capture_bin: host_dir.join("PiuLinkCapture"),
            virtual_display_bin: host_dir.join("PiuLinkVirtualDisplay"),
            microphone_bin: host_dir.join("PiuLinkMicrophone"),
            directory_transfer_bin: host_dir.join("PiuLinkDirectoryTransfer"),
            signer_bin,
            direct_bin,
            host_dir,
            stream_bin,
        }
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

pub fn app_support_dir() -> PathBuf {
    home_dir().join("Library/Application Support/PiuLink")
}

pub fn host_profile_dir() -> PathBuf {
    app_support_dir().join("Host")
}

pub fn file_inbox_dir() -> PathBuf {
    home_dir().join("Downloads/PiuLink")
}

pub fn hosts_json_path() -> PathBuf {
    app_support_dir().join("hosts.json")
}

pub fn rendezvous_servers_json_path() -> PathBuf {
    host_profile_dir().join("rendezvous_servers.json")
}

pub fn load_rendezvous_servers() -> Vec<String> {
    let path = rendezvous_servers_json_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return crate::state::default_rendezvous_servers();
    };
    if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) {
        return crate::state::normalize_rendezvous_server_list(&list);
    }
    if let Ok(val) = serde_json::from_str::<Value>(&raw) {
        if let Some(arr) = val.get("servers").and_then(Value::as_array) {
            let list: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect();
            return crate::state::normalize_rendezvous_server_list(&list);
        }
    }
    crate::state::default_rendezvous_servers()
}

pub fn save_rendezvous_servers(servers: &[String]) -> Result<(), String> {
    let normalized = crate::state::normalize_rendezvous_server_list(servers);
    let path = rendezvous_servers_json_path();
    let Some(parent) = path.parent() else {
        return Err("无效的打洞服务器配置路径。".into());
    };
    fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
    let serialized = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("序列化打洞服务器列表失败：{e}"))?;
    let tmp = parent.join(format!(".rendezvous_servers.{}.tmp", Uuid::new_v4().simple()));
    fs::write(&tmp, serialized + "\n").map_err(|e| format!("写入打洞服务器配置失败：{e}"))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("保存打洞服务器配置失败：{e}")
    })
}

fn run_bounded_cmd(bin: &Path, args: &[&str], timeout: Duration) -> Result<String, String> {
    if !bin.exists() {
        return Err(format!("missing helper: {}", bin.display()));
    }
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", bin.display()))?;

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut out = String::new();
                let mut err = String::new();
                if let Some(mut s) = child.stdout.take() {
                    let _ = s.read_to_string(&mut out);
                }
                if let Some(mut s) = child.stderr.take() {
                    let _ = s.read_to_string(&mut err);
                }
                if status.success() {
                    return Ok(out);
                }
                return Err(format!(
                    "{} exited with {}: {}",
                    bin.display(),
                    status,
                    err.trim()
                ));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("{} timed out", bin.display()));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return Err(format!("wait failed: {e}")),
        }
    }
}

pub fn read_host_port(profile: &Path) -> u16 {
    let path = profile.join("sunshine.conf");
    let Ok(contents) = fs::read_to_string(path) else {
        return 48989;
    };
    for line in contents.lines() {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case("port") {
                if let Ok(port) = v.trim().parse::<u16>() {
                    if crate::actions::AppleAppController::host_port_valid(port) {
                        return port;
                    }
                }
            }
        }
    }
    48989
}

pub fn write_host_port(profile: &Path, port: Option<u16>) -> Result<(), String> {
    let path = profile.join("sunshine.conf");
    let mut lines: Vec<String> = if path.exists() {
        fs::read_to_string(&path)
            .map_err(|e| format!("read sunshine.conf failed: {e}"))?
            .lines()
            .filter(|line| {
                let t = line.trim_start_matches('\u{feff}').trim();
                !t.split_once('=')
                    .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("port"))
            })
            .map(str::to_owned)
            .collect()
    } else {
        if port.is_none() {
            return Ok(());
        }
        Vec::new()
    };
    if let Some(p) = port {
        lines.push(format!("port = {p}"));
    }
    fs::create_dir_all(profile).map_err(|e| format!("create profile dir failed: {e}"))?;
    let tmp = profile.join(format!(".sunshine.{}.tmp", Uuid::new_v4().simple()));
    fs::write(&tmp, lines.join("\n") + "\n").map_err(|e| format!("write temp conf failed: {e}"))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename conf failed: {e}")
    })
}

pub fn local_machine_name() -> String {
    if let Ok(out) = Command::new("scutil").args(["--get", "ComputerName"]).output() {
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !name.is_empty() {
                return name;
            }
        }
    }
    if let Ok(out) = Command::new("hostname").arg("-s").output() {
        if out.status.success() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
            if !name.is_empty() {
                return name;
            }
        }
    }
    "PiuLink Mac".into()
}

pub fn local_rfc1918_ipv4s() -> Vec<Ipv4Addr> {
    let mut addrs = Vec::new();
    let Ok(out) = Command::new("ifconfig").output() else {
        return addrs;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            if let Some(ip_str) = rest.split_whitespace().next() {
                if let Ok(ip) = ip_str.parse::<Ipv4Addr>() {
                    if !ip.is_loopback() && is_local_hint_ipv4(ip) && !addrs.contains(&ip) {
                        addrs.push(ip);
                    }
                }
            }
        }
    }
    addrs
}

fn is_local_hint_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 10 || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) || (a == 100 && (64..=127).contains(&b))
}

fn random_hex_32() -> String {
    let mut buf = [0u8; 32];
    if let Ok(mut f) = fs::File::open("/dev/urandom") {
        if f.read_exact(&mut buf).is_ok() {
            let mut s = String::with_capacity(64);
            for b in buf {
                use std::fmt::Write;
                let _ = write!(s, "{b:02x}");
            }
            return s;
        }
    }
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

fn sha256_hex(input: &[u8]) -> Option<String> {
    let mut child = Command::new("/usr/bin/openssl")
        .args(["dgst", "-sha256", "-hex"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input);
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let hex = text.rsplit('=').next()?.trim().to_ascii_lowercase();
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex)
    } else {
        None
    }
}

// --- PiuLinkHost IPC Types ---

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostTrustedDeviceJson {
    fingerprint: String,
    #[serde(default)]
    cert_fingerprint: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostAccessSettingsJson {
    enabled: bool,
    has_password: bool,
    host_fingerprint: String,
    #[serde(default)]
    trusted_devices: Vec<HostTrustedDeviceJson>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessReplyJson {
    ok: bool,
    settings: Option<HostAccessSettingsJson>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PasswordVerifyReplyJson {
    ok: bool,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostInvitationJson {
    id: String,
    host_id: String,
    host_fingerprint: String,
    #[serde(default)]
    addresses: Vec<String>,
    #[serde(default)]
    secret: Option<String>,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    http_port: Option<u16>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InviteReplyJson {
    ok: bool,
    #[serde(default)]
    addresses: Vec<String>,
    invitation: Option<HostInvitationJson>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccessApprovalEventJson {
    id: String,
    name: String,
    #[serde(default)]
    can_trust: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostDeviceJson {
    id: String,
    name: String,
    enabled: bool,
    #[serde(default)]
    fingerprint: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeviceReplyJson {
    ok: bool,
    #[serde(default)]
    devices: Vec<HostDeviceJson>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CaptureDisplayJson {
    id: u32,
    width: u32,
    height: u32,
    #[serde(default)]
    main: bool,
}

struct PendingIpcRequest {
    req_id: String,
    prefix: String,
    tx: mpsc::Sender<String>,
}

struct HostShared {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    ready: bool,
    host_identity: Option<String>,
    pending_req: Option<PendingIpcRequest>,
    pending_approval: Option<PendingApproval>,
    pending_approval_can_trust: bool,
    active_session_peer: Option<String>,
    last_error: Option<String>,
    logs: Vec<String>,
    dirty: bool,
    needs_device_refresh: bool,
    awdl_suppress_enabled: bool,
    awdl_paused: bool,
    awdl_keep_down: Arc<AtomicBool>,
    last_invite_renew: Instant,
    approval_auth_result: Option<Result<AccessAuthOutcome, String>>,
    stream_last_error: Option<String>,
}

impl Default for HostShared {
    fn default() -> Self {
        Self {
            child: None,
            stdin: None,
            ready: false,
            host_identity: None,
            pending_req: None,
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
        }
    }
}

pub struct MacRuntime {
    pub paths: HelperPaths,
    shared: Arc<Mutex<HostShared>>,
    active_invitation_id: Option<String>,
    active_invite_secret: Option<String>,
    active_p2p_owner: Option<String>,
    active_p2p_servers: Vec<String>,
    p2p_runner: Option<P2pRendezvousRunner>,
    live_ipc: Option<LiveStreamIpc>,
    p2p_client_child: Option<Child>,
    approval_child: Option<Child>,
    approval_cancel: Arc<AtomicBool>,
    pub stream_child: Option<Child>,
}

impl MacRuntime {
    pub fn new() -> Self {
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

    pub fn init_state(&mut self, state: &mut AppleAppState) {
        let name = local_machine_name();
        state.machine_name = name.clone();
        state.host_summary.machine_name = name;
        state.host_settings.installed = self.paths.host_bin.exists();
        state.host_summary.available = self.paths.host_bin.exists();
        state.host_summary.can_start = self.paths.host_bin.exists() && self.paths.capture_bin.exists();
        state.host_settings.inbox_path = file_inbox_dir().display().to_string();

        let port = read_host_port(&host_profile_dir());
        state.host_settings.port = port;
        state.host_settings.custom_port_enabled = port != 48989;
        state.host_settings.custom_port = (port != 48989).then_some(port);
        let awdl_flag = awdl_flag_path().exists();
        state.host_settings.awdl_suppress_enabled = awdl_flag;
        if let Ok(mut g) = self.shared.lock() {
            g.awdl_suppress_enabled = awdl_flag;
        }

        let local_ips = local_rfc1918_ipv4s();
        if !local_ips.is_empty() {
            state.host_settings.addresses = local_ips.iter().map(|ip| format!("{ip}:{port}")).collect();
        }

        // Probe helpers (non-fatal if absent or denied)
        self.probe_helpers(state);

        // Load persisted hosts.json and rendezvous_servers.json
        load_hosts_json(state);
        state.rendezvous_servers = load_rendezvous_servers();

        // Auto-start PiuLinkHost if available
        if state.host_summary.can_start {
            if let Err(e) = self.start_host(port, &state.machine_name) {
                state.host_summary.error = Some(e);
                state.host_settings.running = false;
            } else {
                state.host_summary.error = None;
                state.host_settings.running = true;
                let _ = self.refresh_device_access(state);
                let _ = self.refresh_invite_state(state);
                if state.host_settings.has_password && !state.host_settings.invite_enabled {
                    let _ = self.create_invite(state);
                }
            }
        } else {
            state.host_settings.running = false;
            state.host_summary.error = Some("未找到 PiuLinkHost 或 PiuLinkCapture 组件。".into());
        }
    }

    pub fn check_screen_access(&self, prompt: bool, state: &mut AppleAppState) -> bool {
        let arg = if prompt { "--screen-access-request" } else { "--screen-access" };
        let allowed = run_bounded_cmd(&self.paths.capture_bin, &[arg], Duration::from_secs(4))
            .map(|out| out.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        state.host_settings.screen_access_allowed = allowed;
        state.host_settings.screen_access_status = if allowed {
            "已授权".into()
        } else {
            "未授权".into()
        };
        allowed
    }

    pub fn check_input_access(&mut self, prompt: bool, state: &mut AppleAppState) -> bool {
        let was_allowed = state.host_settings.input_access_allowed;
        // Always probe via a fresh PiuLinkHost subprocess so macOS SkyLight does not return
        // a stale in-process cached `false` from CGPreflightPostEventAccess() after the user
        // grants Accessibility permission while PiuLinkHost is already running.
        let allowed = self.probe_input_access_cli(prompt);
        state.host_settings.input_access_allowed = allowed;
        state.host_settings.input_access_status = if allowed {
            "已授权".into()
        } else {
            "未授权（仅可观看）".into()
        };
        if allowed && !was_allowed {
            let running = self
                .shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .ready;
            if running {
                let port = state.host_settings.port;
                let machine_name = state.machine_name.clone();
                self.stop_host();
                if self.start_host(port, &machine_name).is_ok() {
                    state.host_settings.running = true;
                    state.host_summary.error = None;
                }
            }
        }
        allowed
    }

    fn probe_input_access_cli(&self, prompt: bool) -> bool {
        let arg = if prompt { "--input-access-request" } else { "--input-access" };
        run_bounded_cmd(&self.paths.host_bin, &[arg], Duration::from_secs(4))
            .map(|out| out.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }

    pub fn refresh_diagnostics_summary(&self, state: &mut AppleAppState) {
        let host_state = if state.host_settings.running {
            format!("运行中 (端口 {})", state.host_settings.port)
        } else if let Some(ref err) = state.host_summary.error {
            format!("未运行 ({err})")
        } else {
            "未运行".into()
        };
        let screen = if state.host_settings.screen_access_allowed { "已授权" } else { "未授权" };
        let input = if state.host_settings.input_access_allowed { "已授权" } else { "未授权" };
        state.diagnostics_summary = format!(
            "macOS 主机：{host_state} · 录屏权限：{screen} · 辅助功能：{input}"
        );
    }

    pub fn ensure_host_log_file(&self) -> PathBuf {
        let dir = home_dir().join("Library/Logs/PiuLink");
        let _ = fs::create_dir_all(&dir);
        let file = dir.join("host.log");
        if !file.exists() {
            let _ = fs::write(&file, "");
        }
        file
    }

    pub fn export_diagnostics_report(&self, state: &AppleAppState) -> Result<PathBuf, String> {
        let out_dir = home_dir().join("Downloads");
        let _ = fs::create_dir_all(&out_dir);
        let out_path = out_dir.join("PiuLink-Diagnostics-Skill.md");
        let logs = self.read_recent_logs();
        let report = format!(
            "# PiuLink macOS 脱敏诊断摘要\n\n             - 机器名称：{}\n             - 主机状态：{}\n             - 监听端口：{}\n             - 录屏权限：{}\n             - 辅助功能：{}\n             - 最近错误：{}\n\n             ## 最近日志\n\n```text\n{}\n```\n",
            state.machine_name,
            if state.host_settings.running { "运行中" } else { "未运行" },
            state.host_settings.port,
            state.host_settings.screen_access_status,
            state.host_settings.input_access_status,
            state.host_summary.error.as_deref().unwrap_or("无"),
            if logs.trim().is_empty() { "（暂无日志）" } else { logs.trim() },
        );
        fs::write(&out_path, report).map_err(|e| format!("导出诊断报告失败：{e}"))?;
        Ok(out_path)
    }

    pub fn probe_helpers(&mut self, state: &mut AppleAppState) {
        let screen_allowed = self.check_screen_access(false, state);
        if screen_allowed {
            if let Ok(out) = run_bounded_cmd(&self.paths.capture_bin, &["--list-displays"], Duration::from_secs(4)) {
                if let Ok(displays) = serde_json::from_str::<Vec<CaptureDisplayJson>>(out.trim()) {
                    if !displays.is_empty() {
                        state.host_settings.screen_access_status = format!("已授权（{} 个显示器）", displays.len());
                    }
                }
            }
        }
        let _ = self.check_input_access(false, state);
        if let Ok(out) = run_bounded_cmd(&self.paths.virtual_display_bin, &["--check"], Duration::from_secs(3)) {
            let available = !out.contains("\"available\":false");
            state.host_settings.can_create_virtual_display = available;
            state.host_settings.virtual_display_status = if available {
                "支持虚拟显示器（最高 240Hz）".into()
            } else {
                "当前系统不支持虚拟显示器".into()
            };
        }
        if let Ok(out) = run_bounded_cmd(&self.paths.microphone_bin, &["--list"], Duration::from_secs(3)) {
            state.live_stream.mic_available = true;
            state.host_settings.microphone_status = if out.trim().starts_with('[') {
                "就绪".into()
            } else {
                out.trim().to_owned()
            };
        }
        self.refresh_diagnostics_summary(state);
    }

    pub fn start_host(&mut self, port: u16, machine_name: &str) -> Result<(), String> {
        {
            let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if g.child.is_some() && g.ready {
                return Ok(());
            }
        }
        self.stop_host();

        if !self.paths.host_bin.exists() {
            return Err("未找到 PiuLinkHost 可执行文件。".into());
        }
        let profile = host_profile_dir();
        let inbox = file_inbox_dir();
        let _ = fs::create_dir_all(&profile);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&profile, fs::Permissions::from_mode(0o700));
        }
        let inbox_bg = inbox.clone();
        thread::spawn(move || {
            let _ = fs::create_dir_all(&inbox_bg);
        });
        append_disk_log("host.log", &format!("starting PiuLinkHost on port {port}"));

        let cleaned: String = machine_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let mut host_name = String::new();
        for ch in cleaned.chars() {
            if host_name.len() + ch.len_utf8() > 63 {
                break;
            }
            host_name.push(ch);
        }
        let host_name = if host_name.is_empty() { "Mac".to_owned() } else { host_name };

        let mut child = Command::new(&self.paths.host_bin)
            .current_dir(&self.paths.host_dir)
            .args([
                "--profile",
                &profile.display().to_string(),
                "--capture",
                &self.paths.capture_bin.display().to_string(),
                "--bind",
                "::",
                "--port",
                &port.to_string(),
                "--managed-ports",
                "--name",
                &host_name,
                "--file-inbox",
                &inbox.display().to_string(),
                "--clipboard",
                "true",
                "--session-guardian-default",
                "true",
                "--virtual-displays",
                "true",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 PiuLinkHost 失败：{e}"))?;

        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.child = Some(child);
            g.stdin = stdin;
            g.ready = false;
            g.last_error = None;
            g.pending_approval = None;
            g.dirty = true;
        }

        if let Some(out) = stdout {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let reader = BufReader::new(out);
                for line in reader.lines().map_while(Result::ok) {
                    append_disk_log("host.log", &line);
                    handle_host_stdout_line(&shared, &line);
                }
                let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                g.ready = false;
                g.active_session_peer = None;
                if g.last_error.is_none() {
                    if let Some(err_line) = g.logs.iter().rev().find(|l| l.starts_with("Error:")).cloned() {
                        g.last_error = Some(err_line);
                    }
                }
                g.dirty = true;
            });
        }
        if let Some(err) = stderr {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                let reader = BufReader::new(err);
                for line in reader.lines().map_while(Result::ok) {
                    append_disk_log("host.log", &format!("[stderr] {line}"));
                    let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if line.starts_with("Error:") {
                        g.last_error = Some(line.clone());
                    }
                    if g.logs.len() >= 400 {
                        g.logs.remove(0);
                    }
                    g.logs.push(line);
                    g.dirty = true;
                }
            });
        }

        // Wait up to 4 seconds for `Host ready:`
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            {
                let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                if g.ready {
                    return Ok(());
                }
                if let Some(ref err) = g.last_error {
                    return Err(err.clone());
                }
                if let Some(ref mut child) = g.child {
                    if let Ok(Some(status)) = child.try_wait() {
                        let msg = g
                            .last_error
                            .clone()
                            .unwrap_or_else(|| format!("PiuLinkHost 启动后立即退出（{status}）。"));
                        g.last_error = Some(msg.clone());
                        g.ready = false;
                        g.dirty = true;
                        return Err(msg);
                    }
                }
            }
            thread::sleep(Duration::from_millis(40));
        }
        let (is_ready, err_msg) = {
            let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                g.ready,
                g.last_error
                    .clone()
                    .unwrap_or_else(|| "PiuLinkHost 启动超时，未收到就绪信号。".into()),
            )
        };
        if is_ready {
            Ok(())
        } else {
            self.stop_host();
            Err(err_msg)
        }
    }

    pub fn stop_host(&mut self) {
        if let Some(mut p2p) = self.p2p_runner.take() {
            p2p.stop();
        }
        self.active_p2p_servers.clear();
        let (stdin_opt, child_opt, restore_awdl) = {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            let s = g.stdin.take();
            let c = g.child.take();
            let was_paused = g.awdl_paused;
            g.awdl_paused = false;
            g.awdl_keep_down.store(false, Ordering::Release);
            g.ready = false;
            g.pending_req = None;
            g.pending_approval = None;
            g.dirty = true;
            (s, c, was_paused)
        };
        if restore_awdl {
            spawn_awdl_toggle(true);
        }
        if let Some(mut stdin) = stdin_opt {
            let _ = stdin.write_all(b"quit\n");
            let _ = stdin.flush();
            drop(stdin);
        }
        if let Some(mut child) = child_opt {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(30)),
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
    }

    fn send_ipc(&self, reply_prefix: &str, cmd_builder: impl FnOnce(&str) -> String) -> Result<String, String> {
        let req_id = Uuid::new_v4().to_string();
        let line = cmd_builder(&req_id);
        let (tx, rx) = mpsc::channel();
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if g.stdin.is_none() {
                return Err("PiuLinkHost 未运行。".into());
            }
            g.pending_req = Some(PendingIpcRequest {
                req_id: req_id.clone(),
                prefix: reply_prefix.to_owned(),
                tx,
            });
            let write_res = {
                let stdin = g.stdin.as_mut().expect("checked above");
                writeln!(stdin, "{line}").and_then(|_| stdin.flush())
            };
            if let Err(e) = write_res {
                g.pending_req = None;
                return Err(format!("发送指令到 PiuLinkHost 失败：{e}"));
            }
        }
        let res = rx
            .recv_timeout(Duration::from_secs(6))
            .map_err(|_| "PiuLinkHost 响应超时。".to_owned());
        if res.is_err() {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            if g.pending_req.as_ref().is_some_and(|p| p.req_id == req_id) {
                g.pending_req = None;
            }
        }
        res
    }

    pub fn refresh_device_access(&self, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Device access reply ", |id| format!("device-access {id}"))?;
        self.apply_access_reply(&json_str, state)?;
        if let Ok(dev_json) = self.send_ipc("Device reply ", |id| format!("devices {id}")) {
            self.apply_device_reply(&dev_json, state);
        }
        Ok(())
    }

    pub fn save_device_access(&self, enabled: bool, password: Option<&str>, state: &mut AppleAppState) -> Result<(), String> {
        let payload = serde_json::to_string(&json!({ "enabled": enabled, "password": password }))
            .map_err(|e| e.to_string())?;
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-set {id} {payload}")
        })?;
        self.apply_access_reply(&json_str, state)
    }

    pub fn verify_password(&self, password: &str) -> Result<(), String> {
        let payload = serde_json::to_string(&json!({ "password": password }))
            .map_err(|e| e.to_string())?;
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-verify-password {id} {payload}")
        })?;
        let reply: PasswordVerifyReplyJson =
            serde_json::from_str(&json_str).map_err(|e| format!("解析密码验证响应失败：{e}"))?;
        if reply.ok {
            Ok(())
        } else {
            Err(reply.error.unwrap_or_else(|| "连接密码不正确。".into()))
        }
    }

    pub fn decide_approval(&self, approval_id: &str, decision: &str, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-decide {id} {approval_id} {decision}")
        })?;
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.pending_approval = None;
        }
        state.host_settings.pending_approval = None;
        self.apply_access_reply(&json_str, state)
    }

    pub fn set_awdl_suppress(&self, enabled: bool) -> Result<bool, String> {
        let flag = awdl_flag_path();
        if enabled {
            if !awdl_sudoers_ready() {
                authorize_awdl_sudoers()?;
            }
            if let Some(parent) = flag.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&flag, b"1");
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.awdl_suppress_enabled = true;
            if g.active_session_peer.is_some() && !g.awdl_paused {
                g.awdl_paused = true;
                start_awdl_keep_down(&g.awdl_keep_down);
            }
            Ok(true)
        } else {
            let _ = fs::remove_file(&flag);
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.awdl_suppress_enabled = false;
            g.awdl_paused = false;
            g.awdl_keep_down.store(false, Ordering::Release);
            spawn_awdl_toggle(true);
            Ok(false)
        }
    }

    pub fn revoke_trusted(&self, fingerprint: &str, state: &mut AppleAppState) -> Result<(), String> {
        let fp = fingerprint.trim().to_ascii_uppercase();
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-revoke-trust {id} {fp}")
        })?;
        let res = self.apply_access_reply(&json_str, state);
        if res.is_err() {
            // Sync UI with current host state even if trust was already inactive/revoked.
            if let Ok(fresh) = self.send_ipc("Device access reply ", |id| {
                format!("device-access {id}")
            }) {
                let _ = self.apply_access_reply(&fresh, state);
            }
        }
        res
    }

    pub fn grant_device_trust(&self, device_id: &str, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-grant-trust {id} {device_id}")
        })?;
        self.apply_access_reply(&json_str, state)
    }

    fn apply_access_reply(&self, json_str: &str, state: &mut AppleAppState) -> Result<(), String> {
        apply_access_reply_json(json_str, state)
    }

    fn apply_device_reply(&self, json_str: &str, state: &mut AppleAppState) {
        apply_device_reply_json(json_str, state);
    }

    pub fn refresh_invite_state(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        let json_str = self.send_ipc("Invite reply ", |id| format!("invite-list {id}"))?;
        self.apply_invite_reply(&json_str, state)
    }

    pub fn create_invite(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        let local_ips = local_rfc1918_ipv4s();
        let target = if state.host_settings.has_password || local_ips.is_empty() {
            "p2p".to_owned()
        } else {
            local_ips[0].to_string()
        };
        let json_str = self.send_ipc("Invite reply ", |id| format!("invite-create {id} {target}"))?;
        self.apply_invite_reply(&json_str, state)
    }

    pub fn renew_or_rotate_invite(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        if let Some(inv_id) = self.active_invitation_id.clone() {
            let _ = self.send_ipc("Invite reply ", |id| format!("invite-revoke {id} {inv_id}"));
        }
        self.create_invite(state)
    }

    pub fn apply_rendezvous_servers(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        let normalized = crate::state::normalize_rendezvous_server_list(&state.rendezvous_servers);
        state.rendezvous_servers = normalized.clone();
        save_rendezvous_servers(&normalized)?;
        if state.host_settings.invite_enabled {
            if let Some(mut old) = self.p2p_runner.take() {
                old.stop();
            }
            self.active_p2p_servers.clear();
            if state.host_settings.running {
                let _ = self.refresh_invite_state(state);
            } else if let Some(ref existing) = state.host_settings.invite_link {
                if let Some((_, frag)) = existing.split_once('#') {
                    let updated = crate::state::invite_join_url(&normalized[0], frag);
                    state.host_settings.invite_link = Some(updated);
                }
            }
        }
        Ok(())
    }

    pub fn revoke_invite(&mut self, state: &mut AppleAppState) -> Result<(), String> {
        if let Some(mut p2p) = self.p2p_runner.take() {
            p2p.stop();
        }
        self.active_p2p_servers.clear();
        if let Some(inv_id) = self.active_invitation_id.clone() {
            let json_str = self.send_ipc("Invite reply ", |id| format!("invite-revoke {id} {inv_id}"))?;
            self.apply_invite_reply(&json_str, state)?;
        }
        self.active_invitation_id = None;
        self.active_invite_secret = None;
        self.active_p2p_owner = None;
        state.host_settings.invite_enabled = false;
        state.host_settings.invite_link = None;
        state.host_summary.invite_qr_size = 0;
        state.host_summary.invite_qr_path = None;
        state.host_summary.invite_status = None;
        Ok(())
    }

    fn apply_invite_reply(&mut self, json_str: &str, state: &mut AppleAppState) -> Result<(), String> {
        let reply: InviteReplyJson =
            serde_json::from_str(json_str).map_err(|e| format!("解析邀请响应失败：{e}"))?;
        if !reply.ok {
            let err = reply.error.unwrap_or_else(|| "主机未接受邀请操作。".into());
            state.host_summary.invite_status = Some(err.clone());
            return Err(err);
        }
        if !reply.addresses.is_empty() {
            let port = state.host_settings.port;
            state.host_settings.addresses = reply
                .addresses
                .iter()
                .map(|a| format!("{a}:{port}"))
                .collect();
        }
        let Some(inv) = reply.invitation else {
            if let Some(mut p2p) = self.p2p_runner.take() {
                p2p.stop();
            }
            self.active_invitation_id = None;
            self.active_invite_secret = None;
            self.active_p2p_owner = None;
            state.host_settings.invite_enabled = false;
            state.host_settings.invite_link = None;
            state.host_summary.invite_qr_size = 0;
            state.host_summary.invite_qr_path = None;
            return Ok(());
        };

        let same_invite = self.active_invitation_id.as_deref() == Some(inv.id.as_str());
        self.active_invitation_id = Some(inv.id);
        if let Some(sec) = inv.secret.clone() {
            self.active_invite_secret = Some(sec);
        }
        let secret = inv
            .secret
            .or_else(|| self.active_invite_secret.clone())
            .unwrap_or_default();

        if secret.is_empty() {
            state.host_settings.invite_enabled = true;
            state.host_summary.invite_status = Some("邀请已激活，点击刷新生成新二维码。".into());
            return Ok(());
        }

        let port = inv.http_port.unwrap_or(state.host_settings.port);
        let hint_ips = if !inv.addresses.is_empty() {
            inv.addresses
        } else {
            local_rfc1918_ipv4s().into_iter().map(|ip| ip.to_string()).collect()
        };
        let local_hints: String = hint_ips
            .into_iter()
            .take(4)
            .map(|ip| if port != 48989 { format!("{ip}:{port}") } else { ip })
            .collect::<Vec<_>>()
            .join("~");

        let is_p2p = state.host_settings.has_password
            && (inv.mode.as_deref() == Some("p2p")
                || inv.mode.as_deref() == Some("direct")
                || state.host_settings.allow_public_direct);
        let owner_for_p2p = if is_p2p {
            if same_invite {
                if self.active_p2p_owner.is_none() {
                    self.active_p2p_owner = Some(random_hex_32());
                }
            } else {
                self.active_p2p_owner = Some(random_hex_32());
            }
            self.active_p2p_owner.clone()
        } else {
            self.active_p2p_owner = None;
            if let Some(mut old) = self.p2p_runner.take() {
                old.stop();
            }
            None
        };
        let room = if let Some(ref owner) = owner_for_p2p {
            sha256_hex(format!("{owner}\n{}", inv.host_id).as_bytes()).unwrap_or_else(random_hex_32)
        } else {
            random_hex_32()
        };
        let servers = crate::state::normalize_rendezvous_server_list(&state.rendezvous_servers);
        let primary_base = &servers[0];
        let link = format!(
            "{}join#{room}.{}.{}.{}.{}",
            primary_base, inv.host_id, inv.host_fingerprint, secret, local_hints
        );
        if let Some(owner) = owner_for_p2p {
            let servers_changed = self.active_p2p_servers != servers;
            if !same_invite || self.p2p_runner.is_none() || servers_changed {
                if let Some(mut old) = self.p2p_runner.take() {
                    old.stop();
                }
                self.active_p2p_servers = servers.clone();
                self.p2p_runner = Some(P2pRendezvousRunner::start(
                    servers,
                    inv.host_id.clone(),
                    owner,
                    host_profile_dir(),
                    self.paths.direct_bin.clone(),
                ));
            }
        }
        state.host_settings.invite_enabled = true;
        state.host_settings.invite_link = Some(link.clone());
        state.host_summary.invite_status = None;
        if let Ok((qr_size, qr_path)) = encode_qr_svg_path(&link) {
            state.host_summary.invite_qr_size = qr_size;
            state.host_summary.invite_qr_path = Some(qr_path);
        }
        Ok(())
    }

    pub fn refresh_on_wake(&mut self, state: &mut AppleAppState) {
        self.probe_helpers(state);
        self.sync_from_shared(state);
        if state.host_settings.running {
            let _ = self.refresh_device_access(state);
            let _ = self.refresh_invite_state(state);
        }
    }

    pub fn send_host_files(&mut self, path_str: &str, is_dir: bool) -> Result<String, String> {
        let src = Path::new(path_str);
        if !src.exists() {
            return Err(format!("路径不存在：{}", src.display()));
        }
        let peers_json = self.send_ipc("File peers reply ", |id| format!("file-peers {id}"))?;
        let peers_val: Value = serde_json::from_str(&peers_json)
            .map_err(|e| format!("解析收件设备列表失败：{e}"))?;
        let peer_id = peers_val
            .get("peers")
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter()
                    .find(|p| p.get("transferReady").and_then(Value::as_bool) == Some(true))
                    .and_then(|p| p.get("id").and_then(Value::as_str))
            })
            .ok_or_else(|| "当前没有已就绪的收件设备（请先在手机/另一端连接本机）。".to_owned())?
            .to_owned();

        let send_path = if is_dir {
            if !self.paths.directory_transfer_bin.exists() {
                return Err("未找到 PiuLinkDirectoryTransfer 打包组件。".into());
            }
            let tmp_tar = std::env::temp_dir().join(format!("piulink-dir-{}.tar", Uuid::new_v4().simple()));
            let out = Command::new(&self.paths.directory_transfer_bin)
                .arg("pack")
                .arg(src)
                .arg(&tmp_tar)
                .output()
                .map_err(|e| format!("打包目录失败：{e}"))?;
            if !out.status.success() {
                return Err("目录打包失败，请检查权限或路径。".into());
            }
            tmp_tar.display().to_string()
        } else {
            src.display().to_string()
        };

        let body = json!({ "peerId": peer_id, "path": send_path }).to_string();
        let _ = self.send_ipc("File send reply ", |id| format!("file-send {id} {body}"));
        Ok(format!("已发起发送：{}", src.file_name().and_then(|n| n.to_str()).unwrap_or(path_str)))
    }

    pub fn probe_companion_fingerprint(&self, host: &str, companion_port: u16) -> Result<String, String> {
        let addr = format!("{host}:{companion_port}")
            .to_socket_addrs()
            .ok()
            .and_then(|mut it| it.next())
            .ok_or_else(|| format!("无法解析伴随端口地址 {host}:{companion_port}"))?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
            .map_err(|e| format!("连接伴随端口 {companion_port} 失败：{e}"))?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        stream
            .write_all(&[0x02])
            .map_err(|e| format!("写入伴随握手字节失败：{e}"))?;
        let mut buf = [0u8; 64];
        stream
            .read_exact(&mut buf)
            .map_err(|e| format!("读取伴随主机指纹失败：{e}"))?;
        Ok(String::from_utf8_lossy(&buf).to_string())
    }

    pub fn check_updates(&self, installed: &str) -> Result<String, String> {
        let Some(ref bin) = self.paths.direct_bin else {
            return Err("未找到更新组件 piulink-direct。".into());
        };
        let out = Command::new(bin)
            .args(["update", "check", "mac-arm64", installed])
            .output()
            .map_err(|e| format!("执行更新检查失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            return Err(format!("检查更新返回退出码 {}", out.status));
        }
        let _val: Value = serde_json::from_str(stdout.trim()).unwrap_or(Value::Null);
        if let Ok((ver, _name)) = self.check_updates_json(installed) {
            if ver != installed {
                return Ok(format!("发现新版本 {ver}（当前 {installed}）。"));
            }
        }
        Ok(format!("当前已是最新版本（{installed}）。"))
    }

    pub fn check_updates_json(&self, installed: &str) -> Result<(String, String), String> {
        let Some(ref bin) = self.paths.direct_bin else {
            return Err("未找到更新组件 piulink-direct。".into());
        };
        let channel = if cfg!(target_arch = "aarch64") { "mac-arm64" } else { "mac-x64" };
        let out = Command::new(bin)
            .args(["update", "check", channel, installed])
            .output()
            .map_err(|e| format!("执行更新检查失败：{e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            return Err(format!("检查更新返回退出码 {}", out.status));
        }
        let val: Value = serde_json::from_str(stdout.trim())
            .map_err(|e| format!("解析更新响应失败：{e}"))?;
        let ver = val.get("version").and_then(Value::as_str).unwrap_or(installed).to_owned();
        let name = val.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
        Ok((ver, name))
    }

    pub fn prepare_update(&self, installed: &str, version: &str, sha256: &str) -> Result<String, String> {
        let Some(ref bin) = self.paths.direct_bin else {
            return Err("未找到更新组件 piulink-direct。".into());
        };
        let channel = if cfg!(target_arch = "aarch64") { "mac-arm64" } else { "mac-x64" };
        let cache = app_support_dir().join("Updates");
        let _ = fs::create_dir_all(&cache);
        let out = Command::new(bin)
            .args([
                "update",
                "prepare-confirmed",
                channel,
                installed,
                &cache.display().to_string(),
                "",
                version,
                sha256,
            ])
            .output()
            .map_err(|e| format!("下载更新失败：{e}"))?;
        if !out.status.success() {
            return Err("准备安装包失败。".into());
        }
        let val: Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("解析下载结果失败：{e}"))?;
        val.get("path")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "更新包路径无效。".to_owned())
    }

    pub fn stop_stream(&mut self) {
        if let Some(mut ipc) = self.live_ipc.take() {
            ipc.stop();
        }
        if let Some(mut p2p) = self.p2p_client_child.take() {
            let _ = p2p.kill();
            let _ = p2p.wait();
        }
        if let Some(mut child) = self.stream_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn reveal_device_access_password(&self) -> Result<String, String> {
        let json_str = self.send_ipc("Device access reply ", |id| {
            format!("device-access-reveal-password {id}")
        })?;
        let val: Value = serde_json::from_str(&json_str).unwrap_or(Value::Null);
        val.get("settings")
            .and_then(|s| s.get("currentPassword"))
            .or_else(|| val.get("currentPassword"))
            .or_else(|| val.get("password"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "主机未设置连接密码。".to_owned())
    }

    pub fn set_device_enabled(&self, dev_id: &str, enabled: bool) -> Result<(), String> {
        let _ = self.send_ipc("Device reply ", |id| {
            format!("device-enabled {id} {dev_id} {}", if enabled { "true" } else { "false" })
        })?;
        Ok(())
    }

    pub fn unpair_device(&self, dev_id: &str) -> Result<(), String> {
        let _ = self.send_ipc("Device reply ", |id| format!("unpair {id} {dev_id}"))?;
        Ok(())
    }

    pub fn unpair_all_devices(&self) -> Result<(), String> {
        let _ = self.send_ipc("Device reply ", |id| format!("unpair-all {id}"))?;
        Ok(())
    }

    pub fn set_session_guardian(&self, enabled: bool) -> Result<(), String> {
        let _ = self.send_ipc("Session guardian reply ", |id| {
            format!("session-guardian {id} {}", if enabled { "true" } else { "false" })
        })?;
        Ok(())
    }

    pub fn disconnect_session(&self) -> Result<(), String> {
        let _ = self.send_ipc("Disconnect reply ", |id| format!("disconnect-session {id}"))?;
        Ok(())
    }

    pub fn read_device_mac(&self, device: &DeviceEntry) -> Result<String, String> {
        let raw_addr = device
            .preferred_route_id
            .as_deref()
            .and_then(|rid| device.routes.iter().find(|r| r.id == rid))
            .map(|r| r.address.as_str())
            .or_else(|| device.routes.iter().find(|r| r.active).map(|r| r.address.as_str()))
            .unwrap_or(device.address.as_str())
            .trim();
        if raw_addr.is_empty() || raw_addr.starts_with("http://") || raw_addr.starts_with("https://") {
            return Err("当前设备地址不支持自动读取 MAC 地址。".into());
        }
        let (host, port) = if let Some(rest) = raw_addr.strip_prefix('[') {
            if let Some((h, tail)) = rest.split_once(']') {
                let p = tail
                    .strip_prefix(':')
                    .and_then(|s| s.parse::<u16>().ok())
                    .unwrap_or(48989);
                (h.to_owned(), p)
            } else {
                (raw_addr.to_owned(), 48989)
            }
        } else if let Some((h, p_str)) = raw_addr.rsplit_once(':') {
            if let Ok(p) = p_str.parse::<u16>() {
                (h.to_owned(), p)
            } else {
                (raw_addr.to_owned(), 48989)
            }
        } else {
            (raw_addr.to_owned(), 48989)
        };

        if let Ok(addrs) = (host.as_str(), port).to_socket_addrs() {
            for sa in addrs {
                if let Some(info) = fetch_serverinfo(sa.ip(), port) {
                    if let Some(mac) = info.mac {
                        return Ok(mac);
                    }
                }
            }
        }

        if let Ok(out) = Command::new("/usr/sbin/arp").args(["-n", &host]).output() {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                for token in text.split_whitespace() {
                    if let Some(mac) = normalize_mac_address(token) {
                        return Ok(mac);
                    }
                }
            }
        }
        Err("无法从主机或局域网 ARP 表读取有效 MAC 地址。".into())
    }

    pub fn read_recent_logs(&self) -> String {
        let log_dir = home_dir().join("Library/Logs/PiuLink");
        let host_log = log_dir.join("host.log");
        if let Ok(content) = fs::read_to_string(&host_log) {
            if !content.trim().is_empty() {
                let lines: Vec<&str> = content.lines().collect();
                let start = lines.len().saturating_sub(200);
                return lines[start..].join("\n");
            }
        }
        if let Ok(entries) = fs::read_dir(&log_dir) {
            let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let path = e.path();
                    if !path.is_file() {
                        return None;
                    }
                    let modified = e.metadata().ok()?.modified().ok()?;
                    Some((modified, path))
                })
                .collect();
            files.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, newest)) = files.first() {
                if let Ok(content) = fs::read_to_string(newest) {
                    if !content.trim().is_empty() {
                        let lines: Vec<&str> = content.lines().collect();
                        let start = lines.len().saturating_sub(200);
                        return lines[start..].join("\n");
                    }
                }
            }
        }
        let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.logs.join("\n")
    }

    pub fn set_auto_start(&self, enabled: bool) -> Result<(), String> {
        let plist_dir = home_dir().join("Library/LaunchAgents");
        let _ = fs::create_dir_all(&plist_dir);
        let plist_path = plist_dir.join("labs.atipiu.piulink.mac.plist");
        if enabled {
            let exe = std::env::current_exe()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| "/Applications/PiuLink.app/Contents/MacOS/piulink-mac".into());
            let plist = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
                 <plist version=\"1.0\"><dict>\n\
                 <key>Label</key><string>labs.atipiu.piulink.mac</string>\n\
                 <key>ProgramArguments</key><array><string>{exe}</string></array>\n\
                 <key>RunAtLoad</key><true/>\n\
                 </dict></plist>\n"
            );
            fs::write(&plist_path, plist).map_err(|e| format!("写入开机自启配置失败：{e}"))?;
        } else if plist_path.exists() {
            let _ = fs::remove_file(&plist_path);
        }
        Ok(())
    }

    pub fn refresh_apps(&self, device: &DeviceEntry) -> Result<Vec<String>, String> {
        let target = device
            .routes
            .iter()
            .find(|r| r.active)
            .map(|r| r.address.as_str())
            .unwrap_or(device.address.as_str())
            .trim();
        if target.is_empty() {
            return Err("设备地址为空。".into());
        }
        fetch_applist_via_stream(&self.paths.stream_bin, target)
    }

    pub fn authorize_remote_companion(
        &self,
        host: &str,
        companion_port: u16,
    ) -> Result<String, String> {
        let _ = client_companion::run_stream_access_init(&self.paths.stream_bin)?;
        client_companion::read_companion_fingerprint_tcp(host, companion_port)
    }

    pub fn authorize_stream_host(
        &self,
        device: &DeviceEntry,
        password: Option<&str>,
        request_approval: bool,
    ) -> Result<AccessAuthOutcome, String> {
        if !self.paths.stream_bin.exists() {
            return Err(format!(
                "未找到 PiuLinkStream：{}",
                self.paths.stream_bin.display()
            ));
        }
        let raw_target = device
            .routes
            .iter()
            .find(|r| r.active)
            .map(|r| r.address.as_str())
            .unwrap_or(device.address.as_str())
            .trim();
        if raw_target.is_empty() {
            return Err("设备地址为空。".into());
        }
        if is_self_host_address(raw_target) {
            return Err("不能连接本机作为远程主机。".into());
        }
        if raw_target.starts_with("https://") || raw_target.starts_with("http://") {
            return Err("invite-target".into());
        }
        let host_only = extract_host_from_target(raw_target);
        let mut cmd = Command::new(&self.paths.stream_bin);
        cmd.arg("--piulink-access-authorize")
            .arg(format_host_port(host_only, 48011))
            .env("PIULINK_QT_HEADLESS", "1");
        if request_approval {
            cmd.arg("--request-approval");
        }
        if let Some(pwd) = password.filter(|p| !p.is_empty()) {
            cmd.env("PIULINK_ACCESS_PASSWORD", pwd);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("调用设备授权组件失败：{e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            return Err(if err.is_empty() {
                "无法连接主机设备授权服务。".into()
            } else {
                err
            });
        }
        let val: Value = serde_json::from_slice(&out.stdout)
            .map_err(|e| format!("解析设备授权响应失败：{e}"))?;
        Ok(AccessAuthOutcome {
            status: val
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("Unavailable")
                .to_owned(),
            launch_permit: val
                .get("launchPermit")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned),
            host_fingerprint: val
                .get("hostFingerprint")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
        })
    }

    pub fn cancel_background_approval(&mut self) {
        self.approval_cancel.store(true, Ordering::Release);
        if let Some(mut child) = self.approval_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.approval_auth_result = None;
    }

    pub fn check_stream_exited(&mut self) -> Option<Option<String>> {
        if let Some(ref mut child) = self.stream_child {
            if let Ok(Some(status)) = child.try_wait() {
                self.stream_child = None;
                if let Some(mut ipc) = self.live_ipc.take() {
                    ipc.stop();
                }
                if let Some(mut p2p) = self.p2p_client_child.take() {
                    let _ = p2p.kill();
                    let _ = p2p.wait();
                }
                let err = if status.success() {
                    None
                } else {
                    let g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                    g.stream_last_error
                        .clone()
                        .or_else(|| Some(format!("串流进程异常退出（{status}）。")))
                };
                return Some(err);
            }
        }
        None
    }

    pub fn take_approval_auth_result(&mut self) -> Option<Result<AccessAuthOutcome, String>> {
        let res = {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.approval_auth_result.take()
        };
        if res.is_some() {
            if let Some(mut child) = self.approval_child.take() {
                let _ = child.wait();
            }
        }
        res
    }

    pub fn start_background_approval(&mut self, device: &DeviceEntry) {
        self.cancel_background_approval();
        if !self.paths.stream_bin.exists() {
            return;
        }
        let raw_target = device
            .routes
            .iter()
            .find(|r| r.active)
            .map(|r| r.address.as_str())
            .unwrap_or(device.address.as_str())
            .trim();
        if raw_target.is_empty()
            || raw_target.starts_with("https://")
            || raw_target.starts_with("http://")
        {
            return;
        }
        let host_only = extract_host_from_target(raw_target);
        let cancel = Arc::new(AtomicBool::new(false));
        self.approval_cancel = Arc::clone(&cancel);
        let Ok(mut child) = Command::new(&self.paths.stream_bin)
            .arg("--piulink-access-authorize")
            .arg(format_host_port(host_only, 48011))
            .arg("--request-approval")
            .env("PIULINK_QT_HEADLESS", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        else {
            return;
        };
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        self.approval_child = Some(child);
        let shared = Arc::clone(&self.shared);
        thread::spawn(move || {
            let mut out_bytes = Vec::new();
            if let Some(mut out) = stdout {
                let _ = out.read_to_end(&mut out_bytes);
            }
            let mut err_bytes = Vec::new();
            if let Some(mut err) = stderr {
                let _ = err.read_to_end(&mut err_bytes);
            }
            if cancel.load(Ordering::Acquire) {
                return;
            }
            let parsed = if out_bytes.is_empty() {
                let s = String::from_utf8_lossy(&err_bytes).trim().to_owned();
                Err(if s.is_empty() {
                    "等待主机确认连接已中断，请输入连接密码。".into()
                } else {
                    s
                })
            } else {
                serde_json::from_slice::<Value>(&out_bytes)
                    .map(|val| AccessAuthOutcome {
                        status: val
                            .get("status")
                            .and_then(Value::as_str)
                            .unwrap_or("Unavailable")
                            .to_owned(),
                        launch_permit: val
                            .get("launchPermit")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(ToOwned::to_owned),
                        host_fingerprint: val
                            .get("hostFingerprint")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                    })
                    .map_err(|e| {
                        let s = String::from_utf8_lossy(&err_bytes).trim().to_owned();
                        if s.is_empty() {
                            format!("解析主机批准结果失败：{e}")
                        } else {
                            s
                        }
                    })
            };
            let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
            g.approval_auth_result = Some(parsed);
            g.dirty = true;
        });
    }

    pub fn launch_stream(
        &mut self,
        device: &DeviceEntry,
        app_name: &str,
        stream: &StreamSettingsState,
        configured_servers: &[String],
        launch_permit: Option<&str>,
    ) -> Result<(), String> {
        self.stop_stream();
        if !self.paths.stream_bin.exists() {
            return Err(format!(
                "未找到 PiuLinkStream：{}",
                self.paths.stream_bin.display()
            ));
        }
        let raw_target = device
            .routes
            .iter()
            .find(|r| r.active)
            .map(|r| r.address.as_str())
            .unwrap_or(device.address.as_str())
            .trim();
        if raw_target.is_empty() {
            return Err("设备地址为空。".into());
        }
        if is_self_host_address(raw_target) {
            return Err("不能连接本机作为远程主机。".into());
        }

        let mut target = raw_target.to_owned();
        if raw_target.starts_with("https://") || raw_target.starts_with("http://") {
            if let (Some(frag), Some(direct)) = (raw_target.split('#').nth(1), self.paths.direct_bin.as_ref()) {
                let parts: Vec<&str> = frag.split('.').collect();
                if parts.len() >= 2 {
                    let candidates = crate::state::build_candidate_rendezvous_servers(
                        raw_target,
                        configured_servers,
                    );
                    if let Ok(resolved) =
                        resolve_p2p_invite_client(direct, candidates, parts[0], parts[1])
                    {
                        if let Some(first) = resolved.addresses.first() {
                            target = first.clone();
                        }
                    }
                }
            }
        }

        let app = app_name.trim();
        if app.is_empty() || app.starts_with('-') {
            return Err("请选择有效的应用。".into());
        }

        let host_only = extract_host_from_target(&target);
        let req_disp = (!stream.display_id.is_empty()).then_some(stream.display_id.as_str());
        let lease = request_companion_lease(host_only, 48011, req_disp);

        let ipc = LiveStreamIpc::start(|_line| {});
        let ipc_path = ipc.as_ref().map(|i| i.socket_path().display().to_string());
        self.live_ipc = ipc;

        let args: Vec<String> = vec![
            "stream".into(),
            "--resolution".into(),
            stream.resolution.clone(),
            "--fps".into(),
            stream.fps.clone(),
            "--bitrate".into(),
            stream.bitrate.to_string(),
            "--display-mode".into(),
            stream.display_mode.clone(),
            "--video-codec".into(),
            stream.codec.clone(),
            "--audio-config".into(),
            stream.audio_mode.clone(),
            "--keep-awake".into(),
            "--game-optimization".into(),
            if stream.vsync { "--vsync" } else { "--no-vsync" }.into(),
            if stream.frame_pacing { "--frame-pacing" } else { "--no-frame-pacing" }.into(),
            if stream.multiple_gamepads { "--multi-controller" } else { "--no-multi-controller" }.into(),
            if stream.audio_on_host { "--audio-on-host" } else { "--no-audio-on-host" }.into(),
            if stream.mute_on_blur { "--mute-on-focus-loss" } else { "--no-mute-on-focus-loss" }.into(),
            if stream.background_gamepad { "--background-gamepad" } else { "--no-background-gamepad" }.into(),
            if stream.swap_gamepad_face_buttons { "--swap-gamepad-buttons" } else { "--no-swap-gamepad-buttons" }.into(),
            if stream.yuv444 { "--yuv444" } else { "--no-yuv444" }.into(),
            "--capture-system-keys".into(),
            stream.capture_system_keys.clone(),
            "--no-performance-overlay".into(),
            if stream.hdr { "--hdr" } else { "--no-hdr" }.into(),
            if stream.desktop_mouse { "--absolute-mouse" } else { "--no-absolute-mouse" }.into(),
            target,
            app.to_owned(),
        ];

        let mut cmd = Command::new(&self.paths.stream_bin);
        cmd.args(&args)
            .env("PIULINK_QT_HEADLESS", "1")
            .env("PIULINK_MAC_RUST_CLIENT", "1")
            .env("PIULINK_REPORT_LIVE_STREAM_MODE", "1")
            .env("PIULINK_AUTO_BITRATE", if stream.bitrate_mode == "manual" { "0" } else { "1" })
            .env("PIULINK_AUTO_BITRATE_HOLD_QUALITY_ON_LOSS", if stream.hold_quality_on_loss { "1" } else { "0" });
        if let Some(ref sock) = ipc_path {
            cmd.env("PIULINK_STREAM_IPC", sock);
        }
        if let Some(ref l) = lease {
            cmd.env("PIULINK_DISPLAY_LEASE", l);
        }
        if let Some(permit) = launch_permit.filter(|p| !p.is_empty()) {
            cmd.env("PIULINK_LAUNCH_PERMIT", permit);
        }
        if !stream.display_id.is_empty() {
            cmd.env("PIULINK_DISPLAY_ID", &stream.display_id);
        }
        if !stream.host_gamepad.is_empty() && stream.host_gamepad != "default" {
            cmd.env("PIULINK_HOST_GAMEPAD", &stream.host_gamepad);
        }
        {
            let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            g.stream_last_error = None;
        }
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("启动 PiuLinkStream 失败：{e}"))?;
        if let Some(stderr) = child.stderr.take() {
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if !trimmed.is_empty() {
                        append_disk_log("stream.log", trimmed);
                        let mut g = shared.lock().unwrap_or_else(|e| e.into_inner());
                        g.stream_last_error = Some(trimmed.to_owned());
                    }
                }
            });
        }
        self.stream_child = Some(child);
        Ok(())
    }
}

pub struct AccessAuthOutcome {
    pub status: String,
    pub launch_permit: Option<String>,
    pub host_fingerprint: String,
}

impl Drop for MacRuntime {
    fn drop(&mut self) {
        self.cancel_background_approval();
        self.stop_stream();
        self.stop_host();
    }
}

fn append_disk_log(file_name: &str, line: &str) {
    let dir = home_dir().join("Library/Logs/PiuLink");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join(file_name);
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 2 * 1024 * 1024 {
            let _ = fs::write(&path, "");
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

fn handle_host_stdout_line(shared: &Arc<Mutex<HostShared>>, line: &str) {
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
    if let Some(peer) = line
        .strip_prefix("Client session active: ")
        .or_else(|| line.strip_prefix("Client paired: "))
    {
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
    if line.starts_with("Client session ended") {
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

    let mut matched = false;
    if let Some(ref pending) = g.pending_req {
        if let Some(rest) = line.strip_prefix(&pending.prefix) {
            if let Some((req_id, json_payload)) = rest.split_once(' ') {
                if req_id.eq_ignore_ascii_case(&pending.req_id) {
                    let _ = pending.tx.send(json_payload.to_owned());
                    matched = true;
                }
            }
        }
    }
    if matched {
        g.pending_req = None;
        return;
    }

    if g.logs.len() >= 400 {
        g.logs.remove(0);
    }
    g.logs.push(line.to_owned());
}

// --- LAN Discovery (`dns-sd` + HTTP GET /serverinfo) ---

#[derive(Debug)]
pub struct ServerInfo {
    pub hostname: String,
    pub uniqueid: String,
    pub https_port: Option<u16>,
    pub external_port: Option<u16>,
    pub companion_port: Option<u16>,
    pub device_access: Option<String>,
    pub mac: Option<String>,
}

fn is_clash_tun_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    a == 198 && (b & 0xfe) == 18
}

fn normalize_mac_address(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .trim()
        .split(|c| c == ':' || c == '-')
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() != 6 {
        return None;
    }
    let mut bytes = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        bytes[i] = u8::from_str_radix(part, 16).ok()?;
    }
    if bytes.iter().all(|&b| b == 0) || (bytes[0] & 1) != 0 {
        return None;
    }
    Some(format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
    ))
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim().to_owned())
}

pub fn parse_serverinfo_xml(xml: &str) -> Option<ServerInfo> {
    let hostname = extract_xml_tag(xml, "hostname").unwrap_or_default();
    let uniqueid = extract_xml_tag(xml, "uniqueid").unwrap_or_default();
    if hostname.is_empty() && uniqueid.is_empty() {
        return None;
    }
    Some(ServerInfo {
        hostname,
        uniqueid,
        https_port: extract_xml_tag(xml, "HttpsPort").and_then(|s| s.parse().ok()),
        external_port: extract_xml_tag(xml, "ExternalPort").and_then(|s| s.parse().ok()),
        companion_port: extract_xml_tag(xml, "PiuLinkCompanionPort").and_then(|s| s.parse().ok()),
        device_access: extract_xml_tag(xml, "PiuLinkDeviceAccess"),
        mac: extract_xml_tag(xml, "mac").and_then(|m| normalize_mac_address(&m)),
    })
}

fn fetch_serverinfo(ip: IpAddr, port: u16) -> Option<ServerInfo> {
    let addr = SocketAddr::new(ip, port);
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(700)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    let host_hdr = match ip {
        IpAddr::V4(v4) => format!("{v4}:{port}"),
        IpAddr::V6(v6) => format!("[{v6}]:{port}"),
    };
    let req = format!(
        "GET /serverinfo HTTP/1.1\r\nHost: {host_hdr}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).ok()?;
    let mut buf = Vec::with_capacity(8192);
    let _ = stream.take(16384).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or(&text);
    parse_serverinfo_xml(body)
}

fn run_dns_sd_bounded(args: &[&str], budget: Duration) -> String {
    let Ok(mut child) = Command::new("dns-sd")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return String::new();
    };
    thread::sleep(budget);
    let _ = child.kill();
    let mut out = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    let _ = child.wait();
    out
}

pub fn local_host_uniqueid() -> Option<String> {
    let raw = fs::read_to_string(host_profile_dir().join("state.json")).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("root")
        .and_then(|r| r.get("uniqueid"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn local_all_interface_ips() -> BTreeSet<IpAddr> {
    let mut ips = BTreeSet::new();
    for v4 in local_rfc1918_ipv4s() {
        ips.insert(IpAddr::V4(v4));
    }
    if let Ok(out) = Command::new("/sbin/ifconfig").output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("inet ") {
                if let Some(tok) = rest.split_whitespace().next() {
                    if let Ok(ip) = tok.parse::<IpAddr>() {
                        ips.insert(ip);
                    }
                }
            } else if let Some(rest) = t.strip_prefix("inet6 ") {
                if let Some(tok) = rest.split_whitespace().next() {
                    let clean = tok.split('%').next().unwrap_or(tok);
                    if let Ok(ip) = clean.parse::<IpAddr>() {
                        ips.insert(ip);
                    }
                }
            }
        }
    }
    ips
}

pub fn extract_host_from_target(raw_target: &str) -> &str {
    let trimmed = raw_target.trim();
    if trimmed.starts_with('[') {
        trimmed
            .split(']')
            .next()
            .unwrap_or(trimmed)
            .trim_start_matches('[')
    } else if trimmed.matches(':').count() == 1 {
        trimmed.rsplit_once(':').map(|(h, _)| h).unwrap_or(trimmed)
    } else {
        trimmed
    }
}

pub fn format_host_port(host: &str, port: u16) -> String {
    let bare = host.trim().trim_matches(['[', ']']);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

pub fn is_self_host_address(raw_target: &str) -> bool {
    let trimmed = raw_target.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
    {
        return false;
    }
    let host_part = extract_host_from_target(trimmed);
    let host_no_zone = host_part.split('%').next().unwrap_or(host_part);
    if host_no_zone.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let Ok(ip) = host_no_zone.parse::<IpAddr>() else {
        return false;
    };
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    local_all_interface_ips().contains(&ip)
}

pub fn discover_lan_hosts() -> Vec<DiscoveredHost> {
    let self_ips = local_all_interface_ips();
    let self_uid = local_host_uniqueid();
    let browse_out = run_dns_sd_bounded(&["-B", "_nvstream._tcp", "local."], Duration::from_millis(700));
    let mut instances = BTreeSet::new();
    for line in browse_out.lines() {
        // Format: Timestamp A/R Flags if Domain ServiceType InstanceName
        if let Some(idx) = line.find("_nvstream._tcp.") {
            let name = line[idx + "_nvstream._tcp.".len()..].trim();
            if !name.is_empty() && line.contains(" Add ") {
                instances.insert(name.to_owned());
            }
        }
    }

    let mut seen_addrs = BTreeSet::new();
    let mut seen_uids = BTreeSet::new();
    let mut discovered = Vec::new();
    for instance in instances.into_iter().take(16) {
        let lookup_out = run_dns_sd_bounded(
            &["-L", &instance, "_nvstream._tcp", "local."],
            Duration::from_millis(450),
        );
        for line in lookup_out.lines() {
            if let Some(pos) = line.find("can be reached at ") {
                let rest = &line[pos + "can be reached at ".len()..];
                let host_port = rest.split_whitespace().next().unwrap_or("");
                if let Some((host, port_str)) = host_port.rsplit_once(':') {
                    let Ok(port) = port_str.parse::<u16>() else {
                        continue;
                    };
                    let host_clean = host.trim_end_matches('.');
                    if let Ok(addrs) = (host_clean, port).to_socket_addrs() {
                        // Prefer IPv4 first
                        let mut sorted: Vec<SocketAddr> = addrs.collect();
                        sorted.sort_by_key(|a| if a.is_ipv4() { 0 } else { 1 });
                        for sa in sorted {
                            if sa.ip().is_loopback()
                                || self_ips.contains(&sa.ip())
                                || matches!(sa.ip(), IpAddr::V4(v4) if is_clash_tun_ipv4(v4))
                            {
                                continue;
                            }
                            let ep = match sa.ip() {
                                IpAddr::V4(v4) => format!("{v4}:{port}"),
                                IpAddr::V6(v6) => format!("[{v6}]:{port}"),
                            };
                            if !seen_addrs.insert(ep.clone()) {
                                continue;
                            }
                            if let Some(info) = fetch_serverinfo(sa.ip(), port) {
                                if self_uid
                                    .as_deref()
                                    .is_some_and(|uid| !uid.is_empty() && uid.eq_ignore_ascii_case(&info.uniqueid))
                                {
                                    break;
                                }
                                if !info.uniqueid.is_empty() && !seen_uids.insert(info.uniqueid.to_ascii_lowercase()) {
                                    break;
                                }
                                let name = if info.hostname.is_empty() {
                                    instance.clone()
                                } else {
                                    info.hostname
                                };
                                discovered.push(DiscoveredHost {
                                    name,
                                    address: ep,
                                });
                                break;
                            }
                        }
                    }
                }
            }
        }
    }
    discovered
}

// --- hosts.json Persistence ---

pub fn load_hosts_json(state: &mut AppleAppState) {
    let path = hosts_json_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&raw) else {
        return;
    };

    let mut devices = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let id = obj.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
        let host_name = obj.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
        let address = obj.get("address").and_then(Value::as_str).unwrap_or("").to_owned();
        if id.is_empty() || host_name.is_empty() || address.is_empty() {
            continue;
        }
        let remark = obj.get("remark").and_then(Value::as_str).unwrap_or("").to_owned();
        let display_name = if remark.is_empty() { host_name.clone() } else { remark.clone() };
        let invite_link = obj.get("inviteLink").and_then(Value::as_str).map(str::to_owned);
        let mac_address = obj.get("macAddress").and_then(Value::as_str).map(str::to_owned);
        let favorite = obj
            .get("isFavorite")
            .or_else(|| obj.get("favorite"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let auth_req = obj
            .get("appAuthorizationRequired")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let paired = obj
            .get("accessHostKey")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        let preferred_route_id = obj
            .get("preferredRouteId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let apps = obj
            .get("recentApplications")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_else(|| vec!["Desktop".into()]);
        let history: Vec<String> = obj
            .get("connectionHistory")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|h| h.get("address").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();

        devices.push(DeviceEntry {
            id,
            name: display_name,
            host_name,
            remark,
            address: address.clone(),
            favorite,
            paired,
            recent: !history.is_empty(),
            authorization_required: auth_req,
            invite: invite_link.is_some(),
            can_disconnect_p2p: false,
            mac_address,
            invite_link,
            access_marker: false,
            preferred_route_id,
            routes: vec![RouteEntry {
                id: "direct".into(),
                label: "直连".into(),
                address,
                detail: "保存的地址".into(),
                active: true,
                invite: false,
                use_p2p: false,
            }],
            history,
            apps,
        });
    }

    if !devices.is_empty() {
        state.selected_device_id = Some(devices[0].id.clone());
        state.devices = devices;
    }
}

pub fn save_hosts_json(devices: &[DeviceEntry], stream: &StreamSettingsState) {
    let path = hosts_json_path();
    let Some(parent) = path.parent() else {
        return;
    };
    let _ = fs::create_dir_all(parent);

    let existing_by_id: BTreeMap<String, Map<String, Value>> = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_array().cloned())
        .map(|arr| {
            arr.into_iter()
                .filter_map(|v| {
                    let obj = v.as_object()?.clone();
                    let id = obj.get("id")?.as_str()?.to_owned();
                    Some((id, obj))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut out_arr = Vec::with_capacity(devices.len());
    for dev in devices {
        let mut obj = existing_by_id.get(&dev.id).cloned().unwrap_or_default();
        obj.insert("id".into(), json!(dev.id));
        obj.insert(
            "name".into(),
            json!(if dev.host_name.is_empty() { &dev.name } else { &dev.host_name }),
        );
        obj.insert("address".into(), json!(dev.address));
        obj.insert(
            "remark".into(),
            if dev.remark.is_empty() { Value::Null } else { json!(dev.remark) },
        );
        obj.insert(
            "macAddress".into(),
            dev.mac_address.as_ref().map(|s| json!(s)).unwrap_or(Value::Null),
        );
        obj.insert(
            "inviteLink".into(),
            dev.invite_link.as_ref().map(|s| json!(s)).unwrap_or(Value::Null),
        );
        obj.insert("isFavorite".into(), json!(dev.favorite));
        obj.insert("appAuthorizationRequired".into(), json!(dev.authorization_required));
        obj.insert("recentApplications".into(), json!(dev.apps));
        if !stream.display_id.is_empty() {
            obj.insert("displayId".into(), json!(stream.display_id));
        }
        obj.insert(
            "streamSettings".into(),
            json!({
                "resolution": stream.resolution,
                "framesPerSecond": stream.fps.parse::<u32>().unwrap_or(60),
                "bitrateKbps": stream.bitrate,
                "displayMode": stream.display_mode,
                "videoCodec": stream.codec,
                "enableHdr": stream.hdr,
                "desktopMouseMode": stream.desktop_mouse,
                "gatherWindows": stream.gather_windows,
                "autoBitrate": stream.bitrate_mode != "manual",
                "contentAdaptive": stream.content_adaptive,
                "showPerformanceOverlay": false,
                "enableVsync": stream.vsync,
                "framePacing": stream.frame_pacing,
                "audioConfiguration": stream.audio_mode,
                "multiController": stream.multiple_gamepads,
                "playAudioOnHost": stream.audio_on_host,
                "muteOnFocusLoss": stream.mute_on_blur,
                "backgroundGamepad": stream.background_gamepad,
                "swapGamepadFaceButtons": stream.swap_gamepad_face_buttons,
                "enableYuv444": stream.yuv444,
                "captureSystemKeys": stream.capture_system_keys,
                "colorRange": stream.color_range,
                "gamepadDeadzonePercent": stream.gamepad_deadzone_percent,
                "displayScalePercent": stream.display_scale_percent,
                "shareClipboard": stream.share_clipboard,
                "autoBitratePreference": stream.bitrate_mode,
                "holdQualityOnLoss": stream.hold_quality_on_loss,
                "hostGamepad": stream.host_gamepad,
                "hostMicrophone": stream.host_microphone,
                "macSharedRustReceiver": stream.shared_rust,
            }),
        );
        out_arr.push(Value::Object(obj));
    }

    if let Ok(serialized) = serde_json::to_string_pretty(&Value::Array(out_arr)) {
        let tmp = parent.join(format!(".hosts.{}.tmp", Uuid::new_v4().simple()));
        if fs::write(&tmp, serialized).is_ok() {
            let _ = fs::rename(&tmp, &path);
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

fn awdl_flag_path() -> PathBuf {
    host_profile_dir().join("awdl_suppress.flag")
}

fn awdl_sudoers_ready() -> bool {
    if !Path::new("/etc/sudoers.d/piulink-awdl").exists() {
        return false;
    }
    Command::new("/usr/bin/sudo")
        .args(["-n", "-l", "/sbin/ifconfig", "awdl0", "down"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn authorize_awdl_sudoers() -> Result<(), String> {
    let user_out = Command::new("/usr/bin/whoami")
        .output()
        .map_err(|e| format!("无法获取当前用户名：{e}"))?;
    let user = String::from_utf8_lossy(&user_out.stdout).trim().to_owned();
    if user.is_empty()
        || !user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err("当前用户名包含不支持的字符，无法自动配置 AWDL 权限。".into());
    }
    let script = format!(
        "do shell script \"printf '{user} ALL=(root) NOPASSWD: /sbin/ifconfig awdl0 down, /sbin/ifconfig awdl0 up\\\\n' > /etc/sudoers.d/piulink-awdl && chmod 440 /etc/sudoers.d/piulink-awdl && (visudo -cf /etc/sudoers.d/piulink-awdl || (rm -f /etc/sudoers.d/piulink-awdl && exit 1))\" with administrator privileges"
    );
    let out = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("拉起管理员授权弹窗失败：{e}"))?;
    if !out.status.success() {
        return Err("未完成管理员授权，无法开启 Wi-Fi 低抖动模式。".into());
    }
    Ok(())
}

fn start_awdl_keep_down(flag: &Arc<AtomicBool>) {
    if flag.swap(true, Ordering::AcqRel) {
        return;
    }
    let keep = Arc::clone(flag);
    thread::spawn(move || {
        // macOS airportd/sharingd automatically brings awdl0 back UP within ~1s after
        // a single `ifconfig awdl0 down`; keep enforcing it while streaming is active.
        let mut first = true;
        while keep.load(Ordering::Acquire) {
            let status = Command::new("/usr/bin/sudo")
                .args(["-n", "/sbin/ifconfig", "awdl0", "down"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if first {
                first = false;
                append_disk_log("host.log", &format!("[awdl] keep-down active -> {status:?}"));
                if !status.is_ok_and(|s| s.success()) {
                    keep.store(false, Ordering::Release);
                    break;
                }
            }
            for _ in 0..8 {
                if !keep.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    });
}

fn spawn_awdl_toggle(up: bool) {
    let action = if up { "up" } else { "down" };
    thread::spawn(move || {
        let status = Command::new("/usr/bin/sudo")
            .args(["-n", "/sbin/ifconfig", "awdl0", action])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        append_disk_log(
            "host.log",
            &format!("[awdl] ifconfig awdl0 {action} -> {status:?}"),
        );
    });
}

fn cert_fp_matches(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && a.eq_ignore_ascii_case(b)
}

fn cert_fps_conflict(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && !a.eq_ignore_ascii_case(b)
}

fn apply_access_reply_json(json_str: &str, state: &mut AppleAppState) -> Result<(), String> {
    let reply: AccessReplyJson =
        serde_json::from_str(json_str).map_err(|e| format!("解析设备授权响应失败：{e}"))?;
    if !reply.ok {
        return Err(reply.error.unwrap_or_else(|| "主机未接受设备授权操作。".into()));
    }
    let Some(settings) = reply.settings else {
        return Ok(());
    };
    state.host_settings.password_enabled = settings.enabled;
    state.host_settings.has_password = settings.has_password;
    state.host_settings.password_hash_set = settings.has_password;
    state.host_settings.fingerprint = settings.host_fingerprint;

    let mut merged: Vec<AuthorizedDevice> = state
        .host_settings
        .authorized_devices
        .iter()
        .filter(|d| !d.paired_id.is_empty())
        .cloned()
        .map(|mut d| {
            d.trusted = false;
            d.kind = "paired".into();
            d.id = d.paired_id.clone();
            d.key = format!("paired:{}", d.paired_id);
            if !d.cert_fingerprint.is_empty() {
                d.fingerprint = d.cert_fingerprint.clone();
            }
            d
        })
        .collect();

    for td in settings.trusted_devices {
        if let Some(existing) = merged.iter_mut().find(|d| {
            cert_fp_matches(&d.fingerprint, &td.fingerprint)
                || cert_fp_matches(&d.cert_fingerprint, &td.cert_fingerprint)
                || cert_fp_matches(&d.fingerprint, &td.cert_fingerprint)
                || (!d.name.is_empty()
                    && d.name == td.name
                    && !cert_fps_conflict(&d.cert_fingerprint, &td.cert_fingerprint))
        }) {
            existing.trusted = true;
            existing.fingerprint = td.fingerprint;
            if !td.cert_fingerprint.is_empty() {
                existing.cert_fingerprint = td.cert_fingerprint;
            }
            if !td.name.is_empty() {
                existing.name = td.name;
            }
        } else {
            merged.push(AuthorizedDevice {
                id: td.fingerprint.clone(),
                key: format!("trusted:{}", td.fingerprint),
                kind: "trusted".into(),
                paired_id: String::new(),
                fingerprint: td.fingerprint,
                cert_fingerprint: td.cert_fingerprint,
                name: td.name,
                enabled: true,
                trusted: true,
            });
        }
    }
    state.host_settings.authorized_devices = merged;
    Ok(())
}

fn apply_device_reply_json(json_str: &str, state: &mut AppleAppState) {
    let Ok(reply) = serde_json::from_str::<DeviceReplyJson>(json_str) else {
        return;
    };
    if !reply.ok {
        return;
    }
    let live_ids: std::collections::HashSet<&str> =
        reply.devices.iter().map(|d| d.id.as_str()).collect();
    state.host_settings.authorized_devices.retain_mut(|d| {
        if !d.paired_id.is_empty() && !live_ids.contains(d.paired_id.as_str()) {
            if d.trusted {
                d.paired_id.clear();
                d.kind = "trusted".into();
                d.id = d.fingerprint.clone();
                d.key = format!("trusted:{}", d.fingerprint);
                true
            } else {
                false
            }
        } else {
            true
        }
    });

    for dev in reply.devices {
        if let Some(existing) = state
            .host_settings
            .authorized_devices
            .iter_mut()
            .find(|d| {
                d.id == dev.id
                    || d.paired_id == dev.id
                    || cert_fp_matches(&d.cert_fingerprint, &dev.fingerprint)
                    || cert_fp_matches(&d.fingerprint, &dev.fingerprint)
                    || (!d.name.is_empty()
                        && d.name == dev.name
                        && !cert_fps_conflict(&d.cert_fingerprint, &dev.fingerprint))
            })
        {
            existing.paired_id = dev.id;
            existing.enabled = dev.enabled;
            if !dev.fingerprint.is_empty() {
                existing.cert_fingerprint = dev.fingerprint.clone();
            }
            if existing.fingerprint.is_empty() && !dev.fingerprint.is_empty() {
                existing.fingerprint = dev.fingerprint;
            }
            if existing.name.is_empty() && !dev.name.is_empty() {
                existing.name = dev.name;
            }
        } else {
            state.host_settings.authorized_devices.push(AuthorizedDevice {
                id: dev.id.clone(),
                key: format!("paired:{}", dev.id),
                kind: "paired".into(),
                paired_id: dev.id,
                fingerprint: dev.fingerprint.clone(),
                cert_fingerprint: dev.fingerprint,
                name: dev.name,
                enabled: dev.enabled,
                trusted: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trusted_and_paired_same_phone_merges_without_duplicates_across_refreshes() {
        let mut state = AppleAppState::new(false);
        let access_json = serde_json::json!({
            "ok": true,
            "settings": {
                "enabled": true,
                "hasPassword": true,
                "hostFingerprint": "HOSTFP",
                "trustedDevices": [
                    {
                        "fingerprint": "B0225B8C55C70143B65BEEE1FDBD15449DF698DAC1A2BB6F65BD962E805E6AE9",
                        "certFingerprint": "2411944F51B84277A6EAD85DF6D7BDD28FD5DEE27484406C53913F78E5DF11A2",
                        "name": "25113PN0EC"
                    }
                ]
            }
        })
        .to_string();
        let devices_json = serde_json::json!({
            "ok": true,
            "devices": [
                {
                    "id": "6183bffa-2087-49b6-ad42-4e87283cb400",
                    "name": "25113PN0EC",
                    "enabled": true,
                    "fingerprint": "2411944F51B84277A6EAD85DF6D7BDD28FD5DEE27484406C53913F78E5DF11A2"
                }
            ]
        })
        .to_string();

        for _ in 0..4 {
            apply_access_reply_json(&access_json, &mut state).unwrap();
            apply_device_reply_json(&devices_json, &mut state);
            assert_eq!(state.host_settings.authorized_devices.len(), 1);
            let dev = &state.host_settings.authorized_devices[0];
            assert_eq!(dev.name, "25113PN0EC");
            assert!(dev.trusted);
            assert_eq!(dev.paired_id, "6183bffa-2087-49b6-ad42-4e87283cb400");
            assert_eq!(
                dev.fingerprint,
                "B0225B8C55C70143B65BEEE1FDBD15449DF698DAC1A2BB6F65BD962E805E6AE9"
            );
            assert_eq!(
                dev.cert_fingerprint,
                "2411944F51B84277A6EAD85DF6D7BDD28FD5DEE27484406C53913F78E5DF11A2"
            );
        }
    }
}
