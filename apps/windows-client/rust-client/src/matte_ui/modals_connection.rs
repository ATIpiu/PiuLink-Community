use dioxus::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::commands::Action;
use crate::devices::routes::{self};
use crate::matte_icons::{Icon, IconKind};
use crate::matte_theme::NavDirection;
use crate::settings::{self};
use crate::window::qr_import;

use super::actions::*;
use super::modals_info::*;
use super::modals_routes_auth::*;
use super::modals_session::*;
use super::state::*;
use super::types::*;
use super::window::*;


#[component]
pub(super) fn ModalOverlay(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let modal = s.modal.clone();
    let view_gen = s.view_transition_gen;
    let modal_motion = s.active_modal_motion_class();
    let nav_dir_attr = match s.nav_dir {
        NavDirection::Forward => "forward",
        NavDirection::Back => "back",
    };
    let dev_name = s
        .selected_device()
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "电脑".to_string());
    let wide_modal = matches!(
        modal,
        ModalKind::About
        | ModalKind::Ssh
        | ModalKind::Apps
        | ModalKind::DeviceRoutes
    );
    let qr_modal = matches!(modal, ModalKind::HostInviteQr);
    let size_class = if qr_modal {
        "p-modal-qr"
    } else if wide_modal {
        "p-modal-wide"
    } else {
        ""
    };
    let modal_class = if size_class.is_empty() {
        modal_motion.to_string()
    } else if modal_motion.is_empty() {
        size_class.to_string()
    } else {
        format!("{size_class} {modal_motion}")
    };
    let title = match &modal {
        ModalKind::NewConnection => "新连接".to_string(),
        ModalKind::Discovered => "发现附近的电脑".to_string(),
        ModalKind::HistoryRoutes { retry_reason: Some(_), .. } => {
            if s.history_entries.is_empty() {
                "连接失败".to_string()
            } else {
                "选择历史线路重试".to_string()
            }
        }
        ModalKind::HistoryRoutes { .. } => "连接历史路线".to_string(),
        ModalKind::DeviceRoutes => format!("{dev_name} · 连接线路"),
        ModalKind::EditDevice => "编辑名称与地址".to_string(),
        ModalKind::UnlockCredential => format!("{dev_name} · 锁屏自动解锁"),
        ModalKind::AuthPrompt => "连接授权".to_string(),
        ModalKind::Apps => {
            let apps_dev_name = s
                .apps_modal_device()
                .map(|d| d.name.clone())
                .unwrap_or_else(|| dev_name.clone());
            format!("{apps_dev_name} · 应用工作台")
        }
        ModalKind::Displays => format!("{dev_name} · 显示器"),
        ModalKind::Ssh => format!("{dev_name} · SSH 终端"),
        ModalKind::Transfer => format!("文件传输 · {dev_name}"),
        ModalKind::HostPassword => "修改访问密码".to_string(),
        ModalKind::About => "关于 PiuLink · 开源与交流".to_string(),
        ModalKind::RemoveDeviceConfirm => "移除设备？".to_string(),
        ModalKind::SelfStreamConfirm { .. } => "确认连接本机？".to_string(),
        ModalKind::HostInviteQr => "邀请连接".to_string(),
        ModalKind::Settings | ModalKind::None => String::new(),
    };
    drop(s);

    rsx! {
        div {
            id: "p-overlay",
            class: "is-open pl-modal-backdrop",
            onclick: move |_| {
                let current_modal = state.read().modal.clone();
                if current_modal == ModalKind::AuthPrompt {
                    send_prompt_decision(state, "cancel", None);
                    return;
                }
                let was_settings = current_modal == ModalKind::Settings;
                {
                    let mut st = state.write();
                    if matches!(current_modal, ModalKind::NewConnection | ModalKind::Discovered) && st.busy {
                        st.cancel_active_work();
                    }
                    if matches!(
                        st.modal,
                        ModalKind::Settings
                            | ModalKind::HostPassword
                            | ModalKind::UnlockCredential
                    ) {
                        clear_host_passwords(&mut st);
                    }
                    st.navigate_back_home();
                }
                if was_settings {
                    persist_draft_settings(state);
                }
            },
            section {
                key: "modal-{view_gen}",
                id: "p-modal",
                class: "{modal_class}",
                "data-nav-dir": "{nav_dir_attr}",
                role: "dialog",
                "aria-modal": "true",
                "aria-label": "{title}",
                onclick: move |e| e.stop_propagation(),
                div { id: "p-modal-content",
                    div { class: "p-modal-head",
                        h2 { "{title}" }
                        button {
                            r#type: "button",
                            class: "p-icon-button",
                            "aria-label": "关闭面板",
                            onclick: move |_| {
                                let current_modal = state.read().modal.clone();
                                if current_modal == ModalKind::AuthPrompt {
                                    send_prompt_decision(state, "cancel", None);
                                    return;
                                }
                                let was_settings = current_modal == ModalKind::Settings;
                                {
                                    let mut st = state.write();
                                    if matches!(current_modal, ModalKind::NewConnection | ModalKind::Discovered) && st.busy {
                                        st.cancel_active_work();
                                    }
                                    if matches!(
                                        st.modal,
                                        ModalKind::Settings
                                            | ModalKind::HostPassword
                                            | ModalKind::UnlockCredential
                                    ) {
                                        clear_host_passwords(&mut st);
                                    }
                                    st.navigate_back_home();
                                }
                                if was_settings {
                                    persist_draft_settings(state);
                                }
                            },
                            Icon { kind: IconKind::X, size: 16 }
                        }
                    }
                    ModalBody { state, modal }
                }
            }
        }
    }
}

