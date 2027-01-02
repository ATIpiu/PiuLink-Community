use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dioxus::prelude::*;
use zeroize::{Zeroize, Zeroizing};
use uuid::Uuid;
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;

use crate::commands::{
    Action, Application, Backend, Display, Reply, StreamSettings,
};
use crate::native_files::FileSession;
use crate::settings::{self};
use crate::stream::{ReconfigureControl, RecoveryPeer};
use crate::window::files;

use super::state::*;
use super::types::*;
use super::window::*;

pub(super) fn clear_host_passwords(s: &mut MatteUiState) {
    s.host_new_pwd_input.zeroize();
    s.host_pwd_confirm_disconnect = false;
    s.host_action_pwd_input.zeroize();
    s.trust_pwd_target_fp = None;
    s.edit_unlock_input.zeroize();
    if let Some(p) = s.pending_prompt.as_mut() {
        p.password_input.zeroize();
    }
}

pub(super) fn effective_host_action_password(s: &MatteUiState) -> Zeroizing<String> {
    Zeroizing::new(s.host_action_pwd_input.clone())
}

pub(super) fn open_diagnostics_upload(mut state: Signal<MatteUiState>, prefill_error: String) {
    let (desc, exe, tx) = {
        let mut st = state.write();
        st.set_settings_scope(SettingsScope::Client);
        st.set_settings_tab(SettingsTab::Diagnostics);
        st.diag_confirm_open = false;
        st.diag_result.clear();
        if st.diag_desc.trim().is_empty() && !prefill_error.trim().is_empty() {
            st.diag_desc = prefill_error.chars().take(180).collect();
        }
        st.navigate_to_modal(ModalKind::Settings);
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
}

pub(super) fn announce(mut state: Signal<MatteUiState>, msg: impl Into<String>) {
    let msg = msg.into();
    let serial = {
        let mut s = state.write();
        s.toast_serial += 1;
        s.toast = msg;
        s.toast_visible = true;
        s.toast_serial
    };
    spawn(async move {
        tokio::time::sleep(Duration::from_millis(3200)).await;
        let mut s = state.write();
        if s.toast_serial == serial {
            s.toast_visible = false;
            s.toast.clear();
        }
    });
}

pub(super) fn copy_text(text: &str) -> bool {
    let hwnd = current_hwnd();
    unsafe { crate::clipboard::write_local_text(hwnd, text) }
}

pub(super) fn read_clipboard_text() -> Option<String> {
    let hwnd = current_hwnd();
    unsafe { crate::clipboard::read_text(hwnd) }
}

pub(super) fn trigger_export_skill(mut state: Signal<MatteUiState>) {
    let tx = {
        let mut st = state.write();
        if st.skill_export_busy {
            return;
        }
        st.skill_export_busy = true;
        st.tx.clone()
    };
    std::thread::spawn(move || {
        let outcome = match unsafe { settings::pick_skill_save_path(std::ptr::null_mut()) } {
            Ok(Some(path)) => settings::export_skill_zip(&path).map(|()| {
                Some(
                    path.file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("piulink-diagnose-skill.zip")
                        .to_string(),
                )
            }),
            Ok(None) => Ok(None),
            Err(err) => Err(err),
        };
        let _ = tx.send(UiEvent::SkillExported(outcome));
    });
}

pub(super) fn spawn_load_devices(state: Signal<MatteUiState>) {
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let res = Backend::call(Action::LoadDevices, &cancel, |_, _| {}).map(|reply| match reply {
            Reply::Devices(devices) => devices,
            _ => Vec::new(),
        });
        let _ = tx.send(UiEvent::DevicesLoaded(res));
    });
}

