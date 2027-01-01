use std::ffi::c_void;
#[cfg(target_os = "windows")]
use std::ptr::null_mut;

#[cfg(target_os = "windows")]
use super::{
    display::{pl_client_stream_display_status, DISPLAY_ITEMS},
    theme::{compute_drawer_layout, DISPLAY_APPLIED, DISPLAY_FAILED, DISPLAY_PENDING, HEIGHT},
    win32::*,
};
use super::theme::{
    BITRATES, BITRATE, BORDERLESS_WINDOW_MENU_ITEM, BUILTIN_SHORTCUTS, COMPACT_MENU_ITEM,
    DISCONNECT, DISPLAY_MODE, FIRST_DISPLAY_TOKEN, FRAME_RATES, HOST_SCREEN_OFF_MENU_ITEM,
    LOCK_ON_DISCONNECT_MENU_ITEM, MAX_CUSTOM_SHORTCUTS, OPEN_FILE_TRANSFER,
    OPEN_FILE_TRANSFER_MENU_ITEM, OPEN_UNLOCK_SCREEN, OPEN_UNLOCK_SCREEN_MENU_ITEM,
    REFRESH_DISPLAY_MENU, SEND_CTRL_ALT_DEL,
    SEND_CTRL_ALT_DEL_MENU_ITEM, SEND_CUSTOM_SHORTCUT, SEND_SHORTCUT_PRESET, SET_VIEWPORT_ZOOM,
    SHORTCUT_CUSTOM_BASE, SHORTCUT_PRESET_BASE, SIZE_EDGES, SYSTEM_KEYS_MENU_ITEM,
    TOGGLE_AUTO_FIT_DISPLAY, AUTO_FIT_DISPLAY_MENU_ITEM, TOGGLE_BORDERLESS_WINDOW, TOGGLE_COMPACT, TOGGLE_HOST_SCREEN_OFF, TOGGLE_LOCK_ON_DISCONNECT,
    TOGGLE_MICROPHONE, TOGGLE_SYSTEM_KEYS, TOGGLE_VIEW_ONLY, VIEWPORT_ZOOM_LEVELS,
    VIEWPORT_ZOOM_MENU_BASE, VIEW_ONLY_MENU_ITEM,
};
#[cfg(target_os = "windows")]
use super::theme::{MINIMIZE, TOGGLE_CURSOR, TOGGLE_FULLSCREEN, TOGGLE_MUTE, TOGGLE_STATS};

#[cfg(not(target_os = "windows"))]
type Handle = *mut c_void;
#[cfg(not(target_os = "windows"))]
type MenuTick = unsafe extern "C" fn(*mut c_void) -> bool;

