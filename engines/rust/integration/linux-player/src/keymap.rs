use piulink_client_app::key_mapping::KeyMappingTable;
use std::collections::HashSet;

/// Moonlight keyboard protocol constants.
pub const KEY_ACTION_DOWN: i8 = 0x03;
pub const KEY_ACTION_UP: i8 = 0x04;
pub const KEY_PREFIX: u16 = 0x8000;

pub const MODIFIER_SHIFT: u8 = 0x01;
pub const MODIFIER_CTRL: u8 = 0x02;
pub const MODIFIER_ALT: u8 = 0x04;
pub const MODIFIER_META: u8 = 0x08;

/// Moonlight mouse protocol constants.
pub const BUTTON_ACTION_PRESS: i8 = 0x07;
pub const BUTTON_ACTION_RELEASE: i8 = 0x08;
pub const BUTTON_LEFT: i8 = 0x01;
pub const BUTTON_MIDDLE: i8 = 0x02;
pub const BUTTON_RIGHT: i8 = 0x03;
pub const BUTTON_X1: i8 = 0x04;
pub const BUTTON_X2: i8 = 0x05;

/// X11 modifier mask bits (`XKeyEvent.state`).
pub const X11_SHIFT_MASK: u32 = 1 << 0;
pub const X11_CONTROL_MASK: u32 = 1 << 2;
pub const X11_MOD1_MASK: u32 = 1 << 3; // Alt
pub const X11_MOD4_MASK: u32 = 1 << 6; // Super / Meta

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerHotkey {
    Quit,
    ToggleStats,
    ToggleFullscreen,
    ToggleMouseCapture,
    /// Switches to the 1-based remote display slot (`1..=9`).
    SelectDisplay(u8),
    /// Increases client-side viewport zoom (`100% -> 125% -> 150% -> 200%`).
    ZoomIn,
    /// Decreases client-side viewport zoom (`200% -> 150% -> 125% -> 100%`).
    ZoomOut,
    /// Resets client-side viewport zoom to `100%`.
    ZoomReset,
}

/// Converts X11 `state` bitmask into Moonlight modifier flags.
pub fn x11_state_to_modifiers(state: u32) -> u8 {
    let mut mods = 0u8;
    if state & X11_SHIFT_MASK != 0 {
        mods |= MODIFIER_SHIFT;
    }
    if state & X11_CONTROL_MASK != 0 {
        mods |= MODIFIER_CTRL;
    }
    if state & X11_MOD1_MASK != 0 {
        mods |= MODIFIER_ALT;
    }
    if state & X11_MOD4_MASK != 0 {
        mods |= MODIFIER_META;
    }
    mods
}

/// Checks for Moonlight/PiuLink hotkeys (`F11` for fullscreen, `Ctrl+Alt+Shift+<key>`).
pub fn detect_hotkey(keysym: u32, modifiers: u8) -> Option<PlayerHotkey> {
    if keysym == 0xFFC8 && (modifiers & (MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_META)) == 0 {
        return Some(PlayerHotkey::ToggleFullscreen);
    }
    let chord = MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_SHIFT;
    if modifiers & chord != chord {
        return None;
    }
    match keysym {
        0x0071 | 0x0051 => Some(PlayerHotkey::Quit),               // q / Q
        0x0073 | 0x0053 => Some(PlayerHotkey::ToggleStats),        // s / S
        0x0066 | 0x0046 => Some(PlayerHotkey::ToggleFullscreen),   // f / F
        0x007A | 0x005A | 0x006D | 0x004D => Some(PlayerHotkey::ToggleMouseCapture), // z / Z / m / M
        0x0031..=0x0039 => Some(PlayerHotkey::SelectDisplay((keysym - 0x0030) as u8)), // 1..=9
        0xFFB1..=0xFFB9 => Some(PlayerHotkey::SelectDisplay((keysym - 0xFFB0) as u8)), // KP_1..=KP_9
        0x0021 => Some(PlayerHotkey::SelectDisplay(1)), // ! (Shift+1)
        0x0040 => Some(PlayerHotkey::SelectDisplay(2)), // @ (Shift+2)
        0x0023 => Some(PlayerHotkey::SelectDisplay(3)), // # (Shift+3)
        0x0024 => Some(PlayerHotkey::SelectDisplay(4)), // $ (Shift+4)
        0x0025 => Some(PlayerHotkey::SelectDisplay(5)), // % (Shift+5)
        0x005E => Some(PlayerHotkey::SelectDisplay(6)), // ^ (Shift+6)
        0x0026 => Some(PlayerHotkey::SelectDisplay(7)), // & (Shift+7)
        0x002A => Some(PlayerHotkey::SelectDisplay(8)), // * (Shift+8)
        0x0028 => Some(PlayerHotkey::SelectDisplay(9)), // ( (Shift+9)
        0x003D | 0x002B | 0xFFAB => Some(PlayerHotkey::ZoomIn),    // = / + / KP_Add
        0x002D | 0x005F | 0xFFAD => Some(PlayerHotkey::ZoomOut),   // - / _ / KP_Subtract
        0x0030 | 0x0029 | 0xFFB0 => Some(PlayerHotkey::ZoomReset), // 0 / ) / KP_0
        _ => None,
    }
}

