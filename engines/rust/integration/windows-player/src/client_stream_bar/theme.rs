use std::{
    ffi::{c_char, CStr},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(super) const WIDTH: i32 = 316;
pub(super) const HEIGHT: i32 = 42;
pub(super) const BUTTONS: [(i32, i32, &str, &str); 2] = [
    (85, 206, "Stream controls", "串流控制"),
    (212, 308, "Disconnect", "断开串流"),
];

// Plan B · Mist-Teal IDE Glass (Deep Mist-Teal L0/L2/L4 + Glacier #8EC5D0 Accent)
#[allow(dead_code)]
pub const PLAN_B_SURFACE_DEEP: u32 = 0xff0e151b;
pub const PLAN_B_BAR_BG: u32 = 0xff16222b;
pub const PLAN_B_CARD_BG: u32 = 0xff1c2a33;
/// Pre-blended 1px `#24FFFFFF` rim over `#16222B` Mist-Teal glass.
pub const PLAN_B_BAR_EDGE: u32 = 0xff374149;
#[allow(dead_code)]
pub const PLAN_B_GLASS_RIM_ARGB: u32 = 0x24ffffff;
#[allow(dead_code)]
pub const PLAN_B_HAIRLINE_ARGB: u32 = 0x18ffffff;
pub const PLAN_B_ACCENT_GLACIER: u32 = 0xff8ec5d0;
pub const PLAN_B_ON_GLACIER: u32 = 0xff0f1c22;
pub const PLAN_B_DANGER_BG: u32 = 0xff392e36;
pub const PLAN_B_DANGER_RIM: u32 = 0xff5a3a41;
pub const PLAN_B_DANGER_TEXT: u32 = 0xfff87171;
pub const PLAN_B_TEXT_PRIMARY: u32 = 0xfff1f5f9;
#[allow(dead_code)]
pub const PLAN_B_TEXT_SECONDARY: u32 = 0xffb8cbd9;
pub const PLAN_B_HAIRLINE: u32 = 0xff2e3c45;
#[allow(dead_code)]
pub const PLAN_B_TOAST_BG: u32 = 0xff0e151b;
#[allow(dead_code)]
pub const PLAN_B_TOAST_EDGE: u32 = 0xff374149;
pub const PLAN_B_DRAWER_RADIUS_PX: i32 = 22;
pub const PLAN_B_DRAWER_MIN_WIDTH_PX: i32 = 420;
pub const PLAN_B_DRAWER_MAX_WIDTH_PX: i32 = 560;
pub const PLAN_B_DRAWER_WIDTH_PERCENT: i32 = 42;
#[allow(dead_code)]
pub const PLAN_B_SHORTCUT_RAIL_WIDTH_PX: i32 = 64;
pub const PLAN_B_TOAST_DURATION_MS: u64 = 2200;

/// Compact 4-action quick strip (`键盘`, `切屏`, `HUD`, `触控板`) shared across the Mist-Teal cockpit.
#[allow(dead_code)]
pub const PLAN_B_QUICK_ACTIONS: [(&str, &str, &str); 4] = [
    ("keyboard", "键盘", "Keyboard"),
    ("switch_display", "切屏", "Display"),
    ("hud", "HUD", "HUD"),
    ("touchpad", "触控板", "Touchpad"),
];

/// Structured 4-tab Bento groups (`屏幕 / 输入 / 连接 / 会话`).
#[allow(dead_code)]
pub const PLAN_B_COCKPIT_TABS: [(&str, &str, &str); 4] = [
    ("screen", "屏幕", "Screen"),
    ("input", "输入", "Input"),
    ("connection", "连接", "Connection"),
    ("session", "会话", "Session"),
];

pub(crate) const SIZE_EDGES: [i32; 6] = [1280, 1920, 2560, 3840, 5120, 7680];
pub(crate) const FRAME_RATES: [i32; 8] = [24, 30, 45, 60, 90, 120, 144, 165];
pub(crate) const BITRATES: [i32; 10] = [
    2000, 5000, 8000, 10000, 15000, 20000, 35000, 50000, 80000, 100000,
];

#[allow(dead_code)]
pub(super) const TOGGLE_FULLSCREEN: i32 = 1;
#[allow(dead_code)]
pub(super) const TOGGLE_STATS: i32 = 2;
#[allow(dead_code)]
pub(super) const TOGGLE_MUTE: i32 = 3;
#[allow(dead_code)]
pub(super) const MINIMIZE: i32 = 4;
#[allow(dead_code)]
pub(super) const TOGGLE_CURSOR: i32 = 5;
pub(crate) const DISPLAY_MODE: i32 = 6;
pub(crate) const BITRATE: i32 = 7;
pub(super) const DISCONNECT: i32 = 8;
pub(super) const TOGGLE_MICROPHONE: i32 = 9;
pub(crate) const TOGGLE_COMPACT: i32 = 10;
pub(super) const COMPACT_MENU_ITEM: usize = 43;
pub(crate) const TOGGLE_VIEW_ONLY: i32 = 11;
pub(super) const VIEW_ONLY_MENU_ITEM: usize = 44;
pub(crate) const TOGGLE_HOST_SCREEN_OFF: i32 = 12;
pub(super) const HOST_SCREEN_OFF_MENU_ITEM: usize = 45;
pub(crate) const SEND_CTRL_ALT_DEL: i32 = 13;
pub(super) const SEND_CTRL_ALT_DEL_MENU_ITEM: usize = 46;
pub(crate) const TOGGLE_LOCK_ON_DISCONNECT: i32 = 14;
pub(super) const LOCK_ON_DISCONNECT_MENU_ITEM: usize = 47;
pub(crate) const TOGGLE_AUTO_FIT_DISPLAY: i32 = 27;
pub(super) const AUTO_FIT_DISPLAY_MENU_ITEM: usize = 52;
pub(crate) const TOGGLE_SYSTEM_KEYS: i32 = 15;
pub(super) const SYSTEM_KEYS_MENU_ITEM: usize = 48;
pub(crate) const OPEN_FILE_TRANSFER: i32 = 16;
pub(super) const OPEN_FILE_TRANSFER_MENU_ITEM: usize = 49;
pub(crate) const OPEN_UNLOCK_SCREEN: i32 = 26;
pub(super) const OPEN_UNLOCK_SCREEN_MENU_ITEM: usize = 51;
pub(crate) const TOGGLE_BORDERLESS_WINDOW: i32 = 23;
pub(super) const BORDERLESS_WINDOW_MENU_ITEM: usize = 50;
pub(crate) const SET_VIEWPORT_ZOOM: i32 = 24;
pub(crate) const VIEWPORT_ZOOM_LEVELS: [u16; 4] = [100, 125, 150, 200];
pub(super) const VIEWPORT_ZOOM_MENU_BASE: usize = 60;
pub(crate) const SET_REMOTE_SCALE: i32 = 25;
pub(crate) const REMOTE_SCALE_LEVELS: [u16; 4] = [100, 125, 150, 200];
pub(crate) const SEND_SHORTCUT_PRESET: i32 = 17;
pub(crate) const SEND_CUSTOM_SHORTCUT: i32 = 18;
pub(super) const SHORTCUT_PRESET_BASE: usize = 100;
pub(super) const SHORTCUT_CUSTOM_BASE: usize = 200;
pub(super) const MAX_CUSTOM_SHORTCUTS: usize = 64;

pub(crate) const MOD_SHIFT: u8 = 0x01;
pub(crate) const MOD_CTRL: u8 = 0x02;
pub(crate) const MOD_ALT: u8 = 0x04;
pub(crate) const MOD_META: u8 = 0x08;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CustomShortcut {
    pub id: String,
    pub label: String,
    pub vk: u8,
    pub modifiers: u8,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BuiltinShortcut {
    pub en: &'static str,
    pub zh: &'static str,
    pub vk: u8,
    pub modifiers: u8,
}

pub(crate) const BUILTIN_SHORTCUTS: [BuiltinShortcut; 7] = [
    BuiltinShortcut {
        en: "Ctrl+Alt+Del",
        zh: "Ctrl+Alt+Del",
        vk: 0x2E,
        modifiers: MOD_CTRL | MOD_ALT,
    },
    BuiltinShortcut {
        en: "Win+L (Lock screen)",
        zh: "Win+L（锁屏）",
        vk: 0x4C,
        modifiers: MOD_META,
    },
    BuiltinShortcut {
        en: "Alt+Tab (Switch window)",
        zh: "Alt+Tab（切换窗口）",
        vk: 0x09,
        modifiers: MOD_ALT,
    },
    BuiltinShortcut {
        en: "Ctrl+Shift+Esc (Task Manager)",
        zh: "Ctrl+Shift+Esc（任务管理器）",
        vk: 0x1B,
        modifiers: MOD_CTRL | MOD_SHIFT,
    },
    BuiltinShortcut {
        en: "Win+D (Show desktop)",
        zh: "Win+D（显示桌面）",
        vk: 0x44,
        modifiers: MOD_META,
    },
    BuiltinShortcut {
        en: "Alt+F4 (Close window)",
        zh: "Alt+F4（关闭窗口）",
        vk: 0x73,
        modifiers: MOD_ALT,
    },
    BuiltinShortcut {
        en: "Win+Ctrl+O (Host on-screen keyboard)",
        zh: "Win+Ctrl+O（主机屏幕键盘）",
        vk: 0x4F,
        modifiers: MOD_META | MOD_CTRL,
    },
];

pub(crate) const MACOS_BUILTIN_SHORTCUTS: [BuiltinShortcut; 6] = [
    BuiltinShortcut {
        en: "Cmd+Space (Spotlight)",
        zh: "Cmd+Space（聚焦）",
        vk: 0x20,
        modifiers: MOD_META,
    },
    BuiltinShortcut {
        en: "Ctrl+Cmd+Q (Lock screen)",
        zh: "Ctrl+Cmd+Q（锁屏）",
        vk: 0x51,
        modifiers: MOD_CTRL | MOD_META,
    },
    BuiltinShortcut {
        en: "Cmd+Tab (Switch app)",
        zh: "Cmd+Tab（切换应用）",
        vk: 0x09,
        modifiers: MOD_META,
    },
    BuiltinShortcut {
        en: "Cmd+Opt+Esc (Force Quit)",
        zh: "Cmd+Opt+Esc（强退）",
        vk: 0x1B,
        modifiers: MOD_META | MOD_ALT,
    },
    BuiltinShortcut {
        en: "F11 (Show desktop)",
        zh: "F11（显示桌面）",
        vk: 0x7A,
        modifiers: 0,
    },
    BuiltinShortcut {
        en: "Cmd+Q (Quit app)",
        zh: "Cmd+Q（退出应用）",
        vk: 0x51,
        modifiers: MOD_META,
    },
];

pub(crate) fn load_custom_shortcuts() -> Vec<CustomShortcut> {
    let Some(base) = std::env::var_os("LOCALAPPDATA") else {
        return Vec::new();
    };
    let path = std::path::PathBuf::from(base)
        .join("PiuLink")
        .join("Client")
        .join("custom_shortcuts.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            eprintln!(
                "PiuLink player: failed to read custom shortcuts ({}): {err}",
                path.display()
            );
            return Vec::new();
        }
    };
    match serde_json::from_str::<Vec<serde_json::Value>>(&text) {
        Ok(items) => {
            let mut parsed = Vec::new();
            let mut invalid_count = 0usize;
            for item in items {
                match serde_json::from_value::<CustomShortcut>(item) {
                    Ok(sc) if !sc.label.trim().is_empty() && sc.vk != 0 => {
                        parsed.push(sc);
                        if parsed.len() >= MAX_CUSTOM_SHORTCUTS {
                            break;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => invalid_count += 1,
                }
            }
            if invalid_count > 0 {
                eprintln!(
                    "PiuLink player: skipped {invalid_count} invalid custom shortcut entries in {}",
                    path.display()
                );
            }
            parsed
        }
        Err(err) => {
            eprintln!(
                "PiuLink player: custom shortcuts file is corrupted ({}): {err}",
                path.display()
            );
            Vec::new()
        }
    }
}

pub(crate) const DISPLAY_PENDING: i32 = 1;
pub(crate) const DISPLAY_APPLIED: i32 = 2;
pub(crate) const DISPLAY_FAILED: i32 = 3;
pub(crate) const REFRESH_DISPLAY_MENU: i32 = -1;
pub(super) const FIRST_DISPLAY_TOKEN: i32 = 1000;
pub(super) const MAX_DISPLAY_ITEMS: usize = 128;
pub(super) const MAX_DISPLAY_TITLE_BYTES: usize = 160;
const MAX_UNSHOWN_TOAST_AGE_MS: u64 = 30_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct DrawerLayout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub radius: i32,
    pub margin: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveToastSnapshot {
    pub revision: u64,
    pub message: String,
    pub duration_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToastDisplayMark {
    pub newly_shown: bool,
    pub remaining_ms: u64,
}

#[derive(Clone, Debug)]
struct ActiveToast {
    revision: u64,
    message: String,
    queued_at: Instant,
    first_shown_at: Option<Instant>,
    duration_ms: u64,
}

#[derive(Default)]
struct ToastSlot {
    next_revision: u64,
    active: Option<ActiveToast>,
}

impl ToastSlot {
    fn push_at(&mut self, message: impl Into<String>, duration_ms: u64, now: Instant) -> Option<u64> {
        let msg = message.into();
        if msg.trim().is_empty() {
            return None;
        }
        self.next_revision = self.next_revision.wrapping_add(1);
        if self.next_revision == 0 {
            self.next_revision = 1;
        }
        let revision = self.next_revision;
        self.active = Some(ActiveToast {
            revision,
            message: msg,
            queued_at: now,
            first_shown_at: None,
            duration_ms,
        });
        Some(revision)
    }

    fn push(&mut self, message: impl Into<String>, duration_ms: u64) -> Option<u64> {
        self.push_at(message, duration_ms, Instant::now())
    }

    /// Peeks the active toast without starting its visible display countdown.
    /// Expires toasts that have already exceeded their visible duration or sat
    /// unshown past the maximum queue age.
    fn peek_at(&mut self, now: Instant) -> Option<ActiveToastSnapshot> {
        let active = self.active.as_ref()?;
        if let Some(shown_at) = active.first_shown_at {
            if now.saturating_duration_since(shown_at) > Duration::from_millis(active.duration_ms) {
                self.active = None;
                return None;
            }
        } else if now.saturating_duration_since(active.queued_at)
            > Duration::from_millis(MAX_UNSHOWN_TOAST_AGE_MS)
        {
            self.active = None;
            return None;
        }
        Some(ActiveToastSnapshot {
            revision: active.revision,
            message: active.message.clone(),
            duration_ms: active.duration_ms,
        })
    }

    /// Marks the active toast matching `revision` as visibly displayed on a real frame,
    /// starting its expiry countdown on the first paint and returning the remaining duration.
    fn mark_displayed_at(&mut self, revision: u64, now: Instant) -> Option<ToastDisplayMark> {
        let active = self.active.as_mut()?;
        if active.revision != revision {
            return None;
        }
        let newly_shown = active.first_shown_at.is_none();
        let shown_at = *active.first_shown_at.get_or_insert(now);
        let elapsed = now.saturating_duration_since(shown_at);
        let duration = Duration::from_millis(active.duration_ms);
        if elapsed > duration {
            self.active = None;
            return None;
        }
        let remaining_ms = duration.saturating_sub(elapsed).as_millis() as u64;
        Some(ToastDisplayMark {
            newly_shown,
            remaining_ms,
        })
    }

    /// Legacy combined read+mark helper for FFI callers (`pl_client_stream_toast_active`).
    fn current_at(&mut self, now: Instant) -> Option<String> {
        let snap = self.peek_at(now)?;
        let _ = self.mark_displayed_at(snap.revision, now)?;
        Some(snap.message)
    }
}

static ACTIVE_TOAST: Mutex<ToastSlot> = Mutex::new(ToastSlot {
    next_revision: 0,
    active: None,
});

/// Computes the Plan B left-side floating Mist-Teal IDE glass drawer geometry:
/// - Operation logic: Left = menu/drawer, Right = shortcut rail.
/// - Standard/ultrawide desktop (`>= 920px`): 42% width clamped to `420..=560px`,
///   `22px` corner radius, `16px` floating margin (`20px` margin on `>= 1920px`).
/// - Narrow window (`< 920px`): 75% width with `12px` margin so controls stay readable.
pub fn compute_drawer_layout(window_width: i32, window_height: i32) -> DrawerLayout {
    let w = window_width.max(320);
    let h = window_height.max(240);
    let margin = if w >= 1920 {
        20
    } else if w < 920 {
        12
    } else {
        16
    };
    let drawer_w = if w < 920 {
        ((w * 75) / 100).min(w - margin * 2).max(260)
    } else {
        ((w * PLAN_B_DRAWER_WIDTH_PERCENT) / 100)
            .clamp(PLAN_B_DRAWER_MIN_WIDTH_PX, PLAN_B_DRAWER_MAX_WIDTH_PX)
            .min((w - margin * 2).max(PLAN_B_DRAWER_MIN_WIDTH_PX))
    };
    let drawer_h = (h - margin * 2).max(200);
    DrawerLayout {
        x: margin,
        y: margin,
        width: drawer_w,
        height: drawer_h,
        radius: PLAN_B_DRAWER_RADIUS_PX,
        margin,
    }
}

/// Computes the right-side shortcut rail geometry paired with the left-side menu drawer.
#[allow(dead_code)]
pub fn compute_shortcut_rail_layout(window_width: i32, window_height: i32) -> DrawerLayout {
    let w = window_width.max(320);
    let h = window_height.max(240);
    let margin = if w >= 1920 {
        20
    } else if w < 920 {
        12
    } else {
        16
    };
    let rail_w = PLAN_B_SHORTCUT_RAIL_WIDTH_PX.min((w - margin * 2).max(44));
    let rail_h = (h / 2).clamp(180, (h - margin * 2).max(180));
    DrawerLayout {
        x: (w - rail_w - margin).max(margin),
        y: ((h - rail_h) / 2).max(margin),
        width: rail_w,
        height: rail_h,
        radius: 16,
        margin,
    }
}

pub fn push_hot_apply_toast(message: impl Into<String>) {
    ACTIVE_TOAST
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .push(message, PLAN_B_TOAST_DURATION_MS);
}

pub fn peek_hot_apply_toast() -> Option<ActiveToastSnapshot> {
    ACTIVE_TOAST
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .peek_at(Instant::now())
}

pub fn mark_hot_apply_toast_displayed(revision: u64) -> Option<ToastDisplayMark> {
    ACTIVE_TOAST
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .mark_displayed_at(revision, Instant::now())
}

pub fn current_hot_apply_toast() -> Option<String> {
    ACTIVE_TOAST
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .current_at(Instant::now())
}

/// Computes and writes the Plan B left-side floating Mist-Teal IDE glass drawer layout.
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_drawer_layout(
    window_width: i32,
    window_height: i32,
    out: *mut DrawerLayout,
) -> bool {
    if out.is_null() {
        return false;
    }
    *out = compute_drawer_layout(window_width, window_height);
    true
}

/// Pushes a non-disconnecting hot-apply top toast pill (`2.2s` auto-fade).
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_toast_push(message_utf8: *const c_char) -> bool {
    if message_utf8.is_null() {
        return false;
    }
    let msg = CStr::from_ptr(message_utf8).to_string_lossy().into_owned();
    if msg.trim().is_empty() {
        return false;
    }
    push_hot_apply_toast(msg);
    true
}

/// Copies the active `2.2s` hot-apply toast pill message into `buf`, returning byte length (0 if none/expired).
#[no_mangle]
pub unsafe extern "C" fn pl_client_stream_toast_active(buf: *mut c_char, buf_len: usize) -> usize {
    let Some(msg) = current_hot_apply_toast() else {
        return 0;
    };
    let bytes = msg.as_bytes();
    if !buf.is_null() && buf_len > 0 {
        let copy_len = bytes.len().min(buf_len - 1);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), copy_len);
        *buf.add(copy_len) = 0;
    }
    bytes.len()
}

#[cfg(test)]
mod toast_tests {
    use super::*;

    #[test]
    fn toast_countdown_starts_on_first_visible_paint_and_lasts_full_duration() {
        let mut slot = ToastSlot::default();
        let queued_at = Instant::now();
        let rev = slot
            .push_at(
                "部分虚拟文件暂存失败（成功 0/1，失败 1）",
                PLAN_B_TOAST_DURATION_MS,
                queued_at,
            )
            .expect("toast pushed");

        // Peeking during waiting screen / narrow window / pre-paint must NOT start countdown.
        let peek_early = queued_at + Duration::from_secs(1);
        let snap = slot.peek_at(peek_early).expect("still pending");
        assert_eq!(snap.revision, rev);

        // Even 5 seconds later, the toast is still pending and has not expired.
        let first_paint = queued_at + Duration::from_secs(5);
        let snap = slot.peek_at(first_paint).expect("still pending before paint");
        assert_eq!(snap.revision, rev);
        let mark = slot
            .mark_displayed_at(rev, first_paint)
            .expect("marked displayed");
        assert!(mark.newly_shown);
        assert_eq!(mark.remaining_ms, PLAN_B_TOAST_DURATION_MS);

        // Still visible at the end of its full 2200ms visibility window.
        let at_edge = first_paint + Duration::from_millis(PLAN_B_TOAST_DURATION_MS);
        assert_eq!(
            slot.peek_at(at_edge).map(|s| s.message).as_deref(),
            Some("部分虚拟文件暂存失败（成功 0/1，失败 1）")
        );

        // Expires immediately after the full 2200ms visibility window.
        let expired = first_paint + Duration::from_millis(PLAN_B_TOAST_DURATION_MS + 1);
        assert_eq!(slot.peek_at(expired), None);
    }

    #[test]
    fn replacing_toast_advances_revision_and_ignores_stale_mark() {
        let mut slot = ToastSlot::default();
        let t0 = Instant::now();
        let rev_a = slot.push_at("Toast A", PLAN_B_TOAST_DURATION_MS, t0).unwrap();
        let rev_b = slot
            .push_at("Toast B", PLAN_B_TOAST_DURATION_MS, t0 + Duration::from_millis(100))
            .unwrap();
        assert_ne!(rev_a, rev_b);

        // Stale paint of rev_a must not start rev_b's countdown.
        assert!(slot
            .mark_displayed_at(rev_a, t0 + Duration::from_millis(200))
            .is_none());

        // rev_b still has its full duration when visibly painted at t0 + 3000ms.
        let mark_b = slot
            .mark_displayed_at(rev_b, t0 + Duration::from_millis(3000))
            .expect("rev_b marked");
        assert!(mark_b.newly_shown);
        assert_eq!(mark_b.remaining_ms, PLAN_B_TOAST_DURATION_MS);
    }
}
