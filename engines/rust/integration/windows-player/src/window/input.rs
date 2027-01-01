use super::{layout::map_pointer_to_video, local_clipboard, state::State};
use crate::system_keys::SystemKeys;
use piulink_windows_player::Input;
use std::collections::BTreeSet;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT},
    Graphics::Gdi::{InvalidateRect, ScreenToClient},
    UI::{
        Input::KeyboardAndMouse::{
            GetCapture, GetKeyState, ReleaseCapture, VK_CAPITAL, VK_CONTROL, VK_LCONTROL,
            VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
            VK_SHIFT,
        },
        WindowsAndMessaging::{
            GetCursorPos, GetForegroundWindow, IsIconic, LoadCursorW, PostMessageW, SetCursor,
            ShowWindow, IDC_ARROW, SW_MINIMIZE, WM_CLOSE,
        },
    },
};

impl State {
    pub(super) fn map_key(&self, source: u8, released: bool, modifiers: u8, flags: u8) {
        let mapped = self
            .key_mapping
            .borrow_mut()
            .map_event(source, !released, modifiers, flags);
        if mapped.send {
            self.enqueue(Input::Key {
                code: mapped.key,
                released,
                modifiers: mapped.modifiers,
                flags: mapped.flags,
            });
        }
    }

    pub(super) unsafe fn local_shortcut(
        &self,
        window: HWND,
        code: u8,
        modifiers: u8,
        released: bool,
        repeated: bool,
    ) -> bool {
        if released {
            return self.shortcut_keys.borrow_mut().remove(&code);
        }
        if self.shortcut_keys.borrow().contains(&code) {
            return true;
        }
        if !self.playing.get() || modifiers & 7 != 7 || self.keys.borrow().contains(&code) {
            return false;
        }
        if !matches!(
            code,
            b'M'
                | b'X'
                | b'S'
                | b'C'
                | b'D'
                | b'Q'
                | b'L'
                | b'V'
                | b'P'
                | b'W'
                | b'T'
                | b'1'..=b'9'
        ) {
            return false;
        }
        self.shortcut_keys.borrow_mut().insert(code);
        if !repeated {
            match code {
                b'M' => self.toggle_mouse_mode(window),
                b'X' => {
                    self.release_keys();
                    self.toggle_fullscreen(window);
                    super::state::save_display_mode_preference(if self.windowed.get().is_some() {
                        self.fullscreen_mode_name
                    } else {
                        "windowed"
                    });
                }
                b'P' => {
                    self.release_keys();
                    self.toggle_compact(window);
                }
                b'W' => self.toggle_view_only(window),
                b'T' => {
                    if self.is_frameless() {
                        let next = !self.show_toolbar.get();
                        self.show_toolbar.set(next);
                        super::wndproc::set_toolbar_pinned(window, next);
                    } else {
                        self.open_menu(window);
                    }
                }
                b'S' => {
                    self.controls.cycle_hud_mode();
                }
                b'C' if self.absolute.get() => self.toggle_cursor(),
                b'L' if self.compact.get().is_none() => {
                    self.pointer_region_override
                        .set(Some(!self.pointer_lock_requested()));
                    self.update_pointer_lock(window);
                }
                b'V' if !self.view_only() => {
                    self.release_keys();
                    if let Some(text) = local_clipboard::read(window) {
                        self.enqueue(Input::Text(text));
                    }
                }
                b'D' => {
                    self.release_keys();
                    ShowWindow(window, SW_MINIMIZE);
                }
                b'Q' => {
                    self.release_keys();
                    PostMessageW(window, WM_CLOSE, 0, 0);
                }
                b'1'..=b'9' => {
                    self.switch_display_by_index(window, (code - b'1') as usize);
                }
                _ => {}
            }
            InvalidateRect(window, null(), 0);
        }
        true
    }

