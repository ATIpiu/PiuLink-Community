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
use sha2::{Digest, Sha256};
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
    Mutter,
    DrmVirtual,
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
    pub scale_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact_scale: Option<String>,
    #[serde(default)]
    pub transform: Option<u32>,
    #[serde(default)]
    pub modes: Vec<DisplayMode>,
}

impl LinuxDisplay {
    // The internal connector ID is also used in restoration journals. Only
    // translate at the Companion boundary, where Windows requires a UUID.
    pub(crate) fn companion_id(&self, host_fingerprint: &str) -> String {
        if self.backend != DisplayBackend::X11 || !self.device_id.starts_with("linux-x11-") {
            return self.device_id.clone();
        }
        let digest = Sha256::new()
            .chain_update(b"PiuLink/X11/display/v1\0")
            .chain_update(host_fingerprint.to_ascii_uppercase())
            .chain_update([0])
            .chain_update(self.connector.as_bytes())
            .finalize();
        let mut bytes = [0; 16];
        bytes.copy_from_slice(&digest[..16]);
        bytes[6] = (bytes[6] & 0x0f) | 0x80; // application-defined UUIDv8
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        Uuid::from_bytes(bytes).to_string()
    }

    pub(crate) fn matches_companion_id(&self, host_fingerprint: &str, id: &str) -> bool {
        self.device_id == id || (self.backend == DisplayBackend::X11
            && self.companion_id(host_fingerprint).eq_ignore_ascii_case(id))
    }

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
            scale_percent: self.scale_percent,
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
    let mut has_virtual = false;
    for d in displays.iter().filter(|d| d.is_virtual) {
        has_virtual = true;
        let res = Resolution {
            width: d.width,
            height: d.height,
        };
        if !virtual_resolutions.contains(&res) {
            virtual_resolutions.push(res);
        }
        for m in &d.modes {
            let mres = Resolution {
                width: m.width,
                height: m.height,
            };
            if !virtual_resolutions.contains(&mres) {
                virtual_resolutions.push(mres);
            }
            if (30..=480).contains(&m.fps) && !virtual_refresh_rates.contains(&m.fps) {
                virtual_refresh_rates.push(m.fps);
            }
        }
        if (30..=480).contains(&d.refresh_rate) && !virtual_refresh_rates.contains(&d.refresh_rate) {
            virtual_refresh_rates.push(d.refresh_rate);
        }
    }
    let vkms_ready = vkms_module_available();
    if virtual_resolutions.is_empty() && vkms_ready {
        for (w, h) in [(1920, 1080), (2560, 1440), (2560, 1600), (3840, 2160)] {
            virtual_resolutions.push(Resolution { width: w, height: h });
        }
    }
    if virtual_refresh_rates.is_empty() && (has_virtual || vkms_ready) {
        virtual_refresh_rates.extend([60, 120]);
    }

    let companion_displays = displays
        .iter()
        .map(|d| d.to_companion_display(selected_id == Some(d.device_id.as_str())))
        .collect();

    CompanionInventory {
        exclusive_display: has_virtual,
        supports_session_displays: has_virtual || vkms_ready
            || displays.iter().any(|d| x11_capture_region(displays, d).is_some()),
        supports_session_output_keys: true,
        supports_virtual_desktop_resize: has_virtual || vkms_ready,
        supports_window_gathering: false,
        supports_display_scaling: false,
        virtual_resolutions,
        virtual_refresh_rates,
        displays: companion_displays,
    }
}

pub(crate) fn wire_inventory(
    displays: &[LinuxDisplay],
    selected_device_id: Option<&str>,
    host_fingerprint: &str,
) -> CompanionInventory {
    let mut inv = build_companion_inventory(displays, selected_device_id);
    for (screen, wire) in displays.iter().zip(&mut inv.displays) {
        if screen.backend == DisplayBackend::X11 {
            wire.device_id = screen.companion_id(host_fingerprint);
            wire.session_output_key = Some(format!("{:x}", Sha256::digest(wire.device_id.as_bytes())));
        }
    }
    inv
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
                        scale_percent: None,
                        exact_scale: None,
                        transform: None,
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
            scale_percent: None,
            exact_scale: None,
            transform: None,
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
    let effective_backend = resolve_effective_backend(
        target.backend,
        std::env::var_os("DISPLAY").is_some(),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var("PIULINK_CAPTURE_BACKEND").ok().as_deref() == Some("niri")
            || std::env::var_os("NIRI_SOCKET").is_some(),
    );

    let mut plans = Vec::new();
    match effective_backend {
        DisplayBackend::X11 => {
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
        DisplayBackend::Mutter => {
            let mut selected: Vec<LinuxDisplay> = displays
                .iter()
                .filter(|d| !req.exclusive || d.connector == target.connector)
                .map(|d| {
                    let mut clone = d.clone();
                    if clone.connector == target.connector {
                        clone.width = width;
                        clone.height = height;
                        clone.refresh_rate = fps;
                        clone.bounds.width = width;
                        clone.bounds.height = height;
                        clone.is_primary = true;
                    } else {
                        clone.is_primary = false;
                    }
                    clone
                })
                .collect();
            reflow_mutter_sibling_x(&mut selected);
            if let Some(plan) = plan_mutter_apply_command(None, &selected) {
                plans.push(plan);
            }
        }
        DisplayBackend::DrmVirtual | DisplayBackend::Headless => {}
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

/// Pass only validated RandR geometry to the separate streaming process.
/// Coordinates are relative to the X11 root, not to the primary monitor.
pub fn x11_capture_region(displays: &[LinuxDisplay], selected: &LinuxDisplay) -> Option<[u32; 6]> {
    if selected.backend != DisplayBackend::X11 {
        return None;
    }
    let mut size = [0, 0];
    let mut count = 0;
    for screen in displays.iter().filter(|s| s.backend == DisplayBackend::X11) {
        let b = &screen.bounds;
        size[0] = size[0].max(u32::try_from(b.x).ok()?.checked_add(b.width)?);
        size[1] = size[1].max(u32::try_from(b.y).ok()?.checked_add(b.height)?);
        count += 1;
    }
    let b = &selected.bounds;
    let x = u32::try_from(b.x).ok()?;
    let y = u32::try_from(b.y).ok()?;
    (count > 1 && b.width > 0 && b.height > 0 && x.checked_add(b.width)? <= size[0]
        && y.checked_add(b.height)? <= size[1] && size[0].max(size[1]) <= 32768)
        .then_some([x, y, b.width, b.height, size[0], size[1]])
}

#[test]
fn x11_capture_region_uses_the_selected_monitor_inside_root() {
    let displays = parse_xrandr_query(
        "A connected primary 1280x720+0+0\nB connected 1280x720+1280+0\n", false);
    assert_eq!(x11_capture_region(&displays, &displays[1]), Some([1280, 0, 1280, 720, 2560, 720]));
    assert_eq!(x11_capture_region(&displays[..1], &displays[0]), None);
    let inv = wire_inventory(&displays, Some(&displays[1].device_id), "host-a");
    assert!(inv.supports_session_displays);
    let second = inv.selected_display().unwrap();
    assert!(Uuid::parse_str(&second.device_id).is_ok());
    assert_eq!(second.session_output_key.as_ref().unwrap().len(), 64);
    assert_eq!(second.device_id, displays[1].companion_id("HOST-A"));
    assert_ne!(second.device_id, displays[1].companion_id("host-b"));
    assert_ne!(second.device_id, inv.displays[0].device_id);
    assert!(displays[1].matches_companion_id("host-a", "linux-x11-B"));
    assert!(displays[1].matches_companion_id("host-a", &second.device_id));
    assert!(!displays[1].matches_companion_id("host-b", &second.device_id));
}

/// Discovers live displays on Linux via Niri, GNOME Mutter (Wayland), or X11,
/// merges any active kernel DRM virtual displays (`vkms` / `Virtual-*`), and
/// falls back to a safe synthetic display only when no real outputs exist.
pub fn detect_displays_or_fallback() -> Vec<LinuxDisplay> {
    detect_displays_for_session("")
}

pub fn detect_displays_for_session(mode: &str) -> Vec<LinuxDisplay> {
    let mut displays = Vec::new();

    if mode == "niri" || std::env::var("PIULINK_CAPTURE_BACKEND").ok().as_deref() == Some("niri")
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
                            displays = parsed;
                        }
                    }
                }
            }
        }
    }

    if displays.is_empty() {
        let mutter = detect_mutter_displays();
        if !mutter.is_empty() {
            displays = mutter;
        }
    }

    if displays.is_empty() && std::env::var_os("DISPLAY").is_some() {
        let mut cmd = Command::new("xrandr");
        cmd.arg("--query").env("LC_ALL", "C");
        if let Some(output) = run_command_with_timeout(cmd, DISPLAY_SUBPROCESS_TIMEOUT) {
            if output.status.success() {
                if let Ok(raw) = String::from_utf8(output.stdout) {
                    let headless =
                        std::env::var("PIULINK_SESSION_MODE").ok().as_deref() == Some("headless");
                    let parsed = parse_xrandr_query(&raw, headless);
                    if !parsed.is_empty() {
                        displays = parsed;
                    }
                }
            }
        }
    }

    let drm_virtual = detect_drm_virtual_displays();
    for mut vd in drm_virtual {
        if !displays
            .iter()
            .any(|d| d.connector.eq_ignore_ascii_case(&vd.connector) || d.device_id == vd.device_id)
        {
            vd.capture_index = displays.len() as u32;
            vd.capture_output = vd.capture_index.to_string();
            if displays.is_empty() {
                vd.is_primary = true;
            }
            displays.push(vd);
        }
    }

    if displays.is_empty() {
        vec![fallback_virtual_display()]
    } else {
        displays
    }
}

