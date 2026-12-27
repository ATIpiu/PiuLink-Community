use dioxus::prelude::*;
use std::sync::atomic::AtomicBool;
use zeroize::Zeroizing;

use crate::commands::{Action, Device, StreamSettings};
use crate::matte_icons::{Icon, IconKind, PiuLinkMark};
use crate::settings::{self};

use super::actions::*;
use super::settings_host::*;
use super::state::*;
use super::types::*;
use super::window::*;


pub(super) const COMMUNITY_LINKS: &[(&str, &str, &str, IconKind)] = &[
    (
        "GitHub 开源仓库",
        "ATIpiu/PiuLink-Community · 源代码、发布版本与 GPL-3.0 协议",
        URL_GITHUB_REPO,
        IconKind::Github,
    ),
    (
        "QQ 交流与 BUG 反馈群",
        "blog.atipiu.org/community · 玩家交流、联机答疑与问题反馈",
        URL_QQ_GROUP,
        IconKind::MessageCircle,
    ),
    (
        "提交 GitHub Issue",
        "报告客户端 / 被控端 BUG 或提交新功能建议",
        URL_GITHUB_ISSUES,
        IconKind::CircleAlert,
    ),
];

pub(super) const SOCIAL_LINKS: &[(&str, &str, &str, IconKind)] = &[
    ("ATIPIU 个人博客", "blog.atipiu.org", URL_BLOG, IconKind::Globe),
    ("哔哩哔哩", "B 站主页 · 演示与教程", URL_BILIBILI, IconKind::Sparkles),
    ("小红书", "@ATIPIU · 桌面与日常动态", URL_XHS, IconKind::Sparkles),
    ("抖音", "@ATIPIU · 更新速览", URL_DOUYIN, IconKind::Globe),
];

#[component]
pub(super) fn CommunitySections() -> Element {
    rsx! {
        section { class: "p-modal-group",
            div { class: "p-modal-group-title", "开源仓库与交流反馈" }
            for (title, desc, url, icon_kind) in COMMUNITY_LINKS.iter().copied() {
                button {
                    r#type: "button",
                    class: "p-list-item",
                    onclick: move |_| open_external_url(url),
                    Icon { kind: icon_kind, size: 17 }
                    span {
                        strong { "{title}" }
                        small { "{desc}" }
                    }
                    Icon { kind: IconKind::ArrowUpRight, size: 16 }
                }
            }
        }
        section { class: "p-modal-group",
            div { class: "p-modal-group-title", "作者博客与社交媒体" }
            div { class: "p-social-grid",
                for (title, desc, url, icon_kind) in SOCIAL_LINKS.iter().copied() {
                    button {
                        r#type: "button",
                        class: "p-social-card pl-interactive",
                        onclick: move |_| open_external_url(url),
                        span { class: "p-social-card-icon",
                            Icon { kind: icon_kind, size: 16 }
                        }
                        span { class: "p-social-card-body",
                            strong { "{title}" }
                            small { "{desc}" }
                        }
                        Icon { kind: IconKind::ArrowUpRight, size: 14 }
                    }
                }
            }
        }
    }
}

pub(super) fn render_about_modal(mut state: Signal<MatteUiState>) -> Element {
    let exe_path = state.read().exe_path.clone();
    let ver_label = settings::installed_version_label(&exe_path);

    rsx! {
        div { class: "p-modal-body",
            section { class: "p-modal-group",
                div { class: "p-about-hero",
                    div { class: "p-about-id",
                        span { class: "p-about-mark",
                            PiuLinkMark { size: 22 }
                        }
                        div { class: "p-about-meta",
                            h3 { "PiuLink Windows 客户端" }
                            p { "开源跨平台低延迟远程桌面与游戏串流 · GPL-3.0" }
                        }
                    }
                    span { class: "p-badge", "v{ver_label}" }
                }
            }
            CommunitySections {}
        }
        div { class: "p-modal-foot",
            button {
                r#type: "button",
                class: "p-btn p-secondary",
                onclick: move |_| {
                    let mut st = state.write();
                    st.set_settings_scope(SettingsScope::Client);
                    st.set_settings_tab(SettingsTab::Updates);
                    st.navigate_to_modal(ModalKind::Settings);
                },
                "检查版本更新"
            }
            button {
                r#type: "button",
                class: "p-btn p-primary",
                onclick: move |_| { state.write().navigate_back_home(); },
                "关闭"
            }
        }
    }
}