    pub(super) fn sync_remote_cursor(&self) {
        let hide_remote =
            self.absolute.get() && !self.controls.cursor_hidden.load(Ordering::Relaxed);
        if hide_remote {
            if !self
                .controls
                .remote_cursor_hidden_acked
                .load(Ordering::Acquire)
                && self
                    .controls
                    .remote_cursor_hide_sent_ms
                    .load(Ordering::Acquire)
                    == 0
            {
                let now_ms = super::state::monotonic_now_ms().max(1);
                self.controls
                    .remote_cursor_hide_sent_ms
                    .store(now_ms, Ordering::Release);
                self.controls
                    .remote_cursor_hide_retries
                    .store(0, Ordering::Release);
            }
        } else {
            self.controls
                .remote_cursor_hide_sent_ms
                .store(0, Ordering::Release);
            self.controls
                .remote_cursor_hide_retries
                .store(0, Ordering::Release);
        }
        self.enqueue(Input::Extension {
            operation: 4,
            value: u32::from(hide_remote),
        });
    }

    pub(super) fn should_wait_for_remote_cursor_ack(&self) -> bool {
        if self
            .controls
            .remote_cursor_hidden_acked
            .load(Ordering::Acquire)
        {
            return false;
        }
        let sent_ms = self
            .controls
            .remote_cursor_hide_sent_ms
            .load(Ordering::Acquire);
        let retries = self
            .controls
            .remote_cursor_hide_retries
            .load(Ordering::Acquire);
        match super::state::cursor_ack_wait_decision(
            sent_ms,
            retries,
            super::state::monotonic_now_ms(),
        ) {
            super::state::CursorAckWaitDecision::Wait => true,
            super::state::CursorAckWaitDecision::Retry => {
                self.controls
                    .remote_cursor_hide_retries
                    .store(retries.saturating_add(1), Ordering::Release);
                self.enqueue(Input::Extension {
                    operation: 4,
                    value: 1,
                });
                true
            }
            super::state::CursorAckWaitDecision::FallbackShow => false,
        }
    }

    pub(super) unsafe fn set_mouse_mode(&self, window: HWND, absolute: bool) {
        self.auto_capture_escaped.set(false);
        self.release(window);
        self.absolute.set(absolute);
        if absolute {
            self.sync_remote_cursor();
            self.sync_auto_relative_mouse(window);
            self.update_pointer_lock(window);
            return;
        }
        self.controls.cursor_hidden.store(false, Ordering::Relaxed);
        self.sync_remote_cursor();
        if self.compact.get().is_none() && self.controls.focused.load(Ordering::Relaxed) {
            if let Some(video) = self.video_bounds(window) {
                self.relative_mouse.capture(window, video);
            }
        }
    }

    unsafe fn toggle_mouse_mode(&self, window: HWND) {
        self.set_mouse_mode(window, !self.absolute.get());
    }

    /// Automatically engages or releases raw `RelativeMouse` capture in desktop mouse mode
    /// whenever the remote host reports `SHAPE_RELATIVE_LOCK` (`shape == 14`, e.g. 3D games
    /// like Wuthering Waves / 鸣潮 that hide and lock the cursor). Works in both windowed
    /// and fullscreen player modes while honoring `Ctrl+Alt+Shift+Z` manual escape.
    pub(super) unsafe fn sync_auto_relative_mouse(&self, window: HWND) {
        if !self.absolute.get() {
            return;
        }
        let shape = self.controls.remote_cursor_shape.load(Ordering::Acquire);
        if shape != 14 {
            self.auto_capture_escaped.set(false);
            if self.relative_mouse.active() {
                self.relative_mouse.release();
                self.update_pointer_lock(window);
            }
            return;
        }
        if !self.playing.get()
            || self.stop.load(Ordering::Relaxed)
            || self.view_only()
            || self.compact.get().is_some()
            || self.menu_open.get()
            || self.pointer_lock_suspended.get()
            || self.auto_capture_escaped.get()
            || !self.controls.focused.load(Ordering::Relaxed)
            || IsIconic(window) != 0
            || GetForegroundWindow() != window
        {
            return;
        }
        if self.relative_mouse.active() {
            return;
        }
        let mut pt = POINT::default();
        let inside_active_video = GetCursorPos(&mut pt) != 0
            && ScreenToClient(window, &mut pt) != 0
            && self.video_point(window, (pt.x, pt.y))
            && !self.show_toolbar.get()
            && self.local_button(window, (pt.x, pt.y)) == crate::chrome::Button::None;
        if !inside_active_video {
            return;
        }
        if let Some(video) = self.video_bounds(window) {
            self.absolute_clip.release();
            if GetCapture() == window && self.buttons.borrow().is_empty() {
                ReleaseCapture();
            }
            if self.relative_mouse.capture(window, video) {
                self.mouse.set(None);
            }
        }
    }