#[repr(C)]
pub struct MenuState {
    pub(crate) chinese: bool,
    pub(crate) fullscreen: bool,
    pub(crate) stats: bool,
    pub(crate) muted: bool,
    pub(crate) local_cursor_available: bool,
    pub(crate) live_display: bool,
    pub(crate) ceiling_kbps: i32,
    pub(crate) requested_kbps: i32,
    pub(crate) applied_kbps: i32,
    pub(crate) can_restore_auto: bool,
    pub(crate) auto_active: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct MenuAction {
    pub(crate) kind: i32,
    pub(crate) value: i32,
}

pub(super) fn menu_action(id: usize) -> MenuAction {
    let (kind, value) = match id {
        1..=5 => (id as i32, 0),
        8 => (DISCONNECT, 0),
        9 => (TOGGLE_MICROPHONE, 0),
        10..=15 => (DISPLAY_MODE, -SIZE_EDGES[id - 10]),
        20..=27 => (DISPLAY_MODE, FRAME_RATES[id - 20]),
        30 => (BITRATE, 0),
        31..=40 => (BITRATE, BITRATES[id - 31]),
        41 => (BITRATE, -1),
        42 => (DISPLAY_MODE, REFRESH_DISPLAY_MENU),
        COMPACT_MENU_ITEM => (TOGGLE_COMPACT, 0),
        VIEW_ONLY_MENU_ITEM => (TOGGLE_VIEW_ONLY, 0),
        HOST_SCREEN_OFF_MENU_ITEM => (TOGGLE_HOST_SCREEN_OFF, 0),
        SEND_CTRL_ALT_DEL_MENU_ITEM => (SEND_CTRL_ALT_DEL, 0),
        LOCK_ON_DISCONNECT_MENU_ITEM => (TOGGLE_LOCK_ON_DISCONNECT, 0),
        AUTO_FIT_DISPLAY_MENU_ITEM => (TOGGLE_AUTO_FIT_DISPLAY, 0),
        SYSTEM_KEYS_MENU_ITEM => (TOGGLE_SYSTEM_KEYS, 0),
        OPEN_FILE_TRANSFER_MENU_ITEM => (OPEN_FILE_TRANSFER, 0),
        OPEN_UNLOCK_SCREEN_MENU_ITEM => (OPEN_UNLOCK_SCREEN, 0),
        BORDERLESS_WINDOW_MENU_ITEM => (TOGGLE_BORDERLESS_WINDOW, 0),
        id if (VIEWPORT_ZOOM_MENU_BASE..VIEWPORT_ZOOM_MENU_BASE + VIEWPORT_ZOOM_LEVELS.len())
            .contains(&id) =>
        {
            (
                SET_VIEWPORT_ZOOM,
                i32::from(VIEWPORT_ZOOM_LEVELS[id - VIEWPORT_ZOOM_MENU_BASE]),
            )
        }
        id if (SHORTCUT_PRESET_BASE..SHORTCUT_PRESET_BASE + BUILTIN_SHORTCUTS.len())
            .contains(&id) =>
        {
            (SEND_SHORTCUT_PRESET, (id - SHORTCUT_PRESET_BASE) as i32)
        }
        id if (SHORTCUT_CUSTOM_BASE..SHORTCUT_CUSTOM_BASE + MAX_CUSTOM_SHORTCUTS).contains(&id) => {
            (SEND_CUSTOM_SHORTCUT, (id - SHORTCUT_CUSTOM_BASE) as i32)
        }
        id if (FIRST_DISPLAY_TOKEN as usize..=i32::MAX as usize).contains(&id) => {
            (DISPLAY_MODE, id as i32)
        }
        _ => return MenuAction::default(),
    };
    MenuAction { kind, value }
}

/// Opens the native menu on the stream window thread. The window handle must
/// remain valid for the duration of the menu, and state must be readable.
/// A supplied callback and its context must remain valid until this call returns.
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_menu_show(
    window: Handle,
    state: *const MenuState,
    tick: Option<MenuTick>,
    context: *mut c_void,
) -> MenuAction {
    #[cfg(target_os = "windows")]
    {
        show_menu(
            window, state, tick, context, None, None, None, None, None, None, None, None,
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (window, state, tick, context);
        MenuAction::default()
    }
}

#[cfg(target_os = "windows")]
pub(crate) struct MicrophoneMenu<'a> {
    pub enabled: bool,
    pub waiting: bool,
    pub detail: &'a str,
}

#[cfg(target_os = "windows")]
#[allow(dead_code)]
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn native_menu(
    window: Handle,
    state: &MenuState,
    anchor: (i32, i32),
    microphone: Option<MicrophoneMenu<'_>>,
    compact: Option<bool>,
    borderless_window: Option<bool>,
    view_only: Option<bool>,
    host_screen_off: Option<bool>,
    lock_on_disconnect: Option<bool>,
    capture_system_keys: Option<bool>,
) -> MenuAction {
    show_menu(
        window,
        state,
        None,
        null_mut(),
        Some(anchor),
        microphone,
        compact,
        borderless_window,
        view_only,
        host_screen_off,
        lock_on_disconnect,
        capture_system_keys,
    )
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
unsafe fn show_menu(
    window: Handle,
    state: *const MenuState,
    tick: Option<MenuTick>,
    context: *mut c_void,
    anchor: Option<(i32, i32)>,
    microphone: Option<MicrophoneMenu<'_>>,
    compact: Option<bool>,
    borderless_window: Option<bool>,
    view_only: Option<bool>,
    host_screen_off: Option<bool>,
    lock_on_disconnect: Option<bool>,
    capture_system_keys: Option<bool>,
) -> MenuAction {
    let (Some(state), Some(menu)) = (state.as_ref(), Menu::new()) else {
        return MenuAction::default();
    };
    const DISABLED: u32 = 1;
    const CHECKED: u32 = 8;
    const SEPARATOR: u32 = 0x800;
    let local = |en, zh| if state.chinese { zh } else { en };
    let checked = |active| if active { CHECKED } else { 0 };
    let desktop_status = pl_client_stream_display_status();
    // Bento Group 1: 屏幕 (Screen)
    menu.append(DISABLED, 0, local("— Screen —", "— 屏幕 —"));
    if state.live_display {
        let disabled = if desktop_status == DISPLAY_PENDING {
            DISABLED
        } else {
            0
        };
        let items = DISPLAY_ITEMS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let has_desktop_resolutions = items.iter().any(|item| item.desktop);
        if has_desktop_resolutions {
            if let Some(choices) = Menu::new() {
                for item in items.iter().filter(|item| item.desktop) {
                    let flags = if item.current {
                        CHECKED | DISABLED
                    } else {
                        disabled
                    };
                    choices.append(flags, item.token as usize, &item.title.replace('&', "&&"));
                }
                menu.submenu(choices, local("Resolution", "分辨率"));
            }
        } else if let Some(sizes) = Menu::new() {
            for (index, edge) in SIZE_EDGES.iter().enumerate() {
                sizes.append(
                    disabled,
                    10 + index,
                    &format!("{edge} px {}", local("long edge", "长边")),
                );
            }
            menu.submenu(sizes, local("Resolution", "分辨率"));
        }
        if let Some(rates) = Menu::new() {
            for (index, rate) in FRAME_RATES.iter().enumerate() {
                rates.append(disabled, 20 + index, &format!("{rate} FPS"));
            }
            menu.submenu(rates, local("Frame rate", "帧率"));
        }
        if items.iter().any(|item| !item.desktop) {
            if let Some(choices) = Menu::new() {
                for item in items.iter().filter(|item| !item.desktop) {
                    let flags = if item.current {
                        CHECKED | DISABLED
                    } else {
                        disabled
                    };
                    choices.append(flags, item.token as usize, &item.title.replace('&', "&&"));
                }
                menu.submenu(choices, local("Capture display", "切换显示器"));
            }
        }
        menu.append(disabled, 42, local("Refresh displays", "刷新显示器列表"));
        let status = match desktop_status {
            DISPLAY_PENDING => local("Applying display settings…", "正在应用显示设置…"),
            DISPLAY_APPLIED => local("Display settings confirmed by host", "主机已确认显示设置"),
            DISPLAY_FAILED => local(
                "Host could not confirm the display change",
                "主机未确认显示设置变更",
            ),
            _ => "",
        };
        if !status.is_empty() {
            menu.append(DISABLED, 0, status);
        }
    }
    if let Some(zoom_menu) = Menu::new() {
        for (idx, &pct) in VIEWPORT_ZOOM_LEVELS.iter().enumerate() {
            let label = if pct == 100 {
                local("100% (Reset)", "100%（重置）").to_string()
            } else {
                format!("{pct}%")
            };
            zoom_menu.append(0, VIEWPORT_ZOOM_MENU_BASE + idx, &label);
        }
        menu.submenu(zoom_menu, local("Viewport zoom", "画面缩放"));
    }
    if let Some(screen_off) = host_screen_off {
        menu.append(
            checked(screen_off),
            HOST_SCREEN_OFF_MENU_ITEM,
            local("Privacy screen (hide host)", "隐私屏（隐藏被控端）"),
        );
    }
    menu.append(
        0,
        TOGGLE_FULLSCREEN as usize,
        if state.fullscreen {
            local("Exit full screen", "退出全屏")
        } else {
            local("Full screen", "进入全屏")
        },
    );
    if let Some(borderless) = borderless_window {
        menu.append(
            checked(borderless),
            BORDERLESS_WINDOW_MENU_ITEM,
            if borderless {
                local("Restore window border", "恢复窗口边框")
            } else {
                local("Borderless window", "无边框窗口")
            },
        );
    }
    menu.append(
        0,
        MINIMIZE as usize,
        local("Minimize stream window", "最小化串流窗口"),
    );
    if let Some(compact) = compact {
        menu.append(
            checked(compact),
            COMPACT_MENU_ITEM,
            if compact {
                local(
                    "Exit picture-in-picture\tCtrl+Alt+Shift+P",
                    "退出小窗\tCtrl+Alt+Shift+P",
                )
            } else {
                local(
                    "Enter picture-in-picture\tCtrl+Alt+Shift+P",
                    "进入小窗\tCtrl+Alt+Shift+P",
                )
            },
        );
    }

    // Bento Group 2: 输入 (Input)
    menu.append(SEPARATOR, 0, "");
    menu.append(DISABLED, 0, local("— Input —", "— 输入 —"));
    if let Some(view_only) = view_only {
        menu.append(
            checked(view_only),
            VIEW_ONLY_MENU_ITEM,
            local(
                "View-only mode\tCtrl+Alt+Shift+W",
                "观看模式（仅查看）\tCtrl+Alt+Shift+W",
            ),
        );
    }
    if state.local_cursor_available {
        menu.append(
            0,
            TOGGLE_CURSOR as usize,
            local("Toggle local cursor", "切换本地鼠标指针"),
        );
    }
    if let Some(capture_keys) = capture_system_keys {
        menu.append(
            checked(capture_keys) | if view_only == Some(true) { DISABLED } else { 0 },
            SYSTEM_KEYS_MENU_ITEM,
            local(
                "Forward system keys (Win / Alt+Tab)",
                "完全发送本机按键（Win / Alt+Tab）",
            ),
        );
    }
    if let Some(shortcuts) = Menu::new() {
        let disabled_flag = if view_only == Some(true) { DISABLED } else { 0 };
        for (idx, preset) in BUILTIN_SHORTCUTS.iter().enumerate() {
            shortcuts.append(
                disabled_flag,
                SHORTCUT_PRESET_BASE + idx,
                local(preset.en, preset.zh),
            );
        }
        let custom = super::theme::load_custom_shortcuts();
        if !custom.is_empty() {
            shortcuts.append(SEPARATOR, 0, "");
            for (idx, item) in custom.iter().enumerate() {
                shortcuts.append(
                    disabled_flag,
                    SHORTCUT_CUSTOM_BASE + idx,
                    &item.label.replace('&', "&&"),
                );
            }
        }
        menu.submenu(shortcuts, local("Shortcut chords", "快捷组合键"));
    }

    // Bento Group 3: 连接 (Connection)
    menu.append(SEPARATOR, 0, "");
    menu.append(DISABLED, 0, local("— Connection —", "— 连接 —"));
    if state.ceiling_kbps >= 500 {
        if let Some(quality) = Menu::new() {
            if state.can_restore_auto {
                quality.append(checked(state.auto_active), 30, local("Automatic", "自动"));
                quality.append(SEPARATOR, 0, "");
            }
            for (index, rate) in BITRATES
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, rate)| *rate < state.ceiling_kbps)
            {
                quality.append(
                    checked(!state.auto_active && state.applied_kbps == rate),
                    31 + index,
                    &format!("{} Mbps", rate / 1000),
                );
            }
            quality.append(
                checked(!state.auto_active && state.applied_kbps == state.ceiling_kbps),
                41,
                &format!(
                    "{} ({:.1} Mbps)",
                    local("Session maximum", "会话上限"),
                    f64::from(state.ceiling_kbps) / 1000.0
                ),
            );
            if state.requested_kbps > 0 && state.requested_kbps != state.applied_kbps {
                quality.append(
                    DISABLED,
                    0,
                    &format!(
                        "{} ({:.1} Mbps)",
                        local("Awaiting host confirmation", "等待主机确认"),
                        f64::from(state.requested_kbps) / 1000.0
                    ),
                );
            }
            if state.requested_kbps < 0 {
                quality.append(
                    DISABLED,
                    0,
                    local("Host could not confirm the bitrate", "主机未确认码率变更"),
                );
            }
            menu.submenu(quality, local("Video bitrate", "视频码率"));
        }
    }
    menu.append(
        checked(state.stats),
        TOGGLE_STATS as usize,
        local("Performance statistics (HUD)", "性能数据 (HUD)"),
    );

