use crate::{commands::StreamSettings, native_session::PairedHost};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashSet,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{cancelled, wait};

const STATE_LIMIT: usize = 128 * 1024;
const ERROR_LIMIT: usize = 4096;
const CONTENT: &[(&str, &str)] = &[("Content-Type", "application/json; charset=utf-8")];

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Mode {
    pub width: u32,
    pub height: u32,
    pub fps: u16,
}

impl Mode {
    pub fn parse(settings: &StreamSettings) -> Result<Self, String> {
        let invalid = || "分辨率请使用偶数 WIDTHxHEIGHT 格式（宽 320–8192，高 240–8192），例如 1920x1080。".to_owned();
        let (width, height) = settings.resolution.split_once('x').ok_or_else(invalid)?;
        let dimension = |value: &str, min: u32, max: u32| {
            if value.starts_with('0') || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(invalid());
            }
            value
                .parse::<u32>()
                .ok()
                .filter(|value| (min..=max).contains(value) && value % 2 == 0)
                .ok_or_else(invalid)
        };
        if !(15..=480).contains(&settings.frames_per_second)
            || !(500..=500_000).contains(&settings.bitrate_kbps)
        {
            return Err("帧率须为 15–480，码率须为 500–500000 Kbps。".into());
        }
        Ok(Self {
            width: dimension(width, 320, 8192)?,
            height: dimension(height, 240, 8192)?,
            fps: settings.frames_per_second,
        })
    }

    pub fn encoded(self) -> bool {
        (320..=8192).contains(&self.width)
            && (240..=8192).contains(&self.height)
            && (15..=480).contains(&self.fps)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Inventory {
    pub displays: Vec<Display>,
    virtual_resolutions: Vec<Size>,
    virtual_refresh_rates: Vec<u16>,
    #[serde(default)]
    exclusive_display: bool,
    #[serde(default)]
    supports_display_scaling: bool,
    #[serde(default)]
    pub supports_session_displays: bool,
    #[serde(default)]
    pub supports_session_output_keys: bool,
    #[serde(default)]
    pub supports_virtual_desktop_resize: bool,
    #[serde(default)]
    pub supports_window_gathering: bool,
}

#[derive(Deserialize, PartialEq, Eq, Hash)]
struct Size {
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Display {
    pub device_id: String,
    #[serde(default, deserialize_with = "display_name")]
    pub name: String,
    pub capture_index: u32,
    pub is_primary: bool,
    pub is_virtual: bool,
    supports_exclusive_capture: Option<bool>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    #[serde(default)]
    pub refresh_rate: Option<f64>,
    pub session_output_key: Option<String>,
    #[serde(default)]
    is_selected: bool,
    modes: Option<Vec<Mode>>,
    scale_percent: Option<u16>,
    scale_options: Option<Vec<u16>>,
}

fn display_name<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    Option::<String>::deserialize(input).map(Option::unwrap_or_default)
}

impl Inventory {
    pub fn read(
        host: &PairedHost,
        port: u16,
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<Self, String> {
        let response = host.request_cancellable(
            port,
            "GET",
            "/v1/displays",
            &[],
            &[],
            STATE_LIMIT,
            deadline,
            Some(cancel),
        )?;
        check_response(&response)?;
        Self::parse(&response.body)
    }

    fn parse(input: &[u8]) -> Result<Self, String> {
        let mut result: Self = parse(input)?;
        // Deduplicate & sanitize display inventory gracefully so unusual monitor modes
        // (e.g. 24Hz cinema modes, 540Hz esports panels, custom DPI, or sleeping 0x0 outputs)
        // never block connection with "Host 屏幕数据格式不受支持".
        let mut seen_displays = HashSet::new();
        result.displays.retain(|d| {
            !d.device_id.trim().is_empty()
                && seen_displays.insert(d.device_id.to_ascii_lowercase())
        });
        if result.displays.is_empty() {
            return Err("Host 屏幕数据格式不受支持，请更新 Host。".into());
        }
        let mut seen_res = HashSet::new();
        result.virtual_resolutions.retain(|size| {
            (100..=99999).contains(&size.width)
                && (100..=99999).contains(&size.height)
                && seen_res.insert((size.width, size.height))
        });
        let mut seen_rates = HashSet::new();
        result
            .virtual_refresh_rates
            .retain(|rate| (10..=1000).contains(rate) && seen_rates.insert(*rate));
        for display in &mut result.displays {
            if !matches!(
                (display.width, display.height),
                (Some(100..=99999), Some(100..=99999))
            ) {
                display.width = None;
                display.height = None;
            }
            if display.scale_percent.is_some_and(|value| !scale(value)) {
                display.scale_percent = None;
            }
            if let Some(values) = display.scale_options.as_mut() {
                let mut seen_scales = HashSet::new();
                values.retain(|value| scale(*value) && seen_scales.insert(*value));
            }
            if let Some(modes) = display.modes.as_mut() {
                let mut seen_modes = HashSet::new();
                modes.retain(|mode| {
                    mode.width >= 100
                        && mode.height >= 100
                        && (10..=1000).contains(&mode.fps)
                        && seen_modes.insert(*mode)
                });
            }
            if display.name.trim().is_empty() {
                display.name = format!("Display {}", u64::from(display.capture_index) + 1);
            }
        }
        Ok(result)
    }

    pub fn live(&self) -> bool {
        self.supports_session_displays || self.supports_virtual_desktop_resize
    }

    pub(crate) fn to_command_displays(&self) -> Vec<crate::commands::Display> {
        let mut fallback_virtual_modes: Vec<crate::commands::DisplayMode> = Vec::new();
        for size in &self.virtual_resolutions {
            for &fps in &self.virtual_refresh_rates {
                fallback_virtual_modes.push(crate::commands::DisplayMode {
                    width: size.width,
                    height: size.height,
                    fps,
                });
            }
        }
        fallback_virtual_modes.sort();
        fallback_virtual_modes.dedup();
        self.displays
            .iter()
            .map(|display| {
                let mut modes: Vec<crate::commands::DisplayMode> = display
                    .modes
                    .iter()
                    .flatten()
                    .map(|mode| crate::commands::DisplayMode {
                        width: mode.width,
                        height: mode.height,
                        fps: mode.fps,
                    })
                    .collect();
                modes.sort();
                modes.dedup();
                if modes.is_empty() && display.is_virtual {
                    modes = fallback_virtual_modes.clone();
                }
                let mut scale_options = display.scale_options.clone().unwrap_or_default();
                scale_options.sort();
                scale_options.dedup();
                crate::commands::Display {
                    device_id: display.device_id.clone(),
                    name: display.name.clone(),
                    is_primary: display.is_primary,
                    is_virtual: display.is_virtual,
                    supports_exclusive_capture: display.supports_exclusive_capture,
                    width: display.width,
                    height: display.height,
                    modes,
                    scale_percent: display.scale_percent,
                    scale_options,
                    supports_window_gathering: Some(self.supports_window_gathering),
                    supports_display_scaling: Some(self.supports_display_scaling),
                }
            })
            .collect()
    }

    pub fn cli_json(&self) -> Value {
        let displays: Vec<_> = self.displays.iter().map(Display::cli_json).collect();
        let resolutions: Vec<_> = self
            .virtual_resolutions
            .iter()
            .map(|size| {
                json!({
                    "width": size.width,
                    "height": size.height,
                    "id": format!("{}x{}", size.width, size.height),
                })
            })
            .collect();
        json!({
            "exclusiveDisplay": self.exclusive_display,
            "displays": displays,
            "virtualResolutions": resolutions,
            "virtualRefreshRates": self.virtual_refresh_rates,
            "supportsWindowGathering": self.supports_window_gathering,
            "supportsDisplayScaling": self.supports_display_scaling,
            "supportsVirtualDesktopResize": self.supports_virtual_desktop_resize,
            "supportsSessionDisplays": self.supports_session_displays,
            "supportsSessionOutputKeys": self.supports_session_output_keys,
            "supportsLiveSessionDisplays": self.live(),
        })
    }

    fn select(&self, id: Option<&str>, mode: Mode, privacy: bool) -> Result<&Display, String> {
        let supports = |display: &Display| {
            display
                .modes
                .as_ref()
                .is_some_and(|modes| modes.contains(&mode))
        };
        if privacy {
            let displays: Vec<&Display> = self
                .displays
                .iter()
                .filter(|display| display.exclusive_virtual())
                .collect();
            if displays.is_empty() {
                return Err("无法启用隐私屏。请先在对方电脑的屏幕设置中启用虚拟显示器。".into());
            }
            return Ok(displays
                .iter()
                .copied()
                .find(|display| supports(display))
                .unwrap_or(displays[0]));
        }
        let default_display = || {
            self.displays
                .iter()
                .find(|display| display.is_primary && !display.is_virtual)
                .or_else(|| self.displays.iter().find(|display| !display.is_virtual))
                .unwrap_or(&self.displays[0])
        };
        let display = match id.filter(|value| !value.is_empty()) {
            Some(id) => self
                .displays
                .iter()
                .find(|display| display.device_id.eq_ignore_ascii_case(id))
                .unwrap_or_else(default_display),
            None => default_display(),
        };
        Ok(display)
    }
}

impl Display {
    fn exclusive_virtual(&self) -> bool {
        self.is_virtual && self.supports_exclusive_capture.unwrap_or(true)
    }

    fn resolve_virtual_mode(&self, requested: Mode) -> Option<Mode> {
        let Some(modes) = self.modes.as_ref().filter(|m| !m.is_empty()) else {
            return Some(requested);
        };
        if modes.contains(&requested) {
            return Some(requested);
        }
        let target_area = (requested.width as i128) * (requested.height as i128);
        let target_aspect = (requested.width as f64) / (requested.height.max(1) as f64);
        modes.iter().copied().min_by_key(|m| {
            let exact_res = if m.width == requested.width && m.height == requested.height {
                0u8
            } else {
                1u8
            };
            let aspect = (m.width as f64) / (m.height.max(1) as f64);
            let aspect_diff_milli = ((aspect - target_aspect).abs() * 1000.0).round() as i64;
            let area = (m.width as i128) * (m.height as i128);
            let undersized = if area < target_area { 1u8 } else { 0u8 };
            let area_diff = (area - target_area).unsigned_abs();
            let fps_diff = (m.fps as i64 - requested.fps as i64).unsigned_abs();
            (
                exact_res,
                aspect_diff_milli / 50,
                undersized,
                area_diff,
                fps_diff,
                std::cmp::Reverse(m.fps),
            )
        })
    }

    fn cli_json(&self) -> Value {
        let kind = if self.is_virtual {
            "虚拟屏幕"
        } else {
            "物理屏幕"
        };
        let modes: Vec<_> = self
            .modes
            .iter()
            .flatten()
            .map(|mode| {
                json!({
                    "width": mode.width,
                    "height": mode.height,
                    "fps": mode.fps,
                    "resolution": format!("{}x{}", mode.width, mode.height),
                })
            })
            .collect();
        json!({
            "captureIndex": self.capture_index,
            "deviceId": self.device_id,
            "name": self.name,
            "isPrimary": self.is_primary,
            "isVirtual": self.is_virtual,
            "supportsExclusiveCapture": self.supports_exclusive_capture.unwrap_or(true),
            "width": self.width,
            "height": self.height,
            "isSelected": self.is_selected,
            "scalePercent": self.scale_percent,
            "scaleOptions": self.scale_options.as_deref().unwrap_or_default(),
            "modes": modes,
            "sessionOutputKey": self.session_output_key,
            "label": format!("{} · {kind} · {}", self.name, u64::from(self.capture_index) + 1),
        })
    }
}

pub(super) struct Lease<'a> {
    pub host: &'a PairedHost,
    pub port: u16,
    pub id: String,
    pub display_id: String,
    pub remote_os: Option<String>,
    pub exclusive: bool,
    virtual_mode: Option<Mode>,
    gather_windows: Option<bool>,
    scale_percent: Option<u16>,
    armed: bool,
}

#[derive(Debug)]
pub(super) enum PrepareError {
    RetainedApplication,
    Other(String),
}

impl PrepareError {
    pub fn message(self) -> String {
        match self {
            Self::RetainedApplication => {
                "电脑仍保留原应用。可用原屏幕恢复，或先结束应用再更换屏幕。".into()
            }
            Self::Other(message) => message,
        }
    }
}

impl From<String> for PrepareError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

impl From<&str> for PrepareError {
    fn from(message: &str) -> Self {
        Self::Other(message.into())
    }
}

impl<'a> Lease<'a> {
    pub(super) fn foundation(host: &'a PairedHost, port: u16, privacy: bool) -> Self {
        Self {
            host,
            port,
            id: String::new(),
            display_id: String::new(),
            remote_os: None,
            exclusive: privacy,
            virtual_mode: None,
            gather_windows: None,
            scale_percent: None,
            armed: false,
        }
    }

    pub fn prepare(
        host: &'a PairedHost,
        port: u16,
        inventory: &Inventory,
        selected: Option<&str>,
        mode: Mode,
        settings: &StreamSettings,
        privacy: bool,
        permit: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<Self, PrepareError> {
        let display = inventory.select(selected, mode, privacy)?;
        let gather = !display.is_virtual && settings.extras.gather_windows;
        if gather && !inventory.supports_window_gathering {
            return Err("请更新 Host，以使用集中窗口功能。".into());
        }
        let remote_os = inventory
            .displays
            .iter()
            .any(|d| d.device_id.starts_with("macos:"))
            .then(|| "macos".to_owned());
        let exclusive = display.exclusive_virtual();
        let lease = Self {
            host,
            port,
            id: Uuid::new_v4().to_string(),
            display_id: display.device_id.clone(),
            remote_os,
            exclusive,
            virtual_mode: if exclusive {
                display.resolve_virtual_mode(mode)
            } else {
                None
            },
            gather_windows: gather.then_some(true),
            scale_percent: (settings.extras.display_scale_percent != 0)
                .then_some(settings.extras.display_scale_percent),
            armed: true,
        };
        lease.claim_selection(permit, cancel)?;
        Ok(lease)
    }

    pub(super) fn rearm(
        &self,
        permit: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        if !self.armed || self.id.is_empty() || self.port == 0 {
            return Ok(());
        }
        self.claim_selection(permit, cancel)
            .map_err(PrepareError::message)
    }

    fn claim_selection(
        &self,
        permit: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<(), PrepareError> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Selection<'a> {
            device_id: &'a str,
            exclusive: bool,
            request_id: &'a str,
            #[serde(flatten, skip_serializing_if = "Option::is_none")]
            virtual_mode: Option<Mode>,
            #[serde(skip_serializing_if = "Option::is_none")]
            access_permit: Option<&'a str>,
            #[serde(skip_serializing_if = "Option::is_none")]
            gather_windows: Option<bool>,
            #[serde(skip_serializing_if = "Option::is_none")]
            scale_percent: Option<u16>,
        }
        let body = Zeroizing::new(
            serde_json::to_vec(&Selection {
                device_id: &self.display_id,
                exclusive: self.exclusive,
                request_id: &self.id,
                virtual_mode: self.virtual_mode,
                access_permit: permit,
                gather_windows: self.gather_windows,
                scale_percent: self.scale_percent,
            })
            .map_err(|_| "无法编码屏幕选择。")?,
        );
        for attempt in 0..40 {
            cancelled(cancel)?;
            let response = self.host.request_cancellable(
                self.port,
                "POST",
                "/v1/displays/select",
                CONTENT,
                &body,
                ERROR_LIMIT,
                Instant::now() + Duration::from_secs(25),
                Some(cancel),
            )?;
            if response.status == 409 {
                let error: Value = parse(&response.body).unwrap_or(Value::Null);
                let reason = error["error"].as_str().unwrap_or_default();
                let detail = error["detail"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                match reason {
                    "display_recovery_failed" => {
                        return Err("请在 Host 的显示设置中点击“修复桌面布局”，再重新连接。".into())
                    }
                    "retained_application" => return Err(PrepareError::RetainedApplication),
                    "display_mode_unavailable" => {
                        let msg = error["message"]
                            .as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .or(detail)
                            .unwrap_or("Host 屏幕不支持当前分辨率、帧率或显示模式。");
                        return Err(msg.into());
                    }
                    "" | "stream_active" | "display_recovering" | "display_preparing" => {}
                    _ => {
                        let msg = match detail {
                            Some(d) => format!("Host 无法准备屏幕：{d}"),
                            None => "Host 无法准备屏幕。".to_string(),
                        };
                        return Err(msg.into());
                    }
                }
                if permit.is_some() && error["retrySamePermit"].as_bool() != Some(true) {
                    return Err("主机正在使用或恢复桌面。请稍后重新连接。".into());
                }
                if attempt == 39 {
                    let base = if reason == "display_recovering" {
                        "Host 仍在恢复屏幕，请稍后重试。"
                    } else {
                        "Host 仍有串流连接，请稍后重试。"
                    };
                    let msg = match detail {
                        Some(d) => format!("{base}（{d}）"),
                        None => base.to_string(),
                    };
                    return Err(msg.into());
                }
                let backoff = if attempt < 12 {
                    Duration::from_millis(120)
                } else {
                    Duration::from_millis(350)
                };
                wait(cancel, backoff)?;
                continue;
            }
            check_response(&response)?;
            if parse::<Value>(&response.body)?["status"].as_str() != Some("ready") {
                return Err("Host 尚未确认屏幕准备完成。".into());
            }
            cancelled(cancel)?;
            return Ok(());
        }
        unreachable!("bounded display claim loop returns on its last attempt")
    }

    pub fn finish(mut self) -> Result<(), String> {
        self.abort()
    }

    fn abort(&mut self) -> Result<(), String> {
        if !std::mem::replace(&mut self.armed, false) {
            return Ok(());
        }
        let payload = json!({ "requestId": self.id, "action": "abort" });
        post(
            self,
            "/v1/displays/lease",
            &payload,
            ERROR_LIMIT,
            Instant::now() + Duration::from_secs(5),
            None,
        )
        .and_then(|response| check_response(&response))
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Err(err) = self.abort() {
            crate::settings::record_event_detail(
                "connect.host",
                format!("display lease abort failed: {err}"),
            );
        }
    }
}

pub(super) fn post(
    lease: &Lease<'_>,
    path: &str,
    payload: &impl Serialize,
    limit: usize,
    deadline: Instant,
    cancel: Option<&AtomicBool>,
) -> Result<crate::native_session::HttpResponse, String> {
    let bytes = Zeroizing::new(serde_json::to_vec(payload).map_err(|_| "无法编码 Host 请求。")?);
    lease.host.request_cancellable(
        lease.port, "POST", path, CONTENT, &bytes, limit, deadline, cancel,
    )
}

pub(super) fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|_| "Host 返回了格式无效的响应。".into())
}

