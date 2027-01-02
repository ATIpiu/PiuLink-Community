use super::{client_area, state::State};
use crate::{chrome::Button, ipc::MicrophoneState, stream_bar};
use piulink_windows_player::Input;
use std::ptr::null;
use std::sync::{atomic::Ordering, Mutex};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{InvalidateRect, ScreenToClient},
    UI::{
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
        WindowsAndMessaging::{
            GetCursorPos, IsZoomed, PostMessageW, ShowWindow, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
            WM_CLOSE,
        },
    },
};

impl State {
    pub(super) unsafe fn local_button(&self, window: HWND, point: (i32, i32)) -> Button {
        self.chrome
            .borrow()
            .as_ref()
            .map_or(Button::None, |chrome| {
                let area = client_area(window);
                let frameless = self.is_frameless();
                let loading = !self.playing.get();
                let show_toolbar = self.show_toolbar.get();
                let viewport = chrome.viewport(area, frameless);
                let toolbar = (frameless && !loading && show_toolbar)
                    .then(|| chrome.fullscreen_panel(viewport));
                let hud_mode = self.controls.hud_mode_value();
                let hud_panel = (!loading && hud_mode.is_visible())
                    .then(|| {
                        chrome.performance_panel(
                            viewport,
                            !hud_mode.should_log_detailed(),
                            toolbar,
                        )
                    })
                    .flatten();
                chrome.button_with_hud(
                    area,
                    point,
                    frameless,
                    loading,
                    show_toolbar,
                    self.show_guide.get(),
                    hud_panel,
                )
            })
    }

    pub(super) unsafe fn press_local(&self, window: HWND, button: Button) {
        self.pressed.set(button);
        SetCapture(window);
        InvalidateRect(window, null(), 0);
    }

    pub(super) unsafe fn release_local(&self, window: HWND, point: (i32, i32)) -> bool {
        let pressed = self.pressed.replace(Button::None);
        if pressed == Button::None {
            return false;
        }
        if GetCapture() == window {
            ReleaseCapture();
        }
        InvalidateRect(window, null(), 0);
        if self.local_button(window, point) == pressed {
            self.click_local(window, pressed);
        }
        true
    }

