use dioxus::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::commands::{Action, Device};
use crate::devices::routes::{self};
use crate::matte_icons::{Icon, IconKind};
use crate::settings::{self};
use crate::ssh::{self, Store as SshStore};

use super::actions::*;
use super::host_overview::*;
use super::settings_host::*;
use super::state::*;
use super::types::*;
use super::window::*;


#[component]
pub(super) fn HomeContent(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let active = s.selected_device().cloned();
    let others: Vec<Device> = active
        .as_ref()
        .map(|d| {
            s.devices
                .iter()
                .filter(|x| x.target() != d.target())
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let connecting = s.connecting;
    let streaming_ready = s.is_streaming_selected_device() && s.is_active_stream_ready();
    let busy = s.busy;
    let progress = s.progress;
    let connection_text = s.connection_text.clone();
    let error = s.error.clone();
    drop(s);

    let progress_pct = active.as_ref().map(|_| (progress * 100.0).round() as i32).unwrap_or(0);
    let progress_style = format!("transform: scaleX({progress});");
    let total_devices = usize::from(active.is_some()) + others.len();
    let shell_class = if total_devices <= 3 {
        "p-home-shell is-few-devices"
    } else {
        "p-home-shell is-many-devices"
    };
    let others_grid_class = if others.len() > 6 {
        "p-device-grid is-compact"
    } else {
        "p-device-grid"
    };

    rsx! {
        div { id: "p-home-content",
            div { class: "{shell_class}",
                div { class: "v6-title-row",
                    h1 { "我的设备" }
                    if active.is_some() {
                        div { class: "v6-title-actions",
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                "data-act": "discover",
                                onclick: move |_| {
                                    let mut st = state.write();
                                    st.discovered.clear();
                                    st.navigate_to_modal(ModalKind::Discovered);
                                    drop(st);
                                    spawn_action(state, Action::Discover, "正在搜索附近电脑…");
                                },
                                Icon { kind: IconKind::Radar, size: 15 }
                                span { "发现附近" }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-primary",
                                "data-act": "new",
                                onclick: move |_| {
                                    let mut st = state.write();
                                    st.new_addr_error.clear();
                                    st.menu_open = false;
                                    st.navigate_to_modal(ModalKind::NewConnection);
                                },
                                Icon { kind: IconKind::Plus, size: 15 }
                                span { "新建连接" }
                            }
                        }
                    }
                }
                div { class: "p-home-top",
                    div { class: "v6-leftpane",
                        if let Some(d) = active {
                        {
                            let target = d.target().to_owned();
                            let target_menu = target.clone();
                            let dev_name_menu = d.name.clone();
                            let connect_label = if connecting {
                                if connection_text.is_empty() {
                                    "正在连接…".to_string()
                                } else {
                                    connection_text.clone()
                                }
                            } else if streaming_ready {
                                "串流中（选其他主机可多开）".to_string()
                            } else if !error.is_empty() {
                                "重新连接".to_string()
                            } else {
                                "连接桌面".to_string()
                            };
                            rsx! {
                                section { class: "p-hero-card",
                                    button {
                                        r#type: "button",
                                        id: "p-feature-menu",
                                        class: "p-icon-button p-hero-more",
                                        disabled: busy && !connecting,
                                        title: String::from(if busy && !connecting { "当前有其他操作正在进行，请稍候" } else { "更多操作" }),
                                        "aria-label": "{dev_name_menu}的更多操作",
                                        onclick: move |e| {
                                            e.stop_propagation();
                                            let coords = e.data().client_coordinates();
                                            open_device_menu(state, target_menu.clone(), coords.x, coords.y);
                                        },
                                        Icon { kind: IconKind::Ellipsis, size: 18 }
                                    }
                                    div { class: "p-hero",
                                        div { class: "p-hero-text",
                                            div { class: "p-eyebrow",
                                                span { "最近使用" }
                                            }
                                            h1 { "{d.name}" }
                                            div { class: "p-hero-status",
                                                span { class: if !error.is_empty() { "p-dot warning" } else { "p-dot online" } }
                                                span {
                                                    if !error.is_empty() {
                                                        "连接异常 · 可重试"
                                                    } else if connecting {
                                                        "正在建立加密连接"
                                                    } else {
                                                        "在线 · 已配对"
                                                    }
                                                }
                                            }
                                            if connecting {
                                                p { class: "p-connect-status",
                                                    if streaming_ready {
                                                        "串流已连接，可在「设置」中调整画质并应用重连"
                                                    } else {
                                                        "正在通过加密通道启动 PiuLink 串流，可随时取消"
                                                    }
                                                }
                                            }
                                            div { class: "p-connect-row",
                                                button {
                                                    r#type: "button",
                                                    id: "p-connect-main",
                                                    class: "p-btn p-primary p-connect-button pl-interactive",
                                                    disabled: busy,
                                                    title: String::from(if busy { "当前有连接或操作正在进行" } else { "开始桌面串流" }),
                                                    onclick: move |_| {
                                                        start_stream(state, target.clone(), "Desktop".to_string(), None, None);
                                                    },
                                                    Icon {
                                                        kind: if connecting {
                                                            IconKind::LoaderCircle
                                                        } else if !error.is_empty() {
                                                            IconKind::RotateCw
                                                        } else {
                                                            IconKind::ArrowUpRight
                                                        },
                                                        size: 17,
                                                        class: if connecting { "p-spinner".to_string() } else { String::new() },
                                                    }
                                                    span { "{connect_label}" }
                                                }
                                                if connecting || busy {
                                                    button {
                                                        r#type: "button",
                                                        class: "p-btn p-ghost p-cancel",
                                                        onclick: move |_| {
                                                            state.write().cancel_active_work();
                                                            announce(state, if streaming_ready { "正在断开当前串流" } else { "已取消当前操作" });
                                                        },
                                                        if streaming_ready { "断开串流" } else { "取消" }
                                                    }
                                                }
                                            }
                                            div {
                                                class: if connecting { "p-progress is-active" } else { "p-progress" },
                                                role: "progressbar",
                                                "aria-valuemin": "0",
                                                "aria-valuemax": "100",
                                                "aria-valuenow": "{progress_pct}",
                                                span { style: "{progress_style}" }
                                            }
                                            if !error.is_empty() {
                                                {
                                                    let err_for_upload = error.clone();
                                                    rsx! {
                                                        div { class: "p-banner p-error", role: "alert",
                                                            Icon { kind: IconKind::CircleAlert, size: 16 }
                                                            span { "{error}" }
                                                            if let Some(pid) = d.id.as_deref().and_then(|v| v.parse::<Uuid>().ok()) {
                                                                button {
                                                                    r#type: "button",
                                                                    class: "p-text-button",
                                                                    onclick: move |_| {
                                                                        if let Ok(entries) = routes::connection_history(Some(pid)) {
                                                                            let mut st = state.write();
                                                                            st.history_entries = entries;
                                                                            st.navigate_to_modal(ModalKind::HistoryRoutes {
                                                                                profile_filter: Some(pid),
                                                                                retry_reason: None,
                                                                            });
                                                                        }
                                                                    },
                                                                    "历史线路"
                                                                }
                                                            }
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
                                        }
                                        DeviceArt {}
                                    }
                                }
                            }
                        }
                    } else {
                        div { class: "p-empty",
                            DeviceArt {}
                            span { class: "p-eyebrow", "控制端 · 从这里开始" }
                            h1 { "连接第一台电脑" }
                            p { class: "p-note", "输入 IP 或邀请链接、导入二维码图片，或扫描局域网中的 PiuLink 主机。" }
                            div { class: "p-inline-actions", style: "justify-content: center; margin-top: 4px;",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    onclick: move |_| {
                                        let mut st = state.write();
                                        st.new_addr_error.clear();
                                        st.navigate_to_modal(ModalKind::NewConnection);
                                    },
                                    Icon { kind: IconKind::Plus, size: 16 }
                                    span { "新建连接" }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
                                    onclick: move |_| {
                                        let mut st = state.write();
                                        st.discovered.clear();
                                        st.navigate_to_modal(ModalKind::Discovered);
                                        drop(st);
                                        spawn_action(state, Action::Discover, "正在搜索附近电脑…");
                                    },
                                    Icon { kind: IconKind::Radar, size: 16 }
                                    span { "发现附近电脑" }
                                }
                            }
                        }
                    }

                        if !others.is_empty() {
                            section { class: "p-devices-section",
                                div { class: "p-section-head",
                                    span {
                                        "其他设备"
                                        span { class: "v6-count", "{others.len()}" }
                                    }
                                }
                                div { class: "{others_grid_class}",
                                    for item in others {
                                        DeviceRow {
                                            state,
                                            target: item.target().to_owned(),
                                            name: item.name.clone(),
                                        }
                                    }
                                }
                            }
                        }
                    }

                    HomeHostCard { state }
                }
            }
        }
    }
}

#[component]
pub(super) fn HomeHostCard(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let err = s.local_host_error.clone();
    let copied = s.invite_copied;
    let public_rev = s.public_toggle_rev;
    drop(s);

    let exe_toggle = exe_path.clone();
    let exe_rotate = exe_path.clone();
    let exe_approve = exe_path.clone();
    let exe_reject = exe_path;
    let invite_on = host.enabled || host.link.is_some();
    let link_text = host.link.as_ref().map(|l| (**l).clone());
    let inline_qr_svg = link_text.as_deref().and_then(|l| qr_svg_markup_sized(l, 168));
    let header_sub = if !host.installed {
        "未检测到本机被控组件。"
    } else if host.link.is_some() {
        "邀请已开启，可随时查看或刷新。"
    } else if host.enabled {
        "正在生成二维码与邀请链接…"
    } else {
        "开启邀请，分享二维码或链接。"
    };

    rsx! {
        aside { class: "p-host-home-card", "aria-label": "接收连接",
            div {
                div { class: "p-host-home-head",
                    h2 { "接收连接" }
                    small { class: "p-host-sub", "{header_sub}" }
                }

                if let (Some(aid), Some(alabel)) = (host.approval_id, host.approval_label.clone()) {
                    div { class: "p-banner", style: "margin: 10px 0 0;",
                        Icon { kind: IconKind::Shield, size: 16 }
                        span { strong { "连接请求：{alabel}" } }
                        button {
                            r#type: "button",
                            class: "p-btn p-ghost",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "拒绝此设备连接本机" }),
                            onclick: move |_| {
                                state.write().local_host_busy = true;
                                let exe = exe_reject.clone();
                                let tx = state.read().tx.clone();
                                std::thread::spawn(move || {
                                    let stop = AtomicBool::new(false);
                                    let result = settings::reject_local_request(&exe, aid, &stop);
                                    let _ = tx.send(UiEvent::LocalInviteUpdated {
                                        result,
                                        notice: "已拒绝该设备连接本机",
                                    });
                                });
                            },
                            "拒绝"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "仅允许此设备本次连接本机" }),
                            onclick: move |_| {
                                state.write().local_host_busy = true;
                                let exe = exe_approve.clone();
                                let tx = state.read().tx.clone();
                                std::thread::spawn(move || {
                                    let stop = AtomicBool::new(false);
                                    let result = settings::approve_local_request(&exe, aid, &stop);
                                    let _ = tx.send(UiEvent::LocalInviteUpdated {
                                        result,
                                        notice: "已允许该设备本次连接",
                                    });
                                });
                            },
                            "允许本次"
                        }
                    }
                }

                if !err.is_empty() {
                    p { class: "p-form-error", style: "margin-top: 8px;", "{err}" }
                }

                div { class: "p-host-toggle-row",
                    strong { "开启邀请" }
                    for _k in [format!("home-inv-{}-{}-{}", host.enabled, busy, public_rev)] {
                        {
                            let exe_t = exe_toggle.clone();
                            rsx! {
                                input {
                                    key: "{_k}",
                                    class: "p-switch",
                                    r#type: "checkbox",
                                    "aria-label": "开启邀请",
                                    disabled: busy || !host.installed,
                                    title: String::from(if !host.installed { "请先安装本机 Host 服务" } else if busy { "当前有其他操作正在进行" } else { "切换远程邀请开关" }),
                                    checked: host.enabled,
                                    onchange: move |e| {
                                        let turn_on = e.checked();
                                        let exe = exe_t.clone();
                                        if turn_on {
                                            run_with_ready_host_password(state, exe.clone(), false, move |mut state| {
                                                {
                                                    let mut st = state.write();
                                                    st.local_host_busy = true;
                                                    st.invite_copied = false;
                                                }
                                                let tx = state.read().tx.clone();
                                                std::thread::spawn(move || {
                                                    let stop = AtomicBool::new(false);
                                                    let result = settings::enable_local_invite(&exe, &stop);
                                                    let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                        result,
                                                        notice: "已开启并生成邀请二维码",
                                                    });
                                                });
                                            });
                                        } else {
                                            {
                                                let mut st = state.write();
                                                st.local_host_busy = true;
                                                st.invite_copied = false;
                                            }
                                            let tx = state.read().tx.clone();
                                            std::thread::spawn(move || {
                                                let stop = AtomicBool::new(false);
                                                let result = settings::disable_local_invite(&exe, &stop);
                                                let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                    result,
                                                    notice: "已关闭本机邀请链接",
                                                });
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
                if host.active_stream_count > 0 {
                    div {
                        class: "p-banner is-success",
                        role: "status",
                        style: "margin: 8px 0 0; display: flex; align-items: center; justify-content: space-between; gap: 8px;",
                        span {
                            strong { "正在被远程连接" }
                        }
                        div { class: "p-banner-actions",
                            button {
                                r#type: "button",
                                class: "p-btn p-danger p-compact-pill",
                                disabled: busy,
                                onclick: move |_| {
                                    spawn_host_action(state, "disconnectStream", "已断开当前远端连接");
                                },
                                "断开串流"
                            }
                        }
                    }
                }
                if invite_on {
                    div { class: "p-invite-inline",
                        if let Some(svg) = inline_qr_svg.as_ref() {
                            div { class: "p-qr-inline-frame", dangerous_inner_html: "{svg}" }
                        } else if !busy && (!err.is_empty() || !host.ready) {
                            div { class: "p-qr-inline-wait",
                                Icon { kind: IconKind::CircleAlert, size: 22 }
                                span {
                                    if !host.ready {
                                        "本机服务未就绪"
                                    } else {
                                        "二维码生成失败"
                                    }
                                }
                            }
                        } else {
                            div { class: "p-qr-inline-wait",
                                Icon { kind: IconKind::LoaderCircle, size: 22, class: "p-spinner" }
                                span { "正在生成二维码…" }
                            }
                        }
                        if let Some(link) = link_text.clone() {
                            div { class: "p-invite-inline-actions",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary p-compact-pill",
                                    onclick: move |_| {
                                        if copy_text(&link) {
                                            state.write().invite_copied = true;
                                            announce(state, "已复制本机邀请链接");
                                        }
                                    },
                                    Icon { kind: if copied { IconKind::CircleCheck } else { IconKind::Copy }, size: 14 }
                                    span { if copied { "已复制" } else { "复制邀请链接" } }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-icon-button p-qr-refresh-btn",
                                    title: "刷新二维码",
                                    "aria-label": "刷新二维码",
                                    disabled: busy || !host.ready,
                                    onclick: move |_| {
                                        let exe = exe_rotate.clone();
                                        run_with_ready_host_password(state, exe.clone(), false, move |mut state| {
                                            state.write().local_host_busy = true;
                                            state.write().invite_copied = false;
                                            let tx = state.read().tx.clone();
                                            std::thread::spawn(move || {
                                                let stop = AtomicBool::new(false);
                                                let result = settings::rotate_local_invite(&exe, &stop);
                                                let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                    result,
                                                    notice: "已更换全新二维码与邀请链接",
                                                });
                                            });
                                        });
                                    },
                                    Icon { kind: IconKind::RefreshCw, size: 14 }
                                }
                            }
                        }
                    }
                    div { class: "p-invite-view-wrap",
                        button {
                            r#type: "button",
                            class: "p-invite-view-pill",
                            onclick: move |_| {
                                let mut st = state.write();
                                st.invite_copied = false;
                                st.navigate_to_modal(ModalKind::HostInviteQr);
                            },
                            Icon { kind: IconKind::QrCode, size: 15 }
                            span { "查看邀请" }
                        }
                    }
                }
            }

            div { class: "p-host-footer-rows",
                button {
                    r#type: "button",
                    class: "p-host-row-btn",
                    "data-act": "home-host-cockpit",
                    onclick: move |_| {
                        {
                            let mut st = state.write();
                            st.set_settings_scope(SettingsScope::Host);
                            st.host_tab = HostSettingsTab::Security;
                            st.auth_devices_error.clear();
                            st.host_pwd_error.clear();
                            st.host_port_error.clear();
                            st.navigate_to_modal(ModalKind::Settings);
                        }
                        spawn_load_authorized_devices(state);
                        spawn_load_host_languages(state);
                    },
                    Icon { kind: IconKind::Shield, size: 16 }
                    span { "本机被控中心" }
                    Icon { kind: IconKind::ChevronRight, size: 15 }
                }
            }
        }
    }
}

#[component]
pub(super) fn HomeFooterBar(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let status_text = if s.connecting && !s.connection_text.is_empty() {
        s.connection_text.clone()
    } else if !s.error.is_empty() {
        format!("连接异常：{}", s.error)
    } else if s.local_host.ready {
        format!(
            "客户端与被控端已就绪 · 默认端口 {}",
            crate::devices::DEFAULT_PORT
        )
    } else {
        format!(
            "客户端与被控端一体化工作台 · 默认端口 {}",
            crate::devices::DEFAULT_PORT
        )
    };
    drop(s);
    rsx! {
        footer { class: "p-footer-bar",
            div { class: "p-footer-status",
                span { class: "p-dot online" }
                span { "{status_text}" }
            }
            div { class: "p-community-strip",
                button {
                    r#type: "button",
                    class: "p-community-pill",
                    onclick: move |_| open_external_url(URL_GITHUB_REPO),
                    Icon { kind: IconKind::Github, size: 14 }
                    span { "GitHub 开源" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill",
                    onclick: move |_| open_external_url(URL_QQ_GROUP),
                    Icon { kind: IconKind::MessageCircle, size: 14 }
                    span { "BUG 反馈群" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill is-accent",
                    onclick: move |_| {
                        let mut st = state.write();
                        st.menu_open = false;
                        st.navigate_to_modal(ModalKind::About);
                    },
                    Icon { kind: IconKind::Sparkles, size: 14 }
                    span { "博客与社媒" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill",
                    title: "查看脱敏诊断摘要并上传日志反馈",
                    onclick: move |_| {
                        let tx = {
                            let mut st = state.write();
                            st.menu_open = false;
                            st.settings_scope = SettingsScope::Client;
                            st.settings_tab = SettingsTab::Diagnostics;
                            st.diag_confirm_open = false;
                            st.diag_result.clear();
                            st.logs_loading = true;
                            st.navigate_to_modal(ModalKind::Settings);
                            st.tx.clone()
                        };
                        std::thread::spawn(move || {
                            let _ = tx.send(UiEvent::LogsLoaded(settings::load_logs()));
                        });
                    },
                    Icon { kind: IconKind::Upload, size: 14 }
                    span { "上传日志反馈" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill p-skill-export-btn",
                    title: "导出便携式 AI 诊断 Skill 包 (piulink-diagnose-skill.zip)",
                    onclick: move |_| trigger_export_skill(state),
                    Icon { kind: IconKind::ArrowDownToLine, size: 14 }
                    span { "导出诊断 Skill" }
                }
            }
        }
    }
}

#[component]
pub(super) fn DeviceRow(
    mut state: Signal<MatteUiState>,
    target: String,
    name: String,
) -> Element {
    let target_sel = target.clone();
    let target_menu = target;
    let dev_name = name.clone();
    rsx! {
        div { class: "p-device-card pl-interactive",
            button {
                r#type: "button",
                class: "p-device-main",
                oncontextmenu: move |e| {
                    e.prevent_default();
                    let coords = e.data().client_coordinates();
                    open_device_menu(state, target_menu.clone(), coords.x, coords.y);
                },
                onclick: move |_| {
                    {
                        let mut st = state.write();
                        st.selected_id = target_sel.clone();
                        st.error.clear();
                        st.sync_draft_from_selected();
                    }
                    let dev_name_r = dev_name.clone();
                    spawn_background_receiver(state, target_sel.clone(), dev_name_r);
                },
                Icon { kind: IconKind::Monitor, size: 18 }
                span { class: "p-device-name", "{name}" }
                Icon { kind: IconKind::ChevronRight, size: 15, class: "p-device-chevron" }
            }
        }
    }
}

pub(super) fn open_device_menu(mut state: Signal<MatteUiState>, target: String, click_x: f64, click_y: f64) {
    let mut st = state.write();
    if st.menu_open && st.selected_id == target {
        st.menu_open = false;
        return;
    }
    st.selected_id = target;
    st.sync_draft_from_selected();
    st.menu_pos = (
        (click_x - 200.0).max(16.0),
        (click_y + 10.0).clamp(56.0, 420.0),
    );
    st.menu_open = true;
}

#[component]
pub(super) fn ContextMenu(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.selected_device().cloned();
    let (mx, my) = s.menu_pos;
    let menu_style = format!("left: {mx:.0}px; top: {my:.0}px; right: auto;");
    drop(s);
    let Some(dev) = dev else {
        return rsx! {};
    };
    let target = dev.target().to_owned();
    let t_apps = target.clone();
    let t_disp = target.clone();
    let t_wake = target.clone();
    let dev_id_opt = dev.id.clone();
    let dev_id_ssh = dev.id.clone();
    let edit_name = dev.name.clone();
    let edit_addr = dev.address.clone();
    let ssh_addr = dev.address.clone();
    let ssh_target = target.clone();

    rsx! {
        div {
            id: "p-context",
            class: "is-open pl-popover",
            style: "{menu_style}",
            role: "menu",
            "aria-label": "设备操作",
            onclick: move |e| e.stop_propagation(),
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    if !st.busy {
                        st.app_filter = AppFilter::All;
                        st.app_search.clear();
                    }
                    drop(st);
                    spawn_action(state, Action::Apps(t_apps.clone()), "正在读取远端应用…");
                },
                Icon { kind: IconKind::LayoutGrid, size: 16 }
                span { "打开应用列表" }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.edit_name_input = edit_name.clone();
                    st.edit_addr_input = edit_addr.clone();
                    st.edit_error.clear();
                    st.navigate_to_modal(ModalKind::EditDevice);
                },
                Icon { kind: IconKind::Pencil, size: 16 }
                span { "编辑名称与地址" }
            }
            if dev_id_opt.is_some() {
                button {
                    r#type: "button",
                    role: "menuitem",
                    class: "p-menu-item",
                    onclick: move |_| {
                        let mut st = state.write();
                        st.menu_open = false;
                        st.edit_unlock_input.zeroize();
                        st.edit_error.clear();
                        st.navigate_to_modal(ModalKind::UnlockCredential);
                    },
                    Icon { kind: IconKind::KeyRound, size: 16 }
                    span {
                        if dev.has_unlock_credential {
                            "锁屏自动解锁密码（已保存）"
                        } else {
                            "锁屏自动解锁密码"
                        }
                    }
                }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    drop(st);
                    spawn_action(state, Action::Displays(t_disp.clone()), "正在读取显示器列表…");
                },
                Icon { kind: IconKind::Monitor, size: 16 }
                span { "显示器列表" }
            }
            if let Some(pid) = dev_id_opt.clone() {
                button {
                    r#type: "button",
                    role: "menuitem",
                    class: "p-menu-item",
                    onclick: move |_| {
                        state.write().menu_open = false;
                        match routes::list(&pid) {
                            Ok((list, fixed)) => {
                                let mut st = state.write();
                                st.device_routes = list;
                                st.device_routes_fixed = fixed;
                                st.route_add_addr.clear();
                                st.route_add_label.clear();
                                st.route_rename_id = None;
                                st.navigate_to_modal(ModalKind::DeviceRoutes);
                            }
                            Err(err) => announce(state, err),
                        }
                    },
                    Icon { kind: IconKind::History, size: 16 }
                    span { "连接线路管理" }
                }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.navigate_to_modal(ModalKind::Transfer);
                },
                Icon { kind: IconKind::Send, size: 16 }
                span { "发送文件" }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    if !st.open_ssh_device(&ssh_target) {
                        return;
                    }
                    let host_fallback = crate::devices::Endpoint::parse_persisted(&ssh_addr)
                        .map(|endpoint| endpoint.host)
                        .unwrap_or_default();
                    if let Some(uid) = dev_id_ssh.as_deref().and_then(|v| Uuid::parse_str(v).ok()) {
                        if let Ok(Some(prof)) = ssh_store().and_then(|store| store.profile(uid)) {
                            st.ssh_host = prof.host().to_string();
                            st.ssh_port = prof.port().to_string();
                            st.ssh_user = prof.user().to_string();
                        } else {
                            st.ssh_host = host_fallback;
                            st.ssh_port = "22".to_string();
                            st.ssh_user = std::env::var("USERNAME").unwrap_or_default();
                        }
                    } else {
                        st.ssh_host = host_fallback;
                        st.ssh_port = "22".to_string();
                        st.ssh_user = std::env::var("USERNAME").unwrap_or_default();
                    }
                },
                Icon { kind: IconKind::Terminal, size: 16 }
                span { "SSH 终端" }
            }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item",
                onclick: move |_| {
                    state.write().menu_open = false;
                    spawn_action(state, Action::Wake(t_wake.clone()), "正在发送网络唤醒…");
                },
                Icon { kind: IconKind::Power, size: 16 }
                span { "网络唤醒" }
            }
            div { class: "p-menu-divider" }
            button {
                r#type: "button",
                role: "menuitem",
                class: "p-menu-item p-danger",
                onclick: move |_| {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.navigate_to_modal(ModalKind::RemoveDeviceConfirm);
                },
                Icon { kind: IconKind::Trash2, size: 16 }
                span { "移除设备" }
            }
        }
    }
}

pub(super) fn ssh_store() -> Result<SshStore, ssh::Error> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or(ssh::Error::Storage)?;
    let dir = PathBuf::from(local).join("ATIPiu Labs").join("PiuLink Client");
    Ok(SshStore::new(&dir))
}
