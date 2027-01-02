use dioxus::prelude::*;
use std::collections::BTreeSet;
use std::num::NonZeroU16;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc as tokio_mpsc;
use uuid::Uuid;

use crate::native_files::{
    download_remote_file_on, list_remote_dir_on, list_remote_roots_on, FileSession,
};
use crate::commands::{Application, Action};
use crate::matte_icons::{Icon, IconKind};
use crate::ssh::{self, Profile as SshProfile, Session as SshSession};
use crate::window::files;

use super::actions::*;
use super::modals_info::*;
use super::state::*;
use super::types::*;

use super::home::ssh_store;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AppCategory {
    Desktop,
    Game,
    Tool,
    Other,
}

pub(super) fn classify_app(name: &str) -> AppCategory {
    let lower = name.to_lowercase();
    if lower.contains("desktop") || lower.contains("桌面") || lower == "windows" {
        AppCategory::Desktop
    } else if lower.contains("steam")
        || lower.contains("epic")
        || lower.contains("xbox")
        || lower.contains("playnite")
        || lower.contains("game")
        || lower.contains("游戏")
    {
        AppCategory::Game
    } else if lower.contains("terminal")
        || lower.contains("powershell")
        || lower.contains("cmd")
        || lower.contains("code")
        || lower.contains("studio")
    {
        AppCategory::Tool
    } else {
        AppCategory::Other
    }
}

pub(super) fn app_monogram(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "A".to_string())
}

