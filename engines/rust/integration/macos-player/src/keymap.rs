//! macOS CGKeyCode (kVK_*) -> Windows VK keycode translation & player hotkeys.

use piulink_client_engine::key_mapping::KeyMappingTable;

pub const MOD_SHIFT: i32 = 0x01;
pub const MOD_CTRL: i32 = 0x02;
pub const MOD_ALT: i32 = 0x04;
pub const MOD_META: i32 = 0x08;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerHotkey {
    Quit,
    ToggleStats,
    ToggleFullscreen,
    ToggleMouseCapture,
    /// 0-based remote display index (`0..=8` for `Ctrl+Option+Shift+1..9`).
    SelectDisplay(u8),
    /// Step viewport zoom up (`Ctrl+Option+Shift+=` / Numpad `+`).
    ZoomIn,
    /// Step viewport zoom down (`Ctrl+Option+Shift+-` / Numpad `-`).
    ZoomOut,
    /// Reset viewport zoom to `100%` (`Ctrl+Option+Shift+0` / Numpad `0`).
    ZoomReset,
}

/// Detect player hotkeys from macOS virtual keycodes:
/// - `Ctrl+Option+Shift+{Q,S,F,Z,1..9,0,=,-}`
/// - macOS-native `Ctrl+Cmd+F` (`⌃⌘F`) for toggling fullscreen
pub fn detect_hotkey(keycode: u16, modifiers: i32) -> Option<PlayerHotkey> {
    // Standard macOS fullscreen shortcut: Ctrl+Cmd+F (without Option/Shift).
    if keycode == 0x03 && modifiers == (MOD_CTRL | MOD_META) {
        return Some(PlayerHotkey::ToggleFullscreen);
    }
    let required = MOD_CTRL | MOD_ALT | MOD_SHIFT;
    if (modifiers & required) != required || (modifiers & MOD_META) != 0 {
        return None;
    }
    match keycode {
        0x0C => Some(PlayerHotkey::Quit),               // kVK_ANSI_Q
        0x01 => Some(PlayerHotkey::ToggleStats),        // kVK_ANSI_S
        0x03 => Some(PlayerHotkey::ToggleFullscreen),   // kVK_ANSI_F
        0x06 => Some(PlayerHotkey::ToggleMouseCapture), // kVK_ANSI_Z
        0x12 | 0x53 => Some(PlayerHotkey::SelectDisplay(0)), // kVK_ANSI_1 / Keypad1
        0x13 | 0x54 => Some(PlayerHotkey::SelectDisplay(1)), // kVK_ANSI_2 / Keypad2
        0x14 | 0x55 => Some(PlayerHotkey::SelectDisplay(2)), // kVK_ANSI_3 / Keypad3
        0x15 | 0x56 => Some(PlayerHotkey::SelectDisplay(3)), // kVK_ANSI_4 / Keypad4
        0x17 | 0x57 => Some(PlayerHotkey::SelectDisplay(4)), // kVK_ANSI_5 / Keypad5
        0x16 | 0x58 => Some(PlayerHotkey::SelectDisplay(5)), // kVK_ANSI_6 / Keypad6
        0x1A | 0x59 => Some(PlayerHotkey::SelectDisplay(6)), // kVK_ANSI_7 / Keypad7
        0x1C | 0x5B => Some(PlayerHotkey::SelectDisplay(7)), // kVK_ANSI_8 / Keypad8
        0x19 | 0x5C => Some(PlayerHotkey::SelectDisplay(8)), // kVK_ANSI_9 / Keypad9
        0x18 | 0x45 => Some(PlayerHotkey::ZoomIn),           // kVK_ANSI_Equal / KeypadPlus
        0x1B | 0x4E => Some(PlayerHotkey::ZoomOut),          // kVK_ANSI_Minus / KeypadMinus
        0x1D | 0x52 => Some(PlayerHotkey::ZoomReset),        // kVK_ANSI_0 / Keypad0
        _ => None,
    }
}