pub(super) fn render_host_password_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let tx = s.tx.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let new_pwd = s.host_new_pwd_input.clone();
    let pwd_err = s.host_pwd_error.clone();
    let confirm_disconnect = s.host_pwd_confirm_disconnect;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            if confirm_disconnect {
                div { class: "p-banner", style: "margin-top: 0;",
                    strong { "查看或修改访问密码将立即断开当前连接" }
                    p { class: "p-note", style: "margin: 6px 0 0;",
                        "为防止远端控制者在不知道原密码的情况下查看/重置密码并将自己设为信任，继续操作会先立即断开当前远端连接，再进入密码管理。"
                    }
                }
            } else {
                p { class: "p-note", style: "margin-top: 0;",
                    if host.has_password {
                        "远端设备首次连接本机时需验证此访问密码（8 到 128 个字符）；本机修改或重置无需旧密码。"
                    } else {
                        "设置本机远程连接访问密码（8 到 128 个字符），设置后可用于远端连接、开启公网邀请与设为信任设备。"
                    }
                }
                if host.has_password {
                    LocalPasswordField { state }
                }
                label { class: "p-form-field",
                    if host.has_password { "设置 / 重置访问密码（无需旧密码）" } else { "设置访问密码" }
                }
                input {
                    class: "p-field",
                    r#type: "password",
                    placeholder: "输入新的访问密码（8-128 个字符）",
                    value: "{new_pwd}",
                    oninput: move |e| {
                        let mut st = state.write();
                        st.host_new_pwd_input = e.value();
                        st.host_pwd_error.clear();
                    },
                }
                if !pwd_err.is_empty() {
                    p { class: "p-form-error", "{pwd_err}" }
                }
            }
        }
        div { class: "p-modal-foot",
            if confirm_disconnect {
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    onclick: move |_| {
                        let mut st = state.write();
                        clear_host_passwords(&mut st);
                        st.navigate_to_modal(ModalKind::Settings);
                    },
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    disabled: busy,
                    onclick: move |_| {
                        state.write().host_pwd_confirm_disconnect = false;
                        spawn_host_action(state, "disconnectStream", "已断开当前远端连接");
                    },
                    if busy { "正在断开..." } else { "断开连接并继续" }
                }
            } else {
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    onclick: move |_| {
                        let mut st = state.write();
                        clear_host_passwords(&mut st);
                        st.navigate_to_modal(ModalKind::Settings);
                    },
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    disabled: busy,
                    onclick: move |_| {
                        let next = Zeroizing::new(state.read().host_new_pwd_input.clone());
                        let len = next.chars().count();
                        if !(8..=128).contains(&len)
                            || next.chars().all(char::is_whitespace)
                            || next.chars().any(char::is_control)
                        {
                            state.write().host_pwd_error = "请输入 8 到 128 个字符的访问密码，不能全为空白或包含控制字符。".to_string();
                            return;
                        }
                        state.write().local_host_busy = true;
                        let exe = exe_path.clone();
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            let stop = AtomicBool::new(false);
                            let result = settings::set_local_password(&exe, None, &next, &stop);
                            let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                kind: HostUpdateKind::Password,
                                result,
                                notice: if host.has_password { "本机访问密码已更新" } else { "本机访问密码已设置" },
                                clear_passwords: true,
                            });
                        });
                    },
                    if busy { "保存中..." } else { "保存" }
                }
            }
        }
    }
}


pub(super) fn render_remove_confirm_modal(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let target = s.selected_device().map(|d| d.target().to_owned()).unwrap_or_default();
    let name = s.selected_device().map(|d| d.name.clone()).unwrap_or_default();
    let busy = s.busy;
    drop(s);

    rsx! {
        div { class: "p-modal-body",
            p { "确认从本机设备列表中移除「{name}」吗？" }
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
                class: "p-btn p-danger",
                disabled: busy || target.is_empty(),
                onclick: move |_| {
                    spawn_action(state, Action::Remove(target.clone()), "正在移除设备…");
                },
                "确认移除"
            }
        }
    }
}

