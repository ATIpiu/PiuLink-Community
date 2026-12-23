use dioxus::prelude::*;
use std::sync::atomic::AtomicBool;
use zeroize::Zeroize;

use crate::matte_icons::{Icon, IconKind};
use crate::settings::{self};

use super::actions::*;
use super::settings_client::*;
use super::settings_host::*;
use super::state::*;
use super::types::*;


#[component]
pub(super) fn DeviceArt() -> Element {
    let inner_svg = r#"<svg width="34" height="44" viewBox="0 0 34 44" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M11 10C14.3 7.2 19.7 7.2 23 10" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M13.5 14C15.5 12.2 18.5 12.2 20.5 14" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><rect x="11" y="18" width="12" height="19" rx="4" stroke="currentColor" stroke-width="1.8"/><circle cx="17" cy="24" r="2" fill="currentColor"/><path d="M15 31H19" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>"#;
    rsx! {
        div { class: "p-device-art", "aria-hidden": "true",
            div { class: "p-display-object",
                div { class: "p-glass-screen", dangerous_inner_html: "{inner_svg}" }
                div { class: "p-glass-neck" }
                div { class: "p-glass-foot" }
            }
        }
    }
}

pub(super) fn super_screen_topology_svg(vdd_enabled: bool) -> String {
    let vdd_stroke = if vdd_enabled { "#8EC5D0" } else { "rgba(142, 197, 208, 0.42)" };
    let vdd_glow = if vdd_enabled { "rgba(142, 197, 208, 0.24)" } else { "rgba(142, 197, 208, 0.08)" };
    let phys_label = if vdd_enabled { "实体屏已自动熄灭" } else { "物理屏保持输出" };
    let phys_zzz = if vdd_enabled { "zZ" } else { "ON" };
    format!(
        r##"<svg viewBox="0 0 340 164" fill="none" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="超级屏与实体屏双屏拓扑">
  <defs>
    <linearGradient id="vddFill" x1="16" y1="36" x2="176" y2="132" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="{vdd_glow}"/>
      <stop offset="100%" stop-color="rgba(22, 42, 52, 0.48)"/>
    </linearGradient>
    <filter id="vddShadow" x="0" y="20" width="210" height="140" filterUnits="userSpaceOnUse">
      <feDropShadow dx="0" dy="0" stdDeviation="7" flood-color="{vdd_stroke}" flood-opacity="0.32"/>
    </filter>
  </defs>
  <!-- Connecting topology curves -->
  <path d="M104 38 V26 Q104 20 110 20 H164" stroke="rgba(142, 197, 208, 0.35)" stroke-width="1.3" stroke-dasharray="3 3"/>
  <path d="M138 148 H232 Q238 148 238 142 V124" stroke="rgba(142, 197, 208, 0.28)" stroke-width="1.3"/>
  <!-- Back physical monitor (dimmed / sleeping) -->
  <rect x="166" y="18" width="146" height="92" rx="10" fill="rgba(18, 28, 36, 0.72)" stroke="rgba(255, 255, 255, 0.18)" stroke-width="1.4"/>
  <rect x="174" y="26" width="130" height="76" rx="6" fill="rgba(14, 21, 27, 0.78)" stroke="rgba(255, 255, 255, 0.08)" stroke-width="1"/>
  <rect x="230" y="110" width="18" height="16" rx="2" fill="rgba(141, 161, 176, 0.26)"/>
  <rect x="210" y="126" width="58" height="6" rx="3" fill="rgba(141, 161, 176, 0.32)"/>
  <text x="239" y="57" text-anchor="middle" fill="#8DA1B0" font-size="14" font-weight="600" font-family="Inter, Segoe UI, sans-serif">{phys_zzz}</text>
  <text x="239" y="79" text-anchor="middle" fill="#8DA1B0" font-size="11" font-family="PingFang SC, Microsoft YaHei, sans-serif">{phys_label}</text>
  <!-- Front virtual super-screen monitor (glacier glow) -->
  <g filter="url(#vddShadow)">
    <rect x="22" y="38" width="166" height="102" rx="12" fill="url(#vddFill)" stroke="{vdd_stroke}" stroke-width="2"/>
  </g>
  <rect x="32" y="48" width="146" height="82" rx="7" fill="rgba(14, 26, 34, 0.52)" stroke="rgba(142, 197, 208, 0.28)" stroke-width="1"/>
  <rect x="40" y="56" width="54" height="32" rx="4" fill="rgba(142, 197, 208, 0.12)" stroke="rgba(142, 197, 208, 0.22)" stroke-width="0.9"/>
  <rect x="100" y="56" width="70" height="32" rx="4" fill="rgba(142, 197, 208, 0.10)" stroke="rgba(142, 197, 208, 0.20)" stroke-width="0.9"/>
  <rect x="40" y="94" width="130" height="28" rx="4" fill="rgba(142, 197, 208, 0.08)" stroke="rgba(142, 197, 208, 0.16)" stroke-width="0.9"/>
  <rect x="42" y="75" width="126" height="26" rx="6" fill="rgba(14, 21, 27, 0.84)" stroke="{vdd_stroke}" stroke-width="1"/>
  <text x="105" y="92" text-anchor="middle" fill="#F1F5F9" font-size="11" font-weight="600" font-family="PingFang SC, Microsoft YaHei, sans-serif">超级屏 · 独立虚拟桌面</text>
  <rect x="95" y="140" width="20" height="14" rx="2" fill="rgba(142, 197, 208, 0.42)"/>
  <rect x="74" y="154" width="62" height="6" rx="3" fill="rgba(142, 197, 208, 0.56)"/>
</svg>"##
    )
}

