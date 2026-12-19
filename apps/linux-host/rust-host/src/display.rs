//! Linux display discovery & planning for X11 (`xrandr --query`) and
//! Wayland/Niri (`niri msg -j outputs`), Companion inventory conversion
//! aligned with `contracts/companion-v1.json`, and display restore journal.

use crate::host_state::{now_epoch_secs, write_atomic_private};
use anyhow::{bail, Context, Result};
use piulink_client_app::{
    CompanionInventory, DisplayBounds, DisplayInfo, DisplayMode, DisplaySelectionRequest,
    Resolution,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use uuid::Uuid;

const DISPLAY_SUBPROCESS_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DisplayBackend {
    X11,
    Niri,
    Headless,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxDisplay {
    pub capture_index: u32,
    pub capture_output: String,
    pub device_id: String,
    pub name: String,
    pub connector: String,
    pub backend: DisplayBackend,
    pub is_primary: bool,
    pub is_virtual: bool,
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
    pub bounds: DisplayBounds,
    #[serde(default)]
    pub modes: Vec<DisplayMode>,
}

impl LinuxDisplay {
    pub fn to_companion_display(&self, is_selected: bool) -> DisplayInfo {
        let mut modes: Vec<DisplayMode> = self
            .modes
            .iter()
            .cloned()
            .filter(|m| m.width >= 100 && m.height >= 100 && (30..=480).contains(&m.fps))
            .collect();
        if modes.is_empty() && self.width >= 100 && self.height >= 100 {
            let safe_fps = if (30..=480).contains(&self.refresh_rate) {
                self.refresh_rate
            } else {
                60
            };
            modes.push(DisplayMode {
                width: self.width,
                height: self.height,
                fps: safe_fps,
            });
        }
        DisplayInfo {
            capture_index: self.capture_index,
            device_id: self.device_id.clone(),
            name: self.name.clone(),
            windows_name: self.connector.clone(),
            session_output_key: Some(self.capture_output.clone()),
            bounds: Some(self.bounds.clone()),
            is_primary: self.is_primary,
            is_virtual: self.is_virtual,
            width: Some(self.width),
            height: Some(self.height),
            refresh_rate: Some(self.refresh_rate),
            scale_percent: None,
            scale_options: Vec::new(),
            modes,
            is_selected,
        }
    }
}

/// Converts discovered Linux displays into a `CompanionInventory` strictly matching
/// `contracts/companion-v1.json`.
pub fn build_companion_inventory(
    displays: &[LinuxDisplay],
    selected_device_id: Option<&str>,
) -> CompanionInventory {
    let selected_id = selected_device_id
        .and_then(|id| displays.iter().find(|d| d.device_id == id))
        .or_else(|| displays.iter().find(|d| d.is_primary))
        .or_else(|| displays.first())
        .map(|d| d.device_id.as_str());

    let mut virtual_resolutions = Vec::new();
    let mut virtual_refresh_rates = Vec::new();
    for d in displays.iter().filter(|d| d.is_virtual) {
        let res = Resolution {
            width: d.width,
            height: d.height,
        };
        if !virtual_resolutions.contains(&res) {
            virtual_resolutions.push(res);
        }
        if (30..=480).contains(&d.refresh_rate) && !virtual_refresh_rates.contains(&d.refresh_rate) {
            virtual_refresh_rates.push(d.refresh_rate);
        }
    }

    let companion_displays = displays
        .iter()
        .map(|d| d.to_companion_display(selected_id == Some(d.device_id.as_str())))
        .collect();

    CompanionInventory {
        exclusive_display: false,
        supports_session_displays: false,
        supports_session_output_keys: true,
        supports_virtual_desktop_resize: false,
        supports_window_gathering: false,
        supports_display_scaling: false,
        virtual_resolutions,
        virtual_refresh_rates,
        displays: companion_displays,
    }
}

/// Parses `xrandr --query` output into all active Linux displays.
///
/// Mirrors original `X11Display.cs`: Sunshine counts every XRandR connector
/// (including disconnected ones) when assigning `capture_index`.
pub fn parse_xrandr_query(query: &str, headless: bool) -> Vec<LinuxDisplay> {
    let mut displays: Vec<LinuxDisplay> = Vec::new();
    let mut connector_index: i32 = -1;
    let mut active = false;

    for raw_line in query.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some((connector, status, rest)) = parse_xrandr_header(line) {
            connector_index += 1;
            if status == "connected" {
                if let Some((width, height, x, y)) = parse_xrandr_geometry(rest) {
                    active = true;
                    let is_primary = headless || rest.split_whitespace().any(|t| t == "primary");
                    let idx = connector_index as u32;
                    displays.push(LinuxDisplay {
                        capture_index: idx,
                        capture_output: idx.to_string(),
                        device_id: format!("linux-x11-{connector}"),
                        name: if headless {
                            "PiuLink Headless Desktop".to_string()
                        } else {
                            connector.to_string()
                        },
                        connector: connector.to_string(),
                        backend: if headless {
                            DisplayBackend::Headless
                        } else {
                            DisplayBackend::X11
                        },
                        is_primary,
                        is_virtual: headless,
                        width,
                        height,
                        refresh_rate: 60,
                        bounds: DisplayBounds {
                            x,
                            y,
                            width,
                            height,
                        },
                        modes: Vec::new(),
                    });
                    continue;
                }
            }
            active = false;
        } else if active {
            if let Some(current) = displays.last_mut() {
                if let Some((mw, mh, rates, active_rate)) = parse_xrandr_mode_line(line) {
                    for hz in rates {
                        let mode = DisplayMode {
                            width: mw,
                            height: mh,
                            fps: hz,
                        };
                        if !current.modes.contains(&mode) {
                            current.modes.push(mode);
                        }
                    }
                    if let Some(hz) = active_rate {
                        if hz >= 10 {
                            current.refresh_rate = hz;
                        }
                    }
                }
            }
        }
    }

    displays
}

/// Selects a single X11 display by optional `output_index`, else primary, else first.
pub fn select_xrandr_display(
    query: &str,
    output_index: Option<u32>,
    headless: bool,
) -> Option<LinuxDisplay> {
    let displays = parse_xrandr_query(query, headless);
    if let Some(idx) = output_index {
        displays.into_iter().find(|d| d.capture_index == idx)
    } else {
        displays
            .iter()
            .find(|d| d.is_primary)
            .cloned()
            .or_else(|| displays.into_iter().next())
    }
}

fn parse_xrandr_header(line: &str) -> Option<(&str, &str, &str)> {
    if line.is_empty() || line.starts_with(' ') || line.starts_with('\t') {
        return None;
    }
    let first_space = line.find(' ')?;
    let connector = &line[..first_space];
    let after = &line[first_space + 1..];
    for status in ["connected", "disconnected", "unknown connection"] {
        if let Some(rest) = after.strip_prefix(status) {
            if rest.is_empty() || rest.starts_with(' ') {
                return Some((connector, status, rest));
            }
        }
    }
    None
}

fn parse_xrandr_geometry(rest: &str) -> Option<(u32, u32, i32, i32)> {
    for token in rest.split_whitespace() {
        let Some(x_pos) = token.find('x') else {
            continue;
        };
        let width_str = &token[..x_pos];
        if width_str.is_empty() || !width_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let after_x = &token[x_pos + 1..];
        let Some(sign1) = after_x.find(['+', '-']) else {
            continue;
        };
        let height_str = &after_x[..sign1];
        if height_str.is_empty() || !height_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let coords = &after_x[sign1..];
        // Find second sign after index 0
        let Some(sign2_rel) = coords[1..].find(['+', '-']) else {
            continue;
        };
        let sign2 = sign2_rel + 1;
        let x_str = &coords[..sign2];
        let y_str = &coords[sign2..];
        if let (Ok(w), Ok(h), Ok(x), Ok(y)) = (
            width_str.parse::<u32>(),
            height_str.parse::<u32>(),
            x_str.parse::<i32>(),
            y_str.parse::<i32>(),
        ) {
            return Some((w, h, x, y));
        }
    }
    None
}

fn parse_xrandr_mode_line(line: &str) -> Option<(u32, u32, Vec<u32>, Option<u32>)> {
    let trimmed = line.trim();
    let mut parts = trimmed.split_whitespace();
    let res_token = parts.next()?;
    let (w_str, h_str) = res_token.split_once('x')?;
    // Ignore trailing 'i' for interlaced if present
    let h_clean = h_str.trim_end_matches('i');
    let width = w_str.parse::<u32>().ok()?;
    let height = h_clean.parse::<u32>().ok()?;

    let mut rates = Vec::new();
    let mut active_rate = None;
    for tok in parts {
        let is_current = tok.contains('*');
        let num_str: String = tok
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        if let Ok(hz_f) = num_str.parse::<f64>() {
            let hz = hz_f.round() as u32;
            if hz >= 10 {
                if !rates.contains(&hz) {
                    rates.push(hz);
                }
                if is_current {
                    active_rate = Some(hz);
                }
            }
        }
    }
    Some((width, height, rates, active_rate))
}

/// Niri output JSON schema (`niri msg -j outputs` or IPC `Outputs` response).
#[derive(Debug, Clone, Deserialize)]
pub struct NiriMode {
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NiriLogicalOutput {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub transform: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NiriOutput {
    pub name: String,
    #[serde(default)]
    pub modes: Vec<NiriMode>,
    pub current_mode: Option<usize>,
    pub logical: Option<NiriLogicalOutput>,
}

/// Parses `niri msg -j outputs` JSON (either a direct map `{ "DP-1": {...} }`
/// or an IPC envelope `{ "Ok": { "Outputs": { "DP-1": {...} } } }`).
pub fn parse_niri_outputs_json(raw: &str, focused_output: Option<&str>) -> Result<Vec<LinuxDisplay>> {
    let val: serde_json::Value =
        serde_json::from_str(raw).context("parse niri outputs JSON")?;

    let map_val = if let Some(inner) = val.get("Ok").and_then(|ok| ok.get("Outputs")) {
        inner.clone()
    } else {
        val
    };

    let outputs: BTreeMap<String, NiriOutput> =
        serde_json::from_value(map_val).context("decode niri outputs map")?;

    let mut displays = Vec::new();
    let mut active_idx: u32 = 0;
    for (_key, output) in outputs.into_iter() {
        let Some(mode_idx) = output.current_mode else {
            continue;
        };
        let Some(logical) = output.logical else {
            continue;
        };
        let Some(mode) = output.modes.get(mode_idx) else {
            continue;
        };
        if output.name.is_empty() {
            continue;
        }
        let rotated = matches!(
            logical.transform.as_str(),
            "90" | "270" | "Flipped90" | "Flipped270"
        );
        let (width, height) = if rotated {
            (mode.height, mode.width)
        } else {
            (mode.width, mode.height)
        };
        let refresh_rate = ((mode.refresh_rate as f64) / 1000.0).round() as u32;
        let modes = output
            .modes
            .iter()
            .map(|m| {
                let (mw, mh) = if rotated {
                    (m.height, m.width)
                } else {
                    (m.width, m.height)
                };
                DisplayMode {
                    width: mw,
                    height: mh,
                    fps: ((m.refresh_rate as f64) / 1000.0).round() as u32,
                }
            })
            .collect();

        let is_primary = focused_output
            .map(|f| f == output.name)
            .unwrap_or(active_idx == 0);

        displays.push(LinuxDisplay {
            capture_index: active_idx,
            capture_output: output.name.clone(),
            device_id: format!("linux-niri-{}", output.name),
            name: output.name.clone(),
            connector: output.name,
            backend: DisplayBackend::Niri,
            is_primary,
            is_virtual: false,
            width,
            height,
            refresh_rate: refresh_rate.max(1),
            bounds: DisplayBounds {
                x: logical.x,
                y: logical.y,
                width: logical.width,
                height: logical.height,
            },
            modes,
        });
        active_idx += 1;
    }

    if !displays.is_empty() && !displays.iter().any(|d| d.is_primary) {
        displays[0].is_primary = true;
    }

    Ok(displays)
}

/// Plans shell commands to apply a `DisplaySelectionRequest` on X11 or Niri.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayCommandPlan {
    pub program: String,
    pub args: Vec<String>,
}

pub fn plan_display_selection(
    displays: &[LinuxDisplay],
    req: &DisplaySelectionRequest,
) -> Result<Vec<DisplayCommandPlan>> {
    let target = match req.device_id.as_deref() {
        Some(id) => displays
            .iter()
            .find(|d| d.device_id == id)
            .ok_or_else(|| anyhow::anyhow!("display deviceId not found: {id}"))?,
        None => displays
            .iter()
            .find(|d| d.is_primary)
            .or_else(|| displays.first())
            .ok_or_else(|| anyhow::anyhow!("no displays available"))?,
    };

    let width = req.width.unwrap_or(target.width);
    let height = req.height.unwrap_or(target.height);
    let fps = req.fps.unwrap_or(target.refresh_rate);

    let mut plans = Vec::new();
    match target.backend {
        DisplayBackend::X11 | DisplayBackend::Headless => {
            let mut args = vec![
                "--output".to_string(),
                target.connector.clone(),
                "--mode".to_string(),
                format!("{width}x{height}"),
                "--rate".to_string(),
                fps.to_string(),
                "--primary".to_string(),
            ];
            if req.exclusive {
                for other in displays {
                    if other.connector != target.connector {
                        args.push("--output".to_string());
                        args.push(other.connector.clone());
                        args.push("--off".to_string());
                    }
                }
            }
            plans.push(DisplayCommandPlan {
                program: "xrandr".to_string(),
                args,
            });
        }
        DisplayBackend::Niri => {
            plans.push(DisplayCommandPlan {
                program: "niri".to_string(),
                args: vec![
                    "msg".to_string(),
                    "output".to_string(),
                    target.connector.clone(),
                    "mode".to_string(),
                    format!("{width}x{height}@{fps}"),
                ],
            });
            if req.exclusive {
                for other in displays {
                    if other.connector != target.connector {
                        plans.push(DisplayCommandPlan {
                            program: "niri".to_string(),
                            args: vec![
                                "msg".to_string(),
                                "output".to_string(),
                                other.connector.clone(),
                                "off".to_string(),
                            ],
                        });
                    }
                }
            }
        }
    }
    Ok(plans)
}

fn run_command_with_timeout(mut cmd: Command, timeout: Duration) -> Option<Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stdout {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut pipe) = stderr {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return None;
            }
        }
    };
    let stdout_bytes = stdout_handle.join().unwrap_or_default();
    let stderr_bytes = stderr_handle.join().unwrap_or_default();
    Some(Output {
        status,
        stdout: stdout_bytes,
        stderr: stderr_bytes,
    })
}

