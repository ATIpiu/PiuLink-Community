use dioxus::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::commands::{Action, Answer};
use crate::devices::routes::{self, RouteKind};
use crate::matte_icons::{Icon, IconKind};

use super::actions::*;
use super::state::*;
use super::types::*;


pub(super) fn render_discovered_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let found = s.discovered.clone();
    let existing_addrs: Vec<String> = s
        .devices
        .iter()
        .map(|d| d.address.trim().to_ascii_lowercase())
        .filter(|a| !a.is_empty())
        .collect();
    let existing_hosts: Vec<String> = s
        .devices
        .iter()
        .filter_map(|d| {
            crate::devices::Endpoint::parse_persisted(&d.address)
                .ok()
                .map(|ep| ep.host.to_ascii_lowercase())
        })
        .collect();
    let busy = s.busy;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            if found.is_empty() {
                div { class: "p-empty-state",
                    Icon { kind: IconKind::MonitorOff, size: 30 }
                    p { "未在当前局域网发现可用的 PiuLink Host" }
                    small { class: "p-note", "请确认目标电脑已启动 PiuLink Host 并处于同一子网。" }
                }
            } else {
                p { class: "p-note", "点击下方任意主机将其添加到设备列表：" }
                for dev in found {
                    {
                        let name = dev.name.clone();
                        let addr = dev.address.clone();
                        let addr_lower = addr.trim().to_ascii_lowercase();
                        let host_lower = crate::devices::Endpoint::parse_persisted(&addr)
                            .ok()
                            .map(|ep| ep.host.to_ascii_lowercase());
                        let already_added = existing_addrs.iter().any(|a| a == &addr_lower)
                            || host_lower
                                .as_deref()
                                .is_some_and(|h| existing_hosts.iter().any(|eh| eh == h));
                        rsx! {
                            button {
                                r#type: "button",
                                class: "p-list-item",
                                disabled: busy || already_added,
                                onclick: move |_| {
                                    spawn_action(state, Action::Save(name.clone(), addr.clone()), "正在保存发现的电脑…");
                                },
                                Icon { kind: IconKind::Monitor, size: 17 }
                                span {
                                    strong {
                                        "{dev.name}"
                                        if already_added {
                                            span { class: "p-badge", style: "margin-left: 6px;", "已添加" }
                                        }
                                    }
                                    small { "{dev.address}" }
                                }
                                if !already_added {
                                    Icon { kind: IconKind::ArrowRight, size: 16 }
                                }
                            }
                        }
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| { state.write().modal = ModalKind::NewConnection; },
                "返回"
            }
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                disabled: busy,
                onclick: move |_| spawn_action(state, Action::Discover, "正在重新扫描…"),
                "重新扫描"
            }
        }
    }
}

