use crate::commands::{Action, Device, Reply, StreamSettings};
use std::{
    collections::HashMap,
    fs,
    net::{IpAddr, Ipv6Addr},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU16, Ordering},
        Mutex, OnceLock,
    },
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(crate) mod cli;
mod network;
mod repository;
pub(crate) mod password_store;
pub(crate) mod routes;
pub(crate) mod unlock_store;

/// Atomic text write (tmp + sync_all + rename): a crash must not leave a
/// half-written config behind. Mirrors devices/repository.rs persistence.
pub(crate) fn write_text_atomic(path: &std::path::Path, body: &str) -> std::io::Result<()> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_else(|| "config".into());
    let tmp = path.with_file_name(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        Uuid::new_v4().simple()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp)?;
        std::io::Write::write_all(&mut file, body.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

pub(crate) use network::{
    is_local_approval_route, is_self_host_address, magic_packet, matches_self_host_address,
    self_connect_allowed, DirectInviteError, Invite,
};
use repository::Repository;

pub(crate) const DEFAULT_PORT: u16 = 48_989;
pub(crate) const MIN_CUSTOM_PORT: u16 = 1024;
pub(crate) const MAX_CUSTOM_PORT: u16 = 65_514;
const CANCELLED: &str = "操作已取消。";
pub(crate) const DUPLICATE_ADDRESS: &str = "这个地址已在设备列表中。";

// 0 = unset/unloaded (check disk once), u16::MAX = explicitly disabled (use DEFAULT_PORT)
static CUSTOM_PORT_CACHE: AtomicU16 = AtomicU16::new(0);
static DEVICE_SETTINGS_REVISIONS: OnceLock<Mutex<HashMap<Uuid, u64>>> = OnceLock::new();

fn settings_revisions() -> &'static Mutex<HashMap<Uuid, u64>> {
    DEVICE_SETTINGS_REVISIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn device_settings_revision(id: &str) -> u64 {
    let Ok(uuid) = id.parse::<Uuid>() else {
        return 0;
    };
    device_settings_revision_by_uuid(uuid)
}

fn device_settings_revision_by_uuid(id: Uuid) -> u64 {
    settings_revisions()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&id)
        .copied()
        .unwrap_or(0)
}

fn bump_device_settings_revision(id: Uuid) -> u64 {
    let mut map = settings_revisions()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let rev = map.entry(id).or_insert(0);
    *rev = rev.saturating_add(1);
    *rev
}

#[derive(Clone, Debug)]
pub(crate) enum AutoConfigureUpdate {
    /// Initialize stream settings for a device that currently has no saved stream settings.
    Initialize {
        settings: StreamSettings,
        display: Option<String>,
    },
    /// Fall back an unsupported video codec without clobbering other fields.
    FallbackVideoCodec {
        expected_codec: String,
        fallback_codec: String,
    },
}

fn custom_port_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| base.join("PiuLink").join("Client").join("custom-port.txt"))
}

fn default_stream_settings_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| {
            base.join("PiuLink")
                .join("Client")
                .join("default-stream-settings.json")
        })
}

fn player_display_modes_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| {
            base.join("PiuLink")
                .join("Client")
                .join("player-display-modes.json")
        })
}

fn player_hud_modes_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| {
            base.join("PiuLink")
                .join("Client")
                .join("player-hud-modes.json")
        })
}

fn is_valid_hud_mode(mode: &str) -> bool {
    matches!(mode, "off" | "simple" | "detailed")
}

fn is_valid_display_mode(mode: &str) -> bool {
    matches!(mode, "fullscreen" | "windowed" | "borderless")
}

struct JsonModesLock(PathBuf);

impl JsonModesLock {
    fn acquire(target: &std::path::Path) -> Option<Self> {
        let lock_path = target.with_extension("json.lock");
        if let Some(parent) = lock_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        loop {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(_) => return Some(Self(lock_path)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Ok(meta) = fs::metadata(&lock_path) {
                        if let Ok(modified) = meta.modified() {
                            if modified.elapsed().unwrap_or_default()
                                > std::time::Duration::from_secs(5)
                            {
                                let _ = fs::remove_file(&lock_path);
                                continue;
                            }
                        }
                    }
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(_) => return None,
            }
        }
    }
}

impl Drop for JsonModesLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn peek_player_display_mode_at(path: &std::path::Path, profile_id: Uuid) -> Option<String> {
    let _lock = JsonModesLock::acquire(path)?;
    let text = fs::read_to_string(path).ok()?;
    let map = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text).ok()?;
    let key = profile_id.to_string().to_ascii_lowercase();
    map.get(&key)
        .or_else(|| map.get(&profile_id.to_string()))
        .and_then(|v| v.as_str().map(str::to_owned))
        .filter(|mode| is_valid_display_mode(mode))
}

fn remove_player_display_mode_if_matches_at(
    path: &std::path::Path,
    profile_id: Uuid,
    expected_mode: &str,
) {
    let Some(_lock) = JsonModesLock::acquire(path) else {
        return;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(mut map) =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text)
    else {
        return;
    };
    let exact = profile_id.to_string();
    let key = exact.to_ascii_lowercase();
    let current = map
        .get(&key)
        .or_else(|| map.get(&exact))
        .and_then(|v| v.as_str());
    if current == Some(expected_mode) {
        map.remove(&key);
        map.remove(&exact);
        if let Ok(updated) = serde_json::to_string_pretty(&map) {
            let _ = write_text_atomic(path, &updated);
        }
    }
}

fn clear_player_display_mode_at(path: &std::path::Path, profile_id: Uuid) {
    let Some(_lock) = JsonModesLock::acquire(path) else {
        return;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(mut map) =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text)
    else {
        return;
    };
    let key = profile_id.to_string().to_ascii_lowercase();
    let removed_lower = map.remove(&key).is_some();
    let removed_exact = map.remove(&profile_id.to_string()).is_some();
    if removed_lower || removed_exact {
        if let Ok(updated) = serde_json::to_string_pretty(&map) {
            let _ = write_text_atomic(path, &updated);
        }
    }
}

pub(crate) fn clear_player_display_mode(profile_id: Uuid) {
    if let Some(path) = player_display_modes_file() {
        clear_player_display_mode_at(&path, profile_id);
    }
}

fn sync_player_display_mode_in(
    repo: &Repository,
    modes_path: &std::path::Path,
    profile_id: Uuid,
) -> Option<String> {
    sync_player_mode_in(repo, modes_path, profile_id, false)
}

fn sync_player_mode_in(
    repo: &Repository,
    modes_path: &std::path::Path,
    profile_id: Uuid,
    system_keys: bool,
) -> Option<String> {
    let mode = if system_keys {
        let _lock = JsonModesLock::acquire(modes_path)?;
        let text = fs::read_to_string(modes_path).ok()?;
        let values: serde_json::Value = serde_json::from_str(&text).ok()?;
        let value = values.get(profile_id.to_string())?.as_str()?;
        if !matches!(value, "always" | "never" | "fullscreen") { return None; }
        value.to_owned()
    } else {
        peek_player_display_mode_at(modes_path, profile_id)?
    };
    let cancel = AtomicBool::new(false);
    let mut applied = false;
    let result = repo.mutate(&cancel, |profiles| {
        let Some(profile) = profiles
            .iter_mut()
            .find(|profile| profile.id() == Some(profile_id))
        else {
            return Ok(());
        };
        let existing_settings = profile.device().ok().and_then(|d| d.stream_settings);
        let had_initialized = existing_settings
            .as_ref()
            .is_some_and(|s| !s.display_uninitialized);
        let mut settings = existing_settings.unwrap_or_else(load_default_stream_settings);
        if system_keys {
            settings.extras.capture_system_keys = mode.clone();
        } else {
            settings.display_mode = mode.clone();
        }
        settings.display_uninitialized = !had_initialized;
        if validate_settings(&settings).is_ok() {
            profile.configure(&settings);
            applied = true;
        }
        Ok(())
    });
    if result.is_ok() && applied {
        remove_player_display_mode_if_matches_at(modes_path, profile_id, &mode);
        Some(mode)
    } else {
        None
    }
}

pub(crate) fn sync_player_key_mode(profile_id: Uuid) -> Option<String> {
    let path = player_display_modes_file()?.with_file_name("player-key-modes.json");
    sync_player_mode_in(&Repository::local().ok()?, &path, profile_id, true)
}

/// Applies a pending player-toggled display mode recorded specifically for `profile_id`.
/// Never inspects global `default-stream-settings.json` mtime, so unrelated global edits
/// (such as changing default bitrate) cannot overwrite saved per-device display modes.
pub(crate) fn sync_player_display_mode(profile_id: Uuid) -> Option<String> {
    let modes_path = player_display_modes_file()?;
    let repo = Repository::local().ok()?;
    sync_player_display_mode_in(&repo, &modes_path, profile_id)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PendingHudEntry {
    mode: String,
    last_active: Option<String>,
}

fn parse_pending_hud_entry(value: &serde_json::Value) -> Option<PendingHudEntry> {
    match value {
        serde_json::Value::String(s) if is_valid_hud_mode(s) => Some(PendingHudEntry {
            mode: s.clone(),
            last_active: None,
        }),
        serde_json::Value::Object(obj) => {
            let mode = obj
                .get("hudMode")
                .and_then(|v| v.as_str())
                .filter(|m| is_valid_hud_mode(m))?
                .to_owned();
            let last_active = obj
                .get("lastActiveHudMode")
                .and_then(|v| v.as_str())
                .filter(|m| matches!(*m, "simple" | "detailed"))
                .map(str::to_owned);
            Some(PendingHudEntry { mode, last_active })
        }
        _ => None,
    }
}

fn peek_player_hud_mode_at(path: &std::path::Path, profile_id: Uuid) -> Option<PendingHudEntry> {
    let _lock = JsonModesLock::acquire(path)?;
    let text = fs::read_to_string(path).ok()?;
    let map = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text).ok()?;
    let key = profile_id.to_string().to_ascii_lowercase();
    map.get(&key)
        .or_else(|| map.get(&profile_id.to_string()))
        .and_then(parse_pending_hud_entry)
}

