use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use uuid::Uuid;

use super::{
    cancelled,
    display::{self, Inventory, Lease, Mode},
    pipe::EnginePipe,
};

const FIRST_TOKEN: i32 = 1000;
const LIMIT: usize = 128 * 1024;
const MAX_INITIAL_REFRESH_ATTEMPTS: u8 = 5;

pub(super) struct Coordinator<'a> {
    lease: &'a Lease<'a>,
    profile_id: Option<Uuid>,
    initial_synced: bool,
    initial_refresh_attempts: u8,
    next: i32,
    entries: BTreeMap<i32, Entry>,
}

#[derive(Clone)]
enum Entry {
    Capture { id: String, key: String },
    Desktop { mode: Mode, key: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    outputs: Option<Vec<Output>>,
    encoded_video: Option<Mode>,
    capture_desktop: Option<Desktop>,
    virtual_desktop: Option<Desktop>,
}

#[derive(Deserialize)]
struct Output {
    key: Option<String>,
    capture: bool,
    active: bool,
    name: Option<String>,
    #[serde(rename = "virtual")]
    is_virtual: bool,
}

#[derive(Deserialize)]
struct Desktop {
    key: String,
    current: Mode,
    modes: Vec<Mode>,
}

struct Capture<'a> {
    id: &'a str,
    key: &'a str,
    name: &'a str,
    index: u32,
    current: bool,
}

impl<'a> Coordinator<'a> {
    pub fn new(lease: &'a Lease<'a>, profile_id: Option<Uuid>) -> Self {
        Self {
            lease,
            profile_id,
            initial_synced: false,
            initial_refresh_attempts: 0,
            next: FIRST_TOKEN,
            entries: BTreeMap::new(),
        }
    }

    pub fn handle(
        &mut self,
        pipe: &mut EnginePipe,
        request: i32,
        menu: bool,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let mut ops = LiveOps {
            coordinator: self,
            pipe,
            cancel,
        };
        handle_with(&mut ops, request, menu)
    }

    /// Forwards a debounced viewport / fullscreen adaptive resize request to the
    /// Companion `auto-fit-stream` endpoint without aborting the live session if
    /// the host declines (e.g. `multi_client_locked` or physical EDID limit).
    pub fn handle_auto_fit(
        &mut self,
        pipe: &mut EnginePipe,
        width: u32,
        height: u32,
        client_dpi_percent: u16,
        fullscreen: bool,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        cancelled(cancel)?;
        let deadline = Instant::now() + Duration::from_secs(6);
        let payload = json!({
            "action": "auto-fit-stream",
            "width": width,
            "height": height,
            "clientDpiPercent": client_dpi_percent,
            "fullscreen": fullscreen,
        });
        let outcome = self.request(payload, deadline, cancel).map(|_| ());
        let mut ops = LiveOps {
            coordinator: self,
            pipe,
            cancel,
        };
        handle_auto_fit_with(&mut ops, width, height, client_dpi_percent, fullscreen, outcome);
        Ok(())
    }

    pub fn handle_display_scale(
        &mut self,
        pipe: &mut EnginePipe,
        scale_percent: u16,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        cancelled(cancel)?;
        let deadline = Instant::now() + Duration::from_secs(6);
        let payload = json!({
            "action": "display-scale",
            "scalePercent": scale_percent,
        });
        match self.request(payload, deadline, cancel) {
            Ok(_) => {
                let _ = pipe.send(
                    &json!({
                        "protocolVersion": 1,
                        "command": "toast",
                        "message": format!("Mac 显示缩放已切换为 {scale_percent}%"),
                    }),
                    cancel,
                );
            }
            Err(err) => {
                eprintln!("[piulink-client] WARN: display-scale ({scale_percent}%) declined: {err}");
                let _ = pipe.send(
                    &json!({
                        "protocolVersion": 1,
                        "command": "toast",
                        "message": "当前主机或显示器暂不支持实时调整显示缩放",
                    }),
                    cancel,
                );
            }
        }
        Ok(())
    }

