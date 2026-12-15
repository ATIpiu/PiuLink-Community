use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
use dioxus::prelude::*;
use std::sync::atomic::AtomicBool;

use crate::commands::Action;
use crate::matte_icons::{Icon, IconKind};
use crate::settings::{self};

use super::actions::*;
use super::modals_info::*;
use super::state::*;
use super::types::*;
use super::window::*;

use super::settings_client_stream;

pub(super) fn render_client_settings_only(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let tab = s.settings_tab;
    let tab_gen = s.tab_transition_gen;
    let exe_path = s.exe_path.clone();
    let dev = s.selected_device().cloned();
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
        s.displays_for_selected(),
        draft_display.as_deref(),
        privacy_enabled,
        &stgs.resolution,
        stgs.frames_per_second,
        stgs.extras.display_scale_percent,
    );
    let loaded_displays_count = s.displays_for_selected().len();
    let streaming_selected = s.is_streaming_selected_device();
    let can_reconfigure = s.can_reconfigure_active_stream();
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
    let diag_desc = s.diag_desc.clone();
    let diag_busy = s.diag_busy;
    let diag_res = s.diag_result.clone();
    let diag_confirm_open = s.diag_confirm_open;
    let diag_preview = s.diag_preview.clone();
    let upd_busy = s.update_busy;
    let upd_status = s.update_status.clone();
    let upd_rel = s.update_release.clone();
    let prepared_update = s.prepared_update.clone();
    let _host_port_display = if s.local_host.host_port == 0 {
        crate::devices::DEFAULT_PORT
    } else {
        s.local_host.host_port
    };
    let busy = s.busy;
    drop(s);

    let ver_label = settings::installed_version_label(&exe_path);
    let exe_upd = exe_path.clone();
    let exe_dl = exe_path.clone();

    rsx! {
        div { class: "p-modal-body",
                div { class: "p-tabs",
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Stream { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Stream); },
                        "画面与连接"
                    }
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Appearance { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Appearance); },
                        "外观体验"
                    }
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Diagnostics { "p-tab is-active" } else { "p-tab" },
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
                        class: if tab == SettingsTab::Updates { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Updates); },
                        "版本与更新"
                    }
                    button {
                        r#type: "button",
                        class: if tab == SettingsTab::Community { "p-tab is-active" } else { "p-tab" },
                        onclick: move |_| { state.write().set_settings_tab(SettingsTab::Community); },
                        "社区与反馈"
                    }
                }

                div {
                    key: "settings-tab-{tab_gen}",
                    class: "pl-tab-panel",
                    match tab {
                    SettingsTab::Stream => settings_client_stream::render_client_stream_tab(state),
                SettingsTab::Appearance => rsx! {
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "主题" }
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
                                        state.write().matte_theme = theme_opt;
                                        if let Err(err) = settings::save_matte_theme(theme_opt) {
                                            announce(state, err);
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
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "界面效果" }
                        label { class: "p-setting-row",
                            span {
                                "透明效果"
                                small { "关闭后使用更实的雾面底色" }
                            }
                            input {
                                class: "p-switch",
                                r#type: "checkbox",
                                checked: transparent,
                                onchange: move |e| { state.write().transparent = e.checked(); },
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
                                onchange: move |e| { state.write().reduced_motion = e.checked(); },
                            }
                        }
                        p { class: "p-note", "设置自动保存" }
                    }
                },
                SettingsTab::Diagnostics => rsx! {
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "客户端运行日志" }
                        div { class: "p-inline-actions", style: "margin-top: 0;",
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                disabled: logs_loading,
                                onclick: move |_| {
                                    state.write().logs_loading = true;
                                    let tx = state.read().tx.clone();
                                    std::thread::spawn(move || {
                                        let _ = tx.send(UiEvent::LogsLoaded(settings::load_logs()));
                                    });
                                },
                                "刷新日志"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                onclick: move |_| {
                                    let txt = state.read().logs_text.clone();
                                    if copy_text(&txt) {
                                        announce(state, "已复制日志");
                                    }
                                },
                                "复制日志"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-ghost",
                                onclick: move |_| match settings::log_directory() {
                                    Ok(dir) => {
                                        let _ = std::fs::create_dir_all(&dir);
                                        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
                                    }
                                    Err(e) => announce(state, e),
                                },
                                "打开日志目录"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-danger",
                                onclick: move |_| match settings::clear_logs() {
                                    Ok(()) => {
                                        state.write().logs_text = "日志已清空。".to_string();
                                        announce(state, "日志已清空");
                                    }
                                    Err(e) => announce(state, e),
                                },
                                "清空"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                onclick: move |_| trigger_export_skill(state),
                                Icon { kind: IconKind::ArrowDownToLine, size: 15 }
                                span { "导出 AI 诊断 Skill" }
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
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "上传脱敏诊断摘要" }
                        label { class: "p-form-field", style: "margin-top: 4px;", "问题描述（可选，自动过滤 IP、路径与链接）" }
                        input {
                            class: "p-field",
                            placeholder: "例如：切换分辨率后连接超时",
                            value: "{diag_desc}",
                            oninput: move |e| {
                                let mut st = state.write();
                                st.diag_desc = e.value();
                                st.diag_confirm_open = false;
                                st.diag_preview.clear();
                            },
                        }
                        if !diag_confirm_open {
                            div { class: "p-inline-actions",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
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
                                    span { if diag_busy { "正在上传…" } else { "上传诊断日志" } }
                                }
                            }
                        } else {
                            div { class: "p-banner", style: "margin-top: 10px;",
                                Icon { kind: IconKind::Shield, size: 16 }
                                span { "请核对下面的报告。报告包含应用版本、系统信息、诊断事件和你填写的描述。请确认描述中没有私人信息。" }
                            }
                            pre { class: "p-log-box", "{diag_preview}" }
                            div { class: "p-inline-actions",
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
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
                                    class: "p-btn p-primary",
                                    disabled: diag_busy,
                                    onclick: move |_| {
                                        let (preview, tx) = {
                                            let mut st = state.write();
                                            if !st.diag_confirm_open || st.diag_busy {
                                                return;
                                            }
                                            st.diag_confirm_open = false;
                                            st.diag_busy = true;
                                            (std::mem::take(&mut st.diag_preview), st.tx.clone())
                                        };
                                        std::thread::spawn(move || {
                                            let res = settings::upload_diagnostics(&preview);
                                            let _ = tx.send(UiEvent::DiagnosticsUploaded(res));
                                        });
                                    },
                                    Icon { kind: IconKind::Upload, size: 15 }
                                    span { "允许并上传" }
                                }
                            }
                        }
                        if !diag_res.is_empty() {
                            p { class: "p-note", "{diag_res}" }
                        }
                    }
                },
                SettingsTab::Updates => rsx! {
                    section { class: "p-modal-group",
                        div { class: "p-modal-group-title", "整包版本信息与统一增量更新" }
                        div { class: "p-banner",
                            span { class: "p-dot online" }
                            span { "当前 PiuLink 版本：{ver_label}（控制端与被控端整包统一更新）" }
                        }
                        p { class: "p-note", "PiuLink 采用整包统一分发，不再区分控制端与被控端安装包；自动复用本地已有组件进行增量更新下载。" }
                        if !upd_status.is_empty() {
                            div { class: "p-banner",
                                Icon { kind: IconKind::CircleCheck, size: 16 }
                                span { "{upd_status}" }
                            }
                        }
                        div { class: "p-inline-actions",
                            if let Some(installer) = prepared_update.clone() {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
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
                                class: if prepared_update.is_some() { "p-btn p-secondary" } else { "p-btn p-primary" },
                                disabled: upd_busy,
                                onclick: move |_| {
                                    state.write().update_busy = true;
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
                                        class: "p-btn p-secondary",
                                        disabled: upd_busy,
                                        onclick: move |_| {
                                            state.write().update_busy = true;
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
                                class: "p-btn p-secondary",
                                onclick: move |_| open_external_url(URL_OFFICIAL_DOWNLOAD),
                                "前往官网下载"
                            }
                        }
                    }
                },
                SettingsTab::Community => rsx! {
                    CommunitySections {}
                    section { class: "p-modal-group",
                        div { class: "p-about-hero",
                            span { class: "p-note", style: "margin-top: 0;", "PiuLink v{ver_label} · 开源免费远程桌面与游戏串流" }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                onclick: move |_| { state.write().navigate_to_modal(ModalKind::About); },
                                "关于 PiuLink"
                            }
                        }
                    }
                },
                }
                }
        }
        if tab == SettingsTab::Stream {
            div { class: "p-modal-foot",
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
                            let default_res = crate::devices::save_default_stream_settings(&stgs_save);
                            if !dev_id.is_empty() {
                                spawn_action(
                                    state,
                                    Action::Configure(dev_id.clone(), stgs_save, disp_save),
                                    "正在保存串流设置…",
                                );
                            } else {
                                match default_res {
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