pub(super) fn render_self_stream_confirm_modal(
    mut state: Signal<MatteUiState>,
    target: String,
    name: String,
    app_name: Option<String>,
    app_id: Option<u32>,
) -> Element {
    let resolved_app = app_name.unwrap_or_else(|| "Desktop".to_string());
    let allow_self = crate::devices::self_connect_allowed();
    rsx! {
        div { class: "p-modal-body",
            div { class: "p-banner is-warning",
                Icon { kind: IconKind::CircleAlert, size: 16 }
                span { "「{name}」是当前正在使用的这台电脑（本机）。" }
            }
            p { class: "p-note", style: "margin-top: 10px;",
                "连接本机可能会导致画面无限重叠（套娃）或端口冲突。如果你是想让其他设备控制本机，请在右侧开启「远程邀请」并在另一台设备上连接。"
            }
        }
        div { class: "p-modal-foot",
            if allow_self {
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    onclick: move |_| { state.write().navigate_back_home(); },
                    "取消"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| {
                        state.write().navigate_back_home();
                        start_stream(state, target.clone(), resolved_app.clone(), app_id, None);
                    },
                    "仍然连接本机"
                }
            } else {
                button {
                    r#type: "button",
                    class: "p-btn p-primary",
                    onclick: move |_| { state.write().navigate_back_home(); },
                    "知道了"
                }
            }
        }
    }
}

pub(super) fn audio_exclude_paths() -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        paths.push(
            std::path::PathBuf::from(dir)
                .join("PiuLink")
                .join("Host")
                .join("audio-exclude-processes.txt"),
        );
    }
    if let Some(dir) = std::env::var_os("PROGRAMDATA") {
        paths.push(
            std::path::PathBuf::from(dir)
                .join("PiuLink")
                .join("Host")
                .join("audio-exclude-processes.txt"),
        );
    }
    paths
}

pub(super) fn load_audio_exclude_processes() -> String {
    for path in audio_exclude_paths() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let cleaned = text.trim();
            if !cleaned.is_empty() {
                return cleaned.to_string();
            }
        }
    }
    String::new()
}

pub(super) fn save_audio_exclude_processes(value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    let paths = audio_exclude_paths();
    let mut saved_any = false;
    let mut last_err = None;
    for path in paths {
        if let Some(parent) = path.parent() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                last_err = Some(e.to_string());
                continue;
            }
        }
        match super::state::atomic_write_file(&path, trimmed.as_bytes()) {
            Ok(()) => saved_any = true,
            Err(e) => last_err = Some(e),
        }
    }
    if saved_any {
        Ok(())
    } else {
        Err(last_err.unwrap_or_else(|| "无法写入声音屏蔽配置".into()))
    }
}


pub(super) fn parse_rendezvous_servers_input(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("official")
        || trimmed.eq_ignore_ascii_case("default")
    {
        return Ok(piulink_host_core::access_authority::default_rendezvous_servers());
    }
    let mut valid = Vec::new();
    for part in raw.split(['\n', '\r', ',', ';']) {
        if let Some(normalized) =
            piulink_host_core::access_authority::normalize_rendezvous_server(part)
        {
            if !valid.contains(&normalized) {
                valid.push(normalized);
            }
        }
    }
    if valid.is_empty() {
        Err("未识别到有效的打洞服务器地址，请每行输入一个以 https:// 开头的地址（如 https://atipiu.org:8443/piulink/）。".to_string())
    } else {
        Ok(valid)
    }
}

