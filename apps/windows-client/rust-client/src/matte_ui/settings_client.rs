use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use dioxus::prelude::*;
use std::sync::atomic::AtomicBool;

use crate::commands::Action;
use crate::matte_icons::{Icon, IconKind};
use crate::settings::{self};

use super::actions::*;
use super::modals_info::*;
use super::settings_host::{spawn_host_action, spawn_refresh_host_all, spawn_restart_host_engine};
use super::state::*;
use super::types::*;
use super::window::*;

use super::settings_client_stream;

pub(super) fn render_client_settings_only(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let tab = s.settings_tab;
    let tab_gen = s.tab_transition_gen;
    let exe_path = s.exe_path.clone();
    let dev = s.settings_target_device().cloned();
    let all_devices = s.devices.clone();
    let use_global = s.settings_use_global_default;
    let switcher_val = if use_global || dev.is_none() {
        "__global__".to_string()
    } else {
        dev.as_ref().map(|d| d.target().to_owned()).unwrap_or_else(|| "__global__".to_string())
    };
    let dev_id = dev.as_ref().and_then(|d| d.id.clone()).unwrap_or_default();
    let privacy_device = dev.as_ref().map(|d| d.target().to_owned());
    let privacy_enabled = privacy_device.is_some() && s.privacy_target == privacy_device;
    let dev_codec_modes = dev
        .as_ref()
        .and_then(|d| s.host_codec_modes.get(d.target()).copied());
    let codec_options = available_video_codecs(dev_codec_modes);
    let gamepad_modes = dev.as_ref().and_then(|d| s.host_gamepad_modes.get(d.target())).cloned().unwrap_or_default();
    let stgs = s.draft_settings.clone();
    let draft_display = s.draft_display.clone();
    let display_caps = resolve_display_capabilities(
        s.displays_for_settings_target(),
        draft_display.as_deref(),
        privacy_enabled,
        &stgs.resolution,
        stgs.frames_per_second,
        stgs.extras.display_scale_percent,
    );
    let loaded_displays_count = s.displays_for_settings_target().len();
    let streaming_selected = !use_global && dev.is_some() && s.is_streaming_selected_device();
    let can_reconfigure = !use_global && dev.is_some() && s.can_reconfigure_active_stream();
    let reconfiguring = s.pending_reconfigure.is_some();
    let selected_gamepad = if gamepad_modes.contains(&stgs.extras.host_gamepad.as_str()) { stgs.extras.host_gamepad.clone() } else { String::new() };
    let custom_port_enabled = s.custom_port_enabled;
    let custom_port_input = s.custom_port_input.clone();
    let custom_port_error = s.custom_port_error.clone();
    let current_theme = s.matte_theme;
    let transparent = s.transparent;
    let reduced = s.reduced_motion;
    let logs_txt = s.logs_text.clone();
    let logs_loading = s.logs_loading;
    let qos_probe_busy = s.qos_probe_busy;
    let qos_probe_text = s.qos_probe_text.clone();
    let diag_desc = s.diag_desc.clone();
    let diag_busy = s.diag_busy;
    let diag_res = s.diag_result.clone();
    let diag_confirm_open = s.diag_confirm_open;
    let diag_preview = s.diag_preview.clone();
    let upd_busy = s.update_busy;
    let upd_status = s.update_status.clone();
    let upd_is_error = s.update_status_is_error;
    let upd_rel = s.update_release.clone();
    let skill_export_busy = s.skill_export_busy;
    let prepared_update = s.prepared_update.clone();
    let host_installed = s.local_host.installed;
    let host_ready = s.local_host.ready;
    let host_enabled = s.local_host.enabled;
    let host_service_stopped = s.local_host.service_stopped;
    let host_svc_running = s.local_host.stream_service_running;
    let host_svc_state = s.local_host.stream_service_state.clone();
    let host_port_listening = s.local_host.stream_port_listening;
    let host_engine_issue = s.local_host.stream_engine_issue.clone();
    let host_daemon_connected = s.local_host.host_daemon_connected;
    let host_companion_listening = s.local_host.companion_listening;
    let host_has_physical_display = s.local_host.has_physical_display;
    let host_display_ready = s.local_host.display_ready;
    let host_vdd_installed = s.local_host.vdd_installed;
    let host_vdd_enabled = s.local_host.vdd_enabled;
    let host_vdd_status = s.local_host.vdd_status.clone();
    let host_error = s.local_host_error.clone();
    let client_error = s.error.clone();
    let host_port_display = if s.local_host.host_port == 0 {
        crate::devices::DEFAULT_PORT
    } else {
        s.local_host.host_port
    };
    let busy = s.busy;
    let host_busy = s.local_host_busy;
    let svc_not_installed = host_svc_state.as_deref() == Some("NotInstalled");
    let svc_running_port_down = host_svc_running && !host_port_listening;
    let vdd_disabled_installed = host_installed && host_vdd_installed && !host_vdd_enabled;
    // Having MttVDD installed-but-disabled is normal when Super Screen is off or the
    // user manually disabled the virtual display on a host with a physical monitor.
    // Flag it as a blocking self-check issue when no physical display is active.
    let vdd_blocking_issue = vdd_disabled_installed && !host_has_physical_display;
    let diag_has_issue = (host_installed && (!host_ready || !host_daemon_connected || vdd_blocking_issue))
        || !client_error.is_empty()
        || !host_error.is_empty();
    let diag_banner_cls = if diag_has_issue { "p-banner is-warning" } else { "p-banner is-success" };
    let diag_banner_icon = if diag_has_issue { IconKind::Shield } else { IconKind::CircleCheck };
    let diag_banner_text = if host_installed && svc_not_installed {
        "异常：未检测到 Windows 串流服务（可能未注册或更新中断），请重新运行安装包修复。".to_string()
    } else if host_installed && host_service_stopped {
        "异常：Windows 串流服务当前为「已停止」状态（常见于系统重启或版本更新后未自动拉起），请点击下方「一键启动服务」。".to_string()
    } else if host_installed && svc_running_port_down {
        if let Some(ref issue) = host_engine_issue {
            format!("异常：{issue}（串流服务运行中），请点击「重启串流服务」或在网络设置中更换端口。")
        } else {
            "异常：串流服务虽在运行，但串流引擎未监听本机端口（可能启动异常或端口被占用），请点击「重启串流服务」或查看被控端日志。".to_string()
        }
    } else if vdd_blocking_issue {
        "异常：未检测到可用物理显示器，且虚拟显示驱动当前未启用，无法采集桌面画面。请点击下方「启用/重建虚拟显示」，或查看被控端日志。".to_string()
    } else if host_installed && !host_display_ready {
        "异常：未检测到物理显示器且未安装虚拟屏幕驱动（MttVDD），无法采集桌面画面。".to_string()
    } else if host_installed && !host_ready {
        "异常：本机被控端串流服务未就绪，请重启服务或查看被控端日志。".to_string()
    } else if host_installed && !host_daemon_connected {
        "提示：串流服务已运行，但宿主守护进程未连接（伴随通道/托盘功能受限），可点击下方「启动宿主守护」。".to_string()
    } else if !host_error.is_empty() {
        format!("被控端状态异常：{host_error}")
    } else if !client_error.is_empty() {
        format!("最近连接异常：{client_error}")
    } else if host_ready {
        "自查正常：串流服务运行中，引擎端口监听正常，宿主守护已连接。".to_string()
    } else {
        "客户端状态正常；未检测到本机已安装被控端服务。".to_string()
    };
    let diag_installed_text = if host_installed { "已安装" } else { "未安装" };
    let diag_scm_text = if !host_installed {
        "不适用"
    } else {
        match host_svc_state.as_deref() {
            Some("Running") => "运行中",
            Some("Stopped") => "已停止",
            Some("StartPending") => "启动中",
            Some("StopPending") => "停止中",
            Some("NotInstalled") => "未注册",
            _ if host_svc_running => "运行中",
            _ => "状态未知",
        }
    };
    let diag_scm_tip = if !host_installed {
        String::new()
    } else if let Some(state) = host_svc_state.as_deref() {
        format!("服务名：PiuLinkRustStream · 系统状态：{state}")
    } else {
        "服务名：PiuLinkRustStream".to_string()
    };
    let (diag_port_text, diag_port_tip) = if !host_installed {
        ("不适用".to_string(), String::new())
    } else if host_port_listening {
        (
            "监听正常".to_string(),
            format!("监听地址：127.0.0.1:{host_port_display} · 引擎已核验"),
        )
    } else if let Some(ref issue) = host_engine_issue {
        (
            "监听异常".to_string(),
            format!("监听地址：127.0.0.1:{host_port_display} · {issue}"),
        )
    } else {
        (
            "未监听".to_string(),
            format!("监听地址：127.0.0.1:{host_port_display}"),
        )
    };
    let (diag_daemon_text, diag_daemon_tip) = if !host_installed {
        ("不适用".to_string(), String::new())
    } else if host_daemon_connected && host_companion_listening {
        (
            "已连接".to_string(),
            "宿主守护：PiuLink.Host · 伴随通道 48011 正常".to_string(),
        )
    } else if host_daemon_connected {
        (
            "已连接".to_string(),
            "宿主守护：PiuLink.Host · 伴随通道待机".to_string(),
        )
    } else {
        (
            "未运行".to_string(),
            "宿主守护：PiuLink.Host · 当前为直连回退模式".to_string(),
        )
    };
    let (diag_display_text, diag_display_tip) = if !host_installed {
        ("不适用".to_string(), String::new())
    } else if host_display_ready {
        (
            "就绪".to_string(),
            if host_has_physical_display {
                "已检测到物理显示器".to_string()
            } else {
                "已检测到可用虚拟显示器".to_string()
            },
        )
    } else {
        (
            "无可用屏幕".to_string(),
            "未检测到物理显示器，虚拟显示驱动也未启用".to_string(),
        )
    };
    let (diag_vdd_text, diag_vdd_tip) = if !host_installed {
        ("不适用".to_string(), String::new())
    } else if !host_vdd_installed {
        ("未安装".to_string(), String::new())
    } else if host_vdd_enabled {
        ("已启用".to_string(), format!("驱动详情：{host_vdd_status}"))
    } else {
        (
            "未启用".to_string(),
            format!("已安装，按需启用；若超级屏异常可点击下方「启用/重建虚拟显示」。驱动详情：{host_vdd_status}"),
        )
    };
    let diag_enabled_text = if host_enabled { "已开启" } else { "未开启" };
    let diag_scm_tone = if matches!(
        host_svc_state.as_deref(),
        Some("Running") | Some("StartPending") | Some("StopPending")
    ) || host_svc_running
    {
        "is-ok"
    } else if host_installed {
        "is-warn"
    } else {
        ""
    };
    let diag_items = [
        (
            "被控端安装",
            diag_installed_text.to_string(),
            String::new(),
            if host_installed { "is-ok" } else { "" },
        ),
        (
            "系统服务",
            diag_scm_text.to_string(),
            diag_scm_tip,
            diag_scm_tone,
        ),
        (
            "引擎端口",
            diag_port_text,
            diag_port_tip,
            if host_port_listening {
                "is-ok"
            } else if host_installed {
                "is-warn"
            } else {
                ""
            },
        ),
        (
            "宿主守护",
            diag_daemon_text,
            diag_daemon_tip,
            if host_daemon_connected {
                "is-ok"
            } else if host_installed {
                "is-warn"
            } else {
                ""
            },
        ),
        (
            "显示采集",
            diag_display_text,
            diag_display_tip,
            if host_display_ready {
                "is-ok"
            } else if host_installed {
                "is-warn"
            } else {
                ""
            },
        ),
        (
            "虚拟显示驱动",
            diag_vdd_text,
            diag_vdd_tip,
            if host_vdd_enabled { "is-ok" } else { "" },
        ),
        (
            "远程邀请",
            diag_enabled_text.to_string(),
            String::new(),
            if host_enabled { "is-ok" } else { "" },
        ),
    ];
    drop(s);

    let ver_label = settings::installed_version_label(&exe_path);
    let exe_upd = exe_path.clone();
    let exe_dl = exe_path.clone();

    rsx! {
        div { class: "p-modal-body",
                if matches!(tab, SettingsTab::Stream | SettingsTab::Input) {
                    div {
                        class: "v6-surface v6-target-bar",
                        div { class: "v6-target-copy",
                            strong { "正在设置哪台设备？" }
                            small { class: "p-note", "选「全局默认」会作用于所有未单独设置的设备；选具体设备则只影响那一台。" }
                        }
                        select {
                            class: "p-field v6-target-select",
                            "aria-label": "切换配置设备",
                            "data-act": "remote-settings-device-switcher",
                            value: "{switcher_val}",
                            onchange: move |e| {
                                let next = e.value();
                                if next == "__global__" {
                                    let mut st = state.write();
                                    st.settings_use_global_default = true;
                                    st.sync_draft_from_selected();
                                } else {
                                    {
                                        let mut st = state.write();
                                        st.settings_use_global_default = false;
                                        st.selected_id = next;
                                        st.sync_draft_from_selected();
                                    }
                                    spawn_probe_host_codecs(state);
                                }
                            },
                            option {
                                value: "__global__",
                                selected: switcher_val == "__global__",
                                "全局默认设置（新设备与未单独配置的设备）"
                            }
                            for item in all_devices.iter() {
                                {
                                    let t = item.target().to_owned();
                                    let label = if item.address.trim().is_empty() {
                                        item.name.clone()
                                    } else {
                                        format!("{} ({})", item.name, item.address)
                                    };
                                    rsx! {
                                        option {
                                            value: "{t}",
                                            selected: switcher_val == t,
                                            "{label}"
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                div {
                    key: if matches!(tab, SettingsTab::Stream | SettingsTab::Input) {
                        format!("settings-tab-{tab_gen}-{switcher_val}")
                    } else {
                        format!("settings-tab-{tab_gen}")
                    },
                    class: "pl-tab-panel",
                    match tab {
                    SettingsTab::Stream => rsx! { settings_client_stream::ClientStreamTab { state } },
                    SettingsTab::Input => rsx! { settings_client_stream::ClientInputTab { state } },
                SettingsTab::Appearance => rsx! {
                    div { class: "sec-list",
                        section { class: "sec-row",
                            div { class: "sec-meta",
                                h2 { "界面外观" }
                                p { "设置客户端浅色/深色主题、毛玻璃透明质感与界面动效偏好。" }
                            }
                            div { class: "sec-card",
                                div { class: "v6-card-pad",
                                    div { class: "p-theme-grid",
                                        for (theme_opt, label, thumb_cls) in [
                                            (settings::MatteTheme::Light, "浅色", "p-theme-thumb is-light"),
                                            (settings::MatteTheme::Dark, "深色", "p-theme-thumb is-dark"),
                                            (settings::MatteTheme::System, "跟随系统", "p-theme-thumb is-system"),
                                        ] {
                                            button {
                                                r#type: "button",
                                                class: if current_theme == theme_opt { "p-theme-card is-active pl-interactive" } else { "p-theme-card pl-interactive" },
                                                onclick: move |_| {
                                                    match settings::save_matte_theme(theme_opt) {
                                                        Ok(()) => {
                                                            state.write().matte_theme = theme_opt;
                                                        }
                                                        Err(err) => {
                                                            announce(state, err);
                                                        }
                                                    }
                                                },
                                                div { class: "{thumb_cls}",
                                                    div { class: "p-theme-mini-card" }
                                                    div { class: "p-theme-mini-card" }
                                                    if current_theme == theme_opt {
                                                        span { class: "p-theme-check", "✓" }
                                                    }
                                                }
                                                span { class: "p-theme-label", "{label}" }
                                            }
                                        }
                                    }
                                }
                                div { class: "v6-card-rows",
                                    label { class: "p-setting-row",
                                        span {
                                            "透明效果"
                                            small { "关闭后使用更实的雾面底色" }
                                        }
                                        input {
                                            class: "p-switch",
                                            r#type: "checkbox",
                                            checked: transparent,
                                            onchange: move |e| {
                                                let on = e.checked();
                                                state.write().transparent = on;
                                                if let Err(err) = settings::save_matte_transparent(on) {
                                                    state.write().transparent = !on;
                                                    announce(state, err);
                                                }
                                            },
                                        }
                                    }
                                    label { class: "p-setting-row",
                                        span {
                                            "减少动态效果"
                                            small { "减弱弹窗动画与过渡位移" }
                                        }
                                        input {
                                            class: "p-switch",
                                            r#type: "checkbox",
                                            checked: reduced,
                                            onchange: move |e| {
                                                let on = e.checked();
                                                state.write().reduced_motion = on;
                                                if let Err(err) = settings::save_matte_reduced_motion(on) {
                                                    state.write().reduced_motion = !on;
                                                    announce(state, err);
                                                }
                                            },
                                        }
                                    }
                                }
                            }
                        }
                        { settings_client_stream::render_client_ports_and_rendezvous(state) }
                    }
                },
                SettingsTab::Diagnostics => rsx! {
                    div { class: "sec-list",
                        section { class: "sec-row",
                            div { class: "sec-meta",
                                h2 { "设备自查" }
                                p { "先核对本机串流服务、端口与最近连接状态；如需深度排查再展开下方运行日志。" }
                            }
                            div { class: "sec-card",
                                div { class: "v6-card-pad",
                                    div { class: "{diag_banner_cls}",
                                        Icon { kind: diag_banner_icon, size: 16 }
                                        span { "{diag_banner_text}" }
                                    }
                                    div { class: "p-banner",
                                        Icon { kind: IconKind::Radar, size: 16 }
                                        span { strong { "运营商 UDP QoS 探测：" } "{qos_probe_text}" }
                                    }
                                    div { class: "p-diag-grid",
                                        for (diag_label, diag_value, diag_tip, diag_tone) in diag_items {
                                            div { class: "p-diag-item",
                                                span {
                                                    class: if diag_tip.is_empty() { "p-diag-label" } else { "p-diag-label is-tip" },
                                                    "data-tooltip": "{diag_tip}",
                                                    tabindex: if diag_tip.is_empty() { "-1" } else { "0" },
                                                    "{diag_label}"
                                                }
                                                span { class: "p-diag-value {diag_tone}", "{diag_value}" }
                                            }
                                        }
                                    }
                                    div { class: "p-inline-actions", style: "margin-top: 12px; flex-wrap: wrap;",
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-primary v6-sm",
                                            disabled: host_busy,
                                            onclick: move |_| {
                                                spawn_refresh_host_all(state);
                                                let (tx, gen) = {
                                                    let mut st = state.write();
                                                    st.logs_generation = st.logs_generation.wrapping_add(1);
                                                    st.logs_loading = true;
                                                    (st.tx.clone(), st.logs_generation)
                                                };
                                                std::thread::spawn(move || {
                                                    let _ = tx.send(UiEvent::LogsLoaded(gen, settings::load_logs()));
                                                });
                                            },
                                            "重新自查"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            disabled: qos_probe_busy,
                                            onclick: move |_| {
                                                {
                                                    let mut st = state.write();
                                                    st.qos_probe_busy = true;
                                                    st.qos_probe_text = "正在探测中（轻量 UDP 突发包检测，约 1.2 秒）…".to_string();
                                                }
                                                let tx = state.read().tx.clone();
                                                std::thread::spawn(move || {
                                                    let summary = settings::run_udp_qos_probe();
                                                    let _ = tx.send(UiEvent::QosProbeFinished(summary));
                                                });
                                            },
                                            if qos_probe_busy { "QoS 探测中…" } else { "QoS 探测" }
                                        }
                                        if host_installed && !host_ready && !svc_not_installed {
                                            if svc_running_port_down {
                                                button {
                                                    r#type: "button",
                                                    class: "p-btn p-primary v6-sm",
                                                    disabled: host_busy,
                                                    onclick: move |_| {
                                                        spawn_restart_host_engine(state, "已重启本机串流服务");
                                                    },
                                                    "重启串流服务"
                                                }
                                            } else {
                                                button {
                                                    r#type: "button",
                                                    class: "p-btn p-primary v6-sm",
                                                    disabled: host_busy,
                                                    onclick: move |_| {
                                                        spawn_host_action(state, "start", "已启动本机串流服务");
                                                    },
                                                    "一键启动服务"
                                                }
                                            }
                                        }
                                        if host_installed && !host_daemon_connected {
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-secondary v6-sm",
                                                disabled: host_busy,
                                                onclick: move |_| {
                                                    spawn_host_action(state, "startHostDaemon", "已尝试启动宿主守护进程");
                                                },
                                                "启动宿主守护"
                                            }
                                        }
                                        if vdd_disabled_installed {
                                            button {
                                                r#type: "button",
                                                class: if vdd_blocking_issue { "p-btn p-primary v6-sm" } else { "p-btn p-secondary v6-sm" },
                                                disabled: host_busy,
                                                onclick: move |_| {
                                                    spawn_host_action(state, "createVdd", "已尝试重建/启用虚拟显示驱动");
                                                },
                                                "启用/重建虚拟显示"
                                            }
                                        }
                                        if host_installed {
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-secondary v6-sm",
                                                disabled: host_busy,
                                                onclick: move |_| {
                                                    spawn_host_action(state, "openHostLogs", "已打开被控端日志目录");
                                                },
                                                "打开被控端日志"
                                            }
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            onclick: move |_| {
                                                let mut st = state.write();
                                                st.set_settings_scope(SettingsScope::Host);
                                                st.set_host_tab(HostSettingsTab::FilesService);
                                            },
                                            "前往服务管理"
                                        }
                                    }
                                }
                            }
                        }
                        section { class: "sec-row",
                            div { class: "sec-meta",
                                h2 { "客户端运行日志" }
                                p { "查看或复制最近一次串流与连接诊断记录，或一键导出诊断包。" }
                            }
                            div { class: "sec-card",
                                div { class: "v6-card-pad",
                                    div { class: "p-inline-actions", style: "margin-top: 0; margin-bottom: 12px; flex-wrap: wrap;",
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            disabled: logs_loading,
                                            onclick: move |_| {
                                                let (tx, gen) = {
                                                    let mut st = state.write();
                                                    st.logs_generation = st.logs_generation.wrapping_add(1);
                                                    st.logs_loading = true;
                                                    (st.tx.clone(), st.logs_generation)
                                                };
                                                std::thread::spawn(move || {
                                                    let res = std::panic::catch_unwind(settings::load_logs)
                                                        .unwrap_or_else(|_| Err("读取日志时发生内部错误。".into()));
                                                    let _ = tx.send(UiEvent::LogsLoaded(gen, res));
                                                });
                                            },
                                            "刷新日志"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-ghost v6-sm",
                                            onclick: move |_| {
                                                let (has_real, txt) = {
                                                    let st = state.read();
                                                    (st.logs_has_real_content, st.logs_text.clone())
                                                };
                                                if !has_real || txt.trim().is_empty() {
                                                    announce(state, "当前没有可复制的真实日志。");
                                                } else if copy_text(&txt) {
                                                    announce(state, "已复制日志");
                                                } else {
                                                    announce(state, "日志过大、包含空字符或剪贴板被占用，无法复制，请使用「打开日志目录」。");
                                                }
                                            },
                                            "复制日志"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-ghost v6-sm",
                                            onclick: move |_| match settings::log_directory() {
                                                Ok(dir) => {
                                                    if let Err(err) = std::fs::create_dir_all(&dir) {
                                                        announce(state, format!("无法创建日志目录：{err}"));
                                                    } else if let Err(err) = std::process::Command::new("explorer.exe").arg(&dir).spawn() {
                                                        announce(state, format!("无法打开日志目录：{err}"));
                                                    }
                                                }
                                                Err(e) => announce(state, e),
                                            },
                                            "打开日志目录"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-danger v6-sm",
                                            onclick: move |_| match settings::clear_logs() {
                                                Ok(()) => {
                                                    {
                                                        let mut st = state.write();
                                                        st.logs_generation = st.logs_generation.wrapping_add(1);
                                                        st.logs_loading = false;
                                                        st.logs_has_real_content = false;
                                                        st.logs_text = "日志已清空。".to_string();
                                                    }
                                                    announce(state, "日志已清空");
                                                }
                                                Err(e) => {
                                                    // Partial clear may have removed some files; invalidate stale reads
                                                    // and refresh from disk so deleted entries are never displayed again (B470-02).
                                                    let (tx, gen) = {
                                                        let mut st = state.write();
                                                        st.logs_generation = st.logs_generation.wrapping_add(1);
                                                        st.logs_loading = true;
                                                        (st.tx.clone(), st.logs_generation)
                                                    };
                                                    std::thread::spawn(move || {
                                                        let res = std::panic::catch_unwind(settings::load_logs)
                                                            .unwrap_or_else(|_| Err("读取日志时发生内部错误。".into()));
                                                        let _ = tx.send(UiEvent::LogsLoaded(gen, res));
                                                    });
                                                    announce(state, format!("部分日志未能清空：{e}"));
                                                }
                                            },
                                            "清空"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-tint v6-sm",
                                            disabled: skill_export_busy,
                                            onclick: move |_| trigger_export_skill(state),
                                            Icon { kind: IconKind::ArrowDownToLine, size: 15 }
                                            span { if skill_export_busy { "正在导出诊断包…" } else { "导出诊断包" } }
                                        }
                                    }
                                    pre { class: "p-log-box",
                                        if logs_loading {
                                            "正在读取日志…"
                                        } else if logs_txt.trim().is_empty() {
                                            "暂无运行日志，点击上方「刷新日志」加载最新记录。"
                                        } else {
                                            "{logs_txt}"
                                        }
                                    }
                                }
                            }
                        }
                        section { class: "sec-row",
                            div { class: "sec-meta",
                                h2 { "上传脱敏诊断摘要" }
                                p { "自动过滤 IP、路径与链接，预览核对后再决定是否上传。" }
                            }
                            div { class: "sec-card",
                                div { class: "v6-card-pad",
                                    label { class: "p-form-field", style: "margin-top: 0;", "问题描述（可选，自动过滤 IP、路径与链接）" }
                                    input {
                                        class: "p-field",
                                        style: "width: 100%; margin-top: 8px;",
                                        placeholder: "例如：切换分辨率后连接超时",
                                        initial_value: "{diag_desc}",
                                        oninput: move |e| {
                                            let mut st = state.write();
                                            st.diag_desc = e.value();
                                            st.diag_confirm_open = false;
                                            st.diag_preview.clear();
                                        },
                                    }
                                    if !diag_confirm_open {
                                        div { class: "p-inline-actions", style: "margin-top: 12px;",
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-primary v6-sm",
                                                disabled: diag_busy,
                                                onclick: move |_| {
                                                    let (desc, exe, tx) = {
                                                        let mut st = state.write();
                                                        if st.diag_busy {
                                                            return;
                                                        }
                                                        st.diag_busy = true;
                                                        (st.diag_desc.clone(), st.exe_path.clone(), st.tx.clone())
                                                    };
                                                    std::thread::spawn(move || {
                                                        let res = settings::preview_diagnostics_json(&exe, &desc);
                                                        let _ = tx.send(UiEvent::DiagnosticsPreviewReady(desc, res));
                                                    });
                                                },
                                                Icon { kind: IconKind::Upload, size: 15 }
                                                span { if diag_busy { "正在生成预览…" } else { "上传诊断日志" } }
                                            }
                                        }
                                    } else {
                                        div { class: "p-banner", style: "margin-top: 10px;",
                                            Icon { kind: IconKind::Shield, size: 16 }
                                            span { "请核对下面的报告。报告包含应用版本、系统信息、诊断事件和你填写的描述。请确认描述中没有私人信息。" }
                                        }
                                        pre { class: "p-log-box", style: "margin-top: 10px;", "{diag_preview}" }
                                        div { class: "p-inline-actions", style: "margin-top: 12px;",
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-secondary v6-sm",
                                                disabled: diag_busy,
                                                onclick: move |_| {
                                                    let mut st = state.write();
                                                    st.diag_confirm_open = false;
                                                    st.diag_preview.clear();
                                                },
                                                "取消"
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-primary v6-sm",
                                                disabled: diag_busy,
                                                onclick: move |_| {
                                                    let (preview, tx, active) = {
                                                        let mut st = state.write();
                                                        if !st.diag_confirm_open || st.diag_busy {
                                                            return;
                                                        }
                                                        st.diag_confirm_open = false;
                                                        st.diag_busy = true;
                                                        let active = st.active_stream_dest.as_ref().map(|dest| dest.target.clone());
                                                        (std::mem::take(&mut st.diag_preview), st.tx.clone(), active)
                                                    };
                                                    std::thread::spawn(move || {
                                                        let res = settings::upload_diagnostics(&preview, active.as_deref());
                                                        let _ = tx.send(UiEvent::DiagnosticsUploaded(res));
                                                    });
                                                },
                                                Icon { kind: IconKind::Upload, size: 15 }
                                                span { "允许并上传" }
                                            }
                                        }
                                    }
                                    if !diag_res.is_empty() {
                                        div {
                                            class: "p-inline-actions",
                                            style: "margin-top: 10px; align-items: center; gap: 10px; flex-wrap: wrap;",
                                            p { class: "p-note", style: "margin: 0; user-select: text;", "{diag_res}" }
                                            if let Some(receipt) = diag_res
                                                .split_once("回执编号：")
                                                .map(|(_, r)| r.trim().to_owned())
                                                .filter(|r| !r.is_empty())
                                            {
                                                button {
                                                    r#type: "button",
                                                    class: "p-btn v6-sm",
                                                    onclick: move |_| {
                                                        if super::actions::copy_text(&receipt) {
                                                            super::actions::announce(
                                                                state,
                                                                format!("已复制回执编号：{receipt}"),
                                                            );
                                                        } else {
                                                            super::actions::announce(
                                                                state,
                                                                "复制失败，请手动选中复制",
                                                            );
                                                        }
                                                    },
                                                    Icon { kind: IconKind::Copy, size: 14 }
                                                    span { "复制回执编号" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                SettingsTab::Updates => rsx! {
                    div { class: "sec-list",
                        section { class: "sec-row",
                            div { class: "sec-meta",
                                h2 { "版本与增量更新" }
                                p { "控制端与被控端整包统一分发，自动复用本地已有组件进行增量更新下载。" }
                            }
                            div { class: "sec-card",
                                div { class: "v6-card-pad",
                                    div { class: "p-banner",
                                        span { class: "p-dot online" }
                                        span { "当前 PiuLink 版本：{ver_label}（控制端与被控端整包统一更新）" }
                                    }
                                    if !upd_status.is_empty() {
                                        div {
                                            class: if upd_is_error { "p-banner p-error" } else { "p-banner is-success" },
                                            style: "margin-top: 10px;",
                                            Icon {
                                                kind: if upd_is_error { IconKind::CircleAlert } else { IconKind::CircleCheck },
                                                size: 16,
                                            }
                                            span { "{upd_status}" }
                                        }
                                    }
                                    div { class: "p-inline-actions", style: "margin-top: 14px; flex-wrap: wrap;",
                                        if let Some(installer) = prepared_update.clone() {
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-primary v6-sm",
                                                disabled: upd_busy,
                                                onclick: move |_| {
                                                    let installer = installer.clone();
                                                    let tx = state.read().tx.clone();
                                                    state.write().update_busy = true;
                                                    state.write().update_status = "正在重新校验安装包…".into();
                                                    std::thread::spawn(move || {
                                                        let _sta = UrlShellSta(unsafe {
                                                            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
                                                        });
                                                        let _ = tx.send(UiEvent::UpdateOpened(installer.open_verified()));
                                                    });
                                                },
                                                "立即安装"
                                            }
                                        }
                                        button {
                                            r#type: "button",
                                            class: if prepared_update.is_some() { "p-btn p-secondary v6-sm" } else { "p-btn p-primary v6-sm" },
                                            disabled: upd_busy,
                                            onclick: move |_| {
                                                {
                                                    let mut st = state.write();
                                                    st.update_busy = true;
                                                    st.update_status_is_error = false;
                                                    st.update_status = "正在检查更新…".to_string();
                                                }
                                                let exe = exe_upd.clone();
                                                let tx = state.read().tx.clone();
                                                std::thread::spawn(move || {
                                                    let cancel = AtomicBool::new(false);
                                                    let res = settings::check_for_update(&exe, &cancel);
                                                    let _ = tx.send(UiEvent::UpdateChecked(res));
                                                });
                                            },
                                            if upd_busy { "检查中…" } else { "检查更新" }
                                        }
                                        if let Some(rel) = upd_rel {
                                            if prepared_update.is_none() {
                                                button {
                                                    r#type: "button",
                                                    class: "p-btn p-tint v6-sm",
                                                    disabled: upd_busy,
                                                    onclick: move |_| {
                                                        {
                                                            let mut st = state.write();
                                                            st.update_busy = true;
                                                            st.update_status = "正在下载并校验增量更新，请稍候…".to_string();
                                                        }
                                                        let exe = exe_dl.clone();
                                                        let rel_c = rel.clone();
                                                        let tx = state.read().tx.clone();
                                                        std::thread::spawn(move || {
                                                            let cancel = AtomicBool::new(false);
                                                            let res = settings::prepare_update(&exe, &rel_c, &cancel).map(|prep| {
                                                                let msg = format!(
                                                                    "更新包已校验就绪（复用 {:.1} MB / 下载 {:.1} MB），点击「立即安装」开始升级。",
                                                                    prep.reused as f64 / 1_048_576.0,
                                                                    prep.downloaded as f64 / 1_048_576.0,
                                                                );
                                                                (msg, prep)
                                                            });
                                                            let _ = tx.send(UiEvent::UpdatePrepared(res));
                                                        });
                                                    },
                                                    "下载增量更新"
                                                }
                                            }
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            onclick: move |_| open_external_url(URL_OFFICIAL_DOWNLOAD),
                                            "前往官网下载"
                                        }
                                    }
                                }
                            }
                        }
                        section { class: "sec-row",
                            div { class: "sec-meta",
                                h2 { "开源社区与关于" }
                                p { "获取源码、反馈问题、加入玩家交流群或关注作者主页。" }
                            }
                            div { class: "sec-card",
                                CommunitySections {}
                                div { class: "v6-card-pad",
                                    div { class: "p-about-hero",
                                        span { class: "p-note", style: "margin-top: 0;", "PiuLink v{ver_label} · 开源免费远程桌面与游戏串流" }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            onclick: move |_| { state.write().navigate_to_modal(ModalKind::About); },
                                            "关于 PiuLink"
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                SettingsTab::Community => rsx! {
                    div { class: "sec-list",
                        section { class: "sec-row",
                            div { class: "sec-meta",
                                h2 { "开源社区与关于" }
                                p { "获取源码、反馈问题、加入玩家交流群或关注作者主页。" }
                            }
                            div { class: "sec-card",
                                CommunitySections {}
                                div { class: "v6-card-pad",
                                    div { class: "p-about-hero",
                                        span { class: "p-note", style: "margin-top: 0;", "PiuLink v{ver_label} · 开源免费远程桌面与游戏串流" }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary v6-sm",
                                            onclick: move |_| { state.write().navigate_to_modal(ModalKind::About); },
                                            "关于 PiuLink"
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                }
                }
        }
        if matches!(tab, SettingsTab::Stream | SettingsTab::Input) {
            div { class: "p-modal-foot v6-sticky-foot",
                span { class: "v6-foot-note",
                    Icon { kind: IconKind::CircleCheck, size: 14 }
                    if streaming_selected || reconfiguring {
                        "修改已自动保存，点「应用并重连」让当前串流立即生效"
                    } else {
                        "修改会自动保存，下次连接时生效"
                    }
                }
                if streaming_selected || reconfiguring {
                    button {
                        r#type: "button",
                        class: "p-btn p-primary",
                        disabled: !can_reconfigure,
                        onclick: move |_| {
                            apply_active_stream_reconfigure(state);
                        },
                        if reconfiguring { "正在应用并重连…" } else { "应用并重连" }
                    }
                } else {
                    button {
                        r#type: "button",
                        class: "p-btn p-primary",
                        disabled: busy,
                        onclick: move |_| {
                            let (stgs_save, disp_save) = {
                                let st = state.read();
                                (st.draft_settings.clone(), st.draft_display.clone())
                            };
                            if !dev_id.is_empty() {
                                spawn_action(
                                    state,
                                    Action::Configure(dev_id.clone(), stgs_save, disp_save),
                                    "正在保存串流设置…",
                                );
                            } else {
                                let mut defaults = stgs_save;
                                defaults.extras.host_gamepad.clear();
                                defaults.extras.microphone_backend.clear();
                                match crate::devices::save_default_stream_settings(&defaults) {
                                    Ok(()) => announce(state, "默认串流设置已保存"),
                                    Err(err) => announce(state, format!("保存失败：{err}")),
                                }
                            }
                        },
                        "保存并应用"
                    }
                }
            }
        }
    }
}
