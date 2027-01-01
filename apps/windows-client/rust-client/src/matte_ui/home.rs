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


const HERO_ALPINE_SVG: &str = r##"<svg viewBox="0 0 800 320" preserveAspectRatio="xMidYMid slice" xmlns="http://www.w3.org/2000/svg">
  <defs>
    <linearGradient id="v6Sky" x1="0" y1="0" x2="1" y2="0.85">
      <stop offset="0%" stop-color="#132b5e"/>
      <stop offset="44%" stop-color="#284c8e"/>
      <stop offset="76%" stop-color="#7c7ea8"/>
      <stop offset="100%" stop-color="#e5a98b"/>
    </linearGradient>
    <radialGradient id="v6Sun" cx="76%" cy="54%" r="36%">
      <stop offset="0%" stop-color="#fff4d2" stop-opacity="0.95"/>
      <stop offset="28%" stop-color="#f7b781" stop-opacity="0.58"/>
      <stop offset="68%" stop-color="#6b7bb5" stop-opacity="0.12"/>
      <stop offset="100%" stop-color="#18346e" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="v6Lake" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#3c5d99" stop-opacity="0.72"/>
      <stop offset="52%" stop-color="#1f3e78" stop-opacity="0.88"/>
      <stop offset="100%" stop-color="#0d224c" stop-opacity="0.96"/>
    </linearGradient>
    <linearGradient id="v6Glow" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0%" stop-color="#ffe1a8" stop-opacity="0.62"/>
      <stop offset="60%" stop-color="#f2a47a" stop-opacity="0.22"/>
      <stop offset="100%" stop-color="#1e3c78" stop-opacity="0"/>
    </linearGradient>
  </defs>
  <rect width="800" height="320" fill="url(#v6Sky)"/>
  <rect width="800" height="320" fill="url(#v6Sun)"/>
  <path d="M0 198 L112 132 L188 158 L286 92 L374 134 L468 106 L556 150 L648 134 L732 154 L800 132 L800 220 L0 220 Z" fill="#2c4a82" fill-opacity="0.58"/>
  <path d="M0 218 L86 152 L176 176 L278 112 L364 166 L444 148 L528 186 L618 178 L714 190 L800 170 L800 232 L0 232 Z" fill="#1b376d" fill-opacity="0.72"/>
  <rect y="206" width="800" height="114" fill="url(#v6Lake)"/>
  <ellipse cx="608" cy="242" rx="30" ry="54" fill="url(#v6Glow)"/>
  <rect x="572" y="218" width="72" height="2" rx="1" fill="#ffe7b8" fill-opacity="0.45"/>
  <rect x="582" y="229" width="52" height="2" rx="1" fill="#ffd99e" fill-opacity="0.34"/>
  <rect x="588" y="242" width="40" height="1.8" rx="1" fill="#f7c28d" fill-opacity="0.26"/>
  <circle cx="608" cy="176" r="7.5" fill="#fff7dd" fill-opacity="0.94"/>
  <path d="M0 250 Q120 224 260 264 T520 288 L520 320 L0 320 Z" fill="#0b1d42" fill-opacity="0.72"/>
  <path d="M0 144 L96 200 L180 238 L312 320 L0 320 Z" fill="#091939" fill-opacity="0.64"/>
  <linearGradient id="v6LeftScrim" x1="0" y1="0" x2="0.65" y2="0">
    <stop offset="0%" stop-color="#091a3d" stop-opacity="0.62"/>
    <stop offset="65%" stop-color="#0f2554" stop-opacity="0.22"/>
    <stop offset="100%" stop-color="#0f2554" stop-opacity="0"/>
  </linearGradient>
  <rect width="800" height="320" fill="url(#v6LeftScrim)"/>
</svg>"##;

const HOST_LAPTOP_SVG: &str = r##"<svg viewBox="0 0 180 124" fill="none" xmlns="http://www.w3.org/2000/svg" role="img" aria-label="本机设备">
  <defs>
    <linearGradient id="v6Screen" x1="28" y1="14" x2="152" y2="96" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#3568eb"/>
      <stop offset="48%" stop-color="#5a92ff"/>
      <stop offset="100%" stop-color="#a8c9ff"/>
    </linearGradient>
    <linearGradient id="v6Ribbon" x1="40" y1="30" x2="146" y2="92" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#193b94" stop-opacity="0.88"/>
      <stop offset="100%" stop-color="#699eff" stop-opacity="0.35"/>
    </linearGradient>
    <linearGradient id="v6Body" x1="16" y1="98" x2="164" y2="112" gradientUnits="userSpaceOnUse">
      <stop offset="0%" stop-color="#d8e0ec"/>
      <stop offset="50%" stop-color="#eef2f8"/>
      <stop offset="100%" stop-color="#c9d3e3"/>
    </linearGradient>
  </defs>
  <ellipse cx="90" cy="113" rx="68" ry="6" fill="#182238" fill-opacity="0.09"/>
  <rect x="26" y="10" width="128" height="88" rx="9" fill="#1c263b"/>
  <rect x="31" y="15" width="118" height="78" rx="5" fill="url(#v6Screen)"/>
  <path d="M31 66 C58 34, 92 26, 118 52 C132 66, 141 64, 149 56 L149 93 L31 93 Z" fill="url(#v6Ribbon)"/>
  <path d="M58 93 C74 56, 110 44, 149 68 L149 93 Z" fill="#1c44ad" fill-opacity="0.52"/>
  <circle cx="90" cy="12.5" r="1.3" fill="#4f5f7d"/>
  <path d="M14 98 H166 C166 105 161 108 154 108 H26 C19 108 14 105 14 98 Z" fill="url(#v6Body)"/>
  <rect x="74" y="98" width="32" height="3.5" rx="1.75" fill="#b4c0d4"/>
</svg>"##;

fn is_lan_address(addr: &str) -> bool {
    let host = addr
        .split(':')
        .next()
        .unwrap_or(addr)
        .trim()
        .to_ascii_lowercase();
    if host.ends_with(".local") {
        return true;
    }
    matches!(
        crate::devices::routes::classify_endpoint_network(addr),
        "lan_ipv4"
    )
}

