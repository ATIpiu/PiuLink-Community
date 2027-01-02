use super::paths::{
    app_support_dir, custom_port_json_path, custom_shortcuts_json_path, host_onboarding_json_path,
    host_profile_dir, hosts_json_path, notices_json_path, rendezvous_servers_json_path,
};
use crate::state::{
    AppleAppState, DeviceEntry, KeyMapPreset, KeyMappingRule, RouteEntry, StreamSettingsState,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Crash-safe atomic file writer with `0o600` permissions (Unix), `File::sync_all()`,
/// atomic rename, and parent-directory fsync (Unix).
pub(crate) fn atomic_write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let Some(parent) = path.parent() else {
        return Err("无效的配置路径。".into());
    };
    fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let tmp = parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入临时配置文件失败：{e}"));
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("原子替换配置文件失败：{e}"));
    }
    #[cfg(unix)]
    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Evaluates whether this macOS Host launch is a genuine first-time installation.
/// Existing installations upgrading to this version are silently marked completed and skipped.
pub fn evaluate_host_onboarding_first_install() -> bool {
    let path = host_onboarding_json_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
            if let Some(done) = val.get("completed").and_then(Value::as_bool) {
                return !done;
            }
        }
    }

    let host_dir = host_profile_dir();
    let has_prior_state = hosts_json_path().exists()
        || rendezvous_servers_json_path().exists()
        || host_dir.join("host.conf").exists()
        || host_dir.join("device-access.json").exists()
        || host_dir.join("device_access.json").exists();

    if has_prior_state {
        let _ = write_host_onboarding_completed(true);
        false
    } else {
        let _ = write_host_onboarding_completed(false);
        true
    }
}

pub fn write_host_onboarding_completed(completed: bool) -> Result<(), String> {
    let path = host_onboarding_json_path();
    let serialized = serde_json::to_string_pretty(&json!({ "completed": completed }))
        .map_err(|e| format!("序列化新手引导状态失败：{e}"))?;
    atomic_write_private(&path, (serialized + "\n").as_bytes())
}

pub fn load_rendezvous_servers() -> Vec<String> {
    let path = rendezvous_servers_json_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return crate::state::default_rendezvous_servers();
    };
    let migrate = |list: Vec<String>| -> Vec<String> {
        let normalized = crate::state::normalize_rendezvous_server_list(&list);
        if normalized.as_slice()
            == [
                "https://47.93.41.226:8443/piulink/",
                "https://atipiu.org:8443/piulink/",
            ]
        {
            return crate::state::default_rendezvous_servers();
        }
        normalized
    };
    if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) {
        return migrate(list);
    }
    if let Ok(val) = serde_json::from_str::<Value>(&raw) {
        if let Some(arr) = val.get("servers").and_then(Value::as_array) {
            let list: Vec<String> = arr
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect();
            return migrate(list);
        }
    }
    crate::state::default_rendezvous_servers()
}

pub fn save_rendezvous_servers(servers: &[String]) -> Result<(), String> {
    let normalized = crate::state::normalize_rendezvous_server_list(servers);
    let path = rendezvous_servers_json_path();
    let serialized = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("序列化打洞服务器列表失败：{e}"))?;
    atomic_write_private(&path, (serialized + "\n").as_bytes())
}

pub fn load_custom_port() -> Option<u16> {
    let path = custom_port_json_path();
    let raw = fs::read_to_string(&path).ok()?;
    let val = serde_json::from_str::<Value>(&raw).ok()?;
    let port = val
        .get("port")
        .and_then(Value::as_u64)
        .filter(|&p| p <= u16::MAX as u64)
        .map(|p| p as u16)?;
    crate::actions::AppleAppController::host_port_valid(port).then_some(port)
}

pub fn save_custom_port(port: Option<u16>) -> Result<(), String> {
    let path = custom_port_json_path();
    match port {
        Some(p) => {
            if !crate::actions::AppleAppController::host_port_valid(p) {
                return Err("请输入 1029–65514 之间且不与服务冲突的端口。".into());
            }
            let serialized = serde_json::to_string_pretty(&json!({ "port": p }))
                .map_err(|e| format!("序列化自定义发现端口失败：{e}"))?;
            atomic_write_private(&path, (serialized + "\n").as_bytes())
        }
        None => match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("清除自定义发现端口失败：{e}")),
        },
    }
}