/// Resolves the session D-Bus address (preferring `DBUS_SESSION_BUS_ADDRESS`,
/// falling back to `unix:path=/run/user/<uid>/bus`).
fn resolve_session_dbus_address() -> Option<String> {
    if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
        if !addr.trim().is_empty() {
            return Some(addr);
        }
    }
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
        let bus = PathBuf::from(runtime_dir).join("bus");
        if bus.exists() {
            return Some(format!("unix:path={}", bus.display()));
        }
    }
    if let Ok(uid_raw) = fs::read_to_string("/proc/self/loginuid") {
        let uid = uid_raw.trim();
        if !uid.is_empty() && uid != "4294967295" {
            let bus = PathBuf::from(format!("/run/user/{uid}/bus"));
            if bus.exists() {
                return Some(format!("unix:path={}", bus.display()));
            }
        }
    }
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        if let Some(euid) = status
            .lines()
            .find(|l| l.starts_with("Uid:"))
            .and_then(|l| l.split_whitespace().nth(2))
        {
            if !euid.is_empty() {
                let bus = PathBuf::from(format!("/run/user/{euid}/bus"));
                if bus.exists() {
                    return Some(format!("unix:path={}", bus.display()));
                }
            }
        }
    }
    None
}

/// Returns the slice strictly within the current Mutter GVariant mode tuple
/// starting right after `('mode_id'` (paren depth 1).
fn mode_tuple_tail(chunk: &str, mpos: usize) -> &str {
    let mut depth: i32 = 1;
    let mut in_quote = false;
    let mut end = chunk.len();
    for (off, ch) in chunk[mpos..].char_indices() {
        match ch {
            '\'' => in_quote = !in_quote,
            '(' if !in_quote => depth += 1,
            ')' if !in_quote => {
                depth -= 1;
                if depth == 0 {
                    end = mpos + off + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    &chunk[mpos..end]
}

fn mutter_effective_dim(dim: u32, scale_percent: Option<u32>, exact_scale: Option<&str>) -> i32 {
    if let Some(exact) = exact_scale
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && (0.5..=4.0).contains(s))
    {
        return (f64::from(dim) / exact).round().max(1.0) as i32;
    }
    scale_percent
        .filter(|&s| (50..=400).contains(&s))
        .map(|s| ((f64::from(dim) * 100.0) / f64::from(s)).round() as i32)
        .unwrap_or(dim as i32)
        .max(1)
}

fn reflow_mutter_sibling_x(displays: &mut [LinuxDisplay]) {
    if displays.len() <= 1 {
        return;
    }
    let mut order: Vec<usize> = (0..displays.len()).collect();
    order.sort_by_key(|&i| (displays[i].bounds.x, displays[i].bounds.y, i));
    let mut placed: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(displays.len());
    for idx in order {
        let d = &mut displays[idx];
        let eff_w = mutter_effective_dim(d.width, d.scale_percent, d.exact_scale.as_deref());
        let eff_h = mutter_effective_dim(d.height, d.scale_percent, d.exact_scale.as_deref());
        for _ in 0..=placed.len() {
            let mut moved = false;
            for &(px, px_end, py, py_end) in &placed {
                let dx = d.bounds.x;
                let dx_end = dx.saturating_add(eff_w);
                let dy = d.bounds.y;
                let dy_end = dy.saturating_add(eff_h);
                if dx < px_end && px < dx_end && dy < py_end && py < dy_end {
                    let x_overlap = dx_end.min(px_end) - dx.max(px);
                    let y_overlap = dy_end.min(py_end) - dy.max(py);
                    if x_overlap > y_overlap {
                        if d.bounds.y < py_end {
                            d.bounds.y = py_end;
                            moved = true;
                        }
                    } else if d.bounds.x < px_end {
                        d.bounds.x = px_end;
                        moved = true;
                    }
                }
            }
            if !moved {
                break;
            }
        }
        placed.push((
            d.bounds.x,
            d.bounds.x.saturating_add(eff_w),
            d.bounds.y,
            d.bounds.y.saturating_add(eff_h),
        ));
    }
}

/// Parses monitor connector + current mode from `org.gnome.Mutter.DisplayConfig.GetCurrentState`
/// GVariant text output.
pub fn parse_mutter_display_state(raw: &str) -> Vec<LinuxDisplay> {
    let mut displays = Vec::new();
    let bytes = raw.as_bytes();
    let mut idx = 0usize;
    let mut next_x = 0i32;

    while let Some(rel) = raw[idx..].find("(('") {
        let start = idx + rel + 3;
        let Some(end_rel) = raw[start..].find('\'') else {
            break;
        };
        let connector = raw[start..start + end_rel].trim();
        idx = start + end_rel + 1;
        if connector.is_empty()
            || !(connector.starts_with("eDP")
                || connector.starts_with("DP-")
                || connector.starts_with("HDMI")
                || connector.starts_with("DVI")
                || connector.starts_with("VGA")
                || connector.starts_with("Virtual")
                || connector.starts_with("Meta"))
        {
            continue;
        }
        let chunk_end = raw[idx..]
            .find("(('")
            .map(|p| idx + p)
            .unwrap_or(bytes.len());
        let chunk = &raw[idx..chunk_end];

        let mut cur_w = 0u32;
        let mut cur_h = 0u32;
        let mut cur_fps = 60u32;
        let mut modes = Vec::new();

        let mut mpos = 0usize;
        while let Some(mrel) = chunk[mpos..].find("('") {
            let mstart = mpos + mrel + 2;
            let Some(mend_rel) = chunk[mstart..].find('\'') else {
                break;
            };
            let mode_id = &chunk[mstart..mstart + mend_rel];
            mpos = mstart + mend_rel + 1;
            if let Some((res_part, rate_part)) = mode_id.split_once('@') {
                if let Some((w_s, h_s)) = res_part.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w_s.parse::<u32>(), h_s.parse::<u32>()) {
                        let fps = rate_part
                            .trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.')
                            .parse::<f64>()
                            .map(|f| f.round() as u32)
                            .unwrap_or(60)
                            .clamp(30, 480);
                        let m = DisplayMode {
                            width: w,
                            height: h,
                            fps,
                        };
                        if !modes.contains(&m) {
                            modes.push(m);
                        }
                        let after = mode_tuple_tail(chunk, mpos);
                        if after.contains("'is-current': <true>") {
                            cur_w = w;
                            cur_h = h;
                            cur_fps = fps;
                        } else if cur_w == 0 {
                            cur_w = w;
                            cur_h = h;
                            cur_fps = fps;
                        }
                    }
                }
            }
        }

        if cur_w >= 100 && cur_h >= 100 {
            let is_virtual = connector.starts_with("Virtual") || connector.starts_with("Meta");
            let capture_index = displays.len() as u32;
            displays.push(LinuxDisplay {
                capture_index,
                capture_output: capture_index.to_string(),
                device_id: format!("linux-mutter-{connector}"),
                name: if is_virtual {
                    format!("PiuLink 超级屏 ({connector})")
                } else {
                    connector.to_string()
                },
                connector: connector.to_string(),
                backend: DisplayBackend::Mutter,
                is_primary: capture_index == 0,
                is_virtual,
                width: cur_w,
                height: cur_h,
                refresh_rate: cur_fps,
                bounds: DisplayBounds {
                    x: next_x,
                    y: 0,
                    width: cur_w,
                    height: cur_h,
                },
                scale_percent: None,
                exact_scale: None,
                transform: None,
                modes,
            });
            next_x += cur_w as i32;
        }
    }

    // Apply logical monitor layout metadata (x, y, scale, transform, primary) when present.
    let mut lm_pos = 0usize;
    let mut primary_conn: Option<String> = None;
    while let Some(rel) = raw[lm_pos..].find("[('") {
        let conn_start = lm_pos + rel + 3;
        let Some(conn_end_rel) = raw[conn_start..].find('\'') else {
            break;
        };
        let conn = raw[conn_start..conn_start + conn_end_rel].trim();
        let header_slice = &raw[..lm_pos + rel];
        if let Some(tuple_open) = header_slice.rfind('(') {
            let fields_str = header_slice[tuple_open + 1..].trim_end_matches(|c: char| c == ',' || c == ' ');
            let fields: Vec<&str> = fields_str.split(',').map(str::trim).collect();
            if fields.len() >= 5 {
                let lx = fields[0].strip_prefix("int32").unwrap_or(fields[0]).trim().parse::<i32>().ok();
                let ly = fields[1].strip_prefix("int32").unwrap_or(fields[1]).trim().parse::<i32>().ok();
                let raw_scale_tok = fields[2]
                    .strip_prefix("double")
                    .unwrap_or(fields[2])
                    .trim();
                let parsed_scale = raw_scale_tok
                    .parse::<f64>()
                    .ok()
                    .filter(|s| s.is_finite() && (0.5..=4.0).contains(s));
                let lscale = parsed_scale.map(|s| (s * 100.0).round().clamp(50.0, 400.0) as u32);
                let lexact_scale = parsed_scale.map(|s| {
                    if raw_scale_tok.contains('.') {
                        raw_scale_tok.to_string()
                    } else {
                        format!("{s:.1}")
                    }
                });
                let ltransform = fields[3]
                    .strip_prefix("uint32")
                    .unwrap_or(fields[3])
                    .trim()
                    .parse::<u32>()
                    .ok();
                let lprimary = match fields[4].trim() {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                };
                if let Some(d) = displays.iter_mut().find(|d| d.connector == conn) {
                    if let Some(x) = lx {
                        d.bounds.x = x;
                    }
                    if let Some(y) = ly {
                        d.bounds.y = y;
                    }
                    if lscale.is_some() {
                        d.scale_percent = lscale;
                    }
                    if lexact_scale.is_some() {
                        d.exact_scale = lexact_scale;
                    }
                    if ltransform.is_some() {
                        d.transform = ltransform;
                    }
                    if let Some(p) = lprimary {
                        d.is_primary = p;
                        if p {
                            primary_conn = Some(conn.to_string());
                        }
                    }
                }
            }
        }
        lm_pos = conn_start + conn_end_rel + 1;
    }
    if let Some(ref primary) = primary_conn {
        for d in &mut displays {
            d.is_primary = d.connector == *primary;
        }
    }

    displays
}

/// Extracts the leading `uint32` configuration serial from
/// `org.gnome.Mutter.DisplayConfig.GetCurrentState` GVariant text output.
pub fn parse_mutter_serial(raw: &str) -> Option<u32> {
    let trimmed = raw.trim().strip_prefix('(')?;
    let first_field = trimmed.split(',').next()?.trim();
    let num = first_field.strip_prefix("uint32").unwrap_or(first_field).trim();
    num.parse::<u32>().ok()
}

fn fetch_mutter_state_raw() -> Option<String> {
    let mut cmd = Command::new("gdbus");
    cmd.args([
        "call",
        "--session",
        "--dest",
        "org.gnome.Mutter.DisplayConfig",
        "--object-path",
        "/org/gnome/Mutter/DisplayConfig",
        "--method",
        "org.gnome.Mutter.DisplayConfig.GetCurrentState",
    ]);
    if let Some(addr) = resolve_session_dbus_address() {
        cmd.env("DBUS_SESSION_BUS_ADDRESS", addr);
    }
    let output = run_command_with_timeout(cmd, DISPLAY_SUBPROCESS_TIMEOUT)?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

const MUTTER_SERIAL_PLACEHOLDER: &str = "__MUTTER_SERIAL__";

#[derive(Debug, Clone)]
struct MutterLiveMode {
    id: String,
    width: u32,
    height: u32,
    fps: f64,
    is_current: bool,
    supported_scales: Vec<(f64, String)>,
}

fn parse_mutter_scale_token(raw_tok: &str) -> Option<(f64, String)> {
    let trimmed = raw_tok.trim().strip_prefix("double").unwrap_or(raw_tok).trim();
    let val = trimmed.parse::<f64>().ok()?;
    if !val.is_finite() || !(0.25..=8.0).contains(&val) {
        return None;
    }
    let formatted = if trimmed.contains('.') || trimmed.contains('e') || trimmed.contains('E') {
        trimmed.to_string()
    } else {
        format!("{val:.1}")
    };
    Some((val, formatted))
}

fn parse_mode_supported_scales(mode_tail: &str) -> Vec<(f64, String)> {
    let dict_start = mode_tail.find('{').unwrap_or(mode_tail.len());
    let head = &mode_tail[..dict_start];
    let Some(open_br) = head.find('[') else {
        return Vec::new();
    };
    let Some(close_rel) = head[open_br + 1..].find(']') else {
        return Vec::new();
    };
    let inner = &head[open_br + 1..open_br + 1 + close_rel];
    inner
        .split(',')
        .filter_map(parse_mutter_scale_token)
        .collect()
}

fn parse_mutter_live_modes(raw: &str) -> BTreeMap<String, Vec<MutterLiveMode>> {
    let mut map: BTreeMap<String, Vec<MutterLiveMode>> = BTreeMap::new();
    let bytes = raw.as_bytes();
    let mut idx = 0usize;
    while let Some(rel) = raw[idx..].find("(('") {
        let start = idx + rel + 3;
        let Some(end_rel) = raw[start..].find('\'') else {
            break;
        };
        let connector = raw[start..start + end_rel].trim().to_string();
        idx = start + end_rel + 1;
        let chunk_end = raw[idx..]
            .find("(('")
            .map(|p| idx + p)
            .unwrap_or(bytes.len());
        let chunk = &raw[idx..chunk_end];
        let mut modes = Vec::new();
        let mut mpos = 0usize;
        while let Some(mrel) = chunk[mpos..].find("('") {
            let mstart = mpos + mrel + 2;
            let Some(mend_rel) = chunk[mstart..].find('\'') else {
                break;
            };
            let mode_id = &chunk[mstart..mstart + mend_rel];
            mpos = mstart + mend_rel + 1;
            if let Some((res_part, rate_part)) = mode_id.split_once('@') {
                if let Some((w_s, h_s)) = res_part.split_once('x') {
                    if let (Ok(w), Ok(h)) = (w_s.parse::<u32>(), h_s.parse::<u32>()) {
                        let fps = rate_part
                            .trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.')
                            .parse::<f64>()
                            .unwrap_or(60.0);
                        let tail = mode_tuple_tail(chunk, mpos);
                        let is_current = tail.contains("'is-current': <true>");
                        let supported_scales = parse_mode_supported_scales(tail);
                        modes.push(MutterLiveMode {
                            id: mode_id.to_string(),
                            width: w,
                            height: h,
                            fps,
                            is_current,
                            supported_scales,
                        });
                    }
                }
            }
        }
        if !modes.is_empty() {
            map.insert(connector, modes);
        }
    }
    map
}

fn resolve_mutter_live_mode<'a>(
    modes: &'a [MutterLiveMode],
    requested_mode_id: &str,
) -> Option<&'a MutterLiveMode> {
    if let Some(exact) = modes.iter().find(|m| m.id == requested_mode_id) {
        return Some(exact);
    }
    let (res_part, rate_part) = requested_mode_id.split_once('@')?;
    let (w_s, h_s) = res_part.split_once('x')?;
    let width = w_s.parse::<u32>().ok()?;
    let height = h_s.parse::<u32>().ok()?;
    let target_fps = rate_part
        .trim_end_matches(|c: char| !c.is_ascii_digit() && c != '.')
        .parse::<f64>()
        .ok()?;
    let mut best: Option<(&MutterLiveMode, f64)> = None;
    for m in modes.iter().filter(|m| m.width == width && m.height == height) {
        let diff = (m.fps - target_fps).abs();
        if diff <= 1.5 {
            match best {
                Some((_, best_diff)) if diff >= best_diff => {}
                _ => best = Some((m, diff)),
            }
        }
    }
    if let Some((m, _)) = best {
        return Some(m);
    }
    if let Some(current) = modes
        .iter()
        .find(|m| m.width == width && m.height == height && m.is_current)
    {
        eprintln!(
            "[piulink-linux-display] Mutter mode '{requested_mode_id}' not matched within 1.5Hz; falling back to current mode '{}' (effective_fps={:.3}, reason=no_close_fps_match)",
            current.id, current.fps
        );
        return Some(current);
    }
    if let Some(first) = modes.iter().find(|m| m.width == width && m.height == height) {
        eprintln!(
            "[piulink-linux-display] Mutter mode '{requested_mode_id}' not matched within 1.5Hz; falling back to first matching resolution mode '{}' (effective_fps={:.3}, reason=resolution_only_fallback)",
            first.id, first.fps
        );
        return Some(first);
    }
    None
}