/// Maps an X11 KeySym (`u32`) to a Windows Virtual-Key code (`u8`) for Moonlight/PiuLink.
pub fn x11_keysym_to_vk(keysym: u32) -> Option<u8> {
    match keysym {
        // Letters a-z / A-Z -> VK_A..=VK_Z (0x41..=0x5A)
        0x0061..=0x007A => Some((keysym - 0x0061 + 0x41) as u8),
        0x0041..=0x005A => Some(keysym as u8),
        // Digits 0-9 -> VK_0..=VK_9 (0x30..=0x39)
        0x0030..=0x0039 => Some(keysym as u8),

        // Shifted symbols on US layout -> base VK
        0x0021 => Some(0x31), // !
        0x0040 => Some(0x32), // @
        0x0023 => Some(0x33), // #
        0x0024 => Some(0x34), // $
        0x0025 => Some(0x35), // %
        0x005E => Some(0x36), // ^
        0x0026 => Some(0x37), // &
        0x002A => Some(0x38), // *
        0x0028 => Some(0x39), // (
        0x0029 => Some(0x30), // )

        // Whitespace & punctuation
        0x0020 => Some(0x20), // Space
        0x002D | 0x005F => Some(0xBD), // - _  VK_OEM_MINUS
        0x003D | 0x002B => Some(0xBB), // = +  VK_OEM_PLUS
        0x005B | 0x007B => Some(0xDB), // [ {  VK_OEM_4
        0x005D | 0x007D => Some(0xDD), // ] }  VK_OEM_6
        0x005C | 0x007C => Some(0xDC), // \ |  VK_OEM_5
        0x003B | 0x003A => Some(0xBA), // ; :  VK_OEM_1
        0x0027 | 0x0022 => Some(0xDE), // ' "  VK_OEM_7
        0x0060 | 0x007E => Some(0xC0), // ` ~  VK_OEM_3
        0x002C | 0x003C => Some(0xBC), // , <  VK_OEM_COMMA
        0x002E | 0x003E => Some(0xBE), // . >  VK_OEM_PERIOD
        0x002F | 0x003F => Some(0xBF), // / ?  VK_OEM_2

        // Control & editing keys
        0xFF08 => Some(0x08), // BackSpace
        0xFF09 => Some(0x09), // Tab
        0xFF0D => Some(0x0D), // Return
        0xFF13 => Some(0x13), // Pause
        0xFF14 => Some(0x91), // Scroll_Lock
        0xFF1B => Some(0x1B), // Escape
        0xFFFF => Some(0x2E), // Delete
        0xFF50 => Some(0x24), // Home
        0xFF51 => Some(0x25), // Left
        0xFF52 => Some(0x26), // Up
        0xFF53 => Some(0x27), // Right
        0xFF54 => Some(0x28), // Down
        0xFF55 => Some(0x21), // Page_Up
        0xFF56 => Some(0x22), // Page_Down
        0xFF57 => Some(0x23), // End
        0xFF61 => Some(0x2C), // Print
        0xFF63 => Some(0x2D), // Insert
        0xFF67 => Some(0x5D), // Menu / Apps
        0xFF7F => Some(0x90), // Num_Lock

        // Function keys F1..=F12
        0xFFBE..=0xFFC9 => Some((keysym - 0xFFBE + 0x70) as u8),

        // Modifiers
        0xFFE1 => Some(0xA0), // Shift_L -> VK_LSHIFT
        0xFFE2 => Some(0xA1), // Shift_R -> VK_RSHIFT
        0xFFE3 => Some(0xA2), // Control_L -> VK_LCONTROL
        0xFFE4 => Some(0xA3), // Control_R -> VK_RCONTROL
        0xFFE5 => Some(0x14), // Caps_Lock -> VK_CAPITAL
        0xFFE9 => Some(0xA4), // Alt_L -> VK_LMENU
        0xFFEA => Some(0xA5), // Alt_R -> VK_RMENU
        0xFFEB => Some(0x5B), // Super_L -> VK_LWIN
        0xFFEC => Some(0x5C), // Super_R -> VK_RWIN

        // Keypad
        0xFF8D => Some(0x0D), // KP_Enter
        0xFFAA => Some(0x6A), // KP_Multiply
        0xFFAB => Some(0x6B), // KP_Add
        0xFFAD => Some(0x6D), // KP_Subtract
        0xFFAE => Some(0x6E), // KP_Decimal
        0xFFAF => Some(0x6F), // KP_Divide
        0xFFB0..=0xFFB9 => Some((keysym - 0xFFB0 + 0x60) as u8), // KP_0..=KP_9

        _ => None,
    }
}