fn remove_player_hud_mode_if_matches_at(
    path: &std::path::Path,
    profile_id: Uuid,
    expected: &PendingHudEntry,
) {
    let Some(_lock) = JsonModesLock::acquire(path) else {
        return;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(mut map) =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text)
    else {
        return;
    };
    let exact = profile_id.to_string();
    let key = exact.to_ascii_lowercase();
    let current = map
        .get(&key)
        .or_else(|| map.get(&exact))
        .and_then(parse_pending_hud_entry);
    if current.as_ref() == Some(expected) {
        map.remove(&key);
        map.remove(&exact);
        if let Ok(updated) = serde_json::to_string_pretty(&map) {
            let _ = write_text_atomic(path, &updated);
        }
    }
}

fn clear_player_hud_mode_at(path: &std::path::Path, profile_id: Uuid) {
    let Some(_lock) = JsonModesLock::acquire(path) else {
        return;
    };
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(mut map) =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text)
    else {
        return;
    };
    let key = profile_id.to_string().to_ascii_lowercase();
    let removed_lower = map.remove(&key).is_some();
    let removed_exact = map.remove(&profile_id.to_string()).is_some();
    if removed_lower || removed_exact {
        if let Ok(updated) = serde_json::to_string_pretty(&map) {
            let _ = write_text_atomic(path, &updated);
        }
    }
}

fn clear_player_hud_mode(profile_id: Uuid) {
    if let Some(path) = player_hud_modes_file() {
        clear_player_hud_mode_at(&path, profile_id);
    }
}

fn sync_player_hud_mode_in(
    repo: &Repository,
    modes_path: &std::path::Path,
    profile_id: Uuid,
) -> Option<String> {
    let entry = peek_player_hud_mode_at(modes_path, profile_id)?;
    let cancel = AtomicBool::new(false);
    let mut applied = false;
    let result = repo.mutate(&cancel, |profiles| {
        let Some(profile) = profiles
            .iter_mut()
            .find(|profile| profile.id() == Some(profile_id))
        else {
            return Ok(());
        };
        let existing_settings = profile.device().ok().and_then(|d| d.stream_settings);
        let had_initialized = existing_settings
            .as_ref()
            .is_some_and(|s| !s.display_uninitialized);
        let mut settings = existing_settings.unwrap_or_else(load_default_stream_settings);
        if let Some(ref last_active) = entry.last_active {
            settings.extras.last_active_hud_mode = last_active.clone();
        }
        settings.display_uninitialized = !had_initialized;
        if settings.extras.set_hud_mode(&entry.mode) && validate_settings(&settings).is_ok() {
            profile.configure(&settings);
            applied = true;
        }
        Ok(())
    });
    if result.is_ok() && applied {
        remove_player_hud_mode_if_matches_at(modes_path, profile_id, &entry);
        Some(entry.mode)
    } else {
        None
    }
}

/// Applies a pending player-selected tri-state HUD mode recorded for `profile_id`.
pub(crate) fn sync_player_hud_mode(profile_id: Uuid) -> Option<String> {
    let modes_path = player_hud_modes_file()?;
    let repo = Repository::local().ok()?;
    sync_player_hud_mode_in(&repo, &modes_path, profile_id)
}

fn rendezvous_servers_file() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|base| {
            base.join("PiuLink")
                .join("Client")
                .join("rendezvous-servers.json")
        })
}

pub(crate) fn load_rendezvous_servers() -> Vec<String> {
    if let Some(path) = rendezvous_servers_file() {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(list) = serde_json::from_str::<Vec<String>>(&text) {
                return piulink_host_core::access_authority::sanitize_rendezvous_servers(&list);
            }
            return piulink_host_core::access_authority::parse_rendezvous_servers(&text);
        }
    }
    if let Ok(auth) = piulink_host_core::access_authority::DeviceAccessAuthority::open_default() {
        return auth.rendezvous_servers();
    }
    piulink_host_core::access_authority::default_rendezvous_servers()
}

pub(crate) fn save_rendezvous_servers(servers: &[String]) -> Result<Vec<String>, String> {
    let sanitized = piulink_host_core::access_authority::sanitize_rendezvous_servers(servers);
    let Some(path) = rendezvous_servers_file() else {
        return Err("无法定位本地配置目录。".into());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建配置目录：{e}"))?;
    }
    let body = serde_json::to_string_pretty(&sanitized)
        .map_err(|e| format!("无法序列化打洞服务器列表：{e}"))?;
    write_text_atomic(&path, &body).map_err(|e| format!("无法保存打洞服务器列表：{e}"))?;
    if let Ok(mut auth) = piulink_host_core::access_authority::DeviceAccessAuthority::open_default()
    {
        let _ = auth.set_rendezvous_servers(sanitized.clone());
    }
    Ok(sanitized)
}

pub(crate) fn candidate_rendezvous_servers(invite_base: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(primary) =
        piulink_host_core::access_authority::normalize_rendezvous_server(invite_base)
    {
        out.push(primary);
    }
    for server in load_rendezvous_servers() {
        if !out.contains(&server) {
            out.push(server);
        }
    }
    if out.is_empty() {
        piulink_host_core::access_authority::default_rendezvous_servers()
    } else {
        out
    }
}

pub(crate) fn load_default_stream_settings() -> StreamSettings {
    default_stream_settings_file()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<StreamSettings>(&text).ok())
        .filter(|settings| validate_settings(settings).is_ok())
        .unwrap_or_default()
}

pub(crate) fn save_default_stream_settings(settings: &StreamSettings) -> Result<(), String> {
    validate_settings(settings)?;
    let Some(path) = default_stream_settings_file() else {
        return Err("无法定位本地配置目录。".into());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建配置目录：{e}"))?;
    }
    let body = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("无法序列化默认串流设置：{e}"))?;
    write_text_atomic(&path, &body).map_err(|e| format!("无法保存默认串流设置：{e}"))
}

pub(crate) fn profile_has_saved_settings(profile_id: Uuid) -> bool {
    let Ok(repo) = Repository::local() else {
        return false;
    };
    let Ok(profiles) = repo.load() else {
        return false;
    };
    profiles
        .iter()
        .find(|p| p.id() == Some(profile_id))
        .and_then(|p| p.device().ok())
        .is_some_and(|d| d.stream_settings.is_some())
}

fn newer_player_display_mode_from_paths(
    defaults_path: &std::path::Path,
    hosts_path: &std::path::Path,
) -> Option<String> {
    let defaults_mtime = fs::metadata(defaults_path).ok()?.modified().ok()?;
    let hosts_mtime = fs::metadata(hosts_path)
        .ok()
        .and_then(|m| m.modified().ok());
    if hosts_mtime.is_some_and(|hm| defaults_mtime <= hm) {
        return None;
    }
    let text = fs::read_to_string(defaults_path).ok()?;
    let settings = serde_json::from_str::<StreamSettings>(&text)
        .ok()
        .filter(|s| validate_settings(s).is_ok())?;
    matches!(
        settings.display_mode.as_str(),
        "fullscreen" | "windowed" | "borderless"
    )
    .then_some(settings.display_mode)
}

/// Returns the player's `displayMode` preference from `default-stream-settings.json`
/// only when it is strictly newer than the authoritative per-device `hosts.json`.
pub(crate) fn newer_player_display_mode() -> Option<String> {
    let defaults_path = default_stream_settings_file()?;
    let hosts_path = Repository::local_path()?;
    newer_player_display_mode_from_paths(&defaults_path, &hosts_path)
}

/// Updates only `display_mode` on the latest saved profile in `hosts.json`
/// so syncing a player fullscreen/windowed toggle never clobbers in-stream
/// resolution, FPS, or display changes.
pub(crate) fn update_profile_display_mode(profile_id: Uuid, display_mode: &str) -> bool {
    if !matches!(display_mode, "fullscreen" | "windowed" | "borderless") {
        return false;
    }
    let Ok(repo) = Repository::local() else {
        return false;
    };
    let cancel = AtomicBool::new(false);
    repo.mutate(&cancel, |profiles| {
        let Some(profile) = profiles
            .iter_mut()
            .find(|profile| profile.id() == Some(profile_id))
        else {
            return Ok(false);
        };
        let mut settings = profile
            .device()
            .ok()
            .and_then(|d| d.stream_settings)
            .unwrap_or_else(load_default_stream_settings);
        settings.display_mode = display_mode.to_owned();
        if validate_settings(&settings).is_ok() {
            profile.configure(&settings);
            Ok(true)
        } else {
            Ok(false)
        }
    })
    .unwrap_or(false)
}