pub fn load_notices_state() -> (Vec<String>, String) {
    let path = notices_json_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return (Vec::new(), String::new());
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return (Vec::new(), String::new());
    };
    let dismissed = val
        .get("dismissedAnnouncements")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 64)
                .map(ToOwned::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let skipped = val
        .get("skippedUpdateVersion")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_owned();
    (dismissed, skipped)
}

pub fn save_notices_state(dismissed: &[String], skipped_version: &str) -> Result<(), String> {
    let path = notices_json_path();
    let serialized = serde_json::to_string_pretty(&json!({
        "dismissedAnnouncements": dismissed,
        "skippedUpdateVersion": skipped_version.trim(),
    }))
    .map_err(|e| format!("序列化通知偏好失败：{e}"))?;
    atomic_write_private(&path, (serialized + "\n").as_bytes())
}

fn dom_keycode_to_vk(code: &str) -> u16 {
    let c = code.trim();
    if let Some(ch) = c.strip_prefix("Key").and_then(|s| s.bytes().next()) {
        if c.len() == 4 && ch.is_ascii_alphabetic() {
            return u16::from(ch.to_ascii_uppercase());
        }
    }
    if let Some(d) = c.strip_prefix("Digit").and_then(|s| s.bytes().next()) {
        if c.len() == 6 && d.is_ascii_digit() {
            return u16::from(d);
        }
    }
    if let Some(fnum) = c.strip_prefix('F').and_then(|s| s.parse::<u16>().ok()) {
        if (1..=12).contains(&fnum) {
            return 0x6F + fnum;
        }
    }
    match c {
        "Escape" => 0x1B,
        "Tab" => 0x09,
        "Enter" => 0x0D,
        "Space" => 0x20,
        "Backspace" => 0x08,
        "Delete" => 0x2E,
        "Insert" => 0x2D,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "PrintScreen" => 0x2C,
        "ArrowUp" => 0x26,
        "ArrowDown" => 0x28,
        "ArrowLeft" => 0x25,
        "ArrowRight" => 0x27,
        _ => 0,
    }
}

/// Persists custom shortcuts from MatteWorkspace into the shared `custom_shortcuts.json`
/// consumed by native `MacStreamBar`, bridging DOM keycodes and Win32 VK/modifier masks.
pub fn save_custom_shortcuts_json(raw: &Value) -> Result<(), String> {
    let arr = raw
        .as_array()
        .ok_or_else(|| "自定义快捷键格式无效。".to_string())?;
    let mut normalized = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let label = obj
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let vk = obj
            .get("vk")
            .and_then(Value::as_u64)
            .map(|v| v as u16)
            .filter(|&v| v != 0)
            .or_else(|| {
                obj.get("keycode")
                    .and_then(Value::as_str)
                    .map(dom_keycode_to_vk)
            })
            .unwrap_or(0);
        if vk == 0 {
            continue;
        }
        let mods: u8 = if let Some(m) = obj
            .get("mods")
            .or_else(|| obj.get("modifiers"))
            .and_then(Value::as_u64)
        {
            m as u8
        } else if let Some(mobj) = obj.get("mods").and_then(Value::as_object) {
            let mut mask = 0u8;
            if mobj.get("shift").and_then(Value::as_bool).unwrap_or(false) {
                mask |= 0x01;
            }
            if mobj.get("ctrl").and_then(Value::as_bool).unwrap_or(false) {
                mask |= 0x02;
            }
            if mobj.get("alt").and_then(Value::as_bool).unwrap_or(false) {
                mask |= 0x04;
            }
            if mobj.get("meta").and_then(Value::as_bool).unwrap_or(false) {
                mask |= 0x08;
            }
            mask
        } else {
            0
        };
        let display_label = if label.is_empty() {
            obj.get("keycode")
                .and_then(Value::as_str)
                .unwrap_or("Shortcut")
        } else {
            label
        };
        normalized.push(json!({
            "label": display_label,
            "vk": vk,
            "mods": mods,
            "modifiers": mods,
            "keycode": obj.get("keycode").and_then(Value::as_str).unwrap_or(""),
        }));
    }
    let path = custom_shortcuts_json_path();
    let serialized = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("序列化自定义快捷键失败：{e}"))?;
    atomic_write_private(&path, (serialized + "\n").as_bytes())
}

