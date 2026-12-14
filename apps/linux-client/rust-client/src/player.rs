//! Multi-window `piulink-linux-player` launcher & session manager.
//!
//! Conforms to the `piulink-linux-player` stdin JSON & CLI contract (#7, #10).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use uuid::Uuid;
use zeroize::Zeroize;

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
    pub fps: u16,
    pub codec: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_codec_modes: Option<u32>,
    pub bitrate_kbps: u32,
    pub audio_channels: u8,
    pub display_mode: String,
    pub desktop_mouse_mode: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    pub hdr: bool,
    pub show_performance_overlay: bool,
    pub title: String,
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
    pub pid: u32,
    pub endpoint: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub fps: u16,
    pub codec: String,
    pub running: bool,
}

struct ManagedChild {
    meta: ActiveStreamSession,
    child: Child,
}

#[derive(Default)]
pub struct PlayerManager {
    sessions: Mutex<HashMap<String, ManagedChild>>,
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

impl PlayerManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Spawns a new `piulink-linux-player --stdin-config` window and passes `config` over stdin.
    pub fn launch(&self, config: &PlayerLaunchConfig) -> Result<ActiveStreamSession> {
        let Some(player_bin) = resolve_linux_player_binary() else {
            bail!("piulink-linux-player binary not found (install piulink-suite or set PIULINK_LINUX_PLAYER_BIN)");
        };
        let payload = serde_json::to_vec(config).context("serialize PlayerLaunchConfig")?;
        if payload.len() >= 16 * 1024 {
            bail!("PlayerLaunchConfig exceeds 16 KiB stdin limit");
        }

        let mut child = Command::new(&player_bin)
            .arg("--stdin-config")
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

        let session_id = Uuid::new_v4().to_string();
        let meta = ActiveStreamSession {
            session_id: session_id.clone(),
            pid: child.id(),
            endpoint: config.endpoint.clone(),
            title: config.title.clone(),
            width: config.width,
            height: config.height,
            fps: config.fps,
            codec: config.codec.clone(),
            running: true,
        };

        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            session_id,
            ManagedChild {
                meta: meta.clone(),
                child,
            },
        );
        Ok(meta)
    }

    pub fn list(&self) -> Vec<ActiveStreamSession> {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::with_capacity(guard.len());
        for entry in guard.values_mut() {
            if entry.meta.running {
                if let Ok(Some(_)) = entry.child.try_wait() {
                    entry.meta.running = false;
                }
            }
            out.push(entry.meta.clone());
        }
        out
    }

    pub fn stop(&self, session_id: &str) -> Result<bool> {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let Some(mut entry) = guard.remove(session_id) else {
            return Ok(false);
        };
        let _ = entry.child.kill();
        let _ = entry.child.wait();
        Ok(true)
    }

    pub fn stop_all(&self) {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        for (_, mut entry) in guard.drain() {
            let _ = entry.child.kill();
            let _ = entry.child.wait();
        }
    }
}

impl Drop for PlayerManager {
    fn drop(&mut self) {
        self.stop_all();
    }
}