#[component]
pub(super) fn HostApprovalModal(mut state: Signal<MatteUiState>) -> Element {
    // On Windows, `PiuLink.Host.exe` already presents a dedicated topmost native
    // Win32 approval card (`approval_dialog.rs`) that works regardless of whether
    // `PiuLink.Client.Rust` is open, minimized, or closed. Suppressing the
    // duplicate in-app modal avoids showing two approval popups simultaneously.
    let _ = state;
    rsx! {}
}

#[allow(dead_code)]
fn _legacy_host_approval_modal_unused(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let Some(aid) = s.local_host.approval_id else {
        return rsx! {};
    };
    let alabel = s
        .local_host
        .approval_label
        .clone()
        .unwrap_or_else(|| "未知设备".to_string());
    let busy = s.local_host_busy;
    let err = s.local_host_error.clone();
    let exe_approve = s.exe_path.clone();
    let exe_reject = s.exe_path.clone();
    drop(s);

    rsx! {
        div {
            id: "p-overlay",
            class: "is-open pl-modal-backdrop",
            style: "z-index: 1200;",
            section {
                id: "p-modal",
                class: "pl-modal-enter",
                role: "dialog",
                "aria-modal": "true",
                "aria-label": "本机连接审批",
                onclick: move |e| e.stop_propagation(),
                div { id: "p-modal-content",
                    div { class: "p-modal-head",
                        h2 { "本机连接审批" }
                    }
                    div { class: "p-stack", style: "gap: 12px;",
                        div { class: "p-banner",
                            Icon { kind: IconKind::Shield, size: 18 }
                            span {
                                strong { "设备「{alabel}」请求连接本机" }
                            }
                        }
                        p { class: "p-muted",
                            "点击「允许本次」将仅放行这一次连接；如需永久信任该设备，请在设置中的「安全与已配对设备」手动开启。如果对方已输入正确访问密码或主动取消，本弹窗会自动关闭。"
                        }
                        if !err.is_empty() {
                            p { class: "p-form-error", "{err}" }
                        }
                        div { class: "p-modal-actions", style: "display: flex; justify-content: flex-end; gap: 10px; margin-top: 8px;",
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                disabled: busy,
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
                }
            }
        }
    }
}

#[component]
pub(super) fn ModalBody(mut state: Signal<MatteUiState>, modal: ModalKind) -> Element {
    match modal {
        ModalKind::NewConnection => render_new_connection_modal(state),
        ModalKind::Discovered => render_discovered_modal(state),
        ModalKind::HistoryRoutes {
            profile_filter,
            retry_reason,
        } => render_history_routes_modal(state, profile_filter, retry_reason),
        ModalKind::DeviceRoutes => render_device_routes_modal(state),
        ModalKind::EditDevice => render_edit_device_modal(state),
        ModalKind::UnlockCredential => render_unlock_credential_modal(state),
        ModalKind::AuthPrompt => render_auth_prompt_modal(state),
        ModalKind::Apps => render_apps_modal(state),
        ModalKind::Displays => render_displays_modal(state),
        ModalKind::Ssh => render_ssh_modal(state),
        ModalKind::Transfer => render_transfer_modal(state),
        ModalKind::HostPassword => render_host_password_modal(state),
        ModalKind::About => render_about_modal(state),
        ModalKind::RemoveDeviceConfirm => render_remove_confirm_modal(state),
        ModalKind::SelfStreamConfirm {
            target,
            name,
            app_name,
            app_id,
        } => render_self_stream_confirm_modal(state, target, name, app_name, app_id),
        ModalKind::HostInviteQr => render_host_invite_qr_modal(state),
        ModalKind::Settings | ModalKind::None => rsx! {},
    }
}

pub(super) fn render_host_invite_qr_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let err = s.local_host_error.clone();
    let copied = s.invite_copied;
    drop(s);

    let exe_retry = exe_path.clone();
    let exe_rotate = exe_path;
    let machine_name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(|v| format!("这台电脑 · {v}"))
        .unwrap_or_else(|| "这台电脑".to_string());
    let link_text = host.link.as_ref().map(|l| (**l).clone());
    let qr_svg = link_text.as_deref().and_then(|l| qr_svg_markup_sized(l, 300));

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-qr-modal-stage",
                span { class: "p-qr-subtitle", "{machine_name}" }
                if let Some(svg) = qr_svg.as_ref() {
                    div { class: "p-qr-modal-frame", dangerous_inner_html: "{svg}" }
                } else if !host.ready && busy {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::LoaderCircle, size: 28, class: "p-spinner" }
                        small { "正在启动本机被控服务…" }
                    }
                } else if !host.ready {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::MonitorOff, size: 28 }
                        strong { "本机 Host 服务未就绪" }
                        small { "请先在本机设置中启动或恢复 Host 服务后再生成二维码。" }
                    }
                } else if !host.has_password {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::Shield, size: 28 }
                        strong { "请先设置本机连接密码" }
                        small { "为保障本机安全，开启远程邀请与生成二维码前需先设置连接密码。" }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            "data-act": "qr-goto-set-password",
                            style: "margin-top: 8px;",
                            onclick: move |_| {
                                let mut st = state.write();
                                st.host_pwd_error.clear();
                                st.set_settings_scope(SettingsScope::Host);
                                st.set_host_tab(HostSettingsTab::Security);
                                st.navigate_to_modal(ModalKind::Settings);
                            },
                            "前往设置连接密码"
                        }
                    }
                } else if link_text.is_some() {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::CircleAlert, size: 28 }
                        strong { "二维码生成受限" }
                        small { "当前邀请链接过长，可直接复制下方链接使用。" }
                    }
                } else if busy {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::LoaderCircle, size: 28, class: "p-spinner" }
                        small { "正在生成二维码与邀请链接…" }
                    }
                } else {
                    div { class: "p-qr-modal-wait",
                        Icon { kind: IconKind::CircleAlert, size: 28 }
                        strong { if !err.is_empty() { "生成二维码失败" } else { "暂未获取到邀请链接" } }
                        small {
                            if !err.is_empty() {
                                "{err}"
                            } else {
                                "请检查网络连接后点击下方按钮重新生成。"
                            }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            style: "margin-top: 8px;",
                            disabled: busy,
                            onclick: move |_| {
                                let exe = exe_retry.clone();
                                run_with_ready_host_password(state, exe.clone(), false, move |mut state| {
                                    let mut st = state.write();
                                    if st.local_host_busy {
                                        return;
                                    }
                                    st.local_host_busy = true;
                                    st.local_host_error.clear();
                                    st.invite_copied = false;
                                    let tx = st.tx.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::enable_local_invite(&exe, &stop);
                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                            result,
                                            notice: "已开启并生成邀请二维码",
                                        });
                                    });
                                });
                            },
                            "重试生成"
                        }
                    }
                }
                if qr_svg.is_some() {
                    span { class: "p-qr-caption", "扫描二维码，或复制链接" }
                }
                if let Some(link) = link_text {
                    div { class: "p-host-qr-actions",
                        button {
                            r#type: "button",
                            class: "p-btn p-primary",
                            onclick: move |_| {
                                if copy_text(&link) {
                                    state.write().invite_copied = true;
                                    announce(state, "已复制本机邀请链接");
                                } else {
                                    announce(state, "复制失败，请重试");
                                }
                            },
                            Icon { kind: if copied { IconKind::CircleCheck } else { IconKind::Copy }, size: 15 }
                            span { if copied { "已复制" } else { "复制邀请链接" } }
                        }
                        div { class: "p-host-qr-secondary-row",
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                disabled: busy || !host.ready,
                                title: String::from(if !host.ready { "本机 Host 服务未就绪" } else if busy { "当前有其他操作正在进行" } else { "生成新的邀请二维码与链接" }),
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
                                span { "刷新二维码" }
                            }
                        }
                    }
                } else if host.has_password && host.ready && busy {
                    p { class: "p-note", style: "margin-top: 0; text-align: center;", "正在登记本机连接地址，请稍候…" }
                }
                if !err.is_empty() {
                    p { class: "p-form-error", "{err}" }
                }
                p { class: "p-qr-footer-note", "关闭邀请后，此链接失效。关闭此窗口不会停用当前邀请。" }
            }
        }
    }
}