/// Decision for a macOS key event after checking local player hotkeys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HotkeyKeyDecision {
    /// Local hotkey triggered on key-down (or repeatable zoom step).
    Trigger(PlayerHotkey),
    /// Repeat of a non-repeatable local hotkey or paired key-up of a locally consumed key.
    Swallow,
    /// Regular key event to forward to the remote host.
    Forward,
}

/// Tracks keycodes whose `keyDown` was consumed by a local player hotkey so that
/// their paired `keyUp` (and any lingering repeats if modifiers are released first)
/// is swallowed locally instead of leaking an unpaired key-up to the remote host.
#[derive(Default, Debug)]
pub struct LocalHotkeyTracker {
    consumed_keycodes: std::collections::HashSet<u16>,
}

impl LocalHotkeyTracker {
    pub fn on_key_event(
        &mut self,
        keycode: u16,
        is_down: bool,
        modifiers: i32,
        is_repeat: bool,
    ) -> HotkeyKeyDecision {
        if is_down {
            if let Some(hk) = detect_hotkey(keycode, modifiers) {
                self.consumed_keycodes.insert(keycode);
                if is_repeat && !matches!(hk, PlayerHotkey::ZoomIn | PlayerHotkey::ZoomOut) {
                    return HotkeyKeyDecision::Swallow;
                }
                return HotkeyKeyDecision::Trigger(hk);
            }
            if is_repeat && self.consumed_keycodes.contains(&keycode) {
                return HotkeyKeyDecision::Swallow;
            }
            self.consumed_keycodes.remove(&keycode);
            HotkeyKeyDecision::Forward
        } else if self.consumed_keycodes.remove(&keycode) {
            HotkeyKeyDecision::Swallow
        } else {
            HotkeyKeyDecision::Forward
        }
    }

    pub fn clear(&mut self) {
        self.consumed_keycodes.clear();
    }
}

/// Returns true when a macOS `flagsChanged` event for Caps Lock (`kVK_CapsLock = 0x39`)
/// represents a genuine Caps Lock state flip rather than a macOS ABC/CJK input-source
/// switch tap (where `NSEventModifierFlagCapsLock` does not change).
pub const fn caps_lock_toggle_should_emit(prev_caps_on: bool, next_caps_on: bool) -> bool {
    prev_caps_on != next_caps_on
}

/// Returns true if `vk` is one of the 8 left/right modifier virtual keys (`0x8000 | VK_*`).
pub const fn is_modifier_vk(vk: i16) -> bool {
    let raw = (vk as u16) & 0x7FFF;
    matches!(raw, 0xA0 | 0xA1 | 0xA2 | 0xA3 | 0xA4 | 0xA5 | 0x5B | 0x5C)
}

