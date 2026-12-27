//! Arbitrary hardware key remapping engine for PiuLink desktop players and clients.
//!
//! Matches the semantics of `packages/client-core/key-mapping/KeyMapping.h`:
//! - Maps any Windows VK code (`1..=255`) to any other VK code (`1..=255`).
//! - Tracks held destination per physical source key (`held[256]`) and reference-counts
//!   multi-source ownership (`owners[256]`) so keys never stick on press/release reordering.
//! - Recomputes Moonlight modifier flags (`Shift=1, Ctrl=2, Alt=4, Meta=8`) and extended
//!   bit (`0x10`) from the remapped held keys.

use serde::{Deserialize, Serialize};

pub const MODIFIER_SHIFT: u8 = 0x01;
pub const MODIFIER_CTRL: u8 = 0x02;
pub const MODIFIER_ALT: u8 = 0x04;
pub const MODIFIER_META: u8 = 0x08;
pub const MODIFIER_EXTENDED: u8 = 0x10;

pub const VK_LWIN: u8 = 0x5B;
pub const VK_RWIN: u8 = 0x5C;
pub const VK_LSHIFT: u8 = 0xA0;
pub const VK_RSHIFT: u8 = 0xA1;
pub const VK_LCONTROL: u8 = 0xA2;
pub const VK_RCONTROL: u8 = 0xA3;
pub const VK_LMENU: u8 = 0xA4;
pub const VK_RMENU: u8 = 0xA5;
pub const VK_CAPITAL: u8 = 0x14;

/// A single arbitrary key remapping rule (`from` VK -> `to` VK).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyMappingRule {
    pub from: u8,
    pub to: u8,
}

/// Built-in quick preset for cross-OS modifier ergonomics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyMapPreset {
    #[default]
    None,
    /// Automatically swap Ctrl <-> Command/Win when local OS and remote OS differ across macOS.
    AutoCrossOs,
    /// Always swap Ctrl (L/R) <-> Command/Win (L/R).
    SwapCtrlMeta,
}

impl KeyMapPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AutoCrossOs => "auto_cross_os",
            Self::SwapCtrlMeta => "swap_ctrl_meta",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "auto_cross_os" | "auto-cross-os" => Self::AutoCrossOs,
            "swap" | "swap_ctrl_meta" | "swap-ctrl-meta" | "ctrl_cmd" => Self::SwapCtrlMeta,
            _ => Self::None,
        }
    }

    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "disabled" => Ok(Self::None),
            "auto" | "auto_cross_os" | "auto-cross-os" => Ok(Self::AutoCrossOs),
            "swap" | "swap_ctrl_meta" | "swap-ctrl-meta" | "ctrl_cmd" => Ok(Self::SwapCtrlMeta),
            other => Err(format!(
                "unknown key map preset '{other}': expected one of none, auto, auto_cross_os, swap, swap_ctrl_meta"
            )),
        }
    }
}

/// Returns the 4 rules that swap Left/Right Control with Left/Right Command/Win.
pub fn swap_ctrl_meta_rules() -> [KeyMappingRule; 4] {
    [
        KeyMappingRule { from: VK_LCONTROL, to: VK_LWIN },
        KeyMappingRule { from: VK_LWIN, to: VK_LCONTROL },
        KeyMappingRule { from: VK_RCONTROL, to: VK_RWIN },
        KeyMappingRule { from: VK_RWIN, to: VK_RCONTROL },
    ]
}

/// Resolve the effective rules combining a preset (given whether local/remote cross macOS)
/// and user-defined custom arbitrary rules (custom rules override preset entries for the same `from` key).
pub fn resolve_effective_rules(
    preset: KeyMapPreset,
    cross_macos: bool,
    custom_rules: &[KeyMappingRule],
) -> Vec<KeyMappingRule> {
    let mut table = [0u8; 256];
    let apply_swap = match preset {
        KeyMapPreset::None => false,
        KeyMapPreset::SwapCtrlMeta => true,
        KeyMapPreset::AutoCrossOs => cross_macos,
    };
    if apply_swap {
        for r in swap_ctrl_meta_rules() {
            table[r.from as usize] = r.to;
        }
    }
    for r in custom_rules {
        if r.from != 0 && r.to != 0 {
            table[r.from as usize] = if r.from == r.to { 0 } else { r.to };
        }
    }
    let mut out = Vec::new();
    for from in 1u16..=255 {
        let to = table[from as usize];
        if to != 0 && to != from as u8 {
            out.push(KeyMappingRule { from: from as u8, to });
        }
    }
    out
}

