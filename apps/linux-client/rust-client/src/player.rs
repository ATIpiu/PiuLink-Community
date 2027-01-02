//! Multi-window `piulink-linux-player` launcher & session manager.
//!
//! Conforms to the `piulink-linux-player` stdin JSON & CLI contract (#7, #10).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(unix)]
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use zeroize::Zeroize;

const STDERR_TAIL_CAP: usize = 64;

#[cfg(unix)]
static IPC_SOCKET_SEQ: AtomicU64 = AtomicU64::new(1);

fn default_true() -> bool {
    true
}

fn default_resolution_mode() -> String {
    "fixed".to_string()
}

fn default_frame_pacing() -> String {
    "balanced".to_string()
}

fn default_color_range() -> String {
    "auto".to_string()
}

fn default_cursor_scale_percent() -> u16 {
    100
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerLaunchConfig {
    pub endpoint: String,
    pub peer_address: String,
    pub rtsp_url: String,
    pub ri_key: [u8; 16],
    pub ri_key_id: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default = "default_resolution_mode")]
    pub resolution_mode: String,
    pub fps: u16,
    pub codec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_codec_modes: Option<u32>,
    pub bitrate_kbps: u32,
    pub audio_channels: u8,
    #[serde(default = "default_frame_pacing")]
    pub frame_pacing: String,
    #[serde(default)]
    pub play_audio_on_host: bool,
    #[serde(default = "default_true")]
    pub optimize_game_settings: bool,
    #[serde(default = "default_true")]
    pub stretch_video: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferred_display_id: Option<String>,
    #[serde(default = "default_true")]
    pub smart_super_screen: bool,
    #[serde(default)]
    pub privacy_screen: bool,
    #[serde(default)]
    pub lock_on_disconnect: bool,
    #[serde(default = "default_true")]
    pub capture_system_keys: bool,
    pub display_mode: String,
    pub desktop_mouse_mode: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub hdr: bool,
    #[serde(default = "default_color_range")]
    pub color_range: String,
    pub show_performance_overlay: bool,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_map: Option<String>,
    #[serde(default = "default_cursor_scale_percent")]
    pub cursor_scale_percent: u16,
}

