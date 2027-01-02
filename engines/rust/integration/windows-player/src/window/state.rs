use super::{
    config::Config,
    drop_target::{DropHoverState, DropSignal, DroppedFilesEvent},
    render::{Bitmap, ChromeLayout, GpuPresentKey, PaintBuffer, SurfaceRetryState},
};
use crate::{
    chrome::{Button, Chrome},
    compact::CompactWindow,
    ipc::MicrophoneStatus,
    loading::Phase as WaitPhase,
    mouse::{AbsoluteClip, RelativeMouse},
    performance::Performance,
    stats_hud::StatsHud,
    system_keys::{Policy as SystemKeyPolicy, SystemKeys},
    virtual_pad::VirtualPad,
};
use piulink_windows_player::{
    FrameBytes, GpuFrame, Input, Packed444Format, VideoColor, VideoSurface, VideoSurfaceHandle,
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, VecDeque},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, RRF_RT_REG_DWORD,
    },
    UI::WindowsAndMessaging::WINDOWPLACEMENT,
};

static JSON_TEMP_SEQ_DEFAULT: AtomicU64 = AtomicU64::new(1);

fn atomic_write_json_file(path: &std::path::Path, content: &str) -> std::io::Result<()> {
    use std::io::Write;
    let seq = JSON_TEMP_SEQ_DEFAULT.fetch_add(1, Ordering::Relaxed);
    let tmp_path = path.with_extension(format!("json.tmp-{}-{seq}", std::process::id()));
    {
        let mut tmp_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        tmp_file.write_all(content.as_bytes())?;
        tmp_file.sync_all()?;
    }

    let src_w: Vec<u16> = tmp_path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut last_err = None;
    for attempt in 0..3u32 {
        let ok = unsafe {
            MoveFileExW(
                src_w.as_ptr(),
                dst_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        last_err = Some(std::io::Error::last_os_error());
        if attempt < 2 {
            std::thread::sleep(Duration::from_millis(15u64 << attempt));
        }
    }
    let _ = std::fs::remove_file(&tmp_path);
    Err(last_err.unwrap_or_else(|| std::io::Error::other("atomic JSON replace failed")))
}

const CLIENT_SETTINGS_KEY: *const u16 =
    windows_sys::core::w!(r"Software\ATIPiu Labs\PiuLink Client");
const HOST_SCREEN_OFF_VALUE: *const u16 = windows_sys::core::w!("HostScreenOff");
const LOCK_ON_DISCONNECT_VALUE: *const u16 = windows_sys::core::w!("LockOnDisconnect");
const AUTO_FIT_DISPLAY_VALUE: *const u16 = windows_sys::core::w!("AutoFitDisplay");

pub(super) fn load_auto_fit_display() -> bool {
    load_bool_setting_at(CLIENT_SETTINGS_KEY, AUTO_FIT_DISPLAY_VALUE)
}

pub(super) fn save_auto_fit_display(enabled: bool) {
    save_bool_setting_at(CLIENT_SETTINGS_KEY, AUTO_FIT_DISPLAY_VALUE, enabled);
}

pub(super) fn load_host_screen_off() -> bool {
    load_bool_setting_at(CLIENT_SETTINGS_KEY, HOST_SCREEN_OFF_VALUE)
}

pub(super) fn save_host_screen_off(enabled: bool) {
    save_bool_setting_at(CLIENT_SETTINGS_KEY, HOST_SCREEN_OFF_VALUE, enabled);
}

pub(super) fn load_lock_on_disconnect() -> bool {
    load_bool_setting_at(CLIENT_SETTINGS_KEY, LOCK_ON_DISCONNECT_VALUE)
}

pub(super) fn save_lock_on_disconnect(enabled: bool) {
    save_bool_setting_at(CLIENT_SETTINGS_KEY, LOCK_ON_DISCONNECT_VALUE, enabled);
}

pub(super) fn save_capture_system_keys_preference(mode: &str) {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let dir = std::path::PathBuf::from(local_app_data).join("PiuLink").join("Client");
    if let Ok(id) = std::env::var("PIULINK_PROFILE_ID") {
        if !id.trim().is_empty() {
            save_profile_value_to_path(&dir.join("player-key-modes.json"), &id, mode);
            return;
        }
    }
    let path = dir.join("default-stream-settings.json");
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let Some(_lock) = JsonFileLock::acquire(&path) else {
        return;
    };
    let mut value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "captureSystemKeys".to_string(),
            serde_json::Value::String(mode.to_string()),
        );
        if let Ok(text) = serde_json::to_string_pretty(&value) {
            let _ = atomic_write_json_file(&path, &text);
        }
    }
}

pub(super) fn save_display_mode_preference(mode: &str) {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let client_dir = std::path::PathBuf::from(local_app_data)
        .join("PiuLink")
        .join("Client");
    let profile_id = std::env::var("PIULINK_PROFILE_ID")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if let Some(profile_id) = profile_id {
        let path = client_dir.join("player-display-modes.json");
        save_profile_display_mode_to_path(&path, &profile_id, mode);
    } else {
        let path = client_dir.join("default-stream-settings.json");
        save_display_mode_preference_to_path(&path, mode);
    }
}

