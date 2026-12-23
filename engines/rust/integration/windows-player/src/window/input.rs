use super::{local_clipboard, state::State};
use crate::system_keys::SystemKeys;
use piulink_windows_player::Input;
use std::ptr::{null, null_mut};
use std::sync::atomic::Ordering;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::Gdi::InvalidateRect,
    UI::{
        Input::KeyboardAndMouse::{
            GetCapture, GetKeyState, ReleaseCapture, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
            VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            IsIconic, LoadCursorW, PostMessageW, SetCursor, ShowWindow, IDC_ARROW, SW_MINIMIZE,
            WM_CLOSE,
        },
    },
};

impl State {
    pub(super) fn map_key(&self, source: u8, released: bool, modifiers: u8, flags: u8) {
        if let Some(event) = self
            .mapping
            .borrow_mut()
            .event(source, !released, modifiers, flags)
        {
            self.enqueue(Input::Key {
                code: event.key,
                released,
                modifiers: event.modifiers,
                flags: event.flags,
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
            b'M' | b'X' | b'S' | b'C' | b'D' | b'Q' | b'L' | b'V' | b'P' | b'W'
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
                    super::state::save_display_mode_preference(self.windowed.get().is_some());
                }
                b'P' => {
                    self.release_keys();
                    self.toggle_compact(window);
                }
                b'W' => self.toggle_view_only(window),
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
                _ => {}
            }
            InvalidateRect(window, null(), 0);
        }
        true
    }

    pub(super) fn sync_remote_cursor(&self) {
        let hide_remote =
            self.absolute.get() && !self.controls.cursor_hidden.load(Ordering::Relaxed);
        self.enqueue(Input::Extension {
            operation: 4,
            value: u32::from(hide_remote),
        });
    }

    unsafe fn toggle_mouse_mode(&self, window: HWND) {
        self.release(window);
        let absolute = !self.absolute.get();
        self.absolute.set(absolute);
        if absolute {
            self.sync_remote_cursor();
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
            && self.key_policy.get().captures(self.windowed.get().is_some())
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

    fn release_keys(&self) {
        for code in std::mem::take(&mut *self.keys.borrow_mut()) {
            self.map_key(code, true, 0, 0);
        }
        self.mapping.borrow_mut().clear();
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
        if self.absolute.get() && !self.relative_mouse.active() {
            if let Some(ratio) = self.video_bounds(window) {
                if x >= ratio.left && x < ratio.right && y >= ratio.top && y < ratio.bottom {
                    self.enqueue(Input::Position {
                        x: x - ratio.left,
                        y: y - ratio.top,
                        width: ratio.right - ratio.left,
                        height: ratio.bottom - ratio.top,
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
