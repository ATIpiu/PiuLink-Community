use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

use crate::commands::Action;

use super::actions::*;
use super::modals_info::*;
use super::state::*;
use super::types::*;

const AUTO_SELECT_SENTINEL: &str = "__auto__";
const CUSTOM_RES_SENTINEL: &str = "__custom_res__";
const MIN_BITRATE_KBPS: u32 = 500;
const MAX_BITRATE_KBPS: u32 = 500_000;
const DEFAULT_SLIDER_MIN_BITRATE_KBPS: u32 = 5_000;
const DEFAULT_SLIDER_MAX_BITRATE_KBPS: u32 = 120_000;

fn bitrate_slider_bounds(current_kbps: u32) -> (u32, u32, u32) {
    let clamped = current_kbps.clamp(MIN_BITRATE_KBPS, MAX_BITRATE_KBPS);
    let min = if clamped < DEFAULT_SLIDER_MIN_BITRATE_KBPS {
        MIN_BITRATE_KBPS
    } else {
        DEFAULT_SLIDER_MIN_BITRATE_KBPS
    };
    let max = clamped.max(DEFAULT_SLIDER_MAX_BITRATE_KBPS);
    let step = if clamped % 1000 == 0 && min % 1000 == 0 {
        1000
    } else if clamped % 500 == 0 {
        500
    } else {
        1
    };
    (min, max, step)
}

fn format_bitrate_label(bitrate_kbps: u32) -> String {
    if bitrate_kbps % 1000 == 0 {
        format!("{} Mbps ({bitrate_kbps} Kbps)", bitrate_kbps / 1000)
    } else {
        format!(
            "{:.1} Mbps ({bitrate_kbps} Kbps)",
            bitrate_kbps as f64 / 1000.0
        )
    }
}