pub(super) fn spawn_background_receiver(mut state: Signal<MatteUiState>, target: String, device_name: String) {
    let tx = state.read().tx.clone();
    let cancel = state.write().begin_receiver(&device_name);
    std::thread::spawn(move || {
        let result = (|| -> Result<ActiveFileReceiver, String> {
            let inbox = files::inbox()?;
            let resolved = crate::devices::routes::resolve_for_stream(&target, &cancel)?;
            let route = resolved.tunnel;
            let tunnel = route.as_ref().and_then(crate::invite::Route::file_route);
            let session = match resolved.paired_peer {
                Some(host) => FileSession::from_paired(host, tunnel)?,
                None => FileSession::open(&resolved.address, tunnel, &cancel)?,
            };
            let saved_tx = tx.clone();
            let saved_request = Arc::clone(&cancel);
            let err_tx = tx.clone();
            let err_request = Arc::clone(&cancel);
            let listener = session.start_receiver_with_events(
                &inbox,
                &cancel,
                move |path| {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let kind = if path.is_dir() { "文件夹" } else { "文件" };
                    let _ = saved_tx.send(UiEvent::FileStatus(
                        Arc::clone(&saved_request),
                        format!("已接收{kind}: {name}"),
                    ));
                },
                move |err| {
                    let _ = err_tx.send(UiEvent::FileStatus(Arc::clone(&err_request), err));
                },
            )?;
            Ok(ActiveFileReceiver {
                listener,
                route,
                target,
            })
        })();
        if cancel.load(Ordering::Acquire) {
            return;
        }
        match result {
            Ok(receiver) => {
                let _ = tx.send(UiEvent::ReceiverStarted {
                    request: cancel,
                    device_name,
                    receiver,
                });
            }
            Err(err) => {
                let _ = tx.send(UiEvent::ReceiverError(cancel, err));
            }
        }
    });
}

pub(super) fn available_video_codecs(codec_modes: Option<u32>) -> Vec<&'static str> {
    let mut codecs = vec!["auto", "H.264"];
    if codec_modes.is_none_or(|modes| modes & 0x0100 != 0) {
        codecs.push("HEVC");
    }
    if codec_modes.is_none_or(|modes| modes & 0x010000 != 0) {
        codecs.push("AV1");
    }
    codecs
}

pub(super) fn spawn_probe_host_codecs(state: Signal<MatteUiState>) {
    let (device_key, address) = {
        let st = state.read();
        let Some(dev) = st.settings_target_device() else {
            return;
        };
        (dev.target().to_string(), dev.address.clone())
    };
    spawn_probe_host_codecs_for(state, device_key, address);
}

pub(super) fn spawn_probe_host_codecs_for(
    state: Signal<MatteUiState>,
    device_key: String,
    address: String,
) {
    let tx = state.read().tx.clone();
    if address.trim().is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let route = crate::devices::routes::resolve_for_stream(&device_key, &cancel).ok();
        // A recycled loopback port can now belong to the local host.
        let route = route.filter(|r| {
            r.paired_peer.is_some() || r.tunnel.is_some() || !loopback_probe(&r.address)
        });
        let mut probed_displays: Option<Vec<Display>> = None;
        let mut probed_name: Option<String> = None;
        let gamepad_modes = route.as_ref().and_then(|route| {
            let discovered;
            let peer = if let Some(peer) = &route.paired_peer { peer } else {
                discovered = crate::native_session::PairedHost::discover_expected_cancellable(
                    &route.address, route.expected_host, Some(&cancel), "主机身份已变化。",
                ).ok()?;
                &discovered
            };
            if let Some(h) = peer
                .advertisement()
                .hostname
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
            {
                probed_name = Some(h.to_owned());
            }
            let forwarded = route
                .tunnel
                .as_ref()
                .and_then(crate::invite::Route::forwarded_companion_port);
            if let Ok(list) = crate::native_session::displays_from_peer(peer, forwarded, Some(&cancel)) {
                probed_displays = Some(list.into_iter().map(Display::from).collect());
            }
            crate::stream::launch::gamepad_modes(peer, &cancel).ok()
        });
        // Only the verified peer above may rename a profile. An unpaired
        // codec query can reach a different computer at a recycled address.
        let codec_probe = |addr: &str| {
            if loopback_probe(addr) {
                return None;
            }
            crate::native_session::stream_advertisement_cancellable(addr, Some(&cancel))
                .ok().map(|adv| adv.server_codec_modes)
        };
        let codec_modes = route.as_ref().and_then(|route| {
            route.paired_peer.as_ref()
                .map(|peer| peer.advertisement().server_codec_modes)
                .or_else(|| codec_probe(&route.address))
        }).or_else(|| codec_probe(&address)).flatten();
        let _ = tx.send(UiEvent::HostCodecModesLoaded {
            device_key,
            codec_modes,
            gamepad_modes,
            displays: probed_displays,
            host_name: probed_name,
        });
    });
}

pub(super) fn local_machine_display_name() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "本机".to_string())
}