pub(super) fn render_history_routes_modal(
    mut state: Signal<MatteUiState>,
    profile_filter: Option<Uuid>,
    retry_reason: Option<String>,
) -> Element {
    let (entries, remote_history) = {
        let s = state.read();
        (s.history_entries.clone(), s.remote_code_history.clone())
    };
    let show_remote_history = profile_filter.is_none() && !remote_history.is_empty();
    let can_clear_auth = profile_filter.is_some()
        && retry_reason.as_deref().is_some_and(|reason| {
            reason.contains("另一台电脑")
                || reason.contains("设备授权")
                || reason.contains("配对证书")
                || reason.contains("主机身份")
                || reason.contains("原配对")
        });
    rsx! {
        div { class: "p-modal-body",
            if let Some(reason) = retry_reason {
                {
                    let reason_for_upload = reason.clone();
                    rsx! {
                        div { class: "p-banner p-error",
                            Icon { kind: IconKind::CircleAlert, size: 16 }
                            span { "{reason}" }
                            button {
                                r#type: "button",
                                class: "p-text-button",
                                onclick: move |_| open_diagnostics_upload(state, reason_for_upload.clone()),
                                Icon { kind: IconKind::Upload, size: 13 }
                                span { "上传日志" }
                            }
                        }
                    }
                }
            }
            if show_remote_history {
                div { class: "p-section-head", style: "margin: 0 0 8px 0;",
                    span { "9 位远控码与快速连接历史" }
                    button {
                        r#type: "button",
                        class: "p-text-button",
                        onclick: move |_| {
                            clear_remote_code_history_in_state(&mut state.write());
                        },
                        "清空记录"
                    }
                }
                for item in remote_history.iter().cloned() {
                    {
                        let display_code = format_history_target(&item);
                        let connect_target = item.target.clone();
                        let remove_target = item.target.clone();
                        let badge = history_kind_badge(&item.kind);
                        let rel_time = format_history_relative_time(item.last_used_ms);
                        let sub = if rel_time.is_empty() {
                            badge.to_string()
                        } else {
                            format!("{badge} · {rel_time}")
                        };
                        let title = if !item.label.is_empty() && item.label != display_code && !item.label.ends_with(&display_code) {
                            format!("{} · {}", item.label, display_code)
                        } else {
                            display_code.clone()
                        };
                        rsx! {
                            div { style: "display:flex;align-items:center;gap:6px;",
                                button {
                                    r#type: "button",
                                    class: "p-list-item",
                                    style: "flex:1;",
                                    onclick: move |_| {
                                        let pwd = {
                                            let mut st = state.write();
                                            st.hero_code_input = display_code.clone();
                                            st.navigate_back_home();
                                            st.hero_pwd_input.clone()
                                        };
                                        spawn_connect_by_remote_code(state, connect_target.clone(), pwd);
                                    },
                                    Icon { kind: IconKind::History, size: 16 }
                                    span {
                                        strong { "{title}" }
                                        small { "{sub}" }
                                    }
                                    Icon { kind: IconKind::ArrowRight, size: 16 }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-icon-button",
                                    title: "移除此记录",
                                    onclick: move |_| {
                                        remove_remote_code_history_in_state(&mut state.write(), &remove_target);
                                    },
                                    Icon { kind: IconKind::X, size: 14 }
                                }
                            }
                        }
                    }
                }
                if !entries.is_empty() {
                    div { class: "p-section-head", style: "margin: 14px 0 8px 0;",
                        span { "已保存设备连接线路" }
                    }
                }
            }
            if entries.is_empty() && !show_remote_history {
                div { class: "p-empty-state",
                    Icon { kind: IconKind::History, size: 28 }
                    p { "暂无历史连接记录" }
                    small { class: "p-note", "通过 9 位远控码、邀请链接或直连地址连接后，记录会自动保存在这里。" }
                }
            } else {
                for entry in entries {
                    {
                        let pid = entry.profile_id.to_string();
                        let rid = entry.route.id;
                        let kind_label = match entry.route.kind {
                            RouteKind::Direct => "直连地址",
                            RouteKind::Invite => "PiuLink 邀请",
                        };
                        let addr_sub = entry
                            .route
                            .address
                            .as_deref()
                            .filter(|a| !a.contains("://"))
                            .unwrap_or("加密邀请路线");
                        let title = if entry.route.label.trim().is_empty() {
                            format!("{} · {kind_label}", entry.device_name)
                        } else {
                            format!("{} · {} ({kind_label})", entry.device_name, entry.route.label)
                        };
                        let active_mark = if entry.route.active { " · 默认" } else { "" };
                        rsx! {
                            button {
                                r#type: "button",
                                class: "p-list-item",
                                onclick: move |_| {
                                    state.write().selected_id = pid.clone();
                                    start_stream(state, pid.clone(), "Desktop".to_string(), None, Some(rid));
                                },
                                Icon { kind: IconKind::Link, size: 16 }
                                span {
                                    strong { "{title}{active_mark}" }
                                    small { "{addr_sub}" }
                                }
                                Icon { kind: IconKind::ArrowRight, size: 16 }
                            }
                        }
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            if let (true, Some(pid)) = (can_clear_auth, profile_filter) {
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| {
                        let cancel = AtomicBool::new(false);
                        match routes::clear_host_authorization(pid, &cancel) {
                            Ok(()) => {
                                {
                                    let mut st = state.write();
                                    clear_host_passwords(&mut st);
                                    st.modal = ModalKind::None;
                                    st.selected_id = pid.to_string();
                                }
                                start_stream(state, pid.to_string(), "Desktop".to_string(), None, None);
                            }
                            Err(err) => {
                                state.write().error = err;
                            }
                        }
                    },
                    "清除旧授权并重连"
                }
            }
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| {
                    let mut st = state.write();
                    clear_host_passwords(&mut st);
                    st.navigate_back_home();
                },
                "关闭"
            }
        }
    }
}

pub(super) fn spawn_route_op(
    mut state: Signal<MatteUiState>,
    work: impl FnOnce(&AtomicBool) -> Result<RouteOpResult, String> + Send + 'static,
) {
    let (tx, serial, cancel) = {
        let mut s = state.write();
        if s.route_op_busy {
            return;
        }
        s.route_op_busy = true;
        s.route_op_serial = s.route_op_serial.wrapping_add(1);
        let cancel = Arc::new(AtomicBool::new(false));
        s.route_op_cancel = Some(cancel.clone());
        (s.tx.clone(), s.route_op_serial, cancel)
    };
    std::thread::spawn(move || {
        let result = work(&cancel);
        let _ = tx.send(UiEvent::RouteOpFinished { serial, result });
    });
}

pub(super) fn render_device_routes_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let profile_id = s.selected_device().and_then(|d| d.id.clone()).unwrap_or_default();
    let list = s.device_routes.clone();
    let fixed = s.device_routes_fixed;
    let route_busy = s.route_op_busy;
    let add_addr = s.route_add_addr.clone();
    let add_label = s.route_add_label.clone();
    drop(s);

    let pid_mode = profile_id.clone();
    let pid_add = profile_id.clone();

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-banner",
                span {
                    if fixed { "模式：固定当前默认线路" } else { "模式：自动选线（当前线路优先）" }
                }
                button {
                    r#type: "button",
                    class: "p-text-button",
                    disabled: route_busy,
                    onclick: move |_| {
                        let pid = pid_mode.clone();
                        let next_fixed = !fixed;
                        spawn_route_op(state, move |cancel| {
                            routes::set_fixed(&pid, next_fixed, cancel)?;
                            Ok(RouteOpResult::FixedChanged { fixed: next_fixed })
                        });
                    },
                    if fixed { "切换为自动选线" } else { "固定当前线路" }
                }
            }
            for route in list {
                {
                    let rid = route.id;
                    let pid_act = profile_id.clone();
                    let pid_del = profile_id.clone();
                    let pid_ren = profile_id.clone();
                    let rename_active = state.read().route_rename_id == Some(rid);
                    let rename_val = state.read().route_rename_label.clone();
                    let initial_label = route.label.clone();
                    let kind = match route.kind {
                        RouteKind::Direct => "直连",
                        RouteKind::Invite => "邀请",
                    };
                    let desc = route
                        .address
                        .as_deref()
                        .filter(|a| !a.contains("://"))
                        .unwrap_or("PiuLink 邀请");
                    let label = if route.label.trim().is_empty() { kind.to_string() } else { route.label.clone() };
                    rsx! {
                        div { class: "p-setting-row",
                            span {
                                strong {
                                    "{label} · {kind}"
                                    if route.active {
                                        span { class: "p-badge", " 默认" }
                                    }
                                }
                                small { "{desc}" }
                                if rename_active {
                                    div { class: "p-inline-actions", style: "margin-top: 6px;",
                                        input {
                                            class: "p-field",
                                            style: "width: 180px;",
                                            placeholder: "输入新的线路名称",
                                            value: "{rename_val}",
                                            oninput: move |e| state.write().route_rename_label = e.value(),
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-primary",
                                            disabled: route_busy,
                                            onclick: move |_| {
                                                let pid = pid_ren.clone();
                                                let next_label = state.read().route_rename_label.trim().to_string();
                                                spawn_route_op(state, move |cancel| {
                                                    let next = routes::rename(&pid, rid, &next_label, cancel)?;
                                                    Ok(RouteOpResult::Renamed { routes: next })
                                                });
                                            },
                                            "保存"
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-secondary",
                                            onclick: move |_| {
                                                let mut s = state.write();
                                                s.route_rename_id = None;
                                                s.route_rename_label.clear();
                                            },
                                            "取消"
                                        }
                                    }
                                }
                            }
                            div { class: "p-inline-actions",
                                if !rename_active {
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-secondary",
                                        disabled: route_busy,
                                        onclick: move |_| {
                                            let mut s = state.write();
                                            s.route_rename_id = Some(rid);
                                            s.route_rename_label = initial_label.clone();
                                        },
                                        "重命名"
                                    }
                                }
                                if !route.active {
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-secondary",
                                        disabled: route_busy,
                                        onclick: move |_| {
                                            let pid = pid_act.clone();
                                            spawn_route_op(state, move |cancel| {
                                                routes::activate(&pid, rid, cancel)?;
                                                let (next, f) = routes::list(&pid)?;
                                                Ok(RouteOpResult::Activated { routes: next, fixed: f })
                                            });
                                        },
                                        if route_busy { "处理中…" } else { "设为主线" }
                                    }
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-danger",
                                        disabled: route_busy,
                                        onclick: move |_| {
                                            let pid = pid_del.clone();
                                            spawn_route_op(state, move |cancel| {
                                                let next = routes::remove(&pid, rid, cancel)?;
                                                Ok(RouteOpResult::Removed { routes: next })
                                            });
                                        },
                                        "删除"
                                    }
                                }
                            }
                        }
                    }
                }
            }
            div { class: "p-divider-label", span { "添加备用线路" } }
            label { class: "p-form-field", "地址或邀请链接" }
            input {
                class: "p-field",
                placeholder: "例如 192.168.1.26 或 https://.../piulink/join#...",
                value: "{add_addr}",
                oninput: move |e| { state.write().route_add_addr = e.value(); },
            }
            label { class: "p-form-field", "线路名称（可选）" }
            input {
                class: "p-field",
                placeholder: "例如 客厅 Wi-Fi",
                value: "{add_label}",
                oninput: move |e| { state.write().route_add_label = e.value(); },
            }
            button {
                r#type: "button",
                class: "p-btn p-primary p-wide",
                disabled: route_busy,
                onclick: move |_| {
                    let (addr, label) = {
                        let st = state.read();
                        (st.route_add_addr.trim().to_string(), st.route_add_label.trim().to_string())
                    };
                    if addr.is_empty() {
                        announce(state, "请输入线路地址或邀请链接");
                        return;
                    }
                    let pid = pid_add.clone();
                    spawn_route_op(state, move |cancel| {
                        let next = routes::add(&pid, &addr, &label, cancel)?;
                        Ok(RouteOpResult::Added { routes: next })
                    });
                },
                if route_busy { "处理中…" } else { "添加备用线路" }
            }
        }
    }
}