/// Encodes a Windows Virtual-Key into the Moonlight `i16` key code (`0x8000 | vk`).
pub fn encode_moonlight_key(vk: u8) -> i16 {
    (KEY_PREFIX | u16::from(vk)) as i16
}

/// Output of hardware key remapping ready for `session::send_keyboard_input`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RemappedKeyEvent {
    pub vk_moonlight: i16,
    pub action: i8,
    pub modifiers: i8,
    pub flags: i8,
}

/// Remaps a physical key event through `KeyMappingTable` and updates `held_keys`.
///
/// Local PiuLink hotkeys (`detect_hotkey`) must already have been checked on the physical
/// keysym/modifiers before calling this function.
pub fn remap_key_event(
    table: &mut KeyMappingTable,
    vk_moonlight: i16,
    action: i8,
    modifiers: u8,
    held_keys: &mut HashSet<i16>,
    view_only: bool,
) -> Option<RemappedKeyEvent> {
    let source_vk = ((vk_moonlight as u16) & 0x00FF) as u8;
    if action == KEY_ACTION_DOWN {
        if view_only {
            return None;
        }
        let mapped = table.map_event(source_vk, true, modifiers, 0);
        if !mapped.send {
            return None;
        }
        let out_vk = encode_moonlight_key(mapped.key);
        held_keys.insert(out_vk);
        Some(RemappedKeyEvent {
            vk_moonlight: out_vk,
            action: KEY_ACTION_DOWN,
            modifiers: mapped.modifiers as i8,
            flags: mapped.flags as i8,
        })
    } else {
        let mapped = table.map_event(source_vk, false, modifiers, 0);
        if !mapped.send {
            return None;
        }
        let out_vk = encode_moonlight_key(mapped.key);
        // Only release keys that were actually sent DOWN to the remote host,
        // preventing unpaired KEY_ACTION_UP leaks (e.g. from local hotkeys).
        if held_keys.remove(&out_vk) {
            Some(RemappedKeyEvent {
                vk_moonlight: out_vk,
                action: KEY_ACTION_UP,
                modifiers: mapped.modifiers as i8,
                flags: mapped.flags as i8,
            })
        } else {
            None
        }
    }
}

/// Maps an X11 mouse button number (1..9) to either a Moonlight mouse button or scroll delta.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum X11ButtonAction {
    MouseButton(i8),
    ScrollVertical(i16),
    ScrollHorizontal(i16),
}