/// Discovers live displays on Linux via Niri or X11, falling back to a safe synthetic
/// display when running headless or in non-Linux test environments.
pub fn detect_displays_or_fallback() -> Vec<LinuxDisplay> {
    if std::env::var("PIULINK_CAPTURE_BACKEND").ok().as_deref() == Some("niri")
        || std::env::var_os("NIRI_SOCKET").is_some()
    {
        let mut cmd = Command::new("niri");
        cmd.args(["msg", "-j", "outputs"]);
        if let Some(output) = run_command_with_timeout(cmd, DISPLAY_SUBPROCESS_TIMEOUT) {
            if output.status.success() {
                if let Ok(raw) = String::from_utf8(output.stdout) {
                    let configured = std::env::var("PIULINK_OUTPUT_NAME").ok();
                    if let Ok(parsed) = parse_niri_outputs_json(&raw, configured.as_deref()) {
                        if !parsed.is_empty() {
                            return parsed;
                        }
                    }
                }
            }
        }
    }

    if std::env::var_os("DISPLAY").is_some() {
        let mut cmd = Command::new("xrandr");
        cmd.arg("--query").env("LC_ALL", "C");
        if let Some(output) = run_command_with_timeout(cmd, DISPLAY_SUBPROCESS_TIMEOUT) {
            if output.status.success() {
                if let Ok(raw) = String::from_utf8(output.stdout) {
                    let headless =
                        std::env::var("PIULINK_SESSION_MODE").ok().as_deref() == Some("headless");
                    let parsed = parse_xrandr_query(&raw, headless);
                    if !parsed.is_empty() {
                        return parsed;
                    }
                }
            }
        }
    }

    vec![fallback_virtual_display()]
}

