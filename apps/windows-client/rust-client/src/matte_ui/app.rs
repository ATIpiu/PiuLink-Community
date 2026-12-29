use dioxus::desktop::tao::platform::windows::WindowExtWindows;
use dioxus::desktop::tao::window::ResizeDirection;
use dioxus::desktop::window;
use dioxus::html::input_data::MouseButton;
use windows_sys::Win32::UI::WindowsAndMessaging::ShowWindow;
use dioxus::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows_sys::Win32::Foundation::HWND;
use tokio::sync::mpsc as tokio_mpsc;

use crate::matte_icons::{Icon, IconKind, PiuLinkMark};
use crate::matte_theme::NavDirection;
use crate::settings::{self};

use super::actions::*;
use super::ai_drawer::*;
use super::host_overview::*;
use super::modals_connection::*;
use super::modals_routes_auth::*;
use super::modals_session::*;
use super::settings_host::*;
use super::state::*;
use super::types::*;
use super::window::*;

use super::app_events;
use super::home::*;

fn start_window_resize(e: MouseEvent, direction: ResizeDirection) {
    e.stop_propagation();
    if e.trigger_button() != Some(MouseButton::Primary) {
        return;
    }
    let win = window();
    if !win.is_maximized() {
        let _ = win.window.drag_resize_window(direction);
    }
}