pub fn map_x11_button(button: u32) -> Option<X11ButtonAction> {
    match button {
        1 => Some(X11ButtonAction::MouseButton(BUTTON_LEFT)),
        2 => Some(X11ButtonAction::MouseButton(BUTTON_MIDDLE)),
        3 => Some(X11ButtonAction::MouseButton(BUTTON_RIGHT)),
        4 => Some(X11ButtonAction::ScrollVertical(120)),
        5 => Some(X11ButtonAction::ScrollVertical(-120)),
        6 => Some(X11ButtonAction::ScrollHorizontal(-120)),
        7 => Some(X11ButtonAction::ScrollHorizontal(120)),
        8 => Some(X11ButtonAction::MouseButton(BUTTON_X1)),
        9 => Some(X11ButtonAction::MouseButton(BUTTON_X2)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letters_digits_arrows_and_modifiers() {
        assert_eq!(x11_keysym_to_vk(b'a' as u32), Some(0x41));
        assert_eq!(x11_keysym_to_vk(b'Z' as u32), Some(0x5A));
        assert_eq!(x11_keysym_to_vk(b'5' as u32), Some(0x35));
        assert_eq!(x11_keysym_to_vk(0xFF51), Some(0x25)); // Left
        assert_eq!(x11_keysym_to_vk(0xFFBE), Some(0x70)); // F1
        assert_eq!(x11_keysym_to_vk(0xFFC9), Some(0x7B)); // F12
        assert_eq!(x11_keysym_to_vk(0xFFE1), Some(0xA0)); // LShift
        assert_eq!(encode_moonlight_key(0x41), (0x8041u16) as i16);
    }

    #[test]
    fn detects_ctrl_alt_shift_hotkeys() {
        let chord = MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_SHIFT;
        assert_eq!(detect_hotkey(b'q' as u32, chord), Some(PlayerHotkey::Quit));
        assert_eq!(
            detect_hotkey(b'S' as u32, chord),
            Some(PlayerHotkey::ToggleStats)
        );
        assert_eq!(
            detect_hotkey(b'f' as u32, chord),
            Some(PlayerHotkey::ToggleFullscreen)
        );
        assert_eq!(
            detect_hotkey(b'z' as u32, chord),
            Some(PlayerHotkey::ToggleMouseCapture)
        );
        assert_eq!(detect_hotkey(b'q' as u32, MODIFIER_CTRL), None);
        assert_eq!(detect_hotkey(0xFFC8, 0), Some(PlayerHotkey::ToggleFullscreen));
        assert_eq!(detect_hotkey(0xFFC8, MODIFIER_CTRL), None);

        for slot in 1u8..=9 {
            assert_eq!(
                detect_hotkey(u32::from(b'0' + slot), chord),
                Some(PlayerHotkey::SelectDisplay(slot))
            );
            assert_eq!(
                detect_hotkey(0xFFB0 + u32::from(slot), chord),
                Some(PlayerHotkey::SelectDisplay(slot))
            );
            // Must NOT hijack ordinary Ctrl+1..9 or Ctrl+Shift+1..9 on the remote desktop
            assert_eq!(detect_hotkey(u32::from(b'0' + slot), MODIFIER_CTRL), None);
            assert_eq!(
                detect_hotkey(u32::from(b'0' + slot), MODIFIER_CTRL | MODIFIER_SHIFT),
                None
            );
        }
        assert_eq!(detect_hotkey(b'0' as u32, chord), Some(PlayerHotkey::ZoomReset));
        assert_eq!(detect_hotkey(b')' as u32, chord), Some(PlayerHotkey::ZoomReset));
        assert_eq!(detect_hotkey(0xFFB0, chord), Some(PlayerHotkey::ZoomReset));
        assert_eq!(detect_hotkey(b'=' as u32, chord), Some(PlayerHotkey::ZoomIn));
        assert_eq!(detect_hotkey(b'+' as u32, chord), Some(PlayerHotkey::ZoomIn));
        assert_eq!(detect_hotkey(0xFFAB, chord), Some(PlayerHotkey::ZoomIn));
        assert_eq!(detect_hotkey(b'-' as u32, chord), Some(PlayerHotkey::ZoomOut));
        assert_eq!(detect_hotkey(b'_' as u32, chord), Some(PlayerHotkey::ZoomOut));
        assert_eq!(detect_hotkey(0xFFAD, chord), Some(PlayerHotkey::ZoomOut));
        // Must NOT hijack ordinary Ctrl+0 / Ctrl+= / Ctrl+- on the remote desktop
        assert_eq!(detect_hotkey(b'0' as u32, MODIFIER_CTRL), None);
        assert_eq!(detect_hotkey(b'=' as u32, MODIFIER_CTRL), None);
        assert_eq!(detect_hotkey(b'-' as u32, MODIFIER_CTRL), None);
        assert_eq!(
            detect_hotkey(b'!' as u32, chord),
            Some(PlayerHotkey::SelectDisplay(1))
        );
        assert_eq!(
            detect_hotkey(b'(' as u32, chord),
            Some(PlayerHotkey::SelectDisplay(9))
        );
    }

    #[test]
    fn maps_x11_buttons_and_scroll() {
        assert_eq!(map_x11_button(1), Some(X11ButtonAction::MouseButton(BUTTON_LEFT)));
        assert_eq!(map_x11_button(3), Some(X11ButtonAction::MouseButton(BUTTON_RIGHT)));
        assert_eq!(map_x11_button(4), Some(X11ButtonAction::ScrollVertical(120)));
        assert_eq!(map_x11_button(5), Some(X11ButtonAction::ScrollVertical(-120)));
        assert_eq!(map_x11_button(8), Some(X11ButtonAction::MouseButton(BUTTON_X1)));
    }

    #[test]
    fn ctrl_c_with_ctrl_meta_swap_sends_meta_c() {
        let mut table = KeyMappingTable::from_spec("162=91,91=162");
        let mut held = HashSet::new();

        // Physical Left Ctrl down (X11 state before event = 0)
        let ctrl_vk = encode_moonlight_key(x11_keysym_to_vk(0xFFE3).unwrap());
        let ev1 = remap_key_event(&mut table, ctrl_vk, KEY_ACTION_DOWN, 0, &mut held, false)
            .expect("Ctrl down remapped to Meta down");
        assert_eq!(ev1.vk_moonlight, encode_moonlight_key(91));
        assert_eq!(ev1.action, KEY_ACTION_DOWN);
        assert_eq!((ev1.modifiers as u8) & 0x0F, MODIFIER_META);

        // Physical 'C' down while physical Ctrl is held (X11 state has MODIFIER_CTRL)
        let c_vk = encode_moonlight_key(x11_keysym_to_vk(b'c' as u32).unwrap());
        let ev2 = remap_key_event(
            &mut table,
            c_vk,
            KEY_ACTION_DOWN,
            MODIFIER_CTRL,
            &mut held,
            false,
        )
        .expect("C down with Meta modifier");
        assert_eq!(ev2.vk_moonlight, encode_moonlight_key(b'C'));
        assert_eq!(ev2.action, KEY_ACTION_DOWN);
        assert_eq!((ev2.modifiers as u8) & 0x0F, MODIFIER_META);

        // Physical 'C' up
        let ev3 = remap_key_event(
            &mut table,
            c_vk,
            KEY_ACTION_UP,
            MODIFIER_CTRL,
            &mut held,
            false,
        )
        .expect("C up with Meta modifier");
        assert_eq!(ev3.vk_moonlight, encode_moonlight_key(b'C'));
        assert_eq!(ev3.action, KEY_ACTION_UP);
        assert_eq!((ev3.modifiers as u8) & 0x0F, MODIFIER_META);

        // Physical Left Ctrl up
        let ev4 = remap_key_event(
            &mut table,
            ctrl_vk,
            KEY_ACTION_UP,
            MODIFIER_CTRL,
            &mut held,
            false,
        )
        .expect("Ctrl up remapped to Meta up");
        assert_eq!(ev4.vk_moonlight, encode_moonlight_key(91));
        assert_eq!(ev4.action, KEY_ACTION_UP);
        assert_eq!((ev4.modifiers as u8) & 0x0F, 0);
        assert!(held.is_empty());
    }

    #[test]
    fn arbitrary_key_swaps_capslock_to_ctrl_and_a_b() {
        let mut table = KeyMappingTable::from_spec("20=162,65=66,66=65");
        let mut held = HashSet::new();

        // CapsLock -> Left Ctrl, then 'A' -> 'B' while CapsLock held => Ctrl+B
        let caps_vk = encode_moonlight_key(x11_keysym_to_vk(0xFFE5).unwrap());
        let ev_caps_down = remap_key_event(&mut table, caps_vk, KEY_ACTION_DOWN, 0, &mut held, false)
            .expect("CapsLock down remapped to Ctrl");
        assert_eq!(ev_caps_down.vk_moonlight, encode_moonlight_key(162));
        assert_eq!((ev_caps_down.modifiers as u8) & 0x0F, MODIFIER_CTRL);

        let a_vk = encode_moonlight_key(b'A');
        let ev_a_down = remap_key_event(&mut table, a_vk, KEY_ACTION_DOWN, 0, &mut held, false)
            .expect("A down remapped to B with Ctrl");
        assert_eq!(ev_a_down.vk_moonlight, encode_moonlight_key(b'B'));
        assert_eq!((ev_a_down.modifiers as u8) & 0x0F, MODIFIER_CTRL);

        let b_vk = encode_moonlight_key(b'B');
        let ev_b_down = remap_key_event(&mut table, b_vk, KEY_ACTION_DOWN, 0, &mut held, false)
            .expect("B down remapped to A with Ctrl");
        assert_eq!(ev_b_down.vk_moonlight, encode_moonlight_key(b'A'));
        assert_eq!((ev_b_down.modifiers as u8) & 0x0F, MODIFIER_CTRL);

        // Focus loss clears held state cleanly
        table.clear_held();
        held.clear();
        assert!(remap_key_event(&mut table, caps_vk, KEY_ACTION_UP, 0, &mut held, false).is_none());
    }

    #[test]
    fn physical_hotkeys_still_trigger_before_remapping() {
        // Even with Ctrl<->Meta swapped, detect_hotkey runs on physical keysym/modifiers first.
        let chord = MODIFIER_CTRL | MODIFIER_ALT | MODIFIER_SHIFT;
        assert_eq!(detect_hotkey(b'q' as u32, chord), Some(PlayerHotkey::Quit));
        assert_eq!(
            detect_hotkey(0xFFC8, 0),
            Some(PlayerHotkey::ToggleFullscreen)
        );
    }
}
