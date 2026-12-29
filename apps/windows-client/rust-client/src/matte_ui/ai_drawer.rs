use dioxus::prelude::*;

use crate::ai_assist::{
    execute_confirmed_command, probe_local_backends, run_assist_turn, AssistMessage, AssistRole,
    CommandCardState, LocalContextSnapshot,
};
use crate::matte_icons::{Icon, IconKind};
use crate::settings;

use super::actions::{announce, copy_text};
use super::state::MatteUiState;
use super::types::{ModalKind, SettingsScope, SettingsTab, UiEvent};

pub(super) const AI_DRAWER_CSS: &str = r#"
.p-ai-backdrop{position:fixed;inset:0;z-index:88;background:rgba(10,16,28,0.28);backdrop-filter:blur(3px);display:flex;justify-content:flex-end}
.p-ai-drawer{width:min(440px,94vw);height:100%;background:var(--surface, #fff);color:var(--ink, #141a26);border-left:1px solid var(--line, rgba(20,26,38,0.12));box-shadow:-12px 0 36px rgba(10,16,28,0.22);display:flex;flex-direction:column;overflow:hidden}
.p-ai-header{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:12px 14px;border-bottom:1px solid var(--line, rgba(20,26,38,0.1));background:var(--piu-glass-soft, rgba(255,255,255,0.72))}
.p-ai-title{display:flex;align-items:center;gap:8px;min-width:0}
.p-ai-title strong{font-size:14px;font-weight:600;white-space:nowrap}
.p-ai-pill{font-size:11px;padding:2px 7px;border-radius:999px;background:rgba(53,104,235,0.12);color:#3568eb;font-weight:500;white-space:nowrap}
.p-ai-pill.is-local{background:rgba(22,163,74,0.14);color:#15803d}
.p-ai-toolbar{display:flex;align-items:center;gap:6px;padding:10px 14px;border-bottom:1px solid var(--line, rgba(20,26,38,0.08));background:var(--piu-input-bg, rgba(20,26,38,0.03))}
.p-ai-select{flex:1;min-width:0;height:30px;padding:0 8px;border-radius:8px;border:1px solid var(--line, rgba(20,26,38,0.16));background:var(--surface, #fff);color:var(--ink, #141a26);font-size:12px}
.p-ai-mini-btn{height:30px;padding:0 9px;border-radius:8px;border:1px solid var(--line, rgba(20,26,38,0.14));background:var(--surface, #fff);color:var(--ink, #141a26);font-size:11.5px;cursor:pointer;white-space:nowrap}
.p-ai-mini-btn:hover{border-color:#3568eb;color:#3568eb}
.p-ai-ctx-strip{padding:7px 14px;font-size:11.5px;color:var(--muted, #5d677a);border-bottom:1px solid var(--line, rgba(20,26,38,0.06));display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap}
.p-ai-ctx-path{max-width:100%;min-width:0;overflow-wrap:anywhere;word-break:break-all;font-family:Consolas,monospace;font-size:11px;opacity:0.88}
.p-ai-auth-box{margin:14px;padding:14px;border-radius:12px;border:1px solid rgba(53,104,235,0.28);background:rgba(53,104,235,0.06);display:flex;flex-direction:column;gap:10px;font-size:12.5px;line-height:1.55}
.p-ai-auth-box strong{font-size:13.5px}
.p-ai-auth-box ul{margin:0;padding-left:18px;display:flex;flex-direction:column;gap:4px}
.p-ai-primary-btn{height:34px;padding:0 14px;border-radius:9px;border:none;background:#3568eb;color:#fff;font-size:12.5px;font-weight:600;cursor:pointer}
.p-ai-primary-btn:hover{background:#2756d1}
.p-ai-primary-btn:disabled{opacity:0.55;cursor:not-allowed}
.p-ai-messages{flex:1;overflow-y:auto;padding:12px 14px;display:flex;flex-direction:column;gap:10px}
.p-ai-msg{max-width:92%;padding:9px 12px;border-radius:12px;font-size:12.5px;line-height:1.55;white-space:pre-wrap;word-break:break-word}
.p-ai-msg.is-user{align-self:flex-end;background:#3568eb;color:#fff;border-bottom-right-radius:4px}
.p-ai-msg.is-assistant{align-self:flex-start;background:var(--piu-input-bg, rgba(20,26,38,0.05));border:1px solid var(--line, rgba(20,26,38,0.08));border-bottom-left-radius:4px}
.p-ai-msg.is-output{align-self:stretch;max-width:100%;background:rgba(15,23,42,0.06);border:1px dashed var(--line, rgba(20,26,38,0.18));font-family:Consolas,monospace;font-size:11.5px;max-height:170px;overflow-y:auto}
.p-ai-cmd-card{margin-top:8px;padding:10px;border-radius:10px;border:1px solid var(--line, rgba(20,26,38,0.14));background:var(--surface, #fff);display:flex;flex-direction:column;gap:7px}
.p-ai-cmd-head{display:flex;align-items:center;gap:6px;font-size:11.5px;font-weight:600}
.p-ai-risk{padding:1px 6px;border-radius:6px;font-size:10.5px;font-weight:600}
.p-ai-risk.is-safe{background:rgba(22,163,74,0.14);color:#15803d}
.p-ai-risk.is-warn{background:rgba(234,88,12,0.15);color:#c2410c}
.p-ai-risk.is-danger{background:rgba(220,38,38,0.15);color:#b91c1c}
.p-ai-cmd-code{padding:7px 9px;border-radius:7px;background:rgba(15,23,42,0.08);font-family:Consolas,monospace;font-size:11.5px;word-break:break-all;user-select:text}
.p-ai-cmd-actions{display:flex;align-items:center;gap:6px;flex-wrap:wrap}
.p-ai-cmd-run{height:28px;padding:0 10px;border-radius:7px;border:none;background:#16a34a;color:#fff;font-size:11.5px;font-weight:600;cursor:pointer}
.p-ai-cmd-run:hover{background:#15803d}
.p-ai-cmd-run:disabled{opacity:0.5;cursor:not-allowed}
.p-ai-cmd-state{font-size:11px;color:var(--muted, #5d677a)}
.p-ai-quick-row{display:flex;flex-wrap:wrap;gap:6px;padding:8px 14px 4px;border-top:1px solid var(--line, rgba(20,26,38,0.06))}
.p-ai-chip{padding:4px 9px;border-radius:999px;border:1px solid var(--line, rgba(20,26,38,0.14));background:var(--surface, #fff);color:var(--ink, #141a26);font-size:11.5px;cursor:pointer}
.p-ai-chip:hover{border-color:#3568eb;color:#3568eb}
.p-ai-composer{display:flex;gap:8px;padding:10px 14px 12px;border-top:1px solid var(--line, rgba(20,26,38,0.08))}
.p-ai-input{flex:1;min-height:36px;max-height:88px;padding:7px 10px;border-radius:9px;border:1px solid var(--line, rgba(20,26,38,0.16));background:var(--piu-input-bg, rgba(20,26,38,0.03));color:var(--ink, #141a26);font-size:12.5px;resize:none;font-family:inherit}
.v6-ai-btn{display:inline-flex;align-items:center;gap:5px;height:30px;padding:0 11px;border-radius:999px;border:1px solid rgba(53,104,235,0.28);background:rgba(53,104,235,0.1);color:#3568eb;font-size:12px;font-weight:600;cursor:pointer;white-space:nowrap}
.v6-ai-btn:hover{background:rgba(53,104,235,0.18)}
"#;

pub(super) fn open_ai_assist_drawer(mut state: Signal<MatteUiState>) {
    let need_probe = {
        let mut s = state.write();
        s.menu_open = false;
        s.settings_menu_open = false;
        s.ai_drawer_open = true;
        s.ai_backends.is_empty() && !s.ai_probing
    };
    if need_probe {
        spawn_probe_ai_backends(state);
    }
}

pub(super) fn spawn_probe_ai_backends(mut state: Signal<MatteUiState>) {
    let tx = {
        let mut s = state.write();
        if s.ai_probing {
            return;
        }
        s.ai_probing = true;
        s.tx.clone()
    };
    std::thread::spawn(move || {
        let report = probe_local_backends();
        let _ = tx.send(UiEvent::AiBackendsProbed(report));
    });
}

fn collect_local_context(s: &MatteUiState) -> LocalContextSnapshot {
    let selected_device_name = s
        .selected_device()
        .map(|d| format!("{} ({})", d.name, d.address))
        .unwrap_or_default();
    let host_status_summary = if !s.local_host.installed {
        "未安装本机被控端".to_string()
    } else if s.local_host.ready {
        format!(
            "已就绪 · 端口 {} · 公网={}",
            s.local_host.host_port, s.local_host.public_enabled
        )
    } else if s.local_host.service_stopped {
        "未就绪 · 被控端服务已停止".to_string()
    } else {
        "未就绪 · 服务初始化中或未响应".to_string()
    };
    LocalContextSnapshot {
        client_version: env!("CARGO_PKG_VERSION").to_string(),
        host_installed: s.local_host.installed,
        host_ready: s.local_host.ready,
        host_status_summary,
        selected_device_name,
        recent_error: s.error.clone(),
        active_stream_count: s.live_streams.len(),
        recent_logs_excerpt: s.logs_text.clone(),
    }
}

pub(super) fn spawn_send_ai_message(mut state: Signal<MatteUiState>, user_text: String) {
    let trimmed = user_text.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let Some((tx, serial, backend, history, ctx)) = ({
        let mut s = state.write();
        if s.ai_busy {
            return;
        }
        let Some(backend) = s
            .ai_backends
            .iter()
            .find(|b| b.id == s.ai_selected_backend_id)
            .or_else(|| s.ai_backends.first())
            .cloned()
        else {
            drop(s);
            announce(state, "正在探测本机 AI 后端，请稍候...");
            return;
        };
        let msg_id = s.ai_next_msg_id;
        s.ai_next_msg_id = s.ai_next_msg_id.saturating_add(1);
        s.ai_messages.push(AssistMessage {
            id: msg_id,
            role: AssistRole::User,
            text: trimmed,
            command: None,
            command_state: CommandCardState::Pending,
            needs_human: false,
        });
        s.ai_input.clear();
        s.ai_busy = true;
        s.ai_serial = s.ai_serial.saturating_add(1);
        let serial = s.ai_serial;
        let history = s.ai_messages.clone();
        let ctx = collect_local_context(&s);
        Some((s.tx.clone(), serial, backend, history, ctx))
    }) else {
        return;
    };

    std::thread::spawn(move || {
        let mut ctx = ctx;
        if ctx.recent_logs_excerpt.trim().is_empty() {
            if let Ok(logs) = settings::load_logs() {
                ctx.recent_logs_excerpt = logs;
            }
        }
        let result = run_assist_turn(&backend, &history, &ctx);
        let _ = tx.send(UiEvent::AiTurnFinished { serial, result });
    });
}

pub(super) fn spawn_continue_ai_after_command(mut state: Signal<MatteUiState>) {
    let Some((tx, serial, backend, history, ctx)) = ({
        let mut s = state.write();
        if s.ai_busy {
            return;
        }
        let Some(backend) = s
            .ai_backends
            .iter()
            .find(|b| b.id == s.ai_selected_backend_id)
            .or_else(|| s.ai_backends.first())
            .cloned()
        else {
            return;
        };
        s.ai_busy = true;
        s.ai_serial = s.ai_serial.saturating_add(1);
        let serial = s.ai_serial;
        let history = s.ai_messages.clone();
        let ctx = collect_local_context(&s);
        Some((s.tx.clone(), serial, backend, history, ctx))
    }) else {
        return;
    };

    std::thread::spawn(move || {
        let result = run_assist_turn(&backend, &history, &ctx);
        let _ = tx.send(UiEvent::AiTurnFinished { serial, result });
    });
}

fn spawn_execute_ai_command(mut state: Signal<MatteUiState>, msg_id: u64, cmd: String) {
    let tx = {
        let mut s = state.write();
        if let Some(m) = s.ai_messages.iter_mut().find(|m| m.id == msg_id) {
            if m.command_state != CommandCardState::Pending {
                return;
            }
            m.command_state = CommandCardState::Running;
        } else {
            return;
        }
        s.tx.clone()
    };

    std::thread::spawn(move || {
        let result = execute_confirmed_command(&cmd);
        let _ = tx.send(UiEvent::AiCommandExecuted {
            msg_id,
            cmd,
            result,
        });
    });
}

#[component]
pub(super) fn AiAssistDrawer(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let authorized = s.ai_authorized;
    let probing = s.ai_probing;
    let cc_switch = s.ai_cc_switch_detected;
    let backends = s.ai_backends.clone();
    let selected_id = s.ai_selected_backend_id.clone();
    let messages = s.ai_messages.clone();
    let input_val = s.ai_input.clone();
    let busy = s.ai_busy;
    let quick_replies = s.ai_quick_replies.clone();
    let active_backend = backends
        .iter()
        .find(|b| b.id == selected_id)
        .or_else(|| backends.first())
        .cloned();
    let is_local = active_backend.as_ref().is_some_and(|b| b.local_only);
    let host_summary = if !s.local_host.installed {
        "未装被控端".to_string()
    } else if s.local_host.ready {
        format!("被控端就绪 :{}", s.local_host.host_port)
    } else {
        "被控端未就绪".to_string()
    };
    let active_streams = s.live_streams.len();
    drop(s);

    let default_chips: Vec<String> = if quick_replies.is_empty() {
        vec![
            "连接失败怎么排查".to_string(),
            "画面黑屏或卡顿".to_string(),
            "没有声音/电流声".to_string(),
            "键鼠失灵".to_string(),
        ]
    } else {
        quick_replies
    };

    rsx! {
        div {
            class: "p-ai-backdrop",
            onclick: move |_| {
                state.write().ai_drawer_open = false;
            },
            aside {
                class: "p-ai-drawer",
                "aria-label": "AI 排障助手",
                onclick: move |e| e.stop_propagation(),

                div { class: "p-ai-header",
                    div { class: "p-ai-title",
                        strong { "AI 排障助手" }
                        if is_local {
                            span { class: "p-ai-pill is-local", "本机直跑 · 不出本机" }
                        } else {
                            span { class: "p-ai-pill", "官方免配置兜底" }
                        }
                        if cc_switch {
                            span { class: "p-ai-pill", "CC-Switch" }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "p-icon-button",
                        "aria-label": "关闭 AI 排障助手",
                        onclick: move |_| {
                            state.write().ai_drawer_open = false;
                        },
                        Icon { kind: IconKind::X, size: 15 }
                    }
                }

                div { class: "p-ai-toolbar",
                    select {
                        class: "p-ai-select",
                        value: "{selected_id}",
                        disabled: probing || backends.is_empty(),
                        onchange: move |e| {
                            state.write().ai_selected_backend_id = e.value();
                        },
                        if backends.is_empty() {
                            option { value: "", "正在探测本机 AI..." }
                        } else {
                            for b in &backends {
                                option {
                                    key: "{b.id}",
                                    value: "{b.id}",
                                    "{b.label}"
                                }
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "p-ai-mini-btn",
                        disabled: probing,
                        title: "重新扫描本机已授权 CLI / CC-Switch / 本地推理服务",
                        onclick: move |_| spawn_probe_ai_backends(state),
                        if probing { "探测中..." } else { "重扫本机 AI" }
                    }
                    button {
                        r#type: "button",
                        class: "p-ai-mini-btn",
                        title: "清空当前排障会话",
                        onclick: move |_| {
                            let mut st = state.write();
                            st.ai_messages.clear();
                            st.ai_quick_replies.clear();
                            st.ai_input.clear();
                            st.ai_busy = false;
                            st.ai_serial = st.ai_serial.saturating_add(1);
                        },
                        "新会话"
                    }
                }

                div { class: "p-ai-ctx-strip",
                    span { "{host_summary} · 活动串流 {active_streams}" }
                    if let Some(b) = &active_backend {
                        span { class: "p-ai-ctx-path", title: "{b.subtitle}", "{b.subtitle}" }
                    }
                }

                if !authorized {
                    div { class: "p-ai-auth-box",
                        strong { "授权本机 AI 排障说明" }
                        span { "PiuLink 内置的 AI 排障助手直接在本机协助你定位问题：" }
                        ul {
                            li { "优先使用你本机已授权的 AI（Codex / Claude Code / Antigravity / Pi / Gemini / Basalt / Ollama），绝不读取或上传任何云端 API Key。" }
                            li { "若本机未装 AI，可自动使用 PiuLink 官方免配置兜底（仅发送脱敏摘要）。" }
                            li { "所有诊断命令绝不自动执行，必须经你核对中文说明与风险标签后，亲手点击「确认执行」。" }
                            li { "命令输出会自动脱敏（用户名、Token、公网 IP）并截断后才回传给 AI。" }
                        }
                        button {
                            r#type: "button",
                            class: "p-ai-primary-btn",
                            onclick: move |_| {
                                let mut st = state.write();
                                st.ai_authorized = true;
                                if st.ai_messages.is_empty() {
                                    let id = st.ai_next_msg_id;
                                    st.ai_next_msg_id = st.ai_next_msg_id.saturating_add(1);
                                    st.ai_messages.push(AssistMessage {
                                        id,
                                        role: AssistRole::Assistant,
                                        text: "你好！直接告诉我你遇到了什么问题（或点下方快捷标签），我会优先给你单行只读检测命令，由你确认后在本机执行并帮你定位根因。".to_string(),
                                        command: None,
                                        command_state: CommandCardState::Pending,
                                        needs_human: false,
                                    });
                                }
                            },
                            "同意并开始排查"
                        }
                    }
                } else {
                    div { class: "p-ai-messages",
                        for msg in &messages {
                            div {
                                key: "ai-msg-{msg.id}",
                                class: match msg.role {
                                    AssistRole::User => "p-ai-msg is-user",
                                    AssistRole::Assistant => "p-ai-msg is-assistant",
                                    AssistRole::CommandOutput => "p-ai-msg is-output",
                                },
                                "{msg.text}"
                                if let Some(cmd) = &msg.command {
                                    {
                                        let msg_id = msg.id;
                                        let cmd_str = cmd.cmd.clone();
                                        let cmd_copy = cmd.cmd.clone();
                                        let risk_label = cmd.risk.label();
                                        let risk_class = format!("p-ai-risk {}", cmd.risk.css_class());
                                        let card_state = msg.command_state;
                                        rsx! {
                                            div { class: "p-ai-cmd-card",
                                                div { class: "p-ai-cmd-head",
                                                    span { class: "{risk_class}", "{risk_label}" }
                                                    span { "{cmd.explanation}" }
                                                }
                                                div { class: "p-ai-cmd-code", "{cmd.cmd}" }
                                                div { class: "p-ai-cmd-actions",
                                                    if card_state == CommandCardState::Pending {
                                                        button {
                                                            r#type: "button",
                                                            class: "p-ai-cmd-run",
                                                            disabled: busy,
                                                            onclick: move |_| {
                                                                spawn_execute_ai_command(state, msg_id, cmd_str.clone());
                                                            },
                                                            "确认执行（由我确认）"
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            class: "p-ai-mini-btn",
                                                            onclick: move |_| {
                                                                if copy_text(&cmd_copy) {
                                                                    announce(state, "命令已复制到剪贴板");
                                                                } else {
                                                                    announce(state, "复制命令失败，请手动选择复制");
                                                                }
                                                            },
                                                            "复制"
                                                        }
                                                        button {
                                                            r#type: "button",
                                                            class: "p-ai-mini-btn",
                                                            onclick: move |_| {
                                                                let mut st = state.write();
                                                                if let Some(m) = st.ai_messages.iter_mut().find(|m| m.id == msg_id) {
                                                                    m.command_state = CommandCardState::Rejected;
                                                                }
                                                            },
                                                            "拒绝"
                                                        }
                                                    } else if card_state == CommandCardState::Running {
                                                        span { class: "p-ai-cmd-state", "正在本机执行并脱敏输出..." }
                                                    } else if card_state == CommandCardState::Executed {
                                                        span { class: "p-ai-cmd-state", "已由你确认执行并回传脱敏结果" }
                                                    } else {
                                                        span { class: "p-ai-cmd-state", "已拒绝执行" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                if msg.needs_human {
                                    div { class: "p-ai-cmd-actions", style: "margin-top:8px",
                                        button {
                                            r#type: "button",
                                            class: "p-ai-mini-btn",
                                            onclick: move |_| {
                                                let (tx, gen) = {
                                                    let mut st = state.write();
                                                    st.ai_drawer_open = false;
                                                    st.set_settings_scope(SettingsScope::Client);
                                                    st.set_settings_tab(SettingsTab::Diagnostics);
                                                    st.logs_generation = st.logs_generation.wrapping_add(1);
                                                    st.logs_loading = true;
                                                    st.navigate_to_modal(ModalKind::Settings);
                                                    (st.tx.clone(), st.logs_generation)
                                                };
                                                super::settings_host::spawn_refresh_host_all(state);
                                                std::thread::spawn(move || {
                                                    let _ = tx.send(UiEvent::LogsLoaded(gen, settings::load_logs()));
                                                });
                                            },
                                            "前往设备自查 / 生成诊断回执"
                                        }
                                    }
                                }
                            }
                        }
                        if busy {
                            div { class: "p-ai-msg is-assistant", "正在分析中，请稍候..." }
                        }
                    }

                    div { class: "p-ai-quick-row",
                        for chip in default_chips {
                            {
                                let chip_send = chip.clone();
                                rsx! {
                                    button {
                                        key: "{chip}",
                                        r#type: "button",
                                        class: "p-ai-chip",
                                        disabled: busy,
                                        onclick: move |_| spawn_send_ai_message(state, chip_send.clone()),
                                        "{chip}"
                                    }
                                }
                            }
                        }
                    }

                    div { class: "p-ai-composer",
                        textarea {
                            class: "p-ai-input",
                            placeholder: "描述遇到的问题（Enter 发送，Shift+Enter 换行）...",
                            value: "{input_val}",
                            disabled: busy,
                            oninput: move |e| {
                                state.write().ai_input = e.value();
                            },
                            onkeydown: move |e| {
                                if e.key() == Key::Enter
                                    && !e.modifiers().shift()
                                    && !e.is_composing()
                                {
                                    e.prevent_default();
                                    let text = state.read().ai_input.clone();
                                    spawn_send_ai_message(state, text);
                                }
                            },
                        }
                        button {
                            r#type: "button",
                            class: "p-ai-primary-btn",
                            disabled: busy || input_val.trim().is_empty(),
                            onclick: move |_| {
                                let text = state.read().ai_input.clone();
                                spawn_send_ai_message(state, text);
                            },
                            "发送"
                        }
                    }
                }
            }
        }
    }
}
