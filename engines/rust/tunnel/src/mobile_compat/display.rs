use super::{parse_literal_socket_addr, pinned_http_call, DEFAULT_COMPANION_PORT};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, time::Duration};
use uuid::Uuid;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDisplay {
    pub device_id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_rate: f64,
    pub is_primary: bool,
    pub is_virtual: bool,
    pub managed_virtual: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInventory {
    pub selected_device_id: String,
    pub exclusive: bool,
    pub displays: Vec<HostDisplay>,
}

pub(super) fn desktop_id(id: &str) -> bool {
    let canonical = id
        .strip_prefix('{')
        .and_then(|id| id.strip_suffix('}'))
        .unwrap_or(id);
    if (canonical.len() == 36 && Uuid::parse_str(canonical).is_ok())
        || id.strip_prefix("macos:").is_some_and(|number| {
            number
                .parse::<u32>()
                .is_ok_and(|value| value != 0 && value.to_string() == number)
        })
    {
        return true;
    }
    // Also accept Windows display device paths / instance IDs (e.g. `\\?\display#...`,
    // `root#display#...`, `\\.\display1`) used by virtual or non-UUID outputs.
    let trimmed = id.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 160
        && trimmed.bytes().all(|b| b.is_ascii_graphic())
        && (trimmed.starts_with(r"\\?\")
            || trimmed.starts_with(r"\\.\")
            || trimmed.contains('#'))
}

pub(super) fn decode_display_inventory(body: &[u8]) -> Result<DisplayInventory, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Inventory {
        exclusive_display: bool,
        displays: Vec<Display>,
        managed_virtual_display: Option<ManagedDisplay>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ManagedDisplay {
        device_id: String,
        enabled: bool,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Display {
        device_id: String,
        #[serde(default)]
        name: String,
        #[serde(default)]
        windows_name: String,
        #[serde(default)]
        width: Option<u32>,
        height: Option<u32>,
        refresh_rate: Option<f64>,
        #[serde(default)]
        is_primary: bool,
        #[serde(default)]
        is_virtual: bool,
        #[serde(default)]
        is_selected: bool,
        bounds: Option<Bounds>,
    }
    #[derive(Deserialize)]
    struct Bounds {
        width: i32,
        height: i32,
    }
    let invalid = || "invalid Host display inventory".to_string();
    let value: Inventory = serde_json::from_slice(body).map_err(|_| invalid())?;
    if value.displays.len() > 128 {
        return Err(invalid());
    }
    let managed_virtual = value
        .managed_virtual_display
        .filter(|display| display.enabled && desktop_id(&display.device_id.to_ascii_lowercase()))
        .map(|display| {
            display
                .device_id
                .to_ascii_lowercase()
                .trim_matches(['{', '}'])
                .to_owned()
        });
    let mut seen = std::collections::HashSet::new();
    let mut selected_device_id = String::new();
    let mut displays = Vec::new();
    let label = |text: String| {
        text.chars()
            .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
            .collect::<String>()
            .trim()
            .chars()
            .take(80)
            .collect::<String>()
    };
    for (index, row) in value.displays.into_iter().enumerate() {
        let id = row.device_id.to_ascii_lowercase();
        let canonical_id = id.trim_matches(['{', '}']).to_owned();
        if !desktop_id(&id) || !seen.insert(canonical_id.clone()) {
            return Err(invalid());
        }
        let managed_virtual =
            row.is_virtual && managed_virtual.as_deref() == Some(canonical_id.as_str());
        let width = row.width.unwrap_or(0);
        let height = row.height.unwrap_or(0);
        let active = id.starts_with("macos:")
            || row
                .bounds
                .is_some_and(|area| area.width > 0 && area.height > 0);
        if !managed_virtual && (!active || width == 0 || height == 0) {
            continue;
        }
        if row.is_selected {
            if !selected_device_id.is_empty() {
                return Err(invalid());
            }
            selected_device_id = id.clone();
        }
        let mut name = label(row.name);
        if name.is_empty() {
            name = label(row.windows_name);
        }
        if name.is_empty() {
            name = format!("Display {}", index + 1);
        }
        displays.push(HostDisplay {
            device_id: id,
            name,
            width,
            height,
            refresh_rate: row.refresh_rate.unwrap_or(0.0).max(0.0),
            is_primary: row.is_primary,
            is_virtual: row.is_virtual,
            managed_virtual,
        });
    }
    Ok(DisplayInventory {
        selected_device_id,
        exclusive: value.exclusive_display,
        displays,
    })
}

pub fn read_pinned_server_info(
    host: &str,
    https_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
) -> Result<String, String> {
    let (status, body) = pinned_http_call(
        host,
        https_port,
        pin,
        cert,
        key,
        "/serverinfo?uniqueid=0123456789ABCDEF",
        "application/xml",
        None,
        Duration::from_secs(4),
        64 * 1024,
    )?;
    if status != 200 {
        return Err(format!("Host could not confirm its route ({status})"));
    }
    String::from_utf8(body).map_err(|_| "invalid Host server information".to_string())
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MacLiveOutput {
    pub key: String,
    pub name: String,
    active: bool,
    pub capture: bool,
    capture_allowed: Option<bool>,
}

impl MacLiveOutput {
    fn selectable(&self) -> bool {
        self.active && self.capture_allowed == Some(true)
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(super) struct MacEncodedMode {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) fps: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MacLiveDisplayState {
    pub(super) outputs: Vec<MacLiveOutput>,
    pub(super) encoded_video: MacEncodedMode,
}

fn output_key_valid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl MacLiveDisplayState {
    pub(super) fn decode(body: &[u8]) -> Result<Self, String> {
        let mut state: Self =
            serde_json::from_slice(body).map_err(|_| "invalid Host session display response")?;
        if state.outputs.len() > 32
            || !(320..=8192).contains(&state.encoded_video.width)
            || !(240..=8192).contains(&state.encoded_video.height)
            || !(15..=240).contains(&state.encoded_video.fps)
        {
            return Err("invalid Host session display response".into());
        }
        let mut keys = std::collections::HashSet::new();
        for row in &mut state.outputs {
            row.key.make_ascii_lowercase();
            if !output_key_valid(&row.key)
                || !keys.insert(row.key.clone())
                || row.name.trim().is_empty()
                || row.name.chars().count() > 128
                || row.name.chars().any(char::is_control)
                || row.capture_allowed.is_none()
            {
                return Err("unsupported Host session display response".into());
            }
        }
        if state.outputs.iter().filter(|row| row.capture).count() != 1
            || !state.outputs.iter().any(|row| row.capture && row.active)
        {
            return Err("invalid Host session capture".into());
        }
        Ok(state)
    }

    pub(super) fn current(&self) -> &str {
        &self.outputs.iter().find(|row| row.capture).unwrap().key
    }
}

pub(super) fn mac_session_display_operation(
    mut call: impl FnMut(Option<&str>) -> Result<MacLiveDisplayState, String>,
    selection: Option<(&str, &str)>,
) -> Result<Vec<MacLiveOutput>, String> {
    let before = call(None)?;
    let after = if let Some((expected, target)) = selection {
        if !expected.eq_ignore_ascii_case(before.current())
            || target.eq_ignore_ascii_case(before.current())
            || !before
                .outputs
                .iter()
                .any(|row| row.selectable() && row.key.eq_ignore_ascii_case(target))
        {
            return Err("Host session display selection changed".into());
        }
        let after = call(Some(target))?;
        if !after.current().eq_ignore_ascii_case(target)
            || after.encoded_video != before.encoded_video
        {
            return Err(
                "Host did not confirm the selected capture with the same video mode".into(),
            );
        }
        after
    } else {
        before
    };
    Ok(after
        .outputs
        .into_iter()
        .filter(|row| row.capture || row.selectable())
        .collect())
}

fn is_local_session_host(host: &str) -> bool {
    let Some(addr) = parse_literal_socket_addr(host, 1) else {
        return false;
    };
    match addr {
        SocketAddr::V4(v4) => {
            let ip = v4.ip();
            let [a, b, ..] = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || (a == 100 && (64..=127).contains(&b))
        }
        SocketAddr::V6(v6) => {
            let ip = v6.ip();
            let link_local = (ip.segments()[0] & 0xffc0) == 0xfe80;
            if v6.scope_id() != 0 && !link_local {
                return false;
            }
            ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || link_local
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn mac_session_displays(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    session: &str,
    expected: &str,
    target: &str,
) -> Result<Vec<MacLiveOutput>, String> {
    if !is_local_session_host(host)
        || companion_port == 0
        || session.len() != 36
        || !Uuid::parse_str(session).is_ok_and(|id| !id.is_nil())
        || !((expected.is_empty() && target.is_empty())
            || (output_key_valid(expected) && output_key_valid(target)))
    {
        return Err("invalid Mac Host session route or selection".into());
    }
    mac_session_display_operation(
        |target| {
            let request = match target {
                Some(target) => {
                    serde_json::json!({"sessionId": session, "action": "capture", "key": target})
                }
                None => serde_json::json!({"sessionId": session, "action": "list"}),
            };
            let payload = serde_json::to_vec(&request).map_err(|e| e.to_string())?;
            let (status, body) = pinned_http_call(
                host,
                companion_port,
                pin,
                cert,
                key,
                "/v1/displays/session",
                "application/json",
                Some(&payload),
                Duration::from_secs(if target.is_some() { 12 } else { 5 }),
                128 * 1024,
            )?;
            if status != 200 {
                return Err(format!("Host session display request rejected ({status})"));
            }
            MacLiveDisplayState::decode(&body)
        },
        (!target.is_empty()).then_some((expected, target)),
    )
}

pub(super) const WINDOWS_MANAGED_DISPLAY: &str = "2be77985-808d-4ab4-8d1a-4428aa45642c";
pub(super) const WINDOWS_CAPTURE_UNIDENTIFIED: &str = "windows_capture_unidentified";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsVirtualExtension {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub capture: bool,
    #[serde(default)]
    pub device_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsSuperScreenState {
    pub(super) enabled: bool,
    pub(super) super_screen_available: bool,
    pub(super) display_name: String,
    pub(super) output_key: String,
    pub(super) video: MacEncodedMode,
    #[serde(skip)]
    pub(super) virtual_capture: bool,
    #[serde(skip)]
    pub(super) video_reported: bool,
    #[serde(skip)]
    pub(super) uses_virtual_resize: bool,
    pub(super) physical_desktop: Option<WindowsPhysicalDesktop>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) virtual_extension: Option<WindowsVirtualExtension>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct WindowsPhysicalDesktop {
    key: String,
    current: WindowsDesktopMode,
    modes: Vec<WindowsDesktopMode>,
    #[serde(default, rename = "resizeStreamAllowed", skip_serializing)]
    resize_stream_allowed: Option<bool>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
pub struct WindowsDesktopMode {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl WindowsSuperScreenState {
    pub(super) fn confirms_video_size(&self, mode: WindowsDesktopMode) -> bool {
        self.video_reported && self.video.width == mode.width && self.video.height == mode.height
    }
}

impl WindowsDesktopMode {
    fn valid(self) -> bool {
        (320..=8192).contains(&self.width) && self.width % 2 == 0
            && (240..=8192).contains(&self.height) && self.height % 2 == 0
            && (self.fps == 0 || (15..=480).contains(&self.fps))
    }

    fn valid_current(self) -> bool {
        (320..=8192).contains(&self.width)
            && (240..=8192).contains(&self.height)
            && (self.fps == 0 || (15..=480).contains(&self.fps))
    }
}

pub(super) fn windows_display_capabilities(body: &[u8]) -> Result<(bool, bool), String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Inventory {
        exclusive_display: bool,
        supports_session_displays: bool,
        #[allow(dead_code)]
        supports_session_output_keys: Option<bool>,
        managed_virtual_display: Option<ManagedDisplay>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ManagedDisplay {
        device_id: String,
    }
    let unavailable = || "Windows Host Super Screen is unavailable".to_string();
    let inventory: Inventory = serde_json::from_slice(body).map_err(|_| unavailable())?;
    if !inventory.supports_session_displays {
        return Err(unavailable());
    }
    let managed = inventory.managed_virtual_display.is_some_and(|display| {
        display.device_id.eq_ignore_ascii_case(WINDOWS_MANAGED_DISPLAY)
    });
    Ok((inventory.exclusive_display, managed))
}

pub(super) fn decode_windows_super_screen(body: &[u8], exclusive: bool, managed: bool) -> Result<WindowsSuperScreenState, String> {
    #[derive(Deserialize)]
    struct EncodedVideo {
        width: u32,
        height: u32,
        #[serde(default)]
        fps: u32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Reply {
        create_status: Option<String>,
        outputs: Vec<Output>,
        encoded_video: Option<EncodedVideo>,
        capture_desktop: Option<WindowsPhysicalDesktop>,
        virtual_desktop: Option<WindowsPhysicalDesktop>,
        virtual_extension: Option<WindowsVirtualExtension>,
    }
    #[derive(Deserialize)]
    struct Output {
        key: Option<String>,
        name: Option<String>,
        active: bool,
        capture: bool,
        #[serde(rename = "virtual")]
        virtual_display: bool,
    }

    let invalid = || "Windows Host did not confirm the Super Screen state".to_string();
    let reply: Reply = serde_json::from_slice(body).map_err(|e| format!("Windows Host session display JSON invalid: {e}"))?;
    if let Some(ref video) = reply.encoded_video {
        if !(320..=8192).contains(&video.width)
            || !(240..=8192).contains(&video.height)
            || video.width % 2 != 0
            || video.height % 2 != 0
            || !(video.fps == 0 || (15..=480).contains(&video.fps))
        {
            return Err(invalid());
        }
    }
    if reply.outputs.len() > 32 {
        return Err(invalid());
    }
    let mut captures = reply.outputs.iter().filter(|row| row.capture);
    let capture = captures
        .next()
        .ok_or_else(|| WINDOWS_CAPTURE_UNIDENTIFIED.to_string())?;
    let capture_key = capture.key.as_deref().unwrap_or("");
    let capture_name = capture.name.as_deref().unwrap_or("");
    let physical_active = reply.outputs.iter().any(|row| row.active && !row.virtual_display);
    if captures.next().is_some()
        || !capture.active
        || !output_key_valid(capture_key)
        || capture_name.trim().is_empty()
        || capture_name.chars().count() > 128
        || capture_name.chars().any(char::is_control)
        || (exclusive && (!capture.virtual_display || physical_active))
    {
        return Err(invalid());
    }
    let (desktop_source, uses_virtual_resize) = match reply.capture_desktop {
        Some(desktop) => (Some(desktop), false),
        None if capture.virtual_display => (
            reply
                .virtual_desktop
                .filter(|d| d.resize_stream_allowed == Some(true)),
            true,
        ),
        None => (None, false),
    };
    let physical_desktop = desktop_source
        .filter(|desktop| {
            desktop.key == capture_key && desktop.current.valid_current() && desktop.modes.len() <= 2048
        })
        .map(|mut desktop| {
            desktop.modes.retain(|mode| mode.valid());
            desktop.modes.sort_unstable_by_key(|mode| (mode.width, mode.height, mode.fps));
            desktop.modes.dedup();
            desktop
        });
    let video_reported = reply.encoded_video.is_some();
    let video = reply
        .encoded_video
        .map(|v| MacEncodedMode {
            width: v.width,
            height: v.height,
            fps: v.fps,
        })
        .unwrap_or_else(|| {
            physical_desktop
                .as_ref()
                .map(|d| MacEncodedMode {
                    width: d.current.width,
                    height: d.current.height,
                    fps: d.current.fps,
                })
                .unwrap_or(MacEncodedMode { width: 0, height: 0, fps: 0 })
        });
    Ok(WindowsSuperScreenState {
        enabled: exclusive,
        super_screen_available: managed && reply.create_status.as_deref() == Some("managed"),
        display_name: capture_name.to_owned(),
        output_key: capture_key.to_owned(),
        video,
        virtual_capture: capture.virtual_display,
        video_reported,
        uses_virtual_resize,
        physical_desktop,
        virtual_extension: reply.virtual_extension,
    })
}

pub enum WindowsDisplayChange<'a> {
    SuperScreen(bool),
    PhysicalMode { key: &'a str, mode: WindowsDesktopMode },
    StreamMode { key: &'a str, fps: u32 },
    VirtualExtension(bool),
}

pub fn windows_super_screen(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    session: &str,
    change: Option<WindowsDisplayChange<'_>>,
) -> Result<WindowsSuperScreenState, String> {
    if !is_local_session_host(host)
        || companion_port == 0
        || session.len() != 36
        || !Uuid::parse_str(session).is_ok_and(|id| !id.is_nil())
    {
        return Err("invalid Windows Host session route".into());
    }
    windows_super_screen_on_route(host, companion_port, pin, cert, key, session, change)
}

pub(super) fn windows_super_screen_on_route(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    session: &str,
    change: Option<WindowsDisplayChange<'_>>,
) -> Result<WindowsSuperScreenState, String> {
    let read_inventory = || {
        let (status, reply) = pinned_http_call(host, companion_port, pin, cert, key,
            "/v1/displays", "application/json", None, Duration::from_secs(5), 128 * 1024)?;
        if status != 200 {
            return Err(format!("Windows Host display inventory request rejected ({status})"));
        }
        windows_display_capabilities(&reply)
    };
    let request = |action: &str, target: Option<&str>, mode: Option<WindowsDesktopMode>, timeout| {
        let mut payload = serde_json::json!({"sessionId": session, "action": action});
        if let Some(target) = target {
            payload["key"] = serde_json::Value::String(target.into());
        }
        if let Some(mode) = mode {
            payload["width"] = mode.width.into();
            payload["height"] = mode.height.into();
            if mode.fps > 0 {
                payload["fps"] = mode.fps.into();
            }
        }
        let body = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
        let (status, reply) = pinned_http_call(host, companion_port, pin, cert, key,
            "/v1/displays/session", "application/json", Some(&body), timeout, 128 * 1024)?;
        if status != 200 {
            return Err(format!("Windows Host session display request rejected ({status})"));
        }
        Ok(reply)
    };
    let (exclusive, managed) = read_inventory()?;
    let current = request("list", None, None, Duration::from_secs(5))?;
    let before = decode_windows_super_screen(&current, exclusive, managed)?;
    let enabled = match change {
        Some(WindowsDisplayChange::PhysicalMode { key, mode }) => {
            let desktop = before.physical_desktop.as_ref().ok_or("Display mode is unavailable")?;
            if desktop.key != key || !desktop.modes.contains(&mode) {
                return Err("The selected display mode is no longer available".into());
            }
            if desktop.current == mode && before.confirms_video_size(mode) {
                return Ok(before);
            }
            let action = if before.uses_virtual_resize { "resize-stream" } else { "resize-display-stream" };
            let reply = request(action, Some(key), Some(mode), Duration::from_secs(25))?;
            let after = decode_windows_super_screen(&reply, exclusive, managed)?;
            let confirmed = after.physical_desktop.as_ref()
                .is_some_and(|desktop| {
                    desktop.key == key
                        && desktop.current.width == mode.width
                        && desktop.current.height == mode.height
                });
            if !confirmed || !after.confirms_video_size(mode) {
                return Err("Host did not confirm the desktop and encoded resolution".into());
            }
            return Ok(after);
        }
        Some(WindowsDisplayChange::StreamMode { key, fps }) => {
            if !(15..=240).contains(&fps)
                || before.output_key != key
                || !before.video_reported
                || before.video.fps == 0
            {
                return Err("The selected frame rate is unavailable".into());
            }
            if before.video.fps == fps {
                return Ok(before);
            }
            let mode = WindowsDesktopMode {
                width: before.video.width,
                height: before.video.height,
                fps,
            };
            let reply = request("stream-mode", Some(key), Some(mode), Duration::from_secs(25))?;
            let after = decode_windows_super_screen(&reply, exclusive, managed)?;
            if after.output_key != key || after.video.fps != fps || !after.confirms_video_size(mode) {
                return Err("Windows Host did not confirm the requested frame rate".into());
            }
            return Ok(after);
        }
        Some(WindowsDisplayChange::SuperScreen(enabled)) if enabled != before.enabled => {
            if !before.super_screen_available {
                return Err("Windows Host Super Screen is unavailable".into());
            }
            enabled
        }
        Some(WindowsDisplayChange::VirtualExtension(enable)) => {
            let action = if enable {
                "extend-virtual"
            } else {
                "close-virtual-extension"
            };
            let reply = request(action, None, None, Duration::from_secs(30))?;
            let (confirmed, managed) = read_inventory()?;
            let after = decode_windows_super_screen(&reply, confirmed, managed)?;
            return Ok(after);
        }
        _ => return Ok(before),
    };
    let reply = if enabled {
        request("enter-super-screen", Some(WINDOWS_MANAGED_DISPLAY), None, Duration::from_secs(30))?
    } else {
        request("exit-super-screen", None, None, Duration::from_secs(30))?
    };
    let (confirmed, managed) = read_inventory()?;
    let after = decode_windows_super_screen(&reply, confirmed, managed)?;
    if confirmed != enabled || after.virtual_capture != enabled {
        return Err("Windows Host did not confirm the requested desktop topology".into());
    }
    Ok(after)
}

pub fn query_text_input_focus(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
    session: &str,
) -> Result<bool, String> {
    if companion_port == 0
        || session.len() != 36
        || !Uuid::parse_str(session).is_ok_and(|id| !id.is_nil())
    {
        return Err("invalid session route".into());
    }
    let payload = serde_json::json!({"sessionId": session, "action": "textFocus"});
    let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
    let (status, reply) = pinned_http_call(
        host,
        companion_port,
        pin,
        cert,
        key,
        "/v1/displays/input-status",
        "application/json",
        Some(&body),
        Duration::from_secs(2),
        4096,
    )?;
    if status != 200 {
        return Err(format!("input status rejected ({status})"));
    }
    #[derive(Deserialize)]
    struct InputStatus {
        active: bool,
    }
    let parsed: InputStatus = serde_json::from_slice(&reply).map_err(|e| e.to_string())?;
    Ok(parsed.active)
}

pub fn read_display_inventory(
    host: &str,
    pin: &str,
    cert: &[u8],
    key: &[u8],
) -> Result<DisplayInventory, String> {
    read_display_inventory_at(host, DEFAULT_COMPANION_PORT, pin, cert, key)
}

pub fn read_display_inventory_at(
    host: &str,
    companion_port: u16,
    pin: &str,
    cert: &[u8],
    key: &[u8],
) -> Result<DisplayInventory, String> {
    let (status, body) = pinned_http_call(
        host,
        companion_port,
        pin,
        cert,
        key,
        "/v1/displays",
        "application/json",
        None,
        Duration::from_secs(5),
        128 * 1024,
    )?;
    if status != 200 {
        return Err(format!("Host could not list its displays ({status})"));
    }
    decode_display_inventory(&body)
}