pub(super) fn render_apps_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.apps_modal_device().cloned();
    let target = s.apps_modal_target();
    let profile_uuid = dev.as_ref().and_then(|d| d.id.as_deref()).and_then(|id| id.parse::<Uuid>().ok());
    let host_id = s.app_host_id.clone().unwrap_or_default();
    let fav_set: BTreeSet<u32> = dev
        .as_ref()
        .and_then(|d| d.favorite_apps.as_ref())
        .and_then(|map| map.get(&host_id))
        .cloned()
        .unwrap_or_default();
    let recent_names: Vec<String> = dev
        .as_ref()
        .and_then(|d| d.recent_apps.as_ref())
        .map(|list| list.iter().map(|a| a.name.to_lowercase()).collect())
        .unwrap_or_default();
    let filter = s.app_filter;
    let tab_gen = s.tab_transition_gen;
    let search = s.app_search.trim().to_lowercase();
    let mut apps: Vec<Application> = s
        .apps
        .iter()
        .filter(|app| {
            let match_q = search.is_empty() || app.name.to_lowercase().contains(&search);
            let match_tab = match filter {
                AppFilter::All => true,
                AppFilter::Recent => recent_names.contains(&app.name.to_lowercase()),
                AppFilter::Favorites => app.id.is_some_and(|id| fav_set.contains(&id)),
            };
            match_q && match_tab
        })
        .cloned()
        .collect();
    apps.sort_by_key(|app| {
        let is_fav = app.id.is_some_and(|id| fav_set.contains(&id));
        let is_desktop = classify_app(&app.name) == AppCategory::Desktop;
        let is_recent = recent_names.contains(&app.name.to_lowercase());
        (!is_fav, !is_desktop, !is_recent, app.name.to_lowercase())
    });
    let busy = s.busy;
    drop(s);

    let is_local_target = dev.as_ref().map(is_local_machine_device).unwrap_or_else(|| {
        let t = target.trim();
        !t.is_empty()
            && (t.eq_ignore_ascii_case("localhost")
                || t == "127.0.0.1"
                || t == "::1"
                || crate::devices::is_self_host_address(t))
    });
    let dev_display_name = dev
        .as_ref()
        .map(|d| d.name.clone())
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| target.clone());
    let t_quit = target.clone();
    let t_refresh = target.clone();

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-app-toolbar",
                input {
                    class: "p-field",
                    placeholder: "搜索远端应用或工作区…",
                    value: "{state.read().app_search}",
                    oninput: move |e| { state.write().app_search = e.value(); },
                }
                div { class: "p-tabs",
                    button {
                        r#type: "button",
                        class: if filter == AppFilter::All { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_app_filter(AppFilter::All); },
                        "全部"
                    }
                    button {
                        r#type: "button",
                        class: if filter == AppFilter::Recent { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_app_filter(AppFilter::Recent); },
                        "最近"
                    }
                    button {
                        r#type: "button",
                        class: if filter == AppFilter::Favorites { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_app_filter(AppFilter::Favorites); },
                        "收藏"
                    }
                }
            }
            if apps.is_empty() {
                div {
                    key: "apps-tab-{tab_gen}",
                    class: "p-empty-state pl-tab-panel",
                    Icon { kind: IconKind::LayoutGrid, size: 28 }
                    p { "没有匹配的远端应用" }
                }
            } else {
                div {
                    key: "apps-tab-{tab_gen}",
                    class: "p-app-grid pl-tab-panel",
                    for app in apps {
                        {
                            let app_name = app.name.clone();
                            let app_id = app.id;
                            let t_launch = target.clone();
                            let confirm_name = dev_display_name.clone();
                            let is_fav = app.id.is_some_and(|id| fav_set.contains(&id));
                            let is_recent = recent_names.contains(&app.name.to_lowercase());
                            let hid = host_id.clone();
                            let cat = classify_app(&app.name);
                            let badge_cls = match cat {
                                AppCategory::Desktop => "p-app-badge is-desktop",
                                AppCategory::Game => "p-app-badge is-game",
                                AppCategory::Tool => "p-app-badge is-tool",
                                AppCategory::Other => "p-app-badge",
                            };
                            let subtitle = if is_fav {
                                "已收藏 · 点击直连"
                            } else if is_recent {
                                "最近使用"
                            } else {
                                match cat {
                                    AppCategory::Desktop => "完整桌面环境",
                                    AppCategory::Game => "游戏平台",
                                    AppCategory::Tool => "效率与工具",
                                    AppCategory::Other => "远端应用",
                                }
                            };
                            let mono = app_monogram(&app.name);
                            rsx! {
                                div { class: "p-app-tile pl-interactive",
                                    button {
                                        r#type: "button",
                                        class: "p-app-launch",
                                        disabled: busy,
                                        onclick: move |_| {
                                            if is_local_target {
                                                state.write().navigate_to_modal(ModalKind::SelfStreamConfirm {
                                                    target: t_launch.clone(),
                                                    name: confirm_name.clone(),
                                                    app_name: Some(app_name.clone()),
                                                    app_id,
                                                });
                                            } else {
                                                start_stream(state, t_launch.clone(), app_name.clone(), app_id, None);
                                            }
                                        },
                                        div { class: "{badge_cls}",
                                            match cat {
                                                AppCategory::Desktop => rsx! { Icon { kind: IconKind::Monitor, size: 18 } },
                                                AppCategory::Game => rsx! { Icon { kind: IconKind::Gamepad2, size: 18 } },
                                                AppCategory::Tool => rsx! { Icon { kind: IconKind::Terminal, size: 18 } },
                                                AppCategory::Other => rsx! { span { "{mono}" } },
                                            }
                                        }
                                        div { class: "p-app-info",
                                            strong { "{app.name}" }
                                            small { "{subtitle}" }
                                        }
                                        span { class: "p-app-arrow",
                                            Icon { kind: IconKind::ArrowUpRight, size: 15 }
                                        }
                                    }
                                    if let (Some(pid), Some(aid)) = (profile_uuid, app_id) {
                                        if !hid.is_empty() {
                                            div { class: "p-app-actions",
                                                button {
                                                    r#type: "button",
                                                    class: if is_fav { "p-icon-button p-star-btn is-fav" } else { "p-icon-button p-star-btn" },
                                                    "aria-label": if is_fav { "取消收藏" } else { "收藏应用" },
                                                    disabled: busy,
                                                    onclick: move |_| {
                                                        spawn_action(
                                                            state,
                                                            Action::SetAppFavorite {
                                                                profile: pid,
                                                                host_id: hid.clone(),
                                                                app_id: aid,
                                                                favorite: !is_fav,
                                                            },
                                                            "正在保存应用收藏…",
                                                        );
                                                    },
                                                    Icon { kind: IconKind::Star, size: 15, filled: is_fav }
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
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-danger",
                disabled: busy,
                onclick: move |_| spawn_action(state, Action::Quit(t_quit.clone()), "正在关闭远端应用…"),
                Icon { kind: IconKind::Power, size: 15 }
                span { "关闭远端应用" }
            }
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                disabled: busy,
                onclick: move |_| spawn_action(state, Action::Apps(t_refresh.clone()), "正在刷新应用列表…"),
                Icon { kind: IconKind::RefreshCw, size: 15 }
                span { "刷新" }
            }
        }
    }
}

pub(super) fn render_displays_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let displays = s.displays_for_selected().to_vec();
    let dev = s.selected_device().cloned();
    let current_disp = s
        .draft_display
        .clone()
        .or_else(|| dev.as_ref().and_then(|d| d.display_id.clone()));
    let busy = s.busy;
    let can_reconfigure = s.can_reconfigure_active_stream();
    let streaming_selected = s.is_streaming_selected_device();
    drop(s);

    let dev_id = dev.as_ref().and_then(|d| d.id.clone()).unwrap_or_default();
    let dev_target = dev.as_ref().map(|d| d.target().to_owned()).unwrap_or_default();
    let dev_settings = resolve_display_modal_settings(
        dev.as_ref(),
        crate::devices::load_default_stream_settings,
    );
    let dev_id_auto = dev_id.clone();
    let dev_target_auto = dev_target.clone();
    let dev_settings_auto = dev_settings.clone();
    let action_disabled = if streaming_selected { !can_reconfigure } else { busy } || dev_id.is_empty();

    rsx! {
        div { class: "p-modal-body",
            button {
                r#type: "button",
                class: "p-list-item",
                disabled: action_disabled,
                onclick: move |_| {
                    if can_reconfigure {
                        {
                            let mut st = state.write();
                            st.settings_use_global_default = false;
                            st.sync_draft_from_selected();
                            st.draft_display = None;
                            if st.privacy_target.as_deref() == Some(dev_target_auto.as_str()) {
                                st.privacy_target = None;
                            }
                            st.navigate_to_modal(ModalKind::Settings);
                        }
                        apply_active_stream_reconfigure(state);
                    } else {
                        {
                            let mut st = state.write();
                            st.draft_display = None;
                            if st.privacy_target.as_deref() == Some(dev_target_auto.as_str()) {
                                st.privacy_target = None;
                            }
                        }
                        spawn_action(
                            state,
                            Action::Configure(dev_id_auto.clone(), dev_settings_auto.clone(), None),
                            "正在保存显示器设置…",
                        );
                    }
                },
                Icon { kind: IconKind::Monitor, size: 17 }
                span {
                    strong {
                        "自动选择显示器"
                        if current_disp.is_none() {
                            span { class: "p-badge", " 当前" }
                        }
                    }
                    small { "跟随远端主机默认主屏" }
                }
                Icon { kind: IconKind::ChevronRight, size: 16 }
            }
            for disp in displays {
                {
                    let did = disp.device_id.clone();
                    let is_curr = current_disp.as_deref() == Some(did.as_str());
                    let pid = dev_id.clone();
                    let target_for_disp = dev_target.clone();
                    let stgs = dev_settings.clone();
                    let mut meta_parts: Vec<String> = Vec::new();
                    if let (Some(w), Some(h)) = (disp.width, disp.height) {
                        meta_parts.push(format!("{w}x{h}"));
                    }
                    if let Some(scale) = disp.scale_percent {
                        meta_parts.push(format!("{scale}%"));
                    }
                    meta_parts.push(disp.device_id.clone());
                    let subtitle = meta_parts.join(" · ");
                    let kind_badge = if disp.is_virtual { " 虚拟屏" } else { " 物理屏" };
                    rsx! {
                        button {
                            r#type: "button",
                            class: "p-list-item",
                            disabled: action_disabled,
                            onclick: move |_| {
                                if can_reconfigure {
                                    {
                                        let mut st = state.write();
                                        st.settings_use_global_default = false;
                                        st.sync_draft_from_selected();
                                        st.draft_display = Some(did.clone());
                                        if st.privacy_target.as_deref() == Some(target_for_disp.as_str()) {
                                            st.privacy_target = None;
                                        }
                                        st.navigate_to_modal(ModalKind::Settings);
                                    }
                                    apply_active_stream_reconfigure(state);
                                } else {
                                    {
                                        let mut st = state.write();
                                        st.draft_display = Some(did.clone());
                                        if st.privacy_target.as_deref() == Some(target_for_disp.as_str()) {
                                            st.privacy_target = None;
                                        }
                                    }
                                    spawn_action(
                                        state,
                                        Action::Configure(pid.clone(), stgs.clone(), Some(did.clone())),
                                        "正在保存显示器设置…",
                                    );
                                }
                            },
                            Icon { kind: IconKind::Monitor, size: 17 }
                            span {
                                strong {
                                    "{disp.name}"
                                    span { class: "p-badge", "{kind_badge}" }
                                    if disp.is_primary {
                                        span { class: "p-badge", " 主屏" }
                                    }
                                    if is_curr {
                                        span { class: "p-badge", " 当前" }
                                    }
                                }
                                small { "{subtitle}" }
                            }
                            Icon { kind: IconKind::ChevronRight, size: 16 }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn start_ssh_worker(mut state: Signal<MatteUiState>, profile: SshProfile, dev_uuid: Option<Uuid>) {
    let tx = state.read().tx.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let (in_tx, mut in_rx) = tokio_mpsc::unbounded_channel::<Vec<u8>>();
    let session_id = {
        let mut s = state.write();
        s.disconnect_ssh();
        s.ssh_lines.clear();
        s.ssh_connecting = true;
        s.ssh_connected = false;
        s.ssh_pending_trust = None;
        s.ssh_status = "正在建立加密 SSH 会话…".to_string();
        s.ssh_input_tx = Some(SshInputChannel(in_tx));
        s.ssh_cancel = Some(cancel.clone());
        s.ssh_serial
    };
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
            let _ = tx.send(UiEvent::SshStatus {
                session: session_id,
                connected: false,
                message: "无法创建 SSH 运行时。".to_string(),
                trust_required: None,
            });
            return;
        };
        rt.block_on(async move {
            let store = match ssh_store() {
                Ok(s) => s,
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            if let Some(uid) = dev_uuid {
                let _ = store.save_profile(uid, &profile);
            }
            let pin = match store.host_pin(&profile) {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let identity = match store.device_identity() {
                Ok(i) => i,
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let session = match SshSession::connect(&profile, pin.as_ref(), &identity, &cancel).await {
                Ok(s) => s,
                Err(ssh::Error::TrustRequired(new_pin)) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: format!("请核对主机密钥指纹：{}", new_pin.fingerprint()),
                        trust_required: Some((profile, new_pin)),
                    });
                    return;
                }
                Err(e) => {
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let mut terminal = match session.open_terminal(80, 24, &cancel).await {
                Ok(t) => t,
                Err(e) => {
                    let _ = session.close(&AtomicBool::new(false)).await;
                    let _ = tx.send(UiEvent::SshStatus {
                        session: session_id,
                        connected: false,
                        message: e.to_string(),
                        trust_required: None,
                    });
                    return;
                }
            };
            let _ = tx.send(UiEvent::SshStatus {
                session: session_id,
                connected: true,
                message: format!("已连接 {}@{}", profile.user(), profile.endpoint()),
                trust_required: None,
            });
            let mut parser = vt100::Parser::new(
                NonZeroU16::new(24).unwrap(),
                NonZeroU16::new(80).unwrap(),
                500,
            );
            loop {
                tokio::select! {
                    maybe_bytes = in_rx.recv() => match maybe_bytes {
                        Some(bytes) => {
                            if terminal.send(&bytes, &cancel).await.is_err() {
                                break;
                            }
                        }
                        None => break,
                    },
                    ev = terminal.read(&cancel) => match ev {
                        Ok(ssh::TerminalEvent::Output(bytes)) | Ok(ssh::TerminalEvent::ErrorOutput(bytes)) => {
                            parser.process(&bytes);
                            let screen = parser.screen().contents();
                            let _ = tx.send(UiEvent::SshOutput(session_id, screen));
                        }
                        Ok(ssh::TerminalEvent::Exit(_)) | Ok(ssh::TerminalEvent::Closed) | Err(_) => break,
                    }
                }
            }
            let _ = terminal.close(&AtomicBool::new(false)).await;
            let _ = session.close(&AtomicBool::new(false)).await;
            let _ = tx.send(UiEvent::SshStatus {
                session: session_id,
                connected: false,
                message: "SSH 会话已断开".to_string(),
                trust_required: None,
            });
        });
    });
}

pub(super) fn render_ssh_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.selected_device().cloned();
    let dev_name = dev.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "主机".to_string());
    let dev_id = dev.as_ref().and_then(|d| d.id.clone());
    let host_val = s.ssh_host.clone();
    let port_val = s.ssh_port.clone();
    let user_val = s.ssh_user.clone();
    let connected = s.ssh_connected;
    let connecting = s.ssh_connecting;
    let status = s.ssh_status.clone();
    let trust = s.ssh_pending_trust.clone();
    let forget = s.ssh_pending_forget.clone();
    let lines = s.ssh_lines.join("\n");
    let cmd_val = s.ssh_cmd.clone();
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-grid-2",
                div {
                    label { class: "p-form-field", "SSH 主机" }
                    input {
                        class: "p-field",
                        disabled: connected || connecting,
                        value: "{host_val}",
                        oninput: move |e| { state.write().ssh_host = e.value(); },
                    }
                }
                div {
                    label { class: "p-form-field", "端口" }
                    input {
                        class: "p-field",
                        disabled: connected || connecting,
                        value: "{port_val}",
                        oninput: move |e| { state.write().ssh_port = e.value(); },
                    }
                }
            }
            label { class: "p-form-field", "SSH 用户名" }
            input {
                class: "p-field",
                disabled: connected || connecting,
                placeholder: "例如 Administrator 或 piulink",
                value: "{user_val}",
                oninput: move |e| { state.write().ssh_user = e.value(); },
            }
            if !status.is_empty() {
                div { class: "p-banner",
                    Icon { kind: IconKind::Terminal, size: 16 }
                    span { "{status}" }
                }
            }
            if !connected && !connecting && trust.is_none() {
                if let Some((profile, old)) = forget {
                    div { class: "p-banner",
                        span { "移除 {old.endpoint()} 的已保存指纹 {old.fingerprint()}？请先向主机管理员核实变更。" }
                        button {
                            r#type: "button", class: "p-btn p-secondary",
                            onclick: move |_| {
                                state.write().ssh_pending_forget = None;
                                let result = ssh_store().and_then(|store| {
                                    if store.host_pin(&profile)?.as_ref() == Some(&old) {
                                        store.forget_host_key(&profile)?;
                                        Ok(true)
                                    } else {
                                        Ok(false)
                                    }
                                });
                                match result {
                                    Ok(true) => announce(state, "旧指纹已移除。请重新连接并核对新指纹。"),
                                    Ok(false) => announce(state, "指纹已变化，请重新核对。"),
                                    Err(err) => announce(state, err.to_string()),
                                }
                            },
                            "确认移除"
                        }
                        button { r#type: "button", class: "p-btn p-ghost",
                            onclick: move |_| { state.write().ssh_pending_forget = None; }, "取消" }
                    }
                } else {
                    button {
                        r#type: "button", class: "p-btn p-ghost",
                        onclick: move |_| {
                            let (host, port, user) = {
                                let st = state.read();
                                (st.ssh_host.clone(), st.ssh_port.trim().parse::<u16>().unwrap_or(0), st.ssh_user.clone())
                            };
                            let result = SshProfile::new(&host, port, &user).and_then(|profile| {
                                Ok(ssh_store()?.host_pin(&profile)?.map(|old| (profile, old)))
                            });
                            match result {
                                Ok(Some(pair)) => { state.write().ssh_pending_forget = Some(pair); }
                                Ok(None) => announce(state, "该地址没有保存的 SSH 主机指纹。"),
                                Err(err) => announce(state, err.to_string()),
                            }
                        },
                        "重置主机指纹"
                    }
                }
            }
            if let Some((prof, pin)) = trust {
                div { class: "p-banner",
                    Icon { kind: IconKind::Shield, size: 16 }
                    span { "是否信任并保存该 SSH 主机指纹？" }
                    button {
                        r#type: "button",
                        class: "p-btn p-primary",
                        onclick: move |_| {
                            match ssh_store() {
                                Ok(store) => {
                                    if let Err(e) = store.remember_host(&prof, &pin) {
                                        announce(state, e.to_string());
                                        return;
                                    }
                                    let uid = dev_id.as_deref().and_then(|v| Uuid::parse_str(v).ok());
                                    start_ssh_worker(state, prof.clone(), uid);
                                }
                                Err(err) => {
                                    announce(state, format!("无法打开 SSH 密钥库：{err}"));
                                }
                            }
                        },
                        "信任并连接"
                    }
                }
            }
            div { class: "p-terminal", style: "margin-top: 12px;",
                div { class: "p-terminal-top",
                    span { "{dev_name}" }
                    small { if connected { "SSH 已连接" } else { "SSH" } }
                }
                pre { class: "p-terminal-log", "{lines}" }
                form {
                    class: "p-terminal-form",
                    onsubmit: move |e| {
                        e.prevent_default();
                        let (cmd, channel) = {
                            let s = state.read();
                            (
                                s.ssh_cmd.clone(),
                                s.ssh_input_tx.clone().filter(|_| s.ssh_connected),
                            )
                        };
                        if let Some(ch) = channel {
                            let mut bytes = cmd.into_bytes();
                            bytes.push(b'\r');
                            if ch.0.send(bytes).is_ok() {
                                state.write().ssh_cmd.clear();
                            } else {
                                let mut st = state.write();
                                st.ssh_connected = false;
                                st.ssh_input_tx = None;
                                drop(st);
                                announce(state, "SSH 连接已断开，命令未发送");
                            }
                        } else {
                            announce(state, "请先连接 SSH 终端");
                        }
                    },
                    label { "$" }
                    input {
                        autocomplete: "off",
                        disabled: !connected,
                        placeholder: if connected { "输入命令并回车…" } else { "连接后输入命令…" },
                        value: "{cmd_val}",
                        oninput: move |e| { state.write().ssh_cmd = e.value(); },
                    }
                }
            }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| {
                    let tx = state.read().tx.clone();
                    std::thread::spawn(move || {
                        let res = ssh_store()
                            .and_then(|s| s.device_identity())
                            .and_then(|id| id.public_key())
                            .map_err(|e| e.to_string());
                        let _ = tx.send(UiEvent::SshPublicKey(res));
                    });
                },
                Icon { kind: IconKind::Copy, size: 15 }
                span { "复制设备公钥" }
            }
            if dev.as_ref().and_then(|d| d.id.as_ref()).is_some() {
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    onclick: move |_| {
                        state.write().modal = ModalKind::Transfer;
                    },
                    "打开文件传输"
                }
            }
            if connected || connecting {
                button {
                    r#type: "button",
                    class: "p-btn p-danger",
                    onclick: move |_| {
                        let mut st = state.write();
                        st.disconnect_ssh();
                        st.ssh_status = "SSH 会话已断开".into();
                    },
                    "断开连接"
                }
            } else {
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| {
                        let (h, p, u, uid) = {
                            let st = state.read();
                            (
                                st.ssh_host.clone(),
                                st.ssh_port.trim().parse::<u16>().ok().filter(|port| *port != 0),
                                st.ssh_user.clone(),
                                st.selected_device()
                                    .and_then(|d| d.id.as_deref())
                                    .and_then(|v| Uuid::parse_str(v).ok()),
                            )
                        };
                        let Some(p) = p else {
                            announce(state, "请输入 1–65535 之间的 SSH 端口");
                            return;
                        };
                        match SshProfile::new(&h, p, &u) {
                            Ok(profile) => start_ssh_worker(state, profile, uid),
                            Err(err) => announce(state, err.to_string()),
                        }
                    },
                    "连接终端"
                }
            }
        }
    }
}

pub(super) fn start_send_paths(mut state: Signal<MatteUiState>, target: String, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    let summary = match files::selection_description(&paths) {
        Ok(desc) => desc,
        Err(err) => {
            announce(state, err);
            return;
        }
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let (id, tx) = {
        let mut st = state.write();
        st.transfer_serial += 1;
        let id = st.transfer_serial;
        st.transfers.push(TransferItem {
            id,
            name: summary.clone(),
            detail: "正在连接文件传输服务…".to_string(),
            progress: 0.0,
            status: TransferStatus::Sending,
            cancel: Arc::clone(&cancel),
        });
        (id, st.tx.clone())
    };
    std::thread::spawn(move || {
        let mut last_progress = 0.0_f64;
        let res = (|| -> Result<(), String> {
            let resolved = crate::devices::routes::resolve_for_stream(&target, &cancel)?;
            let route = resolved.tunnel;
            let tunnel = route.as_ref().and_then(crate::invite::Route::file_route);
            let session = match resolved.paired_peer {
                Some(host) => FileSession::from_paired(host, tunnel)?,
                None => FileSession::open(&resolved.address, tunnel, &cancel)?,
            };
            session.send(&paths, &cancel, |p| {
                let item_ratio = if p.saved {
                    1.0
                } else if p.size == 0 {
                    if p.is_directory { 0.0 } else { 1.0 }
                } else {
                    (p.bytes_sent as f64 / p.size as f64).clamp(0.0, 1.0)
                };
                let pct = if p.total_files <= 1 {
                    item_ratio * 100.0
                } else {
                    (((p.number.saturating_sub(1)) as f64 + item_ratio) / p.total_files as f64)
                        * 100.0
                };
                last_progress = pct;
                let phase = if p.saved {
                    "远端已保存"
                } else if p.is_directory && p.size == 0 {
                    "正在打包目录"
                } else if p.size > 0 && p.bytes_sent >= p.size {
                    "等待远端确认"
                } else {
                    "正在发送"
                };
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: pct,
                    detail: format!("{phase} {}/{} · {}", p.number, p.total_files, p.name),
                    status: TransferStatus::Sending,
                });
            })
        })();
        match res {
            Ok(()) => {
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: 100.0,
                    detail: "远端已确认保存".to_string(),
                    status: TransferStatus::Done,
                });
            }
            Err(err) => {
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: last_progress,
                    detail: err,
                    status: TransferStatus::Failed,
                });
            }
        }
    });
}