pub fn fallback_virtual_display() -> LinuxDisplay {
    LinuxDisplay {
        capture_index: 0,
        capture_output: "0".to_string(),
        device_id: "linux-headless-0".to_string(),
        name: "PiuLink Headless Desktop".to_string(),
        connector: "HEADLESS-0".to_string(),
        backend: DisplayBackend::Headless,
        is_primary: true,
        is_virtual: true,
        width: 1920,
        height: 1080,
        refresh_rate: 60,
        bounds: DisplayBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        },
        modes: vec![
            DisplayMode {
                width: 1920,
                height: 1080,
                fps: 60,
            },
            DisplayMode {
                width: 2560,
                height: 1440,
                fps: 60,
            },
        ],
    }
}

/// Persistent display restore journal for `repair-desktop` crash recovery.
pub const MAX_FAULT_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayJournalEntry {
    pub session_id: String,
    pub created_at_epoch_secs: u64,
    pub backend: DisplayBackend,
    pub previous_displays: Vec<LinuxDisplay>,
    pub restore_commands: Vec<DisplayCommandPlan>,
    #[serde(default)]
    pub fault_attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairDesktopReport {
    pub had_pending_journal: bool,
    pub restored_session_id: Option<String>,
    pub planned_commands: Vec<DisplayCommandPlan>,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct DisplayRestoreJournal {
    path: PathBuf,
}

struct JournalLockGuard {
    lock_path: PathBuf,
}

impl Drop for JournalLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.lock_path);
    }
}