pub(super) fn save_hud_mode_preference(
    mode: piulink_client_app::HudMode,
    last_active: Option<piulink_client_app::HudMode>,
) {
    let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") else {
        return;
    };
    let client_dir = std::path::PathBuf::from(local_app_data)
        .join("PiuLink")
        .join("Client");
    let profile_id = std::env::var("PIULINK_PROFILE_ID")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if let Some(profile_id) = profile_id {
        let path = client_dir.join("player-hud-modes.json");
        save_profile_hud_mode_to_path(&path, &profile_id, mode, last_active);
    } else {
        let path = client_dir.join("default-stream-settings.json");
        save_default_hud_mode_to_path(&path, mode, last_active);
    }
}

struct JsonFileLock(std::path::PathBuf);

impl JsonFileLock {
    fn acquire(target: &std::path::Path) -> Option<Self> {
        let lock_path = target.with_extension("json.lock");
        if let Some(parent) = lock_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(_) => return Some(Self(lock_path)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if let Ok(meta) = std::fs::metadata(&lock_path) {
                        if let Ok(modified) = meta.modified() {
                            if modified.elapsed().unwrap_or_default()
                                > std::time::Duration::from_secs(5)
                            {
                                let _ = std::fs::remove_file(&lock_path);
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

impl Drop for JsonFileLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn save_profile_hud_mode_to_path(
    path: &std::path::Path,
    profile_id: &str,
    mode: piulink_client_app::HudMode,
    last_active: Option<piulink_client_app::HudMode>,
) {
    let key = profile_id.trim().to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let Some(_lock) = JsonFileLock::acquire(path) else {
        eprintln!("WARN: skipped saving profile HUD mode (lock timeout): {}", path.display());
        return;
    };
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = value.as_object_mut() {
        let prev_last_active = obj.get(&key).and_then(|existing| match existing {
            serde_json::Value::String(s) if matches!(s.as_str(), "simple" | "detailed") => {
                Some(s.clone())
            }
            serde_json::Value::Object(map) => map
                .get("lastActiveHudMode")
                .and_then(|v| v.as_str())
                .filter(|s| matches!(*s, "simple" | "detailed"))
                .or_else(|| {
                    map.get("hudMode")
                        .and_then(|v| v.as_str())
                        .filter(|s| matches!(*s, "simple" | "detailed"))
                })
                .map(str::to_owned),
            _ => None,
        });
        let resolved_last_active = if mode.is_visible() {
            Some(mode.as_str().to_string())
        } else {
            last_active
                .filter(|m| m.is_visible())
                .map(|m| m.as_str().to_string())
                .or(prev_last_active)
        };
        let mut entry = serde_json::Map::new();
        entry.insert(
            "hudMode".to_string(),
            serde_json::Value::String(mode.as_str().to_string()),
        );
        if let Some(last) = resolved_last_active {
            entry.insert(
                "lastActiveHudMode".to_string(),
                serde_json::Value::String(last),
            );
        }
        obj.insert(key, serde_json::Value::Object(entry));
        let Ok(updated) = serde_json::to_string_pretty(&value) else {
            return;
        };
        if let Err(err) = atomic_write_json_file(path, &updated) {
            eprintln!("WARN: failed to persist profile HUD mode atomically: {err}");
        }
    }
}

fn save_default_hud_mode_to_path(
    path: &std::path::Path,
    mode: piulink_client_app::HudMode,
    last_active: Option<piulink_client_app::HudMode>,
) {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let Some(_lock) = JsonFileLock::acquire(path) else {
        eprintln!("WARN: skipped saving default HUD mode (lock timeout): {}", path.display());
        return;
    };
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = value.as_object_mut() {
        let prev_active = obj
            .get("hudMode")
            .and_then(|v| v.as_str())
            .filter(|s| matches!(*s, "simple" | "detailed"))
            .or_else(|| {
                obj.get("lastActiveHudMode")
                    .and_then(|v| v.as_str())
                    .filter(|s| matches!(*s, "simple" | "detailed"))
            })
            .map(str::to_owned);
        let resolved_last_active = if mode.is_visible() {
            Some(mode.as_str().to_string())
        } else {
            last_active
                .filter(|m| m.is_visible())
                .map(|m| m.as_str().to_string())
                .or(prev_active)
        };
        obj.insert(
            "hudMode".to_string(),
            serde_json::Value::String(mode.as_str().to_string()),
        );
        if let Some(last) = resolved_last_active {
            obj.insert(
                "lastActiveHudMode".to_string(),
                serde_json::Value::String(last),
            );
        }
        obj.insert(
            "showPerformanceOverlay".to_string(),
            serde_json::Value::Bool(mode.is_visible()),
        );
        let Ok(updated) = serde_json::to_string_pretty(&value) else {
            return;
        };
        if let Err(err) = atomic_write_json_file(path, &updated) {
            eprintln!("WARN: failed to persist default HUD mode atomically: {err}");
        }
    }
}

fn normalize_display_mode(mode: &str) -> &'static str {
    match mode {
        "borderless" => "borderless",
        "fullscreen" => "fullscreen",
        _ => "windowed",
    }
}

fn save_profile_display_mode_to_path(path: &std::path::Path, profile_id: &str, mode: &str) {
    save_profile_value_to_path(path, profile_id, normalize_display_mode(mode));
}

fn save_profile_value_to_path(
    path: &std::path::Path,
    profile_id: &str,
    mode: &str,
) {
    let key = profile_id.trim().to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            eprintln!("WARN: failed to create display mode directory: {err}");
            return;
        }
    }
    let Some(_lock) = JsonFileLock::acquire(path) else {
        eprintln!(
            "WARN: skipped saving profile display mode (lock timeout): {}",
            path.display()
        );
        return;
    };
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            key,
            serde_json::Value::String(mode.to_string()),
        );
        let Ok(updated) = serde_json::to_string_pretty(&value) else {
            return;
        };
        if let Err(err) = atomic_write_json_file(path, &updated) {
            eprintln!("WARN: failed to persist profile display mode atomically: {err}");
        }
    }
}

fn save_display_mode_preference_to_path(path: &std::path::Path, mode: &str) {
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            eprintln!("WARN: failed to create display mode directory: {err}");
            return;
        }
    }
    let Some(_lock) = JsonFileLock::acquire(path) else {
        eprintln!("WARN: skipped saving display mode preference (lock timeout): {}", path.display());
        return;
    };
    let mut value = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "displayMode".to_string(),
            serde_json::Value::String(normalize_display_mode(mode).to_string()),
        );
        let Ok(updated) = serde_json::to_string_pretty(&value) else {
            return;
        };
        if let Err(err) = atomic_write_json_file(path, &updated) {
            eprintln!("WARN: failed to persist default display mode atomically: {err}");
        }
    }
}