fn resolve_companion_host(
    target: &str,
    cancel: &AtomicBool,
) -> Result<(crate::native_session::PairedHost, u16, Option<crate::invite::Route>), String> {
    let resolved = crate::devices::routes::resolve_for_stream(target, cancel)?;
    let route = resolved.tunnel;
    let forwarded_companion = route
        .as_ref()
        .and_then(crate::invite::Route::forwarded_companion_port);
    let host = match resolved.paired_peer {
        Some(host) => host,
        None => crate::native_session::PairedHost::discover_cancellable(
            &resolved.address,
            Some(cancel),
        )?,
    };
    let port = forwarded_companion.unwrap_or_else(|| host.companion_port());
    Ok((host, port, route))
}

pub(super) fn spawn_load_remote_roots(mut state: Signal<MatteUiState>, target: String) {
    if target.trim().is_empty() {
        return;
    }
    let (serial, tx) = {
        let mut s = state.write();
        s.remote_files_serial = s.remote_files_serial.wrapping_add(1);
        let serial = s.remote_files_serial;
        s.remote_files_target = target.clone();
        s.remote_files_loading = true;
        s.remote_files_error.clear();
        (serial, s.tx.clone())
    };
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let result = (|| {
            let (host, port, _route) = resolve_companion_host(&target, &cancel)?;
            list_remote_roots_on(&host, port, &cancel)
        })();
        let _ = tx.send(UiEvent::RemoteRootsLoaded {
            serial,
            target,
            result,
        });
    });
}