pub(crate) fn persist_live_stream_mode(
    profile_id: Uuid,
    width: u32,
    height: u32,
    fps: Option<u16>,
    display_id: Option<&str>,
) {
    if !(640..=7680).contains(&width) || !(360..=4320).contains(&height) {
        return;
    }
    let Ok(repo) = Repository::local() else {
        return;
    };
    let cancel = AtomicBool::new(false);
    let _ = repo.mutate(&cancel, |profiles| {
        let Some(profile) = profiles
            .iter_mut()
            .find(|profile| profile.id() == Some(profile_id))
        else {
            return Ok(());
        };
        let mut settings = profile
            .device()
            .ok()
            .and_then(|d| d.stream_settings)
            .unwrap_or_else(load_default_stream_settings);
        settings.resolution = format!("{width}x{height}");
        if let Some(fps) = fps.filter(|fps| (15..=480).contains(fps)) {
            settings.frames_per_second = fps;
        }
        if validate_settings(&settings).is_ok() {
            profile.configure(&settings);
        }
        if let Some(disp) = display_id.filter(|d| !d.trim().is_empty() && !d.starts_with('-')) {
            profile.set_display(Some(disp.to_owned()));
        }
        Ok(())
    });
}

fn parse_valid_custom_port(text: &str) -> Option<u16> {
    let port = text.trim().parse::<u16>().ok()?;
    (MIN_CUSTOM_PORT..=MAX_CUSTOM_PORT).contains(&port).then_some(port)
}

pub(crate) fn custom_port() -> Option<u16> {
    let cached = CUSTOM_PORT_CACHE.load(Ordering::Acquire);
    if cached == u16::MAX {
        return None;
    }
    if (MIN_CUSTOM_PORT..=MAX_CUSTOM_PORT).contains(&cached) {
        return Some(cached);
    }
    let loaded = custom_port_file()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| parse_valid_custom_port(&text));
    CUSTOM_PORT_CACHE.store(loaded.unwrap_or(u16::MAX), Ordering::Release);
    loaded
}

pub(crate) fn configured_default_port() -> u16 {
    custom_port().unwrap_or(DEFAULT_PORT)
}

pub(crate) fn set_custom_port(port: Option<u16>) -> Result<(), String> {
    if let Some(p) = port {
        if !(MIN_CUSTOM_PORT..=MAX_CUSTOM_PORT).contains(&p) {
            return Err(format!("自定义端口须在 {MIN_CUSTOM_PORT} 到 {MAX_CUSTOM_PORT} 之间。"));
        }
    }
    let path = custom_port_file().ok_or_else(|| "无法定位本地配置目录。".to_owned())?;
    if let Some(p) = port {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|_| "无法创建配置目录。".to_owned())?;
        }
        write_text_atomic(&path, &format!("{p}\n")).map_err(|_| "无法保存自定义端口。".to_owned())?;
        CUSTOM_PORT_CACHE.store(p, Ordering::Release);
    } else {
        if let Err(err) = fs::remove_file(&path) {
            if err.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("无法清除自定义端口配置：{err}"));
            }
        }
        CUSTOM_PORT_CACHE.store(u16::MAX, Ordering::Release);
    }
    Ok(())
}

pub(crate) struct Endpoint {
    pub host: String,
    pub port: u16,
}

impl Endpoint {
    pub(crate) fn parse(input: &str) -> Result<Self, String> {
        Self::parse_with_default(input, configured_default_port())
    }

    pub(crate) fn parse_persisted(input: &str) -> Result<Self, String> {
        Self::parse_with_default(input, DEFAULT_PORT)
    }

    pub(crate) fn parse_with_default(input: &str, default_port: u16) -> Result<Self, String> {
        let input = input.trim();
        let invalid = || "请输入有效的 IP 地址、主机名或 PiuLink 邀请链接。".to_owned();
        let parse_port = |value: &str| {
            value
                .parse::<u16>()
                .ok()
                .filter(|&port| port != 0)
                .ok_or_else(|| "请输入 1–65535 之间的端口。".to_owned())
        };
        let (host, port) = if let Some(input) = input.strip_prefix('[') {
            let (host, suffix) = input.split_once(']').ok_or_else(invalid)?;
            if !is_ipv6(host) {
                return Err(invalid());
            }
            let port = if suffix.is_empty() {
                default_port
            } else {
                parse_port(suffix.strip_prefix(':').ok_or_else(invalid)?)?
            };
            (host, port)
        } else if is_ipv6(input) {
            (input, default_port)
        } else if let Some((host, port)) = input.split_once(':') {
            (host, parse_port(port)?)
        } else {
            (input, default_port)
        };
        if !is_ipv6(host) && host.parse::<IpAddr>().is_err() && !is_hostname(host) {
            return Err(invalid());
        }
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }

    pub(crate) fn moonlight_target(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == DEFAULT_PORT && custom_port().is_none() {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }
}

fn is_ipv6(value: &str) -> bool {
    match value.split_once('%') {
        Some((address, scope)) => {
            address.parse::<Ipv6Addr>().is_ok() && scope.parse::<u32>().is_ok()
        }
        None => value.parse::<Ipv6Addr>().is_ok(),
    }
}

fn is_hostname(host: &str) -> bool {
    host.len() <= 253
        && host.trim_end_matches('.').split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && label
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || ch == '-' || ch == '_')
        })
        && !host.ends_with("..")
}

pub(crate) struct TargetMetadata {
    pub raw_address: String,
    pub invite_link: Option<Zeroizing<String>>,
    expected_host: Option<Uuid>,
}

#[derive(Debug)]
pub(crate) enum SaveError {
    InviteRouteUnavailable,
    Other(String),
}

impl SaveError {
    pub(crate) fn message(self) -> String {
        match self {
            Self::InviteRouteUnavailable => {
                "主机已登记，当前网络无法直连。请尝试同一局域网或已可达的组网地址。".into()
            }
            Self::Other(message) => message,
        }
    }
}

impl From<String> for SaveError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for SaveError {
    fn from(message: &str) -> Self {
        Self::Other(message.to_owned())
    }
}

pub(crate) fn target_metadata(target: &str) -> Result<TargetMetadata, String> {
    if target.trim().contains("://") {
        // Validate before the caller handles the invitation or selects a transport.
        network::Invite::parse(target)?;
        return Ok(TargetMetadata {
            raw_address: String::new(),
            invite_link: Some(Zeroizing::new(target.trim().to_owned())),
            expected_host: None,
        });
    }
    let repository = Repository::local()?;
    let profiles = repository.load()?;
    if let Some(profile) = repository::find(&profiles, target)? {
        return profile.target_metadata();
    }
    Ok(TargetMetadata {
        raw_address: Endpoint::parse(target)?.moonlight_target(),
        invite_link: None,
        expected_host: None,
    })
}

pub(crate) fn resolve_metadata(
    metadata: TargetMetadata,
    cancelled: &AtomicBool,
) -> Result<(String, Option<crate::invite::Route>), String> {
    let (address, route) = match metadata.invite_link {
        Some(link) => {
            if let Some(expected) = metadata.expected_host {
                if Invite::parse(&link)?.host_id != expected {
                    return Err(routes::WRONG_HOST.into());
                }
            }
            let route = crate::invite::resolve(&link, &metadata.raw_address, cancelled)?;
            (route.address().to_owned(), Some(route))
        }
        None => (
            Endpoint::parse_persisted(&metadata.raw_address)?.moonlight_target(),
            None,
        ),
    };
    if let Some(expected) = metadata.expected_host {
        routes::verify_paired_host(&address, Some(expected), cancelled)?;
    }
    Ok((address, route))
}

pub(crate) fn record_activity(
    profile_id: Uuid,
    route_id: Option<Uuid>,
    host_id: Uuid,
    app: crate::commands::Application,
    cancel: &AtomicBool,
) -> Result<Device, String> {
    let (device, removed_ids) = Repository::local()?.mutate(cancel, |profiles| {
        record_activity_in_profiles(profiles, profile_id, route_id, host_id, app)
    })?;
    for dup_id in removed_ids {
        let _ = unlock_store::remove(dup_id);
    }
    Ok(device)
}

fn record_activity_in_profiles(
    profiles: &mut Vec<repository::Profile>,
    profile_id: Uuid,
    route_id: Option<Uuid>,
    host_id: Uuid,
    app: crate::commands::Application,
) -> Result<(Device, Vec<Uuid>), String> {
    let stamp = repository::now()?;
    let profile = profiles
        .iter_mut()
        .find(|profile| profile.id() == Some(profile_id))
        .ok_or(repository::MISSING)?;
    if profile
        .target_metadata()?
        .expected_host
        .is_some_and(|expected| host_id != expected)
    {
        return Err(routes::WRONG_HOST.into());
    }
    if let Some(route_id) = route_id {
        routes::record_used(profile, route_id, host_id, &stamp)?;
    }
    profile.record_activity(app, &stamp);
    let removed_ids = routes::merge_duplicate_profiles(profiles, profile_id, host_id)?;
    let device = profiles
        .iter()
        .find(|profile| profile.id() == Some(profile_id))
        .ok_or(repository::MISSING)?
        .device()?;
    Ok((device, removed_ids))
}

pub(crate) fn handle(action: Action, cancelled: &AtomicBool) -> Result<Reply, String> {
    let result = handle_device_action(action, cancelled);
    match result {
        Err(ref error) if error == CANCELLED => Ok(Reply::Cancelled),
        result => result,
    }
}