#[component]
pub(super) fn HomeContent(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let all_devices: Vec<Device> = s.devices.clone();
    let hero_code = s.hero_code_input.clone();
    let hero_pwd = s.hero_pwd_input.clone();
    let hero_pwd_visible = s.hero_pwd_visible;
    let hero_remember_pwd = s.hero_remember_password;
    let hero_history_open = s.hero_history_open;
    let remote_code_history = s.remote_code_history.clone();
    let connecting = s.connecting;
    let busy = s.busy;
    let progress = s.progress;
    let connection_text = s.connection_text.clone();
    let error = s.error.clone();
    let announcements = s.announcements.clone();
    let skipped_ver = s.skipped_update_version.clone();
    let update_banner = s
        .update_release
        .clone()
        .filter(|rel| should_prompt_update(&rel.version, &skipped_ver));
    drop(s);

    let progress_pct = (progress * 100.0).round() as i32;
    let progress_style = format!("transform: scaleX({progress});");
    let total_devices = all_devices.len();
    let shell_class = if total_devices <= 4 {
        "p-home-shell is-few-devices"
    } else {
        "p-home-shell is-many-devices"
    };
    let others_grid_class = if all_devices.len() > 6 {
        "p-device-grid is-compact"
    } else {
        "p-device-grid"
    };

    rsx! {
        div { id: "p-home-content",
            div { class: "{shell_class}",
                div { class: "v6-title-row",
                    h1 { "远程控制" }
                    div { class: "v6-title-actions",
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                "data-act": "history",
                                onclick: move |_| {
                                    let entries = routes::connection_history(None).unwrap_or_default();
                                    let mut st = state.write();
                                    st.hero_history_open = false;
                                    st.history_entries = entries;
                                    st.navigate_to_modal(ModalKind::HistoryRoutes {
                                        profile_filter: None,
                                        retry_reason: None,
                                    });
                                },
                                Icon { kind: IconKind::History, size: 15 }
                                span { "连接历史" }
                            }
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
                if update_banner.is_some() || !announcements.is_empty() {
                    div { class: "p-notice-stack",
                            if let Some(rel) = update_banner.clone() {
                                {
                                    let skip_ver = rel.version.clone();
                                    let latest_ver = rel.version.clone();
                                    let size_mb = rel.bytes as f64 / 1_048_576.0;
                                    rsx! {
                                        div { class: "p-update-banner", role: "status",
                                            div { class: "p-notice-copy",
                                                div { class: "p-notice-title", "发现新版本 v{latest_ver}（{size_mb:.1} MB）" }
                                                div { class: "p-notice-body", "可前往设置页一键验证并更新，或跳过此版本。" }
                                            }
                                            div { class: "p-notice-actions",
                                                button {
                                                    r#type: "button",
                                                    class: "p-btn p-primary p-notice-btn pl-interactive",
                                                    onclick: move |_| {
                                                        let mut st = state.write();
                                                        st.settings_scope = SettingsScope::Client;
                                                        st.settings_tab = SettingsTab::Updates;
                                                        st.navigate_to_modal(ModalKind::Settings);
                                                    },
                                                    "立即更新"
                                                }
                                                button {
                                                    r#type: "button",
                                                    class: "p-btn p-secondary p-notice-btn pl-interactive",
                                                    onclick: move |_| {
                                                        let mut st = state.write();
                                                        st.skipped_update_version = skip_ver.clone();
                                                        let prefs = NoticesPrefs {
                                                            skipped_update_version: st.skipped_update_version.clone(),
                                                            dismissed_announcement_ids: st.dismissed_announcement_ids.clone(),
                                                        };
                                                        save_notices_prefs(&prefs);
                                                    },
                                                    "跳过此版本"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            for item in announcements.iter().take(1).cloned() {
                                {
                                    let ann_key = item.id.clone();
                                    rsx! {
                                        div { key: "{ann_key}", class: "p-announcement-card", role: "note",
                                            div { class: "p-notice-copy",
                                                div { class: "p-notice-title", "{item.title}" }
                                                div { class: "p-notice-body", "{item.body}" }
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-notice-close",
                                                "aria-label": "关闭公告",
                                                onclick: move |_| {
                                                    let mut st = state.write();
                                                    let ids_to_dismiss: Vec<String> =
                                                        st.announcements.iter().map(|a| a.id.clone()).collect();
                                                    for id in ids_to_dismiss {
                                                        if !st.dismissed_announcement_ids.contains(&id) {
                                                            st.dismissed_announcement_ids.push(id);
                                                        }
                                                    }
                                                    st.announcements.clear();
                                                    let prefs = NoticesPrefs {
                                                        skipped_update_version: st.skipped_update_version.clone(),
                                                        dismissed_announcement_ids: st.dismissed_announcement_ids.clone(),
                                                    };
                                                    save_notices_prefs(&prefs);
                                                },
                                                "×"
                                            }
                                        }
                                    }
                                }
                            }
                    }
                }
                div { class: "p-home-top",
                    div { class: "v6-leftpane",
                        {
                            let connect_label = if connecting {
                                if connection_text.is_empty() {
                                    "正在连接…".to_string()
                                } else {
                                    connection_text.clone()
                                }
                            } else {
                                "连接桌面".to_string()
                            };
                            let hero_code_submit = hero_code.clone();
                            let hero_pwd_submit = hero_pwd.clone();
                            let hero_code_enter = hero_code.clone();
                            let hero_pwd_enter = hero_pwd.clone();
                            let hero_code_enter2 = hero_code.clone();
                            let hero_pwd_enter2 = hero_pwd.clone();
                            rsx! {
                                section { class: "p-hero-card p-hero-remote-control",
                                    div { class: "v6-hero-bg", "aria-hidden": "true", dangerous_inner_html: "{HERO_ALPINE_SVG}" }
                                    div { class: "p-hero",
                                        div { class: "v6-hero-top",
                                            div { class: "p-eyebrow",
                                                span { class: "v6-step-badge", "1" }
                                                span { "控制别人的电脑" }
                                            }
                                            span { class: "v6-hero-chip", "九位远控码 · 临时/固定密码" }
                                        }
                                        div { class: "p-hero-text",
                                            h1 { "连接到另一台电脑" }
                                            p { class: "v6-hero-guide",
                                                "在对方电脑的 PiuLink 首页找到「本机远控码」和「临时密码」，填入下方即可连接。"
                                            }
                                            div { class: "v6-hero-code-form",
                                                div { class: "v6-hero-input-row",
                                                    div { class: "v6-hero-code-wrap",
                                                        input {
                                                            r#type: "text",
                                                            id: "p-hero-code-input",
                                                            class: "v6-hero-code-input",
                                                            placeholder: "对方的 9 位远控码，如 123 456 789（也可粘贴邀请链接 / IP）",
                                                            autocomplete: "off",
                                                            value: "{hero_code}",
                                                            disabled: busy,
                                                            oninput: move |e| {
                                                                let raw = e.value();
                                                                let digits_only: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
                                                                let formatted = if raw.chars().all(|c| c.is_ascii_digit() || c == ' ' || c == '-')
                                                                    && !digits_only.is_empty()
                                                                    && digits_only.len() <= 9
                                                                {
                                                                    let mut out = String::new();
                                                                    for (i, ch) in digits_only.chars().enumerate() {
                                                                        if i > 0 && i % 3 == 0 {
                                                                            out.push(' ');
                                                                        }
                                                                        out.push(ch);
                                                                    }
                                                                    out
                                                                } else {
                                                                    raw
                                                                };
                                                                state.write().hero_code_input = formatted;
                                                            },
                                                            onkeydown: move |e| {
                                                                if e.key() == Key::Enter && !busy {
                                                                    spawn_connect_by_remote_code(
                                                                        state,
                                                                        hero_code_enter.clone(),
                                                                        hero_pwd_enter.clone(),
                                                                    );
                                                                } else if e.key() == Key::Escape {
                                                                    state.write().hero_history_open = false;
                                                                }
                                                            },
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            id: "p-hero-history-toggle",
                                                            class: if hero_history_open { "v6-hero-history-btn is-open" } else { "v6-hero-history-btn" },
                                                            title: "历史 9 位远控码与连接记录",
                                                            "aria-label": "连接历史",
                                                            disabled: busy,
                                                            onclick: move |_| {
                                                                let mut st = state.write();
                                                                let next = !st.hero_history_open;
                                                                if next {
                                                                    st.remote_code_history = load_remote_code_history();
                                                                }
                                                                st.hero_history_open = next;
                                                            },
                                                            Icon { kind: IconKind::History, size: 15 }
                                                            Icon { kind: IconKind::ChevronDown, size: 13 }
                                                        }
                                                        if hero_history_open {
                                                            div { class: "v6-hero-history-dropdown", role: "listbox", "aria-label": "9 位远控码连接历史",
                                                                if remote_code_history.is_empty() {
                                                                    div { class: "v6-hero-history-empty",
                                                                        "暂无 9 位远控码或连接历史"
                                                                    }
                                                                } else {
                                                                    for item in remote_code_history.iter().take(10).cloned() {
                                                                        {
                                                                            let display_code = format_history_target(&item);
                                                                            let fill_code = display_code.clone();
                                                                            let connect_target = item.target.clone();
                                                                            let remove_target = item.target.clone();
                                                                            let badge = history_kind_badge(&item.kind);
                                                                            let rel_time = format_history_relative_time(item.last_used_ms);
                                                                            let sub_text = if !item.label.is_empty() && item.label != display_code && !item.label.ends_with(&display_code) {
                                                                                if rel_time.is_empty() { item.label.clone() } else { format!("{} · {}", item.label, rel_time) }
                                                                            } else {
                                                                                rel_time
                                                                            };
                                                                            rsx! {
                                                                                div { class: "v6-hero-history-row",
                                                                                    button {
                                                                                        r#type: "button",
                                                                                        class: "v6-hero-history-item",
                                                                                        onclick: move |_| {
                                                                                            let mut st = state.write();
                                                                                            st.hero_code_input = fill_code.clone();
                                                                                            st.hero_history_open = false;
                                                                                        },
                                                                                        div { class: "v6-hero-history-main",
                                                                                            span { class: "v6-hero-history-code", "{display_code}" }
                                                                                            span { class: "v6-hero-history-badge", "{badge}" }
                                                                                        }
                                                                                        if !sub_text.is_empty() {
                                                                                            span { class: "v6-hero-history-sub", "{sub_text}" }
                                                                                        }
                                                                                    }
                                                                                    button {
                                                                                        r#type: "button",
                                                                                        class: "v6-hero-history-act",
                                                                                        title: "立即连接",
                                                                                        onclick: move |_| {
                                                                                            let pwd = state.read().hero_pwd_input.clone();
                                                                                            spawn_connect_by_remote_code(state, connect_target.clone(), pwd);
                                                                                        },
                                                                                        Icon { kind: IconKind::ArrowUpRight, size: 14 }
                                                                                    }
                                                                                    button {
                                                                                        r#type: "button",
                                                                                        class: "v6-hero-history-act is-del",
                                                                                        title: "移除此记录",
                                                                                        onclick: move |_| {
                                                                                            remove_remote_code_history_in_state(&mut state.write(), &remove_target);
                                                                                        },
                                                                                        Icon { kind: IconKind::X, size: 13 }
                                                                                    }
                                                                                }
                                                                            }
                                                                        }
                                                                    }
                                                                }
                                                                div { class: "v6-hero-history-foot",
                                                                    button {
                                                                        r#type: "button",
                                                                        class: "v6-hero-history-foot-btn",
                                                                        onclick: move |_| {
                                                                            let entries = routes::connection_history(None).unwrap_or_default();
                                                                            let mut st = state.write();
                                                                            st.hero_history_open = false;
                                                                            st.history_entries = entries;
                                                                            st.navigate_to_modal(ModalKind::HistoryRoutes {
                                                                                profile_filter: None,
                                                                                retry_reason: None,
                                                                            });
                                                                        },
                                                                        "查看全部历史"
                                                                    }
                                                                    if !remote_code_history.is_empty() {
                                                                        button {
                                                                            r#type: "button",
                                                                            class: "v6-hero-history-foot-btn is-danger",
                                                                            onclick: move |_| {
                                                                                clear_remote_code_history_in_state(&mut state.write());
                                                                            },
                                                                            "清空历史"
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                                div { class: "v6-hero-pwd-row",
                                                    div { class: "v6-hero-pwd-wrap",
                                                        input {
                                                            r#type: if hero_pwd_visible { "text" } else { "password" },
                                                            id: "p-hero-pwd-input",
                                                            class: "v6-hero-pwd-input",
                                                            placeholder: "对方的临时密码或固定密码（已信任的设备可不填）",
                                                            autocomplete: "off",
                                                            value: "{hero_pwd}",
                                                            disabled: busy,
                                                            oninput: move |e| {
                                                                state.write().hero_pwd_input = e.value();
                                                            },
                                                            onkeydown: move |e| {
                                                                if e.key() == Key::Enter && !busy {
                                                                    spawn_connect_by_remote_code(
                                                                        state,
                                                                        hero_code_enter2.clone(),
                                                                        hero_pwd_enter2.clone(),
                                                                    );
                                                                }
                                                            },
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            class: "v6-hero-eye-btn",
                                                            title: if hero_pwd_visible { "隐藏密码" } else { "显示密码" },
                                                            "aria-label": if hero_pwd_visible { "隐藏密码" } else { "显示密码" },
                                                            onclick: move |_| {
                                                                let cur = state.read().hero_pwd_visible;
                                                                state.write().hero_pwd_visible = !cur;
                                                            },
                                                            Icon { kind: if hero_pwd_visible { IconKind::EyeOff } else { IconKind::Eye }, size: 16 }
                                                        }
                                                    }
                                                    button {
                                                        r#type: "button",
                                                        id: "p-connect-main",
                                                        class: "p-btn p-primary p-connect-button pl-interactive",
                                                        disabled: busy,
                                                        onclick: move |_| {
                                                            spawn_connect_by_remote_code(
                                                                state,
                                                                hero_code_submit.clone(),
                                                                hero_pwd_submit.clone(),
                                                            );
                                                        },
                                                        span { "{connect_label}" }
                                                        Icon {
                                                            kind: if connecting {
                                                                IconKind::LoaderCircle
                                                            } else {
                                                                IconKind::ArrowUpRight
                                                            },
                                                            size: 16,
                                                            class: if connecting { "p-spinner".to_string() } else { String::new() },
                                                        }
                                                    }
                                                    if connecting || busy {
                                                        button {
                                                            r#type: "button",
                                                            class: "p-btn p-ghost p-cancel",
                                                            onclick: move |_| {
                                                                state.write().cancel_active_work();
                                                                announce(state, "已取消当前操作");
                                                            },
                                                            "取消"
                                                        }
                                                    }
                                                }
                                                label {
                                                    class: "v6-hero-remember",
                                                    input {
                                                        r#type: "checkbox",
                                                        id: "p-hero-remember-pwd",
                                                        checked: hero_remember_pwd,
                                                        disabled: busy,
                                                        onchange: move |e| {
                                                            state.write().hero_remember_password = e.checked();
                                                        },
                                                    }
                                                    span { "记住此设备连接密码（本地加密保存）" }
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
                                    }
                                }
                            }
                        }

                        if !all_devices.is_empty() {
                            section { class: "p-devices-section",
                                div { class: "p-section-head",
                                    span {
                                        "我的设备"
                                        span { class: "v6-count", "{all_devices.len()}" }
                                    }
                                    small { class: "v6-section-tip", "点「连接」开始远控 · 右键或「…」可改名、传文件" }
                                }
                                div { class: "{others_grid_class}",
                                    for item in all_devices {
                                        DeviceRow {
                                            state,
                                            target: item.target().to_owned(),
                                            name: item.name.clone(),
                                            address: item.address.clone(),
                                        }
                                    }
                                }
                            }
                        } else {
                            section { class: "p-devices-section",
                                div { class: "p-section-head",
                                    span { "我的设备" }
                                }
                                div { class: "v6-dev-empty",
                                    span { class: "v6-dev-empty-icon", Icon { kind: IconKind::Monitor, size: 20 } }
                                    div { class: "v6-dev-empty-copy",
                                        strong { "还没有保存的设备" }
                                        small { "用上方远控码连接成功后，设备会自动出现在这里；同一局域网内的电脑也可以直接搜索添加。" }
                                    }
                                    button {
                                        r#type: "button",
                                        class: "p-btn p-secondary v6-sm",
                                        "data-act": "empty-discover",
                                        onclick: move |_| {
                                            let mut st = state.write();
                                            st.discovered.clear();
                                            st.navigate_to_modal(ModalKind::Discovered);
                                            drop(st);
                                            spawn_action(state, Action::Discover, "正在搜索附近电脑…");
                                        },
                                        Icon { kind: IconKind::Radar, size: 15 }
                                        span { "搜索附近电脑" }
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
    // Temporary password is masked by default; the eye button reveals it on demand.
    let mut temp_pwd_shown = use_signal(|| false);
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let host = s.local_host.clone();
    let busy = s.local_host_busy;
    let err = s.local_host_error.clone();
    let copied = s.invite_copied;
    let temp_pwd_editing = s.host_temp_pwd_editing;    let temp_pwd_draft = s.host_temp_pwd_draft.clone();
    let custom_minutes_draft = s.host_temp_pwd_custom_minutes_draft.clone();
    drop(s);

    let exe_rotate = exe_path.clone();
    let exe_rotate_temp = exe_path.clone();
    let exe_set_temp = exe_path.clone();
    let exe_set_rotation = exe_path.clone();
    let exe_set_rotation_custom = exe_path.clone();
    let exe_approve = exe_path.clone();
    let exe_reject = exe_path;
    let rotation_mode = if host.temp_password_rotation_mode.trim().is_empty() {
        "afterUse".to_string()
    } else {
        host.temp_password_rotation_mode.clone()
    };
    let rotation_minutes_val = if host.temp_password_rotation_minutes == 0 {
        30
    } else {
        host.temp_password_rotation_minutes
    };
    let invite_on = host.enabled || host.link.is_some();
    let link_text = host.link.as_ref().map(|l| (**l).clone());
    let inline_qr_svg = link_text.as_deref().and_then(|l| qr_svg_markup_sized(l, 104));
    let remote_code_formatted = if host.remote_code.trim().is_empty() {
        String::new()
    } else {
        piulink_host_core::access_authority::format_remote_code(&host.remote_code)
    };
    let temp_password_text = host.temp_password.trim().to_string();
    let temp_password_masked = "•".repeat(temp_password_text.chars().count().clamp(6, 10));
    let machine_name = std::env::var("COMPUTERNAME")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "本机电脑".to_string());
    let primary_ip = host
        .addresses
        .first()
        .cloned()
        .unwrap_or_default();
    let host_port_display = if host.host_port == 0 {
        crate::devices::DEFAULT_PORT
    } else {
        host.host_port
    };
    let svc_not_installed = host.stream_service_state.as_deref() == Some("NotInstalled");
    let svc_running_port_down = host.stream_service_running && !host.stream_port_listening;
    let status_dot_class = if !host.installed {
        "p-dot"
    } else if host.ready {
        "p-dot online"
    } else {
        "p-dot warning"
    };
    let status_text = if !host.installed {
        "未检测到本机被控组件".to_string()
    } else if !host.ready {
        if svc_not_installed {
            "串流服务未注册 (PiuLinkRustStream)".to_string()
        } else if host.service_stopped {
            format!("串流服务已停止 · :{host_port_display}")
        } else if svc_running_port_down {
            if let Some(ref issue) = host.stream_engine_issue {
                issue.clone()
            } else {
                format!("服务运行中但端口 :{host_port_display} 未监听")
            }
        } else if !host.display_ready {
            "无物理屏且未装虚拟屏幕".to_string()
        } else {
            format!("串流服务未就绪 · :{host_port_display}")
        }
    } else if host.link.is_some() {
        if primary_ip.is_empty() {
            "邀请已开启".to_string()
        } else {
            format!("邀请已开启 · {primary_ip}")
        }
    } else if host.enabled {
        "正在生成邀请链接…".to_string()
    } else {
        if primary_ip.is_empty() {
            "被控服务就绪 · 邀请未开启".to_string()
        } else {
            format!("服务就绪 · {primary_ip}")
        }
    };

    rsx! {
        aside { class: "p-host-home-card", "aria-label": "远程邀请",
            div { class: "p-host-home-head",
                h2 {
                    span { class: "v6-step-badge is-soft", "2" }
                    "让别人控制本机"
                }
                span {
                    class: "p-badge",
                    "data-act": "home-service-status",
                    if !host.installed {
                        "未安装"
                    } else if !host.ready {
                        "服务待就绪"
                    } else if !host.has_password && temp_password_text.is_empty() {
                        "待设密码"
                    } else {
                        "已默认开启"
                    }
                }
            }

            if let (Some(aid), Some(alabel)) = (host.approval_id, host.approval_label.clone()) {
                div { class: "p-banner", style: "margin: 0 0 10px; flex-wrap: wrap; gap: 8px;",
                    Icon { kind: IconKind::Shield, size: 15 }
                    span { strong { "连接请求：{alabel}" } }
                    div { style: "display: inline-flex; gap: 6px; margin-left: auto;",
                        button {
                            r#type: "button",
                            class: "p-btn p-ghost v6-sm",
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
                            class: "p-btn p-primary v6-sm",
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
            }

            if !err.is_empty() {
                p { class: "p-form-error", style: "margin: 0 0 8px;", "{err}" }
            }

            if host.installed && host.ready {
                p { class: "v6-host-hint",
                    "把远控码和临时密码告诉对方，即可连接本机。"
                }
            }

            if host.installed && !host.ready {
                div {
                    class: "p-banner is-warning",
                    role: "status",
                    style: "margin: 0 0 10px; display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px;",
                    span {
                        if svc_not_installed {
                            "未检测到 PiuLinkRustStream 服务，请修复安装"
                        } else if host.service_stopped {
                            "本机串流服务已停止，暂不可被连接"
                        } else if svc_running_port_down {
                            "服务运行中但引擎未监听，建议重启服务"
                        } else if !host.display_ready {
                            "未检测到可用显示器或虚拟屏幕"
                        } else {
                            "本机串流服务未就绪"
                        }
                    }
                    div { style: "display: inline-flex; gap: 6px; margin-left: auto;",
                        if !host.display_ready && !host.vdd_installed {
                            button {
                                r#type: "button",
                                class: "p-btn p-primary v6-sm",
                                disabled: busy,
                                onclick: move |_| {
                                    spawn_host_action(state, "wingetVdd", "虚拟屏驱动安装完成");
                                },
                                "一键安装 VDD"
                            }
                        } else if !svc_not_installed && host.display_ready {
                            if svc_running_port_down {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary v6-sm",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_restart_host_engine(state, "已重启本机串流服务");
                                    },
                                    "重启服务"
                                }
                            } else {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary v6-sm",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_host_action(state, "start", "已启动本机串流服务");
                                    },
                                    "启动服务"
                                }
                            }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-ghost v6-sm",
                            onclick: move |_| {
                                let (tx, gen) = {
                                    let mut st = state.write();
                                    st.set_settings_scope(SettingsScope::Client);
                                    st.set_settings_tab(SettingsTab::Diagnostics);
                                    st.logs_generation = st.logs_generation.wrapping_add(1);
                                    st.logs_loading = true;
                                    st.navigate_to_modal(ModalKind::Settings);
                                    (st.tx.clone(), st.logs_generation)
                                };
                                spawn_refresh_host_all(state);
                                std::thread::spawn(move || {
                                    let _ = tx.send(UiEvent::LogsLoaded(gen, settings::load_logs()));
                                });
                            },
                            "排查"
                        }
                    }
                }
            }

            if host.active_stream_count > 0 {
                div {
                    class: "p-banner is-success",
                    role: "status",
                    style: "margin: 0 0 10px; display: flex; align-items: center; justify-content: space-between; gap: 8px;",
                    span {
                        strong { "正在被远程连接" }
                    }
                    button {
                        r#type: "button",
                        class: "p-btn p-danger v6-sm",
                        disabled: busy,
                        onclick: move |_| {
                            spawn_host_action(state, "disconnectStream", "已断开当前远端连接");
                        },
                        "断开串流"
                    }
                }
            }

            div { class: "v6-host-center",
                if invite_on {
                    if let Some(svg) = inline_qr_svg.as_ref() {
                        button {
                            r#type: "button",
                            class: "p-qr-inline-frame",
                            title: "点击放大二维码",
                            "aria-label": "点击放大二维码",
                            onclick: move |_| {
                                let mut st = state.write();
                                st.invite_copied = false;
                                st.navigate_to_modal(ModalKind::HostInviteQr);
                            },
                            dangerous_inner_html: "{svg}",
                        }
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
                } else {
                    div { class: "v6-host-art", "aria-hidden": "true", dangerous_inner_html: "{HOST_LAPTOP_SVG}" }
                }
                strong { class: "v6-host-name", "{machine_name}" }
                div { class: "v6-host-status",
                    span { class: "{status_dot_class}" }
                    span { "{status_text}" }
                }
                if invite_on && inline_qr_svg.is_some() {
                    small { class: "v6-host-scan-tip",
                        Icon { kind: IconKind::QrCode, size: 12 }
                        span { "手机扫码也能连接" }
                    }
                }
            }

            if host.installed && (!remote_code_formatted.is_empty() || !temp_password_text.is_empty()) {
                div { class: "v6-host-code-box",
                    if !remote_code_formatted.is_empty() {
                        {
                            let code_copy = remote_code_formatted.clone();
                            rsx! {
                                div { class: "v6-host-code-row is-cred",
                                    span { class: "v6-host-code-label", "本机远控码" }
                                    span { class: "v6-host-code-val is-primary", "{remote_code_formatted}" }
                                    div { class: "v6-host-code-btns",
                                        button {
                                            r#type: "button",
                                            class: "p-icon-button v6-host-mini-btn",
                                            "data-act": "home-copy-remote-code",
                                            title: "复制本机远控码",
                                            "aria-label": "复制本机远控码",
                                            onclick: move |_| {
                                                if copy_text(&code_copy) {
                                                    announce(state, "已复制本机远控码");
                                                } else {
                                                    announce(state, "复制失败，请重试");
                                                }
                                            },
                                            Icon { kind: IconKind::Copy, size: 13 }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if !temp_password_text.is_empty() {
                        {
                            let pwd_copy = temp_password_text.clone();
                            let pwd_edit_init = temp_password_text.clone();
                            let exe_temp = exe_rotate_temp.clone();
                            let exe_save_temp = exe_set_temp.clone();
                            let draft_val = temp_pwd_draft.clone();
                            let draft_submit = temp_pwd_draft.clone();
                            rsx! {
                                div { class: "v6-host-code-row is-cred",
                                    span { class: "v6-host-code-label", "临时密码" }
                                    if temp_pwd_editing {
                                        input {
                                            r#type: "text",
                                            class: "v6-host-temp-input",
                                            placeholder: "4-32 位临时密码",
                                            value: "{draft_val}",
                                            disabled: busy,
                                            oninput: move |e| {
                                                state.write().host_temp_pwd_draft = e.value();
                                            },
                                        }
                                        div { class: "v6-host-code-btns",
                                            button {
                                                r#type: "button",
                                                class: "p-btn p-primary v6-host-mini-save",
                                                disabled: busy,
                                                onclick: move |_| {
                                                    let next = draft_submit.trim().to_string();
                                                    if next.len() < 4 || next.len() > 32 {
                                                        announce(state, "临时密码长度需在 4 到 32 位之间");
                                                        return;
                                                    }
                                                    state.write().local_host_busy = true;
                                                    state.write().host_temp_pwd_editing = false;
                                                    let exe = exe_save_temp.clone();
                                                    let tx = state.read().tx.clone();
                                                    std::thread::spawn(move || {
                                                        let stop = AtomicBool::new(false);
                                                        let result = settings::set_local_temp_password(&exe, next, &stop);
                                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                            result,
                                                            notice: "已修改本机临时密码并生效",
                                                        });
                                                    });
                                                },
                                                "保存"
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-icon-button v6-host-mini-btn",
                                                title: "取消",
                                                onclick: move |_| {
                                                    state.write().host_temp_pwd_editing = false;
                                                },
                                                "×"
                                            }
                                        }
                                    } else {
                                        span {
                                            class: if temp_pwd_shown() { "v6-host-code-val is-primary" } else { "v6-host-code-val is-primary is-masked" },
                                            if temp_pwd_shown() { "{temp_password_text}" } else { "{temp_password_masked}" }
                                        }
                                        div { class: "v6-host-code-btns",
                                            button {
                                                r#type: "button",
                                                class: "p-icon-button v6-host-mini-btn",
                                                "data-act": "home-toggle-temp-password",
                                                title: if temp_pwd_shown() { "隐藏临时密码" } else { "显示临时密码" },
                                                "aria-label": if temp_pwd_shown() { "隐藏临时密码" } else { "显示临时密码" },
                                                "aria-pressed": temp_pwd_shown(),
                                                onclick: move |_| {
                                                    let next = !temp_pwd_shown();
                                                    temp_pwd_shown.set(next);
                                                },
                                                Icon { kind: if temp_pwd_shown() { IconKind::EyeOff } else { IconKind::Eye }, size: 13 }
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-icon-button v6-host-mini-btn",
                                                "data-act": "home-edit-temp-password",
                                                title: "自定义修改临时密码",
                                                "aria-label": "自定义修改临时密码",
                                                disabled: busy,
                                                onclick: move |_| {
                                                    let mut st = state.write();
                                                    st.host_temp_pwd_draft = pwd_edit_init.clone();
                                                    st.host_temp_pwd_editing = true;
                                                },
                                                Icon { kind: IconKind::Pencil, size: 13 }
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-icon-button v6-host-mini-btn",
                                                "data-act": "home-copy-temp-password",
                                                title: "复制临时密码",
                                                "aria-label": "复制临时密码",
                                                onclick: move |_| {
                                                    if copy_text(&pwd_copy) {
                                                        announce(state, "已复制临时密码");
                                                    } else {
                                                        announce(state, "复制失败，请重试");
                                                    }
                                                },
                                                Icon { kind: IconKind::Copy, size: 13 }
                                            }
                                            button {
                                                r#type: "button",
                                                class: "p-icon-button v6-host-mini-btn",
                                                "data-act": "home-rotate-temp-password",
                                                title: "刷新临时密码",
                                                "aria-label": "刷新临时密码",
                                                disabled: busy,
                                                onclick: move |_| {
                                                    state.write().local_host_busy = true;
                                                    let exe = exe_temp.clone();
                                                    let tx = state.read().tx.clone();
                                                    std::thread::spawn(move || {
                                                        let stop = AtomicBool::new(false);
                                                        let result = settings::rotate_local_temp_password(&exe, &stop);
                                                        let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                            result,
                                                            notice: "已刷新本机临时密码",
                                                        });
                                                    });
                                                },
                                                Icon { kind: IconKind::RefreshCw, size: 13 }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        {
                            let exe_sel = exe_set_rotation.clone();
                            let exe_custom = exe_set_rotation_custom.clone();
                            let mode_val = rotation_mode.clone();
                            let custom_draft_val = custom_minutes_draft.clone();
                            let custom_draft_submit = custom_minutes_draft.clone();
                            rsx! {
                                div { class: "v6-host-code-row v6-host-rotation-row",
                                    span { class: "v6-host-code-label", "切换策略" }
                                    select {
                                        class: "v6-host-rotation-select",
                                        "data-act": "home-temp-password-rotation-select",
                                        value: "{mode_val}",
                                        disabled: busy,
                                        onchange: move |e| {
                                            let next_mode = e.value();
                                            let (mins, notice) = match next_mode.as_str() {
                                                "every5Min" => (None, "已设为每 5 分钟切换临时密码"),
                                                "every10Min" => (None, "已设为每 10 分钟切换临时密码"),
                                                "customMinutes" => (
                                                    Some(rotation_minutes_val),
                                                    "已设为按指定时间切换临时密码",
                                                ),
                                                "never" => (None, "已设为不自动切换临时密码"),
                                                _ => (None, "已设为临时密码用一次后切换"),
                                            };
                                            if next_mode == "customMinutes" {
                                                state.write().host_temp_pwd_custom_minutes_draft =
                                                    rotation_minutes_val.to_string();
                                            }
                                            state.write().local_host_busy = true;
                                            let exe = exe_sel.clone();
                                            let tx = state.read().tx.clone();
                                            std::thread::spawn(move || {
                                                let stop = AtomicBool::new(false);
                                                let result = settings::set_local_temp_password_rotation(
                                                    &exe, next_mode, mins, &stop,
                                                );
                                                let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                    result,
                                                    notice,
                                                });
                                            });
                                        },
                                        option { value: "afterUse", "用一次切换" }
                                        option { value: "every5Min", "5 分钟切换" }
                                        option { value: "every10Min", "10 分钟切换" }
                                        option { value: "customMinutes", "指定时间切换" }
                                        option { value: "never", "不切换" }
                                    }
                                }
                                if mode_val == "customMinutes" {
                                    div { class: "v6-host-code-row v6-host-rotation-custom-row",
                                        span { class: "v6-host-code-label", "间隔(分钟)" }
                                        input {
                                            r#type: "number",
                                            class: "v6-host-temp-input v6-host-rotation-input",
                                            min: "1",
                                            max: "1440",
                                            value: "{custom_draft_val}",
                                            disabled: busy,
                                            oninput: move |e| {
                                                state.write().host_temp_pwd_custom_minutes_draft = e.value();
                                            },
                                        }
                                        button {
                                            r#type: "button",
                                            class: "p-btn p-primary v6-host-mini-save",
                                            "data-act": "home-temp-password-rotation-save",
                                            disabled: busy,
                                            onclick: move |_| {
                                                let parsed = custom_draft_submit.trim().parse::<u32>().ok();
                                                let Some(mins) = parsed.filter(|m| (1..=1440).contains(m)) else {
                                                    announce(state, "请输入 1 到 1440 之间的分钟数");
                                                    return;
                                                };
                                                state.write().local_host_busy = true;
                                                let exe = exe_custom.clone();
                                                let tx = state.read().tx.clone();
                                                std::thread::spawn(move || {
                                                    let stop = AtomicBool::new(false);
                                                    let result = settings::set_local_temp_password_rotation(
                                                        &exe,
                                                        "customMinutes".to_string(),
                                                        Some(mins),
                                                        &stop,
                                                    );
                                                    let _ = tx.send(UiEvent::LocalInviteUpdated {
                                                        result,
                                                        notice: "已保存临时密码切换间隔",
                                                    });
                                                });
                                            },
                                            "保存"
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "v6-host-code-row",
                        span { class: "v6-host-code-label", "固定密码" }
                        span { class: "v6-host-code-val v6-host-fixed-status",
                            if host.has_password { "已设置" } else { "未设置" }
                        }
                        div { class: "v6-host-code-btns",
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-host-mini-save",
                                "data-act": "home-set-fixed-password",
                                onclick: move |_| {
                                    let mut st = state.write();
                                    st.set_settings_scope(SettingsScope::Host);
                                    st.set_host_tab(HostSettingsTab::Security);
                                    st.navigate_to_modal(ModalKind::Settings);
                                },
                                if host.has_password { "修改" } else { "设置" }
                            }
                        }
                    }
                }
            }

            if invite_on {
                div { class: "v6-host-actions",
                    if let Some(link) = link_text.clone() {
                        button {
                            r#type: "button",
                            class: "p-btn p-tint v6-host-copy-btn",
                            onclick: move |_| {
                                if copy_text(&link) {
                                    state.write().invite_copied = true;
                                    announce(state, "已复制本机邀请链接");
                                } else {
                                    announce(state, "复制失败，请重试");
                                }
                            },
                            Icon { kind: if copied { IconKind::CircleCheck } else { IconKind::Copy }, size: 15 }
                            span { if copied { "已复制链接" } else { "复制邀请链接" } }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "p-btn p-tint v6-host-icon-btn",
                        title: "放大查看二维码",
                        "aria-label": "放大查看二维码",
                        onclick: move |_| {
                            let mut st = state.write();
                            st.invite_copied = false;
                            st.navigate_to_modal(ModalKind::HostInviteQr);
                        },
                        Icon { kind: IconKind::QrCode, size: 16 }
                    }
                    button {
                        r#type: "button",
                        class: "p-btn p-secondary v6-host-icon-btn",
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
                        Icon { kind: IconKind::RefreshCw, size: 15 }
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
                    span { class: "v6-host-foot-label", "本机被控中心" }
                    if let Some(count) = host.authorized_device_count {
                        span { class: "v6-host-foot-meta", "{count} 台已信任" }
                    }
                    Icon { kind: IconKind::ChevronRight, size: 15 }
                }
            }
        }
    }
}

#[component]
pub(super) fn HomeFooterBar(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let (status_text, dot_cls) = if s.connecting && !s.connection_text.is_empty() {
        (s.connection_text.clone(), "p-dot online")
    } else if !s.error.is_empty() {
        (format!("连接异常：{}", s.error), "p-dot warn")
    } else if s.local_host.installed && !s.local_host.ready {
        (
            format!(
                "被控端串流服务已停止或未就绪（端口 {}）· 请点击右上角「设备自查」排查",
                if s.local_host.host_port == 0 {
                    crate::devices::DEFAULT_PORT
                } else {
                    s.local_host.host_port
                }
            ),
            "p-dot warn",
        )
    } else if s.local_host.ready {
        (
            format!(
                "客户端与被控端已就绪 · 默认端口 {}",
                crate::devices::DEFAULT_PORT
            ),
            "p-dot online",
        )
    } else {
        (
            "未安装本机接收组件 · 仅客户端控制模式".to_string(),
            "p-dot offline",
        )
    };
    drop(s);
    rsx! {
        footer { class: "p-footer-bar",
            div { class: "p-footer-status",
                span { class: "{dot_cls}" }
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
                    class: "p-community-pill",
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
                        let (tx, gen) = {
                            let mut st = state.write();
                            st.menu_open = false;
                            st.settings_scope = SettingsScope::Client;
                            st.settings_tab = SettingsTab::Diagnostics;
                            st.diag_confirm_open = false;
                            st.diag_result.clear();
                            st.logs_generation = st.logs_generation.wrapping_add(1);
                            st.logs_loading = true;
                            st.navigate_to_modal(ModalKind::Settings);
                            (st.tx.clone(), st.logs_generation)
                        };
                        std::thread::spawn(move || {
                            let _ = tx.send(UiEvent::LogsLoaded(gen, settings::load_logs()));
                        });
                    },
                    Icon { kind: IconKind::Upload, size: 14 }
                    span { "上传日志反馈" }
                }
                button {
                    r#type: "button",
                    class: "p-community-pill p-skill-export-btn",
                    title: "导出便携式诊断包 (piulink-diagnose-skill.zip)",
                    onclick: move |_| trigger_export_skill(state),
                    Icon { kind: IconKind::ArrowDownToLine, size: 14 }
                    span { "导出诊断包" }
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
    address: String,
) -> Element {
    let target_sel = target.clone();
    let target_connect = target.clone();
    let target_menu_ctx = target.clone();
    let target_menu_btn = target.clone();
    let dev_name = name.clone();
    let dev_name_connect = name.clone();
    let dev_name_btn = name.clone();
    let temp_dev = Device {
        id: None,
        name: name.clone(),
        address: address.clone(),
        ..Device::default()
    };
    let is_local = is_local_machine_device(&temp_dev);
    let (busy, online_state) = {
        let s = state.read();
        let online = if is_local {
            Some(s.local_host.ready)
        } else {
            s.device_online.get(&target).copied()
        };
        (s.busy, online)
    };
    let (status_dot_cls, status_word) = match online_state {
        Some(true) => ("p-dot online", "在线"),
        Some(false) => ("p-dot offline", "离线"),
        None => ("p-dot offline", "未检测"),
    };
    let route_label = if is_local {
        "本机"
    } else if address.trim().is_empty() {
        "已配对设备"
    } else if crate::devices::routes::is_p2p_loopback_address(&address) {
        "P2P 邀请"
    } else if is_lan_address(&address) {
        "局域网"
    } else {
        "公网直连"
    };
    let sub_label = if address.trim().is_empty() {
        "已配对主机".to_string()
    } else {
        address.clone()
    };

    rsx! {
        div { class: "p-device-card pl-interactive",
            button {
                r#type: "button",
                class: "p-device-main",
                oncontextmenu: move |e| {
                    e.prevent_default();
                    let coords = e.data().client_coordinates();
                    open_device_menu(state, target_menu_ctx.clone(), coords.x, coords.y);
                },
                onclick: move |_| {
                    {
                        let mut st = state.write();
                        st.selected_id = target_sel.clone();
                        st.error.clear();
                        st.sync_draft_from_selected();
                    }
                    if !is_local {
                        let dev_name_r = dev_name.clone();
                        spawn_background_receiver(state, target_sel.clone(), dev_name_r);
                    }
                },
                span { class: "v6-dev-thumb",
                    Icon { kind: IconKind::Monitor, size: 18 }
                }
                div { class: "v6-dev-info",
                    span { class: "p-device-name",
                        "{name}"
                        if is_local {
                            span { class: "p-local-badge", "本机" }
                        }
                    }
                    small { class: "v6-dev-sub", "{sub_label}" }
                }
                div { class: "v6-dev-status",
                    div { class: "v6-dev-status-top",
                        span { class: "{status_dot_cls}" }
                        span { "{status_word}" }
                    }
                    small { class: "v6-dev-status-sub", "{route_label}" }
                }
            }
            div { class: "v6-dev-actions",
                button {
                    r#type: "button",
                    class: "p-btn p-tint v6-sm v6-dev-connect",
                    "aria-label": "连接 {dev_name_connect}",
                    disabled: busy,
                    onclick: move |e| {
                        e.stop_propagation();
                        {
                            let mut st = state.write();
                            st.selected_id = target_connect.clone();
                            st.error.clear();
                            st.sync_draft_from_selected();
                        }
                        if is_local {
                            state.write().navigate_to_modal(ModalKind::SelfStreamConfirm {
                                target: target_connect.clone(),
                                name: dev_name_connect.clone(),
                                app_name: None,
                                app_id: None,
                            });
                        } else {
                            start_stream(state, target_connect.clone(), "Desktop".to_string(), None, None);
                        }
                    },
                    "连接"
                }
                button {
                    r#type: "button",
                    class: "p-icon-button v6-dev-more",
                    "aria-label": "{dev_name_btn}的更多操作",
                    title: "更多操作",
                    onclick: move |e| {
                        e.stop_propagation();
                        let coords = e.data().client_coordinates();
                        open_device_menu(state, target_menu_btn.clone(), coords.x, coords.y);
                    },
                    Icon { kind: IconKind::Ellipsis, size: 16 }
                }
            }
        }
    }
}

pub(super) fn open_device_menu(mut state: Signal<MatteUiState>, target: String, click_x: f64, click_y: f64) {
    let mut st = state.write();
    if st.modal != ModalKind::None {
        st.menu_open = false;
        return;
    }
    if st.menu_open && st.selected_id == target {
        st.menu_open = false;
        return;
    }
    st.selected_id = target;
    st.sync_draft_from_selected();
    let win = dioxus::desktop::window();
    let scale = win.window.scale_factor().max(1.0);
    let inner = win.window.inner_size();
    let logical_w = inner.width as f64 / scale;
    let logical_h = inner.height as f64 / scale;
    let max_left = (logical_w - 240.0).max(16.0);
    let max_top = (logical_h - 380.0).max(56.0);
    st.menu_pos = (
        (click_x - 200.0).clamp(16.0, max_left),
        (click_y + 10.0).clamp(56.0, max_top),
    );
    st.menu_open = true;
}

#[component]
pub(super) fn ContextMenu(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let dev = s.selected_device().cloned();
    let (mx, my) = s.menu_pos;
    let busy = s.busy;
    let menu_style = format!(
        "left: {mx:.0}px; top: {my:.0}px; right: auto; max-height: calc(100vh - {:.0}px);",
        my + 16.0
    );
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
                disabled: busy,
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
                disabled: busy,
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
                disabled: busy,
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