fn snap_mutter_scale_for_mode<'a>(
    mode: &'a MutterLiveMode,
    requested_scale_raw: &str,
) -> Option<&'a str> {
    if mode.supported_scales.is_empty() {
        return None;
    }
    let (req_val, _) = parse_mutter_scale_token(requested_scale_raw)?;
    if let Some((_, exact)) = mode
        .supported_scales
        .iter()
        .find(|(_, s)| s == requested_scale_raw.trim())
    {
        return Some(exact.as_str());
    }
    mode.supported_scales
        .iter()
        .min_by(|(a, _), (b, _)| {
            (a - req_val)
                .abs()
                .partial_cmp(&(b - req_val).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(_, s)| s.as_str())
}

fn find_logical_monitor_scale_span(arg: &str, search_from: usize, list_start: usize) -> Option<(usize, usize)> {
    let slice = &arg[search_from..list_start];
    let tuple_open_rel = slice.rfind('(')?;
    let tuple_body_start = search_from + tuple_open_rel + 1;
    let header = &arg[tuple_body_start..list_start];
    let c1 = header.find(',')?;
    let c2_rel = header[c1 + 1..].find(',')?;
    let c2 = c1 + 1 + c2_rel;
    let c3_rel = header[c2 + 1..].find(',')?;
    let c3 = c2 + 1 + c3_rel;

    let raw_field = &header[c2 + 1..c3];
    let lead_ws = raw_field.len() - raw_field.trim_start().len();
    let trail_ws = raw_field.len() - raw_field.trim_end().len();
    let start = tuple_body_start + c2 + 1 + lead_ws;
    let end = tuple_body_start + c3 - trail_ws;
    (start < end).then_some((start, end))
}

fn rewrite_mutter_logical_monitors_modes(
    arg: &str,
    live_modes: &BTreeMap<String, Vec<MutterLiveMode>>,
) -> String {
    if live_modes.is_empty() || !arg.contains("[('") {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 32);
    let mut cursor = 0usize;
    while let Some(rel) = arg[cursor..].find("[('") {
        let start = cursor + rel;
        let conn_start = start + 3;
        let Some(conn_end_rel) = arg[conn_start..].find("', '") else {
            break;
        };
        let conn_end = conn_start + conn_end_rel;
        let connector = &arg[conn_start..conn_end];
        let mode_start = conn_end + 4;
        let Some(mode_end_rel) = arg[mode_start..].find('\'') else {
            break;
        };
        let mode_end = mode_start + mode_end_rel;
        let requested_mode = &arg[mode_start..mode_end];

        let resolved_live_mode = live_modes
            .get(connector)
            .and_then(|modes| resolve_mutter_live_mode(modes, requested_mode));

        if let Some(live_mode) = resolved_live_mode {
            if let Some((scale_start, scale_end)) =
                find_logical_monitor_scale_span(arg, cursor, start)
            {
                let requested_scale = &arg[scale_start..scale_end];
                if let Some(snapped_scale) = snap_mutter_scale_for_mode(live_mode, requested_scale)
                {
                    out.push_str(&arg[cursor..scale_start]);
                    out.push_str(snapped_scale);
                    out.push_str(&arg[scale_end..mode_start]);
                    out.push_str(&live_mode.id);
                    cursor = mode_end;
                    continue;
                }
            }
            out.push_str(&arg[cursor..mode_start]);
            out.push_str(&live_mode.id);
        } else {
            out.push_str(&arg[cursor..mode_start]);
            out.push_str(requested_mode);
        }
        cursor = mode_end;
    }
    out.push_str(&arg[cursor..]);
    out
}

/// Resolves any `__MUTTER_SERIAL__` placeholder and normalizes monitor mode IDs
/// against live `org.gnome.Mutter.DisplayConfig.GetCurrentState` output before
/// invoking `gdbus`.
pub fn resolve_mutter_command_args(
    plan: &DisplayCommandPlan,
    mutter_state_raw: Option<&str>,
) -> Result<Vec<String>> {
    let mut args = plan.args.clone();
    if plan.program != "gdbus" {
        return Ok(args);
    }
    let has_placeholder = args.iter().any(|a| a.contains(MUTTER_SERIAL_PLACEHOLDER));
    if has_placeholder {
        let serial = mutter_state_raw
            .and_then(parse_mutter_serial)
            .ok_or_else(|| {
                anyhow::anyhow!("failed to fetch current Mutter DisplayConfig serial via gdbus")
            })?;
        let serial_str = serial.to_string();
        for arg in &mut args {
            if arg.contains(MUTTER_SERIAL_PLACEHOLDER) {
                *arg = arg.replace(MUTTER_SERIAL_PLACEHOLDER, &serial_str);
            }
        }
    }
    if args.iter().any(|a| a.contains("ApplyMonitorsConfig")) {
        if let Some(raw) = mutter_state_raw {
            let live_modes = parse_mutter_live_modes(raw);
            if !live_modes.is_empty() {
                for arg in &mut args {
                    if arg.contains("[('") {
                        *arg = rewrite_mutter_logical_monitors_modes(arg, &live_modes);
                    }
                }
            }
        }
    }
    Ok(args)
}

fn format_mutter_logical_monitors(displays: &[LinuxDisplay]) -> String {
    let mut entries = Vec::with_capacity(displays.len());
    for (idx, d) in displays.iter().enumerate() {
        let is_primary = d.is_primary || (idx == 0 && !displays.iter().any(|x| x.is_primary));
        let mode_id = format!("{}x{}@{}.000", d.width, d.height, d.refresh_rate.max(30));
        let connector = d.connector.replace('\'', "");
        let scale_str = d
            .exact_scale
            .as_deref()
            .and_then(parse_mutter_scale_token)
            .filter(|(s, _)| (0.5..=4.0).contains(s))
            .map(|(_, formatted)| formatted)
            .unwrap_or_else(|| {
                let scale = d
                    .scale_percent
                    .filter(|&s| (50..=400).contains(&s))
                    .map(|s| f64::from(s) / 100.0)
                    .unwrap_or(1.0);
                if (scale - 1.0).abs() < 0.001 {
                    "1.0".to_string()
                } else {
                    format!("{scale:.2}")
                }
            });
        let transform = d.transform.unwrap_or(0);
        entries.push(format!(
            "({}, {}, {}, uint32 {}, {}, [('{}', '{}', {{}})])",
            d.bounds.x,
            d.bounds.y,
            scale_str,
            transform,
            if is_primary { "true" } else { "false" },
            connector,
            mode_id
        ));
    }
    format!("[{}]", entries.join(", "))
}

pub fn plan_mutter_apply_command(
    serial: Option<u32>,
    displays: &[LinuxDisplay],
) -> Option<DisplayCommandPlan> {
    if displays.is_empty() {
        return None;
    }
    let serial_arg = serial
        .map(|s| s.to_string())
        .unwrap_or_else(|| MUTTER_SERIAL_PLACEHOLDER.to_string());
    let logical_monitors = format_mutter_logical_monitors(displays);
    Some(DisplayCommandPlan {
        program: "gdbus".to_string(),
        args: vec![
            "call".to_string(),
            "--session".to_string(),
            "--dest".to_string(),
            "org.gnome.Mutter.DisplayConfig".to_string(),
            "--object-path".to_string(),
            "/org/gnome/Mutter/DisplayConfig".to_string(),
            "--method".to_string(),
            "org.gnome.Mutter.DisplayConfig.ApplyMonitorsConfig".to_string(),
            serial_arg,
            "1".to_string(),
            logical_monitors,
            "{}".to_string(),
        ],
    })
}

/// Discovers monitors from GNOME Mutter's `DisplayConfig` D-Bus interface on Wayland.
pub fn detect_mutter_displays() -> Vec<LinuxDisplay> {
    let Some(raw) = fetch_mutter_state_raw() else {
        return Vec::new();
    };
    parse_mutter_display_state(&raw)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VirtualDisplayPref {
    width: u32,
    height: u32,
    fps: u32,
}

fn virtual_display_pref_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("piulink-linux").join("virtual-display.json"))
}