pub(super) fn render_rendezvous_servers_section(mut state: Signal<MatteUiState>) -> Element {
    let (servers_input, feedback, err_text, exe_path, host_installed, local_host_busy, tx) = {
        let s = state.read();
        (
            s.rendezvous_servers_input.clone(),
            s.rendezvous_servers_feedback.clone(),
            s.rendezvous_servers_error.clone(),
            s.exe_path.clone(),
            s.local_host.installed,
            s.local_host_busy,
            s.tx.clone(),
        )
    };
    let exe_save = exe_path.clone();
    let tx_save = tx.clone();
    let exe_reset = exe_path;
    let tx_reset = tx;

    rsx! {
        section { class: "p-modal-group",
            div { class: "p-modal-group-title", "打洞服务器（支持多个，每行一个，并发优先取最快）" }
            p { class: "p-note", style: "margin-top: 0;",
                "输入 https://主机[:端口] 或 https://主机[:端口]/piulink/（每行一个）。主控与被控端共享此列表，连接时并发测速，谁先通就用谁。"
            }
            textarea {
                class: "p-field",
                rows: "3",
                style: "width: 100%; min-height: 76px; font-family: Consolas, 'Cascadia Mono', monospace; font-size: 12.5px; line-height: 1.5; resize: vertical; box-sizing: border-box;",
                placeholder: "https://47.93.41.226:8443/piulink/\nhttps://atipiu.org:8443/piulink/",
                value: "{servers_input}",
                oninput: move |e| {
                    let mut st = state.write();
                    st.rendezvous_servers_input = e.value();
                    st.rendezvous_servers_error.clear();
                    st.rendezvous_servers_feedback.clear();
                },
            }
            div {
                style: "display: flex; align-items: center; gap: 8px; margin-top: 8px; flex-wrap: wrap;",
                button {
                    r#type: "button",
                    class: "p-btn p-secondary",
                    "data-act": "save-rendezvous-servers",
                    disabled: local_host_busy,
                    onclick: move |_| {
                        let raw = state.read().rendezvous_servers_input.clone();
                        let parsed = match parse_rendezvous_servers_input(&raw) {
                            Ok(list) => list,
                            Err(err) => {
                                let mut st = state.write();
                                st.rendezvous_servers_feedback.clear();
                                st.rendezvous_servers_error = err;
                                return;
                            }
                        };
                        match crate::devices::save_rendezvous_servers(&parsed) {
                            Ok(saved) => {
                                let msg = format!("已保存 {} 个打洞服务器，主控与被控端并发优先生效。", saved.len());
                                {
                                    let mut st = state.write();
                                    st.rendezvous_servers_input = saved.join("\n");
                                    st.rendezvous_servers_error.clear();
                                    st.rendezvous_servers_feedback = msg.clone();
                                }
                                announce(state, msg);
                                if host_installed {
                                    state.write().local_host_busy = true;
                                    let exe = exe_save.clone();
                                    let tx = tx_save.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::set_local_rendezvous_servers(&exe, saved, &stop);
                                        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                            kind: HostUpdateKind::General,
                                            result,
                                            notice: "打洞服务器列表已同步到本机被控服务",
                                            clear_passwords: false,
                                        });
                                    });
                                }
                            }
                            Err(err) => {
                                let mut st = state.write();
                                st.rendezvous_servers_feedback.clear();
                                st.rendezvous_servers_error = err;
                            }
                        }
                    },
                    "保存"
                }
                button {
                    r#type: "button",
                    class: "p-btn p-ghost",
                    "data-act": "reset-rendezvous-servers",
                    disabled: local_host_busy,
                    onclick: move |_| {
                        let defaults = piulink_host_core::access_authority::default_rendezvous_servers();
                        match crate::devices::save_rendezvous_servers(&defaults) {
                            Ok(saved) => {
                                let msg = format!("已恢复默认打洞服务器（共 {} 个节点）。", saved.len());
                                {
                                    let mut st = state.write();
                                    st.rendezvous_servers_input = saved.join("\n");
                                    st.rendezvous_servers_error.clear();
                                    st.rendezvous_servers_feedback = msg.clone();
                                }
                                announce(state, msg);
                                if host_installed {
                                    state.write().local_host_busy = true;
                                    let exe = exe_reset.clone();
                                    let tx = tx_reset.clone();
                                    std::thread::spawn(move || {
                                        let stop = AtomicBool::new(false);
                                        let result = settings::set_local_rendezvous_servers(&exe, saved, &stop);
                                        let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                            kind: HostUpdateKind::General,
                                            result,
                                            notice: "已恢复默认打洞服务器并同步到本机被控服务",
                                            clear_passwords: false,
                                        });
                                    });
                                }
                            }
                            Err(err) => {
                                let mut st = state.write();
                                st.rendezvous_servers_feedback.clear();
                                st.rendezvous_servers_error = err;
                            }
                        }
                    },
                    "恢复默认"
                }
            }
            if !feedback.is_empty() {
                p { class: "p-note", style: "margin-top: 6px; margin-bottom: 0;", "{feedback}" }
            }
            if !err_text.is_empty() {
                p { class: "p-form-error", "{err_text}" }
            }
        }
    }
}

pub(super) fn is_valid_host_base_port(port: u16) -> bool {
    if !(crate::devices::MIN_CUSTOM_PORT..=crate::devices::MAX_CUSTOM_PORT).contains(&port) {
        return false;
    }
    let p = i32::from(port);
    let derived = [p, p - 5, p + 1, p + 9, p + 10, p + 11, p + 21];
    !derived.iter().any(|&d| (48011..=48013).contains(&d))
}

pub(super) fn resolve_display_modal_settings(
    device: Option<&Device>,
    fallback: impl FnOnce() -> StreamSettings,
) -> StreamSettings {
    device
        .and_then(|d| d.stream_settings.clone())
        .unwrap_or_else(fallback)
}