    pub(super) unsafe fn toggle_cursor(&self) {
        let was_hidden = self
            .controls
            .cursor_hidden
            .fetch_xor(true, Ordering::Relaxed);
        self.sync_remote_cursor();
        SetCursor(if was_hidden {
            LoadCursorW(null_mut(), IDC_ARROW)
        } else {
            null_mut()
        });
    }

    pub(super) fn view_only(&self) -> bool {
        self.controls.view_only.load(Ordering::Relaxed)
    }

    pub(super) unsafe fn toggle_view_only(&self, window: HWND) {
        let now_view_only = !self.controls.view_only.fetch_xor(true, Ordering::Relaxed);
        if now_view_only {
            self.release(window);
        }
        self.update_system_keys(window);
        self.update_pointer_lock(window);
    }

    pub(super) unsafe fn update_system_keys(&self, window: HWND) {
        let target = if self.playing.get()
            && !self.view_only()
            && self.compact.get().is_none()
            && !self.stop.load(Ordering::Relaxed)
            && self.controls.focused.load(Ordering::Relaxed)
            && IsIconic(window) == 0
            && self
                .key_policy
                .get()
                .captures(self.windowed.get().is_some() || self.borderless_window.get().is_some())
        {
            window
        } else {
            null_mut()
        };
        let mut keys = self.system_keys.borrow_mut();
        if keys.is_none() && !target.is_null() {
            *keys = SystemKeys::start();
        }
        if let Some(keys) = keys.as_ref() {
            keys.set_owner(target);
        }
    }

    pub(super) fn suspend_system_keys(&self) {
        if let Some(keys) = self.system_keys.borrow().as_ref() {
            keys.set_owner(null_mut());
        }
    }

    pub(super) fn pointer_lock_requested(&self) -> bool {
        self.compact.get().is_none()
            && self
                .pointer_region_override
                .get()
                .unwrap_or(self.fullscreen_pointer_lock && self.windowed.get().is_some())
    }

    pub(super) unsafe fn update_pointer_lock(&self, window: HWND) {
        if self.relative_mouse.active() {
            return;
        }
        let video = if self.absolute.get()
            && !self.view_only()
            && self.playing.get()
            && !self.stop.load(Ordering::Relaxed)
            && self.pointer_lock_requested()
            && !self.pointer_lock_suspended.get()
            && self.controls.focused.load(Ordering::Relaxed)
            && IsIconic(window) == 0
        {
            self.video_bounds(window)
        } else {
            None
        };
        self.absolute_clip.update(window, video);
    }

    pub(super) fn release_keys(&self) {
        let held = std::mem::take(&mut *self.keys.borrow_mut());
        for code in ordered_release_keys(&held) {
            self.map_key(code, true, 0, 0);
        }
        self.key_mapping.borrow_mut().clear_held();
    }

    pub(super) fn release(&self, window: HWND) {
        unsafe {
            if GetCapture() == window {
                ReleaseCapture();
            }
            self.relative_mouse.release();
            self.absolute_clip.release();
        }
        self.release_keys();
        self.pointer_video_size.set(None);
        self.release_buttons();
        self.mouse.set(None);
    }

    pub(super) fn release_buttons(&self) {
        for button in std::mem::take(&mut *self.buttons.borrow_mut()) {
            self.enqueue(Input::Button {
                button,
                released: true,
            });
        }
    }