fn is_pid_dead(pid: u32) -> bool {
    #[cfg(unix)]
    {
        if pid == 0 {
            return true;
        }
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return false;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

impl DisplayRestoreJournal {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock_path(&self) -> PathBuf {
        let mut p = self.path.as_os_str().to_os_string();
        p.push(".lock");
        PathBuf::from(p)
    }

    fn acquire_lock(&self) -> Result<JournalLockGuard> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("create display journal dir {}", parent.display()))?;
            }
        }
        let lock_path = self.lock_path();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut file) => {
                    use std::io::Write as _;
                    let _ = write!(file, "{}", std::process::id());
                    return Ok(JournalLockGuard { lock_path });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = match fs::read_to_string(&lock_path) {
                        Ok(contents) => match contents.trim().parse::<u32>() {
                            Ok(pid) => is_pid_dead(pid),
                            Err(_) => fs::metadata(&lock_path)
                                .and_then(|m| m.modified())
                                .ok()
                                .and_then(|t| t.elapsed().ok())
                                .is_some_and(|age| age > Duration::from_secs(60)),
                        },
                        Err(_) => false,
                    };
                    if stale {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        bail!(
                            "timed out waiting for display journal lock {}",
                            lock_path.display()
                        );
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("acquire display journal lock {}", lock_path.display())
                    });
                }
            }
        }
    }

    fn save_unlocked(&self, entry: &DisplayJournalEntry) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(entry).context("serialize display journal")?;
        write_atomic_private(&self.path, &bytes)
    }

    fn clear_unlocked(&self) -> Result<()> {
        if self.path.exists() {
            fs::remove_file(&self.path)
                .with_context(|| format!("remove display journal {}", self.path.display()))?;
        }
        Ok(())
    }

    fn archive_fault_unlocked(&self, entry: &DisplayJournalEntry) -> Result<PathBuf> {
        let safe_id: String = entry
            .session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let file_name = format!(
            "display-recovery-fault-{}.json",
            if safe_id.is_empty() {
                "unknown"
            } else {
                &safe_id
            }
        );
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let archive_path = parent.join(file_name);
        let bytes = serde_json::to_vec_pretty(entry).context("serialize fault display journal")?;
        write_atomic_private(&archive_path, &bytes)?;
        self.clear_unlocked()?;
        Ok(archive_path)
    }

    pub fn begin_session_if_missing(
        &self,
        backend: DisplayBackend,
        previous_displays: Vec<LinuxDisplay>,
    ) -> Result<DisplayJournalEntry> {
        let _lock = self.acquire_lock()?;
        if let Some(existing) = self.load_pending() {
            return Ok(existing);
        }
        let restore_commands = plan_restore_commands(backend, &previous_displays);
        let entry = DisplayJournalEntry {
            session_id: Uuid::new_v4().to_string(),
            created_at_epoch_secs: now_epoch_secs(),
            backend,
            previous_displays,
            restore_commands,
            fault_attempts: 0,
        };
        self.save_unlocked(&entry)?;
        Ok(entry)
    }

    pub fn begin_session(
        &self,
        backend: DisplayBackend,
        previous_displays: Vec<LinuxDisplay>,
    ) -> Result<DisplayJournalEntry> {
        self.begin_session_if_missing(backend, previous_displays)
    }

    pub fn load_pending(&self) -> Option<DisplayJournalEntry> {
        let raw = fs::read_to_string(&self.path).ok()?;
        serde_json::from_str(&raw).ok()
    }

    pub fn clear(&self) -> Result<()> {
        let _lock = self.acquire_lock()?;
        self.clear_unlocked()
    }

    pub fn repair_desktop_with<F>(&self, mut runner: F) -> Result<RepairDesktopReport>
    where
        F: FnMut(&DisplayCommandPlan) -> Result<()>,
    {
        let _lock = self.acquire_lock()?;
        let Some(mut entry) = self.load_pending() else {
            return Ok(RepairDesktopReport {
                had_pending_journal: false,
                restored_session_id: None,
                planned_commands: Vec::new(),
                message: "No pending display recovery journal found; desktop state is clean."
                    .to_string(),
            });
        };
        let session_id = entry.session_id.clone();
        let commands = entry.restore_commands.clone();
        for cmd in &commands {
            if let Err(err) = runner(cmd) {
                entry.fault_attempts = entry.fault_attempts.saturating_add(1);
                if entry.fault_attempts >= MAX_FAULT_ATTEMPTS {
                    let archive_note = match self.archive_fault_unlocked(&entry) {
                        Ok(path) => format!("journal archived to {}", path.display()),
                        Err(archive_err) => {
                            let _ = self.save_unlocked(&entry);
                            format!("failed to archive journal: {archive_err}")
                        }
                    };
                    return Err(err).with_context(|| {
                        format!(
                            "display restore command failed after {} attempts ({archive_note}): {} {}",
                            entry.fault_attempts,
                            cmd.program,
                            cmd.args.join(" ")
                        )
                    });
                } else {
                    let _ = self.save_unlocked(&entry);
                    return Err(err).with_context(|| {
                        format!(
                            "display restore command failed (attempt {}/{}, journal retained at {}): {} {}",
                            entry.fault_attempts,
                            MAX_FAULT_ATTEMPTS,
                            self.path.display(),
                            cmd.program,
                            cmd.args.join(" ")
                        )
                    });
                }
            }
        }
        self.clear_unlocked()?;
        Ok(RepairDesktopReport {
            had_pending_journal: true,
            restored_session_id: Some(session_id.clone()),
            planned_commands: commands,
            message: format!(
                "Restored desktop displays and cleared pending recovery journal for session {session_id}."
            ),
        })
    }

    pub fn repair_desktop_dry_run(&self) -> Result<RepairDesktopReport> {
        let Some(entry) = self.load_pending() else {
            return Ok(RepairDesktopReport {
                had_pending_journal: false,
                restored_session_id: None,
                planned_commands: Vec::new(),
                message: "No pending display recovery journal found; desktop state is clean."
                    .to_string(),
            });
        };
        let session_id = entry.session_id.clone();
        let commands = entry.restore_commands.clone();
        Ok(RepairDesktopReport {
            had_pending_journal: true,
            restored_session_id: Some(session_id.clone()),
            planned_commands: commands,
            message: format!(
                "Dry run: pending display recovery journal for session {session_id} retained."
            ),
        })
    }

    pub fn repair_desktop(&self) -> Result<RepairDesktopReport> {
        self.repair_desktop_with(execute_display_command)
    }
}

