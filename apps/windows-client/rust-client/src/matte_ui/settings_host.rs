use dioxus::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use zeroize::Zeroizing;

use crate::settings::{self};

use super::actions::*;
use super::host_overview::*;
use super::state::*;
use super::types::*;

use super::settings_host_tabs;

const AUTO_SELECT_SENTINEL: &str = "__auto__";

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
pub(super) fn LocalPasswordField(mut state: Signal<MatteUiState>) -> Element {
    let mut shown = use_signal(|| None::<Zeroizing<String>>);
    let mut pending = use_signal(|| false);
    let cancelled = use_hook(|| Arc::new(AtomicBool::new(false)));
    let on_exit = cancelled.clone();
    use_drop(move || on_exit.store(true, Ordering::Release));

    let mut request = move |copy: bool| {
        if *pending.peek() { return; }
        pending.set(true);
        let exe = state.peek().exe_path.clone();
        let stop = cancelled.clone();
        let worker_stop = stop.clone();
        spawn(async move {
            let result = tokio::task::spawn_blocking(move || {
                settings::reveal_local_password(&exe, &worker_stop)
            }).await;
            if stop.load(Ordering::Acquire) { return; }
            pending.set(false);
            match result {
                Ok(Ok(password)) if copy => {
                    let message = if copy_text(password.as_str()) {
                        "已复制本机连接密码"
                    } else {
                        "无法写入系统剪贴板"
                    };
                    announce(state, message);
                }
                Ok(Ok(password)) => shown.set(Some(password)),
                Ok(Err(error)) => {
                    let localized = localize_host_error(&error, current_ui_locale(&state.read()));
                    announce(state, localized);
                }
                Err(_) => announce(state, "无法向本机接收组件请求连接密码"),
            }
        });
    };
    let mut show = request.clone();
    let visible = shown.read().is_some();
    let display = shown.read().as_ref().map(|p| p.as_str().to_owned()).unwrap_or_else(|| "●●●●●●".into());
    rsx! {
        label { class: "p-form-field", "当前连接密码" }
        div { class: "p-inline-actions", style: "margin-top: 0; align-items: center;",
            input { class: "p-field", style: "flex: 1; min-width: 180px;", readonly: true, value: "{display}" }
            button {
                r#type: "button", class: "p-btn p-secondary", disabled: *pending.read(),
                onclick: move |_| { if visible { shown.set(None); } else { show(false); } },
                if visible { "隐藏" } else { "显示" }
            }
            button {
                r#type: "button", class: "p-btn p-secondary", disabled: *pending.read(),
                onclick: move |_| request(true), "复制"
            }
        }
    }
}