pub fn read_host_port(profile: &Path) -> u16 {
    let path = profile.join("host.conf");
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
    let path = profile.join("host.conf");
    let mut lines: Vec<String> = if path.exists() {
        fs::read_to_string(&path)
            .map_err(|e| format!("read host.conf failed: {e}"))?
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
    let body = lines.join("\n") + "\n";
    atomic_write_private(&path, body.as_bytes())
}

pub fn read_host_audio_sink(profile: &Path) -> String {
    let path = profile.join("host.conf");
    let Ok(contents) = fs::read_to_string(path) else {
        return String::new();
    };
    for line in contents.lines() {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case("audio_sink") {
                let sink = v.trim();
                if !sink.is_empty() && !sink.eq_ignore_ascii_case("default") {
                    return sink.to_owned();
                }
            }
        }
    }
    String::new()
}

pub fn write_host_audio_sink(profile: &Path, sink: Option<&str>) -> Result<(), String> {
    let normalized = sink
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"));
    let path = profile.join("host.conf");
    let mut lines: Vec<String> = if path.exists() {
        fs::read_to_string(&path)
            .map_err(|e| format!("read host.conf failed: {e}"))?
            .lines()
            .filter(|line| {
                let t = line.trim_start_matches('\u{feff}').trim();
                !t.split_once('=')
                    .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("audio_sink"))
            })
            .map(str::to_owned)
            .collect()
    } else {
        if normalized.is_none() {
            return Ok(());
        }
        Vec::new()
    };
    if let Some(val) = normalized {
        lines.push(format!("audio_sink = {val}"));
    }
    let body = lines.join("\n") + "\n";
    atomic_write_private(&path, body.as_bytes())
}

pub fn read_host_super_screen_isolate(profile: &Path) -> bool {
    let path = profile.join("host.conf");
    let Ok(contents) = fs::read_to_string(path) else {
        return false;
    };
    let mut value = false;
    for line in contents.lines() {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim().eq_ignore_ascii_case("super_screen_isolate") {
                if let Ok(parsed) = v.trim().parse::<bool>() {
                    value = parsed;
                }
            }
        }
    }
    value
}