pub(super) fn stream_trace_flag_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        std::path::PathBuf::from(base)
            .join("ATIPiu Labs")
            .join("PiuLink Client")
            .join("debug-trace.flag")
    })
}

pub(super) fn stream_trace_enabled() -> bool {
    if std::env::var("PIULINK_STREAM_TRACE")
        .ok()
        .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "on" | "ON"))
    {
        return true;
    }
    stream_trace_flag_path().is_some_and(|p| p.exists())
}

pub(super) fn detailed_hud_log_path() -> Option<std::path::PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        std::path::PathBuf::from(base)
            .join("ATIPiu Labs")
            .join("PiuLink Client")
            .join("logs")
            .join("stream-hud.jsonl")
    })
}

pub(super) fn log_stream_trace(event: &str, data: serde_json::Value) {
    if !stream_trace_enabled() {
        return;
    }
    let ts_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let line = serde_json::json!({
        "tsMs": ts_ms,
        "event": event,
        "data": data,
    })
    .to_string();
    piulink_windows_player::append_stream_trace_line(&line);
}

fn load_bool_setting_at(subkey: *const u16, value_name: *const u16) -> bool {
    let mut value = 0u32;
    let mut size = std::mem::size_of_val(&value) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value_name,
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        )
    };
    result == ERROR_SUCCESS && value != 0
}

fn save_bool_setting_at(subkey: *const u16, value_name: *const u16, enabled: bool) {
    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    let mut key = null_mut();
    let result = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey,
            0,
            null(),
            0,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            null(),
            &mut key,
            null_mut(),
        )
    };
    if result != ERROR_SUCCESS {
        return;
    }
    let key = Key(key);
    let value = u32::from(enabled);
    unsafe {
        RegSetValueExW(
            key.0,
            value_name,
            0,
            REG_DWORD,
            (&value as *const u32).cast(),
            std::mem::size_of_val(&value) as u32,
        );
    }
}

pub(super) type FrameSlot = Arc<Mutex<Option<Arc<Picture>>>>;
pub(super) type GpuSlot = Arc<Mutex<Option<VideoSurfaceHandle>>>;

pub(super) struct Picture {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) serial: u64,
    pub(super) bytes: Vec<u8>,
    pub(super) gpu_frame: Option<GpuFrame>,
    pub(super) format: PictureFormat,
    pub(super) bitmap: OnceLock<Option<Bitmap>>,
}

impl FrameBytes for Picture {
    fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum PictureFormat {
    Nv12,
    P010,
    Chroma444(Packed444Format),
}

impl PictureFormat {
    pub(super) fn hdr(self) -> bool {
        matches!(self, Self::P010 | Self::Chroma444(Packed444Format::Y410))
    }