#[component]
pub(super) fn InWindowSettingsCockpit(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let scope = s.settings_scope;
    let client_tab = s.settings_tab;
    let host_tab = s.host_tab;
    let view_gen = s.view_transition_gen;
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let local_host_err = s.local_host_error.clone();
    let public_rev = s.public_toggle_rev;
    let selected_dev_name = s.selected_device().map(|d| d.name.clone());
    drop(s);

    let is_remote_role = scope == SettingsScope::Client
        && matches!(client_tab, SettingsTab::Stream | SettingsTab::Input);
    let is_host_role = scope == SettingsScope::Host;
    let is_general_role = scope == SettingsScope::Client && !is_remote_role;
    let ver_label = settings::installed_version_label(&exe_path);

    let machine_name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "ATIPiu-Host".to_string());
    let port_now = if host.host_port == 0 {
        crate::devices::DEFAULT_PORT
    } else {
        host.host_port
    };
    let primary_ip = host
        .addresses
        .first()
        .cloned()
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let service_on = host.enabled || host.link.is_some();
    let link_text = host.link.as_ref().map(|l| (**l).clone());

    let exe_copy = exe_path.clone();
    let exe_qr = exe_path.clone();
    let exe_toggle = exe_path;

    rsx! {
        div { id: "p-home-content",
            div {
                key: "cockpit-{view_gen}",
                class: "p-cockpit-shell pl-page-forward",

                // V6.6 Unified 3-Scope Role Switcher (控制远端 | 本机被控 | 通用与诊断) + Crisp Sub-tabs
                div { class: "v6-set-top",
                    div { class: "v6-set-nav",
                        nav {
                            class: "v6-roleseg",
                            role: "tablist",
                            "aria-label": "设置角色",
                            button {
                                r#type: "button",
                                role: "tab",
                                "aria-selected": if is_remote_role { "true" } else { "false" },
                                class: if is_remote_role { "is-on" } else { "" },
                                "data-act": "cockpit-scope-client",
                                onclick: move |_| {
                                    {
                                        let mut st = state.write();
                                        st.settings_menu_open = false;
                                        st.sync_draft_if_clean_or_device_changed();
                                        st.set_settings_scope(SettingsScope::Client);
                                        if !matches!(st.settings_tab, SettingsTab::Stream | SettingsTab::Input) {
                                            st.set_settings_tab(SettingsTab::Stream);
                                        }
                                    }
                                    spawn_probe_host_codecs(state);
                                },
                                "控制远端"
                            }
                            button {
                                r#type: "button",
                                role: "tab",
                                "aria-selected": if is_host_role { "true" } else { "false" },
                                class: if is_host_role { "is-on" } else { "" },
                                "data-act": "cockpit-scope-host",
                                onclick: move |_| {
                                    {
                                        let mut st = state.write();
                                        st.settings_menu_open = false;
                                        st.set_settings_scope(SettingsScope::Host);
                                        st.auth_devices_error.clear();
                                        st.host_pwd_error.clear();
                                        st.host_port_error.clear();
                                    }
                                    spawn_load_authorized_devices(state);
                                    spawn_load_host_languages(state);
                                },
                                "本机被控"
                            }
                            button {
                                r#type: "button",
                                role: "tab",
                                "aria-selected": if is_general_role { "true" } else { "false" },
                                class: if is_general_role { "is-on" } else { "" },
                                "data-act": "cockpit-scope-general",
                                onclick: move |_| {
                                    {
                                        let mut st = state.write();
                                        st.settings_menu_open = false;
                                        st.set_settings_scope(SettingsScope::Client);
                                        if matches!(st.settings_tab, SettingsTab::Stream | SettingsTab::Input) {
                                            st.set_settings_tab(SettingsTab::Appearance);
                                        }
                                    }
                                    spawn_load_host_languages(state);
                                },
                                "通用与诊断"
                            }
                        }
                        span { class: "v6-rule", "aria-hidden": "true" }
                        nav { class: "v6-subtabs", "aria-label": "设置子项",
                            if is_remote_role {
                                button {
                                    r#type: "button",
                                    "data-act": "client-tab-stream",
                                    class: if client_tab == SettingsTab::Stream { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_settings_tab(SettingsTab::Stream); },
                                    "画面与声音"
                                }
                                button {
                                    r#type: "button",
                                    "data-act": "client-tab-input",
                                    class: if client_tab == SettingsTab::Input { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_settings_tab(SettingsTab::Input); },
                                    "输入与外设"
                                }
                            } else if is_host_role {
                                button {
                                    r#type: "button",
                                    "data-act": "host-tab-security",
                                    class: if host_tab == HostSettingsTab::Security { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_host_tab(HostSettingsTab::Security); },
                                    "安全与访问"
                                }
                                button {
                                    r#type: "button",
                                    "data-act": "host-tab-video",
                                    class: if host_tab == HostSettingsTab::VideoEncoder { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_host_tab(HostSettingsTab::VideoEncoder); },
                                    "编码与采集"
                                }
                                button {
                                    r#type: "button",
                                    "data-act": "host-tab-display",
                                    class: if host_tab == HostSettingsTab::DisplayRuntime { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_host_tab(HostSettingsTab::DisplayRuntime); },
                                    "屏幕与声音"
                                }
                                button {
                                    r#type: "button",
                                    "data-act": "host-tab-network",
                                    class: if host_tab == HostSettingsTab::Network { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_host_tab(HostSettingsTab::Network); },
                                    "网络与传输"
                                }
                                button {
                                    r#type: "button",
                                    "data-act": "host-tab-files",
                                    class: if host_tab == HostSettingsTab::FilesService { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_host_tab(HostSettingsTab::FilesService); },
                                    "文件与服务"
                                }
                            } else {
                                button {
                                    r#type: "button",
                                    "data-act": "general-tab-appearance",
                                    class: if client_tab == SettingsTab::Appearance { "is-on" } else { "" },
                                    onclick: move |_| {
                                        state.write().set_settings_tab(SettingsTab::Appearance);
                                        spawn_load_host_languages(state);
                                    },
                                    "外观与服务"
                                }
                                button {
                                    r#type: "button",
                                    "data-act": "general-tab-diagnostics",
                                    class: if client_tab == SettingsTab::Diagnostics { "is-on" } else { "" },
                                    onclick: move |_| {
                                        {
                                            let mut st = state.write();
                                            st.set_settings_tab(SettingsTab::Diagnostics);
                                            st.logs_loading = true;
                                        }
                                        let tx = state.read().tx.clone();
                                        std::thread::spawn(move || {
                                            let _ = tx.send(UiEvent::LogsLoaded(settings::load_logs()));
                                        });
                                    },
                                    "日志与诊断"
                                }
                                button {
                                    r#type: "button",
                                    "data-act": "general-tab-updates",
                                    class: if matches!(client_tab, SettingsTab::Updates | SettingsTab::Community) { "is-on" } else { "" },
                                    onclick: move |_| { state.write().set_settings_tab(SettingsTab::Updates); },
                                    "更新与社区"
                                }
                            }
                        }
                    }
                    div { class: "v6-quiet-state",
                        if is_remote_role {
                            span {
                                if let Some(ref name) = selected_dev_name {
                                    "配置范围：{name}"
                                } else {
                                    "配置范围：全局默认"
                                }
                            }
                        } else if is_host_role {
                            span { class: if host.ready { "p-dot online" } else { "p-dot" } }
                            span {
                                if host.ready {
                                    "{machine_name} · 被控服务就绪"
                                } else {
                                    "{machine_name} · 服务待机"
                                }
                            }
                        } else {
                            span { "PiuLink v{ver_label}" }
                        }
                    }
                }

                if scope == SettingsScope::Client {
                    section {
                        class: "p-cockpit-client-card",
                        "aria-label": "客户端偏好",
                        { render_client_settings_only(state) }
                    }
                } else {
                // Region 1: Single Top Status Glass Bar
                section { class: "p-host-status-bar", "aria-label": "本机被控状态",
                    div { class: "p-host-status-left",
                        span {
                            class: if host.ready { "p-host-orb" } else { "p-host-orb is-offline" },
                            span { class: if host.ready { "p-host-orb-dot pl-status-dot-live" } else { "p-host-orb-dot" } }
                        }
                        strong { class: "p-host-machine-name", "{machine_name}" }
                        span {
                            class: if host.ready { "p-status-pill-ok" } else { "p-status-pill-ok is-offline" },
                            span { class: if host.ready { "p-dot online" } else { "p-dot" } }
                            if host.ready {
                                span { "被控服务运行中 · {primary_ip}:{port_now}" }
                            } else if !host.installed {
                                span { "未检测到本机被控组件 · :{port_now}" }
                            } else if host.stream_service_state.as_deref() == Some("NotInstalled") {
                                span { "系统服务 PiuLinkRustStream 未注册 · :{port_now}" }
                            } else if host.service_stopped {
                                span { "串流服务已停止 (PiuLinkRustStream) · :{port_now}" }
                            } else if host.stream_service_running && !host.stream_port_listening {
                                if let Some(ref issue) = host.stream_engine_issue {
                                    span { "{issue}" }
                                } else {
                                    span { "服务运行中但引擎未监听 :{port_now}" }
                                }
                            } else if !host.display_ready {
                                span { "未就绪（无物理屏且未装虚拟屏幕） · :{port_now}" }
                            } else {
                                span { "正在启动被控服务 · :{port_now}" }
                            }
                        }
                    }
                    div { class: "p-host-status-right",
                        if !host.ready && host.installed && !host.display_ready && !host.vdd_installed {
                            button {
                                r#type: "button",
                                class: "p-host-pill-primary",
                                "data-act": "bento-install-vdd",
                                disabled: busy,
                                onclick: move |_| {
                                    spawn_host_action(state, "wingetVdd", "虚拟屏驱动安装完成");
                                },
                                Icon { kind: IconKind::Monitor, size: 14 }
                                span { "一键安装 VDD" }
                            }
                        } else if !host.ready && host.installed && host.display_ready && host.stream_service_state.as_deref() != Some("NotInstalled") {
                            if host.stream_service_running && !host.stream_port_listening {
                                button {
                                    r#type: "button",
                                    class: "p-host-pill-primary",
                                    "data-act": "bento-restart-service",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_restart_host_engine(state, "已重启本机串流服务");
                                    },
                                    Icon { kind: IconKind::RefreshCw, size: 14 }
                                    span { "重启服务" }
                                }
                            } else {
                                button {
                                    r#type: "button",
                                    class: "p-host-pill-primary",
                                    "data-act": "bento-start-service",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_host_action(state, "start", "已启动被控服务");
                                    },
                                    Icon { kind: IconKind::Power, size: 14 }
                                    span { "启动服务" }
                                }
                            }
                        }
                        button {
                            r#type: "button",
                            class: "p-host-pill-primary",
                            "data-act": "bento-copy-invite",
                            disabled: busy,
                            onclick: move |_| {
                                if let Some(link) = link_text.clone() {
                                    if copy_text(&link) {
                                        state.write().invite_copied = true;
                                        announce(state, "已复制本机邀请链接");
                                    } else {
                                        announce(state, "复制失败，请重试");
                                    }
                                } else {
                                    let exe = exe_copy.clone();
                                    run_with_ready_host_password(state, exe.clone(), false, move |mut state| {
                                        state.write().local_host_busy = true;
                                        let tx = state.read().tx.clone();
                                        std::thread::spawn(move || {
                                            let stop = AtomicBool::new(false);
                                            let result = settings::enable_local_invite(&exe, &stop);
                                            let copied = result
                                                .as_ref()
                                                .ok()
                                                .and_then(|summary| summary.link.as_deref())
                                                .map(|l| copy_text(l))
                                                .unwrap_or(false);
                                            let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                result,
                                                notice: if copied {
                                                    "已开启并复制邀请链接"
                                                } else {
                                                    "已开启邀请，但复制剪贴板失败，请手动复制"
                                                },
                                            });
                                        });
                                    });
                                }
                            },
                            Icon { kind: IconKind::Copy, size: 14 }
                            span { "复制邀请" }
                        }
                        button {
                            r#type: "button",
                            class: "p-host-pill-glass",
                            "data-act": "bento-qr",
                            onclick: move |_| {
                                let (should_enable, needs_start) = {
                                    let mut st = state.write();
                                    st.invite_copied = false;
                                    st.navigate_to_modal(ModalKind::HostInviteQr);
                                    let auto_enable = st.local_host.ready
                                        && st.local_host.has_password
                                        && st.local_host.link.is_none()
                                        && !st.local_host_busy;
                                    let needs_start = !st.local_host.ready
                                        && st.local_host.installed
                                        && st.local_host.link.is_none()
                                        && !st.local_host_busy;
                                    if auto_enable {
                                        st.local_host_busy = true;
                                    }
                                    (auto_enable, needs_start)
                                };
                                if should_enable {
                                    let exe = exe_qr.clone();
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::enable_local_invite(&exe, &stop);
                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                            result,
                                            notice: "已开启并生成邀请二维码",
                                        });
                                    });
                                } else if needs_start {
                                    let exe = exe_qr.clone();
                                    run_with_ready_host_password(state, exe.clone(), false, move |mut state| {
                                        let need_enable = {
                                            let mut st = state.write();
                                            let need = st.local_host.link.is_none() && !st.local_host_busy;
                                            if need {
                                                st.local_host_busy = true;
                                            }
                                            need
                                        };
                                        if need_enable {
                                            let tx = state.read().tx.clone();
                                            std::thread::spawn(move || {
                                                let stop = AtomicBool::new(false);
                                                let result = settings::enable_local_invite(&exe, &stop);
                                                let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                    result,
                                                    notice: "已开启并生成邀请二维码",
                                                });
                                            });
                                        }
                                    });
                                }
                            },
                            Icon { kind: IconKind::QrCode, size: 14 }
                            span { "二维码" }
                        }
                        label { class: "p-host-service-toggle",
                            for _k in [format!("bento-svc-{}-{}", public_rev, service_on)] {
                                {
                                    let exe_toggle = exe_toggle.clone();
                                    rsx! {
                                        input {
                                            key: "{_k}",
                                            class: "p-switch",
                                            r#type: "checkbox",
                                            "data-act": "bento-service-toggle",
                                            "aria-label": "服务开启",
                                            disabled: busy || !host.installed,
                                            checked: service_on,
                                            onchange: move |e| {
                                                let turn_on = e.checked();
                                                let exe = exe_toggle.clone();
                                                if turn_on {
                                                    run_with_ready_host_password(state, exe.clone(), false, move |mut state| {
                                                        {
                                                            let mut st = state.write();
                                                            st.local_host_prev_enabled = Some(st.local_host.enabled);
                                                            st.local_host.enabled = true;
                                                            st.local_host_busy = true;
                                                            st.invite_copied = false;
                                                        }
                                                        let tx = state.read().tx.clone();
                                                        std::thread::spawn(move || {
                                                            let stop = AtomicBool::new(false);
                                                            let result = settings::enable_local_invite(&exe, &stop);
                                                            let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                                result,
                                                                notice: "已开启被控服务与邀请",
                                                            });
                                                        });
                                                    });
                                                } else {
                                                    {
                                                        let mut st = state.write();
                                                        st.local_host_prev_enabled = Some(st.local_host.enabled);
                                                        st.local_host.enabled = false;
                                                        st.local_host_busy = true;
                                                        st.invite_copied = false;
                                                    }
                                                    let tx = state.read().tx.clone();
                                                    std::thread::spawn(move || {
                                                        let stop = AtomicBool::new(false);
                                                        let result = settings::disable_local_invite(&exe, &stop);
                                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                            result,
                                                            notice: "已暂停本机邀请服务",
                                                        });
                                                    });
                                                }
                                            },
                                        }
                                    }
                                }
                            }
                            span { "服务开启" }
                        }
                    }
                }

                // Single Error Banner
                if !local_host_err.is_empty() {
                    {
                        let err_for_upload = local_host_err.clone();
                        rsx! {
                            div { class: "p-banner p-error", role: "alert",
                                Icon { kind: IconKind::CircleAlert, size: 15 }
                                span { "{local_host_err}" }
                                button {
                                    r#type: "button",
                                    class: "p-text-button",
                                    onclick: move |_| open_diagnostics_upload(state, err_for_upload.clone()),
                                    Icon { kind: IconKind::Upload, size: 13 }
                                    span { "上传日志" }
                                }
                            }
                        }
                    }
                }

                // Clean 5-Tab Host & Stream Engine Settings directly below the top status strip
                { render_host_settings_body(state) }
                }
            }
        }
    }
}