impl Drop for PlayerLaunchConfig {
    fn drop(&mut self) {
        self.ri_key.zeroize();
        self.ri_key_id.zeroize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveStreamSession {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_uuid: Option<String>,
    pub pid: u32,
    pub endpoint: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fps: u16,
    pub codec: String,
    #[serde(default)]
    pub bitrate_kbps: u32,
    #[serde(default)]
    pub has_bitrate_override: bool,
    #[serde(default)]
    pub privacy_screen: bool,
    #[serde(default)]
    pub lock_on_disconnect: bool,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipc_socket: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<serde_json::Value>,
    #[serde(default)]
    pub should_reconnect: bool,
}

struct ManagedChild {
    meta: ActiveStreamSession,
    child: Child,
    stderr_tail: Arc<Mutex<Vec<String>>>,
    telemetry: Arc<Mutex<Option<serde_json::Value>>>,
    ipc_socket_path: Option<PathBuf>,
    ipc_accept_cancel: Arc<AtomicBool>,
    #[cfg(unix)]
    ipc_stream: Arc<Mutex<Option<std::os::unix::net::UnixStream>>>,
}

/// Dropped-file payload received from `piulink-linux-player` over the session Unix IPC socket.
#[derive(Debug, Clone, PartialEq)]
pub struct DroppedFilesIpcEvent {
    pub session_id: String,
    pub host_uuid: Option<String>,
    pub endpoint: String,
    pub paths: Vec<String>,
    pub drop_nx: f32,
    pub drop_ny: f32,
}

/// Runtime display switch request emitted by `piulink-linux-player` over the session Unix IPC socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectDisplayIpcEvent {
    pub session_id: String,
    pub prepared_request_id: Option<String>,
    pub host_uuid: Option<String>,
    pub endpoint: String,
    pub display_index: i32,
}

pub type DropEventHandler = Arc<dyn Fn(DroppedFilesIpcEvent) + Send + Sync>;
pub type DisplaySelectHandler = Arc<dyn Fn(SelectDisplayIpcEvent) + Send + Sync>;

/// Parses a `sendDroppedFiles` JSON message emitted by `piulink-linux-player`.
pub fn parse_dropped_files_ipc(val: &serde_json::Value) -> Option<(Vec<String>, f32, f32)> {
    let payload = val.get("sendDroppedFiles")?;
    let paths: Vec<String> = payload
        .get("paths")
        .and_then(|v| v.as_array())?
        .iter()
        .filter_map(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if paths.is_empty() {
        return None;
    }
    let drop_nx = payload
        .get("dropNx")
        .and_then(|v| v.as_f64())
        .map(|v| (v as f32).clamp(0.0, 1.0))
        .unwrap_or(-1.0);
    let drop_ny = payload
        .get("dropNy")
        .and_then(|v| v.as_f64())
        .map(|v| (v as f32).clamp(0.0, 1.0))
        .unwrap_or(-1.0);
    Some((paths, drop_nx, drop_ny))
}

/// Parses a `selectDisplay` JSON message emitted by `piulink-linux-player`.
pub fn parse_select_display_ipc(val: &serde_json::Value) -> Option<i32> {
    let payload = val.get("selectDisplay")?;
    payload
        .get("displayIndex")
        .and_then(|v| v.as_i64())
        .and_then(|v| i32::try_from(v).ok())
}

#[derive(Default)]
pub struct PlayerManager {
    sessions: Mutex<HashMap<String, ManagedChild>>,
    drop_handler: Mutex<Option<DropEventHandler>>,
    display_select_handler: Mutex<Option<DisplaySelectHandler>>,
}

#[cfg(unix)]
fn resolve_private_ipc_socket_dir() -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("state"))
        })
        .unwrap_or_else(|| {
            let uid = unsafe { libc::geteuid() };
            std::env::temp_dir().join(format!("piulink-runtime-{uid}"))
        });
    let dir = base.join("piulink");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    dir
}

fn remove_ipc_socket_file(path: &std::path::Path) {
    if let Err(err) = std::fs::remove_file(path) {
        if err.kind() != std::io::ErrorKind::NotFound {
            crate::append_client_log(&format!(
                "warn: failed to remove player IPC socket {}: {err}",
                path.display()
            ));
        }
    }
}

/// Locates `piulink-linux-player` in env override, sibling dir, `~/.local/bin`, `/usr/bin`, or `PATH`.
pub fn resolve_linux_player_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("PIULINK_LINUX_PLAYER_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        let sibling = exe.with_file_name("piulink-linux-player");
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let local_bin = home.join(".local/bin/piulink-linux-player");
        if local_bin.is_file() {
            return Some(local_bin);
        }
    }
    for sys in [
        "/usr/bin/piulink-linux-player",
        "/usr/local/bin/piulink-linux-player",
    ] {
        let p = PathBuf::from(sys);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("piulink-linux-player");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Attached players should receive their normal shutdown signal even when
/// the GUI process exits without running destructors.
pub(crate) fn tie_player_to_parent(cmd: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as libc::pid_t;
        // SAFETY: after fork, only perform system calls and return a raw OS error.
        unsafe {
            cmd.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                }
                Ok(())
            });
        }
    }
}