/// Maps macOS virtual keycode (Carbon `kVK_*`) to Windows Virtual-Key code
/// with Moonlight's `0x8000` prefix flag (`0x8000 | vk`).
pub fn mac_keycode_to_moonlight_vk(keycode: u16) -> Option<i16> {
    let vk: u16 = match keycode {
        // Letters (ANSI layout)
        0x00 => 0x41, // A
        0x0B => 0x42, // B
        0x08 => 0x43, // C
        0x02 => 0x44, // D
        0x0E => 0x45, // E
        0x03 => 0x46, // F
        0x05 => 0x47, // G
        0x04 => 0x48, // H
        0x22 => 0x49, // I
        0x26 => 0x4A, // J
        0x28 => 0x4B, // K
        0x25 => 0x4C, // L
        0x2E => 0x4D, // M
        0x2D => 0x4E, // N
        0x1F => 0x4F, // O
        0x23 => 0x50, // P
        0x0C => 0x51, // Q
        0x0F => 0x52, // R
        0x01 => 0x53, // S
        0x11 => 0x54, // T
        0x20 => 0x55, // U
        0x09 => 0x56, // V
        0x0D => 0x57, // W
        0x07 => 0x58, // X
        0x10 => 0x59, // Y
        0x06 => 0x5A, // Z

        // Top-row digits
        0x1D => 0x30, // 0
        0x12 => 0x31, // 1
        0x13 => 0x32, // 2
        0x14 => 0x33, // 3
        0x15 => 0x34, // 4
        0x17 => 0x35, // 5
        0x16 => 0x36, // 6
        0x1A => 0x37, // 7
        0x1C => 0x38, // 8
        0x19 => 0x39, // 9

        // Punctuation & symbols
        0x1B => 0xBD, // Minus
        0x18 => 0xBB, // Equal
        0x21 => 0xDB, // LeftBracket
        0x1E => 0xDD, // RightBracket
        0x2A => 0xDC, // Backslash
        0x29 => 0xBA, // Semicolon
        0x27 => 0xDE, // Quote
        0x32 => 0xC0, // Grave
        0x2B => 0xBC, // Comma
        0x2F => 0xBE, // Period
        0x2C => 0xBF, // Slash

        // Whitespace / editing / navigation
        0x24 => 0x0D, // Return
        0x30 => 0x09, // Tab
        0x31 => 0x20, // Space
        0x33 => 0x08, // Delete (Backspace)
        0x35 => 0x1B, // Escape
        0x75 => 0x2E, // ForwardDelete
        0x73 => 0x24, // Home
        0x77 => 0x23, // End
        0x74 => 0x21, // PageUp
        0x79 => 0x22, // PageDown
        0x7B => 0x25, // LeftArrow
        0x7C => 0x27, // RightArrow
        0x7D => 0x28, // DownArrow
        0x7E => 0x26, // UpArrow

        // Function keys
        0x7A => 0x70, // F1
        0x78 => 0x71, // F2
        0x63 => 0x72, // F3
        0x76 => 0x73, // F4
        0x60 => 0x74, // F5
        0x61 => 0x75, // F6
        0x62 => 0x76, // F7
        0x64 => 0x77, // F8
        0x65 => 0x78, // F9
        0x6D => 0x79, // F10
        0x67 => 0x7A, // F11
        0x6F => 0x7B, // F12

        // Modifiers
        0x38 => 0xA0, // LShift
        0x3C => 0xA1, // RShift
        0x3B => 0xA2, // LControl
        0x3E => 0xA3, // RControl
        0x3A => 0xA4, // LOption (LAlt)
        0x3D => 0xA5, // ROption (RAlt)
        0x37 => 0x5B, // LCommand (LWin)
        0x36 => 0x5C, // RCommand (RWin)
        0x39 => 0x14, // CapsLock

        // Numpad
        0x52 => 0x60, // Numpad 0
        0x53 => 0x61, // Numpad 1
        0x54 => 0x62, // Numpad 2
        0x55 => 0x63, // Numpad 3
        0x56 => 0x64, // Numpad 4
        0x57 => 0x65, // Numpad 5
        0x58 => 0x66, // Numpad 6
        0x59 => 0x67, // Numpad 7
        0x5B => 0x68, // Numpad 8
        0x5C => 0x69, // Numpad 9
        0x41 => 0x6E, // Numpad Decimal
        0x43 => 0x6A, // Numpad Multiply
        0x45 => 0x6B, // Numpad Plus
        0x4E => 0x6D, // Numpad Minus
        0x4B => 0x6F, // Numpad Divide
        0x4C => 0x0D, // Numpad Enter

        _ => return None,
    };
    Some((0x8000u16 | vk) as i16)
}

/// Remapped Moonlight keyboard event ready to transmit via `session::send_keyboard_input`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemappedKeyEvent {
    pub moonlight_vk: i16,
    pub action: i8,
    pub modifiers: i8,
    pub flags: i8,
}