pub(super) fn render_host_settings_body(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let tx = s.tx.clone();
    let host = s.local_host.clone();
    let host_tab = s.host_tab;
    let host_tab_gen = s.tab_transition_gen;
    let host_langs = s.host_languages.clone();
    let audio_exclude_input = s.host_audio_exclude_input.clone();
    let engine_cfg = s.host_engine_cfg.clone();
    let engine_fec_input = s.host_engine_fec_input.clone();
    let engine_ping_input = s.host_engine_ping_input.clone();
    let engine_err = s.host_engine_error.clone();
    let file_inbox_input = if s.host_file_inbox_dirty || !s.host_file_inbox_input.is_empty() {
        s.host_file_inbox_input.clone()
    } else {
        host.file_inbox.clone()
    };
    let file_inbox_err = s.host_file_inbox_error.clone();
    let skill_export_busy = s.skill_export_busy;
    let busy = s.local_host_busy;
    let new_pwd = s.host_new_pwd_input.clone();
    let pwd_err = s.host_pwd_error.clone();
    let action_pwd = s.host_action_pwd_input.clone();
    let host_port_custom = s.host_port_custom_enabled;
    let public_rev = s.public_toggle_rev;
    let port_rev = s.host_port_toggle_rev;
    let host_port_input = s.host_port_input.clone();
    let host_port_err = s.host_port_error.clone();
    drop(s);

    let exe_pwd = exe_path.clone();
    let exe_pub = exe_path.clone();
    let exe_port_reset = exe_path.clone();
    let exe_port_save = exe_path.clone();
    let tx_pwd = tx.clone();
    let tx_pub = tx.clone();
    let tx_port_reset = tx.clone();
    let tx_port_save = tx;

    let addr_text = if host.addresses.is_empty() {
        "局域网自动获取".to_string()
    } else {
        host.addresses.join(" · ")
    };

    rsx! {
        div {
            key: "host-tab-{host_tab_gen}",
            class: "pl-tab-panel p-host-bento-grid",
            match host_tab {
            HostSettingsTab::Security => rsx! {
                div { class: "sec-list",
                    { render_host_overview_bento(state) }

                    section { class: "sec-row",
                        div { class: "sec-meta",
                            h2 { "系统权限状态" }
                            p { "串流控制端操作管理员权限窗口（如任务管理器、UAC 弹窗）时，被控端会自动执行 UIPI 权限探测并上报拦截状态。" }
                        }
                        div { class: "sec-card",
                            div { class: "v6-card-rows",
                                div { class: "p-setting-row",
                                    span {
                                        "UIPI 特权窗口输入保护"
                                        small {
                                            if host.ready {
                                                "本机被控服务在线 · 主动探测 UAC / 管理员窗口拦截状态"
                                            } else {
                                                "等待本机被控服务就绪后自动检测"
                                            }
                                        }
                                    }
                                    span {
                                        class: if host.ready { "p-badge" } else { "p-badge p-badge-warn" },
                                        if host.ready { "已启用" } else { "未就绪" }
                                    }
                                }
                                div { class: "p-setting-row",
                                    span {
                                        "锁屏自动唤醒与解锁通道"
                                        small {
                                            if host.ready && host.companion_listening {
                                                "伴随通道 (48011) 已监听 · 支持控制端携带凭据自动解锁锁屏会话"
                                            } else {
                                                "伴随通道未监听 · 请先启动本机被控服务以支持远程锁屏解锁"
                                            }
                                        }
                                    }
                                    span {
                                        class: if host.ready && host.companion_listening { "p-badge" } else { "p-badge p-badge-warn" },
                                        if host.ready && host.companion_listening { "就绪" } else { "待机" }
                                    }
                                }
                                div { class: "v6-field-block",
                                    div { class: "p-inline-actions", style: "margin-top: 0;",
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            disabled: busy || !host.installed,
                                            onclick: move |_| {
                                                spawn_refresh_host_all(state);
                                            },
                                            "刷新服务与提权状态"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
            HostSettingsTab::VideoEncoder => rsx! {
                div { class: "sec-list",
                    section { class: "sec-row",
                        div { class: "sec-meta",
                            h2 { "桌面采集与硬件编码" }
                            p { "直接读写 Rust 串流引擎配置 (host.conf)，优先调用独立显卡硬件编码器降低延迟，修改后重启引擎生效。" }
                        }
                        div { class: "sec-card",
                            div { class: "v6-card-rows",
                    label { class: "p-setting-row",
                        span {
                            "画面采集方式"
                            small { "默认自动选择最佳采集后端" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-capture",
                            value: "{select_value(&engine_cfg.capture)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.capture = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.capture.is_empty(), "自动 (推荐)" }
                            option { value: "wgc", selected: engine_cfg.capture == "wgc", "WGC (Windows Graphics Capture)" }
                            option { value: "ddx", selected: engine_cfg.capture == "ddx", "DDX (Desktop Duplication)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "视频编码器"
                            small { "指定硬件或软件编码后端" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-encoder",
                            value: "{select_value(&engine_cfg.encoder)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.encoder = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.encoder.is_empty(), "自动检测" }
                            option { value: "nvenc", selected: engine_cfg.encoder == "nvenc", "NVIDIA NVENC" }
                            option { value: "amdvce", selected: engine_cfg.encoder == "amdvce", "AMD AMF / VCE" }
                            option { value: "quicksync", selected: engine_cfg.encoder == "quicksync", "Intel QuickSync" }
                            option { value: "software", selected: engine_cfg.encoder == "software", "软件编码 (CPU)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "HEVC (H.265) 模式"
                            small { "控制是否向客户端通告或启用 HEVC" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-hevc",
                            value: "{select_value(&engine_cfg.hevc_mode)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.hevc_mode = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.hevc_mode.is_empty(), "自动" }
                            option { value: "0", selected: engine_cfg.hevc_mode == "0", "0 · 自动探测 (推荐)" }
                            option { value: "1", selected: engine_cfg.hevc_mode == "1", "1 · 禁用" }
                            option { value: "2", selected: engine_cfg.hevc_mode == "2", "2 · 启用 (仅 8-bit)" }
                            option { value: "3", selected: engine_cfg.hevc_mode == "3", "3 · 启用 (含 10-bit / HDR)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AV1 编码模式"
                            small { "新一代高压缩率编码，需 GPU 硬件支持；软件编码下启用 AV1 将使用高占用的实验性 CPU 路径" }
                        }
                        select {
                            class: "p-field",
                            "data-act": "host-engine-av1",
                            value: "{select_value(&engine_cfg.av1_mode)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.av1_mode = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.av1_mode.is_empty(), "自动" }
                            option { value: "0", selected: engine_cfg.av1_mode == "0", "0 · 自动探测 (推荐)" }
                            option { value: "1", selected: engine_cfg.av1_mode == "1", "1 · 禁用" }
                            option { value: "2", selected: engine_cfg.av1_mode == "2", "2 · 启用 (仅 8-bit)" }
                            option { value: "3", selected: engine_cfg.av1_mode == "3", "3 · 启用 (含 10-bit / HDR)" }
                        }
                    }
                                div { class: "v6-field-block",
                                    label { class: "p-form-field", "指定显卡适配器名称（可选）" }
                                    input {
                                        class: "p-field",
                                        r#type: "text",
                                        placeholder: "留空自动选择主显卡，例如 NVIDIA GeForce RTX 5090 D",
                                        value: "{engine_cfg.adapter_name}",
                                        oninput: move |e| {
                                            state.write().host_engine_cfg.adapter_name = e.value();
                                        },
                                    }
                                }
                                div { class: "v6-field-block",
                                    label { class: "p-form-field", "指定输出显示器名称 / GUID（可选）" }
                                    input {
                                        class: "p-field",
                                        r#type: "text",
                                        placeholder: "留空自动选择主显示器，例如 \\\\.\\DISPLAY1 或 GUID",
                                        value: "{engine_cfg.output_name}",
                                        oninput: move |e| {
                                            state.write().host_engine_cfg.output_name = e.value();
                                        },
                                    }
                                }
                            }
                        }
                    }

                    section { class: "sec-row",
                        div { class: "sec-meta",
                            h2 { "编码器精细调优" }
                            p { "针对当前硬件编码器调整预设档位、多遍分析与游戏运行实时优先级。" }
                        }
                        div { class: "sec-card",
                            div { class: "v6-card-rows",
                    label { class: "p-setting-row",
                        span {
                            "NVENC 预设 (P1–P7)"
                            small { "P1 最低延迟，P7 最高画质（默认自动）" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.nvenc_preset)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_preset = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.nvenc_preset.is_empty(), "自动（默认 P2）" }
                            option { value: "1", selected: engine_cfg.nvenc_preset == "1", "P1 · 极速最低延迟" }
                            option { value: "2", selected: engine_cfg.nvenc_preset == "2", "P2 · 更快" }
                            option { value: "3", selected: engine_cfg.nvenc_preset == "3", "P3 · 快速" }
                            option { value: "4", selected: engine_cfg.nvenc_preset == "4", "P4 · 均衡" }
                            option { value: "5", selected: engine_cfg.nvenc_preset == "5", "P5 · 偏画质" }
                            option { value: "6", selected: engine_cfg.nvenc_preset == "6", "P6 · 高画质" }
                            option { value: "7", selected: engine_cfg.nvenc_preset == "7", "P7 · 最高画质" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "NVENC 两遍编码 (Two-Pass)"
                            small { "提升复杂动态场景码率分配精度" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.nvenc_twopass)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_twopass = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.nvenc_twopass.is_empty(), "自动（默认禁用）" }
                            option { value: "disabled", selected: engine_cfg.nvenc_twopass == "disabled", "禁用" }
                            option { value: "quarter_res", selected: engine_cfg.nvenc_twopass == "quarter_res", "四分之一分辨率 (推荐)" }
                            option { value: "full_res", selected: engine_cfg.nvenc_twopass == "full_res", "全分辨率" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "NVENC 分片编码 (Split Encode)"
                            small { "双 NVENC 芯片并行编码高分辨率画面（仅原生 DXGI NVENC 路径生效，FFmpeg 回退路径将忽略并告警）" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.nvenc_split_encode)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_split_encode = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.nvenc_split_encode.is_empty(), "自动" }
                            option { value: "driver_decides", selected: engine_cfg.nvenc_split_encode == "driver_decides", "由驱动决定" }
                            option { value: "enabled", selected: engine_cfg.nvenc_split_encode == "enabled", "启用" }
                            option { value: "disabled", selected: engine_cfg.nvenc_split_encode == "disabled", "禁用" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "NVENC HAGS 实时优先"
                            small { "开启硬件加速 GPU 调度下的高优先级编码队列" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            checked: engine_cfg.nvenc_realtime_hags,
                            onchange: move |e| {
                                state.write().host_engine_cfg.nvenc_realtime_hags = e.checked();
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AMD AMF 画质策略"
                            small { "仅在使用 AMD 显卡编码时生效" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.amd_quality)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.amd_quality = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.amd_quality.is_empty(), "自动" }
                            option { value: "balanced", selected: engine_cfg.amd_quality == "balanced", "均衡 (balanced)" }
                            option { value: "quality", selected: engine_cfg.amd_quality == "quality", "画质优先 (quality)" }
                            option { value: "speed", selected: engine_cfg.amd_quality == "speed", "速度优先 (speed)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AMD AMF 延迟模式"
                            small { "串流推荐使用超低延迟" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.amd_usage)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.amd_usage = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.amd_usage.is_empty(), "自动" }
                            option { value: "ultralowlatency", selected: engine_cfg.amd_usage == "ultralowlatency", "超低延迟 (ultralowlatency)" }
                            option { value: "lowlatency", selected: engine_cfg.amd_usage == "lowlatency", "低延迟 (lowlatency)" }
                            option { value: "lowlatency_high_quality", selected: engine_cfg.amd_usage == "lowlatency_high_quality", "低延迟高画质" }
                            option { value: "transcoding", selected: engine_cfg.amd_usage == "transcoding", "转码 (transcoding)" }
                            option { value: "webcam", selected: engine_cfg.amd_usage == "webcam", "视频会议 (webcam)" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "AMD AMF 码率控制"
                            small { "控制码率波动与缓冲策略" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.amd_rc)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.amd_rc = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.amd_rc.is_empty(), "自动" }
                            option { value: "vbr_latency", selected: engine_cfg.amd_rc == "vbr_latency", "VBR 延迟优先" }
                            option { value: "cbr", selected: engine_cfg.amd_rc == "cbr", "CBR 恒定码率" }
                            option { value: "cqp", selected: engine_cfg.amd_rc == "cqp", "CQP 恒定量化" }
                            option { value: "vbr_peak", selected: engine_cfg.amd_rc == "vbr_peak", "VBR 峰值受限" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "Intel QSV 预设"
                            small { "Intel 核显 / 锐炫编码速度与压缩率平衡" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.qsv_preset)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.qsv_preset = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.qsv_preset.is_empty(), "自动" }
                            option { value: "veryfast", selected: engine_cfg.qsv_preset == "veryfast", "veryfast" }
                            option { value: "faster", selected: engine_cfg.qsv_preset == "faster", "faster" }
                            option { value: "fast", selected: engine_cfg.qsv_preset == "fast", "fast" }
                            option { value: "medium", selected: engine_cfg.qsv_preset == "medium", "medium" }
                            option { value: "slow", selected: engine_cfg.qsv_preset == "slow", "slow" }
                            option { value: "slower", selected: engine_cfg.qsv_preset == "slower", "slower" }
                            option { value: "veryslow", selected: engine_cfg.qsv_preset == "veryslow", "veryslow" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "软件编码 (CPU) 预设"
                            small { "回退 CPU 编码时使用" }
                        }
                        select {
                            class: "p-field",
                            value: "{select_value(&engine_cfg.sw_preset)}",
                            onchange: move |e| {
                                state.write().host_engine_cfg.sw_preset = from_select_value(e.value());
                            },
                            option { value: AUTO_SELECT_SENTINEL, selected: engine_cfg.sw_preset.is_empty(), "自动" }
                            option { value: "ultrafast", selected: engine_cfg.sw_preset == "ultrafast", "ultrafast" }
                            option { value: "veryfast", selected: engine_cfg.sw_preset == "veryfast", "veryfast" }
                            option { value: "faster", selected: engine_cfg.sw_preset == "faster", "faster" }
                            option { value: "fast", selected: engine_cfg.sw_preset == "fast", "fast" }
                            option { value: "medium", selected: engine_cfg.sw_preset == "medium", "medium" }
                            option { value: "slow", selected: engine_cfg.sw_preset == "slow", "slow" }
                            option { value: "slower", selected: engine_cfg.sw_preset == "slower", "slower" }
                            option { value: "veryslow", selected: engine_cfg.sw_preset == "veryslow", "veryslow" }
                        }
                    }
                                if !engine_err.is_empty() {
                                    p { class: "p-form-error", "{engine_err}" }
                                }
                                div { class: "v6-field-block",
                                    div { class: "p-inline-actions", style: "margin-top: 0;",
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-primary v6-sm",
                                            "data-act": "host-save-engine-video",
                                            onclick: move |_| {
                                                let cfg = state.read().host_engine_cfg.clone();
                                                match settings::save_host_engine_config(&cfg) {
                                                    Ok(()) => {
                                                        state.write().host_engine_error.clear();
                                                        announce(state, "编码配置已保存至 host.conf，重启串流引擎后生效");
                                                    }
                                                    Err(err) => {
                                                        state.write().host_engine_error = err.clone();
                                                        announce(state, format!("保存失败：{err}"));
                                                    }
                                                }
                                            },
                                            "保存编码配置"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            "data-act": "host-save-restart-engine",
                                            disabled: busy || !host.installed,
                                            onclick: move |_| {
                                                let cfg = state.read().host_engine_cfg.clone();
                                                match settings::save_host_engine_config(&cfg) {
                                                    Ok(()) => {
                                                        state.write().host_engine_error.clear();
                                                        spawn_restart_host_engine(state, "编码配置已保存，正在重启串流引擎");
                                                    }
                                                    Err(err) => {
                                                        state.write().host_engine_error = err.clone();
                                                        announce(state, format!("保存失败：{err}"));
                                                    }
                                                }
                                            },
                                            "保存并重启引擎"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
            HostSettingsTab::DisplayRuntime => settings_host_tabs::render_host_display_runtime_tab(state),
            HostSettingsTab::Network => settings_host_tabs::render_host_network_tab(state),
            HostSettingsTab::FilesService => settings_host_tabs::render_host_files_service_tab(state),
            }
        }
    }
}

pub(super) fn spawn_restart_host_engine(mut state: Signal<MatteUiState>, notice: &'static str) {
    let (exe, tx, pwd) = {
        let s = state.read();
        (
            s.exe_path.clone(),
            s.tx.clone(),
            effective_host_action_password(&s),
        )
    };
    state.write().local_host_busy = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let pwd_opt = (!pwd.is_empty()).then_some(pwd.as_str());
        let result = settings::run_local_host_action(&exe, "restartEngine", pwd_opt, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice,
            clear_passwords: false,
        });
    });
}

pub(super) fn spawn_host_pref(
    mut state: Signal<MatteUiState>,
    name: &'static str,
    value: bool,
    notice: &'static str,
) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    state.write().local_host_busy = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::set_local_host_pref(&exe, name, value, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice,
            clear_passwords: false,
        });
    });
}

pub(super) fn spawn_host_action(
    mut state: Signal<MatteUiState>,
    action: &'static str,
    notice: &'static str,
) {
    let (exe, tx, pwd) = {
        let s = state.read();
        (
            s.exe_path.clone(),
            s.tx.clone(),
            effective_host_action_password(&s),
        )
    };
    state.write().local_host_busy = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let pwd_opt = (!pwd.is_empty()).then_some(pwd.as_str());
        let result = settings::run_local_host_action(&exe, action, pwd_opt, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice,
            clear_passwords: false,
        });
    });
}

pub(super) fn spawn_set_local_file_inbox(
    mut state: Signal<MatteUiState>,
    dir: String,
    notice: &'static str,
) {
    let (exe, tx, pwd) = {
        let s = state.read();
        (
            s.exe_path.clone(),
            s.tx.clone(),
            effective_host_action_password(&s),
        )
    };
    state.write().local_host_busy = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let pwd_opt = (!pwd.is_empty()).then_some(pwd.as_str());
        let result = settings::set_local_file_inbox(&exe, &dir, pwd_opt, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice,
            clear_passwords: false,
        });
    });
}

pub(super) fn spawn_refresh_host_all(mut state: Signal<MatteUiState>) -> bool {
    let (exe, tx) = {
        let mut s = state.write();
        if !s.local_host.installed || s.local_host_busy {
            return false;
        }
        s.local_host_busy = true;
        s.auth_devices_loading = true;
        (s.exe_path.clone(), s.tx.clone())
    };
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::run_local_host_action(&exe, "refreshStatus", None, &stop);
        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
            kind: HostUpdateKind::General,
            result,
            notice: "已刷新本机被控状态",
            clear_passwords: false,
        });
        let devices = settings::list_authorized_devices(&exe, &stop);
        let _ = tx.send(UiEvent::AuthorizedDevicesLoaded {
            result: devices,
            notice: None,
        });
        let langs = settings::local_host_languages(&exe, &stop);
        let _ = tx.send(UiEvent::HostLanguagesLoaded {
            result: langs,
            notice: None,
        });
    });
    true
}

pub(super) fn spawn_load_host_languages(state: Signal<MatteUiState>) {
    let (installed, exe, tx) = {
        let s = state.read();
        (s.local_host.installed, s.exe_path.clone(), s.tx.clone())
    };
    if !installed {
        return;
    }
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::local_host_languages(&exe, &stop);
        let _ = tx.send(UiEvent::HostLanguagesLoaded {
            result,
            notice: None,
        });
    });
}

pub(super) fn spawn_set_host_language(state: Signal<MatteUiState>, code: String) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::set_local_host_language(&exe, &code, &stop);
        let _ = tx.send(UiEvent::HostLanguagesLoaded {
            result,
            notice: Some("已切换被控端语言"),
        });
    });
}