pub(super) fn derive_device_name(name_input: &str, addr: &str) -> String {
    let trimmed = name_input.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if addr.contains("://") {
        "新电脑".to_string()
    } else {
        crate::devices::Endpoint::parse_persisted(addr)
            .map(|endpoint| endpoint.host)
            .unwrap_or_else(|_| "新电脑".to_owned())
    }
}

pub(super) fn combine_host_and_port(host: &str, port: &str) -> String {
    let host = host.trim();
    let port = port.trim();
    if port.is_empty() || host.contains("://") {
        return host.to_string();
    }
    if host.starts_with('[') {
        if host.contains("]:") {
            return host.to_string();
        }
        return format!("{host}:{port}");
    }
    if host.matches(':').count() == 1 {
        return host.to_string();
    }
    if host.contains(':') {
        return format!("[{host}]:{port}");
    }
    format!("{host}:{port}")
}

pub(super) fn render_new_connection_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let tab = s.new_conn_tab;
    let tab_gen = s.tab_transition_gen;
    let invite_val = s.new_invite_input.clone();
    let name_val = s.new_name_input.clone();
    let addr_val = s.new_addr_input.clone();
    let port_val = s.new_manual_port.clone();
    let adv_open = s.new_advanced_open;
    let err = s.new_addr_error.clone();
    let busy = s.busy;
    let qr_busy = s.qr_import_busy;
    let status_text = s.connection_text.clone();
    drop(s);

    let can_submit = match tab {
        NewConnTab::Invite => !busy && !invite_val.trim().is_empty(),
        NewConnTab::Manual => !busy && !addr_val.trim().is_empty(),
    };

    rsx! {
        div { class: "p-modal-body",
            p { class: "p-note", style: "margin-top: 0;",
                if tab == NewConnTab::Invite {
                    "输入 9 位远控码、粘贴邀请链接或局域网 IP，连接另一台电脑。"
                } else {
                    "输入 9 位远控码、邀请链接或局域网 IP，连接另一台电脑。"
                }
            }
            div { class: "p-segmented", role: "tablist", "aria-label": "连接方式",
                button {
                    r#type: "button",
                    role: "tab",
                    "aria-selected": tab == NewConnTab::Invite,
                    class: if tab == NewConnTab::Invite { "p-seg-btn is-active" } else { "p-seg-btn" },
                    onclick: move |_| {
                        let mut st = state.write();
                        st.set_new_conn_tab(NewConnTab::Invite);
                        st.new_addr_error.clear();
                    },
                    "远控码 / 邀请链接"
                }
                button {
                    r#type: "button",
                    role: "tab",
                    "aria-selected": tab == NewConnTab::Manual,
                    class: if tab == NewConnTab::Manual { "p-seg-btn is-active" } else { "p-seg-btn" },
                    onclick: move |_| {
                        let mut st = state.write();
                        st.set_new_conn_tab(NewConnTab::Manual);
                        st.new_addr_error.clear();
                    },
                    "手动地址"
                }
            }
            form {
                key: "new-conn-tab-{tab_gen}",
                id: "p-new-form",
                class: "pl-tab-panel",
                onsubmit: move |e| {
                    e.prevent_default();
                    let (cur_tab, name_raw, invite_raw, addr_raw, port_raw) = {
                        let st = state.read();
                        (
                            st.new_conn_tab,
                            st.new_name_input.clone(),
                            st.new_invite_input.trim().to_string(),
                            st.new_addr_input.trim().to_string(),
                            st.new_manual_port.trim().to_string(),
                        )
                    };
                    let raw_input = match cur_tab {
                        NewConnTab::Invite => invite_raw.clone(),
                        NewConnTab::Manual => addr_raw.clone(),
                    };
                    if (cur_tab == NewConnTab::Invite || port_raw.is_empty())
                        && !raw_input.contains(['\r', '\n'])
                    {
                        if let Some(code) =
                            piulink_tunnel::mobile_compat::normalize_remote_code(&raw_input)
                        {
                            spawn_save_remote_code(state, name_raw, code);
                            return;
                        }
                    }
                    let combined = match cur_tab {
                        NewConnTab::Invite => {
                            extract_invite_url(&invite_raw).unwrap_or(invite_raw)
                        }
                        NewConnTab::Manual => combine_host_and_port(&addr_raw, &port_raw),
                    };
                    if combined.is_empty() || combined.contains(['\r', '\n']) {
                        state.write().new_addr_error = if cur_tab == NewConnTab::Invite {
                            "请输入有效的 9 位远控码、邀请链接或局域网 IP。".to_string()
                        } else {
                            "请输入有效的 9 位远控码、邀请链接或局域网 IP。".to_string()
                        };
                        return;
                    }
                    if cur_tab == NewConnTab::Invite {
                        if combined.contains("://") {
                            if let Err(err) = crate::devices::Invite::parse(&combined) {
                                state.write().new_addr_error = err;
                                return;
                            }
                        } else if crate::devices::Endpoint::parse_persisted(&combined).is_err() {
                            state.write().new_addr_error =
                                "请输入有效的 9 位远控码、PiuLink 邀请链接或局域网 IP。".to_string();
                            return;
                        }
                    }
                    let final_name = derive_device_name(&name_raw, &combined);
                    let status_msg = if combined.contains("://") {
                        "正在解析邀请并连接主机…"
                    } else {
                        "正在验证并连接主机…"
                    };
                    spawn_action(state, Action::Save(final_name, combined), status_msg);
                },
                if tab == NewConnTab::Invite {
                    div { class: "p-invite-box",
                        textarea {
                            id: "p-new-invite",
                            class: "p-field p-invite-textarea",
                            placeholder: "9 位远控码、邀请链接或局域网 IP",
                            value: "{invite_val}",
                            oninput: move |e| {
                                let mut st = state.write();
                                st.new_invite_input = e.value();
                                st.new_addr_error.clear();
                            },
                        }
                        button {
                            r#type: "button",
                            class: "p-icon-button p-invite-paste-btn",
                            title: "从剪贴板粘贴邀请链接",
                            "aria-label": "粘贴剪贴板内容",
                            onclick: move |_| {
                                if let Some(txt) = read_clipboard_text() {
                                    let trimmed = txt.trim().to_string();
                                    if !trimmed.is_empty() {
                                        let mut st = state.write();
                                        st.new_invite_input = trimmed;
                                        st.new_addr_error.clear();
                                        drop(st);
                                        announce(state, "已粘贴剪贴板内容");
                                        return;
                                    }
                                }
                                let tx = {
                                    let mut st = state.write();
                                    if st.qr_import_busy {
                                        return;
                                    }
                                    st.qr_import_busy = true;
                                    st.tx.clone()
                                };
                                std::thread::spawn(move || {
                                    let cancel = AtomicBool::new(false);
                                    let res = unsafe {
                                        qr_import::import_clipboard(std::ptr::null_mut(), &cancel)
                                    };
                                    let _ = tx.send(UiEvent::QrImported(res));
                                });
                            },
                            Icon { kind: IconKind::ClipboardPaste, size: 15 }
                        }
                    }
                    p { class: "p-note", "支持直接输入对方本机 9 位远控码（如 482 917 305）、邀请链接或局域网 IP。" }
                    div { class: "p-divider-label", span { "或通过二维码导入" } }
                    button {
                        r#type: "button",
                        class: "p-list-item",
                        disabled: busy || qr_busy,
                        onclick: move |_| {
                            let tx = {
                                let mut st = state.write();
                                if st.qr_import_busy {
                                    return;
                                }
                                st.qr_import_busy = true;
                                st.tx.clone()
                            };
                            std::thread::spawn(move || {
                                let event = match unsafe { qr_import::pick_image(std::ptr::null_mut()) } {
                                    Ok(Some(path)) => {
                                        let cancel = AtomicBool::new(false);
                                        UiEvent::QrImported(qr_import::import_image(&path, &cancel))
                                    }
                                    Ok(None) => UiEvent::QrImported(Ok(qr_import::Import::Cancelled)),
                                    Err(err) => UiEvent::QrImported(Err(err)),
                                };
                                let _ = tx.send(event);
                            });
                        },
                        Icon {
                            kind: if qr_busy { IconKind::LoaderCircle } else { IconKind::ImagePlus },
                            size: 17,
                            class: if qr_busy { "p-spinner".to_string() } else { String::new() },
                        }
                        span {
                            strong { if qr_busy { "正在识别二维码…" } else { "导入二维码图片" } }
                            small { "从本地 PNG / JPEG / BMP 识别 PiuLink 邀请" }
                        }
                        Icon { kind: IconKind::ChevronRight, size: 16 }
                    }
                } else {
                    label { class: "p-form-field", style: "margin-top: 2px;", r#for: "p-new-addr", "设备地址" }
                    input {
                        id: "p-new-addr",
                        class: "p-field",
                        autocomplete: "off",
                        placeholder: "9 位远控码、邀请链接或局域网 IP",
                        value: "{addr_val}",
                        oninput: move |e| {
                            let mut st = state.write();
                            st.new_addr_input = e.value();
                            st.new_addr_error.clear();
                        },
                    }
                    label { class: "p-form-field", r#for: "p-new-port", "端口" }
                    input {
                        id: "p-new-port",
                        class: "p-field",
                        autocomplete: "off",
                        inputmode: "numeric",
                        placeholder: "按连接配置填写（默认 {crate::devices::DEFAULT_PORT}）",
                        value: "{port_val}",
                        oninput: move |e| {
                            let mut st = state.write();
                            st.new_manual_port = e.value();
                            st.new_addr_error.clear();
                        },
                    }
                    button {
                        r#type: "button",
                        class: "p-advanced-toggle",
                        onclick: move |_| {
                            let mut st = state.write();
                            st.new_advanced_open = !st.new_advanced_open;
                        },
                        Icon { kind: if adv_open { IconKind::ChevronDown } else { IconKind::ChevronRight }, size: 15 }
                        span { "高级选项" }
                    }
                    if adv_open {
                        label { class: "p-form-field", r#for: "p-new-name", "设备名称（可选）" }
                        input {
                            id: "p-new-name",
                            class: "p-field",
                            autocomplete: "off",
                            placeholder: "留空则自动根据地址命名",
                            value: "{name_val}",
                            oninput: move |e| {
                                state.write().new_name_input = e.value();
                            },
                        }
                        button {
                            r#type: "button",
                            class: "p-list-item",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "扫描同一局域网内正在运行的 PiuLink Host" }),
                            onclick: move |_| {
                                spawn_action(state, Action::Discover, "正在局域网发现电脑…");
                            },
                            Icon { kind: IconKind::Radar, size: 17 }
                            span {
                                strong { "发现附近的电脑" }
                                small { "扫描同一局域网内正在运行的 PiuLink Host" }
                            }
                            Icon { kind: IconKind::ChevronRight, size: 16 }
                        }
                        button {
                            r#type: "button",
                            class: "p-list-item",
                            disabled: busy,
                            title: String::from(if busy { "当前有其他操作正在进行" } else { "从已保存的局域网或邀请路线快速发起连接" }),
                            onclick: move |_| match routes::connection_history(None) {
                                Ok(entries) => {
                                    let mut st = state.write();
                                    st.history_entries = entries;
                                    st.navigate_to_modal(ModalKind::HistoryRoutes {
                                        profile_filter: None,
                                        retry_reason: None,
                                    });
                                }
                                Err(err) => {
                                    state.write().new_addr_error = err;
                                }
                            },
                            Icon { kind: IconKind::History, size: 17 }
                            span {
                                strong { "连接历史路线" }
                                small { "从已保存的局域网或邀请路线快速发起连接" }
                            }
                            Icon { kind: IconKind::ChevronRight, size: 16 }
                        }
                    }
                }
                if busy {
                    div { class: "p-auth-status-pill", role: "status", style: "margin-top: 10px;",
                        Icon { kind: IconKind::LoaderCircle, size: 16, class: "p-spinner" }
                        span {
                            if status_text.is_empty() {
                                "正在连接主机…"
                            } else {
                                "{status_text}"
                            }
                        }
                    }
                }
                if !err.is_empty() {
                    p { class: "p-form-error", role: "alert", "{err}" }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                onclick: move |_| {
                    let mut st = state.write();
                    if st.busy {
                        st.cancel_active_work();
                    }
                    st.new_invite_input.clear();
                    st.navigate_back_home();
                },
                if busy { "取消连接" } else { "取消" }
            }
            button {
                r#type: "submit",
                form: "p-new-form",
                class: "p-btn p-primary",
                disabled: !can_submit,
                title: String::from(if busy { "正在连接，请稍候" } else if !can_submit { "请填写完整的设备名称和地址或邀请链接" } else { "" }),
                if busy {
                    Icon { kind: IconKind::LoaderCircle, size: 15, class: "p-spinner" }
                    span { "正在连接…" }
                } else if tab == NewConnTab::Invite {
                    "继续"
                } else {
                    "连接"
                }
            }
        }
    }
}

pub(super) fn extract_invite_url(raw: &str) -> Option<String> {
    let mut rest = raw;
    loop {
        let next_https = rest.find("https://");
        let next_http = rest.find("http://");
        let start = match (next_https, next_http) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => return None,
        };
        let candidate = &rest[start..];
        let end = candidate
            .find(|c: char| c.is_whitespace() || !c.is_ascii())
            .unwrap_or(candidate.len());
        let token = candidate[..end].trim_end_matches(['\'', '"', ')', ']', '>', ',', ';']);
        if token.contains("/piulink/join#") {
            return Some(token.to_string());
        }
        let advance = start + if end > 0 { end } else { 1 };
        if advance >= rest.len() {
            return None;
        }
        rest = &rest[advance..];
    }
}