pub(super) fn spawn_load_remote_dir(mut state: Signal<MatteUiState>, target: String, path: String) {
    if target.trim().is_empty() || path.trim().is_empty() {
        return;
    }
    let (serial, tx) = {
        let mut s = state.write();
        s.remote_files_serial = s.remote_files_serial.wrapping_add(1);
        let serial = s.remote_files_serial;
        s.remote_files_target = target.clone();
        s.remote_files_loading = true;
        s.remote_files_error.clear();
        (serial, s.tx.clone())
    };
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let result = (|| {
            let (host, port, _route) = resolve_companion_host(&target, &cancel)?;
            list_remote_dir_on(&host, port, &path, &cancel)
        })();
        let _ = tx.send(UiEvent::RemoteDirLoaded {
            serial,
            target,
            result,
        });
    });
}

pub(super) fn start_download_remote_file(
    mut state: Signal<MatteUiState>,
    target: String,
    remote_path: String,
    file_name: String,
    file_size: u64,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    let (id, tx) = {
        let mut st = state.write();
        st.transfer_serial += 1;
        let id = st.transfer_serial;
        st.transfers.push(TransferItem {
            id,
            name: format!("下载 · {file_name}"),
            detail: "正在连接远端主机…".to_string(),
            progress: 0.0,
            status: TransferStatus::Sending,
            cancel: Arc::clone(&cancel),
        });
        (id, st.tx.clone())
    };
    std::thread::spawn(move || {
        let mut last_progress = 0.0_f64;
        let res = (|| -> Result<PathBuf, String> {
            let inbox = files::inbox()?;
            let (host, port, _route) = resolve_companion_host(&target, &cancel)?;
            let mut last_sent_pct = -2i32;
            download_remote_file_on(&host, port, &remote_path, &inbox, &cancel, |done, total| {
                let effective_total = if total > 0 { total } else { file_size };
                if effective_total == 0 {
                    last_progress = -1.0;
                    if last_sent_pct != -1 {
                        last_sent_pct = -1;
                        let _ = tx.send(UiEvent::FileProgress {
                            id,
                            progress: -1.0,
                            detail: format!("正在下载 · {}（大小未知）", format_file_size(done)),
                            status: TransferStatus::Sending,
                        });
                    }
                    return;
                }
                let pct = ((done as f64 / effective_total as f64) * 100.0).clamp(0.0, 100.0);
                last_progress = pct;
                let rounded = pct.round() as i32;
                if rounded != last_sent_pct {
                    last_sent_pct = rounded;
                    let _ = tx.send(UiEvent::FileProgress {
                        id,
                        progress: pct,
                        detail: format!(
                            "正在下载 · {} / {}",
                            format_file_size(done),
                            format_file_size(effective_total)
                        ),
                        status: TransferStatus::Sending,
                    });
                }
            })
        })();
        match res {
            Ok(saved_path) => {
                let saved_name = saved_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&file_name);
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: 100.0,
                    detail: format!("已保存到收件目录：{saved_name}"),
                    status: TransferStatus::Done,
                });
            }
            Err(err) => {
                let _ = tx.send(UiEvent::FileProgress {
                    id,
                    progress: last_progress,
                    detail: err,
                    status: TransferStatus::Failed,
                });
            }
        }
    });
}

fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn render_remote_browser_section(state: Signal<MatteUiState>, target: String) -> Element {
    let s = state.read();
    let matches_target = s.remote_files_target == target;
    let roots = if matches_target {
        s.remote_files_roots.clone()
    } else {
        Vec::new()
    };
    let listing = if matches_target {
        s.remote_files_listing.clone()
    } else {
        None
    };
    let loading = matches_target && s.remote_files_loading;
    let error = if matches_target {
        s.remote_files_error.clone()
    } else {
        String::new()
    };
    drop(s);

    let t_refresh = target.clone();
    let t_up = target.clone();
    let current_path = listing.as_ref().map(|l| l.path.clone()).unwrap_or_default();
    let parent_path = listing.as_ref().and_then(|l| l.parent.clone());
    let refresh_path = current_path.clone();

    rsx! {
        section {
            class: "v6-surface",
            style: "margin-top: 14px; padding: 14px; display: flex; flex-direction: column; gap: 10px;",
            div { style: "display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap;",
                strong { style: "font-size: 14px;", "浏览远程电脑文件 / 下载" }
                div { style: "display: flex; align-items: center; gap: 6px;",
                    if let Some(parent) = parent_path {
                        button {
                            r#type: "button",
                            class: "p-btn p-ghost v6-sm",
                            disabled: target.is_empty() || loading,
                            onclick: move |_| {
                                spawn_load_remote_dir(state, t_up.clone(), parent.clone());
                            },
                            "返回上级"
                        }
                    }
                    button {
                        r#type: "button",
                        class: "p-btn p-secondary v6-sm",
                        disabled: target.is_empty() || loading,
                        onclick: move |_| {
                            if refresh_path.is_empty() {
                                spawn_load_remote_roots(state, t_refresh.clone());
                            } else {
                                spawn_load_remote_dir(state, t_refresh.clone(), refresh_path.clone());
                            }
                        },
                        Icon { kind: IconKind::RefreshCw, size: 14 }
                        span { if roots.is_empty() && listing.is_none() { "连接并浏览" } else { "刷新" } }
                    }
                }
            }
            if !roots.is_empty() {
                div { style: "display: flex; flex-wrap: wrap; gap: 6px;",
                    for root in roots {
                        {
                            let t_root = target.clone();
                            let r_path = root.path.clone();
                            let is_active = current_path.eq_ignore_ascii_case(&r_path);
                            rsx! {
                                button {
                                    r#type: "button",
                                    class: if is_active { "p-btn p-tint v6-sm" } else { "p-btn p-ghost v6-sm" },
                                    disabled: loading,
                                    onclick: move |_| {
                                        spawn_load_remote_dir(state, t_root.clone(), r_path.clone());
                                    },
                                    "{root.label}"
                                }
                            }
                        }
                    }
                }
            }
            if !current_path.is_empty() {
                div {
                    class: "p-note",
                    style: "margin: 0; font-size: 12px; word-break: break-all; padding: 6px 8px; border-radius: 8px; background: var(--piu-input-bg);",
                    "{current_path}"
                }
            }
            if !error.is_empty() {
                div { class: "p-banner",
                    Icon { kind: IconKind::CircleAlert, size: 15 }
                    span { "{error}" }
                }
            } else if loading {
                p { class: "p-note", style: "margin: 4px 0;", "正在读取远程目录…" }
            } else if let Some(dir) = listing {
                if dir.entries.is_empty() {
                    p { class: "p-note", style: "margin: 4px 0;", "该目录为空。" }
                } else {
                    div { style: "display: flex; flex-direction: column; gap: 6px; max-height: 280px; overflow-y: auto;",
                        for entry in dir.entries {
                            {
                                let t_entry = target.clone();
                                let e_path = entry.path.clone();
                                let e_name = entry.name.clone();
                                let e_size = entry.size;
                                if entry.is_dir {
                                    rsx! {
                                        button {
                                            r#type: "button",
                                            class: "p-list-item",
                                            style: "padding: 8px 10px;",
                                            onclick: move |_| {
                                                spawn_load_remote_dir(state, t_entry.clone(), e_path.clone());
                                            },
                                            Icon { kind: IconKind::Folder, size: 16 }
                                            span {
                                                strong { "{e_name}" }
                                                small { "文件夹" }
                                            }
                                            Icon { kind: IconKind::ChevronRight, size: 15 }
                                        }
                                    }
                                } else {
                                    let size_text = format_file_size(e_size);
                                    rsx! {
                                        div {
                                            class: "p-queue-item",
                                            style: "padding: 8px 10px;",
                                            Icon { kind: IconKind::File, size: 16 }
                                            div { class: "p-queue-body",
                                                strong { "{e_name}" }
                                                small { "{size_text}" }
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-tint v6-sm",
                                                onclick: move |_| {
                                                    start_download_remote_file(
                                                        state,
                                                        t_entry.clone(),
                                                        e_path.clone(),
                                                        e_name.clone(),
                                                        e_size,
                                                    );
                                                    announce(state, format!("开始下载：{e_name}"));
                                                },
                                                "下载"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if dir.truncated {
                            p { class: "p-note", style: "margin: 4px 0; text-align: center;", "目录项超过 1000 条，仅展示前 1000 项。" }
                        }
                    }
                }
            } else {
                p { class: "p-note", style: "margin: 4px 0;", "点击「连接并浏览」可查看对方电脑的桌面、下载、文档和磁盘目录，直接下载文件到本机收件目录。" }
            }
        }
    }
}

pub(super) fn render_transfer_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.selected_device().cloned();
    let target = dev.as_ref().map(|d| d.target().to_owned()).unwrap_or_default();
    let dev_name = dev.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| "设备".to_string());
    let transfers = s.transfers.clone();
    let recv_port = s.receiver_port;
    let recv_requested = s.receiver_request.is_some();
    let local_name = local_machine_display_name();
    let picker_busy = s.file_picker_busy;
    drop(s);

    let t_file = target.clone();
    let t_dir = target.clone();
    let t_recv = target.clone();

    rsx! {
        div { class: "p-modal-body",
            div { class: "p-banner",
                span { class: if recv_port.is_some() { "p-dot online" } else { "p-dot" } }
                span {
                    if let Some(port) = recv_port {
                        "本机 ({local_name}) 接收监听中 · 端口 {port}"
                    } else if recv_requested {
                        "正在开启本机 ({local_name}) 文件接收…"
                    } else {
                        "本机 ({local_name}) 文件接收未启动"
                    }
                }
                if recv_requested {
                    button {
                        r#type: "button",
                        class: "p-text-button",
                        onclick: move |_| {
                            state.write().stop_receiver();
                            announce(state, "已停止接收服务");
                        },
                        "停止接收"
                    }
                } else {
                    button {
                        r#type: "button",
                        class: "p-text-button",
                        disabled: target.is_empty(),
                        onclick: move |_| {
                            spawn_background_receiver(state, t_recv.clone(), dev_name.clone());
                            announce(state, "正在开启本机文件接收…");
                        },
                        "开启接收"
                    }
                }
            }
            if transfers.is_empty() {
                div { class: "p-empty-state",
                    Icon { kind: IconKind::Files, size: 30 }
                    p { "还没有文件传输任务" }
                    small { "选择本地文件或文件夹，通过加密 TLS 通道发送到对方下载目录。" }
                }
            } else {
                div { class: "p-transfer-list",
                    for item in transfers {
                        {
                            let indeterminate = item.progress < 0.0;
                            let pct = item.progress.max(0.0).round() as i32;
                            let bar_style = if indeterminate {
                                "width: 35%; opacity: 0.65;".to_string()
                            } else {
                                format!("width: {:.0}%;", item.progress.clamp(0.0, 100.0))
                            };
                            let progress_label = if indeterminate {
                                item.detail.clone()
                            } else {
                                format!("{} · {}%", item.detail, pct)
                            };
                            let cancel_flag = Arc::clone(&item.cancel);
                            rsx! {
                                div { class: "p-queue-item",
                                    Icon { kind: IconKind::File, size: 17 }
                                    div { class: "p-queue-body",
                                        strong { "{item.name}" }
                                        small { "{progress_label}" }
                                        div { class: "p-mini-progress",
                                            span { style: "{bar_style}" }
                                        }
                                    }
                                    if item.status == TransferStatus::Sending {
                                        button {
                                            r#type: "button",
                                            class: "p-text-button",
                                            onclick: move |_| {
                                                cancel_flag.store(true, Ordering::Release);
                                                announce(state, "正在取消文件传输…");
                                            },
                                            "取消"
                                        }
                                    } else if item.status == TransferStatus::Done {
                                        Icon { kind: IconKind::CircleCheck, size: 18 }
                                    } else if item.status == TransferStatus::Failed {
                                        Icon { kind: IconKind::CircleAlert, size: 18 }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            { render_remote_browser_section(state, target.clone()) }
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-ghost",
                onclick: move |_| match files::inbox() {
                    Ok(folder) => {
                        if let Err(err) = std::fs::create_dir_all(&folder) {
                            announce(state, format!("无法创建接收目录：{err}"));
                        } else if let Err(err) = std::process::Command::new("explorer.exe").arg(&folder).spawn() {
                            announce(state, format!("无法打开接收目录：{err}"));
                        }
                    }
                    Err(e) => announce(state, e),
                },
                Icon { kind: IconKind::Folder, size: 15 }
                span { "打开接收目录" }
            }
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                disabled: target.is_empty() || picker_busy,
                onclick: move |_| {
                    let target = t_dir.clone();
                    let tx = {
                        let mut st = state.write();
                        if st.file_picker_busy {
                            return;
                        }
                        st.file_picker_busy = true;
                        st.tx.clone()
                    };
                    std::thread::spawn(move || {
                        let paths = unsafe { files::pick_folders(std::ptr::null_mut()) };
                        let _ = tx.send(UiEvent::TransferFilesPicked { target, paths });
                    });
                },
                "发送文件夹…"
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                disabled: target.is_empty() || picker_busy,
                onclick: move |_| {
                    let target = t_file.clone();
                    let tx = {
                        let mut st = state.write();
                        if st.file_picker_busy {
                            return;
                        }
                        st.file_picker_busy = true;
                        st.tx.clone()
                    };
                    std::thread::spawn(move || {
                        let paths = unsafe { files::pick_files(std::ptr::null_mut()) };
                        let _ = tx.send(UiEvent::TransferFilesPicked { target, paths });
                    });
                },
                Icon { kind: IconKind::Plus, size: 15 }
                span { "发送文件…" }
            }
        }
    }
}

#[component]
pub(super) fn FileTransferPage(mut state: Signal<MatteUiState>) -> Element {
    let mut chosen_target = use_signal(|| {
        let s = state.read();
        let remote_devices: Vec<_> = s
            .devices
            .iter()
            .filter(|d| !is_local_machine_device(d))
            .collect();
        s.selected_device()
            .filter(|d| !is_local_machine_device(d))
            .or_else(|| {
                remote_devices
                    .iter()
                    .copied()
                    .find(|d| s.device_online.get(d.target()) == Some(&true))
            })
            .or_else(|| remote_devices.first().copied())
            .map(|d| d.target().to_owned())
            .unwrap_or_default()
    });
    let current_chosen = chosen_target.read().clone();
    let s = state.read();
    let remote_devices: Vec<_> = s
        .devices
        .iter()
        .filter(|d| !is_local_machine_device(d))
        .cloned()
        .collect();
    let selected_remote = remote_devices
        .iter()
        .find(|d| d.target() == current_chosen)
        .cloned()
        .or_else(|| {
            remote_devices
                .iter()
                .find(|d| s.device_online.get(d.target()) == Some(&true))
                .cloned()
        })
        .or_else(|| remote_devices.first().cloned());
    let target = selected_remote
        .as_ref()
        .map(|d| d.target().to_owned())
        .unwrap_or_default();
    let dev_name = selected_remote
        .as_ref()
        .map(|d| d.name.clone())
        .unwrap_or_else(|| "暂无可用远端设备".to_string());
    let transfers = s.transfers.clone();
    let recv_port = s.receiver_port;
    let recv_requested = s.receiver_request.is_some();
    let local_name = local_machine_display_name();
    let picker_busy = s.file_picker_busy;
    drop(s);

    let t_file = target.clone();
    let t_dir = target.clone();
    let t_recv = target.clone();

    rsx! {
        div { class: "v6-files-page pl-page-forward",
            div { class: "v6-title-row",
                h1 { "文件传输" }
                div { class: "v6-title-actions",
                    button {
                        r#type: "button",
                        class: "p-btn v6-sm",
                        onclick: move |_| match files::inbox() {
                            Ok(folder) => {
                                if let Err(err) = std::fs::create_dir_all(&folder) {
                                    announce(state, format!("无法创建收件目录：{err}"));
                                } else if let Err(err) = std::process::Command::new("explorer.exe").arg(&folder).spawn() {
                                    announce(state, format!("无法打开收件目录：{err}"));
                                }
                            }
                            Err(e) => announce(state, e),
                        },
                        Icon { kind: IconKind::Folder, size: 15 }
                        span { "收件目录" }
                    }
                }
            }

            div { class: "v6-files-grid",
                div { class: "v6-files-main",
                    section { class: "v6-surface v6-drop-card",
                        div { class: "v6-drop-icon",
                            Icon { kind: IconKind::Upload, size: 22 }
                        }
                        h2 { "将文件发送到配对设备" }
                        p { class: "v6-drop-sub", "选择目标设备与本地文件，通过加密 TLS 通道发送到对方收件目录。" }
                        div { class: "v6-drop-controls",
                            if !remote_devices.is_empty() {
                                select {
                                    class: "p-field v6-drop-select",
                                    "aria-label": "目标设备",
                                    value: "{target}",
                                    onchange: move |e| {
                                        let next = e.value();
                                        chosen_target.set(next.clone());
                                        let mut st = state.write();
                                        if st.selected_id != next {
                                            st.remote_files_target.clear();
                                            st.remote_files_roots.clear();
                                            st.remote_files_listing = None;
                                            st.remote_files_loading = false;
                                            st.remote_files_error.clear();
                                        }
                                        st.selected_id = next;
                                        st.sync_draft_from_selected();
                                    },
                                    for d in remote_devices.iter() {
                                        option {
                                            value: "{d.target()}",
                                            selected: d.target() == target,
                                            "{d.name}"
                                        }
                                    }
                                }
                            } else {
                                span { class: "p-note", style: "margin: 0;", "暂无可用远端设备，请先在「我的设备」添加其他电脑。" }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-primary",
                                disabled: target.is_empty() || picker_busy,
                                onclick: move |_| {
                                    let target = t_file.clone();
                                    let tx = {
                                        let mut st = state.write();
                                        if st.file_picker_busy {
                                            return;
                                        }
                                        st.file_picker_busy = true;
                                        st.tx.clone()
                                    };
                                    std::thread::spawn(move || {
                                        let paths = unsafe { files::pick_files(std::ptr::null_mut()) };
                                        let _ = tx.send(UiEvent::TransferFilesPicked { target, paths });
                                    });
                                },
                                Icon { kind: IconKind::Plus, size: 15 }
                                span { "选择文件" }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                disabled: target.is_empty() || picker_busy,
                                onclick: move |_| {
                                    let target = t_dir.clone();
                                    let tx = {
                                        let mut st = state.write();
                                        if st.file_picker_busy {
                                            return;
                                        }
                                        st.file_picker_busy = true;
                                        st.tx.clone()
                                    };
                                    std::thread::spawn(move || {
                                        let paths = unsafe { files::pick_folders(std::ptr::null_mut()) };
                                        let _ = tx.send(UiEvent::TransferFilesPicked { target, paths });
                                    });
                                },
                                "发送文件夹"
                            }
                        }
                        div { class: "v6-recv-strip",
                            span { class: if recv_port.is_some() { "p-dot online" } else { "p-dot" } }
                            span { class: "v6-recv-text",
                                if let Some(port) = recv_port {
                                    "本机 ({local_name}) 接收监听中 · 端口 {port}"
                                } else if recv_requested {
                                    "正在开启本机 ({local_name}) 文件接收…"
                                } else {
                                    "本机 ({local_name}) 文件接收未启动"
                                }
                            }
                            if recv_requested {
                                button {
                                    r#type: "button",
                                    class: "p-text-button",
                                    onclick: move |_| {
                                        state.write().stop_receiver();
                                        announce(state, "已停止接收服务");
                                    },
                                    "停止接收"
                                }
                            } else {
                                button {
                                    r#type: "button",
                                    class: "p-text-button",
                                    disabled: target.is_empty(),
                                    onclick: move |_| {
                                        spawn_background_receiver(state, t_recv.clone(), dev_name.clone());
                                        announce(state, "正在开启本机文件接收…");
                                    },
                                    "开启接收"
                                }
                            }
                        }
                    }

                    { render_remote_browser_section(state, target.clone()) }

                    section { class: "v6-history-section",
                        div { class: "p-section-head",
                            span { "传输记录" }
                        }
                        div { class: "v6-surface v6-history-list",
                            if transfers.is_empty() {
                                div { class: "v6-history-empty",
                                    span { "暂无传输记录 · 发送的文件将显示在这里" }
                                }
                            } else {
                                for item in transfers {
                                    {
                                        let indeterminate = item.progress < 0.0;
                                        let clamped_progress = item.progress.clamp(0.0, 100.0);
                                        let pct = clamped_progress.round() as i32;
                                        let bar_style = if indeterminate {
                                            "width: 0%;".to_string()
                                        } else {
                                            format!("width: {:.0}%;", clamped_progress)
                                        };
                                        let is_download = item.name.starts_with("下载 · ")
                                            || item.detail.starts_with("已保存到收件目录")
                                            || item.detail.starts_with("正在下载");
                                        let sending_label = if indeterminate {
                                            "传输中…".to_string()
                                        } else if is_download {
                                            format!("下载中 {pct}%")
                                        } else {
                                            format!("发送中 {pct}%")
                                        };
                                        let done_label = if is_download { "已下载" } else { "已发送" };
                                        let cancel_flag = Arc::clone(&item.cancel);
                                        rsx! {
                                            div { class: "v6-history-row",
                                                div { class: "v6-history-info",
                                                    strong { "{item.name}" }
                                                    small { "{item.detail}" }
                                                    if item.status == TransferStatus::Sending {
                                                        div { class: "p-mini-progress",
                                                            span { style: "{bar_style}" }
                                                        }
                                                    }
                                                }
                                                div { class: "v6-history-meta",
                                                    if item.status == TransferStatus::Sending {
                                                        span { class: "v6-xfer-pill is-sending", "{sending_label}" }
                                                        button {
                                                            r#type: "button",
                                                            class: "p-text-button",
                                                            onclick: move |_| {
                                                                cancel_flag.store(true, Ordering::Release);
                                                                announce(state, "正在取消文件传输…");
                                                            },
                                                            "取消"
                                                        }
                                                    } else if item.status == TransferStatus::Done {
                                                        span { class: "v6-xfer-pill is-done", "{done_label}" }
                                                    } else {
                                                        span { class: "v6-xfer-pill is-failed", "失败" }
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

                aside { class: "v6-surface v6-files-side",
                    h3 { "可用远端设备" }
                    if remote_devices.is_empty() {
                        p { class: "p-note", style: "margin: 8px 0 0;", "暂无可用远端设备，请先在「我的设备」新建连接（本机不会作为发送目标）。" }
                    } else {
                        div { class: "v6-side-devs",
                            for d in remote_devices {
                                {
                                    let t = d.target().to_owned();
                                    let is_sel = t == target;
                                    let sub = if d.address.trim().is_empty() {
                                        "已配对设备".to_string()
                                    } else {
                                        d.address.clone()
                                    };
                                    rsx! {
                                        button {
                                            r#type: "button",
                                            class: if is_sel { "v6-side-dev-row is-selected" } else { "v6-side-dev-row" },
                                            onclick: move |_| {
                                                chosen_target.set(t.clone());
                                                let mut st = state.write();
                                                if st.selected_id != t {
                                                    st.remote_files_target.clear();
                                                    st.remote_files_roots.clear();
                                                    st.remote_files_listing = None;
                                                    st.remote_files_loading = false;
                                                    st.remote_files_error.clear();
                                                }
                                                st.selected_id = t.clone();
                                                st.sync_draft_from_selected();
                                            },
                                            span { class: "v6-dev-thumb v6-dev-thumb-sm",
                                                Icon { kind: IconKind::Monitor, size: 16 }
                                            }
                                            div { class: "v6-side-dev-info",
                                                strong { "{d.name}" }
                                                small { "{sub}" }
                                            }
                                            if is_sel {
                                                span { class: "v6-side-check", "✓" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "v6-side-foot-btn",
                        onclick: move |_| {
                            let mut st = state.write();
                            st.set_settings_scope(SettingsScope::Host);
                            st.set_host_tab(HostSettingsTab::FilesService);
                            st.navigate_to_modal(ModalKind::Settings);
                        },
                        span { "收件目录与服务设置" }
                        Icon { kind: IconKind::ChevronRight, size: 15 }
                    }
                }
            }
        }
    }
}