pub(super) fn check_status(status: u16) -> Result<(), String> {
    check_status_with_body(status, &[])
}

pub(super) fn check_response(response: &crate::native_session::HttpResponse) -> Result<(), String> {
    check_status_with_body(response.status, &response.body)
}

fn extract_error_detail(body: &[u8]) -> Option<(Option<String>, Option<String>)> {
    if body.is_empty() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(body).ok()?;
    let error = val
        .get("error")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let detail = val
        .get("detail")
        .or_else(|| val.get("message"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    if error.is_none() && detail.is_none() {
        None
    } else {
        Some((error, detail))
    }
}

fn check_status_with_body(status: u16, body: &[u8]) -> Result<(), String> {
    if (200..=299).contains(&status) {
        return Ok(());
    }
    let parsed = extract_error_detail(body);
    let err = match status {
        401 | 403 => "Host 拒绝了设备身份。请确认选中了正确的电脑，并检查配对记录。".into(),
        404 => "Host 未提供此功能。请检查 Host 与客户端版本。".into(),
        409 => "电脑正在处理另一个会话。请结束该会话后重试。".into(),
        503 => match parsed.as_ref() {
            Some((Some(code), Some(detail))) if code == "display_prepare_failed" => {
                format!("Host 准备显示器失败（{detail}）。请检查目标显示器或虚拟屏状态后重试。")
            }
            Some((Some(code), None)) if code == "display_prepare_failed" => {
                "Host 准备显示器失败，请检查目标显示器或虚拟屏状态后重试。".into()
            }
            Some((Some(code), Some(detail))) => {
                format!("Host 串流服务暂不可用（{code}: {detail}）。请在电脑上检查引擎状态后重试。")
            }
            Some((Some(code), None)) => {
                format!("Host 串流服务暂不可用（{code}）。请在电脑上检查引擎状态后重试。")
            }
            Some((None, Some(detail))) => {
                format!("Host 串流服务暂不可用（{detail}）。请在电脑上检查引擎状态后重试。")
            }
            _ => "Host 串流服务暂不可用。请在电脑上检查引擎状态后重试。".into(),
        },
        status => format!("Host 请求失败（HTTP {status}）。"),
    };
    let diag = match parsed {
        Some((code, detail)) => format!(
            "display companion HTTP {status}: error={} detail={}",
            code.as_deref().unwrap_or("-"),
            detail.as_deref().unwrap_or("-"),
        ),
        None => format!("display companion HTTP {status}: {err}"),
    };
    crate::settings::record_event_detail("connect.host", diag);
    Err(err)
}

fn scale(value: u16) -> bool {
    (100..=500).contains(&value)
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn inventory_projection_keeps_legacy_computed_display_fields() {
        let inventory = Inventory::parse(
            br#"{
                "exclusiveDisplay": true,
                "supportsDisplayScaling": true,
                "supportsVirtualDesktopResize": true,
                "displays": [{
                    "captureIndex": 1, "deviceId": "fixture", "name": null,
                    "isPrimary": false, "isVirtual": true, "isSelected": true,
                    "modes": [{"width":1920,"height":1080,"fps":60}]
                }],
                "virtualResolutions": [{"width":1920,"height":1080}],
                "virtualRefreshRates": [60]
            }"#,
        )
        .unwrap()
        .cli_json();
        assert_eq!(inventory["exclusiveDisplay"], true);
        assert_eq!(inventory["supportsLiveSessionDisplays"], true);
        assert_eq!(inventory["supportsDisplayScaling"], true);
        assert_eq!(inventory["virtualResolutions"][0]["id"], "1920x1080");
        let display = &inventory["displays"][0];
        assert_eq!(display["label"], "Display 2 · 虚拟屏幕 · 2");
        assert_eq!(display["isSelected"], true);
        assert_eq!(display["scaleOptions"], json!([]));
        assert_eq!(display["modes"][0]["resolution"], "1920x1080");
    }

    #[test]
    fn check_response_surfaces_503_json_error_and_detail() {
        let resp = crate::native_session::HttpResponse {
            status: 503,
            body: br#"{"error":"display_prepare_failed","detail":"vdd timeout"}"#.to_vec(),
        };
        let err = check_response(&resp).unwrap_err();
        assert!(err.contains("准备显示器失败"));
        assert!(err.contains("vdd timeout"));

        let generic = crate::native_session::HttpResponse {
            status: 503,
            body: br#"{"error":"engine_restarting","detail":"starting"}"#.to_vec(),
        };
        let err2 = check_response(&generic).unwrap_err();
        assert!(err2.contains("engine_restarting"));
        assert!(err2.contains("starting"));
    }

    #[test]
    fn virtual_only_host_falls_back_instead_of_rejecting_default_mode() {
        let inventory = Inventory::parse(
            br#"{
                "exclusiveDisplay": false,
                "supportsSessionDisplays": true,
                "displays": [{
                    "captureIndex": 0,
                    "deviceId": "2be77985-808d-4ab4-8d1a-4428aa45642c",
                    "name": "Super Screen",
                    "isPrimary": true,
                    "isVirtual": true,
                    "supportsExclusiveCapture": true,
                    "width": 2560,
                    "height": 1440,
                    "modes": [
                        {"width":1920,"height":1080,"fps":60},
                        {"width":1920,"height":1080,"fps":165},
                        {"width":2560,"height":1440,"fps":60},
                        {"width":2800,"height":1260,"fps":60}
                    ]
                }],
                "virtualResolutions": [{"width":1280,"height":720},{"width":1920,"height":1080}],
                "virtualRefreshRates": [60,120,144]
            }"#,
        )
        .unwrap();

        let requested = Mode {
            width: 1280,
            height: 720,
            fps: 60,
        };
        let picked = inventory.select(None, requested, false).expect("must not reject");
        assert_eq!(
            picked.resolve_virtual_mode(requested),
            Some(Mode {
                width: 1920,
                height: 1080,
                fps: 60
            })
        );
        let picked_privacy = inventory
            .select(None, requested, true)
            .expect("privacy mode must also fall back");
        assert_eq!(picked_privacy.device_id, "2be77985-808d-4ab4-8d1a-4428aa45642c");
        assert_eq!(
            picked.resolve_virtual_mode(Mode {
                width: 2400,
                height: 1080,
                fps: 60
            }),
            Some(Mode {
                width: 2800,
                height: 1260,
                fps: 60
            })
        );
        assert_eq!(
            picked.resolve_virtual_mode(Mode {
                width: 1920,
                height: 1080,
                fps: 144
            }),
            Some(Mode {
                width: 1920,
                height: 1080,
                fps: 165
            })
        );
    }
}