pub(super) fn render_host_overview_bento(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let local_host_busy = s.local_host_busy;
    let auth_devices = s.auth_devices.clone();
    let auth_loading = s.auth_devices_loading;
    let auth_err = s.auth_devices_error.clone();
    let encoder_mode = {
        let enc = s.host_engine_cfg.encoder.trim();
        if enc.is_empty() {
            "auto".to_string()
        } else {
            enc.to_string()
        }
    };
    let host_output_name = s.host_engine_cfg.output_name.clone();
    let displays = s.displays_for_selected().to_vec();
    let stream_audio_on = s.host_engine_cfg.stream_audio;
    let upd_busy = s.update_busy;
    let upd_status = s.update_status.clone();
    let upd_is_error = s.update_status_is_error;
    let public_rev = s.public_toggle_rev;
    let tx = s.tx.clone();
    drop(s);

    let ver_label = settings::installed_version_label(&exe_path);
    let topology_svg = super_screen_topology_svg(host.vdd_enabled);
    let exe_p2p = exe_path.clone();
    let exe_upd = exe_path;
    let tx_p2p = tx;

    let display_options: Vec<(String, String)> = {
        let mut opts = vec![(String::new(), "自动选择默认显示器".to_string())];
        for d in &displays {
            let res = match (d.width, d.height) {
                (Some(w), Some(h)) => format!("{} · {w}×{h}", d.name),
                _ => d.name.clone(),
            };
            opts.push((d.device_id.clone(), res));
        }
        opts
    };

    rsx! {
        div { class: "p-bento-grid p-bento-span-2",
            // Left Tall Card (48%): 显示与超级屏
            section { class: "p-bento-card p-bento-display", "aria-label": "显示与超级屏",
                div { class: "p-bento-card-head",
                    Icon { kind: IconKind::Monitor, size: 16 }
                    span { "显示与超级屏" }
                }
                div { class: "p-super-topology", dangerous_inner_html: "{topology_svg}" }
                div { class: "p-bento-toggle-pair",
                    label { class: "p-bento-toggle-item",
                        title: "串流时优先切至虚拟屏并临时屏蔽物理显示器输出",
                        span { "超级屏隔离" }
                        for _k in [format!("bento-vdd-{}-{}", public_rev, host.exclusive_display)] {
                            input {
                                key: "{_k}",
                                class: "p-switch",
                                r#type: "checkbox",
                                "data-act": "bento-vdd-isolation",
                                "aria-label": "超级屏隔离",
                                disabled: local_host_busy,
                                checked: host.exclusive_display,
                                onchange: move |e| {
                                    let on = e.checked();
                                    state.write().local_host.exclusive_display = on;
                                    spawn_host_pref(state, "exclusiveDisplay", on, "已更新超级屏隔离策略");
                                },
                            }
                        }
                    }
                    span { class: "p-bento-vdiv", "aria-hidden": "true" }
                    label { class: "p-bento-toggle-item",
                        span { "静态 10Hz 降载" }
                        for _k in [format!("bento-10hz-{}-{}", public_rev, host.static_low_hz)] {
                            input {
                                key: "{_k}",
                                class: "p-switch",
                                r#type: "checkbox",
                                "data-act": "bento-static-10hz",
                                "aria-label": "静态 10Hz 降载",
                                disabled: local_host_busy,
                                checked: host.static_low_hz,
                                onchange: move |e| {
                                    let on = e.checked();
                                    state.write().local_host.static_low_hz = on;
                                    spawn_host_pref(state, "staticLowHz", on, "已更新静态 10Hz 降载策略");
                                },
                            }
                        }
                    }
                }
                div { class: "p-bento-control-row",
                    span { "默认显示器" }
                    select {
                        class: "p-bento-select",
                        "data-act": "bento-default-display",
                        "aria-label": "默认显示器",
                        value: "{host_output_name}",
                        onchange: move |e| {
                            let val = e.value();
                            let prev = {
                                let mut st = state.write();
                                let prev = st.host_engine_cfg.output_name.clone();
                                st.host_engine_cfg.output_name = val;
                                prev
                            };
                            let cfg = state.read().host_engine_cfg.clone();
                            match settings::save_host_engine_config(&cfg) {
                                Ok(()) => {
                                    state.write().host_engine_error.clear();
                                    announce(state, "已保存被控端默认显示器（重启串流引擎后生效）");
                                }
                                Err(err) => {
                                    let mut st = state.write();
                                    st.host_engine_cfg.output_name = prev;
                                    st.host_engine_error = err.clone();
                                    drop(st);
                                    announce(state, err);
                                }
                            }
                        },
                        for (id, label) in display_options.iter() {
                            option { value: "{id}", selected: host_output_name == *id, "{label}" }
                        }
                    }
                }
                div { class: "p-bento-control-row",
                    span { "硬件编码" }
                    div { class: "p-bento-seg", role: "group", "aria-label": "硬件编码",
                        for (code, label) in [("auto", "自动"), ("nvenc", "NVENC"), ("quicksync", "QSV"), ("amdvce", "AMF"), ("software", "软件")] {
                            button {
                                r#type: "button",
                                class: if encoder_mode == code { "p-bento-seg-btn is-active" } else { "p-bento-seg-btn" },
                                "data-act": "bento-encoder-{code}",
                                onclick: move |_| {
                                    let next_enc = if code == "auto" { String::new() } else { code.to_string() };
                                    let (prev_mode, prev_enc) = {
                                        let mut st = state.write();
                                        let prev_mode = st.host_encoder_mode.clone();
                                        let prev_enc = st.host_engine_cfg.encoder.clone();
                                        st.host_encoder_mode = code.to_string();
                                        st.host_engine_cfg.encoder = next_enc;
                                        (prev_mode, prev_enc)
                                    };
                                    let cfg = state.read().host_engine_cfg.clone();
                                    match settings::save_host_engine_config(&cfg) {
                                        Ok(()) => {
                                            state.write().host_engine_error.clear();
                                            announce(state, format!("已保存编码器：{label}（重启串流引擎后生效）"));
                                        }
                                        Err(err) => {
                                            let mut st = state.write();
                                            st.host_encoder_mode = prev_mode;
                                            st.host_engine_cfg.encoder = prev_enc;
                                            st.host_engine_error = err.clone();
                                            drop(st);
                                            announce(state, err);
                                        }
                                    }
                                },
                                "{label}"
                            }
                        }
                    }
                }
            }

            // Right Column (52%): Security + Audio/Network/Engine
            div { class: "p-bento-col",
                // Right Top Card: 安全与已配对设备 (single authoritative scrollable list)
                section { class: "p-bento-card p-bento-security", "aria-label": "安全与已配对设备",
                    div { class: "p-bento-card-head",
                        Icon { kind: IconKind::Shield, size: 16 }
                        span { "安全与已配对设备 ({auth_devices.len()})" }
                    }
                    if !auth_err.is_empty() {
                        p { class: "p-form-error", style: "margin: 0 0 8px;", "{auth_err}" }
                    }
                    div { class: "p-bento-device-list", style: "max-height: 220px; overflow-y: auto;",
                        if host.active_stream_count > 0 && host.active_stream_fingerprints.is_empty() {
                            div { class: "p-bento-device-row", style: "justify-content: space-between; align-items: center;",
                                div { class: "p-bento-device-info",
                                    span { class: "p-dot online" }
                                    span { class: "p-bento-device-state", "当前有 {host.active_stream_count} 路活动串流（未上报设备指纹）" }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-bento-mini-btn",
                                    "data-act": "bento-disconnect-global-stream",
                                    disabled: auth_loading,
                                    onclick: move |_| {
                                        spawn_host_action(state, "disconnectStream", "已断开当前远端连接");
                                    },
                                    "断开"
                                }
                            }
                        }
                        if auth_loading && auth_devices.is_empty() {
                            p { class: "p-note", style: "margin: 0;", "正在读取已配对设备…" }
                        } else if auth_devices.is_empty() {
                            if host.installed && host.service_stopped && !host.ready {
                                p { class: "p-note", style: "margin: 0;", "被控服务已停止 · 请先点击上方「启动服务」" }
                            } else {
                                p { class: "p-note", style: "margin: 0;", "暂无已配对设备 · 扫码或输入连接密码配对后显示" }
                            }
                        } else {
                            for dev in auth_devices.iter().cloned() {
                                {
                                    let fp_trust = dev.fingerprint.clone();
                                    let fp_act = dev.fingerprint.clone();
                                    let trusted = dev.trusted;
                                    let is_online = dev.trusted
                                        && host
                                            .active_stream_fingerprints
                                            .iter()
                                            .any(|fp| fp.eq_ignore_ascii_case(&dev.fingerprint));
                                    let status_label = if is_online {
                                        "在线"
                                    } else if dev.trusted {
                                        "自动信任"
                                    } else {
                                        "需确认"
                                    };
                                    let btn_label = if is_online { "断开" } else { "移除" };
                                    let show_trust_prompt = !trusted
                                        && state.read().trust_pwd_target_fp.as_deref() == Some(dev.fingerprint.as_str());
                                    let fp_confirm = dev.fingerprint.clone();
                                    let trust_pwd_val = if show_trust_prompt {
                                        state.read().host_action_pwd_input.clone()
                                    } else {
                                        String::new()
                                    };
                                    rsx! {
                                        div { class: "p-bento-device-row", style: "flex-wrap: wrap;",
                                            div { class: "p-bento-device-info",
                                                Icon { kind: IconKind::Monitor, size: 15 }
                                                strong { "{dev.name}" }
                                                span { class: "p-bento-device-state", "· {status_label}" }
                                                span { class: if is_online || dev.trusted { "p-dot online" } else { "p-dot" } }
                                            }
                                            div { style: "display: inline-flex; align-items: center; gap: 6px;",
                                                button {
                                                    r#type: "button",
                                                    class: "p-bento-mini-btn",
                                                    "data-act": "bento-device-trust",
                                                    disabled: auth_loading,
                                                    onclick: move |_| {
                                                        if !trusted {
                                                            let exe = state.read().exe_path.clone();
                                                            let fp = fp_trust.clone();
                                                            run_with_ready_host_password(state, exe, true, move |mut state| {
                                                                let mut st = state.write();
                                                                if st.trust_pwd_target_fp.as_deref() == Some(fp.as_str()) {
                                                                    st.trust_pwd_target_fp = None;
                                                                    st.host_action_pwd_input.zeroize();
                                                                } else {
                                                                    st.trust_pwd_target_fp = Some(fp);
                                                                    st.host_action_pwd_input.zeroize();
                                                                    st.auth_devices_error.clear();
                                                                }
                                                            });
                                                            return;
                                                        }
                                                        spawn_change_authorized_device(
                                                            state,
                                                            fp_trust.clone(),
                                                            "revokeDeviceTrust",
                                                            None,
                                                            "已取消自动信任",
                                                        );
                                                    },
                                                    if trusted { "取消信任" } else if show_trust_prompt { "收起" } else { "设为信任" }
                                                }
                                                button {
                                                    r#type: "button",
                                                    class: if is_online { "p-bento-mini-btn" } else { "p-bento-mini-btn is-danger" },
                                                    "data-act": "bento-device-action",
                                                    disabled: auth_loading,
                                                    onclick: move |_| {
                                                        if is_online {
                                                            spawn_host_action(state, "disconnectStream", "已断开当前远端连接");
                                                        } else {
                                                            spawn_change_authorized_device(
                                                                state,
                                                                fp_act.clone(),
                                                                "removeDevice",
                                                                None,
                                                                "已移除该设备授权",
                                                            );
                                                        }
                                                    },
                                                    "{btn_label}"
                                                }
                                            }
                                            if show_trust_prompt {
                                                div { style: "display: flex; width: 100%; gap: 6px; margin-top: 8px; align-items: center;",
                                                    input {
                                                        class: "p-field",
                                                        style: "flex: 1; min-width: 140px; height: 32px; font-size: 12px;",
                                                        r#type: "password",
                                                        placeholder: "输入本机访问密码以确认永久信任",
                                                        value: "{trust_pwd_val}",
                                                        oninput: move |e| {
                                                            let mut st = state.write();
                                                            st.host_action_pwd_input = e.value();
                                                            st.auth_devices_error.clear();
                                                        },
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "p-btn p-primary",
                                                        style: "height: 32px; padding: 0 12px; font-size: 12px;",
                                                        disabled: auth_loading,
                                                        onclick: move |_| {
                                                            let pwd = effective_host_action_password(&state.read());
                                                            if pwd.is_empty() {
                                                                state.write().auth_devices_error = "请输入本机访问密码以确认永久信任。".to_string();
                                                                return;
                                                            }
                                                            {
                                                                let mut st = state.write();
                                                                st.trust_pwd_target_fp = None;
                                                                st.host_action_pwd_input.zeroize();
                                                            }
                                                            spawn_change_authorized_device(
                                                                state,
                                                                fp_confirm.clone(),
                                                                "trustDevice",
                                                                Some(pwd),
                                                                "已设为自动信任",
                                                            );
                                                        },
                                                        "确认信任"
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        class: "p-btn p-secondary",
                                                        style: "height: 32px; padding: 0 10px; font-size: 12px;",
                                                        onclick: move |_| {
                                                            let mut st = state.write();
                                                            st.trust_pwd_target_fp = None;
                                                            st.host_action_pwd_input.zeroize();
                                                            st.auth_devices_error.clear();
                                                        },
                                                        "取消"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "p-bento-sec-footer",
                        div { class: "p-bento-pwd-group",
                            span {
                                if host.has_password { "访问密码 · ••••••••" } else { "访问密码 · 未设置" }
                            }
                            button {
                                r#type: "button",
                                class: "p-bento-mini-btn",
                                "data-act": "bento-edit-password",
                                onclick: move |_| {
                                    let mut st = state.write();
                                    st.host_pwd_error.clear();
                                    st.host_pwd_confirm_disconnect =
                                        st.local_host.active_stream_count > 0;
                                    st.navigate_to_modal(ModalKind::HostPassword);
                                },
                                "修改"
                            }
                        }
                        label { class: "p-bento-inline-switch",
                            span { "允许锁屏自动解锁" }
                            for _k in [format!("bento-unlock-{}-{}", public_rev, host.auto_unlock_enabled)] {
                                input {
                                    key: "{_k}",
                                    class: "p-switch",
                                    r#type: "checkbox",
                                    "data-act": "bento-lock-wake",
                                    "aria-label": "允许锁屏自动解锁",
                                    disabled: local_host_busy,
                                    checked: host.auto_unlock_enabled,
                                    onchange: move |e| {
                                        let on = e.checked();
                                        state.write().local_host.auto_unlock_enabled = on;
                                        spawn_host_pref(state, "autoUnlockEnabled", on, "已更新锁屏自动解锁设置");
                                    },
                                }
                            }
                        }
                    }
                }

                // Right Bottom Card: 音频、网络与驱动引擎
                section { class: "p-bento-card p-bento-engine", "aria-label": "音频、网络与驱动引擎",
                    div { class: "p-bento-card-head",
                        Icon { kind: IconKind::Volume2, size: 16 }
                        span { "音频、网络与驱动引擎" }
                    }
                    div { class: "p-bento-control-row", style: "padding-top: 2px;",
                        span { "系统音频串流" }
                        select {
                            class: "p-bento-select",
                            "data-act": "bento-audio-route",
                            "aria-label": "系统音频串流",
                            value: if stream_audio_on { "on" } else { "off" },
                            onchange: move |e| {
                                let on = e.value() == "on";
                                let prev = {
                                    let mut st = state.write();
                                    let prev = st.host_engine_cfg.stream_audio;
                                    st.host_engine_cfg.stream_audio = on;
                                    prev
                                };
                                let cfg = state.read().host_engine_cfg.clone();
                                match settings::save_host_engine_config(&cfg) {
                                    Ok(()) => {
                                        state.write().host_engine_error.clear();
                                        announce(state, "已保存被控端音频串流设置（重启串流引擎后生效）");
                                    }
                                    Err(err) => {
                                        let mut st = state.write();
                                        st.host_engine_cfg.stream_audio = prev;
                                        st.host_engine_error = err.clone();
                                        drop(st);
                                        announce(state, err);
                                    }
                                }
                            },
                            option { value: "on", selected: stream_audio_on, "开启系统声音" }
                            option { value: "off", selected: !stream_audio_on, "关闭系统声音" }
                        }
                    }
                    div { class: "p-bento-control-row",
                        span { "虚拟手柄" }
                        {
                            let (vigem_dot_cls, vigem_label) = match host.vigembus_installed {
                                Some(true) => ("p-dot online", "ViGEm 已安装"),
                                Some(false) => ("p-dot warning", "ViGEm 未安装"),
                                None if !host.installed => ("p-dot", "未检测到服务"),
                                None if !host.ready => ("p-dot", "服务未就绪"),
                                None => ("p-dot", "ViGEm 状态未知（点击刷新）"),
                            };
                            rsx! {
                                button {
                                    r#type: "button",
                                    class: "p-vigem-pill",
                                    "data-act": "bento-vigem-status",
                                    title: "点击重新探测 ViGEmBus 驱动状态",
                                    onclick: move |_| {
                                        spawn_refresh_host_all(state);
                                        announce(state, "正在刷新被控端与驱动状态…");
                                    },
                                    span { class: "{vigem_dot_cls}" }
                                    span { "{vigem_label}" }
                                }
                            }
                        }
                    }
                    div { class: "p-bento-engine-footer",
                        label { class: "p-bento-inline-switch",
                            span { "P2P 直连穿透" }
                            for _k in [format!("bento-p2p-{}-{}", public_rev, host.public_enabled)] {
                                {
                                    let exe_p2p = exe_p2p.clone();
                                    let tx_p2p = tx_p2p.clone();
                                    rsx! {
                                        input {
                                            key: "{_k}",
                                            class: "p-switch",
                                            r#type: "checkbox",
                                            "data-act": "bento-p2p",
                                            "aria-label": "P2P 直连穿透",
                                            disabled: local_host_busy,
                                            checked: host.public_enabled,
                                            onchange: move |e| {
                                                let desired = e.checked();
                                                let exe = exe_p2p.clone();
                                                let tx = tx_p2p.clone();
                                                if desired {
                                                    run_with_ready_host_password(state, exe.clone(), false, move |mut state| {
                                                        let pwd = effective_host_action_password(&state.read());
                                                        {
                                                            let mut st = state.write();
                                                            st.local_host.public_enabled = true;
                                                            st.local_host_busy = true;
                                                        }
                                                        std::thread::spawn(move || {
                                                            let stop = AtomicBool::new(false);
                                                            let result = settings::set_local_public(
                                                                &exe,
                                                                true,
                                                                if pwd.is_empty() { None } else { Some(&pwd) },
                                                                &stop,
                                                            );
                                                            let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                                                kind: HostUpdateKind::Public,
                                                                result,
                                                                notice: "已开启 P2P 直连穿透",
                                                                clear_passwords: false,
                                                            });
                                                        });
                                                    });
                                                } else {
                                                    let pwd = effective_host_action_password(&state.read());
                                                    {
                                                        let mut st = state.write();
                                                        st.local_host.public_enabled = false;
                                                        st.local_host_busy = true;
                                                    }
                                                    std::thread::spawn(move || {
                                                        let stop = AtomicBool::new(false);
                                                        let result = settings::set_local_public(
                                                            &exe,
                                                            false,
                                                            if pwd.is_empty() { None } else { Some(&pwd) },
                                                            &stop,
                                                        );
                                                        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                                            kind: HostUpdateKind::Public,
                                                            result,
                                                            notice: "已关闭 P2P 直连穿透",
                                                            clear_passwords: false,
                                                        });
                                                    });
                                                }
                                            },
                                        }
                                    }
                                }
                            }
                        }
                        label { class: "p-bento-inline-switch",
                            span { "开机自启" }
                            for _k in [format!("bento-autostart-{}-{}", public_rev, host.auto_start)] {
                                input {
                                    key: "{_k}",
                                    class: "p-switch",
                                    r#type: "checkbox",
                                    "data-act": "bento-autostart",
                                    "aria-label": "开机自启",
                                    disabled: local_host_busy,
                                    checked: host.auto_start,
                                    onchange: move |e| {
                                        let on = e.checked();
                                        state.write().local_host.auto_start = on;
                                        spawn_host_pref(state, "autoStart", on, "已更新开机自启设置");
                                    },
                                }
                            }
                        }
                        div { class: "p-bento-ver-group",
                            span { "整包 v{ver_label}" }
                            button {
                                r#type: "button",
                                class: "p-bento-mini-btn",
                                "data-act": "bento-check-update",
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
                                    announce(state, "正在检查整包更新…");
                                },
                                if upd_busy { "检查中…" } else { "检查更新" }
                            }
                            button {
                                r#type: "button",
                                class: "p-bento-mini-btn",
                                "data-act": "bento-client-prefs",
                                onclick: move |_| {
                                    {
                                        let mut st = state.write();
                                        st.sync_draft_if_clean_or_device_changed();
                                        st.set_settings_scope(SettingsScope::Client);
                                        st.set_settings_tab(SettingsTab::Appearance);
                                        st.navigate_to_modal(ModalKind::Settings);
                                    }
                                    spawn_probe_host_codecs(state);
                                },
                                "客户端偏好"
                            }
                        }
                    }
                    if !upd_status.is_empty() {
                        p {
                            class: if upd_is_error { "p-form-error" } else { "p-note" },
                            style: "margin-top: 8px;",
                            "{upd_status}"
                        }
                    }
                }
            }
        }
    }
}