/// Translates a physical macOS `CGKeyCode` to Windows VK and applies arbitrary hardware
/// key remapping via `KeyMappingTable`.
///
/// Callers must run `LocalHotkeyTracker::on_key_event` on the **physical** keycode and
/// modifiers BEFORE calling this function so local macOS player hotkeys never break.
pub fn translate_and_remap_key(
    table: &mut KeyMappingTable,
    keycode: u16,
    is_down: bool,
    modifiers: i32,
) -> Option<RemappedKeyEvent> {
    let raw_vk = mac_keycode_to_moonlight_vk(keycode)?;
    let source_vk = ((raw_vk as u16) & 0x00FF) as u8;
    let mapped = table.map_event(source_vk, is_down, (modifiers & 0xFF) as u8, 0);
    if !mapped.send {
        return None;
    }
    Some(RemappedKeyEvent {
        moonlight_vk: (0x8000u16 | u16::from(mapped.key)) as i16,
        action: if is_down { 0x03 } else { 0x04 },
        modifiers: mapped.modifiers as i8,
        flags: mapped.flags as i8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_common_mac_keycodes() {
        assert_eq!(mac_keycode_to_moonlight_vk(0x00), Some((0x8000 | 0x41) as i16)); // A
        assert_eq!(mac_keycode_to_moonlight_vk(0x24), Some((0x8000 | 0x0D) as i16)); // Return
        assert_eq!(mac_keycode_to_moonlight_vk(0x35), Some((0x8000 | 0x1B) as i16)); // Escape
        assert_eq!(mac_keycode_to_moonlight_vk(0x7E), Some((0x8000 | 0x26) as i16)); // Up
    }

    #[test]
    fn detects_ctrl_alt_shift_hotkeys() {
        let mods = MOD_CTRL | MOD_ALT | MOD_SHIFT;
        assert_eq!(detect_hotkey(0x0C, mods), Some(PlayerHotkey::Quit));
        assert_eq!(detect_hotkey(0x01, mods), Some(PlayerHotkey::ToggleStats));
        assert_eq!(detect_hotkey(0x03, mods), Some(PlayerHotkey::ToggleFullscreen));
        assert_eq!(detect_hotkey(0x06, mods), Some(PlayerHotkey::ToggleMouseCapture));
        assert_eq!(detect_hotkey(0x0C, MOD_CTRL), None);
    }

    #[test]
    fn detects_ctrl_option_shift_display_hotkeys_1_to_9_without_hijacking_regular_chords() {
        let mods = MOD_CTRL | MOD_ALT | MOD_SHIFT;
        let top_row = [
            (0x12u16, 0u8),
            (0x13, 1),
            (0x14, 2),
            (0x15, 3),
            (0x17, 4),
            (0x16, 5),
            (0x1A, 6),
            (0x1C, 7),
            (0x19, 8),
        ];
        for (kc, expected_idx) in top_row {
            assert_eq!(
                detect_hotkey(kc, mods),
                Some(PlayerHotkey::SelectDisplay(expected_idx))
            );
            // Regular remote shortcuts must pass straight through to the remote desktop.
            assert_eq!(detect_hotkey(kc, 0), None);
            assert_eq!(detect_hotkey(kc, MOD_CTRL), None);
            assert_eq!(detect_hotkey(kc, MOD_ALT), None);
            assert_eq!(detect_hotkey(kc, MOD_META), None);
            assert_eq!(detect_hotkey(kc, MOD_CTRL | MOD_SHIFT), None);
            assert_eq!(detect_hotkey(kc, mods | MOD_META), None);
        }
        // Numpad 1..9 also map cleanly when Ctrl+Option+Shift are held.
        assert_eq!(detect_hotkey(0x53, mods), Some(PlayerHotkey::SelectDisplay(0)));
        assert_eq!(detect_hotkey(0x5C, mods), Some(PlayerHotkey::SelectDisplay(8)));
        // Digit 0 resets viewport zoom rather than selecting a display.
        assert_eq!(detect_hotkey(0x1D, mods), Some(PlayerHotkey::ZoomReset));
        assert_eq!(detect_hotkey(0x52, mods), Some(PlayerHotkey::ZoomReset));
        assert_eq!(detect_hotkey(0x18, mods), Some(PlayerHotkey::ZoomIn));
        assert_eq!(detect_hotkey(0x45, mods), Some(PlayerHotkey::ZoomIn));
        assert_eq!(detect_hotkey(0x1B, mods), Some(PlayerHotkey::ZoomOut));
        assert_eq!(detect_hotkey(0x4E, mods), Some(PlayerHotkey::ZoomOut));
        // Regular zoom chords (e.g. Cmd+=, Ctrl+0) must pass through to the remote host.
        assert_eq!(detect_hotkey(0x18, MOD_META), None);
        assert_eq!(detect_hotkey(0x1B, MOD_CTRL), None);
        assert_eq!(detect_hotkey(0x1D, MOD_CTRL), None);
    }

    #[test]
    fn detects_macos_native_ctrl_cmd_f_fullscreen_without_swallowing_remote_find_chords() {
        assert_eq!(
            detect_hotkey(0x03, MOD_CTRL | MOD_META),
            Some(PlayerHotkey::ToggleFullscreen)
        );
        // Remote Find / Search shortcuts must never be swallowed.
        assert_eq!(detect_hotkey(0x03, MOD_CTRL), None);
        assert_eq!(detect_hotkey(0x03, MOD_META), None);
        assert_eq!(detect_hotkey(0x03, MOD_CTRL | MOD_SHIFT), None);
        assert_eq!(detect_hotkey(0x03, MOD_META | MOD_SHIFT), None);
        assert_eq!(detect_hotkey(0x03, MOD_META | MOD_ALT), None);
        assert_eq!(
            detect_hotkey(0x03, MOD_CTRL | MOD_META | MOD_SHIFT),
            None
        );
        assert_eq!(detect_hotkey(0x03, MOD_CTRL | MOD_META | MOD_ALT), None);
    }

    #[test]
    fn maps_caps_lock_control_and_command_modifiers_consistently() {
        // Control -> VK_LCONTROL / VK_RCONTROL
        assert_eq!(mac_keycode_to_moonlight_vk(0x3B), Some((0x8000 | 0xA2) as i16));
        assert_eq!(mac_keycode_to_moonlight_vk(0x3E), Some((0x8000 | 0xA3) as i16));
        // Command -> VK_LWIN / VK_RWIN (Meta)
        assert_eq!(mac_keycode_to_moonlight_vk(0x37), Some((0x8000 | 0x5B) as i16));
        assert_eq!(mac_keycode_to_moonlight_vk(0x36), Some((0x8000 | 0x5C) as i16));
        // Option -> VK_LMENU / VK_RMENU (Alt)
        assert_eq!(mac_keycode_to_moonlight_vk(0x3A), Some((0x8000 | 0xA4) as i16));
        assert_eq!(mac_keycode_to_moonlight_vk(0x3D), Some((0x8000 | 0xA5) as i16));
        // Shift -> VK_LSHIFT / VK_RSHIFT
        assert_eq!(mac_keycode_to_moonlight_vk(0x38), Some((0x8000 | 0xA0) as i16));
        assert_eq!(mac_keycode_to_moonlight_vk(0x3C), Some((0x8000 | 0xA1) as i16));
        // Caps Lock -> VK_CAPITAL
        let caps_vk = mac_keycode_to_moonlight_vk(0x39).unwrap();
        assert_eq!(caps_vk, (0x8000 | 0x14) as i16);
        assert!(!is_modifier_vk(caps_vk));

        for kc in [0x38u16, 0x3C, 0x3B, 0x3E, 0x3A, 0x3D, 0x37, 0x36] {
            assert!(is_modifier_vk(mac_keycode_to_moonlight_vk(kc).unwrap()));
        }

        // Caps Lock only emits a remote toggle tap when state actually flips
        // (ignoring macOS ABC/CJK input-source-switch taps where Caps Lock stays off).
        assert!(!caps_lock_toggle_should_emit(false, false));
        assert!(caps_lock_toggle_should_emit(false, true));
        assert!(caps_lock_toggle_should_emit(true, false));
        assert!(!caps_lock_toggle_should_emit(true, true));
    }

    #[test]
    fn local_hotkey_tracker_swallows_repeats_and_paired_key_ups() {
        let mut tracker = LocalHotkeyTracker::default();
        let zoom_mods = MOD_CTRL | MOD_ALT | MOD_SHIFT;

        // Ctrl+Cmd+F triggers once on initial DOWN, ignores key repeats, and swallows paired UP
        // even after the user releases Ctrl+Cmd first.
        assert_eq!(
            tracker.on_key_event(0x03, true, MOD_CTRL | MOD_META, false),
            HotkeyKeyDecision::Trigger(PlayerHotkey::ToggleFullscreen)
        );
        assert_eq!(
            tracker.on_key_event(0x03, true, MOD_CTRL | MOD_META, true),
            HotkeyKeyDecision::Swallow
        );
        assert_eq!(
            tracker.on_key_event(0x03, true, 0, true),
            HotkeyKeyDecision::Swallow
        );
        assert_eq!(
            tracker.on_key_event(0x03, false, 0, false),
            HotkeyKeyDecision::Swallow
        );
        // Subsequent normal 'F' press/release forwards cleanly.
        assert_eq!(
            tracker.on_key_event(0x03, true, 0, false),
            HotkeyKeyDecision::Forward
        );
        assert_eq!(
            tracker.on_key_event(0x03, false, 0, false),
            HotkeyKeyDecision::Forward
        );

        // Local zoom hotkeys (Ctrl+Alt+Shift+=/-/0) swallow their paired keyUp.
        for (kc, expected, repeatable) in [
            (0x18u16, PlayerHotkey::ZoomIn, true),
            (0x1Bu16, PlayerHotkey::ZoomOut, true),
            (0x1Du16, PlayerHotkey::ZoomReset, false),
        ] {
            assert_eq!(
                tracker.on_key_event(kc, true, zoom_mods, false),
                HotkeyKeyDecision::Trigger(expected)
            );
            assert_eq!(
                tracker.on_key_event(kc, true, zoom_mods, true),
                if repeatable {
                    HotkeyKeyDecision::Trigger(expected)
                } else {
                    HotkeyKeyDecision::Swallow
                }
            );
            assert_eq!(
                tracker.on_key_event(kc, false, zoom_mods, false),
                HotkeyKeyDecision::Swallow
            );
            // A stray second UP is not swallowed once consumed.
            assert_eq!(
                tracker.on_key_event(kc, false, 0, false),
                HotkeyKeyDecision::Forward
            );
        }

        // Focus loss clears tracked consumed keycodes.
        assert_eq!(
            tracker.on_key_event(0x03, true, MOD_CTRL | MOD_META, false),
            HotkeyKeyDecision::Trigger(PlayerHotkey::ToggleFullscreen)
        );
        tracker.clear();
        assert_eq!(
            tracker.on_key_event(0x03, false, 0, false),
            HotkeyKeyDecision::Forward
        );
    }

    #[test]
    fn command_c_with_ctrl_cmd_swap_sends_ctrl_c_while_preserving_physical_hotkeys() {
        use piulink_client_engine::key_mapping::{
            MODIFIER_CTRL, MODIFIER_META, VK_LCONTROL, VK_LWIN,
        };

        let mut tracker = LocalHotkeyTracker::default();
        let mut table = KeyMappingTable::from_spec("91=162,162=91");

        // Physical Ctrl+Cmd+F still triggers fullscreen BEFORE remapping.
        assert_eq!(
            tracker.on_key_event(0x03, true, MOD_CTRL | MOD_META, false),
            HotkeyKeyDecision::Trigger(PlayerHotkey::ToggleFullscreen)
        );
        assert_eq!(
            tracker.on_key_event(0x03, false, 0, false),
            HotkeyKeyDecision::Swallow
        );
        // Physical Ctrl+Option+Shift+Q still triggers Quit BEFORE remapping.
        assert_eq!(
            tracker.on_key_event(0x0C, true, MOD_CTRL | MOD_ALT | MOD_SHIFT, false),
            HotkeyKeyDecision::Trigger(PlayerHotkey::Quit)
        );
        assert_eq!(
            tracker.on_key_event(0x0C, false, 0, false),
            HotkeyKeyDecision::Swallow
        );

        // Press physical Left Command (kVK_Command = 0x37) -> sends VK_LCONTROL + MODIFIER_CTRL.
        let cmd_down = translate_and_remap_key(&mut table, 0x37, true, MOD_META).unwrap();
        assert_eq!(cmd_down.moonlight_vk, (0x8000u16 | u16::from(VK_LCONTROL)) as i16);
        assert_eq!(cmd_down.action, 0x03);
        assert_eq!((cmd_down.modifiers as u8) & 0x0F, MODIFIER_CTRL);

        // Press physical 'C' (kVK_ANSI_C = 0x08) while Command is held -> sends 'C' + MODIFIER_CTRL.
        let c_down = translate_and_remap_key(&mut table, 0x08, true, MOD_META).unwrap();
        assert_eq!(c_down.moonlight_vk, (0x8000u16 | u16::from(b'C')) as i16);
        assert_eq!(c_down.action, 0x03);
        assert_eq!((c_down.modifiers as u8) & 0x0F, MODIFIER_CTRL);

        let c_up = translate_and_remap_key(&mut table, 0x08, false, MOD_META).unwrap();
        assert_eq!(c_up.moonlight_vk, (0x8000u16 | u16::from(b'C')) as i16);
        assert_eq!(c_up.action, 0x04);
        assert_eq!((c_up.modifiers as u8) & 0x0F, MODIFIER_CTRL);

        let cmd_up = translate_and_remap_key(&mut table, 0x37, false, 0).unwrap();
        assert_eq!(cmd_up.moonlight_vk, (0x8000u16 | u16::from(VK_LCONTROL)) as i16);
        assert_eq!(cmd_up.action, 0x04);
        assert_eq!((cmd_up.modifiers as u8) & 0x0F, 0);

        // Physical Left Control (0x3B) -> sends VK_LWIN + MODIFIER_META.
        let ctrl_down = translate_and_remap_key(&mut table, 0x3B, true, MOD_CTRL).unwrap();
        assert_eq!(ctrl_down.moonlight_vk, (0x8000u16 | u16::from(VK_LWIN)) as i16);
        assert_eq!((ctrl_down.modifiers as u8) & 0x0F, MODIFIER_META);
    }

    #[test]
    fn arbitrary_key_swap_and_caps_lock_to_ctrl_remap_cleanly() {
        use piulink_client_engine::key_mapping::{MODIFIER_CTRL, VK_LCONTROL};

        // Swap A(65) <-> B(66) and map CapsLock(20) -> Ctrl(L)(162)
        let mut table = KeyMappingTable::from_spec("65=66,66=65,20=162");

        // Physical A (kVK_ANSI_A = 0x00) -> remote B
        let a_down = translate_and_remap_key(&mut table, 0x00, true, 0).unwrap();
        assert_eq!(a_down.moonlight_vk, (0x8000u16 | u16::from(b'B')) as i16);
        assert_eq!(a_down.action, 0x03);
        let a_up = translate_and_remap_key(&mut table, 0x00, false, 0).unwrap();
        assert_eq!(a_up.moonlight_vk, (0x8000u16 | u16::from(b'B')) as i16);
        assert_eq!(a_up.action, 0x04);

        // Physical B (kVK_ANSI_B = 0x0B) -> remote A
        let b_down = translate_and_remap_key(&mut table, 0x0B, true, 0).unwrap();
        assert_eq!(b_down.moonlight_vk, (0x8000u16 | u16::from(b'A')) as i16);
        let b_up = translate_and_remap_key(&mut table, 0x0B, false, 0).unwrap();
        assert_eq!(b_up.moonlight_vk, (0x8000u16 | u16::from(b'A')) as i16);

        // Physical Caps Lock (kVK_CapsLock = 0x39) -> remote VK_LCONTROL + MODIFIER_CTRL
        let caps_down = translate_and_remap_key(&mut table, 0x39, true, 0).unwrap();
        assert_eq!(caps_down.moonlight_vk, (0x8000u16 | u16::from(VK_LCONTROL)) as i16);
        assert_eq!((caps_down.modifiers as u8) & 0x0F, MODIFIER_CTRL);

        // Focus loss / modifier reset clears held state so subsequent key-up does not fire.
        table.clear_held();
        assert_eq!(translate_and_remap_key(&mut table, 0x39, false, 0), None);
    }
}