    pub(super) unsafe fn move_mouse(&self, window: HWND, (x, y): (i32, i32)) {
        if self.relative_mouse.active() {
            self.mouse.set(None);
            return;
        }
        if self.absolute.get() {
            if let Some((visible, zoomed)) = self.video_bounds_pair(window) {
                if let Some((px, py, width, height)) = map_pointer_to_video((x, y), visible, zoomed)
                {
                    self.enqueue(Input::Position {
                        x: px,
                        y: py,
                        width,
                        height,
                    });
                }
            }
        } else if let Some((previous_x, previous_y)) = self.mouse.get() {
            self.mouse.set(Some((x, y)));
            if (x, y) != (previous_x, previous_y) {
                self.enqueue(Input::Relative {
                    x: x - previous_x,
                    y: y - previous_y,
                });
            }
        }
    }
}

pub(super) unsafe fn modifiers() -> u8 {
    let pressed = |code| GetKeyState(i32::from(code)) < 0;
    u8::from(pressed(VK_SHIFT))
        | u8::from(pressed(VK_CONTROL)) << 1
        | u8::from(pressed(VK_MENU)) << 2
        | u8::from(pressed(VK_LWIN) || pressed(VK_RWIN)) << 3
}

pub(super) fn physical_virtual_key(code: u8, data: LPARAM) -> u8 {
    if (data >> 16) & 0xff == 0 {
        return code;
    }
    let extended = data & (1 << 24) != 0;
    match u16::from(code) {
        VK_SHIFT => (if (data >> 16) & 0xff == 0x36 {
            VK_RSHIFT
        } else {
            VK_LSHIFT
        }) as u8,
        VK_MENU => (if extended { VK_RMENU } else { VK_LMENU }) as u8,
        VK_CONTROL => (if extended { VK_RCONTROL } else { VK_LCONTROL }) as u8,
        _ => code,
    }
}

pub(super) fn tracked_modifier(code: u8) -> u8 {
    match u16::from(code) {
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT => 1,
        VK_CONTROL | VK_LCONTROL | VK_RCONTROL => 2,
        VK_MENU | VK_LMENU | VK_RMENU => 4,
        VK_LWIN | VK_RWIN => 8,
        _ => 0,
    }
}

/// Keys that should never forward OS key-repeat keydowns to the remote host.
/// Suppressing auto-repeat on `VK_CAPITAL` prevents macOS Caps Lock / input-source
/// toggling from flipping repeatedly and becoming inverted; suppressing auto-repeat
/// on modifier keys prevents redundant modifier floods on macOS `CGEvent` flags.
pub(super) fn is_non_repeating_key(code: u8) -> bool {
    u16::from(code) == VK_CAPITAL || tracked_modifier(code) != 0
}

/// Computes accurate Moonlight modifier bits for a key event, ensuring:
/// - Intercepted `VK_LWIN`/`VK_RWIN` down (where `GetKeyState` is 0 because `WH_KEYBOARD_LL`
///   swallowed it) carries META (`0x08`) so macOS Command shortcuts work cleanly.
/// - Releasing a modifier clears its bit unless the sibling L/R modifier is still held.
pub(super) fn compute_key_modifiers(
    raw_modifiers: u8,
    tracked_keys: &BTreeSet<u8>,
    code: u8,
    released: bool,
    alt_context: bool,
    from_system_key: bool,
) -> u8 {
    let mut mods = raw_modifiers;
    if from_system_key && alt_context {
        mods |= 4;
    }
    let remaining_tracked = tracked_keys
        .iter()
        .copied()
        .filter(|&k| !(released && k == code))
        .map(tracked_modifier)
        .fold(0u8, |left, right| left | right);
    mods |= remaining_tracked & 8;
    let key_mod = tracked_modifier(code);
    if key_mod != 0 {
        if released {
            if remaining_tracked & key_mod == 0 {
                mods &= !key_mod;
            }
        } else {
            mods |= key_mod;
        }
    }
    mods
}

