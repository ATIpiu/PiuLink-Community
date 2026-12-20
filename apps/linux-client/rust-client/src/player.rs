//! Multi-window `piulink-linux-player` launcher & session manager.
//!
//! Conforms to the `piulink-linux-player` stdin JSON & CLI contract (#7, #10).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

struct ManagedChild {
    meta: ActiveStreamSession,
    child: Child,
    stderr_tail: Arc<Mutex<Vec<String>>>,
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
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("spawn {}", player_bin.display()))?;

        let stderr_tail: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        if let Some(stderr) = child.stderr.take() {
            let tail_ref = Arc::clone(&stderr_tail);
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let sanitized: String = trimmed.chars().take(240).collect();
                    let mut buf = tail_ref.lock().unwrap_or_else(|e| e.into_inner());
                    if buf.len() >= 12 {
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
            exit_code: None,
            last_error: None,
        };

        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            session_id,
            ManagedChild {
                meta: meta.clone(),
                child,
                stderr_tail,
            },
        );
        Ok(meta)
    }

    pub fn list(&self) -> Vec<ActiveStreamSession> {
        let mut guard = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = Vec::with_capacity(guard.len());
        for entry in guard.values_mut() {
            if entry.meta.running {
                if let Ok(Some(status)) = entry.child.try_wait() {
                    entry.meta.running = false;
                    entry.meta.exit_code = status.code();
                    let tail = entry.stderr_tail.lock().unwrap_or_else(|e| e.into_inner());
                    if !tail.is_empty() {
                        entry.meta.last_error = Some(tail.join(" | "));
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