    unsafe fn click_local(&self, window: HWND, button: Button) {
        match button {
            Button::None => {}
            Button::Controls => self.open_menu(window),
            Button::Minimize => {
                self.release_keys();
                self.release(window);
                ShowWindow(window, SW_MINIMIZE);
            }
            Button::Maximize => {
                let restored_compact = self.restore_compact(window).is_some();
                let command = if !restored_compact && IsZoomed(window) != 0 {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                ShowWindow(window, command);
            }
            Button::ExitFullscreen => {
                if self.windowed.get().is_some() {
                    self.toggle_fullscreen(window);
                    super::state::save_display_mode_preference(if self.windowed.get().is_some() {
                        self.fullscreen_mode_name
                    } else {
                        "windowed"
                    });
                } else if self.is_borderless_window() {
                    self.toggle_borderless_window(window);
                }
            }
            Button::ShowToolbar => {
                self.show_toolbar.set(true);
                InvalidateRect(window, null(), 0);
            }
            Button::DismissGuide => {
                self.dismiss_guide(window);
            }
            Button::DisplayTab(token) => {
                self.switch_display_by_token(window, token);
            }
            Button::MoreDisplays => {
                self.open_menu_with_view(window, crate::stream_panel::PanelView::Quality);
            }
            Button::Close | Button::Leave => {
                self.release_keys();
                self.release(window);
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
        }
    }

    pub(super) unsafe fn switch_display_by_token(&self, window: HWND, token: i32) {
        if !self.controls.live_display {
            stream_bar::push_hot_apply_toast("当前会话暂不支持远端多屏切换");
            InvalidateRect(window, null(), 0);
            return;
        }
        let captures = stream_bar::capture_display_items();
        let is_current = captures
            .iter()
            .any(|item| item.token == token && item.current);
        let status = stream_bar::pl_client_stream_display_status();
        if is_current && status != stream_bar::DISPLAY_PENDING {
            InvalidateRect(window, null(), 0);
            return;
        }
        if status == stream_bar::DISPLAY_PENDING {
            stream_bar::push_hot_apply_toast("正在切换屏幕，请稍候…");
        } else {
            stream_bar::pl_client_stream_display_queue(token);
        }
        InvalidateRect(window, null(), 0);
    }

    pub(super) unsafe fn switch_display_by_index(&self, window: HWND, index: usize) {
        if !self.controls.live_display {
            stream_bar::push_hot_apply_toast("当前会话暂不支持远端多屏切换");
            InvalidateRect(window, null(), 0);
            return;
        }
        let captures = stream_bar::capture_display_items();
        if captures.is_empty() {
            stream_bar::push_hot_apply_toast("正在同步远端屏幕列表，请稍候…");
            InvalidateRect(window, null(), 0);
            return;
        }
        let Some(target) = captures.get(index) else {
            if captures.len() == 1 {
                stream_bar::push_hot_apply_toast("当前主机仅连接 1 块屏幕");
            } else {
                stream_bar::push_hot_apply_toast(format!(
                    "未找到屏幕 {}（当前共 {} 块屏幕）",
                    index + 1,
                    captures.len()
                ));
            }
            InvalidateRect(window, null(), 0);
            return;
        };
        let status = stream_bar::pl_client_stream_display_status();
        if target.current && status != stream_bar::DISPLAY_PENDING {
            stream_bar::push_hot_apply_toast(format!("当前已在屏幕 {}", index + 1));
            InvalidateRect(window, null(), 0);
            return;
        }
        if status == stream_bar::DISPLAY_PENDING {
            stream_bar::push_hot_apply_toast("正在切换屏幕，请稍候…");
        } else {
            stream_bar::pl_client_stream_display_queue(target.token);
        }
        InvalidateRect(window, null(), 0);
    }

    pub(super) unsafe fn open_menu(&self, window: HWND) {
        self.open_menu_with_view(window, crate::stream_panel::PanelView::Main);
    }

    pub(super) unsafe fn open_menu_with_view(
        &self,
        window: HWND,
        initial_view: crate::stream_panel::PanelView,
    ) {
        self.pointer_lock_suspended.set(true);
        self.release(window);
        self.suspend_system_keys();
        let controls = &self.controls;
        let bitrate_supported = controls.rate_supported.load(Ordering::Acquire);
        let state = stream_bar::MenuState {
            chinese: true,
            fullscreen: self.windowed.get().is_some(),
            stats: controls.hud_visible(),
            muted: controls.muted.load(Ordering::Relaxed),
            local_cursor_available: self.absolute.get(),
            live_display: controls.live_display,
            ceiling_kbps: if bitrate_supported {
                controls.bitrate_ceiling
            } else {
                0
            },
            requested_kbps: controls.requested_bitrate.load(Ordering::Relaxed).max(0),
            applied_kbps: controls.applied_bitrate.load(Ordering::Acquire),
            can_restore_auto: controls.can_restore_auto && bitrate_supported,
            auto_active: controls.auto_active.load(Ordering::Relaxed),
        };
        let mic = controls
            .microphone
            .as_ref()
            .filter(|_| {
                !controls.foundation_microphone
                    || controls.microphone_port.load(Ordering::Acquire) != 0
            })
            .and_then(|mic| mic.lock().ok())
            .map(|mic| mic.clone());
        let microphone = mic.as_ref().map(|mic| stream_bar::MicrophoneMenu {
            enabled: matches!(mic.state, MicrophoneState::Starting | MicrophoneState::On),
            waiting: mic.state == MicrophoneState::Stopping,
            detail: &mic.detail,
        });
        let area = client_area(window);
        let anchor = self
            .chrome
            .borrow()
            .as_ref()
            .map_or((area.right / 2, 40), |chrome| {
                chrome.menu_anchor(area, self.is_frameless())
            });
        let compact = Some(self.compact.get().is_some());
        let view_only = Some(self.view_only());
        let host_screen_off = Some(controls.host_screen_off.load(Ordering::Acquire));
        let lock_on_disconnect = Some(controls.lock_on_disconnect.load(Ordering::Acquire));
        let auto_fit_display = controls.auto_fit_display.load(Ordering::Acquire);
        let capture_system_keys = Some(
            self.key_policy
                .get()
                .captures(self.windowed.get().is_some() || self.borderless_window.get().is_some()),
        );
        self.menu_open.set(true);
        let status_summary = {
            let pic_dims = self
                .picture
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().map(|p| (p.width, p.height)));
            let fps_val = controls.fps_milli.load(Ordering::Relaxed) / 1000;
            match (pic_dims, fps_val) {
                (Some((w, h)), fps) if fps > 0 => format!("{w}×{h} · {fps} FPS"),
                (Some((w, h)), _) => format!("{w}×{h}"),
                _ => if state.fullscreen {
                    "全屏模式"
                } else if self.is_borderless_window() {
                    "无边框窗口"
                } else {
                    "窗口模式"
                }
                .to_string(),
            }
        };
        let custom_shortcuts = stream_bar::load_custom_shortcuts();
        let panel_snap = crate::stream_panel::PanelSnapshot {
            fullscreen: state.fullscreen,
            borderless_window: self.is_borderless_window(),
            zoom_percent: self.zoom_percent.get(),
            remote_scale_percent: self.remote_scale_percent.get(),
            hud_mode: match controls.hud_mode_value() {
                piulink_client_app::HudMode::Off => 0,
                piulink_client_app::HudMode::Simple => 1,
                piulink_client_app::HudMode::Detailed => 2,
            },
            muted: state.muted,
            desktop_mouse: state.local_cursor_available,
            local_cursor_hidden: controls.cursor_hidden.load(Ordering::Relaxed),
            compact: compact.unwrap_or(false),
            view_only: view_only.unwrap_or(false),
            host_screen_off: host_screen_off.unwrap_or(false),
            lock_on_disconnect: lock_on_disconnect.unwrap_or(false),
            auto_fit_display,
            capture_system_keys: capture_system_keys.unwrap_or(false),
            mic_available: microphone.is_some(),
            mic_enabled: microphone.as_ref().is_some_and(|m| m.enabled),
            has_quality_submenu: state.live_display || state.ceiling_kbps > 0,
            is_macos_host: controls.is_macos_host,
            live_display: state.live_display,
            ceiling_kbps: state.ceiling_kbps,
            requested_kbps: state.requested_kbps,
            auto_active: state.auto_active,
            active_codec: controls.active_codec,
            hevc_supported: controls.hevc_supported,
            av1_supported: controls.av1_supported,
            can_switch_codec: controls.can_switch_codec,
            display_status: stream_bar::pl_client_stream_display_status(),
            display_items: stream_bar::display_items_snapshot(),
            status_summary,
            custom_shortcuts: custom_shortcuts.clone(),
        };
        let action = crate::stream_panel::show_stream_panel_with_view(
            window,
            anchor,
            panel_snap,
            initial_view,
            &self.pending_close,
        );
        self.menu_open.set(false);
        self.pointer_lock_suspended.set(false);
        if self.pending_close.replace(false) {
            PostMessageW(window, WM_CLOSE, 0, 0);
            return;
        }
        self.update_system_keys(window);
        match action.kind {
            1 => {
                self.release_keys();
                self.toggle_fullscreen(window);
                super::state::save_display_mode_preference(if self.windowed.get().is_some() {
                    self.fullscreen_mode_name
                } else {
                    "windowed"
                });
            }
            2 => {
                let next = controls.cycle_hud_mode();
                let msg = match next {
                    piulink_client_app::HudMode::Off => "性能浮层 · 已关闭",
                    piulink_client_app::HudMode::Simple => "性能浮层 · 简洁模式",
                    piulink_client_app::HudMode::Detailed => "性能浮层 · 详细模式（自动记录诊断日志）",
                };
                stream_bar::push_hot_apply_toast(msg);
            }
            crate::stream_panel::SET_HUD_MODE => {
                let next = controls.set_hud_mode(action.value.clamp(0, 2) as u8);
                let msg = match next {
                    piulink_client_app::HudMode::Off => "性能浮层 · 已关闭",
                    piulink_client_app::HudMode::Simple => "性能浮层 · 简洁模式",
                    piulink_client_app::HudMode::Detailed => "性能浮层 · 详细模式（自动记录诊断日志）",
                };
                stream_bar::push_hot_apply_toast(msg);
            }
            3 => {
                let was_muted = controls.muted.fetch_xor(true, Ordering::Relaxed);
                stream_bar::push_hot_apply_toast(if was_muted {
                    "本地串流音频 · 已恢复"
                } else {
                    "本地串流音频 · 已静音"
                });
            }
            4 => {
                self.release_keys();
                self.release(window);
                ShowWindow(window, SW_MINIMIZE);
            }
            5 => {
                self.toggle_cursor();
                let hidden = self.controls.cursor_hidden.load(Ordering::Relaxed);
                stream_bar::push_hot_apply_toast(if hidden {
                    "本地鼠标指针 · 已隐藏"
                } else {
                    "本地鼠标指针 · 已显示"
                });
            }
            crate::stream_panel::SET_MOUSE_MODE => {
                self.set_mouse_mode(window, action.value != 0);
                stream_bar::push_hot_apply_toast(if self.absolute.get() {
                    "已切换桌面直达鼠标"
                } else {
                    "已锁定游戏鼠标 · 按 Ctrl+Alt+Shift+Z 释放"
                });
            }
            6 => stream_bar::pl_client_stream_display_queue(action.value),
            7 if action.value == -1 || (500..=controls.bitrate_ceiling).contains(&action.value) => {
                let rate = if action.value == -1 {
                    controls.bitrate_ceiling
                } else {
                    action.value
                };
                controls.requested_bitrate.store(rate, Ordering::Relaxed);
                self.enqueue(Input::Extension {
                    operation: 1,
                    value: rate as u32,
                });
            }
            7 if action.value == 0 => self.enqueue(Input::Extension {
                operation: 2,
                value: 2,
            }),
            8 => {
                self.release_keys();
                self.release(window);
                PostMessageW(window, WM_CLOSE, 0, 0);
            }
            9 => {
                if let Some(mic) = mic {
                    let enable =
                        matches!(mic.state, MicrophoneState::Off | MicrophoneState::Failed);
                    self.change_microphone(enable);
                } else {
                    stream_bar::push_hot_apply_toast("当前会话不支持麦克风回传或正在初始化");
                }
            }
            stream_bar::TOGGLE_COMPACT => self.toggle_compact(window),
            stream_bar::TOGGLE_BORDERLESS_WINDOW => self.toggle_borderless_window(window),
            stream_bar::SET_VIEWPORT_ZOOM => {
                let next = super::layout::normalize_zoom_percent(action.value.max(0) as u16);
                self.zoom_percent.set(next);
                if self.absolute.get() && !self.relative_mouse.active() && !self.view_only() {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt) != 0
                        && ScreenToClient(window, &mut pt) != 0
                        && self.video_point(window, (pt.x, pt.y))
                    {
                        self.move_mouse(window, (pt.x, pt.y));
                    }
                }
                stream_bar::push_hot_apply_toast(if next == 100 {
                    "本地视口放大 · 已重置为 100%".to_string()
                } else {
                    format!("本地视口放大 · {next}%")
                });
            }
            stream_bar::SET_REMOTE_SCALE => {
                let next = (action.value.clamp(100, 250)) as u16;
                self.remote_scale_percent.set(next);
                controls.remote_scale_intent.store(next, Ordering::Release);
                let label = match next {
                    100 => "更多空间 (100%)",
                    125 => "稍多空间 (125%)",
                    150 => "默认 (150%)",
                    200 => "较大文字 (200%)",
                    _ => "自定义",
                };
                stream_bar::push_hot_apply_toast(format!("Mac 显示缩放 · 正在切换至 {label}…"));
            }
            stream_bar::TOGGLE_VIEW_ONLY => {
                self.toggle_view_only(window);
                stream_bar::push_hot_apply_toast(if self.view_only() {
                    "只看模式 · 已开启（键鼠已暂停转发）"
                } else {
                    "只看模式 · 已关闭"
                });
            }
            stream_bar::TOGGLE_HOST_SCREEN_OFF => {
                let next = !controls.host_screen_off.load(Ordering::Acquire);
                if self.try_enqueue(Input::Extension {
                    operation: 6,
                    value: u32::from(next),
                }) {
                    stream_bar::push_hot_apply_toast(if next {
                        "隐私屏 · 正在请求开启…"
                    } else {
                        "隐私屏 · 正在请求关闭…"
                    });
                } else {
                    stream_bar::push_hot_apply_toast("隐私屏 · 发送失败");
                }
            }
            stream_bar::SEND_CTRL_ALT_DEL => {
                if !self.view_only() {
                    self.send_key_chord(
                        0x2E,
                        stream_bar::MOD_CTRL | stream_bar::MOD_ALT,
                        "Ctrl+Alt+Del",
                    );
                }
            }
            stream_bar::SEND_SHORTCUT_PRESET => {
                if !self.view_only() {
                    let presets = if controls.is_macos_host {
                        &stream_bar::MACOS_BUILTIN_SHORTCUTS[..]
                    } else {
                        &stream_bar::BUILTIN_SHORTCUTS[..]
                    };
                    if let Some(preset) = presets.get(action.value as usize) {
                        self.send_key_chord(preset.vk, preset.modifiers, preset.zh);
                    }
                }
            }
            stream_bar::SEND_CUSTOM_SHORTCUT => {
                if !self.view_only() {
                    if let Some(item) = custom_shortcuts.get(action.value as usize) {
                        self.send_key_chord(item.vk, item.modifiers, &item.label);
                    }
                }
            }
            stream_bar::OPEN_FILE_TRANSFER => {
                if self.view_only() {
                    stream_bar::push_hot_apply_toast("只看模式下已禁用文件传输");
                } else {
                    controls.file_transfer_intent.store(true, Ordering::Release);
                    stream_bar::push_hot_apply_toast("正在打开文件传输窗口…");
                }
            }
            stream_bar::OPEN_UNLOCK_SCREEN => {
                if !controls.can_switch_codec {
                    stream_bar::push_hot_apply_toast("独立播放模式不支持远程解锁");
                } else {
                    controls.unlock_screen_intent.store(true, Ordering::Release);
                    stream_bar::push_hot_apply_toast("正在打开解锁窗口…");
                }
            }
            crate::stream_panel::SET_VIDEO_CODEC => {
                let code = action.value.clamp(0, 2) as u8;
                let label = crate::stream_panel::codec_label(code);
                let supported = match code {
                    crate::stream_panel::CODEC_HEVC => controls.hevc_supported,
                    crate::stream_panel::CODEC_AV1 => controls.av1_supported,
                    _ => true,
                };
                if !controls.can_switch_codec {
                    stream_bar::push_hot_apply_toast("独立播放模式不支持热切换编解码器");
                } else if !supported {
                    stream_bar::push_hot_apply_toast(format!("当前主机不支持 {label}"));
                } else if code != controls.active_codec {
                    controls.codec_switch_intent.store(code + 1, Ordering::Release);
                    stream_bar::push_hot_apply_toast(format!("正在切换至 {label} 并自动重连…"));
                }
            }
            stream_bar::TOGGLE_AUTO_FIT_DISPLAY => {
                self.toggle_auto_fit_display(window);
            }
            stream_bar::TOGGLE_LOCK_ON_DISCONNECT => {
                let next = !controls.lock_on_disconnect.load(Ordering::Acquire);
                if self.try_enqueue(Input::Extension {
                    operation: 7,
                    value: u32::from(next),
                }) {
                    stream_bar::push_hot_apply_toast(if next {
                        "断开后锁定主机 · 正在请求开启…"
                    } else {
                        "断开后锁定主机 · 正在请求关闭…"
                    });
                } else {
                    stream_bar::push_hot_apply_toast("断开后锁定主机 · 发送失败");
                }
            }
            stream_bar::TOGGLE_SYSTEM_KEYS => {
                let fullscreen =
                    self.windowed.get().is_some() || self.borderless_window.get().is_some();
                let (next_policy, next_prev, enabled) = toggle_system_key_policy(
                    self.key_policy.get(),
                    self.prev_active_key_policy.get(),
                    fullscreen,
                );
                self.prev_active_key_policy.set(next_prev);
                self.key_policy.set(next_policy);
                super::state::save_capture_system_keys_preference(match next_policy {
                    crate::system_keys::Policy::Never => "never",
                    crate::system_keys::Policy::Fullscreen => "fullscreen",
                    crate::system_keys::Policy::Always => "always",
                });
                stream_bar::push_hot_apply_toast(if enabled {
                    "完全发送本机按键 · 已开启"
                } else {
                    "完全发送本机按键 · 已关闭"
                });
                self.update_system_keys(window);
            }
            _ => {}
        }
        if !self.absolute.get()
            && !self.view_only()
            && self.compact.get().is_none()
            && self.controls.focused.load(Ordering::Relaxed)
        {
            if let Some(video) = self.video_bounds(window) {
                self.relative_mouse.capture(window, video);
            }
        } else {
            self.sync_auto_relative_mouse(window);
            self.update_pointer_lock(window);
        }
        InvalidateRect(window, null(), 0);
    }