fn handle_device_action(action: Action, cancelled: &AtomicBool) -> Result<Reply, String> {
    check_cancelled(cancelled)?;
    match action {
        Action::Discover => network::discover(cancelled).map(Reply::Discovered),
        Action::LoadDevices => {
            let devices = Repository::local()?
                .load()?
                .iter()
                .map(repository::Profile::device)
                .collect::<Result<Vec<_>, _>>()?;
            check_cancelled(cancelled)?;
            Ok(Reply::Devices(devices))
        }
        Action::Save(name, input) => {
            let input = Zeroizing::new(input);
            save(&name, &input, cancelled).map_err(SaveError::message)
        }
        Action::Configure(id, mut settings, display) => {
            settings.display_uninitialized = false;
            validate_settings(&settings)?;
            if display
                .as_deref()
                .is_some_and(|v| v.trim().is_empty() || v.starts_with('-'))
            {
                return Err("请选择有效的远程显示器。".into());
            }
            let id = id
                .parse::<Uuid>()
                .map_err(|_| repository::MISSING.to_owned())?;
            let mut display_mode_changed = false;
            let mut hud_mode_changed = false;
            let configured = Repository::local()?.mutate(cancelled, |profiles| {
                let profile = profiles
                    .iter_mut()
                    .find(|profile| profile.id() == Some(id))
                    .ok_or(repository::MISSING)?;
                let prev = profile
                    .device()
                    .ok()
                    .and_then(|d| d.stream_settings)
                    .unwrap_or_else(load_default_stream_settings);
                display_mode_changed = prev.display_mode != settings.display_mode;
                hud_mode_changed = prev.extras.effective_hud_mode()
                    != settings.extras.effective_hud_mode();
                profile.configure(&settings);
                profile.set_display(display);
                bump_device_settings_revision(id);
                profile.device().map(Reply::Configured)
            })?;
            if display_mode_changed {
                clear_player_display_mode(id);
            }
            if hud_mode_changed {
                clear_player_hud_mode(id);
            }
            Ok(configured)
        }
        Action::SetAppFavorite {
            profile,
            host_id,
            app_id,
            favorite,
        } => Repository::local()?
            .set_app_favorite(profile, &host_id, app_id, favorite, cancelled)
            .map(|device| Reply::AppFavoriteSaved { device, favorite }),
        Action::Remove(id) => {
            let id = id
                .parse::<Uuid>()
                .map_err(|_| repository::MISSING.to_owned())?;
            let mut removed_host: Option<(Option<Uuid>, Option<String>)> = None;
            let mut still_referenced = false;
            let reply = Repository::local()?.mutate(cancelled, |profiles| {
                let index = profiles
                    .iter()
                    .position(|profile| profile.id() == Some(id))
                    .ok_or(repository::MISSING)?;
                let removed = profiles.remove(index);
                let meta = removed.target_metadata().ok();
                let host_id = meta.as_ref().and_then(|m| m.expected_host);
                let address = meta.map(|m| m.raw_address);
                still_referenced = host_id.is_some_and(|expected| {
                    profiles.iter().any(|other| {
                        other
                            .target_metadata()
                            .ok()
                            .and_then(|m| m.expected_host)
                            == Some(expected)
                    })
                });
                removed_host = Some((host_id, address));
                Ok(Reply::Removed)
            })?;
            if let Ok(store) = password_store::PasswordStore::local() {
                store.remove(&id.to_string());
            }
            if !still_referenced {
                if let Some((host_id, address)) = removed_host {
                    let _ = crate::stream::access::forget_host(host_id, address.as_deref());
                }
            }
            let _ = unlock_store::remove(id);
            Ok(reply)
        }
        Action::Wake(target) => {
            let profiles = Repository::local()?.load()?;
            let profile = repository::find(&profiles, &target)?.ok_or(repository::MISSING)?;
            let mac = profile
                .string("macAddress")
                .ok_or("设备没有可用于唤醒的 MAC 地址。请在设备在线时重新连接一次。")?;
            // Use the saved address even when the Host is offline and its invite cannot resolve.
            let endpoint = Endpoint::parse_persisted(&profile.device()?.address)?;
            network::wake(&endpoint, mac, cancelled)?;
            Ok(Reply::Woken)
        }
        _ => Err("此操作不属于设备管理。".into()),
    }
}

pub(crate) fn has_mac(target: &str) -> bool {
    let Ok(repo) = Repository::local() else {
        return false;
    };
    let Ok(profiles) = repo.load() else {
        return false;
    };
    repository::find(&profiles, target)
        .ok()
        .flatten()
        .and_then(|p| p.string("macAddress"))
        .is_some()
}

pub(crate) fn remember_mac(target: &str, mac: &str, cancelled: &AtomicBool) {
    let Ok(repo) = Repository::local() else {
        return;
    };
    let _ = repo.mutate(cancelled, |profiles| {
        if let Some(id) = repository::find(profiles, target)?.and_then(|profile| profile.id()) {
            if let Some(profile) = profiles.iter_mut().find(|profile| profile.id() == Some(id)) {
                if profile.string("macAddress").is_none() {
                    profile.set_mac(mac);
                }
            }
        }
        Ok(())
    });
}

pub(crate) fn save(name: &str, input: &str, cancelled: &AtomicBool) -> Result<Reply, SaveError> {
    let result = save_device(name, input, cancelled);
    match result {
        Err(SaveError::Other(ref error)) if error == CANCELLED => Ok(Reply::Cancelled),
        result => result,
    }
}

fn save_device(name: &str, input: &str, cancelled: &AtomicBool) -> Result<Reply, SaveError> {
    check_cancelled(cancelled)?;
    let name = validate_name(name)?;
    let link = input.trim().contains("://").then_some(input.trim());
    let (endpoint, expected) = if let Some(link) = link {
        let invite = network::Invite::parse(link)?;
        (invite.resolve(cancelled)?, Some(invite.host_id))
    } else {
        (Endpoint::parse(input)?, None)
    };
    if network::is_self_host_address(&endpoint.host) {
        return Err(SaveError::Other("不能连接本机作为远程主机。".into()));
    }
    let resolved_name = if is_placeholder_device_name(name) {
        network::read_host_name(&endpoint, expected, cancelled).unwrap_or_else(|| name.to_owned())
    } else {
        name.to_owned()
    };
    store_device(&resolved_name, &endpoint, link, cancelled).map_err(Into::into)
}

pub(crate) fn is_placeholder_device_name(name: &str) -> bool {
    let trimmed = name.trim();
    matches!(
        trimmed,
        "" | "受邀电脑" | "新电脑" | "远程设备" | "PiuLink 邀请连接" | "localhost"
    ) || trimmed.starts_with("远程设备 ")
        || trimmed.parse::<std::net::IpAddr>().is_ok()
}

pub(crate) fn save_invite_route(
    name: &str,
    link: &str,
    route: &crate::invite::Route,
    cancelled: &AtomicBool,
) -> Result<Reply, String> {
    let result: Result<Reply, String> = (|| {
        check_cancelled(cancelled)?;
        let invite = Invite::parse(link)?;
        if invite.host_id != route.host_id() {
            return Err("该连接与邀请中的主机不符。".into());
        }
        if network::is_self_host_invite(&invite) {
            return Err("不能连接本机作为远程主机。".into());
        }
        let endpoint = Endpoint::parse_persisted(route.address())?;
        let validated = validate_name(name)?;
        let resolved_name = if is_placeholder_device_name(validated) {
            network::read_host_name(&endpoint, Some(invite.host_id), cancelled)
                .unwrap_or_else(|| validated.to_owned())
        } else {
            validated.to_owned()
        };
        store_device(&resolved_name, &endpoint, Some(link.trim()), cancelled)
    })();
    match result {
        Err(ref error) if error == CANCELLED => Ok(Reply::Cancelled),
        result => result,
    }
}