// An older build could learn the local hostname through a stopped P2P
// listener. Disambiguate these cards without touching paired identities,
// the user’s custom labels or the underlying route history.
pub(super) fn p2p_card_alias(device: &crate::commands::Device, local: &str) -> Option<String> {
    if device.custom_name
        || local.trim().is_empty()
        || !device.name.trim().eq_ignore_ascii_case(local.trim())
        || !crate::devices::routes::is_p2p_loopback_address(&device.address)
    {
        return None;
    }
    let id = uuid::Uuid::parse_str(device.id.as_deref()?).ok()?;
    Some(format!("P2P 设备 · {:06X}", id.as_u128() & 0xff_ffff))
}

pub(super) fn is_local_machine_device(device: &crate::commands::Device) -> bool {
    let addr = device.address.trim();
    if !addr.is_empty() && crate::devices::matches_self_host_address(addr) {
        return true;
    }
    if let Ok(local_name) = std::env::var("COMPUTERNAME") {
        let local_name = local_name.trim();
        if !local_name.is_empty()
            && device.name.trim().eq_ignore_ascii_case(local_name)
            && (addr.is_empty() || crate::devices::matches_self_host_address(addr))
        {
            return true;
        }
    }
    false
}

pub(super) fn loopback_probe(address: &str) -> bool {
    use std::net::{IpAddr, SocketAddr};
    let raw = address.trim();
    let host = raw.split(':').next().unwrap_or_default().trim_end_matches('.');
    host.eq_ignore_ascii_case("localhost")
        || raw.parse::<SocketAddr>().map(|s| s.ip())
            .or_else(|_| raw.trim_matches(['[', ']']).parse::<IpAddr>())
            .is_ok_and(|ip| ip.to_canonical().is_loopback() || ip.is_unspecified())
}

pub(super) fn spawn_probe_devices_reachability(
    state: Signal<MatteUiState>,
    targets: Vec<(String, String)>,
) {
    if targets.is_empty() {
        return;
    }
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        for (target, address) in targets {
            let trimmed = address.trim();
            if trimmed.is_empty() || trimmed.contains("://") {
                continue;
            }
            let tx_item = tx.clone();
            let addr_owned = trimmed.to_owned();
            std::thread::spawn(move || {
                // Loopback addresses (127.0.0.0/8) would otherwise connect to the local
                // Host bound on 0.0.0.0:48989 and falsely report a remote card online.
                let online = if loopback_probe(&addr_owned) {
                    crate::invite::live_loopback(&addr_owned)
                } else {
                    crate::native_session::probe_port(&addr_owned, Duration::from_millis(800))
                        .is_ok()
                };
                let _ = tx_item.send(UiEvent::DeviceReachability { target, online });
            });
        }
    });
}

pub(super) fn persist_draft_settings(mut state: Signal<MatteUiState>) -> bool {
    let (dev_id, stgs, disp, prev_entry) = {
        let mut st = state.write();
        let stgs = st.draft_settings.clone();
        let disp = st.draft_display.clone();
        let id = st.settings_target_device().and_then(|d| d.id.clone());
        let prev_entry = id.as_deref().and_then(|target_id| {
            st.devices
                .iter()
                .find(|d| d.id.as_deref() == Some(target_id))
                .map(|d| (d.stream_settings.clone(), d.display_id.clone()))
        });
        st.draft_dirty = true;
        (id, stgs, disp, prev_entry)
    };
    if let Err(err) = crate::devices::validate_settings(&stgs) {
        announce(state, err);
        return false;
    }
    let Some(dev_id) = dev_id else {
        let mut defaults = stgs;
        defaults.extras.host_gamepad.clear();
        defaults.extras.microphone_backend.clear();
        return match crate::devices::save_default_stream_settings(&defaults) {
            Ok(()) => {
                state.write().draft_dirty = false;
                true
            }
            Err(err) => {
                announce(state, err);
                false
            }
        };
    };
    // Optimistically reflect validated settings, then roll back if persistence fails.
    {
        let mut st = state.write();
        if let Some(entry) = st
            .devices
            .iter_mut()
            .find(|d| d.id.as_deref() == Some(dev_id.as_str()))
        {
            entry.stream_settings = Some(stgs.clone());
            entry.display_id = disp.clone();
        }
    }
    let cancel = AtomicBool::new(false);
    match crate::devices::handle(Action::Configure(dev_id.clone(), stgs, disp), &cancel) {
        Ok(Reply::Configured(device)) => {
            let mut st = state.write();
            if let Some(entry) = st.devices.iter_mut().find(|d| d.id == device.id) {
                *entry = device;
            }
            st.draft_dirty = false;
            true
        }
        Ok(_) => false,
        Err(err) => {
            if let Some((prev_settings, prev_display)) = prev_entry {
                let mut st = state.write();
                if let Some(entry) = st
                    .devices
                    .iter_mut()
                    .find(|d| d.id.as_deref() == Some(dev_id.as_str()))
                {
                    entry.stream_settings = prev_settings;
                    entry.display_id = prev_display;
                }
            }
            announce(state, err);
            false
        }
    }
}