pub fn write_host_super_screen_isolate(profile: &Path, enabled: bool) -> Result<(), String> {
    let path = profile.join("host.conf");
    let mut lines: Vec<String> = if path.exists() {
        fs::read_to_string(&path)
            .map_err(|e| format!("read host.conf failed: {e}"))?
            .lines()
            .filter(|line| {
                let t = line.trim_start_matches('\u{feff}').trim();
                !t.split_once('=').is_some_and(|(k, _)| {
                    k.trim().eq_ignore_ascii_case("super_screen_isolate")
                })
            })
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    lines.push(format!("super_screen_isolate = {enabled}"));
    let body = lines.join("\n") + "\n";
    atomic_write_private(&path, body.as_bytes())
}

// --- hosts.json Persistence ---

fn global_stream_settings_path() -> PathBuf {
    app_support_dir().join("stream-settings.json")
}

fn stream_settings_to_json(effective: &StreamSettingsState) -> Value {
    json!({
        "displayId": effective.display_id,
        "resolution": effective.resolution,
        "framesPerSecond": effective.fps.parse::<u32>().unwrap_or(60),
        "bitrateKbps": effective.bitrate,
        "displayMode": effective.display_mode,
        "videoCodec": effective.codec,
        "enableHdr": effective.hdr,
        "desktopMouseMode": effective.desktop_mouse,
        "cursorScalePercent": effective.cursor_scale_percent.clamp(1, 200),
        "gatherWindows": effective.gather_windows,
        "autoBitrate": effective.bitrate_mode != "manual" && effective.bitrate_mode != "fixed",
        "contentAdaptive": effective.content_adaptive,
        "showPerformanceOverlay": effective.show_perf_overlay,
        "showVirtualGamepad": effective.show_virtual_gamepad,
        "enableVsync": effective.vsync,
        "framePacing": effective.frame_pacing,
        "audioConfiguration": effective.audio_mode,
        "audioSink": effective.audio_sink,
        "multiController": effective.multiple_gamepads,
        "playAudioOnHost": effective.audio_on_host,
        "muteOnFocusLoss": effective.mute_on_blur,
        "backgroundGamepad": effective.background_gamepad,
        "swapGamepadFaceButtons": effective.swap_gamepad_face_buttons,
        "enableYuv444": effective.yuv444,
        "captureSystemKeys": effective.capture_system_keys,
        "keyMapPreset": effective.key_map_preset,
        "keyMappings": effective.key_mappings,
        "colorRange": effective.color_range,
        "gamepadDeadzonePercent": effective.gamepad_deadzone_percent,
        "displayScalePercent": effective.display_scale_percent,
        "shareClipboard": effective.share_clipboard,
        "macClipboard": effective.mac_clipboard,
        "clipboardPrivacyFilter": effective.clipboard_privacy_filter,
        "virtualFileDrag": effective.virtual_file_drag,
        "privacyScreen": effective.privacy_screen,
        "portraitSuperScreen": effective.portrait_super_screen,
        "smartDisplay": effective.smart_display,
        "autoBitratePreference": effective.bitrate_mode,
        "holdQualityOnLoss": effective.hold_quality_on_loss,
        "hostGamepad": effective.host_gamepad,
        "hostMicrophone": effective.host_microphone,
        "autoMicrophoneOnDemand": effective.auto_microphone_on_demand,
        "customRendezvousServers": effective.custom_rendezvous_servers,
        "macSharedRustReceiver": effective.shared_rust,
    })
}

pub fn load_hosts_json(state: &mut AppleAppState) {
    let mut restored_stream = false;
    let global_stream_path = global_stream_settings_path();
    if let Ok(raw_global) = fs::read_to_string(&global_stream_path) {
        if let Ok(Value::Object(ss)) = serde_json::from_str::<Value>(&raw_global) {
            apply_stream_settings_json(&mut state.stream, &ss);
            if let Some(did) = ss.get("displayId").and_then(Value::as_str) {
                state.stream.display_id = did.to_owned();
            }
            restored_stream = true;
        }
    }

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
        let has_override = obj
            .get("hasStreamOverride")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !restored_stream && !has_override {
            if let Some(ss) = obj.get("streamSettings").and_then(Value::as_object) {
                apply_stream_settings_json(&mut state.stream, ss);
                if let Some(did) = obj.get("displayId").and_then(Value::as_str) {
                    if !did.is_empty() {
                        state.stream.display_id = did.to_owned();
                    }
                }
                restored_stream = true;
            }
        }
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
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let is_loopback_addr = |addr: &str| {
            let h = addr
                .split(':')
                .next()
                .unwrap_or(addr)
                .trim()
                .trim_matches(|c| c == '[' || c == ']')
                .to_ascii_lowercase();
            h == "localhost"
                || h == "::1"
                || h.parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.octets()[0] == 127)
        };
        let mut routes: Vec<RouteEntry> = obj
            .get("routes")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| {
                        let r = v.as_object()?;
                        let rid = r.get("id").and_then(Value::as_str)?.trim().to_owned();
                        let raddr = r.get("address").and_then(Value::as_str)?.trim().to_owned();
                        if rid.is_empty() || raddr.is_empty() || is_loopback_addr(&raddr) {
                            return None;
                        }
                        let label = r
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or("线路")
                            .to_owned();
                        let detail = r
                            .get("detail")
                            .and_then(Value::as_str)
                            .unwrap_or("保存的线路")
                            .to_owned();
                        let active = r.get("active").and_then(Value::as_bool).unwrap_or(false);
                        let invite = r.get("invite").and_then(Value::as_bool).unwrap_or(false);
                        let use_p2p = r.get("useP2p").and_then(Value::as_bool).unwrap_or(false);
                        Some(RouteEntry {
                            id: rid,
                            label,
                            address: raddr,
                            detail,
                            active,
                            invite,
                            use_p2p,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if routes.is_empty() {
            routes.push(RouteEntry {
                id: "direct".into(),
                label: "直连".into(),
                address: address.clone(),
                detail: "保存的地址".into(),
                active: true,
                invite: false,
                use_p2p: false,
            });
        }
        let valid_preferred = preferred_route_id
            .filter(|pid| routes.iter().any(|r| &r.id == pid));
        if let Some(ref pid) = valid_preferred {
            for r in &mut routes {
                r.active = &r.id == pid;
            }
        } else if !routes.iter().any(|r| r.active) {
            if let Some(first) = routes.first_mut() {
                first.active = true;
            }
        }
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

        let stream_override = if obj
            .get("hasStreamOverride")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            if let Some(ss) = obj.get("streamSettings").and_then(Value::as_object) {
                let mut dev_stream = state.stream.clone();
                apply_stream_settings_json(&mut dev_stream, ss);
                if let Some(did) = obj.get("displayId").and_then(Value::as_str) {
                    dev_stream.display_id = did.to_owned();
                }
                Some(dev_stream)
            } else {
                None
            }
        } else {
            None
        };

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
            preferred_route_id: valid_preferred,
            routes,
            history,
            apps,
            stream_override,
        });
    }

    let deduped = deduplicate_loaded_devices(devices);

    if !deduped.is_empty() {
        state.selected_device_id = Some(deduped[0].id.clone());
        state.devices = deduped;
    }
}