    fn send_key_chord(&self, vk: u8, modifiers: u8, label: &str) {
        const VK_LSHIFT_U8: u8 = 0xA0;
        const VK_LCONTROL_U8: u8 = 0xA2;
        const VK_LMENU_U8: u8 = 0xA4;
        const VK_LWIN_U8: u8 = 0x5B;
        let mod_keys: [(u8, u8); 4] = [
            (stream_bar::MOD_CTRL, VK_LCONTROL_U8),
            (stream_bar::MOD_ALT, VK_LMENU_U8),
            (stream_bar::MOD_SHIFT, VK_LSHIFT_U8),
            (stream_bar::MOD_META, VK_LWIN_U8),
        ];
        let mut active_mods = 0u8;
        let mut pressed_mods = Vec::with_capacity(4);
        let mut ok = true;
        for (bit, mod_vk) in mod_keys {
            if modifiers & bit != 0 {
                let next_mods = active_mods | bit;
                if !self.try_enqueue(Input::Key {
                    code: mod_vk,
                    released: false,
                    modifiers: next_mods,
                    flags: 0,
                }) {
                    ok = false;
                    break;
                }
                active_mods = next_mods;
                pressed_mods.push((bit, mod_vk));
            }
        }
        if ok {
            if self.try_enqueue(Input::Key {
                code: vk,
                released: false,
                modifiers: active_mods,
                flags: 0,
            }) {
                if !self.try_enqueue(Input::Key {
                    code: vk,
                    released: true,
                    modifiers: active_mods,
                    flags: 0,
                }) {
                    ok = false;
                }
            } else {
                ok = false;
            }
        }
        for (bit, mod_vk) in pressed_mods.into_iter().rev() {
            active_mods &= !bit;
            if !self.try_enqueue(Input::Key {
                code: mod_vk,
                released: true,
                modifiers: active_mods,
                flags: 0,
            }) {
                ok = false;
            }
        }
        if ok {
            stream_bar::push_hot_apply_toast(format!("已发送 {label}"));
        } else {
            stream_bar::push_hot_apply_toast(format!("{label} · 发送失败"));
        }
    }