    // Bento Group 4: 会话 (Session)
    menu.append(SEPARATOR, 0, "");
    menu.append(DISABLED, 0, local("— Session —", "— 会话 —"));
    menu.append(
        checked(state.muted),
        TOGGLE_MUTE as usize,
        local("Mute stream audio", "静音串流声音"),
    );
    if let Some(microphone) = microphone {
        menu.append(
            checked(microphone.enabled) | if microphone.waiting { DISABLED } else { 0 },
            TOGGLE_MICROPHONE as usize,
            if microphone.enabled {
                local("Stop sharing microphone", "关闭麦克风")
            } else {
                local("Share microphone", "开启麦克风")
            },
        );
        if !microphone.detail.is_empty() {
            menu.append(DISABLED, 0, &microphone.detail.replace('&', "&&"));
        }
    }
    if let Some(lock) = lock_on_disconnect {
        menu.append(
            checked(lock),
            LOCK_ON_DISCONNECT_MENU_ITEM,
            local("Lock host on disconnect", "断开后锁定主机"),
        );
    }
    menu.append(
        0,
        OPEN_UNLOCK_SCREEN_MENU_ITEM,
        local("Unlock remote screen", "解锁屏幕（输入登录密码）"),
    );
    menu.append(
        0,
        OPEN_FILE_TRANSFER_MENU_ITEM,
        local("File transfer (upload / download)", "文件传输（上传 / 从电脑下载）"),
    );
    menu.append(SEPARATOR, 0, "");
    menu.append(
        0,
        DISCONNECT as usize,
        local("Disconnect stream", "退出串流"),
    );
    let mut rect = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if GetClientRect(window, &mut rect) == 0 {
        return MenuAction::default();
    }
    let (x, y) = anchor.unwrap_or_else(|| {
        let drawer = compute_drawer_layout(rect.right, rect.bottom);
        (drawer.x, HEIGHT + drawer.margin)
    });
    let mut point = Point { x, y };
    if ClientToScreen(window, &mut point) == 0 {
        return MenuAction::default();
    }
    // A foreground owner can dismiss the popup with a click outside it.
    SetForegroundWindow(window);
    MENU_TICK.set(tick.map(|callback| (callback, context)));
    // The native menu runs its own message loop. Keep the stream's main-thread
    // renderer active while that loop owns the thread.
    let timer = if tick.is_some() {
        SetTimer(null_mut(), 0, 10, Some(menu_timer_tick))
    } else {
        0
    };
    let selected = TrackPopupMenuEx(menu.0, 0x180 | 0x04, point.x, point.y, window, null_mut());
    if timer != 0 {
        KillTimer(null_mut(), timer);
    }
    MENU_TICK.set(None);
    PostMessageW(window, 0, 0, 0); // WM_NULL lets the owner process the end of the menu loop.
    menu_action(selected as usize)
}

#[no_mangle]
pub extern "C" fn pl_client_stream_menu_action_from_id(item_id: usize) -> MenuAction {
    menu_action(item_id)
}