pub(super) fn spawn_load_authorized_devices(mut state: Signal<MatteUiState>) {
    let (installed, exe, tx) = {
        let s = state.read();
        (s.local_host.installed, s.exe_path.clone(), s.tx.clone())
    };
    if !installed {
        state.write().auth_devices_loading = false;
        return;
    }
    state.write().auth_devices_loading = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let result = settings::list_authorized_devices(&exe, &stop);
        let _ = tx.send(UiEvent::AuthorizedDevicesLoaded {
            result,
            notice: None,
        });
    });
}

pub(super) fn resolve_authorized_device_change_notice(
    change: &settings::AuthorizedDeviceChange,
    success_notice: &'static str,
) -> &'static str {
    if change.declined {
        "已取消本机确认"
    } else {
        success_notice
    }
}

pub(super) fn spawn_change_authorized_device(
    mut state: Signal<MatteUiState>,
    fingerprint: String,
    command: &'static str,
    password: Option<Zeroizing<String>>,
    notice: &'static str,
) {
    let exe = state.read().exe_path.clone();
    let tx = state.read().tx.clone();
    state.write().auth_devices_loading = true;
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let (result, effective_notice) = match settings::change_authorized_device(
            &exe,
            &fingerprint,
            command,
            password.as_deref().map(|s| s.as_str()),
            &stop,
        ) {
            Ok(change) => {
                let effective = resolve_authorized_device_change_notice(&change, notice);
                (Ok(change.devices), Some(effective))
            }
            Err(err) => (Err(err), None),
        };
        let _ = tx.send(UiEvent::AuthorizedDevicesLoaded {
            result,
            notice: effective_notice,
        });
    });
}