pub(super) fn apply_active_stream_reconfigure(mut state: Signal<MatteUiState>) {
    let Some((target, settings, display, cancel)) = state.write().begin_reconfigure_save() else {
        return;
    };
    announce(state, "正在保存连接设置…");
    let tx = state.read().tx.clone();
    std::thread::spawn(move || {
        let result = crate::devices::handle(Action::Configure(target, settings, display), &cancel);
        let _ = tx.send(UiEvent::ReconfigureSaved(result));
    });
}

pub(super) fn start_stream(
    state: Signal<MatteUiState>,
    target: String,
    app: String,
    app_id: Option<u32>,
    route_id: Option<Uuid>,
) {
    start_stream_inner(state, target, app, app_id, route_id, None, None, None, None);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn start_stream_inner(
    mut state: Signal<MatteUiState>,
    target: String,
    app: String,
    app_id: Option<u32>,
    route_id: Option<Uuid>,
    privacy_override: Option<bool>,
    settings_override: Option<StreamSettings>,
    display_override: Option<Option<String>>,
    reconfigure_from: Option<RecoveryPeer>,
) {
    let mut s = state.write();
    s.live_streams.retain(|entry| entry.running.load(Ordering::Acquire));
    if s.busy {
        return;
    }
    if s.is_target_streaming(&target) {
        s.error = "此设备正在串流，请先结束当前会话再连接。".into();
        return;
    }
    let dev = s.devices.iter().find(|d| d.target() == target).cloned();
    let has_settings_override = settings_override.is_some();
    let had_saved_settings = dev
        .as_ref()
        .and_then(|d| d.stream_settings.as_ref())
        .is_some_and(|stgs| !stgs.display_uninitialized);
    let mut settings = settings_override.unwrap_or_else(|| {
        dev.as_ref()
            .and_then(|d| d.stream_settings.clone())
            .unwrap_or_else(crate::devices::load_default_stream_settings)
    });
    let mut display = display_override.unwrap_or_else(|| dev.as_ref().and_then(|d| d.display_id.clone()));
    if !has_settings_override && !had_saved_settings {
        // Never carry a stale resolution/fps from global default-stream-settings.json
        // onto a brand-new host; adopt the remote host's primary display instead.
        settings.resolution = "1920x1080".into();
        settings.frames_per_second = 60;
        if let Some(primary) = s.host_displays.get(&target).and_then(|list| {
            list.iter()
                .find(|d| display.as_deref() == Some(d.device_id.as_str()))
                .or_else(|| list.iter().find(|d| d.is_primary))
                .or_else(|| list.first())
        }) {
            if let (Some(w), Some(h)) = (primary.width, primary.height) {
                if w >= 640 && h >= 360 {
                    settings.resolution = format!("{w}x{h}");
                    if display.is_none() {
                        display = Some(primary.device_id.clone());
                    }
                    if s.selected_id == target {
                        s.draft_settings.resolution = settings.resolution.clone();
                        s.draft_display = display.clone();
                    }
                }
            }
        }
    }
    if settings.resolution.eq_ignore_ascii_case("match_client") {
        let (cw, ch) = unsafe {
            (
                windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                    windows_sys::Win32::UI::WindowsAndMessaging::SM_CXSCREEN,
                ),
                windows_sys::Win32::UI::WindowsAndMessaging::GetSystemMetrics(
                    windows_sys::Win32::UI::WindowsAndMessaging::SM_CYSCREEN,
                ),
            )
        };
        if cw >= 320 && ch >= 240 {
            let even_w = (cw as u32).clamp(320, 8192) & !1;
            let even_h = (ch as u32).clamp(240, 8192) & !1;
            settings.resolution = format!("{even_w}x{even_h}");
        } else {
            settings.resolution = "1920x1080".into();
        }
    }
    let saved_device_id = dev.as_ref().and_then(|d| d.id.clone());
    let saved_profile_uuid = saved_device_id
        .as_deref()
        .and_then(|id| id.parse::<Uuid>().ok());
    if !has_settings_override {
        if let Some(profile_id) = saved_profile_uuid {
            if let Some(mode) = crate::devices::sync_player_key_mode(profile_id) {
                settings.extras.capture_system_keys = mode.clone();
                if s.selected_id == target && !s.draft_dirty {
                    s.draft_settings.extras.capture_system_keys = mode.clone();
                }
                if let Some(entry) = s.devices.iter_mut().find(|d| d.target() == target) {
                    if let Some(ref mut stgs) = entry.stream_settings {
                        stgs.extras.capture_system_keys = mode;
                    }
                }
            }
            if let Some(player_mode) = crate::devices::sync_player_display_mode(profile_id) {
                settings.display_mode = player_mode.clone();
                if s.selected_id == target {
                    s.draft_settings.display_mode = player_mode.clone();
                }
                if let Some(entry) = s.devices.iter_mut().find(|d| d.target() == target) {
                    if let Some(ref mut stgs) = entry.stream_settings {
                        stgs.display_mode = player_mode;
                    }
                }
            }
            if let Some(hud_mode) = crate::devices::sync_player_hud_mode(profile_id) {
                settings.extras.set_hud_mode(&hud_mode);
                if s.selected_id == target {
                    s.draft_settings.extras.set_hud_mode(&hud_mode);
                }
                if let Some(entry) = s.devices.iter_mut().find(|d| d.target() == target) {
                    if let Some(ref mut stgs) = entry.stream_settings {
                        stgs.extras.set_hud_mode(&hud_mode);
                    }
                }
            }
        }
    }
    // A probe describes this session only. Keep inherited profiles unset until an explicit override.
    if let Some(ref id) = saved_device_id {
        if let Some(entry) = s.devices.iter_mut().find(|d| d.id.as_deref() == Some(id.as_str())) {
            if has_settings_override {
                entry.stream_settings = Some(settings.clone());
                entry.display_id = display.clone();
                let persist_id = id.clone();
                let persist_stgs = settings.clone();
                let persist_disp = display.clone();
                std::thread::spawn(move || {
                    let c = AtomicBool::new(false);
                    let _ = crate::devices::handle(
                        Action::Configure(persist_id, persist_stgs, persist_disp),
                        &c,
                    );
                });
            }
        }
    }
    let privacy = privacy_override
        .unwrap_or_else(|| s.privacy_target.as_deref() == Some(target.as_str()));
    let cancel = Arc::new(AtomicBool::new(false));
    let reconfigure = Arc::new(ReconfigureControl::default());
    let stream_running = Arc::new(AtomicBool::new(true));
    let is_reconfigure = reconfigure_from.is_some();
    let dest = ActiveStreamTarget {
        target: target.clone(),
        app: Application {
            id: app_id,
            name: app.clone(),
        },
        privacy,
        route_id,
    };
    s.active_cancel = Some(cancel.clone());
    s.active_reconfigure = Some(reconfigure.clone());
    s.active_stream = Some(stream_running.clone());
    s.active_stream_dest = Some(dest.clone());
    s.pending_reconfigure = None;
    s.busy = true;
    s.connecting = true;
    s.connect_serial = s.connect_serial.wrapping_add(1);
    let serial = s.connect_serial;
    s.live_streams.push(ConcurrentStream {
        serial,
        dest,
        running: stream_running.clone(),
        cancel: cancel.clone(),
        reconfigure: reconfigure.clone(),
    });
    s.progress = 0.16;
    s.connection_text = if is_reconfigure {
        "正在用新设置重新连接…".to_string()
    } else {
        "正在查找可用连接线路…".to_string()
    };
    s.error.clear();
    s.modal = ModalKind::None;
    s.menu_open = false;

    let initial_password: Option<Zeroizing<String>> = {
        let hero_matches = s
            .hero_pending_target
            .as_deref()
            .is_none_or(|t| t.eq_ignore_ascii_case(&target));
        if hero_matches && s.hero_pending_password.is_some() {
            s.hero_pending_target = None;
            let pwd = s.hero_pending_password.take().unwrap();
            if s.hero_remember_password && !pwd.trim().is_empty() {
                s.pending_remember_password = Some((
                    target.clone(),
                    Zeroizing::new(pwd.trim().to_string()),
                ));
            }
            Some(pwd)
        } else {
            crate::devices::password_store::PasswordStore::local()
                .ok()
                .and_then(|store| {
                    store.load(&target)
                })
        }
    };
    let tx = s.tx.clone();
    std::thread::spawn(move || {
        struct StreamGuard(Arc<AtomicBool>);
        impl Drop for StreamGuard {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _guard = StreamGuard(stream_running);
        let prompt_tx = tx.clone();
        let status_tx = tx.clone();
        let activity_tx = tx.clone();
        let sync_target = target.clone();
        let result = Backend::call_with_status(
            Action::Stream {
                target,
                app,
                app_id,
                route_id,
                display,
                settings,
                privacy,
                initial_password,
                reconfigure_from,
                reconfigure,
            },
            &cancel,
            move |prompt, answer| {
                let _ = prompt_tx.send(UiEvent::Prompt(serial, prompt, answer));
            },
            move |msg| {
                let _ = status_tx.send(UiEvent::Status(serial, msg));
            },
            move |device| {
                let _ = activity_tx.send(UiEvent::Activity(device));
            },
        );
        if !matches!(result, Ok(Reply::StreamReadyToReconfigure(_))) {
            if let Some(profile_id) = saved_profile_uuid {
                let display_mode = crate::devices::sync_player_display_mode(profile_id);
                let hud_mode = crate::devices::sync_player_hud_mode(profile_id);
                let key_mode = crate::devices::sync_player_key_mode(profile_id);
                if display_mode.is_some() || hud_mode.is_some() || key_mode.is_some() {
                    let _ = tx.send(UiEvent::PlayerPrefsSynced {
                        target: sync_target,
                        device_id: profile_id.to_string(),
                        key_mode,
                        display_mode,
                        hud_mode,
                    });
                }
            } else {
                // No saved profile: the player persists HUD changes into
                // default-stream-settings.json, so reload only the targeted unsaved/discovered
                // device's draft without replacing the device list or clobbering dirty drafts.
                let _ = tx.send(UiEvent::RefreshSelectedDraft {
                    target: sync_target,
                });
            }
        }
        match &result {
            Err(err) => settings::record_event_detail("app.error", err),
            Ok(_) => settings::record_event("app.event"),
        }
        let _ = tx.send(UiEvent::StreamFinished { serial, result });
    });
}

pub(super) fn spawn_action(mut state: Signal<MatteUiState>, action: Action, status_msg: &str) {
    let (tx, cancel, serial) = {
        let mut s = state.write();
        if s.busy {
            return;
        }
        if matches!(&action, Action::Remove(_) | Action::Edit(..) | Action::Save(..)) {
            s.stop_receiver();
        }
        let apps_target = match &action {
            Action::Apps(target) => Some(target.clone()),
            _ => None,
        };
        let displays_target = match &action {
            Action::Displays(target) => Some(target.clone()),
            _ => None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        s.active_cancel = Some(cancel.clone());
        s.clear_hero_connect_state();
        s.busy = true;
        s.apps_loading = apps_target.is_some();
        s.apps_request_target = apps_target;
        s.displays_loading = displays_target.is_some();
        s.displays_request_target = displays_target;
        s.error.clear();
        s.connection_text = status_msg.to_string();
        s.connect_serial = s.connect_serial.wrapping_add(1);
        (s.tx.clone(), cancel, s.connect_serial)
    };
    std::thread::spawn(move || {
        let prompt_tx = tx.clone();
        let res = Backend::call(action, &cancel, move |prompt, answer| {
            let _ = prompt_tx.send(UiEvent::Prompt(serial, prompt, answer));
        });
        let _ = tx.send(UiEvent::ActionFinished(serial, res));
    });
}

pub(super) fn spawn_connect_by_remote_code(
    mut state: Signal<MatteUiState>,
    raw_input: String,
    password_input: String,
) {
    let trimmed = raw_input.trim().to_string();
    if trimmed.is_empty() {
        let mut s = state.write();
        s.error = "请输入对方 9 位远控码、邀请链接或局域网 IP".to_string();
        return;
    }
    let normalized_code = piulink_tunnel::mobile_compat::normalize_remote_code(&trimmed);
    let (tx, cancel, serial, rendezvous_servers) = {
        let mut s = state.write();
        if s.busy {
            return;
        }
        s.hero_history_open = false;
        let (hist_target, hist_kind, hist_label) = if let Some(ref code) = normalized_code {
            (
                code.clone(),
                "remote_code".to_string(),
                format!("远程设备 {}", piulink_tunnel::mobile_compat::format_remote_code(code)),
            )
        } else if trimmed.contains("/piulink/join#")
            || trimmed.starts_with("http://")
            || trimmed.starts_with("https://")
        {
            (trimmed.clone(), "invite".to_string(), "PiuLink 邀请连接".to_string())
        } else {
            (trimmed.clone(), "direct".to_string(), trimmed.clone())
        };
        record_remote_code_history_in_state(&mut s, hist_target, hist_kind, hist_label);
        let cancel = Arc::new(AtomicBool::new(false));
        s.active_cancel = Some(cancel.clone());
        s.busy = true;
        s.connecting = true;
        s.progress = 0.22;
        s.error.clear();
        s.hero_auto_connect_after_save = true;
        s.hero_pending_target = None;
        let pw_trimmed = password_input.trim();
        s.hero_pending_password = if pw_trimmed.is_empty() {
            None
        } else {
            Some(Zeroizing::new(pw_trimmed.to_string()))
        };
        s.connection_text = if normalized_code.is_some() {
            "正在查询 9 位远控码并连接主机…".to_string()
        } else {
            "正在连接远程主机…".to_string()
        };
        s.connect_serial = s.connect_serial.wrapping_add(1);
        let servers = crate::devices::load_rendezvous_servers();
        (s.tx.clone(), cancel, s.connect_serial, servers)
    };
    std::thread::spawn(move || {
        let res = if let Some(code) = normalized_code {
            match piulink_tunnel::mobile_compat::resolve_remote_code(&rendezvous_servers, &code) {
                Ok(resolved) => {
                    if cancel.load(Ordering::Acquire) {
                        Ok(Reply::Cancelled)
                    } else {
                        let label = format!(
                            "远程设备 {}",
                            piulink_tunnel::mobile_compat::format_remote_code(&code)
                        );
                        let prompt_tx = tx.clone();
                        Backend::call(
                            Action::Save(label, resolved.invite_url),
                            &cancel,
                            move |prompt, answer| {
                                let _ = prompt_tx.send(UiEvent::Prompt(serial, prompt, answer));
                            },
                        )
                    }
                }
                Err(err) => Err(err),
            }
        } else {
            let label = "远程设备".to_string();
            let prompt_tx = tx.clone();
            Backend::call(
                Action::Save(label, trimmed),
                &cancel,
                move |prompt, answer| {
                    let _ = prompt_tx.send(UiEvent::Prompt(serial, prompt, answer));
                },
            )
        };
        let _ = tx.send(UiEvent::ActionFinished(serial, res));
    });
}

pub(super) fn spawn_save_remote_code(
    mut state: Signal<MatteUiState>,
    name_input: String,
    code: String,
) {
    let (tx, cancel, serial, rendezvous_servers) = {
        let mut s = state.write();
        if s.busy {
            return;
        }
        s.hero_history_open = false;
        s.stop_receiver();
        let hist_label = if name_input.trim().is_empty() {
            format!("远程设备 {}", piulink_tunnel::mobile_compat::format_remote_code(&code))
        } else {
            name_input.trim().to_string()
        };
        record_remote_code_history_in_state(&mut s, code.clone(), "remote_code".to_string(), hist_label);
        let cancel = Arc::new(AtomicBool::new(false));
        s.active_cancel = Some(cancel.clone());
        s.clear_hero_connect_state();
        s.busy = true;
        s.error.clear();
        s.new_addr_error.clear();
        s.connection_text = "正在查询远控码并连接主机…".to_string();
        s.connect_serial = s.connect_serial.wrapping_add(1);
        let servers = crate::devices::load_rendezvous_servers();
        (s.tx.clone(), cancel, s.connect_serial, servers)
    };
    std::thread::spawn(move || {
        let res = match piulink_tunnel::mobile_compat::resolve_remote_code(&rendezvous_servers, &code) {
            Ok(resolved) => {
                if cancel.load(Ordering::Acquire) {
                    Ok(Reply::Cancelled)
                } else {
                    let final_name = if name_input.trim().is_empty() {
                        "新电脑".to_string()
                    } else {
                        name_input.trim().to_string()
                    };
                    let prompt_tx = tx.clone();
                    Backend::call(
                        Action::Save(final_name, resolved.invite_url),
                        &cancel,
                        move |prompt, answer| {
                            let _ = prompt_tx.send(UiEvent::Prompt(serial, prompt, answer));
                        },
                    )
                }
            }
            Err(err) => Err(err),
        };
        let _ = tx.send(UiEvent::ActionFinished(serial, res));
    });
}

pub(super) fn prompt_status_text(status: &str) -> String {
    if let Some(rest) = status.strip_prefix("PasswordRejected:") {
        if let Ok(n) = rest.trim().parse::<u8>() {
            return format!("密码错误，还可重试 {n} 次");
        }
    }
    match status {
        "PasswordRejected" => "密码错误，请重试。".to_string(),
        "ApprovalTimedOut" => "等待主机确认超时，可输入主机连接密码直接进入。".to_string(),
        "ApprovalInterrupted" => "授权连接已中断，可输入主机连接密码直接进入。".to_string(),
        "Declined" => "主机已拒绝本次连接".to_string(),
        _ => "正在等待主机确认…".to_string(),
    }
}

/// Ensures the local `PiuLink.Host.exe` is ready and has a password before invoking `on_ready`.
///
/// If `!local_host.ready`, auto-spawns `PiuLink.Host.exe --silent` and polls
/// `query_local_access_summary` until ready (up to 5 s) before deciding whether to
/// prompt for a host password or proceed. Never falsely prompts for a password while
/// Host is still starting or unreachable.
pub(super) fn run_with_ready_host_password<F>(
    mut state: Signal<MatteUiState>,
    exe: std::path::PathBuf,
    for_device_trust: bool,
    on_ready: F,
) where
    F: FnOnce(Signal<MatteUiState>) + 'static,
{
    let (ready, has_password) = {
        let st = state.read();
        (st.local_host.ready, st.local_host.has_password)
    };
    if ready {
        if !has_password {
            prompt_set_host_password_first(state, for_device_trust);
            return;
        }
        on_ready(state);
        return;
    }

    if let Some(host_exe) = host_executable(&exe).filter(|p| p.is_file()) {
        let mut cmd = std::process::Command::new(&host_exe);
        if let Some(parent) = host_exe.parent() {
            cmd.current_dir(parent);
        }
        let _ = cmd.arg("--silent").spawn();
    }
    announce(state, "正在启动本机被控服务…");
    {
        let mut st = state.write();
        st.local_host_busy = true;
        st.invite_copied = false;
        st.local_host_error.clear();
        if for_device_trust {
            st.auth_devices_error.clear();
        }
    }
    spawn(async move {
        let exe_poll = exe.clone();
        let summary = tokio::task::spawn_blocking(move || {
            let stop = AtomicBool::new(false);
            for _ in 0..20 {
                if let settings::LocalHostPoll::Ready(info) =
                    settings::query_local_access_summary(&exe_poll, &stop)
                {
                    return Some(info);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            None
        })
        .await
        .ok()
        .flatten();

        if let Some(info) = summary {
            let has_password = info.has_password;
            {
                let mut st = state.write();
                st.local_host = info;
                st.local_host_busy = false;
            }
            if !has_password {
                prompt_set_host_password_first(state, for_device_trust);
                return;
            }
            on_ready(state);
        } else {
            let msg = {
                let mut st = state.write();
                st.local_host_busy = false;
                st.public_toggle_rev = st.public_toggle_rev.saturating_add(1);
                let msg = match current_ui_locale(&st) {
                    Locale::ZhCn => {
                        "本机被控服务尚未就绪，请稍候重试或检查 Host 服务状态。".to_string()
                    }
                    Locale::EnUs => {
                        "Local Host service is not ready yet. Please try again shortly.".to_string()
                    }
                };
                st.local_host_error = msg.clone();
                if for_device_trust {
                    st.auth_devices_error = msg.clone();
                }
                msg
            };
            announce(state, msg);
        }
    });
}