pub(super) fn render_edit_device_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let target = s.selected_device().and_then(|d| d.id.clone()).unwrap_or_default();
    let name_val = s.edit_name_input.clone();
    let addr_val = s.edit_addr_input.clone();
    let err = s.edit_error.clone();
    let busy = s.busy;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            label { class: "p-form-field", "设备名称" }
            input {
                class: "p-field",
                value: "{name_val}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.edit_name_input = e.value();
                    st.edit_error.clear();
                },
            }
            label { class: "p-form-field", "地址或连接目标" }
            input {
                class: "p-field",
                value: "{addr_val}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.edit_addr_input = e.value();
                    st.edit_error.clear();
                },
            }
            if !err.is_empty() {
                p { class: "p-form-error", "{err}" }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| { state.write().navigate_back_home(); },
                "取消"
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                disabled: busy || target.is_empty(),
                title: String::from(if target.is_empty() { "未选中设备" } else if busy { "当前有其他操作正在进行" } else { "保存修改" }),
                onclick: move |_| {
                    let (name, addr) = {
                        let st = state.read();
                        (
                            st.edit_name_input.trim().to_string(),
                            st.edit_addr_input.trim().to_string(),
                        )
                    };
                    if name.is_empty() {
                        state.write().edit_error = "请填写设备名称。".to_string();
                        return;
                    }
                    spawn_action(state, Action::Edit(target.clone(), name, addr), "正在保存设备修改…");
                },
                "保存修改"
            }
        }
    }
}