#[component]
pub(super) fn App() -> Element {
    let open_host_on_start = use_hook(|| {
        std::env::args_os().any(|arg| arg == "--local-access" || arg == "--host")
    });
    let exe_path = use_hook(|| {
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("PiuLink.Client.Rust.exe"))
    });
    let (tx_init, rx_init) = use_hook(|| {
        let (tx, rx) = tokio_mpsc::unbounded_channel::<UiEvent>();
        (tx, Arc::new(Mutex::new(Some(rx))))
    });

    let exe_path_hook = exe_path.clone();
    let tx_hook = tx_init.clone();
    let startup_once = use_hook(|| Arc::new(AtomicBool::new(false)));
    let mut state = use_signal(move || MatteUiState::new(exe_path, tx_init, open_host_on_start));

    // Startup: LoadDevices + background FileReceiver + silent Host startup + local host polling + UiEvent loop
    use_effect(move || {
        if startup_once.swap(true, Ordering::SeqCst) {
            return;
        }
        install_activation_handler(current_hwnd(), tx_hook.clone());
        spawn_load_devices(state);
        if open_host_on_start {
            spawn_load_authorized_devices(state);
            spawn_load_host_languages(state);
        }

        let exe = exe_path_hook.clone();
        let tx_poll = tx_hook.clone();
        let gen_atomic = state.read().local_host_gen_atomic.clone();
        std::thread::spawn(settings::ensure_client_autostart_on_launch);
        {
            let tx_notices = tx_hook.clone();
            let exe_notices = exe_path_hook.clone();
            std::thread::spawn(move || {
                if let Ok(items) = piulink_tunnel::updates::fetch_announcements("zh-CN") {
                    let _ = tx_notices.send(UiEvent::AnnouncementsLoaded(items));
                }
                let cancel = AtomicBool::new(false);
                if let Ok(Some(rel)) = settings::check_for_update(&exe_notices, &cancel) {
                    let _ = tx_notices.send(UiEvent::BackgroundUpdateChecked(rel));
                }
            });
        }
        if settings::local_host_installed(&exe) {
            if let Some(host_exe) = host_executable(&exe).filter(|p| p.is_file()) {
                let mut cmd = std::process::Command::new(&host_exe);
                if let Some(parent) = host_exe.parent() {
                    cmd.current_dir(parent);
                }
                let _ = cmd.arg("--silent").spawn();
            }
            std::thread::spawn(move || {
                loop {
                    let stop = AtomicBool::new(false);
                    let gen = gen_atomic.load(Ordering::Acquire);
                    let poll = settings::query_local_access_summary(&exe, &stop);
                    if tx_poll.send(UiEvent::LocalHost { gen, poll }).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_secs(3));
                }
            });
        }

        let rx_opt = rx_init.lock().ok().and_then(|mut g| g.take());
        if let Some(mut rx) = rx_opt {
            spawn(async move {
                let mut auto_receiver_attempted = false;
                while let Some(ev) = rx.recv().await {
                    app_events::handle_ui_event(ev, state, &mut auto_receiver_attempted);
                }
            });
        }
    });

    let s = state.read();
    let root_classes = s.root_classes();
    let home_class = s.home_page_class();
    let nav_dir_attr = match s.nav_dir {
        NavDirection::Forward => "forward",
        NavDirection::Back => "back",
    };
    let data_piu_theme = match s.matte_theme {
        settings::MatteTheme::Light => "light",
        settings::MatteTheme::Dark => "dark",
        settings::MatteTheme::System => {
            if settings::system_prefers_dark() {
                "dark"
            } else {
                "light"
            }
        }
    };
    let in_settings_cockpit = s.modal == ModalKind::Settings;
    let in_files_view = s.modal == ModalKind::Transfer;
    let modal_open = s.modal != ModalKind::None && !in_settings_cockpit && !in_files_view;
    let heavy_modal = matches!(s.modal, ModalKind::About);
    let win_classes = format!(
        "p-windows{}{}{}",
        if s.connecting { " p-connecting" } else { "" },
        if modal_open { " is-modal-open" } else { "" },
        if heavy_modal { " is-heavy-modal" } else { "" },
    );
    let menu_open = s.menu_open;
    let ai_drawer_open = s.ai_drawer_open;
    let toast = s.toast.clone();
    let toast_visible = s.toast_visible;
    let toast_serial = s.toast_serial;
    let approval_pending = s.local_host.approval_id.is_some();
    let needs_check_attention =
        !s.error.is_empty() || (s.local_host.installed && !s.local_host.ready);
    let check_btn_class = if needs_check_attention {
        "v6-check-btn needs-review"
    } else if !s.local_host.installed {
        "v6-check-btn is-muted"
    } else {
        "v6-check-btn"
    };
    drop(s);

    rsx! {
        document::Title { "PiuLink" }
        style { "{*FULL_MATTE_CSS}" }
        div {
            id: "piulink-demo",
            class: "{root_classes}",
            "data-piu-theme": "{data_piu_theme}",
            tabindex: "-1",
            onclick: move |_| {
                if state.read().menu_open || state.read().settings_menu_open {
                    let mut st = state.write();
                    st.menu_open = false;
                    st.settings_menu_open = false;
                }
            },
            onkeydown: move |e| {
                if e.key() == Key::Escape {
                    if state.read().ai_drawer_open {
                        state.write().ai_drawer_open = false;
                        return;
                    }
                    let has_modal = state.read().modal != ModalKind::None;
                    let has_menu = state.read().menu_open || state.read().settings_menu_open;
                    let connecting = state.read().connecting;
                    if has_menu {
                        let mut st = state.write();
                        st.menu_open = false;
                        st.settings_menu_open = false;
                    } else if has_modal {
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
                    } else if connecting {
                        state.write().cancel_active_work();
                        announce(state, "已取消连接");
                    }
                }
            },
            div { id: "p-stage",
                div { class: "p-wallpaper", "aria-hidden": "true",
                    div { class: "p-wallpaper-fold p-fold-cool" }
                    div { class: "p-wallpaper-fold p-fold-light" }
                    div { class: "p-wallpaper-fold p-fold-warm" }
                }
                section { id: "p-window", class: "{win_classes}", "aria-label": "PiuLink",
                    header {
                        id: "p-titlebar",
                        class: "v6-top",
                        onmousedown: move |_| {
                            window().drag();
                        },
                        ondoubleclick: move |_| {
                            let win = window();
                            win.set_maximized(!win.is_maximized());
                        },
                        div { class: "v6-topinner",
                            div { class: "p-brand-wrap",
                                button {
                                    r#type: "button",
                                    class: "v6-brand-btn",
                                    "aria-label": "PiuLink 首页与关于",
                                    onmousedown: move |e| e.stop_propagation(),
                                    ondoubleclick: move |e| e.stop_propagation(),
                                    onclick: move |e| {
                                        e.stop_propagation();
                                        let was_settings = state.read().modal == ModalKind::Settings;
                                        let at_home = state.read().modal == ModalKind::None;
                                        if at_home {
                                            let mut st = state.write();
                                            st.menu_open = false;
                                            st.navigate_to_modal(ModalKind::About);
                                        } else {
                                            {
                                                let mut st = state.write();
                                                st.menu_open = false;
                                                clear_host_passwords(&mut st);
                                                st.navigate_back_home();
                                            }
                                            if was_settings {
                                                persist_draft_settings(state);
                                            }
                                        }
                                    },
                                    span { class: "v6-brand-mark",
                                        PiuLinkMark { size: 17 }
                                    }
                                    span { "PiuLink" }
                                }
                                if approval_pending {
                                    span { class: "p-badge p-badge-warn", "有待批准的本机连接" }
                                }
                            }
                            nav {
                                class: "v6-mainnav",
                                "aria-label": "主导航",
                                onmousedown: move |e| e.stop_propagation(),
                                ondoubleclick: move |e| e.stop_propagation(),
                                button {
                                    r#type: "button",
                                    class: if !in_settings_cockpit && !in_files_view { "v6-navbtn is-on" } else { "v6-navbtn" },
                                    "data-act": "nav-home",
                                    onclick: move |_| {
                                        let was_settings = state.read().modal == ModalKind::Settings;
                                        {
                                            let mut st = state.write();
                                            st.menu_open = false;
                                            st.settings_menu_open = false;
                                            clear_host_passwords(&mut st);
                                            st.navigate_back_home();
                                        }
                                        if was_settings {
                                            persist_draft_settings(state);
                                        }
                                    },
                                    Icon { kind: IconKind::Monitor, size: 17 }
                                    span { "我的设备" }
                                }
                                button {
                                    r#type: "button",
                                    class: if in_files_view { "v6-navbtn is-on" } else { "v6-navbtn" },
                                    "data-act": "nav-files",
                                    onclick: move |_| {
                                        let was_settings = state.read().modal == ModalKind::Settings;
                                        {
                                            let mut st = state.write();
                                            st.menu_open = false;
                                            st.settings_menu_open = false;
                                            clear_host_passwords(&mut st);
                                            st.navigate_to_modal(ModalKind::Transfer);
                                        }
                                        if was_settings {
                                            persist_draft_settings(state);
                                        }
                                    },
                                    Icon { kind: IconKind::Folder, size: 17 }
                                    span { "文件传输" }
                                }
                                button {
                                    r#type: "button",
                                    class: if in_settings_cockpit { "v6-navbtn is-on" } else { "v6-navbtn" },
                                    "data-act": "settings",
                                    "aria-label": "设置",
                                    onclick: move |_| {
                                        {
                                            let mut st = state.write();
                                            st.menu_open = false;
                                            st.settings_menu_open = false;
                                            if st.modal != ModalKind::Settings {
                                                st.sync_draft_from_selected();
                                                st.navigate_to_modal(ModalKind::Settings);
                                            }
                                        }
                                        spawn_probe_host_codecs(state);
                                        spawn_load_authorized_devices(state);
                                        spawn_load_host_languages(state);
                                    },
                                    Icon { kind: IconKind::Settings2, size: 17 }
                                    span { "设置" }
                                }
                            }
                            div {
                                class: "v6-topacts",
                                onmousedown: move |e| e.stop_propagation(),
                                ondoubleclick: move |e| e.stop_propagation(),
                                button {
                                    r#type: "button",
                                    class: "v6-ai-btn",
                                    "data-act": "nav-ai-assist",
                                    "aria-label": "AI 排障助手",
                                    onclick: move |_| open_ai_assist_drawer(state),
                                    span { "AI 排障" }
                                }
                                button {
                                    r#type: "button",
                                    class: "{check_btn_class}",
                                    "data-act": "nav-check",
                                    "aria-label": "设备自查",
                                    title: "设备自查",
                                    onclick: move |_| {
                                        let (tx, gen) = {
                                            let mut st = state.write();
                                            st.menu_open = false;
                                            st.settings_menu_open = false;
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
                                    span { class: "v6-check-dot" }
                                    span { "设备自查" }
                                }
                            }
                        }
                        div {
                            class: "v6-win-controls",
                            onmousedown: move |e| e.stop_propagation(),
                            ondoubleclick: move |e| e.stop_propagation(),
                            onclick: move |e| e.stop_propagation(),
                            button {
                                r#type: "button",
                                class: "p-icon-button",
                                "aria-label": "最小化",
                                onclick: move |_| {
                                    window().set_minimized(true);
                                },
                                Icon { kind: IconKind::Minus, size: 15 }
                            }
                            button {
                                r#type: "button",
                                class: "p-icon-button",
                                "aria-label": "最大化或还原",
                                onclick: move |_| {
                                    let win = window();
                                    win.set_maximized(!win.is_maximized());
                                },
                                Icon { kind: IconKind::Square, size: 13 }
                            }
                            button {
                                r#type: "button",
                                class: "p-icon-button is-close",
                                "aria-label": "关闭",
                                onclick: move |_| {
                                    let hide_to_tray = std::env::var_os("PIULINK_MATTE_SMOKE").is_none()
                                        && !crate::tray::exit_requested();
                                    if hide_to_tray {
                                        unsafe {
                                            ShowWindow(
                                                window().window.hwnd() as HWND,
                                                windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE,
                                            );
                                        }
                                    } else {
                                        state.write().cancel_active_work();
                                        state.write().stop_receiver();
                                        state.write().disconnect_ssh();
                                        window().close();
                                    }
                                },
                                Icon { kind: IconKind::X, size: 15 }
                            }
                        }
                    }

                    main {
                        id: "p-home",
                        class: "{home_class}",
                        "data-nav-dir": "{nav_dir_attr}",
                        if in_settings_cockpit {
                            InWindowSettingsCockpit { state }
                        } else if in_files_view {
                            FileTransferPage { state }
                        } else {
                            HomeContent { state }
                        }
                        HomeFooterBar { state }
                        div { class: "p-home-skill-hint",
                            span { "遇到问题？打开智能排障或导出诊断包" }
                            button {
                                r#type: "button",
                                class: "p-home-skill-link",
                                title: "打开 PiuLink 内置智能排障助手",
                                onclick: move |_| open_ai_assist_drawer(state),
                                "打开智能排障"
                            }
                            button {
                                r#type: "button",
                                class: "p-home-skill-link",
                                title: "导出便携式诊断包 (piulink-diagnose-skill.zip)",
                                onclick: move |_| trigger_export_skill(state),
                                "导出诊断包"
                            }
                        }
                    }

                    if menu_open && !modal_open {
                        ContextMenu { state }
                    }

                    if modal_open {
                        ModalOverlay { state }
                    }

                    if approval_pending {
                        HostApprovalModal { state }
                    }

                    if ai_drawer_open {
                        AiAssistDrawer { state }
                    }

                    div {
                        key: "toast-{toast_serial}",
                        id: "p-toast",
                        class: if toast_visible { "is-visible pl-toast" } else { "" },
                        role: "status",
                        "aria-live": "polite",
                        hidden: !toast_visible,
                        "{toast}"
                    }

                    // Invisible edge/corner handles so WebView2 forwards frameless window resizes to Win32.
                    div {
                        class: "p-resize-edge p-resize-n",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::North),
                    }
                    div {
                        class: "p-resize-edge p-resize-s",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::South),
                    }
                    div {
                        class: "p-resize-edge p-resize-w",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::West),
                    }
                    div {
                        class: "p-resize-edge p-resize-e",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::East),
                    }
                    div {
                        class: "p-resize-edge p-resize-nw",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::NorthWest),
                    }
                    div {
                        class: "p-resize-edge p-resize-ne",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::NorthEast),
                    }
                    div {
                        class: "p-resize-edge p-resize-sw",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::SouthWest),
                    }
                    div {
                        class: "p-resize-edge p-resize-se",
                        "aria-hidden": "true",
                        onmousedown: move |e| start_window_resize(e, ResizeDirection::SouthEast),
                    }
                }
            }
        }
    }
}