    pub(super) fn color(self, full: bool) -> VideoColor {
        match (self, full) {
            (Self::Nv12, false) => VideoColor::Bt709Limited,
            (Self::Nv12, true) => VideoColor::Bt709Full,
            (Self::P010, _) => VideoColor::Hdr10,
            (Self::Chroma444(Packed444Format::Ayuv), false) => VideoColor::Bt709Limited444,
            (Self::Chroma444(Packed444Format::Ayuv), true) => VideoColor::Bt709Full444,
            (Self::Chroma444(Packed444Format::Y410), _) => VideoColor::Hdr10444,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BorderlessWindowState {
    pub(super) previous_style: u32,
}

#[derive(Clone, Copy)]
pub(super) enum HotkeyAction {
    Close,
    Release,
    OpenMenu,
    ToggleFullscreen,
}

pub(super) struct State {
    pub(super) stop: Arc<AtomicBool>,
    pub(super) picture: FrameSlot,
    pub(super) input: mpsc::Sender<Input>,
    pub(super) keys: RefCell<BTreeSet<u8>>,
    pub(super) shortcut_keys: RefCell<BTreeSet<u8>>,
    pub(super) hotkey_keys: RefCell<BTreeMap<u8, HotkeyAction>>,
    pub(super) key_mapping: RefCell<piulink_client_app::key_mapping::KeyMappingTable>,
    pub(super) buttons: RefCell<BTreeSet<u8>>,
    pub(super) mouse: Cell<Option<(i32, i32)>>,
    pub(super) relative_mouse: RelativeMouse,
    pub(super) absolute_clip: AbsoluteClip,
    pub(super) pointer_region_override: Cell<Option<bool>>,
    pub(super) pointer_lock_suspended: Cell<bool>,
    pub(super) auto_capture_escaped: Cell<bool>,
    pub(super) menu_open: Cell<bool>,
    pub(super) pending_close: Cell<bool>,
    pub(super) fullscreen_pointer_lock: bool,
    pub(super) fullscreen_mode_name: &'static str,
    pub(super) pointer_video_size: Cell<Option<(u32, u32)>>,
    pub(super) absolute: Cell<bool>,
    pub(super) windowed: Cell<Option<WINDOWPLACEMENT>>,
    pub(super) borderless_window: Cell<Option<BorderlessWindowState>>,
    pub(super) compact: Cell<Option<CompactWindow>>,
    pub(super) zoom_percent: Cell<u16>,
    pub(super) remote_scale_percent: Cell<u16>,
    pub(super) controls: Arc<Controls>,
    pub(super) host_name: Option<String>,
    pub(super) chrome: RefCell<Option<std::rc::Rc<Chrome>>>,
    pub(super) show_toolbar: Cell<bool>,
    pub(super) show_guide: Cell<bool>,
    pub(super) hovered: Cell<Button>,
    pub(super) pressed: Cell<Button>,
    pub(super) phase: Cell<WaitPhase>,
    pub(super) failure: Cell<Option<&'static str>>,
    pub(super) tick: Cell<u8>,
    pub(super) playing: Cell<bool>,
    pub(super) auto_reconnect: bool,
    pub(super) presented: Cell<u64>,
    pub(super) user_closed: Cell<bool>,
    pub(super) fullscreen_on_ready: Cell<bool>,
    pub(super) virtual_pad: RefCell<Option<VirtualPad>>,
    pub(super) surface: RefCell<Option<VideoSurface>>,
    pub(super) gpu_surface: GpuSlot,
    pub(super) stats_hud: RefCell<StatsHud>,
    pub(super) surface_retry: Cell<SurfaceRetryState>,
    pub(super) surface_monitor: Cell<isize>,
    pub(super) last_gpu_present: Cell<Option<GpuPresentKey>>,
    pub(super) last_chrome_layout: Cell<Option<ChromeLayout>>,
    pub(super) armed_toast_revision: Cell<Option<u64>>,
    pub(super) paint_buffer: RefCell<PaintBuffer>,
    pub(super) full_color_range: bool,
    pub(super) enable_vsync: bool,
    pub(super) key_policy: Cell<SystemKeyPolicy>,
    pub(super) prev_active_key_policy: Cell<SystemKeyPolicy>,
    pub(super) system_keys: RefCell<Option<SystemKeys>>,
    pub(super) codec_alignment: piulink_client_app::CodecAlignment,
    pub(super) auto_fit_debouncer: RefCell<piulink_client_app::AdaptiveResizeDebouncer>,
    pub(super) drop_hover: Cell<Option<DropHoverState>>,
    pub(super) drop_receiver: RefCell<Option<mpsc::Receiver<DropSignal>>>,
    pub(super) lmb_drag_origin: Cell<Option<(i32, i32)>>,
    pub(super) drag_out_emitted: Cell<bool>,
}

pub(super) struct Controls {
    pub(super) live_display: bool,
    pub(super) is_macos_host: bool,
    pub(super) bitrate_ceiling: i32,
    pub(super) requested_bitrate: AtomicI32,
    pub(super) applied_bitrate: AtomicI32,
    pub(super) rate_supported: AtomicBool,
    pub(super) host_screen_off: AtomicBool,
    pub(super) lock_on_disconnect: AtomicBool,
    pub(super) auto_fit_display: AtomicBool,
    pub(super) can_restore_auto: bool,
    pub(super) auto_active: AtomicBool,
    pub(super) painting: AtomicBool,
    pub(super) first_presented: AtomicBool,
    pub(super) render_measurement: Mutex<(u32, Duration)>,
    pub(super) performance: Mutex<Performance>,
    pub(super) muted: AtomicBool,
    pub(super) view_only: AtomicBool,
    pub(super) hud_mode: AtomicU8,
    pub(super) last_active_hud_mode: AtomicU8,
    pub(super) persist_hud_mode: AtomicBool,
    pub(super) last_hud_log_ms: AtomicU64,
    pub(super) cursor_hidden: AtomicBool,
    pub(super) remote_cursor_hidden_acked: AtomicBool,
    pub(super) remote_cursor_hide_sent_ms: AtomicU64,
    pub(super) remote_cursor_hide_retries: AtomicU8,
    pub(super) remote_cursor_shape: AtomicU32,
    pub(super) fps_milli: AtomicI32,
    pub(super) focused: AtomicBool,
    pub(super) microphone: Option<Mutex<MicrophoneStatus>>,
    pub(super) microphone_intent: AtomicI32,
    pub(super) file_transfer_intent: AtomicBool,
    pub(super) unlock_screen_intent: AtomicBool,
    pub(super) codec_switch_intent: AtomicU8, // 0=none, 1=H.264, 2=HEVC, 3=AV1
    pub(super) can_switch_codec: bool,
    pub(super) active_codec: u8, // 0=H.264, 1=HEVC, 2=AV1
    pub(super) hevc_supported: bool,
    pub(super) av1_supported: bool,
    pub(super) auto_fit_intent: Mutex<Option<piulink_client_app::AutoFitTarget>>,
    pub(super) remote_scale_intent: AtomicU16,
    pub(super) pending_drops: Mutex<VecDeque<DroppedFilesEvent>>,
    pub(super) drag_out_intent: AtomicBool,
    pub(super) virtual_file_drag: bool,
    pub(super) foundation_microphone: bool,
    pub(super) microphone_port: AtomicU16,
}

impl Controls {
    pub(super) fn hud_mode_value(&self) -> piulink_client_app::HudMode {
        match self.hud_mode.load(std::sync::atomic::Ordering::Relaxed) {
            1 => piulink_client_app::HudMode::Simple,
            2 => piulink_client_app::HudMode::Detailed,
            _ => piulink_client_app::HudMode::Off,
        }
    }

    pub(super) fn hud_visible(&self) -> bool {
        self.hud_mode_value().is_visible()
    }

    pub(super) fn cycle_hud_mode(&self) -> piulink_client_app::HudMode {
        let next = self.hud_mode_value().next();
        let code = match next {
            piulink_client_app::HudMode::Off => 0,
            piulink_client_app::HudMode::Simple => 1,
            piulink_client_app::HudMode::Detailed => 2,
        };
        self.set_hud_mode(code)
    }

    pub(super) fn set_hud_mode(&self, code: u8) -> piulink_client_app::HudMode {
        let clamped = code.min(2);
        let prev = self.hud_mode.swap(clamped, std::sync::atomic::Ordering::Relaxed);
        if clamped == 1 || clamped == 2 {
            self.last_active_hud_mode
                .store(clamped, std::sync::atomic::Ordering::Relaxed);
        } else if prev == 1 || prev == 2 {
            self.last_active_hud_mode
                .store(prev, std::sync::atomic::Ordering::Relaxed);
        }
        let next = self.hud_mode_value();
        let last_active = match self
            .last_active_hud_mode
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            1 => Some(piulink_client_app::HudMode::Simple),
            2 => Some(piulink_client_app::HudMode::Detailed),
            _ => None,
        };
        if self.persist_hud_mode.load(std::sync::atomic::Ordering::Relaxed) {
            save_hud_mode_preference(next, last_active);
        }
        next
    }

    pub(super) fn maybe_log_detailed_hud(&self, info: Performance, width: u32, height: u32) {
        if !self.hud_mode_value().should_log_detailed() {
            return;
        }
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let prev = self.last_hud_log_ms.load(std::sync::atomic::Ordering::Relaxed);
        if now_ms.saturating_sub(prev) < 1000 {
            return;
        }
        self.last_hud_log_ms
            .store(now_ms, std::sync::atomic::Ordering::Relaxed);
        if let Some(path) = detailed_hud_log_path() {
            let line = info.detailed_log_jsonl(width, height);
            let _ = piulink_client_app::append_bounded_log_line(
                &path,
                &line,
                piulink_client_app::DEFAULT_GLOBAL_LOG_MAX_BYTES,
            );
        }
    }
}

impl State {
    pub(super) fn is_borderless_window(&self) -> bool {
        self.borderless_window.get().is_some()
    }

    pub(super) fn is_frameless(&self) -> bool {
        self.windowed.get().is_some() || self.borderless_window.get().is_some()
    }

    pub(super) fn enqueue(&self, event: Input) {
        let _ = self.input.send(event);
    }

    pub(super) fn try_enqueue(&self, event: Input) -> bool {
        self.input.send(event).is_ok()
    }
}

pub(super) fn detect_macos_host(
    remote_os: Option<&str>,
    display_id: Option<&str>,
    gfe_version: Option<&str>,
    app_version: Option<&str>,
) -> bool {
    if let Some(os) = remote_os.map(str::trim).filter(|s| !s.is_empty()) {
        return os.eq_ignore_ascii_case("macos")
            || os.eq_ignore_ascii_case("darwin")
            || os.eq_ignore_ascii_case("osx");
    }
    display_id.is_some_and(|id| id.starts_with("macos:"))
        || gfe_version.is_some_and(|v| v.to_ascii_lowercase().contains("mac"))
        || app_version.is_some_and(|v| v.to_ascii_lowercase().contains("mac"))
}

pub(super) const REMOTE_CURSOR_ACK_RETRY_MS: u64 = 400;
pub(super) const REMOTE_CURSOR_ACK_GRACE_MS: u64 = 1_500;
pub(super) const REMOTE_CURSOR_ACK_MAX_RETRIES: u8 = 2;

pub(super) fn monotonic_now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CursorAckWaitDecision {
    Wait,
    Retry,
    FallbackShow,
}

/// Evaluates whether local cursor should remain hidden while awaiting host `0x55a1 op=4` ack.
pub(super) fn cursor_ack_wait_decision(
    sent_ms: u64,
    retries: u8,
    now_ms: u64,
) -> CursorAckWaitDecision {
    if sent_ms == 0 {
        return CursorAckWaitDecision::FallbackShow;
    }
    let elapsed = now_ms.saturating_sub(sent_ms);
    if elapsed >= REMOTE_CURSOR_ACK_GRACE_MS {
        CursorAckWaitDecision::FallbackShow
    } else if retries < REMOTE_CURSOR_ACK_MAX_RETRIES
        && elapsed >= REMOTE_CURSOR_ACK_RETRY_MS.saturating_mul(u64::from(retries) + 1)
    {
        CursorAckWaitDecision::Retry
    } else {
        CursorAckWaitDecision::Wait
    }
}

pub(super) fn new_state(
    config: &Config,
    input: mpsc::Sender<Input>,
    key_mapping: piulink_client_app::key_mapping::KeyMappingTable,
    has_bridge: bool,
) -> Box<State> {
    let initial_hud_mode = config.initial_hud_mode();
    let initial_hud_code = match initial_hud_mode {
        piulink_client_app::HudMode::Off => 0,
        piulink_client_app::HudMode::Simple => 1,
        piulink_client_app::HudMode::Detailed => 2,
    };
    let initial_last_active_hud_code = if initial_hud_code != 0 {
        initial_hud_code
    } else if config
        .last_active_hud_mode
        .trim()
        .eq_ignore_ascii_case("detailed")
    {
        2
    } else if config
        .last_active_hud_mode
        .trim()
        .eq_ignore_ascii_case("simple")
    {
        1
    } else {
        0
    };
    let ceiling = config
        .bitrate_ceiling_kbps
        .unwrap_or(config.bitrate_kbps)
        .min(150_000);
    let is_macos_host = detect_macos_host(
        config.remote_os.as_deref(),
        config.display_id.as_deref(),
        config.gfe_version.as_deref(),
        config.app_version.as_deref(),
    );
    let active_codec = match config.resolve_codec() {
        Ok(piulink_windows_player::Codec::Hevc) => crate::stream_panel::CODEC_HEVC,
        Ok(piulink_windows_player::Codec::Av1) => crate::stream_panel::CODEC_AV1,
        _ => crate::stream_panel::CODEC_H264,
    };
    let hevc_supported = config
        .server_codec_modes
        .is_none_or(|modes| modes & 0x0100 != 0);
    let av1_supported = config
        .server_codec_modes
        .is_none_or(|modes| modes & 0x010000 != 0);
    let controls = Arc::new(Controls {
        live_display: std::env::var_os("PIULINK_SESSION_DISPLAY_CONTROL")
            .is_some_and(|value| value == "1"),
        is_macos_host,
        bitrate_ceiling: ceiling as i32,
        requested_bitrate: AtomicI32::new(-1),
        applied_bitrate: AtomicI32::new(-1),
        rate_supported: AtomicBool::new(false),
        host_screen_off: AtomicBool::new(load_host_screen_off()),
        lock_on_disconnect: AtomicBool::new(load_lock_on_disconnect()),
        auto_fit_display: AtomicBool::new(load_auto_fit_display()),
        can_restore_auto: config.auto_bitrate,
        auto_active: AtomicBool::new(config.auto_bitrate),
        painting: AtomicBool::new(true),
        first_presented: AtomicBool::new(false),
        render_measurement: Mutex::default(),
        performance: Mutex::default(),
        muted: AtomicBool::new(false),
        view_only: AtomicBool::new(false),
        hud_mode: AtomicU8::new(initial_hud_code),
        last_active_hud_mode: AtomicU8::new(initial_last_active_hud_code),
        persist_hud_mode: AtomicBool::new(true),
        last_hud_log_ms: AtomicU64::new(0),
        cursor_hidden: AtomicBool::new(false),
        remote_cursor_hidden_acked: AtomicBool::new(false),
        remote_cursor_hide_sent_ms: AtomicU64::new(0),
        remote_cursor_hide_retries: AtomicU8::new(0),
        remote_cursor_shape: AtomicU32::new(0),
        fps_milli: AtomicI32::new(0),
        focused: AtomicBool::new(false),
        microphone: (has_bridge
            && std::env::var_os("PIULINK_SESSION_MICROPHONE")
                .is_some_and(|value| value == "1" || value == "foundation"))
        .then(Mutex::default),
        microphone_intent: AtomicI32::new(0),
        file_transfer_intent: AtomicBool::new(false),
        unlock_screen_intent: AtomicBool::new(false),
        codec_switch_intent: AtomicU8::new(0),
        can_switch_codec: has_bridge,
        active_codec,
        hevc_supported,
        av1_supported,
        auto_fit_intent: Mutex::new(None),
        remote_scale_intent: AtomicU16::new(0),
        pending_drops: Mutex::new(VecDeque::new()),
        drag_out_intent: AtomicBool::new(false),
        virtual_file_drag: !std::env::var_os("PIULINK_VIRTUAL_FILE_DRAG")
            .is_some_and(|value| value == "0"),
        foundation_microphone: std::env::var_os("PIULINK_SESSION_MICROPHONE")
            .is_some_and(|value| value == "foundation"),
        microphone_port: AtomicU16::new(0),
    });
    Box::new(State {
        stop: Arc::new(AtomicBool::new(false)),
        picture: Arc::new(Mutex::new(None)),
        input,
        keys: RefCell::new(BTreeSet::new()),
        shortcut_keys: RefCell::new(BTreeSet::new()),
        hotkey_keys: RefCell::new(BTreeMap::new()),
        key_mapping: RefCell::new(key_mapping),
        buttons: RefCell::new(BTreeSet::new()),
        mouse: Cell::new(None),
        relative_mouse: RelativeMouse::default(),
        absolute_clip: AbsoluteClip::default(),
        pointer_region_override: Cell::new(None),
        pointer_lock_suspended: Cell::new(false),
        auto_capture_escaped: Cell::new(false),
        menu_open: Cell::new(false),
        pending_close: Cell::new(false),
        fullscreen_pointer_lock: config.display_mode == "fullscreen",
        fullscreen_mode_name: if config.display_mode == "borderless" {
            "borderless"
        } else {
            "fullscreen"
        },
        pointer_video_size: Cell::new(None),
        absolute: Cell::new(config.desktop_mouse_mode),
        windowed: Cell::new(None),
        borderless_window: Cell::new(None),
        compact: Cell::new(None),
        zoom_percent: Cell::new(100),
        remote_scale_percent: Cell::new(0),
        controls,
        host_name: config
            .host_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        chrome: RefCell::new(None),
        show_toolbar: Cell::new(false),
        show_guide: Cell::new(false),
        hovered: Cell::new(Button::None),
        pressed: Cell::new(Button::None),
        phase: Cell::new(WaitPhase::Preparing),
        failure: Cell::new(None),
        tick: Cell::new(4),
        playing: Cell::new(false),
        auto_reconnect: std::env::var_os("PIULINK_SESSION_RECONNECT")
            .is_some_and(|value| value == "1"),
        presented: Cell::new(0),
        user_closed: Cell::new(false),
        virtual_pad: RefCell::new(None),
        surface: RefCell::new(None),
        gpu_surface: Arc::new(Mutex::new(None)),
        stats_hud: RefCell::new(StatsHud::default()),
        surface_retry: Cell::new(SurfaceRetryState::default()),
        surface_monitor: Cell::new(0),
        last_gpu_present: Cell::new(None),
        last_chrome_layout: Cell::new(None),
        paint_buffer: RefCell::new(PaintBuffer::default()),
        full_color_range: config.color_range == "full",
        enable_vsync: resolve_enable_vsync(config.enable_vsync),
        key_policy: Cell::new(SystemKeyPolicy::from_setting(&config.capture_system_keys)),
        prev_active_key_policy: Cell::new({
            let parsed = SystemKeyPolicy::from_setting(&config.capture_system_keys);
            if matches!(parsed, SystemKeyPolicy::Never) {
                SystemKeyPolicy::Always
            } else {
                parsed
            }
        }),
        system_keys: RefCell::new(None),
        codec_alignment: piulink_client_app::CodecAlignment::from_codec_name(&config.codec),
        auto_fit_debouncer: RefCell::new(piulink_client_app::AdaptiveResizeDebouncer::default()),
        drop_hover: Cell::new(None),
        drop_receiver: RefCell::new(None),
        lmb_drag_origin: Cell::new(None),
        drag_out_emitted: Cell::new(false),
        armed_toast_revision: Cell::new(None),
        fullscreen_on_ready: Cell::new(matches!(
            config.display_mode.as_str(),
            "fullscreen" | "borderless"
        )),
    })
}

pub(super) fn resolve_enable_vsync(configured: Option<bool>) -> bool {
    configured.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{
        detect_macos_host, load_bool_setting_at, resolve_enable_vsync, save_bool_setting_at,
        save_default_hud_mode_to_path, save_display_mode_preference_to_path,
        save_profile_display_mode_to_path, save_profile_hud_mode_to_path, HOST_SCREEN_OFF_VALUE,
        LOCK_ON_DISCONNECT_VALUE,
    };
    use piulink_client_app::HudMode;
    use windows_sys::Win32::System::Registry::{RegDeleteKeyW, HKEY_CURRENT_USER};

    #[test]
    fn enable_vsync_defaults_to_false_for_low_latency_streaming() {
        assert!(!resolve_enable_vsync(None));
        assert!(!resolve_enable_vsync(Some(false)));
        assert!(resolve_enable_vsync(Some(true)));
    }

    #[test]
    fn save_display_mode_preference_creates_missing_file_and_preserves_existing_keys() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-player-disp-pref-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join("Client").join("default-stream-settings.json");

        save_display_mode_preference_to_path(&path, "windowed");
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["displayMode"], "windowed");

        std::fs::write(
            &path,
            serde_json::to_string_pretty(&serde_json::json!({
                "resolution": "2560x1440",
                "displayMode": "windowed"
            }))
            .unwrap(),
        )
        .unwrap();
        save_display_mode_preference_to_path(&path, "fullscreen");
        let updated: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(updated["resolution"], "2560x1440");
        assert_eq!(updated["displayMode"], "fullscreen");

        save_display_mode_preference_to_path(&path, "borderless");
        let borderless: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(borderless["displayMode"], "borderless");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_profile_display_mode_isolates_profiles_without_touching_defaults() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-player-prof-disp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join("Client").join("player-display-modes.json");

        save_profile_display_mode_to_path(&path, "11111111-1111-1111-1111-111111111111", "windowed");
        save_profile_display_mode_to_path(&path, "22222222-2222-2222-2222-222222222222", "borderless");

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["11111111-1111-1111-1111-111111111111"], "windowed");
        assert_eq!(parsed["22222222-2222-2222-2222-222222222222"], "borderless");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_hud_mode_preference_writes_tri_state_and_syncs_legacy_bool() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-player-hud-default-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join("Client").join("default-stream-settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&serde_json::json!({
                "resolution": "2560x1440",
                "displayMode": "windowed",
                "showPerformanceOverlay": false
            }))
            .unwrap(),
        )
        .unwrap();

        save_default_hud_mode_to_path(&path, HudMode::Detailed, Some(HudMode::Detailed));
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["resolution"], "2560x1440");
        assert_eq!(parsed["hudMode"], "detailed");
        assert_eq!(parsed["lastActiveHudMode"], "detailed");
        assert_eq!(parsed["showPerformanceOverlay"], true);

        save_default_hud_mode_to_path(&path, HudMode::Off, Some(HudMode::Detailed));
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(parsed["hudMode"], "off");
        assert_eq!(parsed["lastActiveHudMode"], "detailed");
        assert_eq!(parsed["showPerformanceOverlay"], false);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_profile_hud_mode_isolates_profiles_and_preserves_history() {
        let dir = std::env::temp_dir().join(format!(
            "piulink-player-hud-prof-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let path = dir.join("Client").join("player-hud-modes.json");

        save_profile_hud_mode_to_path(
            &path,
            "11111111-1111-1111-1111-111111111111",
            HudMode::Detailed,
            Some(HudMode::Detailed),
        );
        save_profile_hud_mode_to_path(
            &path,
            "11111111-1111-1111-1111-111111111111",
            HudMode::Off,
            Some(HudMode::Detailed),
        );
        save_profile_hud_mode_to_path(
            &path,
            "22222222-2222-2222-2222-222222222222",
            HudMode::Off,
            None,
        );

        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            parsed["11111111-1111-1111-1111-111111111111"]["hudMode"],
            "off"
        );
        assert_eq!(
            parsed["11111111-1111-1111-1111-111111111111"]["lastActiveHudMode"],
            "detailed"
        );
        assert_eq!(
            parsed["22222222-2222-2222-2222-222222222222"]["hudMode"],
            "off"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_macos_host_prefers_explicit_remote_os() {
        assert!(detect_macos_host(Some("macos"), None, None, None));
        assert!(detect_macos_host(Some("Darwin"), Some(""), None, None));
        assert!(!detect_macos_host(
            Some("windows"),
            Some("macos:1"),
            Some("mac"),
            None
        ));
        assert!(detect_macos_host(None, Some("macos:display-1"), None, None));
        assert!(!detect_macos_host(None, Some(""), None, None));
    }

    #[test]
    fn host_screen_off_round_trips_through_registry() {
        let subkey = format!(
            "Software\\ATIPiu Labs\\PiuLinkHostScreenOffTest-{}\0",
            std::process::id()
        );
        let wide: Vec<u16> = subkey.encode_utf16().collect();
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide.as_ptr()) };

        assert!(!load_bool_setting_at(wide.as_ptr(), HOST_SCREEN_OFF_VALUE));
        save_bool_setting_at(wide.as_ptr(), HOST_SCREEN_OFF_VALUE, true);
        assert!(load_bool_setting_at(wide.as_ptr(), HOST_SCREEN_OFF_VALUE));
        save_bool_setting_at(wide.as_ptr(), HOST_SCREEN_OFF_VALUE, false);
        assert!(!load_bool_setting_at(wide.as_ptr(), HOST_SCREEN_OFF_VALUE));

        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide.as_ptr()) };
    }

    #[test]
    fn lock_on_disconnect_round_trips_through_registry() {
        let subkey = format!(
            "Software\\ATIPiu Labs\\PiuLinkLockOnDisconnectTest-{}\0",
            std::process::id()
        );
        let wide: Vec<u16> = subkey.encode_utf16().collect();
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide.as_ptr()) };

        assert!(!load_bool_setting_at(
            wide.as_ptr(),
            LOCK_ON_DISCONNECT_VALUE
        ));
        save_bool_setting_at(wide.as_ptr(), LOCK_ON_DISCONNECT_VALUE, true);
        assert!(load_bool_setting_at(
            wide.as_ptr(),
            LOCK_ON_DISCONNECT_VALUE
        ));
        save_bool_setting_at(wide.as_ptr(), LOCK_ON_DISCONNECT_VALUE, false);
        assert!(!load_bool_setting_at(
            wide.as_ptr(),
            LOCK_ON_DISCONNECT_VALUE
        ));

        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide.as_ptr()) };
    }
}