pub(super) fn render_unlock_credential_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let target = s.selected_device().and_then(|d| d.id.clone()).unwrap_or_default();
    let has_saved = s
        .selected_device()
        .is_some_and(|d| d.has_unlock_credential);
    let unlock_val = s.edit_unlock_input.clone();
    let err = s.edit_error.clone();
    let busy = s.busy;
    drop(s);
    let target_clear = target.clone();

    rsx! {
        div { class: "p-modal-body",
            p { class: "p-note", style: "margin-top: 0;",
                if has_saved {
                    "已为此设备在本机加密保存锁屏密码或 PIN（支持 Windows / Linux / macOS）。发起远控遇到锁屏时将自动解锁；未锁屏时不会发送按键。你也可以在下方重新输入并点击「立即解锁」。"
                } else {
                    "输入这台电脑的系统登录密码或 PIN（支持 Windows / Linux / macOS）即可远程解锁当前锁屏桌面；点击「保存并解锁」会将密码使用当前系统用户 DPAPI 加密存储在本地，后续远控自动解锁。"
                }
            }
            label { class: "p-form-field", "系统登录密码或 PIN" }
            input {
                r#type: "password",
                class: "p-field",
                placeholder: if has_saved { "输入密码以立即解锁或更新（当前已保存）" } else { "输入远程电脑的系统登录密码或 PIN" },
                value: "{unlock_val}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.edit_unlock_input = e.value();
                    st.edit_error.clear();
                },
            }
            if !err.is_empty() {
                p { class: "p-form-error", "{err}" }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| {
                    let mut st = state.write();
                    clear_host_passwords(&mut st);
                    st.navigate_back_home();
                },
                "取消"
            }
            if has_saved {
                button {
                    r#type: "button",
                    class: "p-btn p-danger",
                    disabled: busy || target.is_empty(),
                    onclick: move |_| {
                        let mut st = state.write();
                        clear_host_passwords(&mut st);
                        drop(st);
                        spawn_action(
                            state,
                            Action::SetUnlockCredential {
                                id: target_clear.clone(),
                                credential: None,
                            },
                            "正在清除解锁密码…",
                        );
                    },
                    "清除密码"
                }
            }
            {
                let target_now = target.clone();
                let use_saved_only = has_saved && unlock_val.is_empty();
                rsx! {
                    button {
                        r#type: "button",
                        class: if use_saved_only { "p-btn p-primary" } else { "p-btn p-ghost" },
                        disabled: busy || target_now.is_empty() || (unlock_val.is_empty() && !has_saved),
                        onclick: move |_| {
                            let cred = {
                                let mut st = state.write();
                                let val = Zeroizing::new(st.edit_unlock_input.clone());
                                clear_host_passwords(&mut st);
                                val
                            };
                            if cred.is_empty() && !has_saved {
                                state.write().edit_error = "请输入系统登录密码或 PIN。".to_string();
                                return;
                            }
                            let status = if cred.is_empty() {
                                "正在使用已保存密码解锁远程桌面…"
                            } else {
                                "正在发送解锁指令…"
                            };
                            spawn_action(
                                state,
                                Action::UnlockRemote {
                                    id: target_now.clone(),
                                    credential: cred,
                                    save: false,
                                },
                                status,
                            );
                        },
                        if use_saved_only { "使用已保存密码解锁" } else { "仅立即解锁" }
                    }
                }
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                disabled: busy || target.is_empty() || unlock_val.is_empty(),
                onclick: move |_| {
                    let cred = {
                        let mut st = state.write();
                        let val = Zeroizing::new(st.edit_unlock_input.clone());
                        clear_host_passwords(&mut st);
                        val
                    };
                    if cred.is_empty() {
                        state.write().edit_error = "请输入系统登录密码或 PIN。".to_string();
                        return;
                    }
                    spawn_action(
                        state,
                        Action::UnlockRemote {
                            id: target.clone(),
                            credential: cred,
                            save: true,
                        },
                        "正在保存并解锁远程桌面…",
                    );
                },
                "保存并解锁"
            }
        }
    }
}

