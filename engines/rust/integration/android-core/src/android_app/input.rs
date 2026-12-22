//! Pure-Rust Android input state machines & translators:
//! - `TouchpadTapClassifier` (1:1 port of `TouchpadTapClassifier.java`)
//! - `RelativeMouseMotion` (1:1 port of `RelativeMouseMotion.java`)
//! - `TouchpadDelta` (1:1 port of `TouchpadDelta.java`)
//! - `translate_android_keycode` (1:1 port of `KeyboardTranslator.translateKeyCode`)
//! - `HeldRemoteKeys` (1:1 port of `HeldRemoteKeys.java`)

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum TapButton {
    None,
    Left,
    Right,
}

#[allow(clippy::too_many_arguments)]
pub fn classify_touchpad_tap(
    action_index: i32,
    maximum_pointer_count: i32,
    pointer_count_before_up: i32,
    gesture_was_cancelled: bool,
    gesture_moved: bool,
    gesture_dragged: bool,
    gesture_scrolled: bool,
    within_tap_bounds: bool,
    elapsed_ms: i64,
    tap_timeout_ms: i64,
) -> TapButton {
    if gesture_was_cancelled
        || gesture_moved
        || gesture_dragged
        || gesture_scrolled
        || !within_tap_bounds
        || elapsed_ms > tap_timeout_ms
    {
        return TapButton::None;
    }

    if maximum_pointer_count == 2 {
        return if pointer_count_before_up == 2 {
            TapButton::Right
        } else {
            TapButton::None
        };
    }

    if maximum_pointer_count == 1 && action_index == 0 {
        return TapButton::Left;
    }

    TapButton::None
}

#[derive(Debug, Clone)]
pub struct RelativeMouseMotion {
    device_id: i32,
    remainder_x: f64,
    remainder_y: f64,
    x: i16,
    y: i16,
}

impl Default for RelativeMouseMotion {
    fn default() -> Self {
        Self {
            device_id: i32::MIN,
            remainder_x: 0.0,
            remainder_y: 0.0,
            x: 0,
            y: 0,
        }
    }
}

impl RelativeMouseMotion {
    pub fn update(&mut self, source_device_id: i32, dx: f32, dy: f32) -> (i16, i16) {
        if source_device_id != self.device_id {
            self.reset();
            self.device_id = source_device_id;
        }
        let clean_dx = if dx.is_nan() || dx.is_infinite() {
            0.0
        } else {
            dx as f64
        };
        let clean_dy = if dy.is_nan() || dy.is_infinite() {
            0.0
        } else {
            dy as f64
        };
        let total_x = (self.remainder_x + clean_dx).clamp(i16::MIN as f64, i16::MAX as f64);
        let total_y = (self.remainder_y + clean_dy).clamp(i16::MIN as f64, i16::MAX as f64);
        self.x = total_x as i16;
        self.y = total_y as i16;
        self.remainder_x = total_x - self.x as f64;
        self.remainder_y = total_y - self.y as f64;
        (self.x, self.y)
    }

    pub fn reset(&mut self) {
        self.device_id = i32::MIN;
        self.remainder_x = 0.0;
        self.remainder_y = 0.0;
        self.x = 0;
        self.y = 0;
    }
}

#[derive(Debug, Clone, Default)]
pub struct TouchpadDelta {
    remainder: f64,
}

impl TouchpadDelta {
    pub fn move_delta(&mut self, distance: i32, scale: f64) -> i16 {
        if distance == 0 {
            return 0;
        }
        let exact = (distance as f64) * scale + self.remainder;
        let pixels = exact.round() as i64;
        self.remainder = exact - (pixels as f64);
        pixels.clamp(i16::MIN as i64, i16::MAX as i64) as i16
    }

    pub fn reset(&mut self) {
        self.remainder = 0.0;
    }
}

#[derive(Debug, Clone, Default)]
pub struct HeldRemoteKeys {
    keys: HashMap<u64, (i16, i8)>,
}

impl HeldRemoteKeys {
    fn id(device: i32, source: i32) -> u64 {
        ((device as u32 as u64) << 32) | (source as u32 as u64)
    }

    pub fn press(&mut self, device: i32, source: i32, key: i16, modifier: i8) -> bool {
        let id = Self::id(device, source);
        if self.keys.contains_key(&id) {
            return false;
        }
        let first = !self.contains(key);
        self.keys.insert(id, (key, modifier));
        first
    }

    pub fn release(&mut self, device: i32, source: i32, key: i16) -> bool {
        let removed = self.keys.remove(&Self::id(device, source));
        matches!(removed, Some((k, _)) if k == key) && !self.contains(key)
    }

    pub fn contains(&self, key: i16) -> bool {
        self.keys.values().any(|&(k, _)| k == key)
    }