    fn refresh(&mut self, pipe: &mut EnginePipe, cancel: &AtomicBool) -> Result<bool, String> {
        cancelled(cancel)?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let data = self.snapshot(deadline, cancel);
        let loaded = data.is_ok();
        let (state, inventory) = match data {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("[piulink-client] WARN: live display snapshot failed: {err}");
                self.entries.clear();
                pipe.send(
                    &json!({ "protocolVersion": 1, "command": "displayMenuSnapshot", "data": "" }),
                    cancel,
                )?;
                return Ok(false);
            }
        };
        let mut captures = live_captures(&state, &inventory);
        captures.sort_by(|left, right| {
            left.index
                .cmp(&right.index)
                .then_with(|| left.id.cmp(right.id))
        });
        self.entries.clear();
        let mut rows = Vec::new();
        for capture in captures.into_iter().take(32) {
            let title = title(&format!(
                "{}. {}",
                u64::from(capture.index) + 1,
                capture.name
            ));
            self.add(
                &mut rows,
                1,
                title,
                capture.current,
                Entry::Capture {
                    id: capture.id.into(),
                    key: capture.key.into(),
                },
            )?;
        }
        if let Some((desktop, encoded)) = live_desktop(&state) {
            let mut modes = modes(desktop);
            // Put the active mode first, then prioritize common high-res presets
            // (5K/4K/2K/1080p/900p/720p) descending so 4K is always consistently
            // visible on the first page instead of buried behind 800x600 modes.
            let priority = |m: &Mode| -> u8 {
                match (m.width, m.height) {
                    (5120, 2880) => 1,
                    (3840, 2160) => 2,
                    (2560, 1600) | (2560, 1440) => 3,
                    (1920, 1200) | (1920, 1080) => 4,
                    (1600, 900) => 5,
                    (1280, 720) => 6,
                    _ => 7,
                }
            };
            modes.sort_by_key(|mode| {
                (
                    *mode != desktop.current,
                    priority(mode),
                    std::cmp::Reverse(u64::from(mode.width) * u64::from(mode.height)),
                    mode.fps != desktop.current.fps,
                    mode.fps,
                )
            });
            for mode in modes.into_iter().take(96) {
                let active = mode == desktop.current && same_size(mode, encoded);
                let title = if mode.fps == 0 {
                    format!("{} × {}", mode.width, mode.height)
                } else {
                    format!("{} × {} · {} Hz", mode.width, mode.height, mode.fps)
                };
                self.add(
                    &mut rows,
                    2,
                    title,
                    active,
                    Entry::Desktop {
                        mode,
                        key: desktop.key.clone(),
                    },
                )?;
            }
        }
        pipe.send(&json!({ "protocolVersion": 1, "command": "displayMenuSnapshot", "data": rows.join(";") }), cancel)?;
        Ok(loaded)
    }

    fn add(
        &mut self,
        rows: &mut Vec<String>,
        kind: u8,
        title: String,
        current: bool,
        entry: Entry,
    ) -> Result<(), String> {
        let id = self.next;
        self.next = self
            .next
            .checked_add(1)
            .ok_or("串流控制菜单已达到会话限制。")?;
        let hex: String = title.bytes().map(|byte| format!("{byte:02X}")).collect();
        rows.push(format!("{id},{kind},{},{hex}", u8::from(current)));
        self.entries.insert(id, entry);
        Ok(())
    }

    fn snapshot(
        &self,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(State, Inventory), String> {
        let state = self.request(json!({ "action": "list" }), deadline, cancel)?;
        let inventory = Inventory::read(self.lease.host, self.lease.port, deadline, cancel)?;
        Ok((state, inventory))
    }

    fn request(
        &self,
        mut payload: Value,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<State, String> {
        payload["sessionId"] = Value::String(self.lease.id.clone());
        let response = display::post(
            self.lease,
            "/v1/displays/session",
            &payload,
            LIMIT,
            deadline,
            Some(cancel),
        )?;
        display::check_response(&response)?;
        display::parse(&response.body)
    }

    fn apply(&self, request: i32, cancel: &AtomicBool) -> Result<Option<u16>, String> {
        cancelled(cancel)?;
        let deadline = Instant::now() + Duration::from_secs(12);
        let state = self.request(json!({ "action": "list" }), deadline, cancel)?;
        let invalid = || "当前采集屏设置已改变，请刷新后重试。".to_owned();
        if request >= FIRST_TOKEN {
            match self.entries.get(&request).ok_or_else(invalid)? {
                Entry::Capture { id, key } => {
                    let inventory =
                        Inventory::read(self.lease.host, self.lease.port, deadline, cancel)?;
                    let selected = live_captures(&state, &inventory)
                        .into_iter()
                        .find(|capture| same(capture.id, id) && same(capture.key, key))
                        .ok_or_else(invalid)?;
                    if selected.current {
                        return Ok(state
                            .encoded_video
                            .filter(|mode| mode.encoded())
                            .map(|mode| mode.fps));
                    }
                    cancelled(cancel)?;
                    let change =
                        self.request(json!({ "action": "capture", "key": id }), deadline, cancel)?;
                    if !active_capture(&change).is_some_and(|capture| {
                        capture
                            .key
                            .as_deref()
                            .is_some_and(|observed| same(observed, key))
                    }) {
                        return Err("主机没有确认切换到所选显示器。".into());
                    }
                    if let Some(profile_id) = self.profile_id {
                        if let Some(enc) = change.encoded_video.filter(|m| m.encoded()) {
                            crate::devices::persist_live_stream_mode(
                                profile_id,
                                enc.width,
                                enc.height,
                                Some(enc.fps),
                                Some(id),
                            );
                        }
                    }
                    return Ok(change
                        .encoded_video
                        .filter(|mode| mode.encoded())
                        .map(|mode| mode.fps));
                }
                Entry::Desktop { mode, key } => {
                    let (desktop, encoded) = live_desktop(&state).ok_or_else(invalid)?;
                    if !same(&desktop.key, key) || !modes(desktop).contains(mode) {
                        return Err(invalid());
                    }
                    if desktop.current == *mode && same_size(encoded, *mode) {
                        if let Some(profile_id) = self.profile_id {
                        crate::devices::persist_live_stream_mode(
                            profile_id,
                            mode.width,
                            mode.height,
                            encoded.encoded().then_some(encoded.fps),
                            None,
                        );
                    }
                    return Ok(Some(encoded.fps));
                    }
                    let action = if state.capture_desktop.is_some() {
                        "resize-display-stream"
                    } else {
                        "resize-stream"
                    };
                    cancelled(cancel)?;
                    let change = self.request(json!({ "action": action, "key": key, "width": mode.width, "height": mode.height }), deadline, cancel)?;
                    let (after, encoded) = live_desktop(&change).ok_or_else(invalid)?;
                    if !same(&after.key, key)
                        || after.current != *mode
                        || !same_size(encoded, *mode)
                    {
                        return Err("主机没有确认桌面与串流均已应用所选分辨率。".into());
                    }
                    if let Some(profile_id) = self.profile_id {
                        crate::devices::persist_live_stream_mode(
                            profile_id,
                            mode.width,
                            mode.height,
                            encoded.encoded().then_some(encoded.fps),
                            None,
                        );
                    }
                    return Ok(Some(encoded.fps));
                }
            }
        }
        let current = state
            .encoded_video
            .filter(|mode| mode.encoded())
            .ok_or_else(invalid)?;
        let key = active_capture(&state)
            .and_then(|capture| capture.key.as_deref())
            .ok_or_else(invalid)?;
        let target = stream_mode(current, request)?;
        if current == target {
            return Ok(Some(current.fps));
        }
        cancelled(cancel)?;
        let after = self.request(
            json!({ "action": "stream-mode", "key": key,
            "width": target.width, "height": target.height, "fps": target.fps }),
            deadline,
            cancel,
        )?;
        if after.encoded_video != Some(target) {
            return Err("主机未确认串流分辨率与帧率。".into());
        }
        if let Some(profile_id) = self.profile_id {
            crate::devices::persist_live_stream_mode(
                profile_id,
                target.width,
                target.height,
                Some(target.fps),
                None,
            );
        }
        Ok(Some(target.fps))
    }
}

trait LiveControlOps {
    fn needs_initial_refresh(&self) -> bool;
    fn record_initial_refresh(&mut self, loaded: bool);
    fn refresh(&mut self) -> Result<bool, String>;
    fn apply(&self, request: i32) -> Result<Option<u16>, String>;
    fn ack(&mut self, code: i32) -> Result<(), String>;
    fn log_warn(&mut self, msg: &str);
}

struct LiveOps<'a, 'b> {
    coordinator: &'b mut Coordinator<'a>,
    pipe: &'b mut EnginePipe,
    cancel: &'b AtomicBool,
}

impl LiveControlOps for LiveOps<'_, '_> {
    fn needs_initial_refresh(&self) -> bool {
        !self.coordinator.initial_synced
            && self.coordinator.initial_refresh_attempts < MAX_INITIAL_REFRESH_ATTEMPTS
    }
    fn record_initial_refresh(&mut self, loaded: bool) {
        if loaded {
            self.coordinator.initial_synced = true;
        } else {
            self.coordinator.initial_refresh_attempts = self
                .coordinator
                .initial_refresh_attempts
                .saturating_add(1);
        }
    }
    fn refresh(&mut self) -> Result<bool, String> {
        self.coordinator.refresh(self.pipe, self.cancel)
    }
    fn apply(&self, request: i32) -> Result<Option<u16>, String> {
        self.coordinator.apply(request, self.cancel)
    }
    fn ack(&mut self, code: i32) -> Result<(), String> {
        acknowledge(self.pipe, code, self.cancel)
    }
    fn log_warn(&mut self, msg: &str) {
        eprintln!("[piulink-client] WARN: {msg}");
    }
}

fn handle_auto_fit_with<O: LiveControlOps>(
    ops: &mut O,
    width: u32,
    height: u32,
    client_dpi_percent: u16,
    fullscreen: bool,
    outcome: Result<(), String>,
) {
    // Background adaptive viewport fit (e.g. entering/exiting fullscreen or resizing)
    // is NOT a user-queued displayModeRequest and must NEVER emit `displayModeResult`
    // acks (which would spuriously finish pending menu requests or flash a failure toast).
    match outcome {
        Ok(()) => {
            if ops.needs_initial_refresh() {
                match ops.refresh() {
                    Ok(loaded) => ops.record_initial_refresh(loaded),
                    Err(err) => {
                        ops.record_initial_refresh(false);
                        ops.log_warn(&format!(
                            "live display menu refresh after auto-fit failed: {err}"
                        ));
                    }
                }
            }
        }
        Err(err) => {
            ops.log_warn(&format!(
                "auto-fit-stream ({width}x{height} @{client_dpi_percent}% fullscreen={fullscreen}) declined: {err}"
            ));
        }
    }
}

fn handle_with<O: LiveControlOps>(ops: &mut O, request: i32, menu: bool) -> Result<(), String> {
    let mut deferred_refresh_err: Option<String> = None;
    if request == -1 || (menu && ops.needs_initial_refresh()) {
        let loaded = match ops.refresh() {
            Ok(loaded) => loaded,
            Err(err) => {
                ops.log_warn(&format!(
                    "live display menu refresh failed (request={request}): {err}"
                ));
                deferred_refresh_err = Some(err);
                false
            }
        };
        ops.record_initial_refresh(loaded);
        if request == -1 {
            ops.ack(if loaded { -1 } else { 0 })?;
            return match deferred_refresh_err {
                Some(err) => Err(err),
                None => Ok(()),
            };
        }
    }
    if request == 0 {
        return match deferred_refresh_err {
            Some(err) => Err(err),
            None => Ok(()),
        };
    }
    let result = ops.apply(request);
    if (menu || request >= FIRST_TOKEN) && (result.is_ok() || request >= FIRST_TOKEN) {
        if let Err(err) = ops.refresh() {
            ops.log_warn(&format!(
                "live display menu post-apply refresh failed (request={request}): {err}"
            ));
            if deferred_refresh_err.is_none() {
                deferred_refresh_err = Some(err);
            }
        }
    }
    let code = match &result {
        Ok(fps) => fps
            .filter(|fps| (15..=480).contains(fps))
            .map_or(-1, i32::from),
        Err(err) => {
            ops.log_warn(&format!(
                "live display mode apply failed (request={request}): {err}"
            ));
            0
        }
    };
    ops.ack(code)?;
    match deferred_refresh_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn acknowledge(pipe: &mut EnginePipe, value: i32, cancel: &AtomicBool) -> Result<(), String> {
    pipe.send(
        &json!({ "protocolVersion": 1, "command": "displayModeResult", "value": value }),
        cancel,
    )
}

fn stream_mode(current: Mode, value: i32) -> Result<Mode, String> {
    let target = match value {
        24 | 30 | 45 | 60 | 90 | 120 | 144 | 165 => Mode {
            fps: value as u16,
            ..current
        },
        -1280 | -1920 | -2560 | -3840 | -5120 | -7680 => {
            let scale = f64::from(-value) / f64::from(current.width.max(current.height));
            Mode {
                width: 2 * (f64::from(current.width) * scale / 2.0).round() as u32,
                height: 2 * (f64::from(current.height) * scale / 2.0).round() as u32,
                ..current
            }
        }
        _ => return Err("播放器请求了不受支持的串流模式。".into()),
    };
    if target.encoded() {
        Ok(target)
    } else {
        Err("此分辨率超出当前串流画面的可用范围。".into())
    }
}

fn active_capture(state: &State) -> Option<&Output> {
    let outputs = state.outputs.as_ref()?;
    let mut active = outputs.iter().filter(|item| item.active && item.capture);
    let output = active.next()?;
    let key = output.key.as_deref().filter(|value| capture_key(value))?;
    (active.next().is_none()
        && outputs
            .iter()
            .filter(|item| item.key.as_deref().is_some_and(|value| same(value, key)))
            .count()
            == 1)
        .then_some(output)
}

fn live_captures<'a>(state: &'a State, inventory: &'a Inventory) -> Vec<Capture<'a>> {
    if !inventory.live() || active_capture(state).is_none() {
        return Vec::new();
    }
    let Some(outputs) = &state.outputs else {
        return Vec::new();
    };
    let active: Vec<_> = outputs
        .iter()
        .filter(|item| item.active && item.key.as_deref().is_some_and(capture_key))
        .collect();
    let mut candidates = Vec::new();
    for output in &active {
        let Some(key) = &output.key else {
            continue;
        };
        if active
            .iter()
            .filter(|item| item.key.as_deref().is_some_and(|value| same(value, key)))
            .count()
            != 1
        {
            continue;
        }
        let unique_label = output
            .name
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .is_some_and(|name| {
                active
                    .iter()
                    .filter(|item| {
                        item.is_virtual == output.is_virtual
                            && item.name.as_deref().is_some_and(|label| same(label, name))
                    })
                    .count()
                    == 1
            });
        let mut matching = inventory.displays.iter().filter(|display| {
            display.is_virtual == output.is_virtual
                && if inventory.supports_session_output_keys {
                    display
                        .session_output_key
                        .as_deref()
                        .is_some_and(|candidate| same(candidate, key))
                } else {
                    unique_label
                        && output
                            .name
                            .as_deref()
                            .is_some_and(|label| same(label, &display.name))
                }
        });
        if let (Some(display), None) = (matching.next(), matching.next()) {
            if display.width.is_some_and(|width| width > 0)
                && display.height.is_some_and(|height| height > 0)
                && selectable_device_id(&display.device_id)
            {
                candidates.push(Capture {
                    id: &display.device_id,
                    key,
                    name: &display.name,
                    index: display.capture_index,
                    current: output.capture,
                });
            }
        }
    }
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for candidate in &candidates {
        *counts.entry(candidate.id.to_ascii_lowercase()).or_default() += 1;
    }
    candidates.retain(|capture| counts.get(&capture.id.to_ascii_lowercase()) == Some(&1));
    candidates
}

fn live_desktop(state: &State) -> Option<(&Desktop, Mode)> {
    let capture = active_capture(state)?;
    let key = capture.key.as_deref()?;
    let encoded = state.encoded_video.filter(|mode| mode.encoded())?;
    let desktop = state.capture_desktop.as_ref().or_else(|| {
        capture
            .is_virtual
            .then_some(state.virtual_desktop.as_ref())
            .flatten()
    })?;
    if desktop.current.width == 0
        || desktop.current.height == 0
        || desktop.modes.is_empty()
        || !same(&desktop.key, key)
    {
        return None;
    }
    Some((desktop, encoded))
}

fn modes(desktop: &Desktop) -> Vec<Mode> {
    // Keep one representative mode per (width, height) preferring the current
    // refresh rate, falling back to 60 Hz or the highest available rate.
    // Do NOT hard-filter all other refresh rates away so switching frame rate
    // (e.g. 60 Hz vs 120 Hz) works consistently across macOS & Windows hosts.
    let mut best: std::collections::BTreeMap<(u32, u32), Mode> = std::collections::BTreeMap::new();
    for mode in desktop.modes.iter().copied() {
        if !(320..=8192).contains(&mode.width)
            || !(240..=8192).contains(&mode.height)
            || mode.width % 2 != 0
            || mode.height % 2 != 0
        {
            continue;
        }
        let key = (mode.width, mode.height);
        let replace = match best.get(&key) {
            None => true,
            Some(existing) => {
                let score = |m: Mode| {
                    (
                        m == desktop.current,
                        m.fps == desktop.current.fps,
                        m.fps == 60,
                        m.fps,
                    )
                };
                score(mode) > score(*existing)
            }
        };
        if replace {
            best.insert(key, mode);
        }
    }
    best.into_values().collect()
}

fn selectable_device_id(value: &str) -> bool {
    Uuid::parse_str(value).is_ok() || value.strip_prefix("macos:").is_some_and(|id| {
        id.parse::<u32>().is_ok_and(|number| number != 0 && number.to_string() == id)
    })
}

fn capture_key(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn same(left: &str, right: &str) -> bool {
    left.eq_ignore_ascii_case(right)
}

fn same_size(left: Mode, right: Mode) -> bool {
    (left.width, left.height) == (right.width, right.height)
}

fn title(value: &str) -> String {
    let mut result = String::new();
    for ch in value.chars().filter(|ch| {
        !ch.is_control()
            && !matches!(*ch,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
    }) {
        if result.len() + ch.len_utf8() > 160 {
            break;
        }
        result.push(ch);
    }
    let result = result.trim().to_owned();
    if result.is_empty() {
        "Display".into()
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_mode_resize_preserves_portrait_aspect_and_supports_confirmed_rates() {
        let current = Mode {
            width: 1080,
            height: 1920,
            fps: 60,
        };
        let changed = stream_mode(current, -2560).unwrap();
        assert_eq!(
            (changed.width, changed.height, changed.fps),
            (1440, 2560, 60)
        );
        assert_eq!(stream_mode(current, 90).unwrap().fps, 90);
        assert!(stream_mode(current, 91).is_err());
    }

    struct MockOps {
        initial_synced: bool,
        initial_attempts: u8,
        refresh_result: Result<bool, String>,
        apply_result: Result<Option<u16>, String>,
        refresh_calls: usize,
        apply_calls: Vec<i32>,
        acks: Vec<i32>,
        warnings: Vec<String>,
    }

    impl LiveControlOps for MockOps {
        fn needs_initial_refresh(&self) -> bool {
            !self.initial_synced && self.initial_attempts < MAX_INITIAL_REFRESH_ATTEMPTS
        }
        fn record_initial_refresh(&mut self, loaded: bool) {
            if loaded {
                self.initial_synced = true;
            } else {
                self.initial_attempts = self.initial_attempts.saturating_add(1);
            }
        }
        fn refresh(&mut self) -> Result<bool, String> {
            self.refresh_calls += 1;
            self.refresh_result.clone()
        }
        fn apply(&self, _request: i32) -> Result<Option<u16>, String> {
            self.refresh_result.as_ref().ok();
            self.apply_result.clone()
        }
        fn ack(&mut self, code: i32) -> Result<(), String> {
            self.acks.push(code);
            Ok(())
        }
        fn log_warn(&mut self, msg: &str) {
            self.warnings.push(msg.to_string());
        }
    }

    #[test]
    fn handle_sends_ack_even_when_initial_refresh_fails() {
        let mut ops = MockOps {
            initial_synced: false,
            initial_attempts: 0,
            refresh_result: Err("refresh exploded".to_string()),
            apply_result: Ok(None),
            refresh_calls: 0,
            apply_calls: Vec::new(),
            acks: Vec::new(),
            warnings: Vec::new(),
        };
        let err = handle_with(&mut ops, -1, true).unwrap_err();
        assert!(!ops.initial_synced);
        assert_eq!(ops.initial_attempts, 1);
        assert_eq!(ops.refresh_calls, 1);
        assert_eq!(ops.acks, vec![0]);
        assert_eq!(err, "refresh exploded");
        assert!(ops.warnings.iter().any(|w| w.contains("refresh exploded")));
    }

    #[test]
    fn handle_sends_ack_even_when_post_apply_refresh_fails() {
        let mut ops = MockOps {
            initial_synced: true,
            initial_attempts: 0,
            refresh_result: Err("post-refresh failed".to_string()),
            apply_result: Ok(Some(120)),
            refresh_calls: 0,
            apply_calls: Vec::new(),
            acks: Vec::new(),
            warnings: Vec::new(),
        };
        let err = handle_with(&mut ops, 120, true).unwrap_err();
        assert_eq!(ops.refresh_calls, 1);
        assert_eq!(ops.acks, vec![120]);
        assert_eq!(err, "post-refresh failed");
        assert!(ops.warnings.iter().any(|w| w.contains("post-refresh failed")));
    }

    #[test]
    fn handle_logs_apply_error_and_acknowledges_zero() {
        let mut ops = MockOps {
            initial_synced: true,
            initial_attempts: 0,
            refresh_result: Ok(true),
            apply_result: Err("host rejected mode".to_string()),
            refresh_calls: 0,
            apply_calls: Vec::new(),
            acks: Vec::new(),
            warnings: Vec::new(),
        };
        handle_with(&mut ops, FIRST_TOKEN, true)
            .expect("transient apply failure should ack and keep control loop alive");
        assert_eq!(ops.refresh_calls, 1);
        assert_eq!(ops.acks, vec![0]);
        assert!(ops.warnings.iter().any(|w| w.contains("host rejected mode")));
    }

    #[test]
    fn startup_telemetry_pushes_initial_snapshot_and_capture_switch_refreshes_snapshot() {
        let mut ops = MockOps {
            initial_synced: false,
            initial_attempts: 0,
            refresh_result: Ok(true),
            apply_result: Ok(Some(60)),
            refresh_calls: 0,
            apply_calls: Vec::new(),
            acks: Vec::new(),
            warnings: Vec::new(),
        };
        // 1. Initial playing telemetry (request == 0, menu == true) eagerly pushes displayMenuSnapshot
        //    without waiting for the user to open the stream control menu.
        handle_with(&mut ops, 0, true).unwrap();
        assert!(ops.initial_synced);
        assert_eq!(ops.refresh_calls, 1);
        assert!(ops.acks.is_empty());

        // Subsequent idle heartbeats do not redundantly re-query the host.
        handle_with(&mut ops, 0, true).unwrap();
        assert_eq!(ops.refresh_calls, 1);

        // 2. Switching capture display (request >= FIRST_TOKEN) applies and immediately refreshes
        //    displayMenuSnapshot so the player's active tab updates in sync.
        handle_with(&mut ops, FIRST_TOKEN + 1, true).unwrap();
        assert_eq!(ops.refresh_calls, 2);
        assert_eq!(ops.acks, vec![60]);
        let _ = &ops.apply_calls;
    }

    #[test]
    fn initial_refresh_retries_with_bound_after_transient_failure() {
        let mut ops = MockOps {
            initial_synced: false,
            initial_attempts: 0,
            refresh_result: Ok(false),
            apply_result: Ok(None),
            refresh_calls: 0,
            apply_calls: Vec::new(),
            acks: Vec::new(),
            warnings: Vec::new(),
        };
        // Transient Ok(false) on startup does not permanently lock out retry.
        handle_with(&mut ops, 0, true).unwrap();
        assert!(!ops.initial_synced);
        assert_eq!(ops.initial_attempts, 1);

        // Next heartbeat recovers once inventory succeeds.
        ops.refresh_result = Ok(true);
        handle_with(&mut ops, 0, true).unwrap();
        assert!(ops.initial_synced);
        assert_eq!(ops.refresh_calls, 2);

        // Persistent failures stop retrying after MAX_INITIAL_REFRESH_ATTEMPTS.
        let mut failing = MockOps {
            initial_synced: false,
            initial_attempts: 0,
            refresh_result: Ok(false),
            apply_result: Ok(None),
            refresh_calls: 0,
            apply_calls: Vec::new(),
            acks: Vec::new(),
            warnings: Vec::new(),
        };
        for _ in 0..(MAX_INITIAL_REFRESH_ATTEMPTS as usize + 3) {
            handle_with(&mut failing, 0, true).unwrap();
        }
        assert_eq!(failing.refresh_calls, MAX_INITIAL_REFRESH_ATTEMPTS as usize);
        assert!(!failing.initial_synced);
    }

    #[test]
    fn live_captures_preserve_stable_capture_index_order_across_active_screen_switches() {
        let key1 = "1111111111111111111111111111111111111111111111111111111111111111";
        let key2 = "2222222222222222222222222222222222222222222222222222222222222222";
        let id1 = "11111111-1111-4111-8111-111111111111";
        let id2 = "22222222-2222-4222-8222-222222222222";
        let inventory: Inventory = display::parse(
            serde_json::to_vec(&json!({
                "supportsSessionDisplays": true,
                "supportsSessionOutputKeys": true,
                "virtualResolutions": [],
                "virtualRefreshRates": [],
                "displays": [
                    {
                        "deviceId": id2,
                        "name": "LG 27GP950",
                        "captureIndex": 1,
                        "isPrimary": false,
                        "isVirtual": false,
                        "width": 3840,
                        "height": 2160,
                        "sessionOutputKey": key2
                    },
                    {
                        "deviceId": id1,
                        "name": "DELL U2723QE",
                        "captureIndex": 0,
                        "isPrimary": true,
                        "isVirtual": false,
                        "width": 3840,
                        "height": 2160,
                        "sessionOutputKey": key1
                    }
                ]
            }))
            .unwrap()
            .as_slice(),
        )
        .unwrap();

        // Screen 2 is active (capture=true), Screen 1 is inactive (capture=false).
        let state: State = display::parse(
            serde_json::to_vec(&json!({
                "outputs": [
                    { "key": key1, "capture": false, "active": true, "name": "DELL U2723QE", "virtual": false },
                    { "key": key2, "capture": true, "active": true, "name": "LG 27GP950", "virtual": false }
                ]
            }))
            .unwrap()
            .as_slice(),
        )
        .unwrap();

        let mut captures = live_captures(&state, &inventory);
        captures.sort_by(|left, right| {
            left.index
                .cmp(&right.index)
                .then_with(|| left.id.cmp(right.id))
        });
        assert_eq!(captures.len(), 2);
        assert_eq!((captures[0].index, captures[0].name, captures[0].current), (0, "DELL U2723QE", false));
        assert_eq!((captures[1].index, captures[1].name, captures[1].current), (1, "LG 27GP950", true));
    }

    #[test]
    fn auto_fit_never_sends_display_mode_ack_on_fullscreen_success_or_decline() {
        let mut ops = MockOps {
            initial_synced: false,
            initial_attempts: 0,
            refresh_result: Ok(true),
            apply_result: Ok(Some(60)),
            refresh_calls: 0,
            apply_calls: Vec::new(),
            acks: Vec::new(),
            warnings: Vec::new(),
        };
        // Fullscreen auto-fit accepted: refreshes display menu once if uninitialized, never acks displayModeResult.
        handle_auto_fit_with(&mut ops, 3840, 2160, 150, true, Ok(()));
        assert!(ops.initial_synced);
        assert_eq!(ops.refresh_calls, 1);
        assert!(ops.acks.is_empty());

        // Subsequent fullscreen auto-fit declined by macOS host: logs warning, never sends ack(0).
        handle_auto_fit_with(
            &mut ops,
            3840,
            2160,
            150,
            true,
            Err("host declined auto-fit-stream".to_string()),
        );
        assert_eq!(ops.refresh_calls, 1);
        assert!(ops.acks.is_empty());
        assert!(ops
            .warnings
            .iter()
            .any(|w| w.contains("host declined auto-fit-stream")));
    }
}