/// Deduplicates persisted devices strictly by strong identity (case-insensitive ID),
/// preferring paired > favorite > recent entries and preserving routes/invite metadata.
/// Distinct devices that share a hostname/display name are kept separate.
pub(crate) fn deduplicate_loaded_devices(devices: Vec<DeviceEntry>) -> Vec<DeviceEntry> {
    let mut deduped: Vec<DeviceEntry> = Vec::with_capacity(devices.len());
    for dev in devices {
        if let Some(existing) = deduped
            .iter_mut()
            .find(|e| e.id.eq_ignore_ascii_case(&dev.id))
        {
            let dev_wins = (dev.paired, dev.favorite, dev.recent)
                > (existing.paired, existing.favorite, existing.recent);
            let merged_remark = if !existing.remark.is_empty() {
                existing.remark.clone()
            } else {
                dev.remark.clone()
            };
            let merged_invite = dev
                .invite_link
                .clone()
                .or_else(|| existing.invite_link.clone());
            let merged_mac = existing.mac_address.clone().or(dev.mac_address.clone());
            let mut merged_routes = existing.routes.clone();
            for r in &dev.routes {
                if !merged_routes
                    .iter()
                    .any(|er| er.address.eq_ignore_ascii_case(&r.address) && er.use_p2p == r.use_p2p)
                {
                    merged_routes.push(r.clone());
                }
            }
            if dev_wins {
                *existing = dev;
            }
            existing.remark = merged_remark;
            existing.invite_link = merged_invite;
            existing.invite = existing.invite || existing.invite_link.is_some();
            existing.mac_address = merged_mac;
            existing.routes = merged_routes;
        } else {
            deduped.push(dev);
        }
    }
    deduped
}

pub fn save_hosts_json(
    devices: &[DeviceEntry],
    stream: &StreamSettingsState,
) -> Result<(), String> {
    let path = hosts_json_path();
    let parent = path
        .parent()
        .ok_or_else(|| "hosts.json 路径缺少父目录".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败：{e}"))?;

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
        match dev.preferred_route_id.as_deref() {
            Some(pid) if !pid.is_empty() => {
                obj.insert("preferredRouteId".into(), json!(pid));
            }
            _ => {
                obj.remove("preferredRouteId");
            }
        }
        obj.insert(
            "routes".into(),
            Value::Array(
                dev.routes
                    .iter()
                    .map(|r| {
                        json!({
                            "id": r.id,
                            "label": r.label,
                            "address": r.address,
                            "detail": r.detail,
                            "active": r.active,
                            "invite": r.invite,
                            "useP2p": r.use_p2p,
                        })
                    })
                    .collect(),
            ),
        );
        if let Some(dev_override) = dev.stream_override.as_ref() {
            obj.insert("hasStreamOverride".into(), json!(true));
            // Always serialize displayId (including explicit empty string "") so clearing
            // a global display selection at the per-device level survives restart.
            obj.insert("displayId".into(), json!(dev_override.display_id));
            obj.insert("streamSettings".into(), stream_settings_to_json(dev_override));
        } else {
            obj.insert("hasStreamOverride".into(), json!(false));
            obj.remove("displayId");
            obj.remove("streamSettings");
        }
        out_arr.push(Value::Object(obj));
    }

    let global_serialized = serde_json::to_string_pretty(&stream_settings_to_json(stream))
        .map_err(|e| format!("序列化全局串流配置失败：{e}"))?;
    atomic_write_private(&global_stream_settings_path(), global_serialized.as_bytes())
        .map_err(|err| format!("写入 stream-settings.json 失败：{err}"))?;

    let serialized = serde_json::to_string_pretty(&Value::Array(out_arr))
        .map_err(|e| format!("序列化设备配置失败：{e}"))?;
    atomic_write_private(&path, serialized.as_bytes())
        .map_err(|err| format!("写入 hosts.json 失败：{err}"))?;
    Ok(())
}