    pub fn modifiers(&self) -> i8 {
        self.keys.values().fold(0i8, |acc, &(_, m)| acc | m)
    }

    pub fn clear(&mut self) {
        self.keys.clear();
    }
}

/// 1:1 port of `KeyboardTranslator.translateKeyCode(int keycode)` using Android `KeyEvent.KEYCODE_*` constants.
pub fn translate_android_keycode(keycode: i32) -> i16 {
    const KEY_PREFIX: u16 = 0x8000;
    let translated: u16 = match keycode {
        // KEYCODE_0 (7) ..= KEYCODE_9 (16)
        7..=16 => (keycode - 7 + 48) as u16,
        // KEYCODE_A (29) ..= KEYCODE_Z (54)
        29..=54 => (keycode - 29 + 65) as u16,
        // KEYCODE_NUMPAD_0 (144) ..= KEYCODE_NUMPAD_9 (153)
        144..=153 => (keycode - 144 + 96) as u16,
        // KEYCODE_F1 (131) ..= KEYCODE_F12 (142)
        131..=142 => (keycode - 131 + 112) as u16,
        // KEYCODE_F13 (298) ..= KEYCODE_F24 (309) (Android 14+)
        298..=309 => (keycode - 298 + 124) as u16,
        57 => 0xA4,  // ALT_LEFT
        58 => 0xA5,  // ALT_RIGHT
        73 => 0xDC,  // BACKSLASH
        115 => 20,   // CAPS_LOCK
        28 => 12,    // CLEAR
        55 => 0xBC,  // COMMA
        113 => 0xA2, // CTRL_LEFT
        114 => 0xA3, // CTRL_RIGHT
        67 => 8,     // DEL (Backspace)
        66 | 160 => 0x0D, // ENTER | NUMPAD_ENTER
        81 | 70 | 161 => 0xBB, // PLUS | EQUALS | NUMPAD_EQUALS
        111 => 27,   // ESCAPE
        112 => 0x2E, // FORWARD_DEL
        124 => 0x2D, // INSERT
        71 => 0xDB,  // LEFT_BRACKET
        117 => 0x5B, // META_LEFT
        118 => 0x5C, // META_RIGHT
        82 => 0x5D,  // MENU
        69 => 0xBD,  // MINUS
        123 => 35,   // MOVE_END
        122 => 36,   // MOVE_HOME
        143 => 144,  // NUM_LOCK
        93 => 34,    // PAGE_DOWN
        92 => 33,    // PAGE_UP
        56 => 0xBE,  // PERIOD
        72 => 0xDD,  // RIGHT_BRACKET
        116 => 145,  // SCROLL_LOCK
        74 => 0xBA,  // SEMICOLON
        59 => 0xA0,  // SHIFT_LEFT
        60 => 0xA1,  // SHIFT_RIGHT
        76 => 0xBF,  // SLASH
        62 => 32,    // SPACE
        120 => 0x2C, // SYSRQ / PRINTSCREEN
        61 => 9,     // TAB
        21 => 37,    // DPAD_LEFT
        22 => 39,    // DPAD_RIGHT
        19 => 38,    // DPAD_UP
        20 => 40,    // DPAD_DOWN
        68 => 192,   // GRAVE
        75 => 0xDE,  // APOSTROPHE
        121 => 19,   // BREAK / PAUSE
        154 => 0x6F, // NUMPAD_DIVIDE
        155 => 0x6A, // NUMPAD_MULTIPLY
        156 => 0x6D, // NUMPAD_SUBTRACT
        157 => 0x6B, // NUMPAD_ADD
        159 => 0x6C, // NUMPAD_COMMA
        158 => 0x6E, // NUMPAD_DOT
        _ => return 0,
    };
    (KEY_PREFIX | translated) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_classifier_matches_java() {
        assert_eq!(
            classify_touchpad_tap(0, 1, 1, false, false, false, false, true, 100, 250),
            TapButton::Left
        );
        assert_eq!(
            classify_touchpad_tap(0, 2, 2, false, false, false, false, true, 100, 250),
            TapButton::Right
        );
        assert_eq!(
            classify_touchpad_tap(0, 2, 1, false, false, false, false, true, 100, 250),
            TapButton::None
        );
    }

    #[test]
    fn relative_mouse_accumulates_subpixels() {
        let mut m = RelativeMouseMotion::default();
        assert_eq!(m.update(1, 0.4, 0.6), (0, 0));
        assert_eq!(m.update(1, 0.4, 0.6), (0, 1));
        assert_eq!(m.update(1, 0.4, 0.0), (1, 0));
    }

    #[test]
    fn keycode_translation_matches_java() {
        let prefixed = |vk: u16| (0x8000u16 | vk) as i16;

        // Legacy JVM KeyboardMappingTranslationTest extended keys (all 7 assertions):
        assert_eq!(translate_android_keycode(29), prefixed(0x41)); // KEYCODE_A
        assert_eq!(translate_android_keycode(151), prefixed(0x67)); // KEYCODE_NUMPAD_7
        assert_eq!(translate_android_keycode(160), prefixed(0x0D)); // KEYCODE_NUMPAD_ENTER
        assert_eq!(translate_android_keycode(298), prefixed(0x7C)); // KEYCODE_F13
        assert_eq!(translate_android_keycode(309), prefixed(0x87)); // KEYCODE_F24
        assert_eq!(translate_android_keycode(120), prefixed(0x2C)); // KEYCODE_SYSRQ
        assert_eq!(translate_android_keycode(0), 0); // KEYCODE_UNKNOWN
    }

    #[test]
    fn keycode_translation_covers_all_53_arms_and_unknowns() {
        let prefixed = |vk: u16| (0x8000u16 | vk) as i16;

        // Arm 1: KEYCODE_0 (7) ..= KEYCODE_9 (16) -> 48..=57
        for (i, keycode) in (7..=16).enumerate() {
            assert_eq!(
                translate_android_keycode(keycode),
                prefixed(48 + i as u16),
                "digit keycode {keycode}"
            );
        }

        // Arm 2: KEYCODE_A (29) ..= KEYCODE_Z (54) -> 65..=90
        for (i, keycode) in (29..=54).enumerate() {
            assert_eq!(
                translate_android_keycode(keycode),
                prefixed(65 + i as u16),
                "letter keycode {keycode}"
            );
        }

        // Arm 3: KEYCODE_NUMPAD_0 (144) ..= KEYCODE_NUMPAD_9 (153) -> 96..=105
        for (i, keycode) in (144..=153).enumerate() {
            assert_eq!(
                translate_android_keycode(keycode),
                prefixed(96 + i as u16),
                "numpad digit keycode {keycode}"
            );
        }

        // Arm 4: KEYCODE_F1 (131) ..= KEYCODE_F12 (142) -> 112..=123
        for (i, keycode) in (131..=142).enumerate() {
            assert_eq!(
                translate_android_keycode(keycode),
                prefixed(112 + i as u16),
                "F1-F12 keycode {keycode}"
            );
        }

        // Arm 5: KEYCODE_F13 (298) ..= KEYCODE_F24 (309) -> 124..=135
        for (i, keycode) in (298..=309).enumerate() {
            assert_eq!(
                translate_android_keycode(keycode),
                prefixed(124 + i as u16),
                "F13-F24 keycode {keycode}"
            );
        }

        // Arms 6..=52: all 47 discrete & multi-pattern arms (including every alias).
        let discrete_cases: &[(i32, u16, &str)] = &[
            (57, 0xA4, "ALT_LEFT"),
            (58, 0xA5, "ALT_RIGHT"),
            (73, 0xDC, "BACKSLASH"),
            (115, 20, "CAPS_LOCK"),
            (28, 12, "CLEAR"),
            (55, 0xBC, "COMMA"),
            (113, 0xA2, "CTRL_LEFT"),
            (114, 0xA3, "CTRL_RIGHT"),
            (67, 8, "DEL"),
            (66, 0x0D, "ENTER"),
            (160, 0x0D, "NUMPAD_ENTER"),
            (81, 0xBB, "PLUS"),
            (70, 0xBB, "EQUALS"),
            (161, 0xBB, "NUMPAD_EQUALS"),
            (111, 27, "ESCAPE"),
            (112, 0x2E, "FORWARD_DEL"),
            (124, 0x2D, "INSERT"),
            (71, 0xDB, "LEFT_BRACKET"),
            (117, 0x5B, "META_LEFT"),
            (118, 0x5C, "META_RIGHT"),
            (82, 0x5D, "MENU"),
            (69, 0xBD, "MINUS"),
            (123, 35, "MOVE_END"),
            (122, 36, "MOVE_HOME"),
            (143, 144, "NUM_LOCK"),
            (93, 34, "PAGE_DOWN"),
            (92, 33, "PAGE_UP"),
            (56, 0xBE, "PERIOD"),
            (72, 0xDD, "RIGHT_BRACKET"),
            (116, 145, "SCROLL_LOCK"),
            (74, 0xBA, "SEMICOLON"),
            (59, 0xA0, "SHIFT_LEFT"),
            (60, 0xA1, "SHIFT_RIGHT"),
            (76, 0xBF, "SLASH"),
            (62, 32, "SPACE"),
            (120, 0x2C, "SYSRQ"),
            (61, 9, "TAB"),
            (21, 37, "DPAD_LEFT"),
            (22, 39, "DPAD_RIGHT"),
            (19, 38, "DPAD_UP"),
            (20, 40, "DPAD_DOWN"),
            (68, 192, "GRAVE"),
            (75, 0xDE, "APOSTROPHE"),
            (121, 19, "BREAK"),
            (154, 0x6F, "NUMPAD_DIVIDE"),
            (155, 0x6A, "NUMPAD_MULTIPLY"),
            (156, 0x6D, "NUMPAD_SUBTRACT"),
            (157, 0x6B, "NUMPAD_ADD"),
            (159, 0x6C, "NUMPAD_COMMA"),
            (158, 0x6E, "NUMPAD_DOT"),
        ];
        for &(keycode, expected_vk, name) in discrete_cases {
            assert_eq!(
                translate_android_keycode(keycode),
                prefixed(expected_vk),
                "discrete keycode {name} ({keycode})"
            );
        }

        // Arm 53: wildcard fallback returns 0 for unknown/unmapped & out-of-range keycodes.
        for unknown in [
            i32::MIN,
            -1,
            0,   // KEYCODE_UNKNOWN
            6,   // just below KEYCODE_0
            17,  // just above KEYCODE_9
            18,  // just below DPAD_UP
            23,  // DPAD_CENTER (unmapped)
            27,  // just below CLEAR
            130, // just below F1
            162, // just above NUMPAD_EQUALS
            297, // just below F13
            310, // just above F24
            9999,
            i32::MAX,
        ] {
            assert_eq!(
                translate_android_keycode(unknown),
                0,
                "unknown keycode {unknown} should return 0"
            );
        }
    }

    #[test]
    fn held_remote_keys_tracks_refcount_and_modifiers() {
        let mut held = HeldRemoteKeys::default();
        assert!(held.press(1, 59, 0x80A0u16 as i16, 0x01));
        assert!(!held.press(1, 59, 0x80A0u16 as i16, 0x01)); // duplicate press same owner
        assert!(!held.press(2, 60, 0x80A0u16 as i16, 0x01)); // second keyboard shares key
        assert_eq!(held.modifiers(), 0x01);
        assert!(!held.release(1, 59, 0x80A0u16 as i16));
        assert!(held.release(2, 60, 0x80A0u16 as i16));
        assert_eq!(held.modifiers(), 0);
    }

    #[test]
    fn held_remote_keys_clear_scenarios() {
        let shift = 0x80A0u16 as i16;
        let ctrl = 0x80A2u16 as i16;
        let alt = 0x80A4u16 as i16;
        let key_a = 0x8041u16 as i16;
        let key_c = 0x8043u16 as i16;

        let mut held = HeldRemoteKeys::default();

        // 1. Empty state clear is a safe no-op.
        held.clear();
        assert_eq!(held.modifiers(), 0);
        assert!(!held.contains(ctrl));
        assert!(!held.release(3, 113, ctrl));

        // 2. Hold multiple modifiers (including shared physical + virtual shortcut owner)
        //    and multiple regular keys.
        assert!(held.press(1, 59, shift, 0x01));
        assert!(held.press(3, 113, ctrl, 0x02));
        assert!(!held.press(-9, 113, ctrl, 0x02)); // shortcut owner shares Ctrl
        assert!(held.press(3, 57, alt, 0x04));
        assert!(held.press(3, 29, key_a, 0x00));
        assert!(held.press(3, 31, key_c, 0x00));
        assert_eq!(held.modifiers(), 0x07);
        assert!(held.contains(shift));
        assert!(held.contains(ctrl));
        assert!(held.contains(alt));
        assert!(held.contains(key_a));
        assert!(held.contains(key_c));

        // Shortcut release does not lift physical Ctrl before clear.
        assert!(!held.release(-9, 113, ctrl));
        assert!(held.contains(ctrl));
        assert_eq!(held.modifiers(), 0x07);

        // 3. Focus loss / clear releases all held modifiers & regular keys at once.
        held.clear();
        assert_eq!(held.modifiers(), 0);
        assert!(!held.contains(shift));
        assert!(!held.contains(ctrl));
        assert!(!held.contains(alt));
        assert!(!held.contains(key_a));
        assert!(!held.contains(key_c));

        // 4. Subsequent / repeated releases after clear return false (no double release).
        assert!(!held.release(1, 59, shift));
        assert!(!held.release(3, 113, ctrl));
        assert!(!held.release(3, 57, alt));
        assert!(!held.release(3, 29, key_a));
        assert!(!held.release(3, 31, key_c));
        assert!(!held.release(3, 113, ctrl)); // repeated release

        // Repeated clear on empty state remains safe.
        held.clear();
        assert_eq!(held.modifiers(), 0);

        // 5. Re-pressing after clear behaves as a fresh press.
        assert!(held.press(3, 113, ctrl, 0x02));
        assert!(held.contains(ctrl));
        assert_eq!(held.modifiers(), 0x02);
        assert!(held.release(3, 113, ctrl));
        assert!(!held.contains(ctrl));
        assert_eq!(held.modifiers(), 0);
    }
}