fn store_device(
    name: &str,
    endpoint: &Endpoint,
    link: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<Reply, String> {
    let address = endpoint.moonlight_target();
    let mac = network::read_mac(endpoint, cancelled);
    let host_id = if let Some(link) = link {
        Some(Invite::parse(link)?.host_id)
    } else {
        crate::native_session::identity::remembered_paired_host(endpoint)
            .ok()
            .flatten()
            .or_else(|| network::read_host_id(endpoint, cancelled))
    };
    Repository::local()?.mutate(cancelled, |profiles| {
        save_or_merge_profile(profiles, name, &address, link, mac.as_deref(), host_id)
    })
}

fn save_or_merge_profile(
    profiles: &mut Vec<repository::Profile>,
    name: &str,
    address: &str,
    link: Option<&str>,
    mac: Option<&str>,
    host_id: Option<Uuid>,
) -> Result<Reply, String> {
    if let Some(hid) = host_id {
        if let Some(existing_idx) = profiles
            .iter()
            .position(|profile| routes::profile_host_id(profile) == Some(hid))
        {
            let existing_id = profiles[existing_idx].id();
            ensure_address_available(profiles, address, existing_id)?;
            routes::merge_route(&mut profiles[existing_idx], address, link, hid)?;
            if profiles[existing_idx].string("macAddress").is_none() {
                if let Some(mac) = mac {
                    profiles[existing_idx].set_mac(mac);
                }
            }
            return profiles[existing_idx].device().map(Reply::Saved);
        }
    }
    ensure_address_available(profiles, address, None)?;
    let mut profile = repository::Profile::new(name, address, link, mac)?;
    if let Some(hid) = host_id {
        routes::merge_route(&mut profile, address, link, hid)?;
    }
    let device = profile.device()?;
    profiles.push(profile);
    Ok(Reply::Saved(device))
}

pub(crate) fn edit(
    id: &str,
    name: &str,
    address: &str,
    cancelled: &AtomicBool,
) -> Result<Reply, String> {
    let edit = || {
        check_cancelled(cancelled)?;
        let id = id
            .parse::<Uuid>()
            .map_err(|_| repository::MISSING.to_owned())?;
        let name = validate_name(name)?;
        let raw_address = address.trim();
        Repository::local()?.mutate(cancelled, |profiles| {
            edit_profile(profiles, id, name, raw_address).map(Reply::Saved)
        })
    };
    match edit() {
        Err(ref error) if error == CANCELLED => Ok(Reply::Cancelled),
        result => result,
    }
}

fn edit_profile(
    profiles: &mut [repository::Profile],
    id: Uuid,
    name: &str,
    raw_address: &str,
) -> Result<Device, String> {
    let index = profiles
        .iter()
        .position(|profile| profile.id() == Some(id))
        .ok_or(repository::MISSING)?;
    let previous = profiles[index].device()?;
    let is_invite = profiles[index]
        .string("inviteLink")
        .is_some_and(|value| !value.trim().is_empty());
    let address_unchanged = raw_address.is_empty() && is_invite
        || raw_address.eq_ignore_ascii_case(previous.address.trim());
    let (address, address_changed, host_changed) = if address_unchanged {
        (previous.address.clone(), false, false)
    } else {
        if network::is_self_host_address(raw_address) {
            return Err("不能连接本机作为远程主机。".into());
        }
        let previous_address = Endpoint::parse_persisted(&previous.address)?;
        let endpoint = Endpoint::parse(raw_address)?;
        let next_address = endpoint.moonlight_target();
        let changed = !previous_address
            .moonlight_target()
            .eq_ignore_ascii_case(&next_address);
        let h_changed = !previous_address.host.eq_ignore_ascii_case(&endpoint.host);
        (next_address, changed, h_changed)
    };
    if address_changed {
        if is_invite {
            return Err("邀请设备的地址由 PiuLink 更新。可在此修改设备名称。".into());
        }
        ensure_address_available(profiles, &address, Some(id))?;
        routes::record_address_edit(&mut profiles[index], &address)?;
    }
    profiles[index].edit(name, &address, host_changed);
    profiles[index].device()
}

pub(crate) fn auto_rename_if_placeholder(
    id: &str,
    expected_name: &str,
    new_name: &str,
    cancelled: &AtomicBool,
) -> Result<bool, String> {
    check_cancelled(cancelled)?;
    let id = id
        .parse::<Uuid>()
        .map_err(|_| repository::MISSING.to_owned())?;
    let new_name = validate_name(new_name)?;
    Repository::local()?.mutate(cancelled, |profiles| {
        let Some(profile) = profiles.iter_mut().find(|p| p.id() == Some(id)) else {
            return Ok(false);
        };
        Ok(profile.auto_rename_if_unchanged(expected_name, new_name))
    })
}

fn apply_auto_configure_if_unchanged(
    profiles: &mut [repository::Profile],
    id: Uuid,
    current_revision: u64,
    expected_revision: u64,
    update: AutoConfigureUpdate,
) -> Result<bool, String> {
    if current_revision != expected_revision {
        return Ok(false);
    }
    let Some(profile) = profiles.iter_mut().find(|p| p.id() == Some(id)) else {
        return Ok(false);
    };
    let current_settings = profile.device().ok().and_then(|d| d.stream_settings);
    match update {
        AutoConfigureUpdate::Initialize {
            mut settings,
            display,
        } => {
            if current_settings.is_some() {
                return Ok(false);
            }
            settings.display_uninitialized = false;
            validate_settings(&settings)?;
            if display
                .as_deref()
                .is_some_and(|v| v.trim().is_empty() || v.starts_with('-'))
            {
                return Err("请选择有效的远程显示器。".into());
            }
            profile.configure(&settings);
            profile.set_display(display);
            Ok(true)
        }
        AutoConfigureUpdate::FallbackVideoCodec {
            expected_codec,
            fallback_codec,
        } => {
            let Some(mut stored) = current_settings else {
                return Ok(false);
            };
            if !stored.video_codec.eq_ignore_ascii_case(&expected_codec) {
                return Ok(false);
            }
            stored.video_codec = fallback_codec;
            stored.display_uninitialized = false;
            validate_settings(&stored)?;
            profile.configure(&stored);
            Ok(true)
        }
    }
}

pub(crate) fn auto_configure_device_if_unchanged(
    id: &str,
    expected_revision: u64,
    update: AutoConfigureUpdate,
    cancelled: &AtomicBool,
) -> Result<bool, String> {
    check_cancelled(cancelled)?;
    let uuid = id
        .parse::<Uuid>()
        .map_err(|_| repository::MISSING.to_owned())?;
    if device_settings_revision_by_uuid(uuid) != expected_revision {
        return Ok(false);
    }
    Repository::local()?.mutate(cancelled, |profiles| {
        let current_revision = device_settings_revision_by_uuid(uuid);
        let applied = apply_auto_configure_if_unchanged(
            profiles,
            uuid,
            current_revision,
            expected_revision,
            update,
        )?;
        if applied {
            bump_device_settings_revision(uuid);
        }
        Ok(applied)
    })
}

pub(crate) fn profile_target_by_id(id: &str) -> String {
    if let Ok(uuid) = id.parse::<Uuid>() {
        if let Ok(profiles) = Repository::local().and_then(|repo| repo.load()) {
            if let Some(target) = profiles
                .into_iter()
                .find(|profile| profile.id() == Some(uuid))
                .and_then(|profile| profile.device().ok())
                .map(|device| device.target().to_owned())
            {
                return target;
            }
        }
    }
    id.to_owned()
}

pub(crate) fn set_unlock_credential(
    id: &str,
    credential: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<Reply, String> {
    check_cancelled(cancelled)?;
    let uuid = id
        .parse::<Uuid>()
        .map_err(|_| repository::MISSING.to_owned())?;
    let profiles = Repository::local()?.load()?;
    let profile = profiles
        .iter()
        .find(|profile| profile.id() == Some(uuid))
        .ok_or(repository::MISSING)?;
    match credential {
        Some(value) => {
            let host = profile.target_metadata()?.expected_host.ok_or("请先成功串流一次，再保存这台电脑的解锁密码。")?;
            let pin = crate::native_session::identity::paired_host_fingerprint(&host.to_string())?;
            unlock_store::save(uuid, host, pin, value)?;
        }
        None => unlock_store::remove(uuid)?,
    }
    profile.device().map(Reply::Saved)
}

fn ensure_address_available(
    profiles: &[repository::Profile],
    address: &str,
    except: Option<Uuid>,
) -> Result<(), String> {
    let canonical = Endpoint::parse_persisted(address)
        .map(|endpoint| endpoint.moonlight_target())
        .unwrap_or_else(|_| address.to_owned());
    if profiles.iter().any(|profile| {
        profile.id() != except
            && (profile.string("address").is_some_and(|value| {
                Endpoint::parse_persisted(value).is_ok_and(|endpoint| {
                    endpoint.moonlight_target().eq_ignore_ascii_case(&canonical)
                })
            }) || routes::profile_has_direct_address(profile, &canonical))
    }) {
        Err(DUPLICATE_ADDRESS.into())
    } else {
        Ok(())
    }
}

pub(crate) fn validate_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.encode_utf16().count() > 128 {
        Err("设备名称须为 1–128 个字符。".into())
    } else {
        Ok(name)
    }
}

pub(crate) fn canonical_video_codec(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Some("auto"),
        "h264" | "h.264" | "avc" => Some("H.264"),
        "hevc" | "h265" | "h.265" => Some("HEVC"),
        "av1" => Some("AV1"),
        _ => None,
    }
}

pub(crate) fn canonical_display_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fullscreen" => Some("fullscreen"),
        "windowed" => Some("windowed"),
        "borderless" => Some("borderless"),
        _ => None,
    }
}

pub(crate) fn canonical_audio_configuration(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "stereo" => Some("stereo"),
        "5.1" | "5.1-surround" => Some("5.1-surround"),
        "7.1" | "7.1-surround" => Some("7.1-surround"),
        _ => None,
    }
}

pub(crate) fn canonical_auto_bitrate_preference(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "balanced" => Some("balanced"),
        "stable" => Some("stable"),
        "quality" => Some("quality"),
        _ => None,
    }
}

pub(crate) fn normalize_stream_settings(settings: &mut StreamSettings) {
    if let Some(c) = canonical_video_codec(&settings.video_codec) {
        settings.video_codec = c.into();
    }
    if let Some(m) = canonical_display_mode(&settings.display_mode) {
        settings.display_mode = m.into();
    }
    if let Some(a) = canonical_audio_configuration(&settings.audio_configuration) {
        settings.audio_configuration = a.into();
    }
    if let Some(p) = canonical_auto_bitrate_preference(&settings.auto_bitrate_preference) {
        settings.auto_bitrate_preference = p.into();
    }
    let preset_trim = settings.key_map_preset.trim();
    if !preset_trim.is_empty() {
        settings.key_map_preset = crate::key_mapping::KeyMapPreset::parse(preset_trim)
            .as_str()
            .into();
    }
    settings
        .key_mappings
        .retain(|r| r.from != 0 && r.to != 0 && r.from != r.to);
}

