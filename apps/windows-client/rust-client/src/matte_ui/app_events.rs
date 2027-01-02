use dioxus::prelude::*;
use std::sync::atomic::Ordering;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::commands::{Answer, Reply, StreamSettings};
use crate::devices::routes::{self};
use crate::settings::{self, LocalHostPoll};
use crate::stream::RecoveryPeer;
use crate::window::qr_import;

use super::actions::*;
use super::ai_drawer::*;
use super::modals_session::*;
use super::settings_host::*;
use super::state::*;
use super::types::*;
use super::window::*;
use super::settings_host::spawn_load_host_languages;

pub(super) fn handle_ui_event(
    ev: UiEvent,
    mut state: Signal<MatteUiState>,
    auto_receiver_attempted: &mut bool,
) {
                    match ev {
                        UiEvent::ExitFromTray => {
                            let mut s = state.write();
                            s.cancel_active_work();
                            s.stop_receiver();
                            s.disconnect_ssh();
                            drop(s);
                            dioxus::desktop::window().close();
                        }
                        UiEvent::OpenHostAccess => {
                            let mut s = state.write();
                            // A pending authentication choice must stay visible until the user answers it.
                            if s.pending_prompt.is_none() {
                                s.set_settings_scope(SettingsScope::Host);
                                s.set_host_tab(HostSettingsTab::Security);
                                s.navigate_to_modal(ModalKind::Settings);
                                s.menu_open = false;
                                drop(s);
                                spawn_load_authorized_devices(state);
                                spawn_load_host_languages(state);
                            }
                        }
                        UiEvent::RefreshSelectedDraft { target } => {
                            let mut s = state.write();
                            if !s.draft_dirty
                                && s.selected_device().is_some_and(|device| {
                                    device.target() == target && device.stream_settings.is_none()
                                })
                            {
                                let defaults = crate::devices::load_default_stream_settings();
                                s.draft_settings.display_mode = defaults.display_mode;
                                s.draft_settings.extras.capture_system_keys = defaults.extras.capture_system_keys.clone();
                                s.draft_settings.extras.last_active_hud_mode =
                                    defaults.extras.last_active_hud_mode.clone();
                                s.draft_settings
                                    .extras
                                    .set_hud_mode(defaults.extras.effective_hud_mode());
                            }
                        }
                        UiEvent::PlayerPrefsSynced {
                            target,
                            device_id,
                            display_mode,
                            key_mode,
                            hud_mode,
                        } => {
                            let mut s = state.write();
                            if let Some(entry) = s
                                .devices
                                .iter_mut()
                                .find(|d| d.id.as_deref() == Some(device_id.as_str()))
                            {
                                if let Some(ref mut stgs) = entry.stream_settings {
                                    if let Some(ref mode) = key_mode {
                                        stgs.extras.capture_system_keys = mode.clone();
                                    }
                                    if let Some(ref dm) = display_mode {
                                        stgs.display_mode = dm.clone();
                                    }
                                    if let Some(ref hm) = hud_mode {
                                        stgs.extras.set_hud_mode(hm);
                                    }
                                } else {
                                    let mut stgs = crate::devices::load_default_stream_settings();
                                    stgs.display_uninitialized = true;
                                    if let Some(ref mode) = key_mode {
                                        stgs.extras.capture_system_keys = mode.clone();
                                    }
                                    if let Some(ref dm) = display_mode {
                                        stgs.display_mode = dm.clone();
                                    }
                                    if let Some(ref hm) = hud_mode {
                                        stgs.extras.set_hud_mode(hm);
                                    }
                                    entry.stream_settings = Some(stgs);
                                }
                            }
                            let is_settings_target = s.settings_target_device().is_some_and(|d| {
                                d.target() == target || d.id.as_deref() == Some(device_id.as_str())
                            });
                            if is_settings_target && !s.draft_dirty {
                                if let Some(mode) = key_mode {
                                    s.draft_settings.extras.capture_system_keys = mode;
                                }
                                if let Some(dm) = display_mode {
                                    s.draft_settings.display_mode = dm;
                                }
                                if let Some(hm) = hud_mode {
                                    s.draft_settings.extras.set_hud_mode(&hm);
                                }
                            }
                        }
                        UiEvent::DeviceReachability { target, online } => {
                            state.write().device_online.insert(target, online);
                        }
                        UiEvent::DevicesLoaded(res) => match res {
                            Ok(mut devices) => {
                                let preferred_device = devices
                                    .iter()
                                    .find(|d| !is_local_machine_device(d))
                                    .or_else(|| devices.first());
                                let first_target = preferred_device
                                    .map(|d| (d.target().to_owned(), d.name.clone()));
                                let fallback_selected_id = preferred_device
                                    .map(|d| d.target().to_owned())
                                    .unwrap_or_default();
                                let probe_targets: Vec<(String, String)> = devices
                                    .iter()
                                    .map(|d| (d.target().to_owned(), d.address.clone()))
                                    .collect();
                                {
                                    let mut s = state.write();
                                    // Preserve any unsaved/discovered devices currently in the list.
                                    for existing in &s.devices {
                                        if existing.id.is_none()
                                            && !devices.iter().any(|d| d.target() == existing.target())
                                        {
                                            devices.push(existing.clone());
                                        }
                                    }
                                    s.devices = devices;
                                    if s.selected_id.is_empty()
                                        || !s.devices.iter().any(|d| d.target() == s.selected_id)
                                    {
                                        s.selected_id = if !fallback_selected_id.is_empty() {
                                            fallback_selected_id
                                        } else {
                                            s.devices
                                                .first()
                                                .map(|d| d.target().to_owned())
                                                .unwrap_or_default()
                                        };
                                    }
                                    s.sync_draft_if_clean_or_device_changed();
                                }
                                let placeholder_targets: Vec<(String, String)> = {
                                    use std::sync::atomic::{AtomicUsize, Ordering};
                                    static PROBE_CURSOR: AtomicUsize = AtomicUsize::new(0);
                                    let s = state.read();
                                    let all_placeholders: Vec<(String, String)> = s
                                        .devices
                                        .iter()
                                        .filter(|d| {
                                            !d.custom_name
                                                && crate::devices::is_placeholder_device_name(&d.name)
                                        })
                                        .map(|d| (d.target().to_owned(), d.address.clone()))
                                        .collect();
                                    let total = all_placeholders.len();
                                    if total <= 6 {
                                        all_placeholders
                                    } else {
                                        let start = PROBE_CURSOR.fetch_add(6, Ordering::Relaxed) % total;
                                        (0..6)
                                            .map(|offset| all_placeholders[(start + offset) % total].clone())
                                            .collect()
                                    }
                                };
                                for (target, address) in placeholder_targets {
                                    spawn_probe_host_codecs_for(state, target, address);
                                }
                                spawn_probe_devices_reachability(state, probe_targets);
                                if !*auto_receiver_attempted {
                                    *auto_receiver_attempted = true;
                                    if let Some((target, name)) = first_target {
                                        spawn_background_receiver(state, target, name);
                                    }
                                }
                            }
                            Err(err) => {
                                state.write().error = err;
                            }
                        },
                        UiEvent::Prompt(serial, prompt, tx) => {
                            let Some(mut pending) = state.read().pending_for_current_work(serial, prompt, tx) else { return; };
                            if pending.prompt.kind == "toast_notice" {
                                if let Some(reply) = pending.reply.take() {
                                    let _ = reply.send(Answer {
                                        id: pending.prompt.id,
                                        decision: "accept",
                                        password: None,
                                        sequence: None,
                                        text: None,
                                        applied: true,
                                    });
                                }
                                if !pending.prompt.status.is_empty() {
                                    announce(state, pending.prompt.status.clone());
                                }
                            } else if pending.prompt.kind == "switch_video_codec" {
                                if let Some(reply) = pending.reply.take() {
                                    let _ = reply.send(Answer {
                                        id: pending.prompt.id,
                                        decision: "accept",
                                        password: None,
                                        sequence: None,
                                        text: None,
                                        applied: true,
                                    });
                                }
                                let next_codec = pending.prompt.status.clone();
                                let switched = {
                                    let mut s = state.write();
                                    let target = s
                                        .live_streams
                                        .iter()
                                        .find(|e| e.serial == serial)
                                        .map(|e| e.dest.target.clone())
                                        .or_else(|| {
                                            s.active_stream_dest
                                                .as_ref()
                                                .map(|d| d.target.clone())
                                        });
                                    if let Some(ref t) = target {
                                        if s.devices.iter().any(|d| d.target() == t)
                                            && s.selected_id != *t
                                        {
                                            s.selected_id = t.clone();
                                            s.settings_use_global_default = false;
                                            s.sync_draft_from_selected();
                                        }
                                    }
                                    if target.as_ref().is_some_and(|t| s.selected_id == *t)
                                        && s.can_reconfigure_active_stream()
                                    {
                                        s.settings_use_global_default = false;
                                        s.sync_draft_from_selected();
                                        s.draft_settings.video_codec = next_codec.clone();
                                        true
                                    } else {
                                        false
                                    }
                                };
                                if switched {
                                    announce(
                                        state,
                                        format!("正在切换编解码器至 {next_codec} 并自动重连…"),
                                    );
                                    apply_active_stream_reconfigure(state);
                                } else {
                                    announce(
                                        state,
                                        format!("当前无法切换编解码器至 {next_codec}，请稍后再试。"),
                                    );
                                }
                            } else if pending.prompt.kind == "open_unlock_screen" {
                                if let Some(reply) = pending.reply.take() {
                                    let _ = reply.send(Answer {
                                        id: pending.prompt.id,
                                        decision: "accept",
                                        password: None,
                                        sequence: None,
                                        text: None,
                                        applied: true,
                                    });
                                }
                                {
                                    let mut s = state.write();
                                    let target = s
                                        .live_streams
                                        .iter()
                                        .find(|e| e.serial == serial)
                                        .map(|e| e.dest.target.clone())
                                        .or_else(|| {
                                            s.selected_device().map(|d| d.target().to_owned())
                                        });
                                    if let Some(ref t) = target {
                                        if s.devices.iter().any(|d| d.target() == t) {
                                            s.selected_id = t.clone();
                                            s.sync_draft_from_selected();
                                        }
                                    }
                                    s.menu_open = false;
                                    clear_host_passwords(&mut s);
                                    s.edit_error.clear();
                                    s.navigate_to_modal(ModalKind::UnlockCredential);
                                }
                                #[cfg(windows)]
                                crate::tray::show_main_window(false);
                            } else if pending.prompt.kind == "open_file_transfer" {
                                if let Some(reply) = pending.reply.take() {
                                    let _ = reply.send(Answer {
                                        id: pending.prompt.id,
                                        decision: "accept",
                                        password: None,
                                        sequence: None,
                                        text: None,
                                        applied: true,
                                    });
                                }
                                let active_target = {
                                    let mut s = state.write();
                                    let target = s
                                        .live_streams
                                        .iter()
                                        .find(|e| e.serial == serial)
                                        .map(|e| e.dest.target.clone())
                                        .or_else(|| {
                                            s.selected_device().map(|d| d.target().to_owned())
                                        });
                                    if let Some(ref t) = target {
                                        if s.devices.iter().any(|d| d.target() == t) {
                                            s.selected_id = t.clone();
                                            s.sync_draft_from_selected();
                                        }
                                    }
                                    s.menu_open = false;
                                    s.navigate_to_modal(ModalKind::Transfer);
                                    target
                                };
                                #[cfg(windows)]
                                crate::tray::show_main_window(false);
                                if let Some(target) = active_target {
                                    spawn_load_remote_roots(state, target);
                                }
                            } else if pending.prompt.kind == "clipboard" {
                                let prompt = &mut pending.prompt;
                                let incoming = Zeroizing::new(prompt.text.take());
                                let hwnd = current_hwnd();
                                let mut answer = Answer {
                                    id: prompt.id,
                                    decision: "clipboard",
                                    password: None,
                                    sequence: None,
                                    text: None,
                                    applied: false,
                                };
                                if let Some(snap) = unsafe {
                                    crate::clipboard::exchange_with_privacy(
                                        hwnd,
                                        prompt.sequence,
                                        incoming.as_deref(),
                                        prompt.clipboard_privacy_filter.unwrap_or(true),
                                    )
                                } {
                                    answer.sequence = Some(snap.sequence);
                                    answer.text = snap.text;
                                    answer.applied = snap.applied;
                                }
                                if let Some(reply) = pending.reply.take() { let _ = reply.send(answer); }
                            } else {
                                let mut s = state.write();
                                if pending.prompt.kind == "authorize"
                                    && !pending.prompt.status.starts_with("PasswordRejected")
                                {
                                    let host_key = s.prompt_password_key(pending.serial, &pending.prompt.host);
                                    let target_matches = s
                                        .hero_pending_target
                                        .as_deref()
                                        .map_or(pending.serial == s.connect_serial, |t| {
                                            t.eq_ignore_ascii_case(&host_key)
                                        });
                                    if target_matches && s.hero_pending_password.is_some() {
                                        s.hero_pending_target = None;
                                        let pwd = s.hero_pending_password.take().unwrap();
                                        if s.hero_remember_password && !pwd.trim().is_empty() {
                                            s.pending_remember_password = Some((host_key, Zeroizing::new(pwd.trim().to_string())));
                                        }
                                        if let Some(reply) = pending.reply.take() {
                                            let _ = reply.send(Answer {
                                                id: pending.prompt.id,
                                                decision: "password",
                                                password: Some(pwd.to_string()),
                                                sequence: None,
                                                text: None,
                                                applied: false,
                                            });
                                            return;
                                        }
                                    } else if s.auto_tried_remembered_serial != Some(pending.serial) {
                                        if let Some(saved) = crate::devices::password_store::PasswordStore::local()
                                            .ok()
                                            .and_then(|store| store.load(&host_key))
                                        {
                                            s.auto_tried_remembered_serial = Some(pending.serial);
                                            if let Some(reply) = pending.reply.take() {
                                                let _ = reply.send(Answer {
                                                    id: pending.prompt.id,
                                                    decision: "password",
                                                    password: Some(saved.to_string()),
                                                    sequence: None,
                                                    text: None,
                                                    applied: false,
                                                });
                                                return;
                                            }
                                        }
                                    }
                                } else if pending.prompt.kind == "authorize" {
                                    let host_key = s.prompt_password_key(pending.serial, &pending.prompt.host);
                                    let active_target = s
                                        .active_stream_dest
                                        .as_ref()
                                        .map(|d| d.target.clone());
                                    if let Ok(store) = crate::devices::password_store::PasswordStore::local() {
                                        store.remove(&host_key);
                                        if let Some(target) = active_target.as_deref() {
                                            store.remove(target);
                                        }
                                    }
                                    s.pending_remember_password = None;
                                    s.clear_hero_connect_state();
                                }
                                s.pending_prompt = Some(pending);
                                s.navigate_to_modal(ModalKind::AuthPrompt);
                            }
                        }
                        UiEvent::Status(serial, msg) => {
                            let mut s = state.write();
                            s.sync_active_stream_displays();
                            if s.connect_serial == serial && s.connecting {
                                let ready_now = s
                                    .live_streams
                                    .iter()
                                    .find(|e| e.serial == serial)
                                    .is_some_and(|e| e.reconfigure.is_ready())
                                    || s.is_active_stream_ready();
                                if ready_now {
                                    if let Some((host_key, pwd)) = s.pending_remember_password.take() {
                                        if let Ok(store) = crate::devices::password_store::PasswordStore::local() {
                                            let _ = store.save(&host_key, &pwd);
                                        }
                                    }
                                    // Stream window is now live; unlock the main window so the user
                                    // can immediately connect to additional hosts in parallel windows.
                                    s.clear_hero_connect_state();
                                    s.busy = false;
                                    s.connecting = false;
                                    s.progress = 0.0;
                                    s.connection_text.clear();
                                    s.active_cancel = None;
                                } else {
                                    s.connection_text = msg.clone();
                                    s.progress = (s.progress + 0.14).min(0.9);
                                    if s.modal == ModalKind::AuthPrompt
                                        && s.pending_prompt
                                            .as_ref()
                                            .is_some_and(|p| p.serial == serial && p.prompt.kind == "authorize")
                                        && msg != "正在等待主机确认…"
                                    {
                                        s.pending_prompt = None;
                                        s.modal = ModalKind::None;
                                    }
                                }
                            }
                        }
                        UiEvent::Activity(updated) => {
                            let mut s = state.write();
                            s.sync_active_stream_displays();
                            if s.connecting && s.is_active_stream_ready() {
                                s.clear_hero_connect_state();
                                s.busy = false;
                                s.connecting = false;
                                s.progress = 0.0;
                                s.connection_text.clear();
                                s.active_cancel = None;
                            }
                            if let Some(id) = updated.id.as_deref() {
                                let restart_receiver = s.receiver.as_ref().is_some_and(|rx| {
                                    rx.target == id && rx.route.as_ref().is_some_and(crate::invite::Route::disconnected)
                                });
                                if let Some(existing) =
                                    s.devices.iter_mut().find(|d| d.id.as_deref() == Some(id))
                                {
                                    existing.last_connected_at = updated.last_connected_at;
                                    existing.recent_applications = updated.recent_applications;
                                    existing.recent_apps = updated.recent_apps;
                                }
                                if restart_receiver {
                                    drop(s);
                                    spawn_background_receiver(state, id.to_owned(), updated.name);
                                }
                            }
                        }
                        UiEvent::ReconfigureSaved(result) => {
                            let message = state.write().finish_reconfigure_save(result);
                            if !message.is_empty() {
                                announce(state, message);
                            }
                        }
                        UiEvent::StreamFinished { serial, result } => {
                            let (is_current, matched_live) = {
                                let r = state.read();
                                (
                                    r.connect_serial == serial,
                                    r.live_streams.iter().any(|e| e.serial == serial),
                                )
                            };
                            if !is_current && !matched_live {
                                return;
                            }
                            let mut route_retry: Option<(Uuid, String)> = None;
                            let mut notice: Option<String> = None;
                            let mut restart: Option<(ActiveStreamTarget, StreamSettings, Option<String>, RecoveryPeer)> = None;
                            {
                                let mut s = state.write();
                                let removed = s
                                    .live_streams
                                    .iter()
                                    .position(|e| e.serial == serial)
                                    .map(|idx| s.live_streams.remove(idx));
                                let was_cancelled = removed
                                    .as_ref()
                                    .is_some_and(|e| e.cancel.load(Ordering::Acquire))
                                    || (is_current
                                        && s.active_cancel
                                            .as_ref()
                                            .is_some_and(|flag| flag.load(Ordering::Acquire)));
                                let finished_dest = removed
                                    .as_ref()
                                    .map(|e| e.dest.clone())
                                    .or_else(|| {
                                        if is_current {
                                            s.active_stream_dest.take()
                                        } else {
                                            None
                                        }
                                    });
                                if is_current {
                                    s.active_stream_dest = None;
                                    s.active_cancel = None;
                                    s.active_reconfigure = None;
                                    s.active_stream = None;
                                    s.clear_hero_connect_state();
                                    s.busy = false;
                                    s.connecting = false;
                                    s.progress = 0.0;
                                    s.connection_text.clear();
                                }
                                if s.pending_prompt.as_ref().is_some_and(|p| p.serial == serial) {
                                    s.pending_prompt = None;
                                    if s.modal == ModalKind::AuthPrompt {
                                        s.navigate_back_home();
                                    }
                                }
                                match result {
                                    Ok(Reply::StreamClosed) => {
                                        s.pending_reconfigure = None;
                                        notice = Some("串流会话已结束".to_string());
                                    }
                                    Ok(Reply::StreamReadyToReconfigure(peer)) => {
                                        if let Some((dest, settings, display)) = s
                                            .take_pending_reconfigure_restart(
                                                finished_dest,
                                                &peer,
                                                was_cancelled,
                                            )
                                        {
                                            restart = Some((dest, settings, display, peer));
                                        } else {
                                            notice = Some("串流配置已更新，请重新连接".to_string());
                                        }
                                    }
                                    Ok(Reply::Cancelled) => {
                                        s.pending_reconfigure = None;
                                        notice = Some("已取消连接".to_string());
                                    }
                                    Ok(Reply::StreamRouteUnavailable(reason)) => {
                                        s.pending_reconfigure = None;
                                        let log_detail = reason.clone();
                                        std::thread::spawn(move || {
                                            settings::record_event_detail("connect.stream", log_detail);
                                        });
                                        if let Some(pid) = s
                                            .selected_device()
                                            .and_then(|d| d.id.as_deref())
                                            .and_then(|id| id.parse::<Uuid>().ok())
                                        {
                                            route_retry = Some((pid, reason));
                                        } else {
                                            s.error = reason;
                                        }
                                    }
                                    Ok(Reply::StreamInterrupted(_)) => {
                                        s.pending_reconfigure = None;
                                        std::thread::spawn(move || {
                                            settings::record_event_detail("connect.stream", "stream interrupted");
                                        });
                                        s.error = "远端串流已中断".to_string();
                                    }
                                    Ok(_) => {
                                        s.pending_reconfigure = None;
                                    }
                                    Err(err) => {
                                        s.pending_reconfigure = None;
                                        let log_detail = err.clone();
                                        std::thread::spawn(move || {
                                            settings::record_event_detail("connect.stream", log_detail);
                                        });
                                        s.error = err;
                                    }
                                }
                            }
                            if let Some((dest, settings, display, peer)) = restart {
                                start_stream_inner(
                                    state,
                                    dest.target,
                                    dest.app.name,
                                    dest.app.id,
                                    dest.route_id,
                                    Some(dest.privacy),
                                    Some(settings),
                                    Some(display),
                                    Some(peer),
                                );
                                return;
                            }
                            if let Some((pid, reason)) = route_retry {
                                if let Ok(entries) = routes::connection_history(Some(pid)) {
                                    let mut s = state.write();
                                    s.history_entries = entries;
                                    s.navigate_to_modal(ModalKind::HistoryRoutes {
                                        profile_filter: Some(pid),
                                        retry_reason: Some(reason),
                                    });
                                } else {
                                    state.write().error = reason;
                                }
                            }
                            if let Some(msg) = notice {
                                announce(state, msg);
                            }
                            spawn_load_devices(state);
                        }
                        UiEvent::ActionFinished(serial, res) => {
                            if state.read().connect_serial != serial { return; }
                            let mut toast_msg: Option<String> = None;
                            let mut refresh_devices = false;
                            {
                                let mut s = state.write();
                                s.active_cancel = None;
                                if s.pending_prompt.as_ref().is_some_and(|p| p.serial == serial) {
                                    s.pending_prompt = None;
                                    if s.modal == ModalKind::AuthPrompt {
                                        s.navigate_back_home();
                                    }
                                }
                                s.busy = false;
                                s.connecting = false;
                                s.progress = 0.0;
                                s.connection_text.clear();
                                s.apps_loading = false;
                                let apps_req_target = s.apps_request_target.take();
                                s.displays_loading = false;
                                let auto_connect_after_save = s.hero_auto_connect_after_save;
                                s.hero_auto_connect_after_save = false;
                                if !matches!(&res, Ok(Reply::Saved(_)) if auto_connect_after_save) {
                                    s.clear_hero_connect_state();
                                }
                                match res {
                                    Ok(Reply::Devices(devices)) => {
                                        s.devices = devices;
                                        s.sync_draft_from_selected();
                                    }
                                    Ok(Reply::Discovered(found)) => {
                                        s.discovered = found;
                                        s.navigate_to_modal(ModalKind::Discovered);
                                    }
                                    Ok(Reply::RemoteUnlock(status)) => {
                                        clear_host_passwords(&mut s);
                                        s.edit_error.clear();
                                        s.navigate_back_home();
                                        refresh_devices = true;
                                        let msg = match status.as_str() {
                                            "started" => "已发送解锁指令，正在解锁远程桌面…",
                                            "already_unlocked" => "远程桌面当前未锁屏",
                                            "cooldown" => "操作过于频繁，请 10 秒后重试",
                                            "unavailable" => "当前主机会话暂不支持远程解锁，请到电脑前解锁",
                                            _ => "已发送解锁指令",
                                        };
                                        toast_msg = Some(msg.to_string());
                                    }
                                    Ok(Reply::Saved(device)) => {
                                        let target = device.target().to_owned();
                                        if let Some(entry) =
                                            s.devices.iter_mut().find(|d| d.id == device.id)
                                        {
                                            *entry = device;
                                        } else {
                                            s.devices.push(device);
                                        }
                                        s.selected_id = target.clone();
                                        s.sync_draft_from_selected();
                                        s.new_invite_input.clear();
                                        s.new_manual_port.clear();
                                        s.new_advanced_open = false;
                                        s.new_name_input.clear();
                                        s.new_addr_input.clear();
                                        s.new_addr_error.clear();
                                        s.edit_error.clear();
                                        clear_host_passwords(&mut s);
                                        if auto_connect_after_save {
                                            s.hero_pending_target = Some(target.clone());
                                            s.hero_code_input.clear();
                                            s.hero_pwd_input.zeroize();
                                        }
                                        s.navigate_back_home();
                                        refresh_devices = true;
                                        if auto_connect_after_save {
                                            drop(s);
                                            start_stream(
                                                state,
                                                target,
                                                "Desktop".to_string(),
                                                None,
                                                None,
                                            );
                                            return;
                                        }
                                        toast_msg = Some("设备已保存".to_string());
                                    }
                                    Ok(Reply::Configured(device)) => {
                                        if let Some(entry) =
                                            s.devices.iter_mut().find(|d| d.id == device.id)
                                        {
                                            *entry = device;
                                        }
                                        s.sync_draft_from_selected();
                                        toast_msg = Some("设置已保存".to_string());
                                    }
                                    Ok(Reply::Removed) => {
                                        let sel = s.selected_id.clone();
                                        crate::invite::invalidate_idle_tunnels();
                                        s.devices.retain(|d| d.target() != sel);
                                        s.selected_id = s
                                            .devices
                                            .first()
                                            .map(|d| d.target().to_owned())
                                            .unwrap_or_default();
                                        s.sync_draft_from_selected();
                                        s.navigate_back_home();
                                        refresh_devices = true;
                                        toast_msg = Some("已移除设备".to_string());
                                    }
                                    Ok(Reply::Apps { host_id, items }) => {
                                        s.apply_apps_reply(apps_req_target, host_id, items);
                                    }
                                    Ok(Reply::AppFavoriteSaved { device, favorite }) => {
                                        if let Some(entry) =
                                            s.devices.iter_mut().find(|d| d.id == device.id)
                                        {
                                            *entry = device;
                                        }
                                        toast_msg = Some(if favorite {
                                            "已收藏应用".to_string()
                                        } else {
                                            "已取消收藏".to_string()
                                        });
                                    }
                                    Ok(Reply::Displays(displays)) => {
                                        let req_target = s
                                            .displays_request_target
                                            .take()
                                            .or_else(|| s.selected_device().map(|d| d.target().to_owned()));
                                        if let Some(target) = req_target {
                                            s.host_displays.insert(target, displays.clone());
                                        }
                                        s.displays = displays;
                                        s.navigate_to_modal(ModalKind::Displays);
                                    }
                                    Ok(Reply::Woken) => {
                                        toast_msg = Some("已发送网络唤醒魔术包".to_string());
                                    }
                                    Ok(Reply::ClosedRemoteApp) => {
                                        toast_msg = Some("已关闭远端当前应用".to_string());
                                    }
                                    Ok(Reply::Cancelled) => {
                                        toast_msg = Some("已取消操作".to_string());
                                    }
                                    Ok(_) => {}
                                    Err(err) => {
                                        match s.modal {
                                            ModalKind::NewConnection => s.new_addr_error = err,
                                            ModalKind::EditDevice | ModalKind::UnlockCredential => {
                                                s.edit_error = err;
                                            }
                                            _ => {
                                                s.error = err.clone();
                                                toast_msg = Some(err);
                                            }
                                        }
                                    }
                                }
                            }
                            if refresh_devices {
                                spawn_load_devices(state);
                            }
                            if let Some(msg) = toast_msg {
                                announce(state, msg);
                            }
                        }
                        UiEvent::RouteOpFinished { serial, result } => {
                            if state.read().route_op_serial != serial {
                                return;
                            }
                            let mut reload_devices = false;
                            let message = {
                                let mut s = state.write();
                                s.route_op_busy = false;
                                s.route_op_cancel = None;
                                match result {
                                    Ok(RouteOpResult::Activated { routes, fixed }) => {
                                        s.device_routes = routes;
                                        s.device_routes_fixed = fixed;
                                        reload_devices = true;
                                        "已切换默认线路".to_string()
                                    }
                                    Ok(RouteOpResult::Removed { routes }) => {
                                        s.device_routes = routes;
                                        "备用线路已删除".to_string()
                                    }
                                    Ok(RouteOpResult::Added { routes }) => {
                                        s.device_routes = routes;
                                        s.route_add_addr.clear();
                                        s.route_add_label.clear();
                                        "已添加备用线路".to_string()
                                    }
                                    Ok(RouteOpResult::Renamed { routes }) => {
                                        s.device_routes = routes;
                                        s.route_rename_id = None;
                                        s.route_rename_label.clear();
                                        "线路名称已更新".to_string()
                                    }
                                    Ok(RouteOpResult::FixedChanged { fixed }) => {
                                        s.device_routes_fixed = fixed;
                                        "线路模式已更新".to_string()
                                    }
                                    Err(err) => err,
                                }
                            };
                            if reload_devices {
                                spawn_load_devices(state);
                            }
                            announce(state, message);
                        }
                        UiEvent::QrImported(res) => {
                            state.write().qr_import_busy = false;
                            match res {
                                Ok(qr_import::Import::Invitation(addr)) => {
                                    let mut st = state.write();
                                    st.new_invite_input = (*addr).clone();
                                    st.new_addr_input = (*addr).clone();
                                    st.new_conn_tab = NewConnTab::Invite;
                                    st.new_addr_error.clear();
                                    drop(st);
                                    announce(state, "已识别 PiuLink 邀请二维码");
                                }
                                Ok(qr_import::Import::Presentation { authority, address }) => {
                                    spawn_open_url(address.as_str().to_owned());
                                    announce(state, format!("已在浏览器打开 {authority} 演示页"));
                                }
                                Ok(qr_import::Import::Cancelled) => {}
                                Err(err) => {
                                    state.write().new_addr_error = err.to_string();
                                    announce(state, err);
                                }
                            }
                        }
                        UiEvent::LocalHost { gen, poll } => {
                            let mut s = state.write();
                            if gen != s.local_host_gen {
                                return;
                            }
                            if let LocalHostPoll::Ready(summary) | LocalHostPoll::Offline(summary) =
                                poll
                            {
                                if !s.host_port_dirty {
                                    let port = if summary.host_port == 0 {
                                        crate::devices::DEFAULT_PORT
                                    } else {
                                        summary.host_port
                                    };
                                    s.host_port_custom_enabled =
                                        port != crate::devices::DEFAULT_PORT;
                                    s.host_port_input = port.to_string();
                                }
                                let prev_count = s.local_host.authorized_device_count;
                                let approval_cleared =
                                    s.local_host.approval_id.is_some() && summary.approval_id.is_none();
                                let new_approval = summary.approval_id.is_some()
                                    && summary.approval_id != s.local_host.approval_id;
                                let should_reload_devices = !s.auth_devices_loading
                                    && (summary.authorized_device_count != prev_count
                                        || summary.authorized_device_count.is_some_and(|n| n as usize != s.auth_devices.len())
                                        || approval_cleared);
                                s.local_host = summary;
                                if new_approval {
                                    #[cfg(windows)]
                                    crate::tray::show_main_window(false);
                                }
                                drop(s);
                                if should_reload_devices {
                                    spawn_load_authorized_devices(state);
                                }
                            }
                        }
                        UiEvent::LocalInviteUpdated { result, notice } => {
                            let mut s = state.write();
                            s.local_host_busy = false;
                            match result {
                                Ok(summary) => {
                                    let active = summary.enabled || summary.link.is_some();
                                    s.local_host_gen += 1;
                                    s.local_host_gen_atomic
                                        .store(s.local_host_gen, Ordering::Release);
                                    let prev_count = s.local_host.authorized_device_count;
                                    let approval_cleared = s.local_host.approval_id.is_some()
                                        && summary.approval_id.is_none();
                                    let new_approval = summary.approval_id.is_some()
                                        && summary.approval_id != s.local_host.approval_id;
                                    let should_reload_devices = !s.auth_devices_loading
                                        && (summary.authorized_device_count != prev_count
                                            || summary.authorized_device_count.is_some_and(|n| n as usize != s.auth_devices.len())
                                            || approval_cleared);
                                    s.local_host = summary;
                                    s.local_host_prev_enabled = None;
                                    if new_approval {
                                        #[cfg(windows)]
                                        crate::tray::show_main_window(false);
                                    }
                                    s.local_host_error.clear();
                                    drop(s);
                                    if should_reload_devices {
                                        spawn_load_authorized_devices(state);
                                    }
                                    if active
                                        || notice == "已关闭本机邀请链接"
                                        || notice == "已刷新本机临时密码"
                                    {
                                        announce(state, notice);
                                    }
                                }
                                Err(err) => {
                                    let detail = err.clone();
                                    std::thread::spawn(move || settings::record_event_detail("app.error", detail));
                                    let localized = localize_host_error(&err, current_ui_locale(&s));
                                    if let Some(prev_enabled) = s.local_host_prev_enabled.take() {
                                        s.local_host.enabled = prev_enabled;
                                    }
                                    s.local_host_error = localized.clone();
                                    s.public_toggle_rev = s.public_toggle_rev.saturating_add(1);
                                    drop(s);
                                    announce(state, localized);
                                }
                            }
                        }
                        UiEvent::LocalHostSettingsUpdated {
                            kind,
                            result,
                            notice,
                            clear_passwords,
                        } => {
                            let mut s = state.write();
                            s.local_host_busy = false;
                            match result {
                                Ok(summary) => {
                                    let port = if summary.host_port == 0 {
                                        crate::devices::DEFAULT_PORT
                                    } else {
                                        summary.host_port
                                    };
                                    s.local_host_gen += 1;
                                    s.local_host_gen_atomic
                                        .store(s.local_host_gen, Ordering::Release);
                                    let prev_count = s.local_host.authorized_device_count;
                                    let approval_cleared = s.local_host.approval_id.is_some()
                                        && summary.approval_id.is_none();
                                    let new_approval = summary.approval_id.is_some()
                                        && summary.approval_id != s.local_host.approval_id;
                                    let should_reload_devices = !s.auth_devices_loading
                                        && (summary.authorized_device_count != prev_count
                                            || summary.authorized_device_count.is_some_and(|n| n as usize != s.auth_devices.len())
                                            || approval_cleared);
                                    s.local_host = summary;
                                    s.local_host_prev_enabled = None;
                                    if new_approval {
                                        #[cfg(windows)]
                                        crate::tray::show_main_window(false);
                                    }
                                    s.local_host_error.clear();
                                    s.host_pwd_error.clear();
                                    s.host_port_error.clear();
                                    s.host_port_dirty = false;
                                    s.host_port_custom_enabled =
                                        port != crate::devices::DEFAULT_PORT;
                                    s.host_port_input = port.to_string();
                                    if clear_passwords {
                                        clear_host_passwords(&mut s);
                                    }
                                    if matches!(kind, HostUpdateKind::Password)
                                        && s.modal == ModalKind::HostPassword
                                    {
                                        s.navigate_to_modal(ModalKind::Settings);
                                    }
                                    drop(s);
                                    if should_reload_devices {
                                        spawn_load_authorized_devices(state);
                                    }
                                    announce(state, notice);
                                }
                                Err(err) => {
                                    let detail = err.clone();
                                    std::thread::spawn(move || settings::record_event_detail("app.error", detail));
                                    let localized = localize_host_error(&err, current_ui_locale(&s));
                                    match kind {
                                        HostUpdateKind::Password => {
                                            s.host_pwd_error = localized.clone();
                                        }
                                        HostUpdateKind::Public => {
                                            s.public_toggle_rev =
                                                s.public_toggle_rev.saturating_add(1);
                                        }
                                        HostUpdateKind::Port => {
                                            s.host_port_error = localized.clone();
                                            s.revert_host_port_controls();
                                        }
                                        HostUpdateKind::General => {
                                            s.public_toggle_rev =
                                                s.public_toggle_rev.saturating_add(1);
                                        }
                                    }
                                    s.local_host_error = localized.clone();
                                    drop(s);
                                    announce(state, localized);
                                }
                            }
                        }
                        UiEvent::AuthorizedDevicesLoaded { result, notice } => {
                            let mut s = state.write();
                            s.auth_devices_loading = false;
                            match result {
                                Ok(list) => {
                                    s.local_host.authorized_device_count =
                                        Some(u32::try_from(list.len()).unwrap_or(u32::MAX));
                                    s.auth_devices = list;
                                    s.auth_devices_error.clear();
                                    drop(s);
                                    if let Some(msg) = notice {
                                        announce(state, msg);
                                    }
                                }
                                Err(err) => {
                                    let localized = localize_host_error(&err, current_ui_locale(&s));
                                    s.auth_devices_error = localized;
                                }
                            }
                        }
                        UiEvent::HostLanguagesLoaded { result, notice } => match result {
                            Ok(langs) => {
                                state.write().host_languages = langs;
                                if let Some(msg) = notice {
                                    announce(state, msg);
                                }
                            }
                            Err(err) => {
                                let (installed, localized) = {
                                    let mut st = state.write();
                                    let loc = localize_host_error(&err, current_ui_locale(&st));
                                    if st.local_host.installed {
                                        st.local_host_error = loc.clone();
                                    }
                                    (st.local_host.installed, loc)
                                };
                                if installed {
                                    announce(state, localized);
                                }
                            }
                        },
                        UiEvent::FileStatus(request, msg) => {
                            if state.read().is_current_receiver(&request) {
                                announce(state, msg);
                            }
                        }
                        UiEvent::FileProgress {
                            id,
                            progress,
                            detail,
                            status,
                        } => {
                            let mut s = state.write();
                            if let Some(item) = s.transfers.iter_mut().find(|t| t.id == id) {
                                item.progress = progress;
                                item.detail = detail;
                                item.status = status;
                            }
                        }
                        UiEvent::ReceiverStarted {
                            request,
                            device_name,
                            receiver,
                        } => {
                            let mut s = state.write();
                            if s.is_current_receiver(&request) {
                                s.receiver_port = Some(receiver.listener.port());
                                s.receiver = Some(receiver);
                                s.receiver_device = device_name;
                            }
                        }
                        UiEvent::ReceiverError(request, err) => {
                            if !state.read().is_current_receiver(&request) {
                                return;
                            }
                            state.write().stop_receiver();
                            if state.read().modal == ModalKind::Transfer {
                                announce(state, err);
                            }
                        }
                        UiEvent::SshOutput(session, text) => {
                            let mut s = state.write();
                            if session == s.ssh_serial {
                                s.ssh_lines = text.lines().map(str::to_owned).collect();
                            }
                        }
                        UiEvent::SshStatus {
                            session,
                            connected,
                            message,
                            trust_required,
                        } => {
                            let mut s = state.write();
                            if session != s.ssh_serial {
                                return;
                            }
                            s.ssh_connecting = false;
                            s.ssh_connected = connected;
                            s.ssh_status = message;
                            s.ssh_pending_trust = trust_required;
                            if !connected {
                                s.ssh_input_tx = None;
                            }
                        }
                        UiEvent::SshPublicKey(res) => match res {
                            Ok(pub_key) => {
                                if copy_text(&pub_key) {
                                    announce(state, "已复制本机 SSH 公钥");
                                } else {
                                    announce(state, "无法写入剪贴板");
                                }
                            }
                            Err(err) => announce(state, err),
                        },
                        UiEvent::LogsLoaded(gen, res) => {
                            let mut s = state.write();
                            if gen != s.logs_generation {
                                return;
                            }
                            s.logs_loading = false;
                            match res {
                                Ok(txt) if txt.trim().is_empty() => {
                                    s.logs_has_real_content = false;
                                    s.logs_text = "暂无客户端日志。".to_string();
                                }
                                Ok(txt) => {
                                    s.logs_has_real_content = true;
                                    s.logs_text = txt;
                                }
                                Err(err) => {
                                    s.logs_has_real_content = false;
                                    s.logs_text = err;
                                }
                            }
                        }
                        UiEvent::QosProbeFinished(result) => {
                            let mut s = state.write();
                            s.qos_probe_busy = false;
                            s.qos_probe_text = result;
                        }
                        UiEvent::DiagnosticsPreviewReady(description, res) => {
                            let mut s = state.write();
                            s.diag_busy = false;
                            if s.diag_desc != description {
                                return;
                            }
                            match res {
                                Ok(preview) => {
                                    s.diag_preview = preview;
                                    s.diag_confirm_open = true;
                                    s.diag_result.clear();
                                }
                                Err(err) => {
                                    s.diag_confirm_open = false;
                                    s.diag_result = err;
                                }
                            }
                        }
                        UiEvent::DiagnosticsUploaded(res) => {
                            let mut s = state.write();
                            s.diag_busy = false;
                            s.diag_result = match res {
                                Ok(receipt) => format!("诊断摘要已上传，回执编号：{receipt}"),
                                Err(err) => err,
                            };
                        }
                        UiEvent::HostCodecModesLoaded {
                            device_key,
                            codec_modes,
                            gamepad_modes,
                            displays,
                            host_name,
                        } => {
                            let mut should_persist = false;
                            let mut init_configure_job: Option<(
                                String,
                                u64,
                                crate::devices::AutoConfigureUpdate,
                            )> = None;
                            let mut rename_job: Option<(String, String, String)> = None;
                            {
                                let mut s = state.write();
                                if let Some(real_name) = host_name
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|n| !n.is_empty())
                                {
                                    if let Some(entry) = s
                                        .devices
                                        .iter_mut()
                                        .find(|d| d.target() == device_key)
                                    {
                                        let current_name = entry.name.trim().to_owned();
                                        let repair_alias = p2p_card_alias(
                                            entry, &std::env::var("COMPUTERNAME").unwrap_or_default()
                                        ).is_some() && !real_name.eq_ignore_ascii_case(&current_name);
                                        if !entry.custom_name && (repair_alias
                                            || crate::devices::is_placeholder_device_name(&current_name)) {
                                            entry.name = real_name.to_owned();
                                            if let Some(id) = entry.id.clone() {
                                                rename_job = Some((
                                                    id,
                                                    current_name,
                                                    real_name.to_owned(),
                                                ));
                                            }
                                        }
                                    }
                                }
                                if let Some(modes) = gamepad_modes {
                                    s.host_gamepad_modes.insert(device_key.clone(), modes);
                                }
                                let is_selected = s
                                    .selected_device()
                                    .is_some_and(|d| d.target() == device_key);
                                let is_settings_target = s
                                    .settings_target_device()
                                    .is_some_and(|d| d.target() == device_key);
                                if let Some(list) = displays {
                                    s.host_displays.insert(device_key.clone(), list.clone());
                                    let primary_mode = list
                                        .iter()
                                        .find(|d| d.is_primary)
                                        .or_else(|| list.first())
                                        .and_then(|primary| {
                                            let (w, h) = (primary.width?, primary.height?);
                                            (w >= 640 && h >= 360).then(|| {
                                                (format!("{w}x{h}"), primary.device_id.clone())
                                            })
                                        });
                                    if is_selected {
                                        s.displays = list.clone();
                                    }
                                    if let Some((res, disp_id)) = primary_mode {
                                        let needs_init = s
                                            .devices
                                            .iter()
                                            .find(|d| d.target() == device_key)
                                            .is_some_and(|d| d.stream_settings.is_none());
                                        if needs_init {
                                            if is_settings_target {
                                                s.draft_settings.resolution = res.clone();
                                                if s.draft_display.is_none() {
                                                    s.draft_display = Some(disp_id.clone());
                                                }
                                                should_persist = true;
                                            } else if let Some(entry) = s
                                                .devices
                                                .iter_mut()
                                                .find(|d| d.target() == device_key)
                                            {
                                                let mut stgs = crate::devices::load_default_stream_settings();
                                                stgs.resolution = res;
                                                let disp = entry.display_id.clone().or(Some(disp_id));
                                                entry.stream_settings = Some(stgs.clone());
                                                entry.display_id = disp.clone();
                                                if let Some(id) = entry.id.clone() {
                                                    let rev = crate::devices::device_settings_revision(&id);
                                                    init_configure_job = Some((
                                                        id,
                                                        rev,
                                                        crate::devices::AutoConfigureUpdate::Initialize {
                                                            settings: stgs,
                                                            display: disp,
                                                        },
                                                    ));
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Some(modes) = codec_modes {
                                    s.host_codec_modes.insert(device_key.clone(), modes);
                                    let allowed = available_video_codecs(Some(modes));
                                    if is_settings_target {
                                        if !allowed.contains(&s.draft_settings.video_codec.as_str()) {
                                            s.draft_settings.video_codec = "auto".to_string();
                                            should_persist = true;
                                        }
                                    } else if let Some(entry) = s
                                        .devices
                                        .iter_mut()
                                        .find(|d| d.target() == device_key)
                                    {
                                        if let Some(ref mut stgs) = entry.stream_settings {
                                            if !allowed.contains(&stgs.video_codec.as_str()) {
                                                let prev_codec = stgs.video_codec.clone();
                                                stgs.video_codec = "auto".to_string();
                                                if let Some(id) = entry.id.clone() {
                                                    if let Some((
                                                        _,
                                                        _,
                                                        crate::devices::AutoConfigureUpdate::Initialize {
                                                            settings,
                                                            ..
                                                        },
                                                    )) = init_configure_job.as_mut()
                                                    {
                                                        settings.video_codec = "auto".to_string();
                                                    } else {
                                                        let rev = crate::devices::device_settings_revision(&id);
                                                        init_configure_job = Some((
                                                            id,
                                                            rev,
                                                            crate::devices::AutoConfigureUpdate::FallbackVideoCodec {
                                                                expected_codec: prev_codec,
                                                                fallback_codec: "auto".to_string(),
                                                            },
                                                        ));
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if should_persist {
                                persist_draft_settings(state);
                            }
                            if let Some((id, expected_rev, update)) = init_configure_job {
                                std::thread::spawn(move || {
                                    let c = std::sync::atomic::AtomicBool::new(false);
                                    if let Err(err) = crate::devices::auto_configure_device_if_unchanged(
                                        &id,
                                        expected_rev,
                                        update,
                                        &c,
                                    ) {
                                        eprintln!(
                                            "[piulink-client] WARN: background auto-configure failed for {id}: {err}"
                                        );
                                    }
                                });
                            }
                            if let Some((id, expected_old_name, new_name)) = rename_job {
                                std::thread::spawn(move || {
                                    let c = std::sync::atomic::AtomicBool::new(false);
                                    let _ = crate::devices::auto_rename_if_placeholder(
                                        &id,
                                        &expected_old_name,
                                        &new_name,
                                        &c,
                                    );
                                });
                            }
                        }
                        UiEvent::SkillExported(res) => {
                            state.write().skill_export_busy = false;
                            match res {
                                Ok(Some(name)) => {
                                    announce(state, format!("已导出 AI 诊断 Skill 包：{name}"));
                                }
                                Ok(None) => {}
                                Err(err) => announce(state, err),
                            }
                        }
                        UiEvent::TransferFilesPicked { target, paths } => {
                            state.write().file_picker_busy = false;
                            match paths {
                                Ok(list) => start_send_paths(state, target, list),
                                Err(err) => announce(state, err),
                            }
                        }
                        UiEvent::RemoteRootsLoaded {
                            serial,
                            target,
                            result,
                        } => {
                            let first_root = {
                                let mut s = state.write();
                                if s.remote_files_serial != serial {
                                    return;
                                }
                                s.remote_files_loading = false;
                                match result {
                                    Ok(roots) => {
                                        let first = roots.first().map(|r| r.path.clone());
                                        s.remote_files_target = target.clone();
                                        s.remote_files_roots = roots;
                                        s.remote_files_error.clear();
                                        first
                                    }
                                    Err(err) => {
                                        s.remote_files_roots.clear();
                                        s.remote_files_listing = None;
                                        s.remote_files_error = err;
                                        None
                                    }
                                }
                            };
                            if let Some(path) = first_root {
                                spawn_load_remote_dir(state, target, path);
                            }
                        }
                        UiEvent::RemoteDirLoaded {
                            serial,
                            target,
                            result,
                        } => {
                            let mut s = state.write();
                            if s.remote_files_serial != serial {
                                return;
                            }
                            s.remote_files_loading = false;
                            match result {
                                Ok(listing) => {
                                    s.remote_files_target = target;
                                    s.remote_files_listing = Some(listing);
                                    s.remote_files_error.clear();
                                }
                                Err(err) => {
                                    s.remote_files_error = err;
                                }
                            }
                        }
                        UiEvent::AnnouncementsLoaded(items) => {
                            let mut s = state.write();
                            let dismissed = s.dismissed_announcement_ids.clone();
                            s.announcements = items
                                .into_iter()
                                .filter(|it| !dismissed.contains(&it.id))
                                .collect();
                        }
                        UiEvent::BackgroundUpdateChecked(rel) => {
                            let mut s = state.write();
                            // Never clobber an in-flight manual check/download or an already verified update package.
                            if s.update_busy || s.prepared_update.is_some() {
                                return;
                            }
                            s.update_status = format!(
                                "发现新版本 {}（{:.1} MB）",
                                rel.version,
                                rel.bytes as f64 / 1_048_576.0
                            );
                            s.update_release = Some(rel);
                        }
                        UiEvent::UpdateChecked(res) => {
                            let mut s = state.write();
                            s.update_busy = false;
                            s.prepared_update = None;
                            match res {
                                Ok(Some(rel)) => {
                                    s.update_status_is_error = false;
                                    s.update_status = format!(
                                        "发现新版本 {}（{:.1} MB）",
                                        rel.version,
                                        rel.bytes as f64 / 1_048_576.0
                                    );
                                    s.update_release = Some(rel);
                                }
                                Ok(None) => {
                                    s.update_status_is_error = false;
                                    s.update_release = None;
                                    s.update_status = "当前已是最新版本。".to_string();
                                }
                                Err(err) => {
                                    s.update_status_is_error = true;
                                    s.update_status = err;
                                }
                            }
                        }
                        UiEvent::UpdateOpened(result) => {
                            let should_exit = result.is_ok();
                            {
                                let mut s = state.write();
                                s.update_busy = false;
                                s.update_status_is_error = result.is_err();
                                s.update_status = match result {
                                    Ok(()) => "已打开安装程序，客户端将自动退出以完成升级…".into(),
                                    Err(err) => {
                                        s.prepared_update = None;
                                        err
                                    }
                                };
                            }
                            if should_exit {
                                #[cfg(windows)]
                                crate::tray::stop();
                                let mut s = state.write();
                                s.cancel_active_work();
                                s.stop_receiver();
                                s.disconnect_ssh();
                                drop(s);
                                dioxus::desktop::window().close();
                            }
                        }
                        UiEvent::UpdatePrepared(res) => {
                            let mut s = state.write();
                            s.update_busy = false;
                            match res {
                                Ok((msg, path)) => {
                                    s.update_status_is_error = false;
                                    s.update_status = msg;
                                    s.prepared_update = Some(path);
                                }
                                Err(err) => {
                                    s.update_status_is_error = true;
                                    s.update_status = err;
                                    s.prepared_update = None;
                                }
                            }
                        }
                        UiEvent::AiBackendsProbed(report) => {
                            let mut s = state.write();
                            s.ai_probing = false;
                            s.ai_cc_switch_detected = report.cc_switch_detected;
                            s.ai_backends = report.backends;
                            if s.ai_selected_backend_id.is_empty()
                                || !s.ai_backends.iter().any(|b| b.id == s.ai_selected_backend_id)
                            {
                                s.ai_selected_backend_id = s
                                    .ai_backends
                                    .first()
                                    .map(|b| b.id.clone())
                                    .unwrap_or_default();
                            }
                        }
                        UiEvent::AiTurnFinished { serial, result } => {
                            let mut s = state.write();
                            if s.ai_serial != serial {
                                return;
                            }
                            s.ai_busy = false;
                            let id = s.ai_next_msg_id;
                            s.ai_next_msg_id = s.ai_next_msg_id.saturating_add(1);
                            match result {
                                Ok(resp) => {
                                    s.ai_quick_replies = resp.quick_replies;
                                    s.ai_messages.push(crate::ai_assist::AssistMessage {
                                        id,
                                        role: crate::ai_assist::AssistRole::Assistant,
                                        text: resp.reply,
                                        command: resp.command,
                                        command_state: crate::ai_assist::CommandCardState::Pending,
                                        needs_human: resp.needs_human,
                                    });
                                }
                                Err(err) => {
                                    s.ai_messages.push(crate::ai_assist::AssistMessage {
                                        id,
                                        role: crate::ai_assist::AssistRole::Assistant,
                                        text: format!("排障调用失败：{err}"),
                                        command: None,
                                        command_state: crate::ai_assist::CommandCardState::Pending,
                                        needs_human: true,
                                    });
                                }
                            }
                        }
                        UiEvent::AiCommandExecuted { msg_id, cmd, result } => {
                            if !state.read().ai_messages.iter().any(|m| {
                                m.id == msg_id && m.command_state == crate::ai_assist::CommandCardState::Running
                            }) {
                                return;
                            }
                            let should_continue = {
                                let mut s = state.write();
                                if let Some(m) = s.ai_messages.iter_mut().find(|m| m.id == msg_id) {
                                    m.command_state = crate::ai_assist::CommandCardState::Executed;
                                }
                                let out_id = s.ai_next_msg_id;
                                s.ai_next_msg_id = s.ai_next_msg_id.saturating_add(1);
                                match result {
                                    Ok(exec) => {
                                        s.ai_messages.push(crate::ai_assist::AssistMessage {
                                            id: out_id,
                                            role: crate::ai_assist::AssistRole::CommandOutput,
                                            text: format!(
                                                "$ {cmd}\n[exit={}{}]\n{}",
                                                exec.exit_code,
                                                if exec.timed_out { ", timeout" } else { "" },
                                                exec.sanitized_output
                                            ),
                                            command: None,
                                            command_state: crate::ai_assist::CommandCardState::Executed,
                                            needs_human: false,
                                        });
                                        true
                                    }
                                    Err(err) => {
                                        s.ai_messages.push(crate::ai_assist::AssistMessage {
                                            id: out_id,
                                            role: crate::ai_assist::AssistRole::CommandOutput,
                                            text: format!("$ {cmd}\n[执行错误] {err}"),
                                            command: None,
                                            command_state: crate::ai_assist::CommandCardState::Executed,
                                            needs_human: false,
                                        });
                                        false
                                    }
                                }
                            };
                            if should_continue {
                                spawn_continue_ai_after_command(state);
                            }
                        }
                    }
}