impl PlayerManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_drop_handler(&self, handler: DropEventHandler) {
        if let Ok(mut guard) = self.drop_handler.lock() {
            *guard = Some(handler);
        }
    }

    pub fn set_display_select_handler(&self, handler: DisplaySelectHandler) {
        if let Ok(mut guard) = self.display_select_handler.lock() {
            *guard = Some(handler);
        }
    }

    /// Spawns a detached `piulink-linux-player --stdin-config` window without binding an
    /// in-process Unix IPC socket (used by `launch --detach` when the CLI exits immediately).
    pub fn launch_detached(&self, config: &PlayerLaunchConfig) -> Result<ActiveStreamSession> {
        let Some(player_bin) = resolve_linux_player_binary() else {
            bail!("piulink-linux-player binary not found (install piulink-suite or set PIULINK_LINUX_PLAYER_BIN)");
        };
        let session_id = Uuid::new_v4().to_string();
        let mut payload_val =
            serde_json::to_value(config).context("serialize PlayerLaunchConfig")?;
        if let Some(obj) = payload_val.as_object_mut() {
            obj.insert(
                "sessionId".to_string(),
                serde_json::Value::String(session_id.clone()),
            );
        }
        let payload = serde_json::to_vec(&payload_val).context("encode PlayerLaunchConfig JSON")?;
        if payload.len() >= 16 * 1024 {
            bail!("PlayerLaunchConfig exceeds 16 KiB stdin limit");
        }

        let mut cmd = Command::new(&player_bin);
        cmd.arg("--stdin-config")
            .env("PIULINK_SESSION_ID", &session_id);
        let normalized_range = config.color_range.trim().to_ascii_lowercase();
        if matches!(normalized_range.as_str(), "auto" | "limited" | "full") {
            cmd.env("PIULINK_COLOR_RANGE", &normalized_range);
        }
        if let Some(spec) = config
            .key_map
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cmd.arg("--key-map").arg(spec);
        }
        cmd.arg("--cursor-scale")
            .arg(config.cursor_scale_percent.clamp(1, 200).to_string());

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("spawn {}", player_bin.display()))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&payload)?;
            stdin.write_all(b"\n")?;
            stdin.flush()?;
        }

        Ok(ActiveStreamSession {
            session_id,
            host_uuid: None,
            pid: child.id(),
            endpoint: config.endpoint.clone(),
            title: config.title.clone(),
            width: config.width,
            height: config.height,
            fps: config.fps,
            codec: config.codec.clone(),
            bitrate_kbps: config.bitrate_kbps,
            has_bitrate_override: false,
            privacy_screen: config.privacy_screen,
            lock_on_disconnect: config.lock_on_disconnect,
            running: true,
            ipc_socket: None,
            exit_code: None,
            last_error: None,
            telemetry: None,
            should_reconnect: false,
        })
    }

    /// Blocks until the specified session exits (preserving live IPC display-switch & drop-file
    /// handlers and cleaning up the `.sock` file upon exit). If `cancel_flag` is set (e.g. Ctrl+C),
    /// gracefully stops the player so the remote Host returns to `SUNSHINE_SERVER_FREE`.
    pub fn wait_for_session(
        &self,
        session_id: &str,
        cancel_flag: &AtomicBool,
    ) -> Result<Option<ActiveStreamSession>> {
        loop {
            if cancel_flag.load(Ordering::Acquire) {
                let final_snap = self.list().into_iter().find(|s| s.session_id == session_id);
                let _ = self.stop(session_id)?;
                return Ok(final_snap.map(|mut s| {
                    s.running = false;
                    s
                }));
            }
            let current = self.list().into_iter().find(|s| s.session_id == session_id);
            let Some(sess) = current else {
                return Ok(None);
            };
            if !sess.running {
                let removed = {
                    let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                    guard.remove(session_id)
                };
                if let Some(mut entry) = removed {
                    entry.ipc_accept_cancel.store(true, Ordering::Release);
                    if let Some(path) = entry.ipc_socket_path.take() {
                        remove_ipc_socket_file(&path);
                    }
                }
                return Ok(Some(sess));
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    }

    /// Spawns a new `piulink-linux-player --stdin-config` window and passes `config` over stdin.
    pub fn launch(&self, config: &PlayerLaunchConfig) -> Result<ActiveStreamSession> {
        self.launch_for_host(config, None)
    }

    /// Spawns a new `piulink-linux-player --stdin-config --ipc-socket <path>` window and binds a
    /// per-session Unix domain socket for real-time control commands.
    pub fn launch_for_host(
        &self,
        config: &PlayerLaunchConfig,
        host_uuid: Option<String>,
    ) -> Result<ActiveStreamSession> {
        self.launch_for_prepared_host(config, host_uuid, None)
    }

    pub(crate) fn launch_for_prepared_host(
        &self,
        config: &PlayerLaunchConfig,
        host_uuid: Option<String>,
        prepared_request_id: Option<String>,
    ) -> Result<ActiveStreamSession> {
        let Some(player_bin) = resolve_linux_player_binary() else {
            bail!("piulink-linux-player binary not found (install piulink-suite or set PIULINK_LINUX_PLAYER_BIN)");
        };
        let session_id = Uuid::new_v4().to_string();
        let mut payload_val = serde_json::to_value(config).context("serialize PlayerLaunchConfig")?;
        if let Some(obj) = payload_val.as_object_mut() {
            obj.insert(
                "sessionId".to_string(),
                serde_json::Value::String(session_id.clone()),
            );
        }
        let payload = serde_json::to_vec(&payload_val).context("encode PlayerLaunchConfig JSON")?;
        if payload.len() >= 16 * 1024 {
            bail!("PlayerLaunchConfig exceeds 16 KiB stdin limit");
        }

        let mut cmd = Command::new(&player_bin);
        tie_player_to_parent(&mut cmd);
        cmd.arg("--stdin-config")
            .env("PIULINK_SESSION_ID", &session_id);
        let normalized_range = config.color_range.trim().to_ascii_lowercase();
        if matches!(normalized_range.as_str(), "auto" | "limited" | "full") {
            cmd.env("PIULINK_COLOR_RANGE", &normalized_range);
        }
        if let Some(spec) = config
            .key_map
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            cmd.arg("--key-map").arg(spec);
        }
        cmd.arg("--cursor-scale")
            .arg(config.cursor_scale_percent.clamp(1, 200).to_string());

        let stderr_tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let telemetry_slot: Arc<Mutex<Option<serde_json::Value>>> = Arc::new(Mutex::new(None));
        let ipc_accept_cancel = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        let (ipc_socket_path, ipc_stream) = {
            use std::os::unix::fs::PermissionsExt;
            let ts = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let seq = IPC_SOCKET_SEQ.fetch_add(1, Ordering::Relaxed);
            let sock_dir = resolve_private_ipc_socket_dir();
            let sock_path = sock_dir.join(format!(
                "piulink-player-{}-{ts}-{seq}.sock",
                std::process::id()
            ));
            remove_ipc_socket_file(&sock_path);
            let stream_slot: Arc<Mutex<Option<std::os::unix::net::UnixStream>>> =
                Arc::new(Mutex::new(None));
            match std::os::unix::net::UnixListener::bind(&sock_path) {
                Ok(listener) => {
                    if let Err(err) =
                        std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600))
                    {
                        crate::append_client_log(&format!(
                            "warn: chmod 0600 failed for IPC socket {}: {err}",
                            sock_path.display()
                        ));
                    }
                    let _ = listener.set_nonblocking(true);
                    cmd.arg("--ipc-socket").arg(&sock_path);
                    let slot_ref = Arc::clone(&stream_slot);
                    let tel_ref = Arc::clone(&telemetry_slot);
                    let err_ref = Arc::clone(&stderr_tail);
                    let cancel_ref = Arc::clone(&ipc_accept_cancel);
                    let drop_cb = self
                        .drop_handler
                        .lock()
                        .ok()
                        .and_then(|g| g.clone());
                    let display_cb = self
                        .display_select_handler
                        .lock()
                        .ok()
                        .and_then(|g| g.clone());
                    let sid_ipc = session_id.clone();
                    let drop_host_uuid = host_uuid.clone();
                    let drop_endpoint = config.endpoint.clone();
                    std::thread::spawn(move || {
                        let accept_deadline =
                            std::time::Instant::now() + Duration::from_secs(15);
                        let accepted_stream = loop {
                            if cancel_ref.load(Ordering::Acquire)
                                || std::time::Instant::now() >= accept_deadline
                            {
                                return;
                            }
                            match listener.accept() {
                                Ok((stream, _)) => break Some(stream),
                                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                                    std::thread::sleep(Duration::from_millis(25));
                                }
                                Err(err) => {
                                    crate::append_client_log(&format!(
                                        "player-ipc[{sid_ipc}] accept failed: {err}"
                                    ));
                                    break None;
                                }
                            }
                        };
                        drop(listener);
                        let Some(stream) = accepted_stream else {
                            return;
                        };
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        if let Ok(reader_stream) = stream.try_clone() {
                            std::thread::spawn(move || {
                                let reader = BufReader::new(reader_stream);
                                for line in reader.lines().map_while(Result::ok) {
                                    let trimmed = line.trim();
                                    if trimmed.is_empty() {
                                        continue;
                                    }
                                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                                        if let Some((paths, drop_nx, drop_ny)) =
                                            parse_dropped_files_ipc(&val)
                                        {
                                            if let Some(ref handler) = drop_cb {
                                                let h = Arc::clone(handler);
                                                let ev = DroppedFilesIpcEvent {
                                                    session_id: sid_ipc.clone(),
                                                    host_uuid: drop_host_uuid.clone(),
                                                    endpoint: drop_endpoint.clone(),
                                                    paths,
                                                    drop_nx,
                                                    drop_ny,
                                                };
                                                std::thread::spawn(move || h(ev));
                                            }
                                            continue;
                                        }
                                        if let Some(display_index) = parse_select_display_ipc(&val) {
                                            if let Some(ref handler) = display_cb {
                                                let h = Arc::clone(handler);
                                                let ev = SelectDisplayIpcEvent {
                                                    session_id: sid_ipc.clone(),
                                                    prepared_request_id: prepared_request_id.clone(),
                                                    host_uuid: drop_host_uuid.clone(),
                                                    endpoint: drop_endpoint.clone(),
                                                    display_index,
                                                };
                                                std::thread::spawn(move || h(ev));
                                            }
                                            continue;
                                        }
                                        if let Some(err_msg) = val.get("error").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                                            let sanitized: String = err_msg.chars().take(240).collect();
                                            crate::append_client_log(&format!(
                                                "player-ipc[{sid_ipc}] error={sanitized}"
                                            ));
                                            let mut buf = err_ref.lock().unwrap_or_else(|e| e.into_inner());
                                            if buf.len() >= STDERR_TAIL_CAP {
                                                buf.remove(0);
                                            }
                                            buf.push(sanitized);
                                        }
                                        if let Ok(mut guard) = tel_ref.lock() {
                                            *guard = Some(val);
                                        }
                                    }
                                }
                            });
                        }
                        if let Ok(mut guard) = slot_ref.lock() {
                            *guard = Some(stream);
                        }
                    });
                    (Some(sock_path), stream_slot)
                }
                Err(err) => {
                    eprintln!(
                        "warn: failed to bind player IPC socket {}: {err}",
                        sock_path.display()
                    );
                    (None, stream_slot)
                }
            }
        };

        #[cfg(not(unix))]
        let ipc_socket_path: Option<PathBuf> = None;

        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("spawn {}", player_bin.display()))?;

        if let Some(stderr) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            let sid_err = session_id.clone();
            let _ = std::thread::Builder::new()
                .name("pl-player-stderr".into())
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let sanitized: String = trimmed.chars().take(512).collect();
                        crate::append_client_log(&format!("player[{sid_err}] {sanitized}"));
                        let mut buf = tail_ref.lock().unwrap_or_else(|e| e.into_inner());
                        if buf.len() >= STDERR_TAIL_CAP {
                            buf.remove(0);
                        }
                        buf.push(sanitized);
                    }
                });
        }

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(&payload)?;
            stdin.write_all(b"\n")?;
            stdin.flush()?;
        }

        let meta = ActiveStreamSession {
            session_id: session_id.clone(),
            host_uuid,
            pid: child.id(),
            endpoint: config.endpoint.clone(),
            title: config.title.clone(),
            width: config.width,
            height: config.height,
            fps: config.fps,
            codec: config.codec.clone(),
            bitrate_kbps: config.bitrate_kbps,
            has_bitrate_override: false,
            privacy_screen: config.privacy_screen,
            lock_on_disconnect: config.lock_on_disconnect,
            running: true,
            ipc_socket: ipc_socket_path
                .as_ref()
                .map(|p| p.to_string_lossy().to_string()),
            exit_code: None,
            last_error: None,
            telemetry: None,
            should_reconnect: false,
        };

        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            session_id,
            ManagedChild {
                meta: meta.clone(),
                child,
                stderr_tail,
                telemetry: telemetry_slot,
                ipc_socket_path,
                ipc_accept_cancel,
                #[cfg(unix)]
                ipc_stream,
            },
        );
        Ok(meta)
    }

    /// Sends a JSON control command over the session's Unix domain IPC socket to `piulink-linux-player`.
    /// When `session_id` is `None` or empty, targets the first running session.
    pub fn send_stream_ipc_command(
        &self,
        session_id: Option<&str>,
        cmd: &serde_json::Value,
    ) -> Result<()> {
        #[cfg(not(unix))]
        {
            let _ = (session_id, cmd);
            bail!("Unix domain socket IPC is only supported on Unix platforms");
        }

        #[cfg(unix)]
        {
            let stream_slot = {
                let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                let target = match session_id.filter(|s| !s.trim().is_empty()) {
                    Some(id) => guard.get_mut(id),
                    None => guard.values_mut().find(|e| e.meta.running),
                };
                let Some(entry) = target else {
                    bail!("no active stream session found");
                };
                if entry.meta.running {
                    if let Ok(Some(status)) = entry.child.try_wait() {
                        entry.meta.running = false;
                        entry.meta.exit_code = status.code();
                        bail!("target stream session has already exited");
                    }
                } else {
                    bail!("target stream session is not running");
                }
                Arc::clone(&entry.ipc_stream)
            };

            let mut line = serde_json::to_vec(cmd).context("serialize stream IPC command")?;
            line.push(b'\n');

            // Wait briefly if player just started and is connecting to the Unix socket
            for attempt in 0..10 {
                let mut guard = stream_slot.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(ref mut stream) = *guard {
                    stream
                        .write_all(&line)
                        .context("write stream IPC command to player")?;
                    stream.flush().ok();
                    return Ok(());
                }
                drop(guard);
                if attempt < 9 {
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            bail!("player IPC socket not connected yet");
        }
    }

    /// Updates cached live control fields (bitrate / privacy screen / lock-on-disconnect) on a
    /// tracked session after a live IPC command succeeds so `stream/sessions` reflects the active
    /// session's current state immediately.
    pub fn update_session_control_state(
        &self,
        session_id: &str,
        bitrate_kbps: Option<u32>,
        privacy_screen: Option<bool>,
        lock_on_disconnect: Option<bool>,
    ) {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(session_id) {
            if let Some(kbps) = bitrate_kbps {
                entry.meta.bitrate_kbps = kbps;
            }
            if let Some(enabled) = privacy_screen {
                entry.meta.privacy_screen = enabled;
            }
            if let Some(enabled) = lock_on_disconnect {
                entry.meta.lock_on_disconnect = enabled;
            }
        }
    }

    pub fn list(&self) -> Vec<ActiveStreamSession> {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::with_capacity(guard.len());
        for entry in guard.values_mut() {
            if entry.meta.running {
                if let Ok(Some(status)) = entry.child.try_wait() {
                    entry.meta.running = false;
                    entry.meta.exit_code = status.code();
                    entry.meta.should_reconnect = status.code() == Some(10);
                    let tail = entry.stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
                    if !tail.is_empty() {
                        let start = tail.len().saturating_sub(12);
                        entry.meta.last_error = Some(tail[start..].join(" | "));
                    } else if !status.success() {
                        entry.meta.last_error = Some(format!(
                            "player exited with status {}",
                            status
                                .code()
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| "unknown".to_string())
                        ));
                    }
                }
            }
            if let Ok(guard) = entry.telemetry.lock() {
                entry.meta.telemetry = guard.clone();
            }
            out.push(entry.meta.clone());
        }
        out
    }

    fn stop_entry_gracefully(mut entry: ManagedChild) {
        entry.ipc_accept_cancel.store(true, Ordering::Release);
        // 1. Send IPC `{"command":"stop"}` first and allow a grace window for the player to run
        //    `session::stop_connection()` (RTSP/ENet teardown) so the Host returns to FREE cleanly.
        let mut sent_ipc_stop = false;
        #[cfg(unix)]
        if let Ok(mut guard) = entry.ipc_stream.lock() {
            if let Some(ref mut stream) = *guard {
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(200)));
                if stream.write_all(b"{\"command\":\"stop\"}\n").is_ok() {
                    let _ = stream.flush();
                    sent_ipc_stop = true;
                }
            }
        }
        if sent_ipc_stop {
            let ipc_deadline =
                std::time::Instant::now() + std::time::Duration::from_millis(1800);
            while std::time::Instant::now() < ipc_deadline {
                if let Ok(Some(_)) = entry.child.try_wait() {
                    if let Some(path) = entry.ipc_socket_path.take() {
                        remove_ipc_socket_file(&path);
                    }
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }

        // 2. Fallback to SIGTERM (which linux-player also handles gracefully) if IPC was not
        //    connected yet or did not exit within the IPC grace window.
        #[cfg(unix)]
        {
            let pid = entry.child.id() as libc::pid_t;
            if pid > 0 {
                unsafe {
                    let _ = libc::kill(pid, libc::SIGTERM);
                }
            }
        }
        let term_deadline = std::time::Instant::now() + std::time::Duration::from_millis(1200);
        while std::time::Instant::now() < term_deadline {
            if let Ok(Some(_)) = entry.child.try_wait() {
                if let Some(path) = entry.ipc_socket_path.take() {
                    remove_ipc_socket_file(&path);
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }

        // 3. Final hard kill only if the process remained unresponsive past both grace windows.
        let _ = entry.child.kill();
        let _ = entry.child.wait();
        if let Some(path) = entry.ipc_socket_path.take() {
            remove_ipc_socket_file(&path);
        }
    }

    pub fn stop(&self, session_id: &str) -> Result<bool> {
        let removed = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.remove(session_id)
        };
        let Some(entry) = removed else {
            return Ok(false);
        };
        // Reap outside the lock: wait() can block (D-state child) and would
        // otherwise stall every other sessions-lock user.
        Self::stop_entry_gracefully(entry);
        Ok(true)
    }

    pub fn stop_all(&self) {
        let drained: Vec<_> = {
            let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            guard.drain().collect()
        };
        for (_, entry) in drained {
            Self::stop_entry_gracefully(entry);
        }
    }
}

impl Drop for PlayerManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}

#[cfg(test)]
mod drop_ipc_tests {
    use super::*;

    #[test]
    fn parses_send_dropped_files_ipc_payload() {
        let val = serde_json::json!({
            "protocolVersion": 1,
            "sendDroppedFiles": {
                "paths": ["/home/user/demo.txt", "  ", "/home/user/pic.png"],
                "dropNx": 0.3,
                "dropNy": 1.5
            }
        });
        let (paths, nx, ny) = parse_dropped_files_ipc(&val).expect("parsed drop payload");
        assert_eq!(paths, vec!["/home/user/demo.txt", "/home/user/pic.png"]);
        assert!((nx - 0.3).abs() < 1e-5);
        assert!((ny - 1.0).abs() < 1e-5);

        let empty = serde_json::json!({
            "protocolVersion": 1,
            "sendDroppedFiles": { "paths": [] }
        });
        assert!(parse_dropped_files_ipc(&empty).is_none());
    }
}