fn apply_stream_settings_json(stream: &mut StreamSettingsState, ss: &Map<String, Value>) {
    if let Some(v) = ss.get("displayId").and_then(Value::as_str) {
        stream.display_id = v.to_owned();
    }
    if let Some(v) = ss.get("resolution").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.resolution = v.to_owned();
        }
    }
    if let Some(v) = ss.get("framesPerSecond").and_then(Value::as_u64) {
        if v > 0 {
            stream.fps = v.to_string();
        }
    }
    if let Some(v) = ss.get("bitrateKbps").and_then(Value::as_u64) {
        if v > 0 {
            stream.bitrate = v as u32;
        }
    }
    if let Some(v) = ss.get("displayMode").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.display_mode = v.to_owned();
        }
    }
    if let Some(v) = ss.get("videoCodec").and_then(Value::as_str) {
        let normalized: String = v
            .chars()
            .filter(|c| !matches!(c, '.' | '-' | '_' | ' ' | '\t'))
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let mapped = match normalized.as_str() {
            "h264" | "avc" => Some("H.264".to_owned()),
            "hevc" | "h265" => Some("HEVC".to_owned()),
            "av1" => Some("AV1".to_owned()),
            "auto" => Some("auto".to_owned()),
            _ if !v.trim().is_empty() => Some(v.trim().to_owned()),
            _ => None,
        };
        if let Some(codec) = mapped {
            stream.codec = codec;
        }
    }
    if let Some(v) = ss.get("enableHdr").and_then(Value::as_bool) {
        stream.hdr = v;
    }
    if let Some(v) = ss.get("desktopMouseMode").and_then(Value::as_bool) {
        stream.desktop_mouse = v;
    }
    if let Some(v) = ss
        .get("cursorScalePercent")
        .or_else(|| ss.get("cursor_scale_percent"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
        })
    {
        stream.cursor_scale_percent = (v as u16).clamp(1, 200);
    }
    if let Some(v) = ss.get("gatherWindows").and_then(Value::as_bool) {
        stream.gather_windows = v;
    }
    if let Some(v) = ss.get("contentAdaptive").and_then(Value::as_bool) {
        stream.content_adaptive = v;
    }
    if let Some(v) = ss.get("enableVsync").and_then(Value::as_bool) {
        stream.vsync = v;
    }
    if let Some(v) = ss.get("framePacing").and_then(Value::as_bool) {
        stream.frame_pacing = v;
    }
    if let Some(v) = ss.get("audioConfiguration").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.audio_mode = v.to_owned();
        }
    }
    if let Some(v) = ss.get("multiController").and_then(Value::as_bool) {
        stream.multiple_gamepads = v;
    }
    if let Some(v) = ss.get("playAudioOnHost").and_then(Value::as_bool) {
        stream.audio_on_host = v;
    }
    if let Some(v) = ss.get("muteOnFocusLoss").and_then(Value::as_bool) {
        stream.mute_on_blur = v;
    }
    if let Some(v) = ss.get("backgroundGamepad").and_then(Value::as_bool) {
        stream.background_gamepad = v;
    }
    if let Some(v) = ss.get("swapGamepadFaceButtons").and_then(Value::as_bool) {
        stream.swap_gamepad_face_buttons = v;
    }
    if let Some(v) = ss.get("enableYuv444").and_then(Value::as_bool) {
        stream.yuv444 = v;
    }
    if let Some(v) = ss.get("captureSystemKeys").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.capture_system_keys = v.to_owned();
        }
    } else if let Some(v) = ss.get("captureSystemKeys").and_then(Value::as_bool) {
        stream.capture_system_keys = if v { "fullscreen".into() } else { "never".into() };
    }
    if let Some(v) = ss
        .get("keyMapPreset")
        .or_else(|| ss.get("key_map_preset"))
        .and_then(Value::as_str)
    {
        stream.key_map_preset = KeyMapPreset::parse(v).as_str().to_owned();
    }
    if let Some(arr) = ss
        .get("keyMappings")
        .or_else(|| ss.get("key_mappings"))
        .and_then(Value::as_array)
    {
        let mut parsed: Vec<KeyMappingRule> = Vec::with_capacity(arr.len());
        for item in arr {
            let from = item
                .get("from")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                })
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(0);
            let to = item
                .get("to")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
                })
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(0);
            if from != 0 && to != 0 && from != to {
                if let Some(existing) = parsed.iter_mut().find(|r| r.from == from) {
                    existing.to = to;
                } else {
                    parsed.push(KeyMappingRule { from, to });
                }
            }
        }
        stream.key_mappings = parsed;
    }
    if let Some(v) = ss.get("colorRange").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.color_range = v.to_owned();
        }
    }
    if let Some(v) = ss.get("gamepadDeadzonePercent").and_then(Value::as_u64) {
        stream.gamepad_deadzone_percent = v as u32;
    }
    if let Some(v) = ss.get("displayScalePercent").and_then(Value::as_u64) {
        stream.display_scale_percent = v as u32;
    }
    if let Some(v) = ss.get("shareClipboard").and_then(Value::as_bool) {
        stream.share_clipboard = v;
    }
    if let Some(v) = ss.get("autoBitratePreference").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.bitrate_mode = v.to_owned();
        }
    }
    if let Some(v) = ss.get("holdQualityOnLoss").and_then(Value::as_bool) {
        stream.hold_quality_on_loss = v;
    }
    if let Some(v) = ss.get("hostGamepad").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.host_gamepad = v.to_owned();
        }
    }
    if let Some(v) = ss.get("hostMicrophone").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.host_microphone = v.to_owned();
        }
    }
    if let Some(v) = ss.get("autoMicrophoneOnDemand").and_then(Value::as_bool) {
        stream.auto_microphone_on_demand = v;
    }
    if let Some(v) = ss.get("macClipboard").and_then(Value::as_bool) {
        stream.mac_clipboard = v;
    }
    if let Some(v) = ss.get("clipboardPrivacyFilter").and_then(Value::as_bool) {
        stream.clipboard_privacy_filter = v;
    }
    if let Some(v) = ss.get("virtualFileDrag").and_then(Value::as_bool) {
        stream.virtual_file_drag = v;
    }
    if let Some(v) = ss.get("privacyScreen").and_then(Value::as_bool) {
        stream.privacy_screen = v;
    }
    if let Some(v) = ss.get("showPerformanceOverlay").or_else(|| ss.get("showPerfOverlay")).and_then(Value::as_bool) {
        stream.show_perf_overlay = v;
    }
    if let Some(v) = ss.get("showVirtualGamepad").and_then(Value::as_bool) {
        stream.show_virtual_gamepad = v;
    }
    if let Some(v) = ss.get("audioSink").and_then(Value::as_str) {
        if !v.is_empty() {
            stream.audio_sink = v.to_owned();
        }
    }
    if let Some(v) = ss.get("portraitSuperScreen").and_then(Value::as_bool) {
        stream.portrait_super_screen = v;
    }
    if let Some(v) = ss.get("smartDisplay").and_then(Value::as_bool) {
        stream.smart_display = v;
    }
    if let Some(arr) = ss.get("customRendezvousServers").and_then(Value::as_array) {
        stream.custom_rendezvous_servers = arr
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
    }
    if let Some(v) = ss.get("macSharedRustReceiver").and_then(Value::as_bool) {
        stream.shared_rust = v;
    }
}