/// Format rules into a compact CLI/env spec (`162=91,91=162,163=92,92=163`).
pub fn format_spec(rules: &[KeyMappingRule]) -> String {
    rules
        .iter()
        .filter(|r| r.from != 0 && r.to != 0 && r.from != r.to)
        .map(|r| format!("{}={}", r.from, r.to))
        .collect::<Vec<_>>()
        .join(",")
}

/// Strictly parse a compact CLI/env spec (`162=91,91=162`, `0xA2=0x5B;0x5B=0xA2`, or `swap_ctrl_meta`),
/// rejecting malformed tokens instead of silently dropping them.
pub fn parse_key_mapping_spec_strict(spec: &str) -> Result<Vec<KeyMappingRule>, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    if trimmed.eq_ignore_ascii_case("swap_ctrl_meta")
        || trimmed.eq_ignore_ascii_case("swap-ctrl-meta")
    {
        return Ok(swap_ctrl_meta_rules().to_vec());
    }
    let mut rules = Vec::new();
    for part in trimmed.split(|c| c == ',' || c == ';' || c == ' ') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let Some((lhs, rhs)) = p.split_once('=').or_else(|| p.split_once(':')) else {
            return Err(format!("invalid key mapping rule '{p}': expected FROM=TO"));
        };
        let from = parse_vk_token(lhs)
            .ok_or_else(|| format!("invalid source virtual key '{}' in '{p}'", lhs.trim()))?;
        let to = parse_vk_token(rhs)
            .ok_or_else(|| format!("invalid target virtual key '{}' in '{p}'", rhs.trim()))?;
        if from == 0 || to == 0 {
            return Err(format!("virtual key code must be 1..=255 in '{p}'"));
        }
        if from == to {
            return Err(format!("self-mapping is not allowed in '{p}'"));
        }
        rules.push(KeyMappingRule { from, to });
    }
    Ok(rules)
}

/// Parse a compact CLI/env spec (`162=91,91=162` or `0xA2=0x5B;0x5B=0xA2` or `swap_ctrl_meta`).
pub fn parse_spec(spec: &str) -> Vec<KeyMappingRule> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.eq_ignore_ascii_case("swap_ctrl_meta")
        || trimmed.eq_ignore_ascii_case("swap-ctrl-meta")
    {
        return swap_ctrl_meta_rules().to_vec();
    }
    let mut rules = Vec::new();
    for part in trimmed.split(|c| c == ',' || c == ';' || c == ' ') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        let Some((lhs, rhs)) = p.split_once('=').or_else(|| p.split_once(':')) else {
            continue;
        };
        let Some(from) = parse_vk_token(lhs) else {
            continue;
        };
        let Some(to) = parse_vk_token(rhs) else {
            continue;
        };
        if from != 0 && to != 0 && from != to {
            rules.push(KeyMappingRule { from, to });
        }
    }
    rules
}