/// Orders held keys for clean release (e.g. on fullscreen transition or focus loss):
/// regular keys are released before modifiers so macOS never observes stray unmodified
/// key-ups or stuck Command/Control/Option/Shift modifiers.
pub(super) fn ordered_release_keys(held: &BTreeSet<u8>) -> Vec<u8> {
    let mut regular = Vec::new();
    let mut modifiers = Vec::new();
    for &code in held {
        if tracked_modifier(code) != 0 {
            modifiers.push(code);
        } else {
            regular.push(code);
        }
    }
    regular.extend(modifiers);
    regular
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn non_repeating_keys_include_caps_lock_and_all_modifiers() {
        assert!(is_non_repeating_key(VK_CAPITAL as u8));
        assert!(is_non_repeating_key(VK_LWIN as u8));
        assert!(is_non_repeating_key(VK_RWIN as u8));
        assert!(is_non_repeating_key(VK_LCONTROL as u8));
        assert!(is_non_repeating_key(VK_RCONTROL as u8));
        assert!(is_non_repeating_key(VK_LMENU as u8));
        assert!(is_non_repeating_key(VK_LSHIFT as u8));
        assert!(!is_non_repeating_key(b'A'));
    }

    #[test]
    fn win_and_ctrl_modifiers_are_accurate_for_macos_command_and_control() {
        let mut tracked = BTreeSet::new();
        // Intercepted VK_LWIN down via SYSTEM_KEY (GetKeyState returns 0): must carry META (8).
        let down_mods = compute_key_modifiers(0x10, &tracked, VK_LWIN as u8, false, false, true);
        assert_eq!(down_mods & 8, 8);
        tracked.insert(VK_LWIN as u8);

        // Pressing 'C' while VK_LWIN is tracked (Cmd+C on macOS): carries META (8).
        let c_mods = compute_key_modifiers(0, &tracked, b'C', false, false, false);
        assert_eq!(c_mods & 8, 8);

        // Releasing VK_LWIN when no other Win key is held: META bit must clear to 0.
        let up_mods = compute_key_modifiers(0x18, &tracked, VK_LWIN as u8, true, false, true);
        assert_eq!(up_mods & 8, 0);

        // If VK_RWIN is also held, releasing VK_LWIN keeps META (8) set.
        tracked.insert(VK_RWIN as u8);
        let up_with_rwin = compute_key_modifiers(0x18, &tracked, VK_LWIN as u8, true, false, true);
        assert_eq!(up_with_rwin & 8, 8);

        // VK_LCONTROL down sets CTRL (2), up clears CTRL (2).
        let ctrl_down =
            compute_key_modifiers(0, &BTreeSet::new(), VK_LCONTROL as u8, false, false, false);
        assert_eq!(ctrl_down & 2, 2);
        let mut ctrl_tracked = BTreeSet::new();
        ctrl_tracked.insert(VK_LCONTROL as u8);
        let ctrl_up =
            compute_key_modifiers(2, &ctrl_tracked, VK_LCONTROL as u8, true, false, false);
        assert_eq!(ctrl_up & 2, 0);
    }

    #[test]
    fn ordered_release_keys_releases_regular_keys_before_modifiers() {
        let mut held = BTreeSet::new();
        held.insert(VK_LCONTROL as u8);
        held.insert(VK_LWIN as u8);
        held.insert(VK_CAPITAL as u8);
        held.insert(b'A');
        let ordered = ordered_release_keys(&held);
        let pos_a = ordered.iter().position(|&k| k == b'A').unwrap();
        let pos_caps = ordered.iter().position(|&k| k == VK_CAPITAL as u8).unwrap();
        let pos_win = ordered.iter().position(|&k| k == VK_LWIN as u8).unwrap();
        let pos_ctrl = ordered.iter().position(|&k| k == VK_LCONTROL as u8).unwrap();
        assert!(pos_a < pos_win && pos_a < pos_ctrl);
        assert!(pos_caps < pos_win && pos_caps < pos_ctrl);
    }
}