pub(crate) fn validate_settings(settings: &StreamSettings) -> Result<(), String> {
    let valid_dimension = |value: &str, min: u32, max: u32| {
        value.bytes().all(|b| b.is_ascii_digit())
            && !value.starts_with('0')
            && matches!(value.parse::<u32>(), Ok(v) if (min..=max).contains(&v) && v % 2 == 0)
    };
    let is_sentinel_resolution = matches!(
        settings.resolution.as_str(),
        "match_client" | "match_host"
    );
    if !is_sentinel_resolution
        && !settings
            .resolution
            .split_once('x')
            .is_some_and(|(width, height)| {
                valid_dimension(width, 320, 8192) && valid_dimension(height, 240, 8192)
            })
    {
        return Err("分辨率请使用偶数 WIDTHxHEIGHT 格式（宽 320–8192，高 240–8192），例如 1920x1080。".into());
    }
    if !(15..=480).contains(&settings.frames_per_second)
        || !(500..=500_000).contains(&settings.bitrate_kbps)
    {
        return Err("帧率须为 15–480，码率须为 500–500000 Kbps。".into());
    }
    if canonical_auto_bitrate_preference(&settings.auto_bitrate_preference).is_none()
        || canonical_video_codec(&settings.video_codec).is_none()
        || canonical_display_mode(&settings.display_mode).is_none()
        || canonical_audio_configuration(&settings.audio_configuration).is_none()
    {
        return Err("请检查串流编码、显示、声音和自动码率设置。".into());
    }
    let preset_norm = settings.key_map_preset.trim().to_ascii_lowercase();
    if !matches!(
        preset_norm.as_str(),
        "" | "none" | "auto" | "auto_cross_os" | "auto-cross-os" | "swap" | "swap_ctrl_meta" | "swap-ctrl-meta" | "ctrl_cmd"
    ) {
        return Err("键盘映射预设值无效。".into());
    }
    if settings
        .key_mappings
        .iter()
        .any(|r| r.from == 0 || r.to == 0 || r.from == r.to)
    {
        return Err("键盘映射规则包含无效按键或同键映射。".into());
    }
    Ok(())
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), String> {
    if cancelled.load(Ordering::Acquire) {
        Err(CANCELLED.into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn set_custom_port_for_test(port: u16) {
    CUSTOM_PORT_CACHE.store(port, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_settings_accepts_match_sentinels_and_case_insensitive_codecs() {
        for res in ["match_client", "match_host", "1920x1080"] {
            for codec in ["auto", "H.264", "h264", "HEVC", "hevc", "AV1", "av1"] {
                let s = StreamSettings {
                    resolution: res.into(),
                    video_codec: codec.into(),
                    ..StreamSettings::default()
                };
                assert!(validate_settings(&s).is_ok(), "failed for res={res} codec={codec}");
            }
        }
        let bad_res = StreamSettings {
            resolution: "invalid".into(),
            ..StreamSettings::default()
        };
        assert!(validate_settings(&bad_res).is_err());
    }

    #[test]
    fn accepts_endpoint_format_with_default_and_custom_ports() {
        for (input, canonical) in [
            (" PC.local:48989 ", "PC.local"),
            ("192.168.1.42:48001", "192.168.1.42:48001"),
            ("2001:db8::7", "[2001:db8::7]"),
            ("[fd00::1234]:48003", "[fd00::1234]:48003"),
            ("[fe80::5%4]", "[fe80::5%4]"),
        ] {
            assert_eq!(
                Endpoint::parse_with_default(input, DEFAULT_PORT)
                    .unwrap()
                    .moonlight_target(),
                canonical
            );
        }
        assert_eq!(
            Endpoint::parse_with_default("192.168.1.42", 49100)
                .unwrap()
                .moonlight_target(),
            "192.168.1.42:49100"
        );
        assert_eq!(
            Endpoint::parse_with_default("192.168.1.42:47989", 49100)
                .unwrap()
                .moonlight_target(),
            "192.168.1.42:47989"
        );
        for input in [
            "https://desk.local",
            "desk.local:0",
            "[desk.local]",
            "-command",
            "PC /path",
        ] {
            assert!(Endpoint::parse_with_default(input, DEFAULT_PORT).is_err(), "{input}");
        }
    }

    #[test]
    fn active_job_returns_cancellation_before_opening_the_store() {
        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            handle(Action::LoadDevices, &cancelled),
            Ok(Reply::Cancelled)
        ));
    }

    #[test]
    fn profile_edit_can_rename_an_invite_and_update_only_direct_addresses() {
        let invited =
            repository::Profile::new("Invited", "192.168.10.2", Some("fixture-invite"), None)
                .unwrap();
        let invited_id = invited.id().unwrap();
        let direct =
            repository::Profile::new("Desk", "192.168.10.3", None, Some("00:11:22:33:44:55"))
                .unwrap();
        let direct_id = direct.id().unwrap();
        let mut profiles = vec![invited, direct];
        let edit = |profiles: &mut [_], id, name, address| {
            edit_profile(profiles, id, name, address)
        };
        assert_eq!(
            edit(&mut profiles, invited_id, "Renamed invite", "192.168.10.2")
                .unwrap()
                .name,
            "Renamed invite"
        );
        assert!(edit(&mut profiles, invited_id, "Invalid", "192.168.10.6").is_err());
        assert_eq!(profiles[0].string("inviteLink"), Some("fixture-invite"));
        assert!(edit(&mut profiles, direct_id, "Duplicate", "192.168.10.2:48989").is_err());
        assert_eq!(
            edit(&mut profiles, direct_id, "New port", "192.168.10.3:48000")
                .unwrap()
                .address,
            "192.168.10.3:48000"
        );
        assert_eq!(profiles[1].string("macAddress"), Some("00:11:22:33:44:55"));
        assert_eq!(
            edit(&mut profiles, direct_id, "New address", "192.168.10.6")
                .unwrap()
                .address,
            "192.168.10.6"
        );
        assert_eq!(profiles[1].string("macAddress"), None);
        assert_eq!(profiles[1].id(), Some(direct_id));
    }

    #[test]
    fn custom_default_port_preserves_unchanged_edit_addresses_and_applies_to_unsaved_targets() {
        const CHILD: &str = "PIULINK_TEST_CUSTOM_PORT_EDIT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let test = std::thread::current();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test.name().unwrap()])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stdout)
            );
            return;
        }
        CUSTOM_PORT_CACHE.store(50123, Ordering::Release);

        // 1. Renaming an invited device or bare-IP 48989 direct device must preserve 48989.
        let invited =
            repository::Profile::new("Invited", "192.168.10.2", Some("fixture-invite"), None)
                .unwrap();
        let invited_id = invited.id().unwrap();
        let direct = repository::Profile::new("Legacy", "192.168.10.3", None, None).unwrap();
        let direct_id = direct.id().unwrap();
        let mut profiles = vec![invited, direct];

        let renamed_invite =
            edit_profile(&mut profiles, invited_id, "Invited Renamed", "192.168.10.2").unwrap();
        assert_eq!(renamed_invite.name, "Invited Renamed");
        assert_eq!(
            Endpoint::parse_persisted(&renamed_invite.address).unwrap().port,
            DEFAULT_PORT
        );

        let renamed_direct =
            edit_profile(&mut profiles, direct_id, "Legacy Renamed", "192.168.10.3").unwrap();
        assert_eq!(renamed_direct.name, "Legacy Renamed");
        assert_eq!(
            Endpoint::parse_persisted(&renamed_direct.address).unwrap().port,
            DEFAULT_PORT
        );

        // 2. Unsaved bare CLI target adopts configured_default_port() (50123) through resolve_metadata.
        let unsaved = target_metadata("192.168.99.77").unwrap();
        let (resolved, route) = resolve_metadata(unsaved, &AtomicBool::new(false)).unwrap();
        assert!(route.is_none());
        assert_eq!(resolved, "192.168.99.77:50123");
    }

    #[test]
    fn custom_default_port_preserves_persisted_and_explicit_48989_targets() {
        // This setting is process-wide. Other harness threads must keep their own default.
        const CHILD: &str = "PIULINK_TEST_CUSTOM_PORT_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let test = std::thread::current();
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", test.name().unwrap()])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
            return;
        }
        CUSTOM_PORT_CACHE.store(50000, Ordering::Release);

        assert_eq!(configured_default_port(), 50000);
        // Bare user input adopts configured custom port.
        let manual = Endpoint::parse("192.168.1.42").unwrap();
        assert_eq!(manual.port, 50000);
        assert_eq!(manual.moonlight_target(), "192.168.1.42:50000");

        // Persisted bare host keeps DEFAULT_PORT (48989) and retains explicit :48989.
        let saved = Endpoint::parse_persisted("192.168.1.42").unwrap();
        assert_eq!(saved.port, DEFAULT_PORT);
        assert_eq!(saved.moonlight_target(), "192.168.1.42:48989");

        // Explicit :48989 survives round-trip when custom port is active.
        let explicit = Endpoint::parse("192.168.1.42:48989").unwrap();
        assert_eq!(explicit.port, DEFAULT_PORT);
        assert_eq!(explicit.moonlight_target(), "192.168.1.42:48989");
        assert_eq!(
            Endpoint::parse_persisted(&explicit.moonlight_target()).unwrap().port,
            DEFAULT_PORT
        );
    }

    #[test]
    fn save_or_merge_deduplicates_same_host_across_lan_tailscale_and_invite() {
        let host_id = Uuid::new_v4();
        let link = format!("https://router.test/piulink/join#{}.{host_id}.", "a".repeat(64));
        let mut profiles = Vec::new();

        let first = save_or_merge_profile(
            &mut profiles,
            "Workstation",
            "192.168.1.10:48989",
            None,
            None,
            Some(host_id),
        )
        .unwrap();
        assert_eq!(profiles.len(), 1);
        let Reply::Saved(first_dev) = first else {
            panic!("expected Saved");
        };

        // Saving the same host via Tailscale IP merges into the existing profile.
        let second = save_or_merge_profile(
            &mut profiles,
            "Workstation TS",
            "100.80.1.20:48989",
            None,
            None,
            Some(host_id),
        )
        .unwrap();
        assert_eq!(profiles.len(), 1);
        let Reply::Saved(second_dev) = second else {
            panic!("expected Saved");
        };
        assert_eq!(second_dev.id, first_dev.id);

        // Saving the same host via Invite link also merges into the existing profile.
        let third = save_or_merge_profile(
            &mut profiles,
            "Workstation Invite",
            "100.80.1.21:48989",
            Some(&link),
            None,
            Some(host_id),
        )
        .unwrap();
        assert_eq!(profiles.len(), 1);
        let Reply::Saved(third_dev) = third else {
            panic!("expected Saved");
        };
        assert_eq!(third_dev.id, first_dev.id);

        let history = routes::History::load(&profiles[0]).unwrap();
        assert_eq!(history.route_count(), 3);
    }

    #[test]
    fn resaving_already_saved_address_with_host_id_merges_cleanly_and_blocks_inactive_route_duplicate() {
        let host_id = Uuid::new_v4();
        let mut profiles = Vec::new();

        let first = save_or_merge_profile(
            &mut profiles,
            "Workstation",
            "192.168.1.10:48989",
            None,
            None,
            Some(host_id),
        )
        .unwrap();
        let Reply::Saved(first_dev) = first else {
            panic!("expected Saved");
        };

        // Re-saving the same active address with matching host_id merges cleanly instead of failing.
        let resaved = save_or_merge_profile(
            &mut profiles,
            "Workstation",
            "192.168.1.10:48989",
            None,
            None,
            Some(host_id),
        )
        .unwrap();
        let Reply::Saved(resaved_dev) = resaved else {
            panic!("expected Saved");
        };
        assert_eq!(resaved_dev.id, first_dev.id);
        assert_eq!(profiles.len(), 1);
        assert_eq!(routes::History::load(&profiles[0]).unwrap().route_count(), 1);

        // Add a Tailscale route so 100.80.1.20 is an inactive route in connectionRoutes.
        save_or_merge_profile(
            &mut profiles,
            "Workstation TS",
            "100.80.1.20:48989",
            None,
            None,
            Some(host_id),
        )
        .unwrap();
        assert_eq!(profiles.len(), 1);
        assert_eq!(routes::History::load(&profiles[0]).unwrap().route_count(), 2);

        // Trying to add that inactive direct route while host_id is unknown must be rejected.
        let duplicate = save_or_merge_profile(
            &mut profiles,
            "Offline TS",
            "100.80.1.20:48989",
            None,
            None,
            None,
        );
        assert!(duplicate.is_err());
        assert_eq!(profiles.len(), 1);
    }

    #[test]
    fn offline_manual_ip_merges_with_other_routes_once_host_id_is_learned() {
        let host_id = Uuid::new_v4();
        let link = format!("https://router.test/piulink/join#{}.{host_id}.", "a".repeat(64));
        let mut profiles = Vec::new();

        // 1. User adds manual LAN IP while host is offline (host_id is None).
        let Reply::Saved(offline_dev) = save_or_merge_profile(
            &mut profiles,
            "Offline LAN",
            "192.168.1.10:48989",
            None,
            None,
            None,
        )
        .unwrap()
        else {
            panic!("expected Saved");
        };

        // 2. User later adds Tailscale/Invite for the same host (with host_id).
        let Reply::Saved(invite_dev) = save_or_merge_profile(
            &mut profiles,
            "Workstation Invite",
            "100.80.1.20:48989",
            Some(&link),
            Some("00:11:22:33:44:55"),
            Some(host_id),
        )
        .unwrap()
        else {
            panic!("expected Saved");
        };
        assert_ne!(offline_dev.id, invite_dev.id);
        assert_eq!(profiles.len(), 2);

        // 3. Connecting on the offline profile resolves host_id and merges the duplicate profile.
        let offline_id: Uuid = offline_dev.id.as_deref().unwrap().parse().unwrap();
        let invite_id: Uuid = invite_dev.id.as_deref().unwrap().parse().unwrap();
        let (merged_dev, removed) = record_activity_in_profiles(
            &mut profiles,
            offline_id,
            Some(offline_id),
            host_id,
            crate::commands::Application {
                id: Some(1),
                name: "Desktop".into(),
            },
        )
        .unwrap();
        assert_eq!(merged_dev.id, offline_dev.id);
        assert_eq!(removed, vec![invite_id]);
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].string("macAddress"), Some("00:11:22:33:44:55"));
        let history = routes::History::load(&profiles[0]).unwrap();
        assert_eq!(history.expected_host(), Some(host_id));
        assert_eq!(history.route_count(), 2);
    }

    #[test]
    fn saving_global_default_bitrate_does_not_override_saved_device_display_mode() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-b273-global-bitrate-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let hosts_path = dir.join("hosts.json");
        let defaults_path = dir.join("default-stream-settings.json");
        let modes_path = dir.join("player-display-modes.json");
        let repo = Repository::for_test(hosts_path);
        let cancel = AtomicBool::new(false);

        let mut dev_settings = StreamSettings::default();
        dev_settings.display_mode = "windowed".into();
        dev_settings.bitrate_kbps = 20_000;

        let profile_id = repo
            .mutate(&cancel, |profiles| {
                let mut profile =
                    repository::Profile::new("Workstation", "192.168.1.10:48989", None, None)?;
                profile.configure(&dev_settings);
                let id = profile.id().unwrap();
                profiles.push(profile);
                Ok(id)
            })
            .unwrap();

        // Simulate a later global settings save (e.g. changing default bitrate only)
        // whose mtime is strictly newer than hosts.json and whose displayMode is fullscreen.
        std::thread::sleep(std::time::Duration::from_millis(20));
        let mut global_defaults = StreamSettings::default();
        global_defaults.bitrate_kbps = 80_000;
        global_defaults.display_mode = "fullscreen".into();
        write_text_atomic(
            &defaults_path,
            &serde_json::to_string_pretty(&global_defaults).unwrap(),
        )
        .unwrap();

        assert_eq!(sync_player_display_mode_in(&repo, &modes_path, profile_id), None);
        let loaded = repo.load().unwrap();
        let device = loaded[0].device().unwrap();
        assert_eq!(
            device.stream_settings.unwrap().display_mode,
            "windowed",
            "global bitrate edit must never overwrite saved device display mode"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn player_display_mode_sync_is_isolated_between_two_devices() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-b273-device-isolation-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let hosts_path = dir.join("hosts.json");
        let modes_path = dir.join("player-display-modes.json");
        let repo = Repository::for_test(hosts_path);
        let cancel = AtomicBool::new(false);

        let mut settings_a = StreamSettings::default();
        settings_a.display_mode = "windowed".into();
        settings_a.key_map_preset = "swap_ctrl_meta".into();
        let mut settings_b = StreamSettings::default();
        settings_b.display_mode = "fullscreen".into();

        let (id_a, id_b) = repo
            .mutate(&cancel, |profiles| {
                let mut a = repository::Profile::new("DevA", "192.168.1.10:48989", None, None)?;
                a.configure(&settings_a);
                let id_a = a.id().unwrap();
                let mut b = repository::Profile::new("DevB", "192.168.1.11:48989", None, None)?;
                b.configure(&settings_b);
                let id_b = b.id().unwrap();
                profiles.push(a);
                profiles.push(b);
                Ok((id_a, id_b))
            })
            .unwrap();

        // Player toggles Device A to fullscreen; Device B must remain unaffected.
        let mut map = serde_json::Map::new();
        map.insert(id_a.to_string(), serde_json::Value::String("fullscreen".into()));
        write_text_atomic(&modes_path, &serde_json::to_string_pretty(&map).unwrap()).unwrap();

        let keys = dir.join("player-key-modes.json");
        write_text_atomic(&keys, &serde_json::json!({id_a.to_string(): "never"}).to_string()).unwrap();
        assert_eq!(sync_player_mode_in(&repo, &keys, id_b, true), None);
        assert_eq!(sync_player_mode_in(&repo, &keys, id_a, true).as_deref(), Some("never"));
        assert_eq!(sync_player_mode_in(&repo, &keys, id_a, true), None);
        repo.mutate(&cancel, |profiles| {
            let a = profiles.iter().find(|p| p.id() == Some(id_a)).unwrap();
            let settings = a.device().unwrap().stream_settings.unwrap();
            assert_eq!(settings.extras.capture_system_keys, "never");
            assert_eq!(settings.key_map_preset, "swap_ctrl_meta");
            Ok(())
        }).unwrap();
        assert_eq!(sync_player_display_mode_in(&repo, &modes_path, id_b), None);
        assert_eq!(
            sync_player_display_mode_in(&repo, &modes_path, id_a).as_deref(),
            Some("fullscreen")
        );
        // Consumed once; second sync returns None.
        assert_eq!(sync_player_display_mode_in(&repo, &modes_path, id_a), None);

        // Player toggles Device B to windowed; Device A stays fullscreen.
        let mut map = serde_json::Map::new();
        map.insert(id_b.to_string(), serde_json::Value::String("windowed".into()));
        write_text_atomic(&modes_path, &serde_json::to_string_pretty(&map).unwrap()).unwrap();

        assert_eq!(
            sync_player_display_mode_in(&repo, &modes_path, id_b).as_deref(),
            Some("windowed")
        );
        assert_eq!(sync_player_display_mode_in(&repo, &modes_path, id_a), None);

        let loaded = repo.load().unwrap();
        let dev_a = loaded
            .iter()
            .find(|p| p.id() == Some(id_a))
            .unwrap()
            .device()
            .unwrap();
        let dev_b = loaded
            .iter()
            .find(|p| p.id() == Some(id_b))
            .unwrap()
            .device()
            .unwrap();
        assert_eq!(dev_a.stream_settings.unwrap().display_mode, "fullscreen");
        assert_eq!(dev_b.stream_settings.unwrap().display_mode, "windowed");

        // Clearing stale player display mode for A leaves B's pending mode intact.
        let mut map = serde_json::Map::new();
        map.insert(id_a.to_string(), serde_json::Value::String("windowed".into()));
        map.insert(id_b.to_string(), serde_json::Value::String("fullscreen".into()));
        write_text_atomic(&modes_path, &serde_json::to_string_pretty(&map).unwrap()).unwrap();

        clear_player_display_mode_at(&modes_path, id_a);
        assert_eq!(sync_player_display_mode_in(&repo, &modes_path, id_a), None);
        assert_eq!(
            sync_player_display_mode_in(&repo, &modes_path, id_b).as_deref(),
            Some("fullscreen")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn player_hud_mode_sync_updates_both_representations_and_is_isolated() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-player-hud-sync-{}-{}",
            std::process::id(),
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let hosts_path = dir.join("hosts.json");
        let modes_path = dir.join("player-hud-modes.json");
        let repo = Repository::for_test(hosts_path);
        let cancel = AtomicBool::new(false);

        let mut settings_a = StreamSettings::default();
        settings_a.extras.set_hud_mode("off");
        let mut settings_b = StreamSettings::default();
        settings_b.extras.set_hud_mode("simple");

        let (id_a, id_b) = repo
            .mutate(&cancel, |profiles| {
                let mut a = repository::Profile::new("DevA", "192.168.1.10:48989", None, None)?;
                a.configure(&settings_a);
                let id_a = a.id().unwrap();
                let mut b = repository::Profile::new("DevB", "192.168.1.11:48989", None, None)?;
                b.configure(&settings_b);
                let id_b = b.id().unwrap();
                profiles.push(a);
                profiles.push(b);
                Ok((id_a, id_b))
            })
            .unwrap();

        let mut map = serde_json::Map::new();
        map.insert(id_a.to_string(), serde_json::Value::String("detailed".into()));
        write_text_atomic(&modes_path, &serde_json::to_string_pretty(&map).unwrap()).unwrap();

        assert_eq!(sync_player_hud_mode_in(&repo, &modes_path, id_b), None);
        assert_eq!(
            sync_player_hud_mode_in(&repo, &modes_path, id_a).as_deref(),
            Some("detailed")
        );
        assert_eq!(sync_player_hud_mode_in(&repo, &modes_path, id_a), None);

        let loaded = repo.load().unwrap();
        let dev_a = loaded
            .iter()
            .find(|p| p.id() == Some(id_a))
            .unwrap()
            .device()
            .unwrap();
        let dev_b = loaded
            .iter()
            .find(|p| p.id() == Some(id_b))
            .unwrap()
            .device()
            .unwrap();
        let extras_a = dev_a.stream_settings.unwrap().extras;
        let extras_b = dev_b.stream_settings.unwrap().extras;
        assert_eq!(extras_a.effective_hud_mode(), "detailed");
        assert!(extras_a.show_performance_overlay);
        assert_eq!(extras_b.effective_hud_mode(), "simple");
        assert!(extras_b.show_performance_overlay);

        let mut map = serde_json::Map::new();
        map.insert(id_b.to_string(), serde_json::Value::String("off".into()));
        write_text_atomic(&modes_path, &serde_json::to_string_pretty(&map).unwrap()).unwrap();
        assert_eq!(
            sync_player_hud_mode_in(&repo, &modes_path, id_b).as_deref(),
            Some("off")
        );
        let loaded = repo.load().unwrap();
        let dev_b = loaded
            .iter()
            .find(|p| p.id() == Some(id_b))
            .unwrap()
            .device()
            .unwrap();
        let extras_b = dev_b.stream_settings.unwrap().extras;
        assert_eq!(extras_b.effective_hud_mode(), "off");
        assert!(!extras_b.show_performance_overlay);

        let mut map = serde_json::Map::new();
        map.insert(id_a.to_string(), serde_json::Value::String("simple".into()));
        map.insert(id_b.to_string(), serde_json::Value::String("detailed".into()));
        write_text_atomic(&modes_path, &serde_json::to_string_pretty(&map).unwrap()).unwrap();
        clear_player_hud_mode_at(&modes_path, id_a);
        assert_eq!(sync_player_hud_mode_in(&repo, &modes_path, id_a), None);
        assert_eq!(
            sync_player_hud_mode_in(&repo, &modes_path, id_b).as_deref(),
            Some("detailed")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn auto_configure_respects_revision_and_never_clobbers_user_settings() {
        let profile = repository::Profile::new("Desk", "192.168.10.20", None, None).unwrap();
        let id = profile.id().unwrap();
        let mut profiles = vec![profile];

        // 1. Stale revision skips Initialize even when profile is still uninitialized.
        let mut init_settings = StreamSettings::default();
        init_settings.resolution = "2560x1440".into();
        let skipped = apply_auto_configure_if_unchanged(
            &mut profiles,
            id,
            2,
            1,
            AutoConfigureUpdate::Initialize {
                settings: init_settings.clone(),
                display: Some("DISPLAY1".into()),
            },
        )
        .unwrap();
        assert!(!skipped);
        assert!(profiles[0].device().unwrap().stream_settings.is_none());

        // 2. Matching revision applies Initialize when profile has no saved stream_settings.
        let applied = apply_auto_configure_if_unchanged(
            &mut profiles,
            id,
            1,
            1,
            AutoConfigureUpdate::Initialize {
                settings: init_settings.clone(),
                display: Some("DISPLAY1".into()),
            },
        )
        .unwrap();
        assert!(applied);
        let dev = profiles[0].device().unwrap();
        assert_eq!(dev.display_id.as_deref(), Some("DISPLAY1"));
        assert_eq!(dev.stream_settings.as_ref().unwrap().resolution, "2560x1440");

        // 3. Subsequent Initialize does not overwrite already-configured user settings even with matching revision.
        let mut user_settings = StreamSettings::default();
        user_settings.resolution = "3840x2160".into();
        user_settings.bitrate_kbps = 150_000;
        user_settings.video_codec = "av1".into();
        profiles[0].configure(&user_settings);
        let skipped_overwrite = apply_auto_configure_if_unchanged(
            &mut profiles,
            id,
            1,
            1,
            AutoConfigureUpdate::Initialize {
                settings: init_settings,
                display: Some("DISPLAY2".into()),
            },
        )
        .unwrap();
        assert!(!skipped_overwrite);
        assert_eq!(
            profiles[0].device().unwrap().stream_settings.unwrap().resolution,
            "3840x2160"
        );

        // 4. FallbackVideoCodec updates only video_codec when revision and expected_codec match.
        let skipped_mismatch = apply_auto_configure_if_unchanged(
            &mut profiles,
            id,
            3,
            3,
            AutoConfigureUpdate::FallbackVideoCodec {
                expected_codec: "hevc".into(),
                fallback_codec: "auto".into(),
            },
        )
        .unwrap();
        assert!(!skipped_mismatch);
        assert_eq!(
            profiles[0].device().unwrap().stream_settings.unwrap().video_codec,
            "av1"
        );

        let applied_fallback = apply_auto_configure_if_unchanged(
            &mut profiles,
            id,
            3,
            3,
            AutoConfigureUpdate::FallbackVideoCodec {
                expected_codec: "av1".into(),
                fallback_codec: "auto".into(),
            },
        )
        .unwrap();
        assert!(applied_fallback);
        let final_settings = profiles[0].device().unwrap().stream_settings.unwrap();
        assert_eq!(final_settings.video_codec, "auto");
        assert_eq!(final_settings.resolution, "3840x2160");
        assert_eq!(final_settings.bitrate_kbps, 150_000);
    }
}