fn parse_vk_token(raw: &str) -> Option<u8> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u8::from_str_radix(hex, 16).ok()
    } else {
        s.parse::<u8>().ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MappedKey {
    pub key: u8,
    pub modifiers: u8,
    pub flags: u8,
    pub send: bool,
}

#[inline]
pub fn key_modifier_bit(key: u8) -> u8 {
    match key {
        0x10 | 0xA0 | 0xA1 => MODIFIER_SHIFT,
        0x11 | 0xA2 | 0xA3 => MODIFIER_CTRL,
        0x12 | 0xA4 | 0xA5 => MODIFIER_ALT,
        0x5B | 0x5C => MODIFIER_META,
        _ => 0,
    }
}

#[inline]
pub fn key_extended_bit(key: u8) -> u8 {
    if (0x21..=0x28).contains(&key)
        || matches!(key, 0x2C | 0x2D | 0x2E | 0x5B | 0x5C | 0x5D | 0x6F | 0x90 | 0xA3 | 0xA5)
    {
        MODIFIER_EXTENDED
    } else {
        0
    }
}

/// Stateful arbitrary key remapping table.
#[derive(Debug, Clone)]
pub struct KeyMappingTable {
    destination: [u8; 256],
    held: [u8; 256],
    owners: [u16; 256],
    active: bool,
}

impl Default for KeyMappingTable {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyMappingTable {
    pub fn new() -> Self {
        Self {
            destination: [0; 256],
            held: [0; 256],
            owners: [0; 256],
            active: false,
        }
    }

    pub fn from_rules(rules: &[KeyMappingRule]) -> Self {
        let mut table = Self::new();
        for rule in rules {
            table.set(rule.from, rule.to);
        }
        table
    }

    pub fn from_spec(spec: &str) -> Self {
        Self::from_rules(&parse_spec(spec))
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn set(&mut self, from: u8, to: u8) {
        if from != 0 && to != 0 && from != to {
            self.destination[from as usize] = to;
            self.active = true;
        }
    }

    pub fn clear_held(&mut self) {
        self.held.fill(0);
        self.owners.fill(0);
    }

    /// Map a physical key event `(source, down, modifiers, flags)` into the remote event.
    pub fn map_event(&mut self, source: u8, down: bool, modifiers: u8, flags: u8) -> MappedKey {
        let mut event = MappedKey {
            key: source,
            modifiers,
            flags,
            send: true,
        };
        if !self.active || source == 0 {
            return event;
        }

        let mut target = self.held[source as usize];
        if down {
            if target != 0 {
                // Allow OS key auto-repeat while this physical key is held.
                event.send = true;
            } else {
                let mapped = self.destination[source as usize];
                target = if mapped != 0 { mapped } else { source };
                self.held[source as usize] = target;
                let prev = self.owners[target as usize];
                self.owners[target as usize] = prev.saturating_add(1);
                event.send = prev == 0;
            }
        } else {
            if target == 0 {
                event.send = false;
                return event;
            }
            self.held[source as usize] = 0;
            let next = self.owners[target as usize].saturating_sub(1);
            self.owners[target as usize] = next;
            event.send = next == 0;
        }

        let mut physical = key_modifier_bit(source);
        let mut remote = 0u8;
        for i in 1usize..256 {
            let h = self.held[i];
            if h != 0 {
                physical |= key_modifier_bit(i as u8);
                remote |= key_modifier_bit(h);
            }
        }

        event.key = target;
        event.modifiers = (modifiers & !physical) | remote;
        if target != source {
            event.modifiers = (event.modifiers & !MODIFIER_EXTENDED) | key_extended_bit(target);
            event.flags = 0;
        }
        event
    }
}

/// Full desktop key catalog (matches `packages/client-core/key-mapping/KeyCatalog.inc`).
pub const KEY_CATALOG: &[(u8, &str)] = &[
    // Common modifiers first for quick selection
    (162, "Ctrl (左)"),
    (163, "Ctrl (右)"),
    (91, "Win / Command (左)"),
    (92, "Win / Command (右)"),
    (164, "Alt / Option (左)"),
    (165, "Alt / Option (右)"),
    (160, "Shift (左)"),
    (161, "Shift (右)"),
    (20, "Caps Lock"),
    // Navigation & editing
    (27, "Esc"),
    (9, "Tab"),
    (13, "Enter"),
    (32, "Space"),
    (8, "Backspace"),
    (46, "Delete"),
    (45, "Insert"),
    (36, "Home"),
    (35, "End"),
    (33, "Page Up"),
    (34, "Page Down"),
    (37, "Left"),
    (38, "Up"),
    (39, "Right"),
    (40, "Down"),
    (44, "Print Screen"),
    (19, "Pause"),
    (93, "Menu"),
    // Digits
    (48, "0"), (49, "1"), (50, "2"), (51, "3"), (52, "4"),
    (53, "5"), (54, "6"), (55, "7"), (56, "8"), (57, "9"),
    // Letters
    (65, "A"), (66, "B"), (67, "C"), (68, "D"), (69, "E"), (70, "F"), (71, "G"),
    (72, "H"), (73, "I"), (74, "J"), (75, "K"), (76, "L"), (77, "M"), (78, "N"),
    (79, "O"), (80, "P"), (81, "Q"), (82, "R"), (83, "S"), (84, "T"), (85, "U"),
    (86, "V"), (87, "W"), (88, "X"), (89, "Y"), (90, "Z"),
    // Function keys
    (112, "F1"), (113, "F2"), (114, "F3"), (115, "F4"), (116, "F5"), (117, "F6"),
    (118, "F7"), (119, "F8"), (120, "F9"), (121, "F10"), (122, "F11"), (123, "F12"),
    // Punctuation
    (186, ";"), (187, "="), (188, ","), (189, "-"), (190, "."), (191, "/"), (192, "`"),
    (219, "["), (220, "\\"), (221, "]"), (222, "'"),
    // Numpad
    (96, "Numpad 0"), (97, "Numpad 1"), (98, "Numpad 2"), (99, "Numpad 3"), (100, "Numpad 4"),
    (101, "Numpad 5"), (102, "Numpad 6"), (103, "Numpad 7"), (104, "Numpad 8"), (105, "Numpad 9"),
    (106, "Numpad *"), (107, "Numpad +"), (109, "Numpad -"), (110, "Numpad ."), (111, "Numpad /"),
    (144, "Num Lock"), (145, "Scroll Lock"),
];

pub fn key_display_name(vk: u8) -> &'static str {
    KEY_CATALOG
        .iter()
        .find(|(code, _)| *code == vk)
        .map(|(_, label)| *label)
        .unwrap_or("Unknown")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_ctrl_and_cmd_remaps_modifiers_and_chords() {
        let mut map = KeyMappingTable::from_rules(&swap_ctrl_meta_rules());

        // Press physical Left Ctrl -> remote receives Left Win/Command + MODIFIER_META
        let ctrl_down = map.map_event(VK_LCONTROL, true, MODIFIER_CTRL, 0);
        assert!(ctrl_down.send);
        assert_eq!(ctrl_down.key, VK_LWIN);
        assert_eq!(ctrl_down.modifiers & 0x0F, MODIFIER_META);

        // Press 'C' while physical Ctrl is held -> remote receives 'C' with MODIFIER_META (Cmd+C)
        let c_down = map.map_event(b'C', true, MODIFIER_CTRL, 0);
        assert!(c_down.send);
        assert_eq!(c_down.key, b'C');
        assert_eq!(c_down.modifiers & 0x0F, MODIFIER_META);

        let c_up = map.map_event(b'C', false, MODIFIER_CTRL, 0);
        assert!(c_up.send);
        assert_eq!(c_up.key, b'C');
        assert_eq!(c_up.modifiers & 0x0F, MODIFIER_META);

        let ctrl_up = map.map_event(VK_LCONTROL, false, 0, 0);
        assert!(ctrl_up.send);
        assert_eq!(ctrl_up.key, VK_LWIN);
        assert_eq!(ctrl_up.modifiers & 0x0F, 0);

        // Press physical Left Win/Command -> remote receives Left Ctrl + MODIFIER_CTRL
        let win_down = map.map_event(VK_LWIN, true, MODIFIER_META, 0);
        assert!(win_down.send);
        assert_eq!(win_down.key, VK_LCONTROL);
        assert_eq!(win_down.modifiers & 0x0F, MODIFIER_CTRL);
    }

    #[test]
    fn arbitrary_key_swap_and_multi_source_owner_counting() {
        let mut map = KeyMappingTable::from_rules(&[
            KeyMappingRule { from: VK_CAPITAL, to: VK_LCONTROL },
            KeyMappingRule { from: b'A', to: b'B' },
            KeyMappingRule { from: b'B', to: b'A' },
        ]);

        // Arbitrary letter swap A <-> B
        let a_down = map.map_event(b'A', true, 0, 0);
        assert_eq!(a_down.key, b'B');
        assert!(a_down.send);
        let b_down = map.map_event(b'B', true, 0, 0);
        assert_eq!(b_down.key, b'A');
        assert!(b_down.send);

        // Multi-source ownership: CapsLock -> Ctrl(L) AND physical Ctrl(L) held simultaneously
        let caps_down = map.map_event(VK_CAPITAL, true, 0, 0);
        assert_eq!(caps_down.key, VK_LCONTROL);
        assert!(caps_down.send);
        let ctrl_down = map.map_event(VK_LCONTROL, true, MODIFIER_CTRL, 0);
        assert_eq!(ctrl_down.key, VK_LCONTROL);
        assert!(!ctrl_down.send); // already owned by CapsLock
        let caps_up = map.map_event(VK_CAPITAL, false, MODIFIER_CTRL, 0);
        assert!(!caps_up.send); // still owned by physical Ctrl(L)
        let ctrl_up = map.map_event(VK_LCONTROL, false, 0, 0);
        assert!(ctrl_up.send); // last owner released
    }

    #[test]
    fn spec_roundtrip_and_preset_override() {
        let rules = resolve_effective_rules(
            KeyMapPreset::AutoCrossOs,
            true,
            &[KeyMappingRule { from: VK_CAPITAL, to: 27 }],
        );
        let spec = format_spec(&rules);
        let parsed = parse_spec(&spec);
        assert_eq!(parsed, rules);
        assert!(parsed.contains(&KeyMappingRule { from: VK_LCONTROL, to: VK_LWIN }));
        assert!(parsed.contains(&KeyMappingRule { from: VK_CAPITAL, to: 27 }));
    }

    #[test]
    fn strict_spec_parser_rejects_malformed_tokens() {
        assert_eq!(parse_key_mapping_spec_strict("").unwrap(), vec![]);
        assert_eq!(
            parse_key_mapping_spec_strict("162=91,0x5B:0xA2").unwrap(),
            vec![
                KeyMappingRule { from: 162, to: 91 },
                KeyMappingRule { from: 0x5B, to: 0xA2 },
            ]
        );
        assert_eq!(
            parse_key_mapping_spec_strict("swap_ctrl_meta").unwrap(),
            swap_ctrl_meta_rules().to_vec()
        );
        assert!(parse_key_mapping_spec_strict("65 = 66").is_err());
        assert!(parse_key_mapping_spec_strict("65").is_err());
        assert!(parse_key_mapping_spec_strict("0=66").is_err());
        assert!(parse_key_mapping_spec_strict("65=65").is_err());
        assert!(parse_key_mapping_spec_strict("999=66").is_err());
        assert!(parse_key_mapping_spec_strict("65=66,bad").is_err());
    }

    #[test]
    fn strict_preset_parser_accepts_known_values_and_rejects_typos() {
        assert_eq!(KeyMapPreset::parse_strict("none").unwrap(), KeyMapPreset::None);
        assert_eq!(KeyMapPreset::parse_strict("OFF").unwrap(), KeyMapPreset::None);
        assert_eq!(KeyMapPreset::parse_strict("auto").unwrap(), KeyMapPreset::AutoCrossOs);
        assert_eq!(
            KeyMapPreset::parse_strict("auto-cross-os").unwrap(),
            KeyMapPreset::AutoCrossOs
        );
        assert_eq!(
            KeyMapPreset::parse_strict("swap_ctrl_meta").unwrap(),
            KeyMapPreset::SwapCtrlMeta
        );
        assert_eq!(KeyMapPreset::parse_strict("ctrl_cmd").unwrap(), KeyMapPreset::SwapCtrlMeta);
        assert!(KeyMapPreset::parse_strict("").is_err());
        assert!(KeyMapPreset::parse_strict("swpa").is_err());
        assert!(KeyMapPreset::parse_strict("auto_cros_os").is_err());
    }
}