#[cfg(test)]
mod invite_extract_tests {
    use super::extract_invite_url;

    #[test]
    fn extracts_invite_from_wechat_multiline_message() {
        let msg = "我邀请你远程连接我的电脑\n点击链接：https://blog.atipiu.org/piulink/join#v1.abc_DEF-123\n打开 PiuLink 粘贴即可连接";
        assert_eq!(
            extract_invite_url(msg).as_deref(),
            Some("https://blog.atipiu.org/piulink/join#v1.abc_DEF-123")
        );
    }

    #[test]
    fn stops_at_adjacent_non_ascii_and_supports_http() {
        let msg = "链接http://192.168.1.30:48989/piulink/join#tok123请尽快使用";
        assert_eq!(
            extract_invite_url(msg).as_deref(),
            Some("http://192.168.1.30:48989/piulink/join#tok123")
        );
    }

    #[test]
    fn skips_unrelated_url_before_invite() {
        let msg = "下载客户端 https://blog.atipiu.org/piulink/ 然后粘贴 https://relay.example.com/piulink/join#xyz789";
        assert_eq!(
            extract_invite_url(msg).as_deref(),
            Some("https://relay.example.com/piulink/join#xyz789")
        );
    }

    #[test]
    fn returns_none_without_join_fragment() {
        assert_eq!(extract_invite_url("https://blog.atipiu.org/piulink/"), None);
    }
}