pub(crate) fn device_pins_json_path() -> PathBuf {
    app_support_dir().join("device_pins.json")
}

pub(crate) fn load_device_pins() -> BTreeMap<String, String> {
    let path = device_pins_json_path();
    let Ok(raw) = fs::read_to_string(&path) else {
        return BTreeMap::new();
    };
    serde_json::from_str::<BTreeMap<String, String>>(&raw).unwrap_or_default()
}

pub(crate) fn save_device_pin(device_id: &str, pin: &str) {
    let id = device_id.trim().to_ascii_lowercase();
    let norm = pin.trim().to_ascii_uppercase();
    if id.is_empty() || norm.len() != 64 || !norm.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    let mut map = load_device_pins();
    if map.get(&id).is_some_and(|existing| existing == &norm) {
        return;
    }
    map.insert(id, norm);
    if let Ok(json) = serde_json::to_string_pretty(&map) {
        let _ = atomic_write_private(&device_pins_json_path(), (json + "\n").as_bytes());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn clipboard_opt_out_round_trips_and_system_keys_default_to_always() {
        let mut stream = super::StreamSettingsState::default();
        assert_eq!(stream.capture_system_keys, "always");
        stream.mac_clipboard = false;
        stream.share_clipboard = true;
        let saved = super::stream_settings_to_json(&stream);
        let mut fresh = super::StreamSettingsState::default();
        super::apply_stream_settings_json(&mut fresh, saved.as_object().unwrap());
        assert!(!fresh.mac_clipboard);
        assert!(fresh.share_clipboard);
    }

    use super::*;

    fn sample_device(id: &str, host_name: &str, address: &str, paired: bool) -> DeviceEntry {
        DeviceEntry {
            id: id.into(),
            name: host_name.into(),
            host_name: host_name.into(),
            remark: String::new(),
            address: address.into(),
            favorite: false,
            paired,
            recent: false,
            authorization_required: false,
            invite: false,
            can_disconnect_p2p: false,
            mac_address: None,
            invite_link: None,
            access_marker: false,
            preferred_route_id: None,
            routes: vec![RouteEntry {
                id: "direct".into(),
                label: "直连".into(),
                address: address.into(),
                detail: "保存的地址".into(),
                active: true,
                invite: false,
                use_p2p: false,
            }],
            history: Vec::new(),
            apps: Vec::new(),
            stream_override: None,
        }
    }

    #[test]
    fn deduplicate_loaded_devices_keeps_distinct_ids_with_same_hostname() {
        let a = sample_device("11111111-1111-1111-1111-111111111111", "Workstation", "192.168.1.10", true);
        let b = sample_device("22222222-2222-2222-2222-222222222222", "Workstation", "192.168.1.20", false);
        let deduped = deduplicate_loaded_devices(vec![a, b]);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].id, "11111111-1111-1111-1111-111111111111");
        assert_eq!(deduped[1].id, "22222222-2222-2222-2222-222222222222");
    }

    #[test]
    fn deduplicate_loaded_devices_merges_duplicate_ids_and_is_idempotent() {
        let a = sample_device("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa", "Workstation", "192.168.1.10", false);
        let b = sample_device("AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA", "Workstation", "192.168.1.11", true);
        let first = deduplicate_loaded_devices(vec![a, b]);
        assert_eq!(first.len(), 1);
        assert!(first[0].paired);
        assert_eq!(first[0].routes.len(), 2);
        let second = deduplicate_loaded_devices(first.clone());
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].routes.len(), 2);
    }

    #[test]
    fn deduplicate_loaded_devices_prefers_newly_added_invite_link() {
        let mut old = sample_device("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", "Workstation", "192.168.1.10", true);
        old.invite_link = Some("https://47.93.41.226:8443/piulink/join#expired".into());
        let mut newer = sample_device("bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb", "Workstation", "192.168.1.10", false);
        newer.invite_link = Some("https://47.93.41.226:8443/piulink/join#fresh".into());
        let merged = deduplicate_loaded_devices(vec![old, newer]);
        assert_eq!(merged.len(), 1);
        assert_eq!(
            merged[0].invite_link.as_deref(),
            Some("https://47.93.41.226:8443/piulink/join#fresh")
        );
    }
}