fn normalize_resolution_select_value(resolution: &str) -> String {
    let trimmed = resolution.trim();
    if trimmed.eq_ignore_ascii_case("match_client") {
        "match_client".to_string()
    } else if trimmed.eq_ignore_ascii_case("match_host") {
        "match_host".to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CustomShortcut {
    id: String,
    label: String,
    vk: u8,
    modifiers: u8,
}

const SHORTCUT_KEY_OPTIONS: &[(u8, &str)] = &[
    (0x41, "A"), (0x42, "B"), (0x43, "C"), (0x44, "D"), (0x45, "E"), (0x46, "F"),
    (0x47, "G"), (0x48, "H"), (0x49, "I"), (0x4A, "J"), (0x4B, "K"), (0x4C, "L"),
    (0x4D, "M"), (0x4E, "N"), (0x4F, "O"), (0x50, "P"), (0x51, "Q"), (0x52, "R"),
    (0x53, "S"), (0x54, "T"), (0x55, "U"), (0x56, "V"), (0x57, "W"), (0x58, "X"),
    (0x59, "Y"), (0x5A, "Z"),
    (0x30, "0"), (0x31, "1"), (0x32, "2"), (0x33, "3"), (0x34, "4"),
    (0x35, "5"), (0x36, "6"), (0x37, "7"), (0x38, "8"), (0x39, "9"),
    (0x70, "F1"), (0x71, "F2"), (0x72, "F3"), (0x73, "F4"), (0x74, "F5"), (0x75, "F6"),
    (0x76, "F7"), (0x77, "F8"), (0x78, "F9"), (0x79, "F10"), (0x7A, "F11"), (0x7B, "F12"),
    (0x09, "Tab"), (0x1B, "Esc"), (0x0D, "Enter"), (0x20, "Space"),
    (0x08, "Backspace"), (0x2E, "Delete"), (0x2D, "Insert"),
    (0x24, "Home"), (0x23, "End"), (0x21, "PageUp"), (0x22, "PageDown"),
    (0x2C, "PrintScreen"), (0x26, "Up"), (0x28, "Down"), (0x25, "Left"), (0x27, "Right"),
];

fn custom_shortcuts_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|base| {
        PathBuf::from(base)
            .join("PiuLink")
            .join("Client")
            .join("custom_shortcuts.json")
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CustomShortcutsLoad {
    Ok(Vec<CustomShortcut>),
    Missing,
    Invalid(String),
    IoError(String),
}

fn load_custom_shortcuts_from_path(path: &std::path::Path) -> CustomShortcutsLoad {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return CustomShortcutsLoad::Missing;
        }
        Err(err) => {
            return CustomShortcutsLoad::IoError(format!(
                "无法读取自定义快捷组合键配置（{err}）。原文件已保留，未做覆盖。"
            ));
        }
    };
    match serde_json::from_str::<Vec<CustomShortcut>>(&text) {
        Ok(items) => CustomShortcutsLoad::Ok(
            items
                .into_iter()
                .filter(|item| !item.label.trim().is_empty() && item.vk != 0)
                .collect(),
        ),
        Err(err) => CustomShortcutsLoad::Invalid(format!(
            "自定义快捷组合键配置文件解析失败（{err}）。原文件已保留，避免覆盖丢失。"
        )),
    }
}

fn load_custom_shortcuts() -> CustomShortcutsLoad {
    let Some(path) = custom_shortcuts_path() else {
        return CustomShortcutsLoad::IoError("无法定位本机配置目录。".into());
    };
    load_custom_shortcuts_from_path(&path)
}

fn backup_and_reset_custom_shortcuts() -> Result<(), String> {
    let Some(path) = custom_shortcuts_path() else {
        return Err("无法定位本机配置目录。".into());
    };
    if path.exists() {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let backup_path = path.with_extension(format!("json.bak-{ts}"));
        std::fs::rename(&path, &backup_path)
            .map_err(|err| format!("无法备份原快捷组合键配置（{err}）。"))?;
    }
    save_custom_shortcuts(&[])
}

fn save_custom_shortcuts(items: &[CustomShortcut]) -> Result<(), String> {
    let Some(path) = custom_shortcuts_path() else {
        return Err("无法定位本机配置目录。".into());
    };
    let body = serde_json::to_string_pretty(items)
        .map_err(|err| format!("无法编码快捷组合键（{err}）。"))?;
    atomic_write_file(&path, body.as_bytes())
        .map_err(|err| format!("无法保存快捷组合键（{err}）。"))
}

fn format_shortcut_combo(vk: u8, modifiers: u8) -> String {
    let mut parts = Vec::new();
    if modifiers & 0x02 != 0 {
        parts.push("Ctrl");
    }
    if modifiers & 0x04 != 0 {
        parts.push("Alt");
    }
    if modifiers & 0x01 != 0 {
        parts.push("Shift");
    }
    if modifiers & 0x08 != 0 {
        parts.push("Win");
    }
    let key_name = SHORTCUT_KEY_OPTIONS
        .iter()
        .find(|(code, _)| *code == vk)
        .map(|(_, name)| (*name).to_string())
        .unwrap_or_else(|| format!("VK 0x{vk:02X}"));
    parts.push(&key_name);
    parts.join("+")
}

fn select_value(value: &str) -> &str {
    if value.is_empty() {
        AUTO_SELECT_SENTINEL
    } else {
        value
    }
}

fn from_select_value(value: String) -> String {
    if value == AUTO_SELECT_SENTINEL {
        String::new()
    } else {
        value
    }
}

#[component]
pub(super) fn ClientStreamTab(mut state: Signal<MatteUiState>) -> Element {
    let mut custom_res_open = use_signal(|| false);
    let mut custom_res_w = use_signal(|| String::new());
    let mut custom_res_h = use_signal(|| String::new());
    let mut custom_res_err = use_signal(|| None::<String>);
    let mut bitrate_err = use_signal(|| None::<String>);
    let mut adv_quality_open = use_signal(|| false);
    let auto_decode_hint = use_memo(|| {
        crate::settings::format_auto_decode_hint(
            crate::settings::load_decode_probe_cache().as_ref(),
        )
    });
    let s = state.read();
    let use_global = s.settings_use_global_default;
    let dev = s.settings_target_device().cloned();
    let privacy_device = dev.as_ref().map(|d| d.target().to_owned());
    let privacy_enabled = privacy_device.is_some() && s.privacy_target == privacy_device;
    let dev_codec_modes = dev
        .as_ref()
        .and_then(|d| s.host_codec_modes.get(d.target()).copied());
    let codec_options = available_video_codecs(dev_codec_modes);
    let gamepad_modes = dev.as_ref().and_then(|d| s.host_gamepad_modes.get(d.target())).cloned().unwrap_or_default();
    let stgs = s.draft_settings.clone();
    let draft_display = s.draft_display.clone();
    let target_displays = s.displays_for_settings_target();
    let display_caps = resolve_display_capabilities(
        target_displays,
        draft_display.as_deref(),
        privacy_enabled,
        &stgs.resolution,
        stgs.frames_per_second,
        stgs.extras.display_scale_percent,
    );
    let loaded_displays_count = target_displays.len();
    let normalized_resolution = normalize_resolution_select_value(&stgs.resolution);
    let (bitrate_slider_min, bitrate_slider_max, bitrate_slider_step) =
        bitrate_slider_bounds(stgs.bitrate_kbps);
    let bitrate_label = format_bitrate_label(stgs.bitrate_kbps);
    let streaming_selected = !use_global && dev.is_some() && s.is_streaming_selected_device();
    let can_reconfigure = !use_global && dev.is_some() && s.can_reconfigure_active_stream();
    let reconfiguring = s.pending_reconfigure.is_some();
    let busy = s.busy;
    drop(s);

    rsx! {
        div { class: "sec-list",
            if streaming_selected || reconfiguring {
                div { class: "p-banner is-success",
                    span {
                        if reconfiguring {
                            "正在保存设置并重连当前串流…"
                        } else if can_reconfigure {
                            "当前正在串流此设备，调整参数后点击下方「应用并重连」立即生效。"
                        } else {
                            "正在建立串流连接，首帧就绪后可应用新设置并重连。"
                        }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "画面与显示器" }
                    p { "选择要连接的远端屏幕，以及默认分辨率、帧率上限、编码格式与码率策略。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        if let Some(d) = dev {
                            div { class: "p-setting-row",
                                span {
                                    "当前配置设备：{d.name}（独立配置，不影响其他设备或默认设置）"
                                    if let Some(active_disp) = display_caps.active_display.as_ref() {
                                        {
                                            let kind = if active_disp.is_virtual { "虚拟屏" } else { "物理屏" };
                                            rsx! {
                                                small { "目标屏幕：{active_disp.name} · {kind}" }
                                            }
                                        }
                                    }
                                }
                                {
                                    let target_for_disp = d.target().to_owned();
                                    let can_open_cached = streaming_selected && loaded_displays_count > 0;
                                    rsx! {
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-tint v6-sm",
                                            disabled: busy && !can_open_cached,
                                            onclick: move |_| {
                                                if can_open_cached {
                                                    state.write().navigate_to_modal(ModalKind::Displays);
                                                } else {
                                                    spawn_action(state, Action::Displays(target_for_disp.clone()), "正在读取显示器列表…");
                                                }
                                            },
                                            "选择目标显示器"
                                        }
                                    }
                                }
                            }
                        } else {
                            div { class: "v6-field-block",
                                p { class: "p-note", style: "margin: 0;", "当前保存为全局默认串流参数，新连接或未单独配置的设备将自动生效。" }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "分辨率" }
                            select {
                                class: "p-field",
                                value: if *custom_res_open.read() { CUSTOM_RES_SENTINEL.to_string() } else { normalized_resolution.clone() },
                                onchange: move |e| {
                                    let val = e.value();
                                    if val == CUSTOM_RES_SENTINEL {
                                        let cur = state.read().draft_settings.resolution.clone();
                                        if let Some((w, h)) = cur.split_once('x') {
                                            custom_res_w.set(w.to_string());
                                            custom_res_h.set(h.to_string());
                                        }
                                        custom_res_err.set(None);
                                        custom_res_open.set(true);
                                    } else {
                                        custom_res_open.set(false);
                                        custom_res_err.set(None);
                                        state.write().draft_settings.resolution = val;
                                        persist_draft_settings(state);
                                    }
                                },
                                option { value: "match_client", selected: !*custom_res_open.read() && normalized_resolution == "match_client", "跟随主控端（填满屏幕）" }
                                option { value: "match_host", selected: !*custom_res_open.read() && normalized_resolution == "match_host", "跟随被控端（保持主机分辨率）" }
                                for res_opt in display_caps.resolutions.iter() {
                                    option { value: "{res_opt}", selected: !*custom_res_open.read() && normalized_resolution == *res_opt, "{res_opt}" }
                                }
                                option { value: CUSTOM_RES_SENTINEL, selected: *custom_res_open.read(), "自定义…" }
                            }
                        }
                        if *custom_res_open.read() {
                            div { class: "v6-field-block", style: "display: flex; flex-direction: column; gap: 6px; padding-top: 4px;",
                                div { style: "display: flex; align-items: center; gap: 8px; justify-content: flex-end;",
                                    input {
                                        class: "p-field",
                                        r#type: "number",
                                        style: "width: 96px;",
                                        min: "320",
                                        max: "8192",
                                        step: "2",
                                        placeholder: "宽",
                                        value: "{custom_res_w}",
                                        oninput: move |e| {
                                            custom_res_w.set(e.value());
                                            custom_res_err.set(None);
                                        },
                                    }
                                    span { class: "p-note", "×" }
                                    input {
                                        class: "p-field",
                                        r#type: "number",
                                        style: "width: 96px;",
                                        min: "240",
                                        max: "8192",
                                        step: "2",
                                        placeholder: "高",
                                        value: "{custom_res_h}",
                                        oninput: move |e| {
                                            custom_res_h.set(e.value());
                                            custom_res_err.set(None);
                                        },
                                    }
                                    button {
                                        class: "p-btn p-btn-secondary",
                                        r#type: "button",
                                        onclick: move |_| {
                                            let w_raw = custom_res_w.read().trim().to_string();
                                            let h_raw = custom_res_h.read().trim().to_string();
                                            let parsed_w = w_raw.parse::<u32>().ok();
                                            let parsed_h = h_raw.parse::<u32>().ok();
                                            match (parsed_w, parsed_h) {
                                                (Some(w), Some(h))
                                                    if (320..=8192).contains(&w)
                                                        && (240..=8192).contains(&h)
                                                        && w % 2 == 0
                                                        && h % 2 == 0 =>
                                                {
                                                    let formatted = format!("{w}x{h}");
                                                    state.write().draft_settings.resolution = formatted;
                                                    if persist_draft_settings(state) {
                                                        custom_res_err.set(None);
                                                        custom_res_open.set(false);
                                                    } else {
                                                        custom_res_err.set(Some("保存自定义分辨率失败，请重试。".to_string()));
                                                    }
                                                }
                                                _ => {
                                                    custom_res_err.set(Some("请输入偶数宽高（宽 320–8192，高 240–8192），例如 2880 × 1800。".to_string()));
                                                }
                                            }
                                        },
                                        "应用"
                                    }
                                }
                                if let Some(err) = custom_res_err.read().as_ref() {
                                    p { class: "p-note", style: "margin: 0; color: #ef4444; text-align: right;", "{err}" }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "目标帧率" }
                            select {
                                class: "p-field",
                                value: "{stgs.frames_per_second}",
                                onchange: move |e| {
                                    if let Ok(v) = e.value().parse::<u16>() {
                                        state.write().draft_settings.frames_per_second = v;
                                        persist_draft_settings(state);
                                    }
                                },
                                for fps_opt in display_caps.fps_options.iter().copied() {
                                    option { value: "{fps_opt}", selected: stgs.frames_per_second == fps_opt, "{fps_opt} FPS" }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "视频编码"
                                if stgs.video_codec.eq_ignore_ascii_case("auto") {
                                    small { "{auto_decode_hint}" }
                                }
                            }
                            select {
                                class: "p-field",
                                value: if codec_options.contains(&stgs.video_codec.as_str()) { stgs.video_codec.as_str() } else { "auto" },
                                onchange: move |e| {
                                    state.write().draft_settings.video_codec = e.value();
                                    persist_draft_settings(state);
                                },
                                for codec in codec_options.iter().copied() {
                                    option { value: "{codec}", selected: stgs.video_codec == codec, "{codec}" }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "自动码率策略" }
                            select {
                                class: "p-field",
                                value: if !stgs.auto_bitrate { "fixed" } else { stgs.auto_bitrate_preference.as_str() },
                                onchange: move |e| {
                                    let val = e.value();
                                    {
                                        let mut st = state.write();
                                        if val == "fixed" {
                                            st.draft_settings.auto_bitrate = false;
                                        } else {
                                            st.draft_settings.auto_bitrate = true;
                                            st.draft_settings.auto_bitrate_preference = val;
                                        }
                                    }
                                    persist_draft_settings(state);
                                },
                                option { value: "balanced", selected: stgs.auto_bitrate && stgs.auto_bitrate_preference == "balanced", "自动 · 均衡" }
                                option { value: "stable", selected: stgs.auto_bitrate && stgs.auto_bitrate_preference == "stable", "自动 · 稳定" }
                                option { value: "quality", selected: stgs.auto_bitrate && stgs.auto_bitrate_preference == "quality", "自动 · 画质" }
                                option { value: "fixed", selected: !stgs.auto_bitrate, "固定码率" }
                            }
                        }
                        div { class: "v6-field-block",
                            div { style: "display: flex; align-items: center; justify-content: space-between; gap: 12px; flex-wrap: wrap;",
                                label { class: "p-form-field", style: "margin: 0;",
                                    "目标码率 "
                                    strong { "{bitrate_label}" }
                                }
                                div { style: "display: flex; align-items: center; gap: 6px;",
                                    input {
                                        class: "p-field",
                                        r#type: "number",
                                        style: "width: 112px;",
                                        min: "{MIN_BITRATE_KBPS}",
                                        max: "{MAX_BITRATE_KBPS}",
                                        step: "500",
                                        value: "{stgs.bitrate_kbps}",
                                        onchange: move |e| {
                                            let raw = e.value();
                                            match raw.trim().parse::<u32>() {
                                                Ok(v) if (MIN_BITRATE_KBPS..=MAX_BITRATE_KBPS).contains(&v) => {
                                                    state.write().draft_settings.bitrate_kbps = v;
                                                    if persist_draft_settings(state) {
                                                        bitrate_err.set(None);
                                                    } else {
                                                        bitrate_err.set(Some("保存码率失败，请重试。".to_string()));
                                                    }
                                                }
                                                _ => {
                                                    bitrate_err.set(Some("码率须为 500–500000 Kbps。".to_string()));
                                                }
                                            }
                                        },
                                    }
                                    span { class: "p-note", "Kbps" }
                                }
                            }
                            input {
                                class: "p-range",
                                r#type: "range",
                                min: "{bitrate_slider_min}",
                                max: "{bitrate_slider_max}",
                                step: "{bitrate_slider_step}",
                                value: "{stgs.bitrate_kbps.clamp(MIN_BITRATE_KBPS, MAX_BITRATE_KBPS)}",
                                oninput: move |e| {
                                    if let Ok(v) = e.value().parse::<u32>() {
                                        bitrate_err.set(None);
                                        state.write().draft_settings.bitrate_kbps = v;
                                    }
                                },
                                onchange: move |e| {
                                    if let Ok(v) = e.value().parse::<u32>() {
                                        state.write().draft_settings.bitrate_kbps = v;
                                        if persist_draft_settings(state) {
                                            bitrate_err.set(None);
                                        } else {
                                            bitrate_err.set(Some("保存码率失败，请重试。".to_string()));
                                        }
                                    }
                                },
                            }
                            if let Some(err) = bitrate_err.read().as_ref() {
                                p { class: "p-note", style: "margin: 0; color: #ef4444; text-align: right;", "{err}" }
                            }
                        }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "显示与音频" }
                    p { "控制串流期间远端实体屏隐私状态、窗口模式、DPI 缩放与多声道声音回传。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        label { class: "p-setting-row",
                            span {
                                "隐私屏 · 本次打开客户端期间"
                                small { "连接时要求主机使用虚拟屏幕并关闭物理屏幕，无法满足时停止连接" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: privacy_enabled,
                                disabled: privacy_device.is_none(),
                                title: "连接时要求主机使用虚拟屏幕并关闭物理屏幕，无法满足时停止连接",
                                onchange: move |e| {
                                    state.write().privacy_target = if e.checked() { privacy_device.clone() } else { None };
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "窗口模式"
                                small { "快捷键：Ctrl+Alt+Shift+Q 断开 · +X 全屏 · +Z 释放鼠标 · +S 性能统计" }
                            }
                            select {
                                class: "p-field",
                                value: "{stgs.display_mode}",
                                onchange: move |e| {
                                    state.write().draft_settings.display_mode = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "fullscreen", selected: stgs.display_mode == "fullscreen", "全屏" }
                                option { value: "windowed", selected: stgs.display_mode == "windowed", "窗口" }
                                option { value: "borderless", selected: stgs.display_mode == "borderless", "无边框全屏" }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "远程显示缩放"
                                small {
                                    if let Some(note) = display_caps.display_scaling_note {
                                        "{note}"
                                    } else {
                                        "高分屏办公可指定远程 DPI 缩放，0 表示沿用被控端默认"
                                    }
                                }
                            }
                            select {
                                class: "p-field",
                                disabled: !display_caps.supports_display_scaling,
                                value: "{stgs.extras.display_scale_percent}",
                                onchange: move |e| {
                                    if let Ok(v) = e.value().parse::<u16>() {
                                        state.write().draft_settings.extras.display_scale_percent = v;
                                        persist_draft_settings(state);
                                    }
                                },
                                for scale in display_caps.scale_options.iter().copied() {
                                    option {
                                        value: "{scale}",
                                        selected: stgs.extras.display_scale_percent == scale,
                                        if scale == 0 { "自动（沿用主机）" } else { "{scale}%" }
                                    }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "串流时自动归集窗口"
                                small {
                                    if let Some(note) = display_caps.window_gathering_note {
                                        "{note}"
                                    } else {
                                        "开始串流时将散落在其他显示器的窗口自动汇集到串流目标屏"
                                    }
                                }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                disabled: !display_caps.supports_window_gathering,
                                checked: stgs.extras.gather_windows,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.gather_windows = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "声道" }
                            select {
                                class: "p-field",
                                value: "{stgs.audio_configuration}",
                                onchange: move |e| {
                                    state.write().draft_settings.audio_configuration = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "stereo", selected: stgs.audio_configuration == "stereo", "立体声" }
                                option { value: "5.1-surround", selected: stgs.audio_configuration == "5.1-surround", "5.1 环绕声" }
                                option { value: "7.1-surround", selected: stgs.audio_configuration == "7.1-surround", "7.1 环绕声" }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "两端同时播放声音" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.play_audio_on_host,
                                onchange: move |e| {
                                    state.write().draft_settings.play_audio_on_host = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "切到其他窗口时静音" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.mute_on_focus_loss,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.mute_on_focus_loss = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "进阶画质与监控" }
                    p { "HDR 10-bit、4:4:4 色度采样、色彩范围、解码同步策略与实时性能监控浮层。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        button {
                            r#type: "button",
                            class: "p-setting-row v6-collapse-row",
                            "aria-expanded": *adv_quality_open.read(),
                            "data-act": "toggle-advanced-quality",
                            onclick: move |_| {
                                let next = !*adv_quality_open.read();
                                adv_quality_open.set(next);
                            },
                            span {
                                "进阶画质选项（HDR / 4:4:4 / 垂直同步 / 性能浮层）"
                                small {
                                    if *adv_quality_open.read() {
                                        "点击收起进阶画质选项"
                                    } else {
                                        "默认已按最佳兼容性配置 · 仅在有特殊需求时展开调整"
                                    }
                                }
                            }
                            span { class: "p-badge", if *adv_quality_open.read() { "收起" } else { "展开" } }
                        }
                    }
                    if *adv_quality_open.read() {
                    div { class: "v6-card-rows",
                        {
                            let h264_selected = stgs.video_codec.eq_ignore_ascii_case("h.264")
                                || stgs.video_codec.eq_ignore_ascii_case("h264");
                            rsx! {
                                label { class: "p-setting-row",
                                    span {
                                        "高动态范围画面（HDR）"
                                        if h264_selected {
                                            small { "当前视频编码为 H.264，不支持 HDR；请将视频编码切换为「自动」、HEVC 或 AV1。" }
                                        }
                                    }
                                    input {
                                        class: "p-switch",
                                        r#type: "checkbox",
                                        disabled: h264_selected,
                                        checked: stgs.enable_hdr && !h264_selected,
                                        onchange: move |e| {
                                            state.write().draft_settings.enable_hdr = e.checked();
                                            persist_draft_settings(state);
                                        },
                                    }
                                }
                                label { class: "p-setting-row",
                                    span {
                                        "4:4:4 色度采样"
                                        if h264_selected {
                                            small { "当前视频编码为 H.264，不支持 YUV 4:4:4；请将视频编码切换为「自动」、HEVC 或 AV1。" }
                                        } else {
                                            small { "Windows 支持原生 D3D11VA HEVC RExt 硬件解码，无需付费 HEVC 扩展" }
                                        }
                                    }
                                    input {
                                        class: "p-switch",
                                        r#type: "checkbox",
                                        disabled: h264_selected,
                                        checked: stgs.extras.enable_yuv444 && !h264_selected,
                                        onchange: move |e| {
                                            state.write().draft_settings.extras.enable_yuv444 = e.checked();
                                            persist_draft_settings(state);
                                        },
                                    }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "色彩范围"
                                small { "解决画面发灰或暗部细节发闷，办公/高分屏推荐完整或自动" }
                            }
                            select {
                                class: "p-field",
                                value: "{stgs.extras.color_range}",
                                onchange: move |e| {
                                    state.write().draft_settings.extras.color_range = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "auto", selected: stgs.extras.color_range == "auto", "自动" }
                                option { value: "limited", selected: stgs.extras.color_range == "limited", "受限 (16–235)" }
                                option { value: "full", selected: stgs.extras.color_range == "full", "完整 (0–255)" }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "内容自适应编码"
                                small { "根据画面静态文本或动态游戏场景自动调节码率与编码参数" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.content_adaptive,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.content_adaptive = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "丢包时优先保画质"
                                small { "弱网短时丢包时避免激进降码率，优先保持文字清晰度" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.hold_quality_on_loss,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.hold_quality_on_loss = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "垂直同步 (VSync)" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.enable_vsync,
                                onchange: move |e| {
                                    state.write().draft_settings.enable_vsync = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "减少画面抖动" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.frame_pacing,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.frame_pacing = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "显示性能浮层" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.effective_hud_mode() != "off",
                                onchange: move |e| {
                                    state
                                        .write()
                                        .draft_settings
                                        .extras
                                        .set_performance_overlay_enabled(e.checked());
                                    persist_draft_settings(state);
                                },
                            }
                        }
                    }
                    }
                }
            }
        }
    }
}

#[component]
pub(super) fn ClientInputTab(mut state: Signal<MatteUiState>) -> Element {
    let mut shortcuts = use_signal(load_custom_shortcuts);
    let mut new_sc_label = use_signal(String::new);
    let mut new_sc_ctrl = use_signal(|| true);
    let mut new_sc_alt = use_signal(|| false);
    let mut new_sc_shift = use_signal(|| false);
    let mut new_sc_win = use_signal(|| false);
    let mut new_sc_vk = use_signal(|| 0x53u8);
    let mut new_sc_err = use_signal(String::new);
    let mut km_from = use_signal(|| crate::key_mapping::VK_LCONTROL);
    let mut km_to = use_signal(|| crate::key_mapping::VK_LWIN);
    let mut km_err = use_signal(String::new);
    let s = state.read();
    let dev = s.settings_target_device().cloned();
    let gamepad_modes = dev
        .as_ref()
        .and_then(|d| s.host_gamepad_modes.get(d.target()))
        .cloned()
        .unwrap_or_default();
    let stgs = s.draft_settings.clone();
    let selected_gamepad = if gamepad_modes.contains(&stgs.extras.host_gamepad.as_str()) {
        stgs.extras.host_gamepad.clone()
    } else {
        String::new()
    };
    drop(s);
    let mut cursor_scale = use_signal(crate::settings::load_cursor_scale_percent);

    rsx! {
        div { class: "sec-list",
            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "键盘与鼠标" }
                    p { "配置跨平台光标定位方式与全屏系统级组合快捷键捕获策略。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        label { class: "p-setting-row",
                            span {
                                "桌面绝对鼠标"
                                small { "鼠标指哪点哪，适合日常办公；玩 3D 游戏时建议关闭" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.desktop_mouse_mode,
                                onchange: move |e| {
                                    state.write().draft_settings.desktop_mouse_mode = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        div { class: "p-setting-row",
                            span {
                                "鼠标指针大小"
                                small { "缩放本地串流鼠标指针（最小可调至 1%，默认 100%）" }
                            }
                            div {
                                style: "display:flex;align-items:center;gap:10px;min-width:210px;",
                                input {
                                    r#type: "range",
                                    min: "1",
                                    max: "200",
                                    step: "1",
                                    value: "{cursor_scale()}",
                                    style: "flex:1;",
                                    oninput: move |e| {
                                        if let Ok(v) = e.value().parse::<u16>() {
                                            let clamped = v.clamp(1, 200);
                                            let prev = cursor_scale();
                                            if let Err(err) = crate::settings::save_cursor_scale_percent(clamped) {
                                                cursor_scale.set(prev);
                                                announce(state, format!("保存鼠标指针大小失败：{err}"));
                                            } else {
                                                cursor_scale.set(clamped);
                                            }
                                        }
                                    },
                                }
                                span {
                                    style: "min-width:46px;text-align:right;font-variant-numeric:tabular-nums;",
                                    "{cursor_scale()}%"
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "捕获系统快捷键"
                                small { "控制 Alt+Tab、Win 键等系统热键何时透传给远程主机" }
                            }
                            select {
                                class: "p-field",
                                value: "{stgs.extras.capture_system_keys}",
                                onchange: move |e| {
                                    state.write().draft_settings.extras.capture_system_keys = e.value();
                                    persist_draft_settings(state);
                                },
                                option { value: "never", selected: stgs.extras.capture_system_keys == "never", "从不捕获" }
                                option { value: "fullscreen", selected: stgs.extras.capture_system_keys == "fullscreen", "仅全屏时捕获" }
                                option { value: "always", selected: stgs.extras.capture_system_keys == "always", "始终捕获" }
                            }
                        }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "自定义键盘按键映射" }
                    p {
                        if let Some(ref d) = dev {
                            "为「{d.name}」单独配置硬件按键重映射；支持 Ctrl ↔ Cmd 预设与任意键对任意键映射。"
                        } else {
                            "配置全局默认硬件按键重映射；支持跨 macOS 自动互换 Ctrl ↔ Cmd 与任意键映射。"
                        }
                    }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        {
                            let active_preset = crate::key_mapping::KeyMapPreset::parse(&stgs.key_map_preset);
                            let active_rules = stgs.key_mappings.clone();
                            let rules_empty = active_rules.is_empty();
                            rsx! {
                                div { class: "p-setting-row",
                                    span {
                                        "Ctrl ↔ Command / Win 快捷预设"
                                        small { "不影响本机 Ctrl+Alt+Shift 快捷键（如退出串流、全屏、切屏）" }
                                    }
                                    div { style: "display: inline-flex; gap: 6px; flex-wrap: wrap;",
                                        button {
                                            r#type: "button",
                                            class: if active_preset == crate::key_mapping::KeyMapPreset::None { "p-btn p-tint v6-sm" } else { "p-btn p-ghost v6-sm" },
                                            onclick: move |_| {
                                                state.write().draft_settings.key_map_preset = "none".into();
                                                km_err.set(String::new());
                                                persist_draft_settings(state);
                                            },
                                            "关闭"
                                        }
                                        button {
                                            r#type: "button",
                                            class: if active_preset == crate::key_mapping::KeyMapPreset::AutoCrossOs { "p-btn p-tint v6-sm" } else { "p-btn p-ghost v6-sm" },
                                            onclick: move |_| {
                                                state.write().draft_settings.key_map_preset = "auto_cross_os".into();
                                                km_err.set(String::new());
                                                persist_draft_settings(state);
                                            },
                                            "跨 macOS 自动互换"
                                        }
                                        button {
                                            r#type: "button",
                                            class: if active_preset == crate::key_mapping::KeyMapPreset::SwapCtrlMeta { "p-btn p-tint v6-sm" } else { "p-btn p-ghost v6-sm" },
                                            onclick: move |_| {
                                                state.write().draft_settings.key_map_preset = "swap_ctrl_meta".into();
                                                km_err.set(String::new());
                                                persist_draft_settings(state);
                                            },
                                            "始终互换 Ctrl ↔ Cmd"
                                        }
                                    }
                                }

                                div { class: "v6-field-block", style: "display: flex; align-items: center; gap: 8px; flex-wrap: wrap;",
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-ghost v6-sm",
                                        onclick: move |_| {
                                            {
                                                let mut st = state.write();
                                                let rules = &mut st.draft_settings.key_mappings;
                                                for rule in crate::key_mapping::swap_ctrl_meta_rules() {
                                                    rules.retain(|existing| existing.from != rule.from);
                                                    rules.push(rule);
                                                }
                                            }
                                            km_err.set(String::new());
                                            persist_draft_settings(state);
                                        },
                                        "+ 互换 Ctrl ↔ Command/Win"
                                    }
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-ghost v6-sm",
                                        onclick: move |_| {
                                            {
                                                let mut st = state.write();
                                                let rules = &mut st.draft_settings.key_mappings;
                                                let rule = crate::key_mapping::KeyMappingRule {
                                                    from: crate::key_mapping::VK_CAPITAL,
                                                    to: crate::key_mapping::VK_LCONTROL,
                                                };
                                                rules.retain(|existing| existing.from != rule.from);
                                                rules.push(rule);
                                            }
                                            km_err.set(String::new());
                                            persist_draft_settings(state);
                                        },
                                        "+ Caps Lock → Ctrl"
                                    }
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-ghost v6-sm",
                                        disabled: rules_empty && active_preset == crate::key_mapping::KeyMapPreset::None,
                                        onclick: move |_| {
                                            {
                                                let mut st = state.write();
                                                st.draft_settings.key_map_preset = "none".into();
                                                st.draft_settings.key_mappings.clear();
                                            }
                                            km_err.set(String::new());
                                            persist_draft_settings(state);
                                        },
                                        "清空全部"
                                    }
                                }

                                div { class: "v6-field-block", style: "display: flex; flex-direction: column; gap: 8px;",
                                    div { style: "display: flex; align-items: center; gap: 8px; flex-wrap: wrap;",
                                        select {
                                            class: "p-field",
                                            style: "min-width: 150px;",
                                            value: "{km_from}",
                                            onchange: move |e| {
                                                if let Ok(vk) = e.value().parse::<u8>() {
                                                    km_from.set(vk);
                                                    km_err.set(String::new());
                                                }
                                            },
                                            for (vk, label) in crate::key_mapping::KEY_CATALOG.iter().copied() {
                                                option { value: "{vk}", selected: *km_from.read() == vk, "{label}" }
                                            }
                                        }
                                        span { class: "p-note", style: "margin: 0;", "→" }
                                        select {
                                            class: "p-field",
                                            style: "min-width: 150px;",
                                            value: "{km_to}",
                                            onchange: move |e| {
                                                if let Ok(vk) = e.value().parse::<u8>() {
                                                    km_to.set(vk);
                                                    km_err.set(String::new());
                                                }
                                            },
                                            for (vk, label) in crate::key_mapping::KEY_CATALOG.iter().copied() {
                                                option { value: "{vk}", selected: *km_to.read() == vk, "{label}" }
                                            }
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-tint v6-sm",
                                            onclick: move |_| {
                                                let from = *km_from.read();
                                                let to = *km_to.read();
                                                if from == to {
                                                    km_err.set("源按键和目标按键不能相同。".into());
                                                    return;
                                                }
                                                {
                                                    let mut st = state.write();
                                                    let rules = &mut st.draft_settings.key_mappings;
                                                    rules.retain(|r| r.from != from);
                                                    rules.push(crate::key_mapping::KeyMappingRule { from, to });
                                                }
                                                km_err.set(String::new());
                                                persist_draft_settings(state);
                                            },
                                            "添加单向"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-ghost v6-sm",
                                            onclick: move |_| {
                                                let from = *km_from.read();
                                                let to = *km_to.read();
                                                if from == to {
                                                    km_err.set("源按键和目标按键不能相同。".into());
                                                    return;
                                                }
                                                {
                                                    let mut st = state.write();
                                                    let rules = &mut st.draft_settings.key_mappings;
                                                    rules.retain(|r| r.from != from && r.from != to);
                                                    rules.push(crate::key_mapping::KeyMappingRule { from, to });
                                                    rules.push(crate::key_mapping::KeyMappingRule { from: to, to: from });
                                                }
                                                km_err.set(String::new());
                                                persist_draft_settings(state);
                                            },
                                            "双向互换"
                                        }
                                    }
                                    if !km_err.read().is_empty() {
                                        p { class: "p-form-error", style: "margin: 0;", "{km_err}" }
                                    }
                                }

                                if rules_empty {
                                    div { class: "v6-field-block",
                                        p { class: "p-note", style: "margin: 0;",
                                            match active_preset {
                                                crate::key_mapping::KeyMapPreset::None => "暂未添加自定义按键映射规则。可选择上方预设，或点击快速添加 / 任意键映射。",
                                                crate::key_mapping::KeyMapPreset::AutoCrossOs => "已启用「跨 macOS 自动互换」预设（连接 macOS 主机时自动生效）；可在上方追加更多自定义规则。",
                                                crate::key_mapping::KeyMapPreset::SwapCtrlMeta => "已启用「始终互换 Ctrl ↔ Cmd」预设；可在上方追加或覆盖单键规则。",
                                            }
                                        }
                                    }
                                } else {
                                    for rule in active_rules {
                                        {
                                            let from_label = crate::key_mapping::key_display_name(rule.from);
                                            let to_label = crate::key_mapping::key_display_name(rule.to);
                                            let from_vk = rule.from;
                                            let to_vk = rule.to;
                                            rsx! {
                                                div { class: "p-setting-row",
                                                    span { "{from_label} → {to_label}" }
                                                    button {
                                                        r#type: "button",
                                                        class: "p-btn p-ghost v6-sm",
                                                        onclick: move |_| {
                                                            state
                                                                .write()
                                                                .draft_settings
                                                                .key_mappings
                                                                .retain(|r| !(r.from == from_vk && r.to == to_vk));
                                                            persist_draft_settings(state);
                                                        },
                                                        "删除"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "剪贴板与跨屏文件" }
                    p { "管理文字剪贴板双向同步、敏感内容过滤与文件拖放直传。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        label { class: "p-setting-row",
                            span {
                                "文本剪贴板同步"
                                small { "复制的文字自动在两台电脑间同步" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.share_clipboard,
                                onchange: move |e| {
                                    state.write().draft_settings.share_clipboard = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "剪贴板隐私保护"
                                small { "自动忽略密码管理器标记及受系统保护的敏感剪贴板内容" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.clipboard_privacy_filter,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.clipboard_privacy_filter = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "虚拟文件跨屏延迟拖拽"
                                small { "支持直接跨窗口拖拽远程文件，按需传输更省流量" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.virtual_file_drag,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.virtual_file_drag = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "麦克风与手柄" }
                    p { "将本机麦克风与游戏手柄输入低延迟透传至远端被控主机。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        label { class: "p-setting-row",
                            span { "主机麦克风接收方式" }
                            select {
                                class: "p-field",
                                value: "{select_value(&stgs.extras.microphone_backend)}",
                                onchange: move |e| {
                                    state.write().draft_settings.extras.microphone_backend = from_select_value(e.value());
                                    persist_draft_settings(state);
                                },
                                option { value: AUTO_SELECT_SENTINEL, selected: stgs.extras.microphone_backend.is_empty(), "由主机选择" }
                                option { value: "wasapi", selected: stgs.extras.microphone_backend == "wasapi", "Windows 虚拟音频（WASAPI）" }
                                option { value: "usbip", selected: stgs.extras.microphone_backend == "usbip", "USB/IP 虚拟麦克风（需在会话中手动开启）" }
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "按需自动开启麦克风"
                                small { "检测到远端应用请求录音时自动开启本机麦克风透传" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.auto_microphone_on_demand,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.auto_microphone_on_demand = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        if !gamepad_modes.is_empty() {
                            label { class: "p-setting-row",
                                span { "主机模拟手柄类型" }
                                select {
                                    class: "p-field",
                                    value: "{select_value(&selected_gamepad)}",
                                    onchange: move |e| {
                                        state.write().draft_settings.extras.host_gamepad = from_select_value(e.value());
                                        persist_draft_settings(state);
                                    },
                                    option { value: AUTO_SELECT_SENTINEL, selected: selected_gamepad.is_empty(), "沿用主机设置" }
                                    for mode in gamepad_modes {
                                        option { value: mode, selected: selected_gamepad == mode, {match mode { "x360" => "Xbox 360", "ds4" => "DualShock 4", "ds5" => "DualSense（USB/IP）", _ => "自动识别" }} }
                                    }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "允许多个手柄" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.multi_controller,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.multi_controller = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "后台继续响应手柄"
                                small { "串流窗口失去焦点时仍向远端发送手柄输入" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.background_gamepad,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.background_gamepad = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span {
                                "交换手柄 A/B 与 X/Y 键位"
                                small { "适配 Nintendo Switch 或日系布局手柄" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.swap_gamepad_face_buttons,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.swap_gamepad_face_buttons = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                        label { class: "p-setting-row",
                            span { "手柄摇杆死区（{stgs.extras.gamepad_deadzone_percent}%）" }
                            select {
                                class: "p-field",
                                value: "{stgs.extras.gamepad_deadzone_percent}",
                                onchange: move |e| {
                                    if let Ok(v) = e.value().parse::<u8>() {
                                        state.write().draft_settings.extras.gamepad_deadzone_percent = v.min(20);
                                        persist_draft_settings(state);
                                    }
                                },
                                for dz in [0u8, 3, 5, 7, 10, 12, 15, 20] {
                                    option { value: "{dz}", selected: stgs.extras.gamepad_deadzone_percent == dz, "{dz}%" }
                                }
                            }
                        }
                        label { class: "p-setting-row",
                            span { "显示虚拟手柄" }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: stgs.extras.show_virtual_gamepad,
                                onchange: move |e| {
                                    state.write().draft_settings.extras.show_virtual_gamepad = e.checked();
                                    persist_draft_settings(state);
                                },
                            }
                        }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "自定义快捷组合键" }
                    p { "添加到串流窗口「快捷组合键」菜单，一键向远端电脑发送常用组合热键。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        {
                            let sc_state = shortcuts.read().clone();
                            match sc_state {
                                CustomShortcutsLoad::Invalid(err_msg) => rsx! {
                                    div { class: "v6-field-block", style: "display: flex; flex-direction: column; gap: 8px;",
                                        p { class: "p-form-error", style: "margin: 0;", "{err_msg}" }
                                        div { style: "display: flex; gap: 8px; flex-wrap: wrap;",
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-ghost v6-sm",
                                                onclick: move |_| {
                                                    shortcuts.set(load_custom_shortcuts());
                                                    new_sc_err.set(String::new());
                                                },
                                                "重新加载"
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-tint v6-sm",
                                                onclick: move |_| {
                                                    match backup_and_reset_custom_shortcuts() {
                                                        Ok(()) => {
                                                            shortcuts.set(CustomShortcutsLoad::Ok(Vec::new()));
                                                            new_sc_err.set(String::new());
                                                            announce(state, "已备份原配置文件并重置快捷组合键");
                                                        }
                                                        Err(err) => new_sc_err.set(err),
                                                    }
                                                },
                                                "备份并重置"
                                            }
                                        }
                                    }
                                },
                                CustomShortcutsLoad::IoError(err_msg) => rsx! {
                                    div { class: "v6-field-block", style: "display: flex; flex-direction: column; gap: 8px;",
                                        p { class: "p-form-error", style: "margin: 0;", "{err_msg}" }
                                        div { style: "display: flex; gap: 8px;",
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-ghost v6-sm",
                                                onclick: move |_| {
                                                    shortcuts.set(load_custom_shortcuts());
                                                    new_sc_err.set(String::new());
                                                },
                                                "重新加载"
                                            }
                                        }
                                    }
                                },
                                CustomShortcutsLoad::Missing => rsx! {
                                    div { class: "v6-field-block",
                                        p { class: "p-note", style: "margin: 0;", "暂未添加自定义快捷组合键（已内置 Ctrl+Alt+Del、Win+L、Alt+Tab 等常用热键）。" }
                                    }
                                },
                                CustomShortcutsLoad::Ok(list) => rsx! {
                                    if list.is_empty() {
                                        div { class: "v6-field-block",
                                            p { class: "p-note", style: "margin: 0;", "暂未添加自定义快捷组合键（已内置 Ctrl+Alt+Del、Win+L、Alt+Tab 等常用热键）。" }
                                        }
                                    } else {
                                        for item in list {
                                            {
                                                let id_to_remove = item.id.clone();
                                                let combo = format_shortcut_combo(item.vk, item.modifiers);
                                                rsx! {
                                                    div { class: "p-setting-row",
                                                        span {
                                                            "{item.label}"
                                                            small { "{combo}" }
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            class: "p-btn p-ghost v6-sm",
                                                            onclick: move |_| {
                                                                let mut next = match shortcuts.read().clone() {
                                                                    CustomShortcutsLoad::Ok(items) => items,
                                                                    CustomShortcutsLoad::Missing => Vec::new(),
                                                                    CustomShortcutsLoad::Invalid(_) | CustomShortcutsLoad::IoError(_) => {
                                                                        new_sc_err.set("原配置文件异常，已禁止覆盖保存。请先重新加载或备份重置。".into());
                                                                        return;
                                                                    }
                                                                };
                                                                next.retain(|sc| sc.id != id_to_remove);
                                                                match save_custom_shortcuts(&next) {
                                                                    Ok(()) => {
                                                                        shortcuts.set(CustomShortcutsLoad::Ok(next));
                                                                        announce(state, "已删除快捷组合键");
                                                                    }
                                                                    Err(err) => new_sc_err.set(err),
                                                                }
                                                            },
                                                            "删除"
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                },
                            }
                        }
                        div { class: "v6-field-block", style: "display: flex; flex-direction: column; gap: 8px; padding-top: 6px;",
                            input {
                                class: "p-field",
                                placeholder: "快捷键名称（如：截图、切换输入法）",
                                value: "{new_sc_label}",
                                oninput: move |e| {
                                    new_sc_label.set(e.value());
                                    new_sc_err.set(String::new());
                                },
                            }
                            div { style: "display: flex; align-items: center; gap: 10px; flex-wrap: wrap;",
                                label { style: "display: inline-flex; align-items: center; gap: 4px; font-size: 13px;",
                                    input {
                                        r#type: "checkbox",
                                        checked: *new_sc_ctrl.read(),
                                        onchange: move |e| new_sc_ctrl.set(e.checked()),
                                    }
                                    "Ctrl"
                                }
                                label { style: "display: inline-flex; align-items: center; gap: 4px; font-size: 13px;",
                                    input {
                                        r#type: "checkbox",
                                        checked: *new_sc_alt.read(),
                                        onchange: move |e| new_sc_alt.set(e.checked()),
                                    }
                                    "Alt"
                                }
                                label { style: "display: inline-flex; align-items: center; gap: 4px; font-size: 13px;",
                                    input {
                                        r#type: "checkbox",
                                        checked: *new_sc_shift.read(),
                                        onchange: move |e| new_sc_shift.set(e.checked()),
                                    }
                                    "Shift"
                                }
                                label { style: "display: inline-flex; align-items: center; gap: 4px; font-size: 13px;",
                                    input {
                                        r#type: "checkbox",
                                        checked: *new_sc_win.read(),
                                        onchange: move |e| new_sc_win.set(e.checked()),
                                    }
                                    "Win"
                                }
                                select {
                                    class: "p-field",
                                    style: "width: 120px;",
                                    value: "{new_sc_vk}",
                                    onchange: move |e| {
                                        if let Ok(vk) = e.value().parse::<u8>() {
                                            new_sc_vk.set(vk);
                                        }
                                    },
                                    for (vk, name) in SHORTCUT_KEY_OPTIONS.iter().copied() {
                                        option { value: "{vk}", selected: *new_sc_vk.read() == vk, "{name}" }
                                    }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-tint v6-sm",
                                    onclick: move |_| {
                                        let vk = *new_sc_vk.read();
                                        let modifiers = u8::from(*new_sc_shift.read())
                                            | (u8::from(*new_sc_ctrl.read()) << 1)
                                            | (u8::from(*new_sc_alt.read()) << 2)
                                            | (u8::from(*new_sc_win.read()) << 3);
                                        let raw_label = new_sc_label.read().trim().to_string();
                                        let label = if raw_label.is_empty() {
                                            format_shortcut_combo(vk, modifiers)
                                        } else {
                                            raw_label
                                        };
                                        let mut next = match shortcuts.read().clone() {
                                            CustomShortcutsLoad::Ok(items) => items,
                                            CustomShortcutsLoad::Missing => Vec::new(),
                                            CustomShortcutsLoad::Invalid(_) | CustomShortcutsLoad::IoError(_) => {
                                                new_sc_err.set("原快捷组合键配置文件读取异常，已阻止保存以保护原文件。请先重新加载或备份重置。".into());
                                                return;
                                            }
                                        };
                                        if next.len() >= 32 {
                                            new_sc_err.set("最多支持保存 32 个自定义快捷组合键。".into());
                                            return;
                                        }
                                        next.push(CustomShortcut {
                                            id: Uuid::new_v4().to_string(),
                                            label: label.clone(),
                                            vk,
                                            modifiers,
                                        });
                                        match save_custom_shortcuts(&next) {
                                            Ok(()) => {
                                                shortcuts.set(CustomShortcutsLoad::Ok(next));
                                                new_sc_label.set(String::new());
                                                new_sc_err.set(String::new());
                                                announce(state, format!("已添加快捷组合键：{label}"));
                                            }
                                            Err(err) => new_sc_err.set(err),
                                        }
                                    },
                                    "添加快捷键"
                                }
                            }
                            if !new_sc_err.read().is_empty() {
                                p { class: "p-form-error", "{new_sc_err}" }
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn render_client_ports_and_rendezvous(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let custom_port_enabled = s.custom_port_enabled;
    let custom_port_input = s.custom_port_input.clone();
    let custom_port_error = s.custom_port_error.clone();
    let adv_open = s.advanced_network_open;
    drop(s);

    rsx! {
        section { class: "sec-row",
            div { class: "sec-meta",
                h2 { "高级网络设置" }
                p { "默认已配置官方打洞节点与标准端口，一般用户无需修改。" }
            }
            div { class: "sec-card",
                div { class: "v6-card-rows",
                    button {
                        r#type: "button",
                        class: "p-setting-row",
                        style: "width: 100%; background: transparent; border: none; text-align: left; cursor: pointer;",
                        "aria-expanded": adv_open,
                        "data-act": "toggle-advanced-network",
                        onclick: move |_| {
                            let mut st = state.write();
                            st.advanced_network_open = !st.advanced_network_open;
                        },
                        span {
                            "高级网络设置（自定义端口与打洞服务器）"
                            small {
                                if adv_open {
                                    "点击收起高级网络配置"
                                } else {
                                    "默认折叠 · 仅在需要自定义端口或私有打洞节点时展开"
                                }
                            }
                        }
                        span { class: "p-badge", if adv_open { "收起" } else { "展开" } }
                    }
                }
                if adv_open {
                div { class: "v6-card-rows",
                    label { class: "p-setting-row",
                        span {
                            "使用自定义连接与扫描端口"
                            small { "未开启时，扫描和裸 IP 连接默认使用 {crate::devices::DEFAULT_PORT}" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            checked: custom_port_enabled,
                            onchange: move |e| {
                                let on = e.checked();
                                let prev_input = {
                                    let mut st = state.write();
                                    let prev = st.custom_port_input.clone();
                                    st.custom_port_enabled = on;
                                    st.custom_port_error.clear();
                                    if !on {
                                        st.custom_port_input = crate::devices::DEFAULT_PORT.to_string();
                                    }
                                    prev
                                };
                                if !on {
                                    if let Err(err) = crate::devices::set_custom_port(None) {
                                        let mut st = state.write();
                                        st.custom_port_enabled = true;
                                        st.custom_port_input = prev_input;
                                        st.custom_port_error = err;
                                    } else {
                                        announce(state, format!("已恢复默认连接端口 {}", crate::devices::DEFAULT_PORT));
                                    }
                                }
                            },
                        }
                    }
                    if custom_port_enabled {
                        div { class: "v6-field-block",
                            div { class: "p-port-row",
                                input {
                                    class: "p-field",
                                    placeholder: "{crate::devices::DEFAULT_PORT}",
                                    value: "{custom_port_input}",
                                    oninput: move |e| {
                                        let mut st = state.write();
                                        st.custom_port_input = e.value();
                                        st.custom_port_error.clear();
                                    },
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-tint v6-sm",
                                    onclick: move |_| {
                                        let raw = state.read().custom_port_input.trim().to_string();
                                        match raw.parse::<u16>() {
                                            Ok(port) if (crate::devices::MIN_CUSTOM_PORT..=crate::devices::MAX_CUSTOM_PORT).contains(&port) => {
                                                if let Err(err) = crate::devices::set_custom_port(Some(port)) {
                                                    state.write().custom_port_error = err;
                                                } else {
                                                    state.write().custom_port_error.clear();
                                                    announce(state, format!("已保存自定义连接与扫描端口 {port}"));
                                                }
                                            }
                                            _ => {
                                                state.write().custom_port_error = format!(
                                                    "请输入 {}–{} 之间的端口。",
                                                    crate::devices::MIN_CUSTOM_PORT,
                                                    crate::devices::MAX_CUSTOM_PORT
                                                );
                                            }
                                        }
                                    },
                                    "保存端口"
                                }
                            }
                            if !custom_port_error.is_empty() {
                                p { class: "p-form-error", "{custom_port_error}" }
                            }
                        }
                    }
                }
                { render_rendezvous_servers_section(state) }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitrate_slider_bounds_covers_full_valid_range() {
        assert_eq!(bitrate_slider_bounds(35_000), (5_000, 120_000, 1000));
        assert_eq!(bitrate_slider_bounds(4_000), (500, 120_000, 500));
        assert_eq!(bitrate_slider_bounds(500), (500, 120_000, 500));
        assert_eq!(bitrate_slider_bounds(150_000), (5_000, 150_000, 1000));
        assert_eq!(bitrate_slider_bounds(500_000), (5_000, 500_000, 1000));
        assert_eq!(bitrate_slider_bounds(750), (500, 120_000, 1));
    }

    #[test]
    fn format_bitrate_label_handles_sub_megabit_and_whole_values() {
        assert_eq!(format_bitrate_label(500), "0.5 Mbps (500 Kbps)");
        assert_eq!(format_bitrate_label(35_000), "35 Mbps (35000 Kbps)");
        assert_eq!(format_bitrate_label(150_000), "150 Mbps (150000 Kbps)");
    }

    #[test]
    fn normalize_resolution_select_value_canonicalizes_sentinels() {
        assert_eq!(normalize_resolution_select_value("MATCH_CLIENT"), "match_client");
        assert_eq!(normalize_resolution_select_value(" match_host "), "match_host");
        assert_eq!(normalize_resolution_select_value("1920x1080"), "1920x1080");
    }
}