fn legacy_virtual_display_pref_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".config"))
        })?;
    Some(base.join("piulink-host").join("virtual-display.json"))
}

fn load_virtual_display_pref() -> VirtualDisplayPref {
    virtual_display_pref_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .or_else(|| legacy_virtual_display_pref_path().and_then(|p| fs::read_to_string(p).ok()))
        .and_then(|s| serde_json::from_str::<VirtualDisplayPref>(&s).ok())
        .unwrap_or(VirtualDisplayPref {
            width: 1920,
            height: 1080,
            fps: 60,
        })
}

fn save_virtual_display_pref(pref: &VirtualDisplayPref) {
    if let Some(p) = virtual_display_pref_path() {
        if let Ok(bytes) = serde_json::to_vec_pretty(pref) {
            let _ = write_atomic_private(&p, &bytes);
        }
    }
}

/// Scans `/sys/class/drm/card*-Virtual-*` connectors created by Linux `vkms` (or `evdi`).
pub fn detect_drm_virtual_displays() -> Vec<LinuxDisplay> {
    let drm_dir = Path::new("/sys/class/drm");
    let Ok(entries) = fs::read_dir(drm_dir) else {
        return Vec::new();
    };
    let pref = load_virtual_display_pref();
    let mut results = Vec::new();
    let mut connectors: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if name.contains("-Virtual-") {
                Some((name, e.path()))
            } else {
                None
            }
        })
        .collect();
    connectors.sort_by(|a, b| a.0.cmp(&b.0));

    for (entry_name, path) in connectors {
        let status = fs::read_to_string(path.join("status"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if status != "connected" {
            continue;
        }
        let connector = entry_name
            .split_once('-')
            .map(|(_, c)| c.to_string())
            .unwrap_or_else(|| entry_name.clone());
        let raw_modes = fs::read_to_string(path.join("modes")).unwrap_or_default();
        let mut modes = Vec::new();
        for line in raw_modes.lines() {
            let trimmed = line.trim();
            if let Some((w_s, h_s)) = trimmed.split_once('x') {
                if let (Ok(w), Ok(h)) = (w_s.parse::<u32>(), h_s.parse::<u32>()) {
                    if w >= 640 && h >= 480 {
                        let m = DisplayMode {
                            width: w,
                            height: h,
                            fps: pref.fps.clamp(30, 240),
                        };
                        if !modes.contains(&m) {
                            modes.push(m);
                        }
                    }
                }
            }
        }
        let chosen_mode = modes
            .iter()
            .find(|m| m.width == pref.width && m.height == pref.height)
            .cloned()
            .or_else(|| modes.iter().find(|m| m.width == 1920 && m.height == 1080).cloned())
            .or_else(|| modes.first().cloned())
            .unwrap_or(DisplayMode {
                width: pref.width,
                height: pref.height,
                fps: pref.fps,
            });
        if modes.is_empty() {
            modes.push(chosen_mode.clone());
        }
        let idx = results.len() as u32;
        results.push(LinuxDisplay {
            capture_index: idx,
            capture_output: idx.to_string(),
            device_id: format!("linux-vkms-{connector}"),
            name: format!("PiuLink 超级屏 ({connector})"),
            connector,
            backend: DisplayBackend::DrmVirtual,
            is_primary: false,
            is_virtual: true,
            width: chosen_mode.width,
            height: chosen_mode.height,
            refresh_rate: chosen_mode.fps,
            bounds: DisplayBounds {
                x: 0,
                y: 0,
                width: chosen_mode.width,
                height: chosen_mode.height,
            },
            scale_percent: None,
            exact_scale: None,
            transform: None,
            modes,
        });
    }
    results
}

pub fn vkms_module_loaded() -> bool {
    Path::new("/sys/module/vkms").exists()
}

pub fn vkms_module_available() -> bool {
    if vkms_module_loaded() {
        return true;
    }
    let mut cmd = Command::new("modinfo");
    cmd.arg("vkms");
    run_command_with_timeout(cmd, Duration::from_secs(2))
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn run_privileged_modprobe(args: &[&str]) -> Result<()> {
    let is_root = fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("Uid:"))
                .and_then(|l| l.split_whitespace().nth(2))
                .map(|euid| euid == "0")
        })
        .unwrap_or(false);

    if is_root {
        let mut cmd = Command::new("modprobe");
        cmd.args(args);
        let out = run_command_with_timeout(cmd, Duration::from_secs(5))
            .ok_or_else(|| anyhow::anyhow!("modprobe timed out"))?;
        if out.status.success() {
            return Ok(());
        }
        bail!(
            "modprobe {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }

    let mut sudo_cmd = Command::new("sudo");
    sudo_cmd.arg("-n").arg("modprobe").args(args);
    if let Some(out) = run_command_with_timeout(sudo_cmd, Duration::from_secs(5)) {
        if out.status.success() {
            return Ok(());
        }
    }

    if (std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some())
        && has_active_polkit_agent()
    {
        let mut pk_cmd = Command::new("pkexec");
        pk_cmd.arg("modprobe").args(args);
        if let Some(out) = run_command_with_timeout(pk_cmd, Duration::from_secs(12)) {
            if out.status.success() {
                return Ok(());
            }
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if !err.is_empty() {
                bail!("pkexec modprobe 失败：{err}");
            }
        }
    }

    bail!(
        "加载/卸载 Linux 内核虚拟屏模块 (vkms) 需要管理员权限。请在终端执行一次 `sudo modprobe {}` 或配置 sudoers 免密权限后重试。",
        args.join(" ")
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VirtualDisplayStatus {
    pub available: bool,
    pub active: bool,
    pub module_loaded: bool,
    pub backend: String,
    pub preferred_width: u32,
    pub preferred_height: u32,
    pub preferred_fps: u32,
    pub displays: Vec<LinuxDisplay>,
    pub message: String,
}

pub fn virtual_display_status() -> VirtualDisplayStatus {
    let available = vkms_module_available();
    let module_loaded = vkms_module_loaded();
    let displays = detect_drm_virtual_displays();
    let active = !displays.is_empty();
    let pref = load_virtual_display_pref();
    let message = if active && module_loaded {
        format!(
            "Linux 内核虚拟屏 (VKMS) 已就绪：{} 块虚拟屏运行中（目标 {}×{} @ {}Hz）",
            displays.len(),
            pref.width,
            pref.height,
            pref.fps
        )
    } else if active {
        format!(
            "检测到 {} 块通用 DRM 虚拟屏连接器运行中（目标 {}×{} @ {}Hz，vkms 模块未加载）",
            displays.len(),
            pref.width,
            pref.height,
            pref.fps
        )
    } else if available && module_loaded {
        "VKMS 内核虚拟屏驱动已加载，点击「创建虚拟屏」即可挂载超级屏。".to_string()
    } else if available {
        "检测到 vkms 内核模块但尚未加载（加载内核模块需要 root/sudo 权限，可执行 sudo modprobe vkms 后启用超级屏）。".to_string()
    } else {
        "当前内核未检测到 vkms 虚拟屏模块，可安装 linux-modules-extra 后使用 sudo modprobe vkms 启用。".to_string()
    };
    VirtualDisplayStatus {
        available,
        active,
        module_loaded,
        backend: "vkms".to_string(),
        preferred_width: pref.width,
        preferred_height: pref.height,
        preferred_fps: pref.fps,
        displays,
        message,
    }
}

fn resolve_effective_backend(
    backend: DisplayBackend,
    has_x11: bool,
    has_wayland: bool,
    has_niri: bool,
) -> DisplayBackend {
    match backend {
        DisplayBackend::X11 => DisplayBackend::X11,
        DisplayBackend::Niri => DisplayBackend::Niri,
        DisplayBackend::Mutter => DisplayBackend::Mutter,
        DisplayBackend::DrmVirtual => {
            if has_niri {
                DisplayBackend::Niri
            } else if has_wayland {
                DisplayBackend::Mutter
            } else if has_x11 {
                DisplayBackend::X11
            } else {
                DisplayBackend::DrmVirtual
            }
        }
        DisplayBackend::Headless => {
            if has_x11 && !has_wayland && !has_niri {
                DisplayBackend::X11
            } else {
                DisplayBackend::Headless
            }
        }
    }
}

/// Plans backend commands to apply target resolution & refresh rate to a newly created
/// virtual display connector on X11, Niri, or GNOME Mutter.
pub fn plan_virtual_display_mode_commands(
    backend: DisplayBackend,
    displays: &[LinuxDisplay],
    connector: &str,
    width: u32,
    height: u32,
    fps: u32,
) -> Vec<DisplayCommandPlan> {
    match backend {
        DisplayBackend::X11 => vec![DisplayCommandPlan {
            program: "xrandr".to_string(),
            args: vec![
                "--output".to_string(),
                connector.to_string(),
                "--mode".to_string(),
                format!("{width}x{height}"),
                "--rate".to_string(),
                fps.to_string(),
            ],
        }],
        DisplayBackend::Niri => vec![
            DisplayCommandPlan {
                program: "niri".to_string(),
                args: vec![
                    "msg".to_string(),
                    "output".to_string(),
                    connector.to_string(),
                    "on".to_string(),
                ],
            },
            DisplayCommandPlan {
                program: "niri".to_string(),
                args: vec![
                    "msg".to_string(),
                    "output".to_string(),
                    connector.to_string(),
                    "mode".to_string(),
                    format!("{width}x{height}@{fps}"),
                ],
            },
        ],
        DisplayBackend::Mutter => {
            let mut updated: Vec<LinuxDisplay> = displays.to_vec();
            let mut matched = false;
            for d in &mut updated {
                if d.connector.eq_ignore_ascii_case(connector) {
                    d.width = width;
                    d.height = height;
                    d.refresh_rate = fps;
                    d.bounds.width = width;
                    d.bounds.height = height;
                    matched = true;
                }
            }
            if !matched {
                let next_x = updated
                    .iter()
                    .map(|d| d.bounds.x + d.bounds.width as i32)
                    .max()
                    .unwrap_or(0);
                updated.push(LinuxDisplay {
                    capture_index: updated.len() as u32,
                    capture_output: updated.len().to_string(),
                    device_id: format!("linux-vkms-{connector}"),
                    name: format!("PiuLink 超级屏 ({connector})"),
                    connector: connector.to_string(),
                    backend: DisplayBackend::Mutter,
                    is_primary: updated.is_empty(),
                    is_virtual: true,
                    width,
                    height,
                    refresh_rate: fps,
                    bounds: DisplayBounds {
                        x: next_x,
                        y: 0,
                        width,
                        height,
                    },
                    scale_percent: None,
                    exact_scale: None,
                    transform: None,
                    modes: vec![DisplayMode { width, height, fps }],
                });
            }
            reflow_mutter_sibling_x(&mut updated);
            plan_mutter_apply_command(None, &updated)
                .into_iter()
                .collect()
        }
        DisplayBackend::DrmVirtual | DisplayBackend::Headless => Vec::new(),
    }
}

pub fn create_virtual_display(width: u32, height: u32, fps: u32) -> Result<VirtualDisplayStatus> {
    if !vkms_module_available() {
        bail!("当前 Linux 内核未安装 vkms 虚拟屏驱动模块（modinfo vkms 失败）");
    }
    let pref = VirtualDisplayPref {
        width: width.clamp(640, 7680),
        height: height.clamp(480, 4320),
        fps: fps.clamp(30, 240),
    };
    save_virtual_display_pref(&pref);

    if !vkms_module_loaded() {
        run_privileged_modprobe(&["vkms"])?;
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if !detect_drm_virtual_displays().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(120));
    }

    let mut status = virtual_display_status();
    if !status.active {
        bail!("vkms 模块已加载，但未检测到 /sys/class/drm/card*-Virtual-* 连接器");
    }

    // Apply the requested resolution and refresh rate through the active compositor backend
    // (Niri / GNOME Mutter D-Bus / X11 xrandr) instead of only saving the preference file.
    if let Some(vdisp) = status.displays.first() {
        let has_niri = std::env::var("PIULINK_CAPTURE_BACKEND").ok().as_deref() == Some("niri")
            || std::env::var_os("NIRI_SOCKET").is_some();
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let has_x11 = std::env::var_os("DISPLAY").is_some();
        let active_displays = detect_displays_or_fallback();
        let active_backend = active_displays
            .iter()
            .find(|d| d.connector.eq_ignore_ascii_case(&vdisp.connector))
            .map(|d| resolve_effective_backend(d.backend, has_x11, has_wayland, has_niri))
            .unwrap_or_else(|| {
                resolve_effective_backend(DisplayBackend::DrmVirtual, has_x11, has_wayland, has_niri)
            });

        let plans = plan_virtual_display_mode_commands(
            active_backend,
            &active_displays,
            &vdisp.connector,
            pref.width,
            pref.height,
            pref.fps,
        );
        let mut apply_err: Option<String> = None;
        for plan in &plans {
            if let Err(err) = execute_display_command(plan) {
                apply_err = Some(err.to_string());
                break;
            }
        }
        status = virtual_display_status();
        if let Some(err) = apply_err {
            status.message = format!(
                "{}（已应用模式偏好，但合成器模式切换返回警告：{err}）",
                status.message
            );
        }
    }

    Ok(status)
}

pub fn remove_virtual_display() -> Result<VirtualDisplayStatus> {
    if vkms_module_loaded() {
        run_privileged_modprobe(&["-r", "vkms"])?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if detect_drm_virtual_displays().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
    }
    Ok(virtual_display_status())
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
        scale_percent: None,
        exact_scale: None,
        transform: None,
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

fn has_active_polkit_agent() -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(entries) = fs::read_dir("/proc") else {
            return false;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            if !s.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            if let Ok(comm) = fs::read_to_string(entry.path().join("comm")) {
                let lower = comm.trim().to_ascii_lowercase();
                if lower == "polkitd" {
                    continue;
                }
                if lower.contains("polkit")
                    || lower.contains("policykit")
                    || lower == "gnome-shell"
                {
                    return true;
                }
            }
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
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

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_proc_stat_starttime(stat: &str) -> Option<u64> {
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 1..)?;
    rest.split_whitespace().nth(19)?.parse::<u64>().ok()
}

fn read_proc_starttime(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_proc_stat_starttime(&stat)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

fn format_lock_owner_token(pid: u32, starttime: Option<u64>) -> String {
    match starttime {
        Some(st) if st > 0 => format!("{pid}:{st}"),
        _ => pid.to_string(),
    }
}

fn is_lock_holder_dead(contents: &str) -> bool {
    let trimmed = contents.trim();
    let (pid_part, start_part) = match trimmed.split_once(':') {
        Some((p, s)) => (p, Some(s)),
        None => (trimmed, None),
    };
    let Ok(pid) = pid_part.parse::<u32>() else {
        return false;
    };
    if is_pid_dead(pid) {
        return true;
    }
    if let Some(expected_start) = start_part.and_then(|s| s.parse::<u64>().ok()) {
        if expected_start > 0 {
            if let Some(actual_start) = read_proc_starttime(pid) {
                if actual_start != expected_start {
                    return true;
                }
            }
        }
    }
    false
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
                    let pid = std::process::id();
                    let token = format_lock_owner_token(pid, read_proc_starttime(pid));
                    let _ = write!(file, "{token}");
                    return Ok(JournalLockGuard { lock_path });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = match fs::read_to_string(&lock_path) {
                        Ok(contents) => {
                            if contents.trim().split(':').next().and_then(|p| p.parse::<u32>().ok()).is_some() {
                                is_lock_holder_dead(&contents)
                            } else {
                                fs::metadata(&lock_path)
                                    .and_then(|m| m.modified())
                                    .ok()
                                    .and_then(|t| t.elapsed().ok())
                                    .is_some_and(|age| age > Duration::from_secs(60))
                            }
                        }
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
    let args = if plan.program == "gdbus"
        && (plan
            .args
            .iter()
            .any(|a| a.contains(MUTTER_SERIAL_PLACEHOLDER))
            || plan.args.iter().any(|a| a.contains("ApplyMonitorsConfig")))
    {
        resolve_mutter_command_args(plan, fetch_mutter_state_raw().as_deref())?
    } else {
        plan.args.clone()
    };
    let mut cmd = Command::new(&plan.program);
    cmd.args(&args);
    if plan.program == "gdbus" {
        if let Some(addr) = resolve_session_dbus_address() {
            cmd.env("DBUS_SESSION_BUS_ADDRESS", addr);
        }
    }
    let output = run_command_with_timeout(cmd, DISPLAY_SUBPROCESS_TIMEOUT).ok_or_else(|| {
        anyhow::anyhow!(
            "failed to spawn or timed out running {} {:?}",
            plan.program,
            args
        )
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "{} {:?} exited with {}: {}",
            plan.program,
            args,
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
    let has_x11 = std::env::var_os("DISPLAY").is_some();
    let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let has_niri = std::env::var("PIULINK_CAPTURE_BACKEND").ok().as_deref() == Some("niri")
        || std::env::var_os("NIRI_SOCKET").is_some();
    plan_restore_commands_for_env(backend, displays, has_x11, has_wayland, has_niri)
}

pub fn plan_restore_commands_for_env(
    backend: DisplayBackend,
    displays: &[LinuxDisplay],
    has_x11: bool,
    has_wayland: bool,
    has_niri: bool,
) -> Vec<DisplayCommandPlan> {
    let mut commands = Vec::new();
    let effective = resolve_effective_backend(backend, has_x11, has_wayland, has_niri);
    match effective {
        DisplayBackend::X11 => {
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
        DisplayBackend::Mutter => {
            if let Some(plan) = plan_mutter_apply_command(None, displays) {
                commands.push(plan);
            }
        }
        DisplayBackend::DrmVirtual | DisplayBackend::Headless => {}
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
    if display.backend == DisplayBackend::Headless && display.is_virtual {
        // A synthetic source has no physical connector to reconfigure. Only
        // accept a complete advertised mode, never a width/height cross-product.
        let width = req.width.unwrap_or(display.width);
        let height = req.height.unwrap_or(display.height);
        let fps = req.fps.filter(|&f| f > 0).unwrap_or(display.refresh_rate);
        if display.modes.iter().any(|m| m.width == width && m.height == height && m.fps == fps) {
            return Ok(());
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_display(connector: &str, backend: DisplayBackend, is_virtual: bool) -> LinuxDisplay {
        LinuxDisplay {
            capture_index: 0,
            capture_output: "0".to_string(),
            device_id: format!("linux-{connector}"),
            name: connector.to_string(),
            connector: connector.to_string(),
            backend,
            is_primary: true,
            is_virtual,
            width: 1920,
            height: 1080,
            refresh_rate: 60,
            bounds: DisplayBounds {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            scale_percent: None,
            exact_scale: None,
            transform: None,
            modes: vec![DisplayMode {
                width: 1920,
                height: 1080,
                fps: 60,
            }],
        }
    }

    #[test]
    fn parse_mutter_serial_reads_leading_uint32() {
        assert_eq!(parse_mutter_serial("(uint32 42, [], [], {})"), Some(42));
        assert_eq!(parse_mutter_serial("(7, [], [], {})"), Some(7));
        assert_eq!(parse_mutter_serial("invalid"), None);
    }

    #[test]
    fn restore_commands_separate_x11_from_wayland_mutter_niri_and_drm() {
        let mutter_disp = sample_display("DP-1", DisplayBackend::Mutter, false);
        let mutter_cmds =
            plan_restore_commands_for_env(DisplayBackend::Mutter, &[mutter_disp], false, true, false);
        assert_eq!(mutter_cmds.len(), 1);
        assert_eq!(mutter_cmds[0].program, "gdbus");
        assert!(mutter_cmds[0]
            .args
            .iter()
            .any(|a| a.contains("ApplyMonitorsConfig")));

        let drm_disp = sample_display("Virtual-1", DisplayBackend::DrmVirtual, true);
        // Pure headless DRM (no X11, no Wayland, no Niri) must never emit xrandr
        let headless_drm = plan_restore_commands_for_env(
            DisplayBackend::DrmVirtual,
            std::slice::from_ref(&drm_disp),
            false,
            false,
            false,
        );
        assert!(headless_drm.is_empty());

        // DRM on Wayland/Mutter must emit gdbus, not xrandr
        let wayland_drm = plan_restore_commands_for_env(
            DisplayBackend::DrmVirtual,
            std::slice::from_ref(&drm_disp),
            false,
            true,
            false,
        );
        assert_eq!(wayland_drm.len(), 1);
        assert_eq!(wayland_drm[0].program, "gdbus");

        // DRM on X11 emits xrandr
        let x11_drm =
            plan_restore_commands_for_env(DisplayBackend::DrmVirtual, &[drm_disp], true, false, false);
        assert_eq!(x11_drm.len(), 1);
        assert_eq!(x11_drm[0].program, "xrandr");
    }

    #[test]
    fn virtual_display_mode_planner_targets_active_backend() {
        let vdisp = sample_display("Virtual-1", DisplayBackend::DrmVirtual, true);

        let x11 = plan_virtual_display_mode_commands(
            DisplayBackend::X11,
            std::slice::from_ref(&vdisp),
            "Virtual-1",
            2560,
            1440,
            120,
        );
        assert_eq!(x11.len(), 1);
        assert_eq!(x11[0].program, "xrandr");
        assert!(x11[0].args.contains(&"2560x1440".to_string()));
        assert!(x11[0].args.contains(&"120".to_string()));

        let niri = plan_virtual_display_mode_commands(
            DisplayBackend::Niri,
            std::slice::from_ref(&vdisp),
            "Virtual-1",
            2560,
            1440,
            120,
        );
        assert_eq!(niri.len(), 2);
        assert_eq!(niri[1].program, "niri");
        assert!(niri[1].args.contains(&"2560x1440@120".to_string()));

        let mutter = plan_virtual_display_mode_commands(
            DisplayBackend::Mutter,
            std::slice::from_ref(&vdisp),
            "Virtual-1",
            2560,
            1440,
            120,
        );
        assert_eq!(mutter.len(), 1);
        assert_eq!(mutter[0].program, "gdbus");
        assert!(mutter[0]
            .args
            .iter()
            .any(|a| a.contains("2560x1440@120.000")));
    }

    #[test]
    fn proc_stat_starttime_parser_handles_comm_with_spaces_and_parens() {
        let fake_stat = "4242 (my (odd) process) S 1 4242 4242 0 -1 4194304 100 0 0 0 12 3 0 0 20 0 1 0 9876543 1024 10";
        assert_eq!(parse_proc_stat_starttime(fake_stat), Some(9876543));
        assert_eq!(format_lock_owner_token(4242, Some(9876543)), "4242:9876543");
    }

    #[test]
    fn resolve_mutter_command_args_substitutes_serial_and_matches_fractional_mode_id() {
        let disp = sample_display("HDMI-1", DisplayBackend::Mutter, false);
        let plan = plan_mutter_apply_command(None, &[disp]).expect("mutter plan");
        assert!(plan.args.iter().any(|a| a == MUTTER_SERIAL_PLACEHOLDER));

        let fake_state = "(uint32 19, [(('HDMI-1', 'DEL', 'Dell', '0'), [('1920x1080@59.999', 1920, 1080, 59.999, 1.0, [1.0], {'is-current': <true>})], {})], [], {})";
        let resolved = resolve_mutter_command_args(&plan, Some(fake_state)).expect("resolved args");
        assert!(
            !resolved.iter().any(|a| a.contains(MUTTER_SERIAL_PLACEHOLDER)),
            "placeholder must be substituted: {resolved:?}"
        );
        assert!(resolved.iter().any(|a| a == "19"), "serial=19 missing: {resolved:?}");
        assert!(
            resolved.iter().any(|a| a.contains("'1920x1080@59.999'")),
            "expected live fractional mode id in {resolved:?}"
        );
    }

    #[test]
    fn reflow_mutter_sibling_x_preserves_vertically_stacked_monitors() {
        let mut top = sample_display("DP-1", DisplayBackend::Mutter, false);
        top.bounds = DisplayBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut bottom = sample_display("HDMI-1", DisplayBackend::Mutter, false);
        bottom.is_primary = false;
        bottom.bounds = DisplayBounds {
            x: 0,
            y: 1080,
            width: 1920,
            height: 1080,
        };
        let mut displays = vec![top, bottom];
        reflow_mutter_sibling_x(&mut displays);
        assert_eq!(displays[0].bounds.x, 0);
        assert_eq!(displays[0].bounds.y, 0);
        assert_eq!(displays[1].bounds.x, 0);
        assert_eq!(displays[1].bounds.y, 1080);
    }

    #[test]
    fn reflow_mutter_sibling_x_pushes_vertically_overlapping_monitors_downward() {
        let mut top = sample_display("DP-1", DisplayBackend::Mutter, false);
        top.width = 1920;
        top.height = 1440;
        top.bounds = DisplayBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1440,
        };
        let mut bottom = sample_display("HDMI-1", DisplayBackend::Mutter, false);
        bottom.is_primary = false;
        bottom.width = 1920;
        bottom.height = 1080;
        bottom.bounds = DisplayBounds {
            x: 0,
            y: 1080,
            width: 1920,
            height: 1080,
        };
        let mut displays = vec![top, bottom];
        reflow_mutter_sibling_x(&mut displays);
        assert_eq!(displays[0].bounds.x, 0);
        assert_eq!(displays[0].bounds.y, 0);
        assert_eq!(displays[1].bounds.x, 0);
        assert_eq!(displays[1].bounds.y, 1440);
    }

    #[test]
    fn reflow_mutter_sibling_x_pushes_horizontally_overlapping_monitors_apart() {
        let mut left = sample_display("DP-1", DisplayBackend::Mutter, false);
        left.bounds = DisplayBounds {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut right = sample_display("HDMI-1", DisplayBackend::Mutter, false);
        right.is_primary = false;
        right.bounds = DisplayBounds {
            x: 1000,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let mut displays = vec![left, right];
        reflow_mutter_sibling_x(&mut displays);
        assert_eq!(displays[0].bounds.x, 0);
        assert_eq!(displays[1].bounds.x, 1920);
    }

    #[test]
    fn parse_mutter_display_state_clears_default_primary_when_logical_primary_differs() {
        let raw = "(uint32 5, [\
            (('DP-1', 'DEL', 'Dell', '1'), [('1920x1080@60.000', 1920, 1080, 60.0, 1.0, [1.0], {'is-current': <true>})], {}),\
            (('HDMI-1', 'DEL', 'Dell', '2'), [('1920x1080@60.000', 1920, 1080, 60.0, 1.0, [1.0], {'is-current': <true>})], {})\
        ], [\
            (1920, 0, 1.0, uint32 0, true, [('HDMI-1', 'DEL', 'Dell', '2')], {})\
        ], {})";
        let displays = parse_mutter_display_state(raw);
        assert_eq!(displays.len(), 2);
        assert!(!displays[0].is_primary, "DP-1 should not remain primary");
        assert!(displays[1].is_primary, "HDMI-1 should be the sole primary");
    }

    #[test]
    fn resolve_mutter_command_args_fails_without_valid_mutter_state() {
        let disp = sample_display("DP-1", DisplayBackend::Mutter, false);
        let plan = plan_mutter_apply_command(None, &[disp]).expect("mutter plan");
        assert!(resolve_mutter_command_args(&plan, None).is_err());
        assert!(resolve_mutter_command_args(&plan, Some("malformed")).is_err());
    }

    #[test]
    fn mutter_fractional_scale_preserves_exact_f64_and_snaps_legacy_rounded_or_switched_modes() {
        let live_state = "(uint32 1, [\
            (('eDP-1', 'CSO', '0x076d', '0x00000000'), [\
                ('2560x1600@59.994', 2560, 1600, 59.993923187255859, 1.6666666269302368, [1.0, 1.25, 1.3333333730697632, 1.6666666269302368, 2.0, 2.5, 2.6666667461395264, 3.3333332538604736], {'is-current': <true>, 'is-preferred': <true>}),\
                ('1280x720@59.994', 1280, 720, 59.993923187255859, 1.0, [1.0, 1.25, 1.3333333730697632], {})\
            ], {})\
        ], [\
            (0, 0, 1.6666666269302368, uint32 0, true, [('eDP-1', 'CSO', '0x076d', '0x00000000')], @a{sv} {})\
        ], {})";

        let parsed = parse_mutter_display_state(live_state);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].scale_percent, Some(167));
        assert_eq!(
            parsed[0].exact_scale.as_deref(),
            Some("1.6666666269302368")
        );
        assert_eq!(
            mutter_effective_dim(2560, parsed[0].scale_percent, parsed[0].exact_scale.as_deref()),
            1536
        );

        let fresh_plan = plan_mutter_apply_command(None, &parsed).unwrap();
        assert!(
            fresh_plan.args[10].contains("1.6666666269302368"),
            "fresh plan must preserve exact scale: {:?}",
            fresh_plan.args
        );
        let fresh_resolved = resolve_mutter_command_args(&fresh_plan, Some(live_state)).unwrap();
        assert_eq!(
            fresh_resolved[10],
            "[(0, 0, 1.6666666269302368, uint32 0, true, [('eDP-1', '2560x1600@59.994', {})])]"
        );

        let mut legacy_disp = parsed[0].clone();
        legacy_disp.exact_scale = None;
        let legacy_plan = plan_mutter_apply_command(None, &[legacy_disp]).unwrap();
        assert!(legacy_plan.args[10].contains("1.67"));
        let legacy_resolved = resolve_mutter_command_args(&legacy_plan, Some(live_state)).unwrap();
        assert_eq!(
            legacy_resolved[10],
            "[(0, 0, 1.6666666269302368, uint32 0, true, [('eDP-1', '2560x1600@59.994', {})])]"
        );

        let mut switched_disp = parsed[0].clone();
        switched_disp.width = 1280;
        switched_disp.height = 720;
        let switch_plan = plan_mutter_apply_command(None, &[switched_disp]).unwrap();
        let switch_resolved = resolve_mutter_command_args(&switch_plan, Some(live_state)).unwrap();
        assert_eq!(
            switch_resolved[10],
            "[(0, 0, 1.3333333730697632, uint32 0, true, [('eDP-1', '1280x720@59.994', {})])]"
        );
    }
}