pub(super) fn send_prompt_decision(
    mut state: Signal<MatteUiState>,
    decision: &'static str,
    password: Option<Zeroizing<String>>,
) {
    let mut st = state.write();
    let keep_auth_open = decision == "password"
        && st
            .pending_prompt
            .as_ref()
            .is_some_and(|p| p.prompt.kind == "authorize");
    if keep_auth_open {
        let mut to_save: Option<(String, Zeroizing<String>)> = None;
        let mut to_remove: Option<String> = None;
        let key = st.pending_prompt.as_ref()
            .map(|p| st.prompt_password_key(p.serial, &p.prompt.host));
        if let (Some(p), Some(host_key)) = (st.pending_prompt.as_mut(), key) {
            let remember = p.remember_password;
            p.password_input.zeroize();
            if let Some(ref pwd) = password {
                if remember && !pwd.trim().is_empty() {
                    to_save = Some((host_key, Zeroizing::new(pwd.trim().to_string())));
                } else {
                    to_remove = Some(host_key);
                }
            }
            if let Some(tx) = p.reply.take() {
                let _ = tx.send(Answer {
                    id: p.prompt.id,
                    decision,
                    password: password.map(|s| s.to_string()),
                    sequence: None,
                    text: None,
                    applied: false,
                });
            }
        }
        if let Some(pair) = to_save {
            st.pending_remember_password = Some(pair);
        } else if let Some(host_key) = to_remove {
            st.pending_remember_password = None;
            if let Ok(store) = crate::devices::password_store::PasswordStore::local() {
                store.remove(&host_key);
            }
        }
        clear_host_passwords(&mut st);
        return;
    }
    let mut should_cancel_active = false;
    if let Some(mut p) = st.pending_prompt.take() {
        p.password_input.zeroize();
        if let Some(tx) = p.reply.take() {
            let _ = tx.send(Answer {
                id: p.prompt.id,
                decision,
                password: password.map(|s| s.to_string()),
                sequence: None,
                text: None,
                applied: false,
            });
        } else if decision == "cancel" {
            should_cancel_active = true;
        }
    }
    if should_cancel_active {
        if let Some(flag) = st.active_cancel.as_ref() {
            flag.store(true, Ordering::Release);
        }
    }
    clear_host_passwords(&mut st);
    st.modal = ModalKind::None;
}