fn execute_display_command(plan: &DisplayCommandPlan) -> Result<()> {
    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args);
    let output = run_command_with_timeout(cmd, DISPLAY_SUBPROCESS_TIMEOUT).ok_or_else(|| {
        anyhow::anyhow!(
            "failed to spawn or timed out running {} {}",
            plan.program,
            plan.args.join(" ")
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "{} exited with {}: {}",
            plan.program,
            output.status,
            stderr.trim()
        );
    }
    Ok(())
}

pub fn plan_restore_commands(
    backend: DisplayBackend,
    displays: &[LinuxDisplay],
) -> Vec<DisplayCommandPlan> {
    let mut commands = Vec::new();
    match backend {
        DisplayBackend::X11 | DisplayBackend::Headless => {
            if !displays.is_empty() {
                let mut args = Vec::new();
                for d in displays {
                    args.push("--output".to_string());
                    args.push(d.connector.clone());
                    args.push("--mode".to_string());
                    args.push(format!("{}x{}", d.width, d.height));
                    args.push("--pos".to_string());
                    args.push(format!("{}x{}", d.bounds.x, d.bounds.y));
                    args.push("--rate".to_string());
                    args.push(d.refresh_rate.to_string());
                    if d.is_primary {
                        args.push("--primary".to_string());
                    }
                }
                commands.push(DisplayCommandPlan {
                    program: "xrandr".to_string(),
                    args,
                });
            }
        }
        DisplayBackend::Niri => {
            for d in displays {
                commands.push(DisplayCommandPlan {
                    program: "niri".to_string(),
                    args: vec![
                        "msg".to_string(),
                        "output".to_string(),
                        d.connector.clone(),
                        "on".to_string(),
                    ],
                });
                commands.push(DisplayCommandPlan {
                    program: "niri".to_string(),
                    args: vec![
                        "msg".to_string(),
                        "output".to_string(),
                        d.connector.clone(),
                        "mode".to_string(),
                        format!("{}x{}@{}", d.width, d.height, d.refresh_rate),
                    ],
                });
            }
        }
    }
    commands
}

/// Validates a `DisplaySelectionRequest` against a single active display
/// (mirrors original `Companion.cs` POST `/v1/displays/select` validation).
pub fn validate_selection(display: &LinuxDisplay, req: &DisplaySelectionRequest) -> Result<()> {
    if let Some(id) = req.device_id.as_deref() {
        if id != display.device_id {
            bail!("display_mode_unavailable: unknown deviceId {id}");
        }
    }
    if req.exclusive && !display.is_virtual {
        bail!("display_mode_unavailable: exclusive mode requires virtual display");
    }
    if let Some(w) = req.width {
        if w != display.width {
            bail!("display_mode_unavailable: width {w} != {}", display.width);
        }
    }
    if let Some(h) = req.height {
        if h != display.height {
            bail!("display_mode_unavailable: height {h} != {}", display.height);
        }
    }
    if req.exclusive {
        if let Some(fps) = req.fps {
            if fps > 0 && fps != display.refresh_rate {
                bail!(
                    "display_mode_unavailable: fps {fps} != {}",
                    display.refresh_rate
                );
            }
        }
    }
    Ok(())
}