    pub(super) fn change_microphone(&self, enable: bool) {
        if self.controls.foundation_microphone
            && self.controls.microphone_port.load(Ordering::Acquire) == 0
        {
            return;
        }
        let Some(Ok(mut mic)) = self.controls.microphone.as_ref().map(Mutex::lock) else {
            return;
        };
        match (enable, mic.state) {
            (true, MicrophoneState::Off | MicrophoneState::Failed) => {
                mic.state = MicrophoneState::Starting;
                mic.detail = "正在连接主机的麦克风通道…".into();
                self.controls.microphone_intent.store(1, Ordering::Release);
            }
            (false, MicrophoneState::Starting | MicrophoneState::On) => {
                mic.state = MicrophoneState::Stopping;
                mic.detail = "正在关闭麦克风…".into();
                self.controls.microphone_intent.store(-1, Ordering::Release);
            }
            _ => {}
        }
    }
}

fn toggle_system_key_policy(
    current: crate::system_keys::Policy,
    prev_active: crate::system_keys::Policy,
    fullscreen: bool,
) -> (crate::system_keys::Policy, crate::system_keys::Policy, bool) {
    use crate::system_keys::Policy as SystemKeyPolicy;
    if current.captures(fullscreen) {
        let saved_prev = if matches!(current, SystemKeyPolicy::Never) {
            prev_active
        } else {
            current
        };
        (SystemKeyPolicy::Never, saved_prev, false)
    } else {
        let candidate = match prev_active {
            SystemKeyPolicy::Never => SystemKeyPolicy::Always,
            policy => policy,
        };
        let next = if candidate.captures(fullscreen) {
            candidate
        } else {
            SystemKeyPolicy::Always
        };
        (next, next, true)
    }
}

#[cfg(test)]
mod tests {
    use super::toggle_system_key_policy;
    use crate::system_keys::Policy as SystemKeyPolicy;

    #[test]
    fn windowed_enable_system_keys_upgrades_fullscreen_policy_to_always() {
        let (next, prev, enabled) = toggle_system_key_policy(
            SystemKeyPolicy::Fullscreen,
            SystemKeyPolicy::Fullscreen,
            false,
        );
        assert!(enabled);
        assert!(next == SystemKeyPolicy::Always);
        assert!(prev == SystemKeyPolicy::Always);
        assert!(next.captures(false));

        let (off, saved_prev, enabled_off) = toggle_system_key_policy(next, prev, false);
        assert!(!enabled_off);
        assert!(off == SystemKeyPolicy::Never);
        assert!(saved_prev == SystemKeyPolicy::Always);
    }
}