pub(super) fn render_auth_prompt_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let Some(pending) = s.pending_prompt.as_ref() else {
        return rsx! {};
    };
    let kind = pending.prompt.kind.clone();
    let host = pending.prompt.host.clone();
    let fp = pending.prompt.fingerprint.clone();
    let status = pending.prompt.status.clone();
    let pwd = pending.password_input.clone();
    let remember_pwd = pending.remember_password;
    let verifying = pending.reply.is_none();
    drop(s);

    if kind == "authorize" {
        let fp_short: String = fp.chars().take(24).collect();
        let pwd_error = if status.starts_with("PasswordRejected") {
            Some(prompt_status_text(&status))
        } else {
            None
        };
        let submit_disabled = verifying || pwd.is_empty();
        rsx! {
            div { class: "p-modal-body",
                div { class: "p-auth-card",
                    div { class: "p-auth-status-pill", role: "status",
                        Icon { kind: IconKind::LoaderCircle, size: 16, class: "p-spinner" }
                        span { "正在等待主机确认…" }
                    }
                    div { class: "p-auth-host-badge",
                        Icon { kind: IconKind::Shield, size: 18 }
                        span {
                            strong { "{host}" }
                            if !fp_short.is_empty() {
                                small { "指纹 {fp_short}…" }
                            }
                        }
                    }
                    div { class: "p-divider-label",
                        span { "或输入主机连接密码直接进入" }
                    }
                    div { class: "p-auth-pwd-row",
                        input {
                            id: "p-auth-pwd",
                            class: "p-field",
                            r#type: "password",
                            autocomplete: "off",
                            placeholder: "输入主机连接密码",
                            disabled: verifying,
                            value: "{pwd.as_str()}",
                            oninput: move |e| {
                                if let Some(p) = state.write().pending_prompt.as_mut() {
                                    p.password_input = Zeroizing::new(e.value());
                                }
                            },
                            onkeydown: move |e| {
                                if e.key() == Key::Enter {
                                    let p = state
                                        .read()
                                        .pending_prompt
                                        .as_ref()
                                        .filter(|x| x.reply.is_some() && !x.password_input.is_empty())
                                        .map(|x| x.password_input.clone());
                                    if let Some(pwd_val) = p {
                                        send_prompt_decision(state, "password", Some(pwd_val));
                                    }
                                }
                            },
                        }
                        if let Some(err_text) = pwd_error {
                            p { class: "p-form-error", role: "alert", style: "margin:0", "{err_text}" }
                        }
                        label {
                            class: "p-check-row",
                            style: "display:flex;align-items:center;gap:8px;font-size:12.5px;color:var(--piu-text-secondary);cursor:pointer;user-select:none;",
                            input {
                                r#type: "checkbox",
                                id: "p-auth-remember-pwd",
                                checked: remember_pwd,
                                disabled: verifying,
                                onchange: move |e| {
                                    if let Some(p) = state.write().pending_prompt.as_mut() {
                                        p.remember_password = e.checked();
                                    }
                                },
                            }
                            span { "记住密码（本地 DPAPI 加密保存，下次自动验证）" }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-primary p-wide",
                            disabled: submit_disabled,
                            onclick: move |_| {
                                let p = state
                                    .read()
                                    .pending_prompt
                                    .as_ref()
                                    .map(|x| x.password_input.clone())
                                    .unwrap_or_default();
                                send_prompt_decision(state, "password", Some(p));
                            },
                            if verifying { "正在验证密码…" } else { "使用密码直接进入" }
                        }
                    }
                }
            }
            div { class: "p-modal-foot",
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    onclick: move |_| send_prompt_decision(state, "cancel", None),
                    "取消连接"
                }
            }
        }
    } else if kind == "compare" {
        let prefix: String = fp.chars().take(16).collect();
        rsx! {
            div { class: "p-modal-body",
                p { "请在对方电脑的「允许连接本机」中核对主机标识是否一致：" }
                div { class: "p-banner",
                    Icon { kind: IconKind::Shield, size: 17 }
                    span {
                        strong { "{host}" }
                        small { " · 标识 {prefix}" }
                    }
                }
            }
            div { class: "p-modal-foot",
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    onclick: move |_| send_prompt_decision(state, "cancel", None),
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| send_prompt_decision(state, "approve", None),
                    "一致，继续连接"
                }
            }
        }
    } else {
        let body = if kind == "streamReplace" {
            "远端已有其他串流应用正在运行。是否结束它并打开所选应用？"
        } else {
            "应用新的屏幕设置需要重启当前远端串流会话，确认继续吗？"
        };
        rsx! {
            div { class: "p-modal-body",
                p { "{body}" }
            }
            div { class: "p-modal-foot",
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    onclick: move |_| send_prompt_decision(state, "cancel", None),
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| send_prompt_decision(state, "approve", None),
                    "确认继续"
                }
            }
        }
    }
}
