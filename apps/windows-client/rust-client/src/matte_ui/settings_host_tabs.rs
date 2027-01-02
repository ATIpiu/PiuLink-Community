use dioxus::prelude::*;
use std::sync::atomic::AtomicBool;

use crate::settings::{self};

use super::actions::*;
use super::modals_info::*;
use super::settings_host::*;
use super::state::*;
use super::types::*;

pub(super) fn render_host_display_runtime_tab(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let tx = s.tx.clone();
    let host = s.local_host.clone();
    let host_langs = s.host_languages.clone();
    let audio_exclude_input = s.host_audio_exclude_input.clone();
    let engine_cfg = s.host_engine_cfg.clone();
    let busy = s.local_host_busy;
    let public_rev = s.public_toggle_rev;
    drop(s);
    rsx! {
        div { class: "sec-list",
            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "启动与会话保护" }
                    p { "配置系统登录后自动就绪、托盘驻留，以及异常断连后的窗口归位与残留会话清理。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                    label { class: "p-setting-row",
                        span {
                            "开机自动就绪"
                            small { "登录 Windows 后自动在后台准备被控服务" }
                        }
                        for _k in [format!("auto-start-{public_rev}-{}", host.auto_start)] {
                            input {
                                key: "{_k}",
                                class: "p-switch",
                                r#type: "checkbox",
                                disabled: busy,
                                checked: host.auto_start,
                                onchange: move |e| {
                                    spawn_host_pref(state, "autoStart", e.checked(), "已更新开机自启设置");
                                },
                            }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "静默驻留托盘"
                            small { "启动时不自动弹出被控端窗口" }
                        }
                        for _k in [format!("silent-start-{public_rev}-{}", host.silent_start)] {
                            input {
                                key: "{_k}",
                                class: "p-switch",
                                r#type: "checkbox",
                                disabled: busy,
                                checked: host.silent_start,
                                onchange: move |e| {
                                    spawn_host_pref(state, "silentStart", e.checked(), "已更新静默托盘设置");
                                },
                            }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "离线窗口自动归位"
                            small { "断开虚拟屏或副屏时自动把应用窗口移回主桌面" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.recover_windows,
                            onchange: move |e| {
                                spawn_host_pref(state, "recoverWindows", e.checked(), "已更新窗口归位设置");
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "残留会话自动守护"
                            small { "客户端异常断连后自动清理编码器与会话占用" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.session_guardian,
                            onchange: move |e| {
                                spawn_host_pref(state, "sessionGuardian", e.checked(), "已更新会话守护设置");
                            },
                        }
                    }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "虚拟显示器与恢复" }
                    p { "状态：{host.vdd_status}。通过 MttVDD 超级屏自适应控制端比例，断开后精准恢复原物理拓扑与窗口位置。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                    div { class: "p-setting-row",
                        span {
                            "超级屏隔离"
                            small { "串流时优先切至虚拟屏并临时屏蔽物理显示器输出，请在「被控端」概览页的「显示与超级屏」卡片中切换" }
                        }
                        span { class: "p-badge",
                            if host.exclusive_display { "已开启" } else { "未开启" }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "智能显示切换与窗口迁移"
                            small { "进入虚拟屏时自动将活动窗口迁移至虚拟屏，断开后自动归位" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            disabled: busy || !host.ready,
                            checked: host.smart_display,
                            onchange: move |e| {
                                let on = e.checked();
                                state.write().local_host.smart_display = on;
                                spawn_host_pref(state, "smartDisplay", on, "已更新智能显示切换策略");
                            },
                        }
                    }
                    div { class: "v6-field-block",
                        div { class: "p-inline-actions", style: "margin-top: 0; flex-wrap: wrap;",
                            if host.vdd_installed {
                            button {
                                r#type: "button",
                                class: if host.vdd_enabled { "p-btn p-secondary" } else { "p-btn p-primary" },
                                disabled: busy,
                                onclick: move |_| {
                                    let act = if host.vdd_enabled { "disableVdd" } else { "createVdd" };
                                    let msg = if host.vdd_enabled { "已关闭超级隐私虚拟屏" } else { "已创建超级隐私虚拟屏" };
                                    spawn_host_action(state, act, msg);
                                },
                                if host.vdd_enabled { "关闭虚拟屏" } else { "创建虚拟屏" }
                            }
                        } else {
                            button {
                                r#type: "button",
                                class: "p-btn p-primary",
                                disabled: busy,
                                onclick: move |_| { spawn_host_action(state, "wingetVdd", "虚拟屏驱动安装完成"); },
                                "一键安装 VDD"
                            }
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy,
                            onclick: move |_| { spawn_host_action(state, "openVddReleases", "已打开官方 MttVDD 下载页"); },
                            "官方驱动页"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy || !host.ready,
                            onclick: move |_| { spawn_host_action(state, "recoverWindows", "已将屏幕外窗口移回主桌面"); },
                            "找回窗口"
                        }
                        button {
                            r#type: "button",
                            class: "p-btn p-secondary",
                            disabled: busy,
                            onclick: move |_| { spawn_host_action(state, "repairDesktop", "已执行桌面布局修复"); },
                            "修复桌面拓扑"
                        }
                        if host.active_stream_count > 0 {
                            button {
                                r#type: "button",
                                class: "p-btn p-danger",
                                disabled: busy || !host.ready,
                                onclick: move |_| { spawn_host_action(state, "disconnectStream", "已断开当前远端串流会话"); },
                                "断开当前串流"
                            }
                        }
                    }
                    }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "声音采集与虚拟外设" }
                    p { "配置系统声音回传、语音应用回声排除以及虚拟麦克风与手柄驱动。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                    label { class: "p-setting-row",
                        span {
                            "启用串流音频采集 (stream_audio)"
                            small { "关闭后仅串流画面，不采集并回传被控端系统声音（修改后需重启串流引擎生效）" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            "data-act": "host-engine-stream-audio",
                            checked: engine_cfg.stream_audio,
                            onchange: move |e| {
                                let checked = e.checked();
                                state.write().host_engine_cfg.stream_audio = checked;
                                let cfg = state.read().host_engine_cfg.clone();
                                match settings::save_host_engine_config(&cfg) {
                                    Ok(()) => announce(
                                        state,
                                        if checked {
                                            "已开启串流音频采集（重启串流引擎后生效）"
                                        } else {
                                            "已关闭串流音频采集（重启串流引擎后生效）"
                                        },
                                    ),
                                    Err(err) => {
                                        state.write().host_engine_cfg.stream_audio = !checked;
                                        announce(state, format!("保存失败：{err}"));
                                    }
                                }
                            },
                        }
                    }
                    div { class: "v6-field-block",
                        label { class: "p-form-field", "音频输出设备 (audio_sink)" }
                        p { class: "p-note", style: "margin: 0;",
                            "留空默认采集系统当前默认输出设备。如本机装有 FxSound 等虚拟音频增强驱动导致争抢卡顿，可在此指定设备完整名称或设备 ID。"
                        }
                        div { style: "display: flex; gap: 8px; align-items: center;",
                            input {
                                class: "p-field",
                                style: "flex: 1;",
                                r#type: "text",
                                placeholder: "例如：FxSound Speakers (FxSound Audio Enhancer)",
                                value: "{engine_cfg.audio_sink}",
                                oninput: move |e| {
                                    state.write().host_engine_cfg.audio_sink = e.value();
                                },
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                onclick: move |_| {
                                    let cfg = state.read().host_engine_cfg.clone();
                                    match settings::save_host_engine_config(&cfg) {
                                        Ok(()) => announce(state, "已保存音频输出设备设置（重启串流引擎后生效）"),
                                        Err(err) => announce(state, format!("保存失败：{err}")),
                                    }
                                },
                                "保存"
                            }
                        }
                    }
                    div { class: "v6-field-block",
                        label { class: "p-form-field", "声音屏蔽（按进程排除语音回声）" }
                        p { class: "p-note", style: "margin: 0;",
                            "多个进程名用逗号分隔。只有一个目标进程树运行时，主机会从串流音频中排除它；多个独立目标同时运行或排除录音无法启动时暂时静音，条件恢复后自动继续。"
                        }
                        input {
                            class: "p-field",
                            r#type: "text",
                            placeholder: "例如：QQ.exe, WeChat.exe, Discord.exe, KOOK.exe",
                            value: "{audio_exclude_input}",
                            oninput: move |e| {
                                state.write().host_audio_exclude_input = e.value();
                            },
                        }
                        div { class: "p-inline-actions", style: "margin-top: 4px; flex-wrap: wrap;",
                            for preset in ["QQ.exe", "WeChat.exe", "Discord.exe", "KOOK.exe"] {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-ghost v6-sm",
                                    onclick: move |_| {
                                        let mut st = state.write();
                                        let mut items: Vec<String> = st
                                            .host_audio_exclude_input
                                            .split([',', ';', '\n'])
                                            .map(|s| s.trim().to_string())
                                            .filter(|s| !s.is_empty())
                                            .collect();
                                        if let Some(pos) = items.iter().position(|x| x.eq_ignore_ascii_case(preset)) {
                                            items.remove(pos);
                                        } else {
                                            items.push(preset.to_string());
                                        }
                                        st.host_audio_exclude_input = items.join(", ");
                                    },
                                    "+ {preset}"
                                }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-primary v6-sm",
                                onclick: move |_| {
                                    let val = state.read().host_audio_exclude_input.clone();
                                    match save_audio_exclude_processes(&val) {
                                        Ok(()) => announce(state, "声音屏蔽进程已保存（串流中自动生效）"),
                                        Err(err) => announce(state, format!("保存失败：{err}")),
                                    }
                                },
                                "保存屏蔽列表"
                            }
                        }
                    }
                    div { class: "p-setting-row",
                        span {
                            "虚拟麦克风 (PiuLinkMic / VB-Cable · WASAPI)"
                            small { "状态：{host.mic_status}。安装后可在远端通话/游戏开麦中直接回传控制端语音；支持内置 PiuLinkMic、VB-Cable 或 Steam Streaming Microphone。" }
                        }
                        div { class: "p-inline-actions", style: "margin-top: 0; flex-wrap: wrap;",
                            span {
                                class: if host.mic_ready { "p-badge" } else { "p-badge p-badge-warn" },
                                if host.mic_ready {
                                    "已就绪"
                                } else if host.mic_status.contains("已安装") {
                                    "待确认"
                                } else {
                                    "未安装"
                                }
                            }
                            if !host.mic_ready {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    "data-act": "host-install-mic",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_host_action(
                                            state,
                                            "installMic",
                                            "已完成虚拟麦克风驱动引导",
                                        );
                                    },
                                    if host.mic_has_package {
                                        "一键安装 PiuLinkMic"
                                    } else {
                                        "一键安装虚拟麦克风"
                                    }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
                                    "data-act": "host-open-mic-driver",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_host_action(
                                            state,
                                            "openMicDriverPage",
                                            "已打开 VB-Cable 虚拟麦克风/音频驱动下载页",
                                        );
                                    },
                                    "官方驱动页"
                                }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                "data-act": "host-refresh-mic",
                                disabled: busy,
                                onclick: move |_| {
                                    if spawn_refresh_host_all(state) {
                                        announce(state, "正在重新探测虚拟麦克风与 PiuLink 音频设备识别状态…");
                                    }
                                },
                                "重新检测"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                disabled: busy,
                                onclick: move |_| { spawn_host_action(state, "openSoundSettings", "已打开 Windows 声音设置"); },
                                "Windows 声音设置"
                            }
                        }
                    }
                    if !host.mic_ready && !host.mic_has_package {
                        p { class: "p-note", style: "margin: -4px 0 6px;",
                            "引导说明：点击「一键安装虚拟麦克风」将自动从 VB-Audio 官网（vb-cable.com，免费捐赠软件）下载并校验原版签名驱动，随后弹出官方安装器，点击 Install Driver 即可完成（同时提供虚拟扬声器 CABLE Input）。安装结束后 PiuLink 会自动恢复原系统默认扬声器，不影响本机出声；如未立即识别，重启电脑即可生效。"
                        }
                    }
                    div { class: "p-setting-row",
                        span {
                            "虚拟扬声器 (PiuLinkSpeaker / VB-Cable · WASAPI)"
                            small { "状态：{host.speaker_status}。无物理音箱、无头主机或需要独立虚拟音频输出时安装；支持 PiuLinkSpeaker、Steam Streaming Speakers 或 VB-Cable (CABLE Input)。" }
                        }
                        div { class: "p-inline-actions", style: "margin-top: 0; flex-wrap: wrap;",
                            span {
                                class: if host.speaker_ready { "p-badge" } else { "p-badge p-badge-warn" },
                                if host.speaker_ready { "已就绪" } else { "未安装" }
                            }
                            if !host.speaker_ready {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-primary",
                                    "data-act": "host-install-speaker",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_host_action(
                                            state,
                                            "installSpeaker",
                                            "已完成虚拟扬声器驱动引导",
                                        );
                                    },
                                    if host.speaker_has_package {
                                        "一键安装虚拟扬声器"
                                    } else {
                                        "一键安装虚拟音频"
                                    }
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
                                    "data-act": "host-open-speaker-driver",
                                    disabled: busy,
                                    onclick: move |_| {
                                        spawn_host_action(
                                            state,
                                            "openSpeakerDriverPage",
                                            "已打开虚拟扬声器驱动下载页 (VB-Cable)",
                                        );
                                    },
                                    "官方驱动页"
                                }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                "data-act": "host-refresh-speaker",
                                disabled: busy,
                                onclick: move |_| {
                                    if spawn_refresh_host_all(state) {
                                        announce(state, "正在重新探测虚拟扬声器与音频驱动状态…");
                                    }
                                },
                                "重新检测"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary",
                                disabled: busy,
                                onclick: move |_| { spawn_host_action(state, "openSoundSettings", "已打开 Windows 声音设置"); },
                                "Windows 声音设置"
                            }
                        }
                    }
                    div { class: "p-setting-row",
                        span {
                            "ViGEmBus 虚拟游戏手柄驱动"
                            small { "用于将远端 Xbox / DualShock 手柄输入透传至本机游戏" }
                        }
                        div { class: "p-inline-actions", style: "margin-top: 0; flex-wrap: wrap;",
                            {
                                let (vigem_cls, vigem_text) = match host.vigembus_installed {
                                    Some(true) => ("p-badge", "ViGEm 已安装"),
                                    Some(false) => ("p-badge p-badge-warn", "未安装"),
                                    None if host.ready => ("p-badge", "检测中"),
                                    None => ("p-badge p-badge-warn", "等待服务"),
                                };
                                rsx! {
                                    span { class: "{vigem_cls}", "{vigem_text}" }
                                }
                            }
                            if host.vigembus_installed != Some(true) {
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary",
                                    "data-act": "host-open-vigem-driver",
                                    disabled: busy,
                                    onclick: move |_| { spawn_host_action(state, "openVigemReleases", "已打开 ViGEmBus 官方驱动下载页"); },
                                    "下载 ViGEmBus 驱动"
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

pub(super) fn render_host_network_tab(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let exe_path = s.exe_path.clone();
    let tx = s.tx.clone();
    let host = s.local_host.clone();
    let engine_cfg = s.host_engine_cfg.clone();
    let engine_fec_input = s.host_engine_fec_input.clone();
    let engine_ping_input = s.host_engine_ping_input.clone();
    let engine_err = s.host_engine_error.clone();
    let busy = s.local_host_busy;
    let host_port_custom = s.host_port_custom_enabled;
    let public_rev = s.public_toggle_rev;
    let public_busy = s.local_host_busy;
    let port_rev = s.host_port_toggle_rev;
    let host_port_input = s.host_port_input.clone();
    let host_port_err = s.host_port_error.clone();
    drop(s);
    let exe_port_reset = exe_path.clone();
    let exe_port_save = exe_path.clone();
    let tx_port_reset = tx.clone();
    let tx_port_save = tx.clone();
    let addr_text = if host.addresses.is_empty() {
        "局域网自动获取".to_string()
    } else {
        host.addresses.join(" · ")
    };
    rsx! {
        div { class: "sec-list",
            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "网络连接与端口" }
                    p { "管理局域网地址、公网 P2P 直连打洞与自定义被控服务端口映射。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                        div { class: "v6-field-block",
                            p { class: "p-note", style: "margin: 0;", "局域网 IP：{addr_text}" }
                            p { class: "p-note", style: "margin: 2px 0 0;",
                                if let Some(ip) = host.tailscale_ip.as_deref().filter(|_| host.tailscale_ready) {
                                    "Tailscale 私有组网已连接：{ip}"
                                } else {
                                    "Tailscale 未连接或未安装（跨网自动通过 P2P 打洞直连）。"
                                }
                            }
                        }
                    div { class: "p-setting-row",
                        span {
                            "公网 P2P 直连"
                            small { "不同网络下自动通过 P2P 打洞建立加密连接（需配置本机连接密码）" }
                        }
                        input {
                            key: "public-{public_rev}-{host.public_enabled}",
                            class: "p-switch",
                            r#type: "checkbox",
                            aria_label: "公网 P2P 直连",
                            checked: host.public_enabled && host.has_password,
                            disabled: public_busy || !host.has_password,
                            onchange: move |event| {
                                let enabled = event.checked();
                                let mut st = state.write();
                                if st.local_host_busy { return; }
                                let pwd = effective_host_action_password(&st);
                                st.local_host_busy = true;
                                let exe = st.exe_path.clone();
                                let tx = st.tx.clone();
                                std::thread::spawn(move || {
                                    let password = (!pwd.is_empty()).then_some(pwd.as_str());
                                    let result = settings::set_local_public(&exe, enabled, password, &AtomicBool::new(false));
                                    let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                        kind: HostUpdateKind::Public,
                                        result,
                                        notice: if enabled { "已开启公网直连" } else { "已关闭公网直连" },
                                        clear_passwords: false,
                                    });
                                });
                            },
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "启用高级自定义被控端口"
                            small { "默认端口 {crate::devices::DEFAULT_PORT}，修改后需重启本机串流服务生效" }
                        }
                        for _k in [format!("{port_rev}-{host_port_custom}")] {
                            {
                                let exe_port_reset = exe_port_reset.clone();
                                let tx_port_reset = tx_port_reset.clone();
                                rsx! {
                                    input {
                                        key: "{_k}",
                                        class: "p-switch",
                                        r#type: "checkbox",
                                        disabled: busy || !host.ready,
                                        checked: host_port_custom,
                                        onchange: move |e| {
                                            let on = e.checked();
                                            if !on {
                                                let pwd = effective_host_action_password(&state.read());
                                                {
                                                    let mut st = state.write();
                                                    st.host_port_custom_enabled = false;
                                                    st.host_port_dirty = true;
                                                    st.host_port_error.clear();
                                                    st.local_host_busy = true;
                                                }
                                                let exe = exe_port_reset.clone();
                                                let tx = tx_port_reset.clone();
                                                std::thread::spawn(move || {
                                                    let stop = AtomicBool::new(false);
                                                    let pwd_opt = if pwd.is_empty() { None } else { Some(pwd.as_str()) };
                                                    let result = settings::set_local_host_port(&exe, None, pwd_opt, &stop);
                                                    let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                                        kind: HostUpdateKind::Port,
                                                        result,
                                                        notice: "已恢复默认被控端口，请重启串流服务生效",
                                                        clear_passwords: false,
                                                    });
                                                });
                                            } else {
                                                let mut st = state.write();
                                                st.host_port_custom_enabled = true;
                                                st.host_port_dirty = true;
                                                st.host_port_error.clear();
                                            }
                                        },
                                    }
                                }
                            }
                        }
                    }
                    if host_port_custom {
                        div { class: "v6-field-block",
                            div { class: "p-port-row",
                                input {
                                    class: "p-field",
                                    placeholder: "{crate::devices::DEFAULT_PORT}",
                                    value: "{host_port_input}",
                                    oninput: move |e| {
                                        let mut st = state.write();
                                        st.host_port_input = e.value();
                                        st.host_port_dirty = true;
                                        st.host_port_error.clear();
                                    },
                                }
                                button {
                                    r#type: "button",
                                    class: "p-btn p-secondary v6-sm",
                                    disabled: busy || !host.ready,
                                    onclick: move |_| {
                                        let (raw, pwd) = {
                                            let st = state.read();
                                            (
                                                st.host_port_input.trim().to_string(),
                                                effective_host_action_password(&st),
                                            )
                                        };
                                        let Ok(port) = raw.parse::<u16>() else {
                                            state.write().host_port_error = "请输入有效的数字端口。".to_string();
                                            return;
                                        };
                                        if !is_valid_host_base_port(port) {
                                            state.write().host_port_error = format!(
                                                "被控端口须在 {} 到 {} 之间，且派生端口不能与保留端口 48011-48013 冲突。",
                                                crate::devices::MIN_CUSTOM_PORT,
                                                crate::devices::MAX_CUSTOM_PORT
                                            );
                                            return;
                                        }
                                        state.write().local_host_busy = true;
                                        let exe = exe_port_save.clone();
                                        let tx = tx_port_save.clone();
                                        std::thread::spawn(move || {
                                            let stop = AtomicBool::new(false);
                                            let pwd_opt = if pwd.is_empty() { None } else { Some(pwd.as_str()) };
                                            let result = settings::set_local_host_port(&exe, Some(port), pwd_opt, &stop);
                                            let _ = tx.send(UiEvent::LocalHostSettingsUpdated {
                                                kind: HostUpdateKind::Port,
                                                result,
                                                notice: "被控端口已保存，请重启串流服务生效",
                                                clear_passwords: false,
                                            });
                                        });
                                    },
                                    "应用端口"
                                }
                            }
                            if !host_port_err.is_empty() {
                                p { class: "p-form-error", style: "margin: 0;", "{host_port_err}" }
                            }
                        }
                    } else if !host_port_err.is_empty() {
                        div { class: "v6-field-block",
                            p { class: "p-form-error", style: "margin: 0;", "{host_port_err}" }
                        }
                    }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "打洞服务器" }
                    p { "主控与被控端共享打洞节点列表，连接时并发测速自动选择最快节点。" }
                }
                div { class: "sec-card",
                    { render_rendezvous_servers_section(state) }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "弱网传输与调优" }
                    p { "配置底层 Rust 串流引擎的 UPnP 自动端口映射、前向纠错 (FEC) 冗余比例与心跳超时。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-rows",
                    label { class: "p-setting-row",
                        span {
                            "UPnP 自动端口映射 (upnp)"
                            small { "尝试通过路由器 UPnP/IGD 自动开放串流端口（修改后需重启串流引擎生效；IPv6 映射在租约到期后失效）" }
                        }
                        input {
                            class: "p-switch",
                            r#type: "checkbox",
                            "data-act": "host-engine-upnp",
                            checked: engine_cfg.upnp,
                            onchange: move |e| {
                                state.write().host_engine_cfg.upnp = e.checked();
                            },
                        }
                    }
                    div { class: "p-setting-row",
                        span {
                            "FEC 前向纠错冗余比例"
                            small { "1–255%，提高比例可减少丢包对画面的影响（默认 20）" }
                        }
                        div { class: "v6-num-unit",
                            input {
                                class: "p-field v6-num-input",
                                r#type: "number",
                                min: "1",
                                max: "255",
                                placeholder: "20",
                                value: "{engine_fec_input}",
                                oninput: move |e| {
                                    let mut st = state.write();
                                    st.host_engine_fec_input = e.value();
                                    st.host_engine_error.clear();
                                },
                            }
                            span { class: "v6-unit-label", "%" }
                        }
                    }
                    div { class: "p-setting-row",
                        span {
                            "心跳超时 (Ping Timeout)"
                            small { "毫秒，-1 表示默认 20 秒" }
                        }
                        div { class: "v6-num-unit",
                            input {
                                class: "p-field v6-num-input",
                                r#type: "number",
                                min: "-1",
                                placeholder: "-1",
                                value: "{engine_ping_input}",
                                oninput: move |e| {
                                    let mut st = state.write();
                                    st.host_engine_ping_input = e.value();
                                    st.host_engine_error.clear();
                                },
                            }
                            span { class: "v6-unit-label", "ms" }
                        }
                    }
                    div { class: "v6-field-block",
                        if !engine_err.is_empty() {
                            p { class: "p-form-error", style: "margin: 0;", "{engine_err}" }
                        }
                        div { class: "p-inline-actions", style: "margin-top: 0;",
                            button {
                                r#type: "button",
                                class: "p-btn p-primary v6-sm",
                                "data-act": "host-save-engine-net",
                                onclick: move |_| {
                                    let (fec_raw, ping_raw) = {
                                        let st = state.read();
                                        (
                                            st.host_engine_fec_input.trim().to_string(),
                                            st.host_engine_ping_input.trim().to_string(),
                                        )
                                    };
                                    let Ok(fec) = fec_raw.parse::<u32>() else {
                                        state.write().host_engine_error = "FEC 冗余比例须为 1 到 255 之间的整数。".to_string();
                                        return;
                                    };
                                    if !(1..=255).contains(&fec) {
                                        state.write().host_engine_error = "FEC 冗余比例须在 1 到 255 之间。".to_string();
                                        return;
                                    }
                                    let Ok(ping) = ping_raw.parse::<i32>() else {
                                        state.write().host_engine_error = "心跳超时须为 -1（默认 20 秒）或正整数（毫秒）。".to_string();
                                        return;
                                    };
                                    if ping < -1 || ping == 0 {
                                        state.write().host_engine_error = "心跳超时须为 -1（默认 20 秒）或正整数（毫秒），不可为 0。".to_string();
                                        return;
                                    }
                                    let cfg = {
                                        let mut st = state.write();
                                        st.host_engine_cfg.fec_percentage = fec;
                                        st.host_engine_cfg.ping_timeout = ping;
                                        st.host_engine_error.clear();
                                        st.host_engine_cfg.clone()
                                    };
                                    match settings::save_host_engine_config(&cfg) {
                                        Ok(()) => announce(state, "引擎传输调优已保存至 host.conf，重启串流引擎后生效"),
                                        Err(err) => {
                                            state.write().host_engine_error = err.clone();
                                            announce(state, format!("保存失败：{err}"));
                                        }
                                    }
                                },
                                "保存传输调优"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                disabled: busy || !host.installed,
                                onclick: move |_| {
                                    spawn_refresh_host_all(state);
                                },
                                "刷新网络状态"
                            }
                        }
                    }
                    }
                }
            }

            section { class: "sec-row",
                div { class: "sec-meta",
                    h2 { "OpenSSH 与网页投屏" }
                    p { "仅信任已配对控制端的 Ed25519 公钥，或开启网页免安装访问。" }
                }
                div { class: "sec-card",
                    div { class: "v6-card-pad",
                        p { class: "p-note", style: "margin-top: 0;",
                            if host.ssh_username.trim().is_empty() {
                                "{host.ssh_status} · 端口 {host.ssh_port}"
                            } else {
                                "{host.ssh_status} · 账户 {host.ssh_username} · 端口 {host.ssh_port}"
                            }
                        }
                        p { class: "p-note", style: "margin-top: 4px;",
                            "仅信任已配对控制端的 Ed25519 公钥（authorized_keys 自动与已授权设备同步，禁用弱口令登录）。"
                        }
                        div { class: "p-inline-actions", style: "margin-top: 12px;",
                            button {
                                r#type: "button",
                                class: if host.ssh_running { "p-btn p-secondary v6-sm" } else { "p-btn p-primary v6-sm" },
                                disabled: busy || !host.ready,
                                onclick: move |_| {
                                    let (act, msg) = if host.ssh_running {
                                        ("disableSsh", "已停止 OpenSSH 服务")
                                    } else {
                                        ("enableSsh", "已启用 OpenSSH 远端终端服务")
                                    };
                                    spawn_host_action(state, act, msg);
                                },
                                if host.ssh_running { "停止 OpenSSH" } else { "启用 OpenSSH" }
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                disabled: busy || !host.ready,
                                onclick: move |_| {
                                    state.write().set_host_tab(HostSettingsTab::Security);
                                    spawn_load_authorized_devices(state);
                                },
                                "管理已授权公钥设备…"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                disabled: busy || !host.ready,
                                onclick: move |_| { spawn_host_action(state, "openWebAccess", "已打开网页投屏窗口"); },
                                "网页免安装访问…"
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn render_host_files_service_tab(state: Signal<MatteUiState>) -> Element {
    rsx! {
        div { class: "sec-list",
            { render_host_files_service_sections(state) }
        }
    }
}

pub(super) fn render_host_files_service_sections(mut state: Signal<MatteUiState>) -> Element {
    let s = state.read();
    let host = s.local_host.clone();
    let host_langs = s.host_languages.clone();
    let file_inbox_input = if s.host_file_inbox_dirty || !s.host_file_inbox_input.is_empty() {
        s.host_file_inbox_input.clone()
    } else {
        host.file_inbox.clone()
    };
    let file_inbox_err = s.host_file_inbox_error.clone();
    let busy = s.local_host_busy;
    drop(s);
    rsx! {
        section { class: "sec-row",
            div { class: "sec-meta",
                h2 { "文件收发与界面语言" }
                p { "管理接收文件的默认保存目录与被控端界面语言。" }
            }
            div { class: "sec-card",
                div { class: "v6-card-rows",
                    div { class: "v6-field-block",
                        label { class: "p-form-field", "自定义收件目录" }
                        div { class: "p-inline-actions", style: "margin-top: 0;",
                            input {
                                class: "p-field",
                                style: "flex: 1; min-width: 180px;",
                                r#type: "text",
                                placeholder: "例如：C:\\Users\\你的用户名\\Downloads\\PiuLink",
                                value: "{file_inbox_input}",
                                oninput: move |e| {
                                    let mut st = state.write();
                                    st.host_file_inbox_input = e.value();
                                    st.host_file_inbox_dirty = true;
                                    st.host_file_inbox_error.clear();
                                },
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                "data-act": "host-save-file-inbox",
                                onclick: move |_| {
                                    let raw = {
                                        let st = state.read();
                                        if st.host_file_inbox_dirty || !st.host_file_inbox_input.is_empty() {
                                            st.host_file_inbox_input.clone()
                                        } else {
                                            st.local_host.file_inbox.clone()
                                        }
                                    };
                                    match settings::save_local_file_inbox(&raw) {
                                        Ok(saved) => {
                                            let host_ready = {
                                                let mut st = state.write();
                                                st.host_file_inbox_input = saved.clone();
                                                st.local_host.file_inbox = saved.clone();
                                                st.host_file_inbox_dirty = false;
                                                st.host_file_inbox_error.clear();
                                                st.local_host.ready
                                            };
                                            if host_ready {
                                                spawn_set_local_file_inbox(
                                                    state,
                                                    saved,
                                                    "自定义收件目录已保存并同步至本机服务",
                                                );
                                            } else {
                                                announce(state, "自定义收件目录已保存");
                                            }
                                        }
                                        Err(err) => {
                                            state.write().host_file_inbox_error = err.clone();
                                            announce(state, format!("保存失败：{err}"));
                                        }
                                    }
                                },
                                "保存收件目录"
                            }
                        }
                        if !file_inbox_err.is_empty() {
                            p { class: "p-form-error", "{file_inbox_err}" }
                        }
                        div { class: "p-inline-actions", style: "margin-top: 6px; flex-wrap: wrap;",
                            button {
                                r#type: "button",
                                class: "p-btn p-tint v6-sm",
                                disabled: busy || !host.ready,
                                onclick: move |_| { spawn_host_action(state, "openSendFiles", "正在打开文件发送窗口"); },
                                "发送文件到设备…"
                            }
                            button {
                                r#type: "button",
                                class: "p-btn p-secondary v6-sm",
                                disabled: busy || !host.ready,
                                onclick: move |_| { spawn_host_action(state, "openInbox", "已打开收件目录"); },
                                "打开收件目录"
                            }
                        }
                    }
                    label { class: "p-setting-row",
                        span {
                            "被控端界面语言"
                            small { "支持简体中文、English 等界面语言，切换后即时同步本机托盘与服务" }
                        }
                        if !host_langs.options.is_empty() {
                            select {
                                class: "p-field",
                                value: "{host_langs.selected}",
                                onchange: move |e| { spawn_set_host_language(state, e.value()); },
                                for opt in host_langs.options.iter() {
                                    option {
                                        value: "{opt.code}",
                                        selected: opt.code == host_langs.selected,
                                        "{opt.display_name}"
                                    }
                                }
                            }
                        } else {
                            select {
                                class: "p-field",
                                disabled: true,
                                option { value: "zh-CN", selected: true, "简体中文（默认）" }
                            }
                        }
                    }
                }
            }
        }
    }
}
